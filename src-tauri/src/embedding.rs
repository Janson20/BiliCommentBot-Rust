/// 语义去重用的 embedding 客户端
///
/// 只依赖 OpenAI 兼容的 `/embeddings` 接口：OpenAI、SiliconFlow、通义、
/// Ollama 的 `/v1/embeddings`、LM Studio、vLLM 等都能直接接入。
///
/// 这一层只服务「新回复会不会又在说同一句话」这一个判断。任何失败（未配置、
/// 网络错误、维度不一致）都只让本次退回字符二元组相似度，绝不阻断回复生成。
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};

use crate::config::{AiProvider, RawConfig};
use crate::rate_limiter::{self, RetryPolicy};

/// 解析后的 embedding 端点
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// 完整请求地址（已拼好 `/embeddings`）
    pub url: String,
    pub api_key: String,
    pub model: String,
}

fn join_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// 当前 provider 自带的 Key（DeepSeek 会自动补 `sk-` 前缀）
fn provider_api_key(config: &RawConfig) -> String {
    match config.ai.provider {
        AiProvider::Deepseek => crate::deepseek::normalize_api_key(&config.deepseek.api_key),
        AiProvider::Openai => config.openai.api_key.trim().to_string(),
        AiProvider::Ollama => String::new(),
    }
}

/// 按配置推断 embedding 端点。
///
/// 优先用 `[ai.embedding] base_url`；留空时：Ollama 用本机
/// `{base_url}/v1`，OpenAI 兼容端点沿用其地址与 Key，DeepSeek 则要求显式配置
/// ——DeepSeek 的对话接口不提供 embedding，硬套只会得到一个 404。
pub fn resolve_endpoint(config: &RawConfig) -> Result<Endpoint> {
    let emb = &config.ai.embedding;
    let model = emb.model.trim();
    if model.is_empty() {
        return Err(anyhow!("[ai.embedding] 未填写 model，无法计算语义去重向量"));
    }
    let model = model.to_string();

    let explicit = emb.base_url.trim();
    if !explicit.is_empty() {
        let api_key = if emb.api_key.trim().is_empty() {
            provider_api_key(config)
        } else {
            emb.api_key.trim().to_string()
        };
        return Ok(Endpoint {
            url: join_url(explicit, "embeddings"),
            api_key,
            model,
        });
    }

    match config.ai.provider {
        AiProvider::Ollama => {
            let base = config.ollama.base_url.trim();
            if base.is_empty() {
                return Err(anyhow!(
                    "[ollama] base_url 为空，无法推断 embedding 端点；请在 [ai.embedding] 填写地址"
                ));
            }
            Ok(Endpoint {
                url: join_url(&format!("{}/v1", base.trim_end_matches('/')), "embeddings"),
                api_key: String::new(),
                model,
            })
        }
        AiProvider::Openai => {
            let base = config.openai.base_url.trim();
            if base.is_empty() {
                return Err(anyhow!(
                    "[openai] base_url 为空，无法推断 embedding 端点；请在 [ai.embedding] 填写地址"
                ));
            }
            Ok(Endpoint {
                url: join_url(base, "embeddings"),
                api_key: provider_api_key(config),
                model,
            })
        }
        AiProvider::Deepseek => {
            let base = config.openai.base_url.trim();
            if config.openai.api_key.trim().is_empty() || base.is_empty() {
                return Err(anyhow!(
                    "DeepSeek 没有 embedding 接口：请在 [ai.embedding] 填写 base_url、model（以及需要时的 api_key）"
                ));
            }
            Ok(Endpoint {
                url: join_url(base, "embeddings"),
                api_key: provider_api_key(config).trim().to_string(),
                model,
            })
        }
    }
}

fn parse_embeddings(value: &Value, expected: usize) -> Result<Vec<Vec<f32>>> {
    let data = value["data"]
        .as_array()
        .ok_or_else(|| anyhow!("embedding 响应缺少 data 数组"))?;
    if data.len() != expected {
        return Err(anyhow!(
            "embedding 响应条数不匹配：请求 {} 条，返回 {} 条",
            expected,
            data.len()
        ));
    }

    // 服务端可能乱序返回，有 index 时按 index 归位
    let has_index = data.iter().all(|item| item["index"].as_u64().is_some());
    let mut ordered: Vec<(usize, Vec<f32>)> = Vec::with_capacity(data.len());
    for (position, item) in data.iter().enumerate() {
        let index = if has_index {
            item["index"].as_u64().unwrap_or(position as u64) as usize
        } else {
            position
        };
        let raw = item["embedding"]
            .as_array()
            .ok_or_else(|| anyhow!("第 {} 条 embedding 缺少向量", index))?;
        let mut vector = Vec::with_capacity(raw.len());
        for number in raw {
            let value = number
                .as_f64()
                .ok_or_else(|| anyhow!("第 {} 条 embedding 含非数字分量", index))?;
            if !value.is_finite() {
                return Err(anyhow!("第 {} 条 embedding 含非有限分量", index));
            }
            vector.push(value as f32);
        }
        if vector.is_empty() {
            return Err(anyhow!("第 {} 条 embedding 为空向量", index));
        }
        ordered.push((index, vector));
    }
    ordered.sort_by_key(|(index, _)| *index);

    let dims = ordered[0].1.len();
    if ordered.iter().any(|(_, vector)| vector.len() != dims) {
        return Err(anyhow!("embedding 响应中各向量维度不一致"));
    }
    Ok(ordered.into_iter().map(|(_, vector)| vector).collect())
}

async fn request_embeddings(
    client: &reqwest::Client,
    endpoint: &Endpoint,
    texts: &[String],
    policy: RetryPolicy,
    timeout_secs: u64,
) -> Result<Vec<Vec<f32>>> {
    let body = json!({
        "model": endpoint.model,
        "input": texts,
        "encoding_format": "float",
    });
    let url = endpoint.url.clone();
    let api_key = endpoint.api_key.clone();
    let expected = texts.len();

    let text = policy
        .run("embedding 计算", || {
            let url = url.clone();
            let api_key = api_key.clone();
            let body = body.clone();
            async move {
                let mut request = client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .timeout(std::time::Duration::from_secs(timeout_secs.max(1)))
                    .json(&body);
                if !api_key.is_empty() {
                    request = request.header("Authorization", format!("Bearer {}", api_key));
                }
                let resp = request
                    .send()
                    .await
                    .map_err(|e| rate_limiter::retryable(format!("网络错误: {}", e), None))?;
                let status = resp.status();
                let retry_after = rate_limiter::parse_retry_after(resp.headers());
                let body_text = resp
                    .text()
                    .await
                    .map_err(|e| rate_limiter::retryable(format!("读取响应失败: {}", e), None))?;

                if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                    return Err(rate_limiter::retryable(
                        format!(
                            "HTTP {} {}",
                            status.as_u16(),
                            body_text.chars().take(200).collect::<String>()
                        ),
                        retry_after,
                    ));
                }
                if !status.is_success() {
                    return Err(anyhow!(
                        "embedding 接口错误 {}: {}",
                        status.as_u16(),
                        body_text.chars().take(300).collect::<String>()
                    ));
                }
                Ok(body_text)
            }
        })
        .await
        .context("embedding 请求失败")?;

    let value: Value = serde_json::from_str(&text).context("embedding 响应解析失败")?;
    parse_embeddings(&value, expected)
}

/// 计算一组文本的向量（顺序与输入一致）
pub async fn embed_texts(
    client: &reqwest::Client,
    config: &RawConfig,
    texts: &[String],
    policy: RetryPolicy,
) -> Result<Vec<Vec<f32>>> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let endpoint = resolve_endpoint(config)?;
    // 去重只是优化项：单次请求最多等 15 秒，超时就退回字符相似度，
    // 不能因为向量服务变慢把整条回复流程拖住。
    let timeout = config.ai.request_timeout_secs.clamp(5, 15);
    request_embeddings(client, &endpoint, texts, policy, timeout).await
}

/// 计算单条文本向量。
///
/// 语义去重未开启或文本为空时返回 `Ok(None)`，调用方不需要自己判断开关。
pub async fn embed_one(
    client: &reqwest::Client,
    config: &RawConfig,
    text: &str,
    policy: RetryPolicy,
) -> Result<Option<Vec<f32>>> {
    let trimmed = text.trim();
    if !config.ai.embedding.enabled || trimmed.is_empty() {
        return Ok(None);
    }
    let mut vectors = embed_texts(client, config, &[trimmed.to_string()], policy).await?;
    Ok(vectors.pop())
}

/// 余弦相似度。维度不一致或零向量返回 0。
pub fn cosine(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut norm_a = 0.0f64;
    let mut norm_b = 0.0f64;
    for (x, y) in a.iter().zip(b.iter()) {
        let x = f64::from(*x);
        let y = f64::from(*y);
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    if norm_a <= f64::EPSILON || norm_b <= f64::EPSILON {
        return 0.0;
    }
    (dot / (norm_a.sqrt() * norm_b.sqrt())).clamp(-1.0, 1.0)
}

/// 向量落库编码（小端 f32）
pub fn encode_vector(vector: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// 向量解码；长度不是 4 的倍数时返回空（视为损坏，退回字符相似度）
pub fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return Vec::new();
    }
    bytes
        .chunks_exact(4)
        .map(|chunk| {
            let mut buf = [0u8; 4];
            buf.copy_from_slice(chunk);
            f32::from_le_bytes(buf)
        })
        .filter(|value| value.is_finite())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn embed_cfg() -> RawConfig {
        let mut cfg = RawConfig::default();
        cfg.ai.embedding.enabled = true;
        cfg.ai.embedding.model = "test-embed".into();
        cfg
    }

    #[test]
    fn test_cosine_basic() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!((cosine(&[1.0, 0.0], &[0.0, 1.0])).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[1.0, 0.0, 0.0]).abs() < 1e-9);
        assert!(cosine(&[0.0, 0.0], &[1.0, 1.0]).abs() < 1e-9);
        // 缩放不影响余弦
        assert!((cosine(&[1.0, 2.0], &[2.0, 4.0]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_vector_encoding_roundtrip() {
        let vector = vec![0.25f32, -1.5, 3.0];
        let bytes = encode_vector(&vector);
        assert_eq!(bytes.len(), 12);
        let decoded = decode_vector(&bytes);
        assert_eq!(decoded.len(), 3);
        for (a, b) in vector.iter().zip(decoded.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
        assert!(decode_vector(&[1, 2, 3]).is_empty(), "残缺字节应视为损坏");
        assert!(decode_vector(&[]).is_empty());
    }

    #[test]
    fn test_parse_embeddings_sorts_by_index() {
        let value = serde_json::json!({
            "data": [
                {"index": 1, "embedding": [0.0, 1.0]},
                {"index": 0, "embedding": [1.0, 0.0]}
            ]
        });
        let vectors = parse_embeddings(&value, 2).expect("应解析成功");
        assert_eq!(vectors[0], vec![1.0, 0.0]);
        assert_eq!(vectors[1], vec![0.0, 1.0]);
    }

    #[test]
    fn test_parse_embeddings_rejects_bad_shapes() {
        let missing = serde_json::json!({"data": []});
        assert!(parse_embeddings(&missing, 1).is_err());

        let not_number = serde_json::json!({"data": [{"embedding": ["x"]}]});
        assert!(parse_embeddings(&not_number, 1).is_err());

        let ragged = serde_json::json!({"data": [{"embedding": [1.0]}, {"embedding": [1.0, 2.0]}]});
        assert!(parse_embeddings(&ragged, 2).is_err());

        let empty = serde_json::json!({"data": [{"embedding": []}]});
        assert!(parse_embeddings(&empty, 1).is_err());
    }

    #[test]
    fn test_resolve_endpoint_for_ollama_derives_v1() {
        let mut cfg = embed_cfg();
        cfg.ai.provider = AiProvider::Ollama;
        cfg.ollama.base_url = "http://127.0.0.1:11434/".into();
        let endpoint = resolve_endpoint(&cfg).expect("应能推断");
        assert_eq!(endpoint.url, "http://127.0.0.1:11434/v1/embeddings");
        assert!(endpoint.api_key.is_empty());
    }

    #[test]
    fn test_resolve_endpoint_prefers_explicit_base_url() {
        let mut cfg = embed_cfg();
        cfg.ai.provider = AiProvider::Deepseek;
        cfg.ai.embedding.base_url = "https://api.siliconflow.cn/v1".into();
        cfg.ai.embedding.api_key = "sk-emb".into();
        let endpoint = resolve_endpoint(&cfg).expect("显式配置应优先");
        assert_eq!(endpoint.url, "https://api.siliconflow.cn/v1/embeddings");
        assert_eq!(endpoint.api_key, "sk-emb");
    }

    #[test]
    fn test_resolve_endpoint_deepseek_without_embedding_fails() {
        let mut cfg = embed_cfg();
        cfg.ai.provider = AiProvider::Deepseek;
        cfg.openai.api_key.clear();
        let err = resolve_endpoint(&cfg).expect_err("DeepSeek 无 embedding 时应报错");
        assert!(err.to_string().contains("[ai.embedding]"));
    }
}
