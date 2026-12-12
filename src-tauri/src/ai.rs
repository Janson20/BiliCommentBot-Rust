/// 统一 AI 调度层
///
/// 负责三件事：
/// 1. 在 DeepSeek / Ollama / OpenAI 兼容端点之间分发请求，并在主 provider
///    失败后按配置回退；
/// 2. 把安全门的 JSON 决策解析成「回复 / 跳过」，低置信度时追加一次复核；
/// 3. 汇总 token 用量，供历史库统计与每日预算判断。
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::comment_fetcher::Comment;
use crate::config::{AiFallback, AiGuardConfig, AiProvider, RawConfig};
use crate::deepseek;
use crate::embedding;
use crate::ollama;
use crate::openai;
use crate::prompt::{self, ChatMessage, MemoryExchange};
use crate::rate_limiter::RetryPolicy;

/// 单次请求的通用参数
#[derive(Debug, Clone, Copy)]
pub struct ChatOptions {
    pub max_tokens: u32,
    pub temperature: f64,
    pub json_mode: bool,
    pub timeout_secs: u64,
}

/// token 用量（输入 + 输出）
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

impl TokenUsage {
    pub fn total(self) -> u64 {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }

    pub fn add(&mut self, other: TokenUsage) {
        self.prompt_tokens = self.prompt_tokens.saturating_add(other.prompt_tokens);
        self.completion_tokens = self
            .completion_tokens
            .saturating_add(other.completion_tokens);
    }
}

/// provider 返回的原始结果
#[derive(Debug, Clone)]
pub struct ChatResult {
    pub text: String,
    pub usage: TokenUsage,
    pub model: String,
}

/// 最终动作
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiAction {
    Reply,
    Skip,
}

/// 一条评论的 AI 处理结果
#[derive(Debug, Clone)]
pub struct AiReplyResult {
    pub action: AiAction,
    pub text: String,
    pub reason: String,
    pub risk: String,
    pub confidence: f64,
    pub reviewed: bool,
    pub provider: AiProvider,
    pub model: String,
    pub usage: TokenUsage,
    pub fallback_used: bool,
    /// 发表前自检的分数（0~100），未开启自检时为 None
    pub self_check_score: Option<u32>,
    /// 是否因为与近期回复相似而被重写过
    pub dedupe_rewritten: bool,
    /// 本次是否注入了常客记忆
    pub memory_used: bool,
}

/// 连接测试结果
#[derive(Debug, Clone, Serialize)]
pub struct AiTestResult {
    pub provider: String,
    pub model: String,
    pub latency_ms: u64,
    pub reply: String,
}

/// 模型返回的结构化决策
#[derive(Debug, Clone, Serialize, Deserialize)]
struct DecisionDraft {
    #[serde(default)]
    action: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    risk: String,
    #[serde(default)]
    confidence: f64,
    #[serde(default)]
    reply: String,
}

/// 当前 provider 实际使用的系统提示词。
///
/// Ollama / OpenAI 段留空时沿用 DeepSeek 的人设，避免「换了引擎人设就失效」。
pub fn system_prompt_for(config: &RawConfig, provider: AiProvider) -> String {
    match provider {
        AiProvider::Deepseek => config.deepseek.system_prompt.clone(),
        AiProvider::Ollama => {
            if config.ollama.system_prompt.trim().is_empty() {
                config.deepseek.system_prompt.clone()
            } else {
                config.ollama.system_prompt.clone()
            }
        }
        AiProvider::Openai => {
            if config.openai.system_prompt.trim().is_empty() {
                config.deepseek.system_prompt.clone()
            } else {
                config.openai.system_prompt.clone()
            }
        }
    }
}

fn options_for(config: &RawConfig, provider: AiProvider, json_mode: bool) -> ChatOptions {
    match provider {
        AiProvider::Deepseek => ChatOptions {
            max_tokens: config.deepseek.max_tokens,
            temperature: config.deepseek.temperature,
            json_mode,
            timeout_secs: config.ai.request_timeout_secs.max(1),
        },
        AiProvider::Ollama => ChatOptions {
            max_tokens: config.ollama.max_tokens,
            temperature: config.ollama.temperature,
            json_mode,
            timeout_secs: config.ollama.timeout_secs.max(1),
        },
        AiProvider::Openai => ChatOptions {
            max_tokens: config.openai.max_tokens,
            temperature: config.openai.temperature,
            json_mode: json_mode && config.openai.json_mode,
            timeout_secs: config.ai.request_timeout_secs.max(1),
        },
    }
}

async fn call_provider(
    client: &reqwest::Client,
    config: &RawConfig,
    provider: AiProvider,
    messages: &[ChatMessage],
    options: ChatOptions,
    policy: RetryPolicy,
) -> Result<ChatResult> {
    match provider {
        AiProvider::Deepseek => deepseek::chat(client, &config.deepseek, messages, options, policy)
            .await
            .context("DeepSeek 调用失败"),
        AiProvider::Ollama => ollama::chat(client, &config.ollama, messages, options, policy)
            .await
            .context("Ollama 调用失败"),
        AiProvider::Openai => openai::chat(client, &config.openai, messages, options, policy)
            .await
            .context("OpenAI 兼容端点调用失败"),
    }
}

fn fallback_provider(config: &RawConfig, primary: AiProvider) -> Option<AiProvider> {
    let candidate = match config.ai.fallback {
        AiFallback::None => None,
        other => other.as_provider(),
    }?;
    if candidate == primary || !config.ai_provider_configured(candidate) {
        None
    } else {
        Some(candidate)
    }
}

/// 先调主 provider，失败后按配置回退一次
async fn call_with_fallback(
    client: &reqwest::Client,
    config: &RawConfig,
    messages: &[ChatMessage],
    json_mode: bool,
    policy: RetryPolicy,
) -> Result<(ChatResult, AiProvider, bool)> {
    let primary = config.ai.provider;
    let options = options_for(config, primary, json_mode);
    match call_provider(client, config, primary, messages, options, policy).await {
        Ok(result) => Ok((result, primary, false)),
        Err(primary_err) => {
            let Some(backup) = fallback_provider(config, primary) else {
                return Err(primary_err);
            };
            log::warn!(
                "{} 调用失败，尝试回退到 {}: {}",
                primary.label(),
                backup.label(),
                primary_err
            );
            let options = options_for(config, backup, json_mode);
            let result = call_provider(client, config, backup, messages, options, policy)
                .await
                .with_context(|| format!("回退到 {} 也失败", backup.label()))?;
            Ok((result, backup, true))
        }
    }
}

fn parse_decision(raw: &str) -> Option<DecisionDraft> {
    let json = prompt::extract_json_object(raw)?;
    let mut decision: DecisionDraft = serde_json::from_str(&json).ok()?;
    decision.action = decision.action.trim().to_ascii_lowercase();
    decision.risk = decision.risk.trim().to_ascii_lowercase();
    decision.reply = decision.reply.trim().to_string();
    decision.reason = decision.reason.trim().to_string();
    decision.confidence = if decision.confidence.is_finite() {
        decision.confidence.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if decision.action != "reply" && decision.action != "skip" {
        decision.action = if decision.reply.is_empty() {
            "skip".into()
        } else {
            "reply".into()
        };
    }
    if decision.risk.is_empty() {
        decision.risk = "uncertain".into();
    }
    Some(decision)
}

fn plain_decision(raw: &str) -> DecisionDraft {
    DecisionDraft {
        action: "reply".into(),
        reason: String::new(),
        risk: "uncertain".into(),
        confidence: 0.5,
        reply: raw.trim().to_string(),
    }
}

fn can_skip(decision: &DecisionDraft, guard: &AiGuardConfig) -> bool {
    decision.action == "skip"
        && decision.confidence >= guard.min_confidence
        && prompt::skip_risk_keys(guard).contains(&decision.risk.as_str())
}

fn rejection_reason(decision: &DecisionDraft, guard: &AiGuardConfig) -> String {
    if !prompt::skip_risk_keys(guard).contains(&decision.risk.as_str()) {
        format!("风险类别 {} 未开启跳过", decision.risk)
    } else if decision.confidence < guard.min_confidence {
        format!(
            "置信度 {:.2} 低于阈值 {:.2}",
            decision.confidence, guard.min_confidence
        )
    } else {
        "模型判断为跳过".to_string()
    }
}

/// 一次生成的完整输入。
///
/// 用结构体代替十几个位置参数：以后再加入新的上下文（记忆、向量、素材）时
/// 不必改签名，调用点也不会因为参数顺序写错而静默取到别的字段。
pub struct GenerationInput<'a> {
    pub comment: &'a Comment,
    pub thread: &'a [Comment],
    pub recent_comments: &'a [Comment],
    pub video_title: Option<&'a str>,
    pub video_desc: Option<&'a str>,
    pub style_examples: &'a [String],
    pub avoid_replies: &'a [String],
    /// 与当前评论者最近的若干次往来
    pub memory: &'a [MemoryExchange],
    /// 与该用户的历史互动总次数（含不在 memory 里的更早往来）
    pub memory_total: u64,
    /// 单条记忆的截断长度
    pub memory_max_chars: usize,
    /// 已落库的近期回复向量（语义去重比对用）
    pub avoid_vectors: &'a [Vec<f32>],
}

impl<'a> GenerationInput<'a> {
    fn prompt_input<'b>(
        &'b self,
        system_prompt: &'b str,
        guard: &'b AiGuardConfig,
    ) -> prompt::PromptInput<'b> {
        self.prompt_input_with(system_prompt, guard, self.avoid_replies)
    }

    fn prompt_input_with<'b>(
        &'b self,
        system_prompt: &'b str,
        guard: &'b AiGuardConfig,
        avoid_replies: &'b [String],
    ) -> prompt::PromptInput<'b> {
        prompt::PromptInput {
            system_prompt,
            video_title: self.video_title,
            video_desc: self.video_desc,
            thread: self.thread,
            recent_comments: self.recent_comments,
            comment: self.comment,
            style_examples: self.style_examples,
            avoid_replies,
            memory: self.memory,
            memory_total: self.memory_total,
            memory_max_chars: self.memory_max_chars,
            guard,
        }
    }
}

/// 相似度判定用的模式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SimilarityMode {
    /// embedding 余弦相似度
    Semantic,
    /// 字符二元组 Jaccard
    Lexical,
}

impl SimilarityMode {
    fn label(self) -> &'static str {
        match self {
            SimilarityMode::Semantic => "语义",
            SimilarityMode::Lexical => "字符",
        }
    }
}

/// 新回复与近期回复的最高相似度。
///
/// 语义去重开启且历史里已有同模型的向量时用 embedding；未配置、模型未变但
/// 调用失败时静默退回字符二元组——去重这一环永远要有结论，不能因为
/// embedding 服务抖动就把「可能重复」的回复直接发出去。
async fn max_recent_similarity(
    client: &reqwest::Client,
    config: &RawConfig,
    text: &str,
    avoid_replies: &[String],
    avoid_vectors: &[Vec<f32>],
    policy: RetryPolicy,
) -> (f64, SimilarityMode) {
    if config.ai.embedding.enabled && !avoid_vectors.is_empty() {
        // 配置不完整只记 DEBUG：否则每条评论都刷一条 WARN，日志会被淹掉
        match embedding::resolve_endpoint(config) {
            Ok(_) => {
                // 在回复主路径上不做重试：一次失败就降级，避免退避把回复拖慢几十秒
                let single_shot = RetryPolicy {
                    max_retries: 0,
                    ..policy
                };
                match embedding::embed_one(client, config, text, single_shot).await {
                    Ok(Some(vector)) => {
                        let mut worst = 0.0f64;
                        for old in avoid_vectors {
                            let score = embedding::cosine(&vector, old);
                            if score > worst {
                                worst = score;
                            }
                        }
                        return (worst, SimilarityMode::Semantic);
                    }
                    Ok(None) => {}
                    Err(e) => log::warn!("语义去重调用失败，本次退回字符相似度: {}", e),
                }
            }
            Err(e) => log::debug!("语义去重未生效（配置不完整）: {}", e),
        }
    }
    let mut worst = 0.0f64;
    for old in avoid_replies {
        let score = prompt::similarity(text, old);
        if score > worst {
            worst = score;
        }
    }
    (worst, SimilarityMode::Lexical)
}

/// 自检返回的结构化结果
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SelfCheckDraft {
    #[serde(default)]
    score: f64,
    #[serde(default)]
    problems: Vec<String>,
    #[serde(default)]
    rewrite: String,
}

fn parse_self_check(raw: &str) -> Option<SelfCheckDraft> {
    let json = prompt::extract_json_object(raw)?;
    let mut draft: SelfCheckDraft = serde_json::from_str(&json).ok()?;
    if !draft.score.is_finite() {
        return None;
    }
    draft.score = draft.score.clamp(0.0, 100.0);
    draft.rewrite = draft.rewrite.trim().to_string();
    Some(draft)
}

/// 生成一条评论的 AI 回复 / 跳过决策。
pub async fn generate_reply(
    client: &reqwest::Client,
    config: &RawConfig,
    input: &GenerationInput<'_>,
    policy: RetryPolicy,
) -> Result<AiReplyResult> {
    let guard = &config.reply.ai_guard;
    let guard_on = prompt::guard_active(guard);
    let system_prompt = system_prompt_for(config, config.ai.provider);
    let memory_used = !input.memory.is_empty();
    let avoid_replies = input.avoid_replies;

    let messages = prompt::build_reply_messages(&input.prompt_input(&system_prompt, guard));

    let (first, provider, fallback_used) =
        call_with_fallback(client, config, &messages, guard_on, policy).await?;
    let mut usage = first.usage;
    let mut model = first.model.clone();
    let mut provider = provider;
    let mut fallback_used = fallback_used;
    let mut reviewed = false;

    if !guard_on {
        let text = first.text.trim().to_string();
        if text.is_empty() {
            return Err(anyhow::anyhow!("AI 返回空回复"));
        }
        return Ok(AiReplyResult {
            action: AiAction::Reply,
            text,
            reason: String::new(),
            risk: "safe".into(),
            confidence: 1.0,
            reviewed,
            provider,
            model,
            usage,
            fallback_used,
            self_check_score: None,
            dedupe_rewritten: false,
            memory_used,
        });
    }

    let mut decision = match parse_decision(&first.text) {
        Some(d) => d,
        None => {
            if prompt::extract_json_object(&first.text).is_some() {
                return Err(anyhow::anyhow!(
                    "安全门返回的 JSON 无法解析（可能被截断），为避免把 JSON 当回复发布，已放弃本次生成"
                ));
            }
            log::warn!("安全门返回内容不是合法 JSON，按普通回复处理");
            plain_decision(&first.text)
        }
    };

    let mut skip_allowed = can_skip(&decision, guard);
    let needs_review = guard.review_low_confidence
        && (decision.confidence < guard.min_confidence
            || (decision.action == "skip" && !skip_allowed)
            || (decision.action == "reply" && decision.reply.is_empty()));

    if needs_review {
        let first_json = serde_json::to_string(&decision).unwrap_or_default();
        let review_messages = prompt::build_review_messages(
            &input.prompt_input(&system_prompt, guard),
            &first_json,
        );
        match call_with_fallback(client, config, &review_messages, true, policy).await {
            Ok((review, review_provider, review_fallback)) => {
                usage.add(review.usage);
                provider = review_provider;
                model = review.model;
                fallback_used = fallback_used || review_fallback;
                reviewed = true;
                if let Some(reviewed_decision) = parse_decision(&review.text) {
                    decision = reviewed_decision;
                    skip_allowed = can_skip(&decision, guard);
                } else {
                    log::warn!("复核返回内容不是合法 JSON，保留第一轮判断");
                }
            }
            Err(e) => log::warn!("低置信度复核失败，保留第一轮判断: {}", e),
        }
    }

    if skip_allowed {
        return Ok(AiReplyResult {
            action: AiAction::Skip,
            text: String::new(),
            reason: if decision.reason.is_empty() {
                "模型判断不适合回复".into()
            } else {
                decision.reason.clone()
            },
            risk: decision.risk.clone(),
            confidence: decision.confidence,
            reviewed,
            provider,
            model,
            usage,
            fallback_used,
            self_check_score: None,
            dedupe_rewritten: false,
            memory_used,
        });
    }

    let mut text;
    if decision.action == "skip" {
        if decision.reply.is_empty() {
            // 用户关闭了该类别的跳过开关，但模型仍坚持跳过：用普通提示词再生成一次，
            // 避免这条评论永远拿不到回复（也避免下一轮反复消耗 token）。
            log::warn!(
                "模型坚持跳过但类别未开启（{}），改用普通回复提示词重新生成",
                rejection_reason(&decision, guard)
            );
            let plain_guard = AiGuardConfig {
                enabled: false,
                ..guard.clone()
            };
            let plain_messages =
                prompt::build_reply_messages(&input.prompt_input(&system_prompt, &plain_guard));
            let (plain, plain_provider, plain_fallback) =
                call_with_fallback(client, config, &plain_messages, false, policy).await?;
            usage.add(plain.usage);
            provider = plain_provider;
            model = plain.model;
            fallback_used = fallback_used || plain_fallback;
            text = plain.text.trim().to_string();
        } else {
            log::debug!(
                "模型要求跳过但未通过安全门（{}），改用其补充回复",
                rejection_reason(&decision, guard)
            );
            text = decision.reply.trim().to_string();
        }
    } else {
        text = decision.reply.trim().to_string();
    }

    if text.is_empty() {
        return Err(anyhow::anyhow!("AI 返回空回复"));
    }

    // 与近期回复过于相似时重写一次（只重写一次，避免无限循环）
    let mut dedupe_rewritten = false;
    let semantic_ready = config.ai.embedding.enabled && !input.avoid_vectors.is_empty();
    let lexical_threshold = config.reply.dedupe_threshold.clamp(0.0, 1.0);
    let semantic_threshold = config.ai.embedding.threshold.clamp(0.0, 1.0);
    let should_check = if semantic_ready {
        semantic_threshold > 0.0
    } else {
        lexical_threshold > 0.0 && !avoid_replies.is_empty()
    };
    if should_check {
        let (worst_score, mode) = max_recent_similarity(
            client,
            config,
            &text,
            avoid_replies,
            input.avoid_vectors,
            policy,
        )
        .await;
        let threshold = match mode {
            SimilarityMode::Semantic => semantic_threshold,
            SimilarityMode::Lexical => lexical_threshold,
        };
        if threshold > 0.0 && worst_score >= threshold {
            log::info!(
                "AI 回复与近期回复相似度 {:.2}（{}），尝试重写一次",
                worst_score,
                mode.label()
            );
            let mut avoid_more = Vec::with_capacity(avoid_replies.len() + 1);
            avoid_more.push(text.clone());
            avoid_more.extend_from_slice(avoid_replies);
            let mut retry_messages = prompt::build_reply_messages(
                &input.prompt_input_with(&system_prompt, guard, &avoid_more),
            );
            retry_messages.push(ChatMessage::user(
                "上一版回复与历史回复过于相似，请换一种表达重写。只输出最终结果。",
            ));
            match call_with_fallback(client, config, &retry_messages, guard_on, policy).await {
                Ok((retry, retry_provider, retry_fallback)) => {
                    usage.add(retry.usage);
                    provider = retry_provider;
                    model = retry.model;
                    fallback_used = fallback_used || retry_fallback;
                    let retry_decision = if guard_on {
                        match parse_decision(&retry.text) {
                            Some(d) => Some(d),
                            None if prompt::extract_json_object(&retry.text).is_some() => None,
                            None => Some(plain_decision(&retry.text)),
                        }
                    } else {
                        Some(plain_decision(&retry.text))
                    };
                    if let Some(retry_decision) = retry_decision {
                        if can_skip(&retry_decision, guard) {
                            return Ok(AiReplyResult {
                                action: AiAction::Skip,
                                text: String::new(),
                                reason: if retry_decision.reason.is_empty() {
                                    "重写时模型判断不适合回复".into()
                                } else {
                                    retry_decision.reason
                                },
                                risk: retry_decision.risk,
                                confidence: retry_decision.confidence,
                                reviewed: true,
                                provider,
                                model,
                                usage,
                                fallback_used,
                                self_check_score: None,
                                dedupe_rewritten: false,
                                memory_used,
                            });
                        }
                        let retry_text = retry_decision.reply.trim();
                        if !retry_text.is_empty() && retry_text != text.as_str() {
                            text = retry_text.to_string();
                            dedupe_rewritten = true;
                        }
                    } else {
                        log::warn!("相似度重写返回的 JSON 无法解析，沿用原回复");
                    }
                }
                Err(e) => log::warn!("相似度重写失败，沿用原回复: {}", e),
            }
        }
    }

    // 发表前自检：让模型以审稿人视角给回复打分，低于阈值时直接采用改写版本
    let mut self_check_score = None;
    if config.reply.self_check.enabled {
        let check_messages =
            prompt::build_self_check_messages(&system_prompt, &input.comment.content, &text);
        match call_with_fallback(client, config, &check_messages, true, policy).await {
            Ok((checked, check_provider, check_fallback)) => {
                usage.add(checked.usage);
                provider = check_provider;
                model = checked.model;
                fallback_used = fallback_used || check_fallback;
                match parse_self_check(&checked.text) {
                    Some(draft) => {
                        let score = draft.score.round() as u32;
                        self_check_score = Some(score);
                        let floor = config.reply.self_check.min_score.min(100);
                        if score < floor && !draft.rewrite.is_empty() {
                            log::info!("回复自检 {} 分（低于 {}），采用改写版本", score, floor);
                            text = draft.rewrite;
                        } else {
                            log::debug!("回复自检 {} 分，问题: {:?}", score, draft.problems);
                        }
                    }
                    None => log::warn!("回复自检返回内容无法解析，沿用原回复"),
                }
            }
            Err(e) => log::warn!("回复自检失败，沿用原回复: {}", e),
        }
    }

    Ok(AiReplyResult {
        action: AiAction::Reply,
        text,
        reason: decision.reason,
        risk: decision.risk,
        confidence: decision.confidence,
        reviewed,
        provider,
        model,
        usage,
        fallback_used,
        self_check_score,
        dedupe_rewritten,
        memory_used,
    })
}

/// 测试指定 provider 的连接（不启用回退，避免测不出主 provider 的真实问题）
pub async fn test_connection(
    client: &reqwest::Client,
    config: &RawConfig,
    provider: AiProvider,
    policy: RetryPolicy,
) -> Result<AiTestResult> {
    // 连接测试只回答 OK，不应被思考模式/推理强度拖慢或占满 16 个输出 token
    let mut probe_config = config.clone();
    probe_config.deepseek.thinking = false;
    probe_config.openai.reasoning_effort.clear();

    let messages = prompt::build_test_messages();
    let mut options = options_for(&probe_config, provider, false);
    options.max_tokens = 16;
    options.temperature = 0.0;

    let started = std::time::Instant::now();
    let result = call_provider(client, &probe_config, provider, &messages, options, policy).await?;
    Ok(AiTestResult {
        provider: provider.label().to_string(),
        model: result.model,
        latency_ms: started.elapsed().as_millis() as u64,
        reply: result.text.trim().chars().take(80).collect(),
    })
}

/// 拉取某个 provider 的模型列表
pub async fn list_models(
    client: &reqwest::Client,
    config: &RawConfig,
    provider: AiProvider,
) -> Result<Vec<String>> {
    match provider {
        AiProvider::Ollama => ollama::list_models(&config.ollama.base_url).await,
        AiProvider::Deepseek => {
            let key = crate::deepseek::normalize_api_key(&config.deepseek.api_key);
            openai::list_models(client, &config.deepseek.base_url, &key).await
        }
        AiProvider::Openai => {
            openai::list_models(client, &config.openai.base_url, &config.openai.api_key).await
        }
    }
}

/// 每日预算是否已经用尽
pub fn budget_exhausted(config: &RawConfig, used_tokens: u64) -> bool {
    config.ai.daily_token_budget > 0 && used_tokens >= config.ai.daily_token_budget
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> AiGuardConfig {
        AiGuardConfig::default()
    }

    #[test]
    fn test_parse_json_decision() {
        let d = parse_decision(
            "~~~json\n{\"action\":\"skip\",\"reason\":\"广告\",\"risk\":\"spam\",\"confidence\":0.9,\"reply\":\"\"}\n~~~",
        )
        .expect("应解析");
        assert_eq!(d.action, "skip");
        assert_eq!(d.risk, "spam");
        assert!(can_skip(&d, &guard()));
    }

    #[test]
    fn test_low_confidence_skip_is_not_allowed() {
        let d = parse_decision(
            "{\"action\":\"skip\",\"risk\":\"spam\",\"confidence\":0.3,\"reply\":\"\"}",
        )
        .expect("应解析");
        assert!(!can_skip(&d, &guard()));
        assert!(rejection_reason(&d, &guard()).contains("置信度"));
    }

    #[test]
    fn test_skip_category_disabled_is_not_allowed() {
        let mut g = guard();
        g.skip_spam = false;
        let d = parse_decision(
            "{\"action\":\"skip\",\"risk\":\"spam\",\"confidence\":0.9,\"reply\":\"\"}",
        )
        .expect("应解析");
        assert!(!can_skip(&d, &g));
    }

    #[test]
    fn test_plain_text_fallback_is_reply() {
        let d = plain_decision("感谢支持");
        assert_eq!(d.action, "reply");
        assert_eq!(d.reply, "感谢支持");
    }

    #[test]
    fn test_parse_self_check_normalizes() {
        let draft = parse_self_check(
            "{\"score\": 55.4, \"problems\": [\"太短\"], \"rewrite\": \"  改写版  \"}",
        )
        .expect("应解析成功");
        assert!((draft.score - 55.4).abs() < 1e-9);
        assert_eq!(draft.problems, vec!["太短".to_string()]);
        assert_eq!(draft.rewrite, "改写版");
    }

    #[test]
    fn test_parse_self_check_rejects_garbage() {
        assert!(parse_self_check("这不是 JSON").is_none());
        assert!(parse_self_check("{\"score\": \"高分\"}").is_none());
        assert!(parse_self_check("{\"rewrite\": \"x\"}").is_some());
        let clamped = parse_self_check("{\"score\": 120}").expect("分数应被截断");
        assert!((clamped.score - 100.0).abs() < 1e-9);
        let negative = parse_self_check("{\"score\": -10}").expect("分数应被截断");
        assert!(negative.score.abs() < 1e-9);
    }

    #[test]
    fn test_similarity_mode_labels() {
        assert_eq!(SimilarityMode::Semantic.label(), "语义");
        assert_eq!(SimilarityMode::Lexical.label(), "字符");
    }

    #[test]
    fn test_budget_exhausted() {
        let mut cfg = RawConfig::default();
        cfg.ai.daily_token_budget = 1000;
        assert!(!budget_exhausted(&cfg, 999));
        assert!(budget_exhausted(&cfg, 1000));
        cfg.ai.daily_token_budget = 0;
        assert!(!budget_exhausted(&cfg, 999999));
    }
}
