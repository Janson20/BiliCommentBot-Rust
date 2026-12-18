/// 评论获取模块（主评论 + 楼中院子评论递归）
///
/// 对标 Python 版 `get_video_comments` + `get_comment_replies`。
///
/// 与 Python 版对齐的三个要点（早期端口有偏差）：
/// 1. **顺序**：主评论先入列表，其后才是它的子评论 —— 这样 `max_process`
///    的额度会先花在主评论上，而不是被楼中楼抢光。
/// 2. **去重**：用 `seen_ids` 跨页、跨楼层去重（B站分页会因新增评论而漂移，
///    同一条评论可能出现在两页里）。
/// 3. **深度**：传给递归的是 `max_reply_depth - 1`，与 Python 一致。
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::bvid;
use crate::rate_limiter::{self, RateLimiter, RetryPolicy};

/// B站评论接口返回的业务错误（如登录失效、风控、评论区关闭）。
///
/// 单独成类型，方便上层区分「接口业务错误」和网络/限流错误：
/// 前者不应计入连续失败次数并触发限流退避。
#[derive(Debug)]
pub struct CommentApiError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for CommentApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "B站评论接口返回错误: code={} message={}",
            self.code, self.message
        )
    }
}

impl std::error::Error for CommentApiError {}

const WBI_NAV_URL: &str = "https://api.bilibili.com/x/web-interface/nav";
const WBI_MAIN_URL: &str = "https://api.bilibili.com/x/v2/reply/wbi/main";
const WBI_MAIN_MODE: &str = "3";
const WBI_WEB_LOCATION: &str = "1315875";
const WBI_KEY_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const MIXIN_KEY_ENC_TAB: [usize; 64] = [
    46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35, 27, 43, 5, 49, 33, 9, 42, 19,
    29, 28, 14, 39, 12, 38, 41, 13, 37, 48, 7, 16, 24, 55, 40, 61, 26, 17, 0, 1, 60, 51, 30, 4,
    22, 25, 54, 21, 56, 59, 6, 63, 57, 62, 11, 36, 20, 34, 44, 52,
];

static WBI_KEY_CACHE: OnceLock<Mutex<Option<(String, Instant)>>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comment {
    pub comment_id: String,
    pub content: String,
    pub user: String,
    pub uid: String,
    /// B站时间戳（秒）
    pub ctime: i64,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub root_id: Option<String>,
    #[serde(default)]
    pub depth: u32,
    #[serde(default)]
    pub children: Vec<Comment>,
}

/// 从 JSON 值里取 ID 字符串。
///
/// 优先读 `*_str` 字段；数字形式走 `as_u64`/`as_i64`，避免超大整数被 serde_json
/// 解析成 f64 后 `to_string()` 变成 `1.23e18` 这种科学计数法。
fn json_id(value: &serde_json::Value) -> String {
    if let Some(s) = value.as_str() {
        return s.to_string();
    }
    if let Some(n) = value.as_u64() {
        return n.to_string();
    }
    if let Some(n) = value.as_i64() {
        return n.to_string();
    }
    String::new()
}

/// 取评论 ID：B站同时返回 `rpid`（数字）与 `rpid_str`（字符串），优先用后者
fn comment_id_of(item: &serde_json::Value) -> String {
    let via_str = json_id(&item["rpid_str"]);
    if !via_str.is_empty() {
        return via_str;
    }
    json_id(&item["rpid"])
}

/// 取用户 UID：优先 `mid_str`
fn uid_of(item: &serde_json::Value) -> String {
    let via_str = json_id(&item["member"]["mid_str"]);
    if !via_str.is_empty() {
        return via_str;
    }
    json_id(&item["member"]["mid"])
}

/// 带重试的 GET，返回响应文本；被限流/5xx 时抛出可重试错误。
async fn get_text_with_retry(
    client: &reqwest::Client,
    url: &str,
    params: &[(String, String)],
    cookie: &str,
    shutdown: &AtomicBool,
    label: &str,
    policy: RetryPolicy,
) -> Result<String> {
    policy
        .run_cancellable(
            label,
            || shutdown.load(Ordering::Relaxed),
            || async {
                let mut request = client
                    .get(url)
                    .query(params)
                    // 与网页版本的请求头保持一致。缺少 Referer/Accept 时，
                    // B站 风控有时会返回 HTML 拦截页（HTTP 200），解析 JSON 就会失败。
                    .header("Referer", "https://www.bilibili.com/")
                    .header("Origin", "https://www.bilibili.com")
                    .header("Accept", "application/json, text/plain, */*")
                    .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8");
                // 评论接口需要登录 Cookie 才能拿到完整评论；
                // 未登录时 B站 可能只返回少量数据，甚至返回空列表。
                if !cookie.trim().is_empty() {
                    request = request.header(reqwest::header::COOKIE, cookie);
                }
                let resp = request
                    .send()
                    .await
                    .map_err(|e| rate_limiter::retryable(format!("请求失败: {}", e), None))?;

                let status = resp.status();
                let retry_after = rate_limiter::parse_retry_after(resp.headers());
                let text = resp
                    .text()
                    .await
                    .map_err(|e| rate_limiter::retryable(format!("读取响应失败: {}", e), None))?;

                if rate_limiter::is_retryable_status(status)
                    || rate_limiter::is_bili_rate_limited_text(&text, status)
                {
                    return Err(rate_limiter::retryable(
                        format!(
                            "HTTP {} {}",
                            status.as_u16(),
                            text.chars().take(160).collect::<String>()
                        ),
                        retry_after,
                    ));
                }

                // 评论接口正常一定返回 JSON；风控拦截页/空响应（常见于 HTTP 200）
                // 也应当重试，而不是把 HTML 交给上层后显示成 code=-1。
                if serde_json::from_str::<serde_json::Value>(&text).is_err() {
                    return Err(rate_limiter::retryable(
                        format!(
                            "评论接口返回非 JSON 响应: {}",
                            text.chars().take(160).collect::<String>()
                        ),
                        retry_after,
                    ));
                }
                Ok(text)
            },
        )
        .await
}

fn wbi_cache() -> &'static Mutex<Option<(String, Instant)>> {
    WBI_KEY_CACHE.get_or_init(|| Mutex::new(None))
}

fn cached_wbi_key() -> Option<String> {
    let guard = wbi_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .as_ref()
        .filter(|(_, fetched_at)| fetched_at.elapsed() < WBI_KEY_TTL)
        .map(|(key, _)| key.clone())
}

fn clear_wbi_key_cache() {
    *wbi_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// 从 WBI 图片 URL 中取文件名（去掉扩展名），即 img_key/sub_key。
fn key_from_wbi_url(url: &str) -> Result<String> {
    let file = url.rsplit('/').next().unwrap_or(url);
    let key = file.split('.').next().unwrap_or("");
    if key.is_empty() {
        anyhow::bail!("无效的 WBI 密钥地址: {}", url);
    }
    Ok(key.to_string())
}

fn mixin_key_from(img_key: &str, sub_key: &str) -> Result<String> {
    let raw = format!("{}{}", img_key, sub_key);
    let bytes = raw.as_bytes();
    if bytes.len() < 64 {
        anyhow::bail!("WBI 密钥长度不足: {}", raw);
    }
    let mut out = Vec::with_capacity(32);
    for &idx in MIXIN_KEY_ENC_TAB.iter().take(32) {
        if idx >= bytes.len() {
            anyhow::bail!("WBI 密钥下标越界: {}", idx);
        }
        out.push(bytes[idx]);
    }
    String::from_utf8(out).context("WBI 密钥不是有效的 UTF-8")
}

/// 获取（并缓存）WBI 签名用的 mixin_key。
///
/// `/x/web-interface/nav` 在未登录时也可能返回 code=-101，但 `data.wbi_img`
/// 仍然会给出密钥，所以这里只解析 data，不要求 code==0。
async fn get_wbi_mixin_key(
    client: &reqwest::Client,
    cookie: &str,
    rate_limiter: &RateLimiter,
    shutdown: &AtomicBool,
    policy: RetryPolicy,
) -> Result<String> {
    if shutdown.load(Ordering::Relaxed) {
        return Err(rate_limiter::cancelled());
    }
    if let Some(key) = cached_wbi_key() {
        return Ok(key);
    }

    if !rate_limiter.wait_cancellable(shutdown).await {
        return Err(rate_limiter::cancelled());
    }
    let text = get_text_with_retry(
        client,
        WBI_NAV_URL,
        &[],
        cookie,
        shutdown,
        "获取WBI签名密钥",
        policy,
    )
    .await?;
    let json: serde_json::Value =
        serde_json::from_str(&text).context("解析 WBI 密钥响应失败")?;
    let img_url = json["data"]["wbi_img"]["img_url"]
        .as_str()
        .context("WBI 密钥响应缺少 img_url")?;
    let sub_url = json["data"]["wbi_img"]["sub_url"]
        .as_str()
        .context("WBI 密钥响应缺少 sub_url")?;
    let mixin_key = mixin_key_from(&key_from_wbi_url(img_url)?, &key_from_wbi_url(sub_url)?)?;

    *wbi_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some((mixin_key.clone(), Instant::now()));
    Ok(mixin_key)
}

fn sign_wbi_params(
    mut params: Vec<(String, String)>,
    mixin_key: &str,
) -> Vec<(String, String)> {
    let wts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string();
    params.push(("wts".to_string(), wts));
    params.sort_by(|a, b| a.0.cmp(&b.0));

    let query = params
        .iter()
        .map(|(key, value)| {
            let filtered: String = value
                .chars()
                .filter(|c| !matches!(c, '!' | '\'' | '(' | ')' | '*'))
                .collect();
            format!(
                "{}={}",
                urlencoding::encode(key),
                urlencoding::encode(&filtered)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    let w_rid = format!("{:x}", md5::compute(format!("{}{}", query, mixin_key)));
    params.push(("w_rid".to_string(), w_rid));
    params
}

/// 获取视频所有评论（含楼中楼子评论）
///
/// 主评论使用网页端当前的 `/x/v2/reply/wbi/main` WBI 签名游标分页接口。
/// 旧的 `/x/v2/reply` 只返回 3 条主评论；未签名的 `/x/v2/reply/main` 在风控下
/// 也可能返回 HTML/空响应，因此这里走网页实际使用的签名接口。
#[allow(clippy::too_many_arguments)]
pub async fn get_video_comments(
    client: &reqwest::Client,
    bvid: &str,
    cookie: &str,
    rate_limiter: &RateLimiter,
    shutdown: &AtomicBool,
    max_pages: u32,
    chained_reply: bool,
    max_reply_depth: u32,
    policy: RetryPolicy,
) -> Result<Vec<Comment>> {
    let aid = bvid::bvid_to_aid(bvid).ok_or_else(|| anyhow::anyhow!("无法转换BVID: {}", bvid))?;
    if max_pages == 0 {
        return Ok(Vec::new());
    }
    if shutdown.load(Ordering::Relaxed) {
        return Err(rate_limiter::cancelled());
    }

    let mut mixin_key = get_wbi_mixin_key(client, cookie, rate_limiter, shutdown, policy).await?;
    let mut all_comments: Vec<Comment> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut page = 1u32;
    let mut pagination_offset = String::new();
    let mut wbi_key_refreshed = false;

    while page <= max_pages {
        if shutdown.load(Ordering::Relaxed) {
            return Err(rate_limiter::cancelled());
        }
        let pagination_str =
            serde_json::json!({"offset": pagination_offset.as_str()}).to_string();
        let params = sign_wbi_params(
            vec![
                ("type".to_string(), "1".to_string()),
                ("oid".to_string(), aid.clone()),
                ("mode".to_string(), WBI_MAIN_MODE.to_string()),
                ("pagination_str".to_string(), pagination_str),
                ("plat".to_string(), "1".to_string()),
                ("web_location".to_string(), WBI_WEB_LOCATION.to_string()),
            ],
            &mixin_key,
        );

        if !rate_limiter.wait_cancellable(shutdown).await {
            return Err(rate_limiter::cancelled());
        }
        let text = match get_text_with_retry(
            client,
            WBI_MAIN_URL,
            &params,
            cookie,
            shutdown,
            &format!("获取评论第{}页", page),
            policy,
        )
        .await
        {
            Ok(t) => t,
            Err(e) => {
                if rate_limiter::is_cancelled(&e) || shutdown.load(Ordering::Relaxed) {
                    return Err(rate_limiter::cancelled());
                }
                // 单页失败不该丢掉之前已经拿到的评论
                log::error!("获取评论第{}页失败: {}", page, e);
                if all_comments.is_empty() {
                    return Err(e).context("获取评论请求失败");
                }
                break;
            }
        };

        let json: serde_json::Value =
            serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
        let code = json["code"].as_i64().unwrap_or(-1);

        // WBI 密钥会轮换，签名失效时刷新一次密钥再重试当前页。
        if code == -403 && !wbi_key_refreshed {
            clear_wbi_key_cache();
            match get_wbi_mixin_key(client, cookie, rate_limiter, shutdown, policy).await {
                Ok(key) => {
                    mixin_key = key;
                    wbi_key_refreshed = true;
                    continue;
                }
                Err(e) => {
                    if rate_limiter::is_cancelled(&e) || shutdown.load(Ordering::Relaxed) {
                        return Err(rate_limiter::cancelled());
                    }
                    if all_comments.is_empty() {
                        return Err(e).context("刷新 WBI 签名密钥失败");
                    }
                    log::warn!(
                        "刷新 WBI 签名密钥失败: {:#}，保留已获取的 {} 条评论",
                        e,
                        all_comments.len()
                    );
                    break;
                }
            }
        }

        if code != 0 {
            let err = json["message"].as_str().unwrap_or("");
            if all_comments.is_empty() {
                // 不能静默当作「没有评论」：登录失效、风控等都会走到这里，
                // 把真实原因抛给上层日志和界面。
                let message = if err.is_empty() {
                    format!(
                        "响应: {}",
                        text.chars().take(160).collect::<String>()
                    )
                } else {
                    err.to_string()
                };
                return Err(anyhow::Error::new(CommentApiError {
                    code,
                    message,
                }));
            }
            log::warn!(
                "B站评论接口返回错误: code={} message={}，停止翻页，保留已获取的 {} 条评论",
                code,
                err,
                all_comments.len()
            );
            break;
        }

        let data = &json["data"];
        let Some(replies) = data["replies"].as_array() else {
            break;
        };
        if replies.is_empty() {
            break;
        }

        for r in replies {
            if shutdown.load(Ordering::Relaxed) {
                return Err(rate_limiter::cancelled());
            }
            let main_id = comment_id_of(r);
            if main_id.is_empty() || !seen_ids.insert(main_id.clone()) {
                continue;
            }

            let mut main_comment = Comment {
                comment_id: main_id.clone(),
                content: r["content"]["message"].as_str().unwrap_or("").to_string(),
                user: r["member"]["uname"].as_str().unwrap_or("").to_string(),
                uid: uid_of(r),
                ctime: r["ctime"].as_i64().unwrap_or(0),
                parent_id: None,
                root_id: None,
                depth: 0,
                children: Vec::new(),
            };

            // 先取子评论，再按 [主评论, 子评论...] 的顺序写入列表：
            // 与 Python 一致，保证 max_process 的额度优先用在主评论上，
            // 而不是被楼中楼抢光。
            let mut children = Vec::new();
            // rcount=0 时不再为空线程多发一次子评论请求。
            // 字段缺失时保守地照常请求。
            let has_children = r["rcount"]
                .as_u64()
                .map(|n| n > 0)
                .unwrap_or(true);
            if chained_reply && max_reply_depth > 0 && has_children {
                // Python 传的是 max_reply_depth - 1
                let depth_budget = max_reply_depth.saturating_sub(1);
                match get_replies_recursive(
                    client,
                    aid.clone(),
                    main_id.clone(),
                    1,
                    depth_budget,
                    max_pages,
                    &mut seen_ids,
                    cookie,
                    rate_limiter,
                    shutdown,
                    policy,
                )
                .await
                {
                    Ok(items) => children = items,
                    Err(e) if rate_limiter::is_cancelled(&e) => {
                        return Err(rate_limiter::cancelled());
                    }
                    Err(_) => {}
                }
                if !children.is_empty() {
                    log::debug!("评论 {} 有 {} 条子评论", main_id, children.len());
                }
            }

            main_comment.children = children.clone();
            all_comments.push(main_comment);
            all_comments.extend(children);
        }

        // WBI 游标分页：下一页 offset 来自 pagination_reply.next_offset。
        let cursor = &data["cursor"];
        if cursor["is_end"].as_bool().unwrap_or(false) {
            break;
        }
        let next_offset = cursor["pagination_reply"]["next_offset"]
            .as_str()
            .unwrap_or("");
        if next_offset.is_empty() || next_offset == pagination_offset.as_str() {
            break;
        }
        pagination_offset = next_offset.to_string();
        page += 1;
    }

    if chained_reply {
        let main_count = all_comments.iter().filter(|c| c.depth == 0).count();
        log::info!(
            "共获取 {} 条主评论和 {} 条子评论",
            main_count,
            all_comments.len() - main_count
        );
    }

    Ok(all_comments)
}

/// 递归获取子评论（使用 Box::pin 解决 async 递归问题）
#[allow(clippy::too_many_arguments)]
fn get_replies_recursive<'a>(
    client: &'a reqwest::Client,
    aid: String,
    root_id: String,
    current_depth: u32,
    max_depth: u32,
    max_pages: u32,
    seen_ids: &'a mut HashSet<String>,
    cookie: &'a str,
    rate_limiter: &'a RateLimiter,
    shutdown: &'a AtomicBool,
    policy: RetryPolicy,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<Comment>>> + Send + 'a>> {
    Box::pin(async move {
        if current_depth > max_depth {
            return Ok(Vec::new());
        }

        let mut all: Vec<Comment> = Vec::new();
        let mut pn = 1u32;

        while pn <= max_pages {
            if shutdown.load(Ordering::Relaxed) {
                return Err(rate_limiter::cancelled());
            }
            let params = vec![
                ("type".to_string(), "1".to_string()),
                ("oid".to_string(), aid.clone()),
                ("root".to_string(), root_id.clone()),
                ("pn".to_string(), pn.to_string()),
                ("ps".to_string(), "10".to_string()),
            ];

            if !rate_limiter.wait_cancellable(shutdown).await {
                return Err(rate_limiter::cancelled());
            }
            let text = match get_text_with_retry(
                client,
                "https://api.bilibili.com/x/v2/reply/reply",
                &params,
                cookie,
                shutdown,
                &format!("获取子评论 root={}", root_id),
                policy,
            )
            .await
            {
                Ok(t) => t,
                Err(e) => {
                    if rate_limiter::is_cancelled(&e) || shutdown.load(Ordering::Relaxed) {
                        return Err(rate_limiter::cancelled());
                    }
                    log::warn!("获取子评论失败 root={}: {}", root_id, e);
                    break;
                }
            };

            let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            if json["code"].as_i64().unwrap_or(-1) != 0 {
                break;
            }

            let Some(replies) = json["data"]["replies"].as_array() else {
                break;
            };
            if replies.is_empty() {
                break;
            }

            let raw_len = replies.len();
            for r in replies {
                if shutdown.load(Ordering::Relaxed) {
                    return Err(rate_limiter::cancelled());
                }
                let child_id = comment_id_of(r);
                if child_id.is_empty() || !seen_ids.insert(child_id.clone()) {
                    continue;
                }

                let mut child = Comment {
                    comment_id: child_id.clone(),
                    content: r["content"]["message"].as_str().unwrap_or("").to_string(),
                    user: r["member"]["uname"].as_str().unwrap_or("").to_string(),
                    uid: uid_of(r),
                    ctime: r["ctime"].as_i64().unwrap_or(0),
                    parent_id: Some(root_id.clone()),
                    root_id: Some(root_id.clone()),
                    depth: current_depth,
                    children: Vec::new(),
                };

                // 楼中楼回复在 B站 是平铺在根评论下的；子项没有下一层回复时，
                // 不再对每个子评论递归发请求。
                let has_nested = r["rcount"]
                    .as_u64()
                    .map(|n| n > 0)
                    .unwrap_or(false);
                if current_depth < max_depth && has_nested {
                    match get_replies_recursive(
                        client,
                        aid.clone(),
                        child_id.clone(),
                        current_depth + 1,
                        max_depth,
                        max_pages,
                        seen_ids,
                        cookie,
                        rate_limiter,
                        shutdown,
                        policy,
                    )
                    .await
                    {
                        Ok(items) => child.children = items,
                        Err(e) if rate_limiter::is_cancelled(&e) => {
                            return Err(rate_limiter::cancelled());
                        }
                        Err(_) => {}
                    }
                }

                all.push(child);
            }

            let count = json["data"]["page"]["count"].as_u64();
            match count {
                Some(count) => {
                    if count <= (pn as u64) * 10 {
                        break;
                    }
                }
                None => {
                    if raw_len < 10 {
                        break;
                    }
                }
            }
            pn += 1;
        }

        Ok(all)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_comment_id_prefers_str_field() {
        let item = json!({"rpid": 12345678901234567890u64, "rpid_str": "12345678901234567890"});
        assert_eq!(comment_id_of(&item), "12345678901234567890");
    }

    #[test]
    fn test_comment_id_falls_back_to_number() {
        let item = json!({"rpid": 42});
        assert_eq!(comment_id_of(&item), "42");
    }

    #[test]
    fn test_comment_id_never_scientific_notation() {
        // 走数字分支时必须用整数格式化，不能出现 1.2e18
        let item = json!({"rpid": 1234567890123456789u64});
        let id = comment_id_of(&item);
        assert!(!id.contains('e') && !id.contains('E'), "id={}", id);
        assert!(id.chars().all(|c| c.is_ascii_digit()), "id={}", id);
    }

    #[test]
    fn test_uid_prefers_mid_str() {
        let item = json!({"member": {"mid": 7, "mid_str": "7"}});
        assert_eq!(uid_of(&item), "7");
        let item2 = json!({"member": {"mid": 12345}});
        assert_eq!(uid_of(&item2), "12345");
    }

    #[test]
    fn test_json_id_empty_when_missing() {
        assert_eq!(json_id(&json!(null)), "");
        assert_eq!(json_id(&json!({"a": 1})), "");
    }

    #[test]
    fn test_wbi_mixin_key_known_example() {
        let img_key = "7cd084941338484aae1ad9425b84077c";
        let sub_key = "4932caff0ff746eab6f01bf08b70ac45";
        assert_eq!(
            mixin_key_from(img_key, sub_key).expect("应能生成 mixin_key"),
            "ea1db124af3c7062474693fa704f4ff8"
        );
    }

    #[test]
    fn test_key_from_wbi_url() {
        assert_eq!(
            key_from_wbi_url(
                "https://i0.hdslb.com/bfs/wbi/7cd084941338484aae1ad9425b84077c.png"
            )
            .unwrap(),
            "7cd084941338484aae1ad9425b84077c"
        );
    }
}
