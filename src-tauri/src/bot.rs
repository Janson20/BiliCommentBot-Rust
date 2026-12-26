/// 机器人主循环 — 评论处理编排器
///
/// 整合所有业务模块：频率控制、视频获取、评论获取、AI生成、回复、点赞
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock, broadcast};

use crate::ai::{self, AiAction};
use crate::comment_fetcher::{self, Comment};
use crate::config::{
    AppConfig, KeywordFilterConfig, LengthFilterConfig, RawConfig, ReplyConfig, UserFilterConfig,
};
use crate::cookie::CookieManager;
use crate::history::HistoryManager;
use crate::http_client;
use crate::paths;
use crate::prompt::MemoryExchange;
use crate::rate_limiter::{self, RateLimiter, RetryPolicy};
use crate::reply;
use crate::video_fetcher::{self, VideoInfo};

/// 日志条目（推送到前端）
#[derive(Debug, Clone, serde::Serialize)]
pub struct LogEntry {
    pub time: String,
    pub level: String,
    pub msg: String,
}

/// 统计信息
#[derive(Debug, Clone, serde::Serialize)]
pub struct BotStats {
    pub running: bool,
    pub total_replied: u64,
    pub start_time: Option<String>,
    pub last_check: Option<String>,
    pub consecutive_failures: u32,
}

/// 事件消息（前端可接收的推送事件类型）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "type")]
pub enum BotEvent {
    #[serde(rename = "log")]
    Log(LogEntry),
    #[serde(rename = "stats")]
    Stats(BotStats),
    #[serde(rename = "video_list")]
    VideoList { count: usize, videos: Vec<VideoInfo> },
    #[serde(rename = "status")]
    Status { running: bool },
    /// 需要用户处理的问题（Cookie 失效、连续失败等），前端显示醒目横幅。
    ///
    /// 没有它的话，Cookie 过期后机器人会**静默**失败一整晚，只有翻日志才发现。
    #[serde(rename = "alert")]
    Alert {
        /// "error" | "warning"
        level: String,
        title: String,
        message: String,
    },
}

/// B站 评论的长度上限（按字符计），超出会被服务端拒绝，因此这里主动截断
pub const MAX_REPLY_CHARS: usize = 1000;

/// 单个视频从抓评论到处理完成的总超时（秒）
const PER_VIDEO_TIMEOUT_SECS: u64 = 600;

/// 连续失败达到该次数时提醒用户
const FAILURE_ALERT_THRESHOLD: u32 = 5;

/// 机器人共享状态（线程安全，Arc 包裹供 Tauri State + 后台任务共享）
pub struct BotState {
    pub config: RwLock<RawConfig>,
    /// 与 Tauri 命令共享的配置管理器：自动刷新 Cookie 后同步写回 config.toml，
    /// 避免重启时旧 config.toml 覆盖掉刚刷新成功的 Cookie 文件。
    pub app_config: AppConfig,
    pub history: Mutex<HistoryManager>,
    pub cookie_manager: Mutex<CookieManager>,
    pub running: AtomicBool,
    pub start_time: Mutex<Option<String>>,
    pub last_check: Mutex<Option<String>>,
    pub event_tx: broadcast::Sender<BotEvent>,
    /// 通知主循环热更新配置
    pub reload_tx: broadcast::Sender<RawConfig>,
    pub shutdown: AtomicBool,
    /// 手动触发下一轮检查的信号
    pub manual_trigger: AtomicBool,
    pub rate_limiter: RateLimiter,
    /// 历史数据库是否可用；不可用时拒绝启动机器人（避免重复回复）
    pub history_available: bool,
    /// 上次检查 Cookie 状态的时间，用于 `cookie_refresh_interval` 节流
    pub last_cookie_check: Mutex<Option<Instant>>,
    /// 最近一次「AI 日预算用尽」提醒的日期（同一天只提醒一次）
    pub ai_budget_alert_day: Mutex<Option<String>>,
    /// 串行化启动/停止状态切换，避免并发启动或停止请求被覆盖
    pub lifecycle_lock: std::sync::Mutex<()>,
    /// 串行化 `state.config` 与 `app_config` 的配置更新与落盘
    pub config_update_lock: Mutex<()>,
}

impl BotState {
    pub fn send_log(&self, level: &str, msg: &str) {
        // 同时写进日志文件 —— 正式版没有控制台，文件是唯一的排查手段
        match level {
            "ERROR" => log::error!("{}", msg),
            "WARN" => log::warn!("{}", msg),
            "DEBUG" => log::debug!("{}", msg),
            _ => log::info!("{}", msg),
        }

        let entry = LogEntry {
            time: chrono::Local::now().format("%H:%M:%S").to_string(),
            level: level.to_string(),
            msg: msg.to_string(),
        };
        let _ = self.event_tx.send(BotEvent::Log(entry));
    }

    pub async fn send_stats(&self, total_replied: u64, consecutive_failures: u32) {
        let stats = BotStats {
            running: self.running.load(Ordering::Relaxed),
            total_replied,
            start_time: self.start_time.lock().await.clone(),
            last_check: self.last_check.lock().await.clone(),
            consecutive_failures,
        };
        let _ = self.event_tx.send(BotEvent::Stats(stats));
    }

    /// 推送一条需要用户注意的提醒（同时写日志），前端会显示横幅
    pub fn send_alert(&self, level: &str, title: &str, message: &str) {
        if level == "error" {
            log::error!("[提醒] {} — {}", title, message);
        } else {
            log::warn!("[提醒] {} — {}", title, message);
        }
        let _ = self.event_tx.send(BotEvent::Alert {
            level: level.to_string(),
            title: title.to_string(),
            message: message.to_string(),
        });
    }

    /// 更新 B站登录凭证并同时同步内存配置与 config.toml。
    ///
    /// 在 `config_update_lock` 内基于 `AppConfig` 的最新配置合并写入，
    /// 避免自动刷新用旧快照覆盖用户刚保存的其他配置项。
    pub async fn apply_credential_update(
        &self,
        cookie: &str,
        refresh_token: &str,
        uid: Option<&str>,
    ) -> Result<RawConfig, String> {
        let _guard = self.config_update_lock.lock().await;
        let result = self.app_config.update(|cfg| {
            cfg.bilibili.cookie = cookie.to_string();
            cfg.bilibili.refresh_token = refresh_token.to_string();
            if let Some(uid) = uid {
                cfg.bilibili.uid = uid.to_string();
            }
        });
        match result {
            Ok(cfg) => {
                *self.config.write().await = cfg.clone();
                Ok(cfg)
            }
            Err(e) => {
                // 落盘失败时仍然同步内存，保证本次运行继续使用新凭证
                let mut cfg = self.config.write().await;
                cfg.bilibili.cookie = cookie.to_string();
                cfg.bilibili.refresh_token = refresh_token.to_string();
                if let Some(uid) = uid {
                    cfg.bilibili.uid = uid.to_string();
                }
                Err(e.to_string())
            }
        }
    }
}

// ════════════════════════════════════════════════════════════════
//  启动 / 停止
// ════════════════════════════════════════════════════════════════

/// 启动机器人。**命令与开机自启共用**这一入口，避免两处逻辑漂移。
pub fn try_start(state: &Arc<BotState>) -> Result<(), String> {
    let _lifecycle = state
        .lifecycle_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.running.load(Ordering::Acquire) {
        return Err("机器人已在运行中".into());
    }
    if !state.history_available {
        return Err(
            "历史数据库不可用，已拒绝启动：无法去重会导致重复回复。请检查数据目录是否可写，然后重启程序。"
                .into(),
        );
    }
    // 未同意当前版本的用户协议 / 隐私政策时不允许启动（界面与托盘入口都经过这里）
    if state.app_config.get().app.agreement_version < crate::config::CURRENT_AGREEMENT_VERSION {
        return Err("尚未同意《用户协议》与《隐私政策》，请先在主界面阅读并同意后再启动。".into());
    }

    // 锁内再次确认并原子置位，防止 UI 与托盘并发启动出两个主循环
    if state
        .running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("机器人已在运行中".into());
    }
    state.shutdown.store(false, Ordering::Release);
    start_bot(state.clone());
    let _ = state.event_tx.send(BotEvent::Status { running: true });
    state.send_log("INFO", "机器人已启动");
    Ok(())
}

/// 启动机器人后台任务
///
/// ⚠️ 必须用 `tauri::async_runtime::spawn` 而不是 `tokio::spawn`：
/// 这个函数会被**非异步上下文**调用 —— 启动时的自动运行（`tauri::Builder::setup`）
/// 与托盘菜单回调都跑在主线程上，那里没有活动的 Tokio runtime，
/// `tokio::spawn` 会直接 panic（"there is no reactor running"）。
/// Tauri 的 async_runtime 持有自己的 runtime 句柄，因此在任何线程都能安全 spawn。
pub fn start_bot(state: Arc<BotState>) {
    tauri::async_runtime::spawn(async move {
        bot_main_loop(state).await;
    });
}

/// 单轮处理的全局预算（对标 Python：`max_process` 是**每轮所有视频合计**的上限，
/// 而不是每个视频各算一份 —— 否则有 N 个视频时一轮就可能发出 N 倍回复）。
struct RoundBudget {
    max_process: u32,
    processed: u32,
}

impl RoundBudget {
    fn new(max_process: u32) -> Self {
        Self {
            max_process,
            processed: 0,
        }
    }

    fn exhausted(&self) -> bool {
        self.processed >= self.max_process
    }

    fn consume(&mut self) {
        self.processed += 1;
    }
}

async fn bot_main_loop(state: Arc<BotState>) {
    *state.start_time.lock().await = Some(
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    );

    let http_client = reqwest::Client::builder()
        .cookie_store(true)
        .gzip(true)
        .deflate(true)
        .brotli(true)
        .timeout(std::time::Duration::from_secs(30))
        .user_agent(http_client::random_web_ua())
        .build()
        .expect("Failed to build HTTP client");

    let mut reload_rx = state.reload_tx.subscribe();

    let mut round = 0u64;

    loop {
        if state.shutdown.load(Ordering::Relaxed) {
            state.send_log("INFO", "收到退出信号，主循环结束");
            break;
        }

        round += 1;
        state.send_log("DEBUG", &format!("==== 第 {} 轮检查开始 ====", round));

        // 检查配置热更新：排空所有待处理消息，避免短时间内多次保存导致
        // rate_limiter 用到过期配置。实际生效的配置统一从 AppConfig 读取最新值，
        // 防止通道里排队的旧消息覆盖后台刚同步的 Cookie 等字段。
        let mut has_reload = false;
        while reload_rx.try_recv().is_ok() {
            has_reload = true;
        }
        if has_reload {
            let _guard = state.config_update_lock.lock().await;
            let new_config = state.app_config.get();
            let rl = &new_config.rate_limit;
            state.rate_limiter.reconfigure(
                rl.min_request_interval,
                rl.max_retries,
                rl.retry_delay,
            );
            // 日志配置同样热更新（级别 / 文件 / 是否输出到控制台）
            crate::logger::apply(&new_config.logging);
            *state.config.write().await = new_config.clone();
            state.send_log("INFO", &format!(
                "配置已热更新: AI={:?}, reply_enabled={}, check_interval={}s, max_process={}",
                new_config.ai.provider,
                new_config.reply.enabled,
                new_config.bilibili.check_interval,
                new_config.reply.max_process,
            ));
        }

        let config = state.config.read().await.clone();
        let policy = state.rate_limiter.retry_policy();

        state.send_log("DEBUG", &format!(
            "当前配置: AI={:?}, reply_enabled={}, max_process={}, dry_run={}, check_interval={}s",
            config.ai.provider, config.reply.enabled, config.reply.max_process, config.reply.dry_run, config.bilibili.check_interval
        ));

        *state.last_check.lock().await = Some(
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        );

        // ── 自动回复总开关 ──
        // 之前这个开关只被写进日志、从未真正生效：用户关掉「启用自动回复」
        // 之后机器人依然在公开发布回复。
        if !config.reply.enabled {
            state.send_log("INFO", "⛔ 「启用自动回复」已关闭，本轮跳过评论处理");
            state
                .send_stats(
                    state.history.lock().await.total_replied(),
                    state.rate_limiter.failure_count(),
                )
                .await;
            if wait_for_next_round(&state, &mut reload_rx, config.bilibili.check_interval, round)
                .await
            {
                break;
            }
            continue;
        }

        // ── Cookie 自动刷新（按 cookie_refresh_interval 节流）──
        // 未节流时每一轮都会去敲 passport 接口，25 秒的检查间隔意味着
        // 每天 3000+ 次无谓请求，白白增加风控暴露。
        if config.bilibili.auto_refresh_cookie {
            let interval_secs = config.bilibili.cookie_refresh_interval.max(1) * 60;
            let due = {
                let last = state.last_cookie_check.lock().await;
                match *last {
                    None => true,
                    Some(t) => t.elapsed() >= Duration::from_secs(interval_secs),
                }
            };

            if due {
                let mut cm = state.cookie_manager.lock().await;
                let refresh_result = cm.auto_refresh_if_needed().await;
                let refreshed_now = matches!(&refresh_result, Ok((true, _)));
                match refresh_result {
                    Ok((refreshed, msg)) => {
                        if refreshed {
                            state.send_log("INFO", &format!("Cookie已自动刷新: {}", msg));
                        } else {
                            log::debug!("Cookie 状态检查: {}", msg);
                        }
                    }
                    Err(e) => log::warn!("Cookie 状态检查失败: {}", e),
                }
                let _ = cm.save_to_file(&paths::cookie_file());
                let refreshed_cookie = cm.get_cookie_str();
                let refreshed_token = cm.refresh_token.clone();
                drop(cm);
                // 自动刷新成功后同步回 config.toml 与内存配置；否则重启时
                // 启动流程会用 config.toml 里的旧 Cookie 覆盖刚刷新的文件。
                if refreshed_now {
                    if let Err(e) = state
                        .apply_credential_update(&refreshed_cookie, &refreshed_token, None)
                        .await
                    {
                        log::warn!("自动刷新 Cookie 后保存配置失败: {}", e);
                    }
                }
                *state.last_cookie_check.lock().await = Some(Instant::now());
            } else {
                log::debug!(
                    "Cookie 状态检查未到间隔（{} 分钟），跳过",
                    config.bilibili.cookie_refresh_interval
                );
            }
        }

        // ── 视频列表 ──
        // 指定了 only_bvid 时直接锁定该视频，不再拉取整个投稿列表
        // （对标 Python：only_bvid 是「目标」而不是「过滤器」，
        //  因此不需要配置 uid，也不会因为视频不在列表里而静默什么都不做）
        let videos = if !config.reply.only_bvid.trim().is_empty() {
            let bvid = config.reply.only_bvid.trim();
            if !crate::bvid::is_valid_bvid(bvid) {
                state.send_log("ERROR", &format!("only_bvid 不是合法的 BVID: {}", bvid));
                Vec::new()
            } else {
                state.send_log("INFO", &format!("已指定视频 {}，跳过投稿列表抓取", bvid));
                let info = VideoInfo {
                    bvid: bvid.to_string(),
                    title: format!("指定视频({})", bvid),
                    desc: String::new(),
                    play: 0,
                    comment: 0,
                };
                let _ = state.event_tx.send(BotEvent::VideoList {
                    count: 1,
                    videos: vec![info.clone()],
                });
                vec![info]
            }
        } else {
            match video_fetcher::get_video_list(
                &http_client,
                &config.bilibili.uid,
                config.bilibili.max_video_pages,
                &paths::resolve(&config.video_cache.cache_file),
                config.video_cache.expire_time,
                policy,
            )
            .await
            {
                Ok(v) => {
                    let count = v.len();
                    state.send_log("INFO", &format!("获取到 {} 个视频", count));
                    let _ = state.event_tx.send(BotEvent::VideoList {
                        count,
                        videos: v.clone(),
                    });
                    v
                }
                Err(e) => {
                    state.send_log("ERROR", &format!("获取视频列表失败: {:#}", e));
                    state.rate_limiter.record_failure();
                    if wait_for_next_round(
                        &state,
                        &mut reload_rx,
                        config.bilibili.check_interval,
                        round,
                    )
                    .await
                    {
                        break;
                    }
                    continue;
                }
            }
        };

        // 每轮共享一个预算（跨视频累计）
        let mut budget = RoundBudget::new(config.reply.max_process);
        let mut videos_checked = 0u32;

        for video in &videos {
            if state.shutdown.load(Ordering::Relaxed) {
                // 不能直接 return：必须让外层循环走到统一退出清理，
                // 否则 running 会永远保持 true，界面卡在运行中且无法重新启动。
                break;
            }
            if budget.exhausted() {
                state.send_log(
                    "INFO",
                    &format!(
                        "已达到 max_process={} 的每轮上限，停止处理剩余视频",
                        budget.max_process
                    ),
                );
                break;
            }

            videos_checked += 1;
            state.send_log("INFO", &format!(
                "==== [{}/{}] 检查视频: {} ({}) ====",
                videos_checked, videos.len(), video.title, video.bvid
            ));

            // 单个视频整体超时，防止任何环节卡死整个机器人。
            // 评论翻页与 AI 调用都受各自的超时/频率限制约束，这里留足余量：
            // 10 条评论的 AI 生成 + 回复延时 + 翻页等待很容易超过 2 分钟。
            let video_result = tokio::time::timeout(
                std::time::Duration::from_secs(PER_VIDEO_TIMEOUT_SECS),
                async {
                    // 评论接口必须带上登录 Cookie，否则 B站 未登录态会限制返回
                    // （常见表现：只能拿到极少评论，甚至返回空列表被误判为「无评论」）。
                    let comment_cookie = state.cookie_manager.lock().await.get_cookie_str();
                    state.send_log("DEBUG", &format!("请求评论: {} 页数上限={}", video.bvid, config.bilibili.max_comment_pages));
                    match comment_fetcher::get_video_comments(
                        &http_client,
                        &video.bvid,
                        &comment_cookie,
                        &state.rate_limiter,
                        &state.shutdown,
                        config.bilibili.max_comment_pages,
                        config.reply.chained_reply_enabled,
                        config.reply.max_reply_depth,
                        policy,
                    )
                    .await
                    {
                        Ok(comments) => {
                            let total = comments.len();
                            state.send_log("INFO", &format!("视频 {} 获取到 {} 条评论（含楼中楼）", video.bvid, total));
                            process_comments(
                                &state,
                                &http_client,
                                &config,
                                video,
                                &comments,
                                policy,
                                &mut budget,
                            )
                            .await;
                        }
                        Err(e) => {
                            if rate_limiter::is_cancelled(&e)
                                || state.shutdown.load(Ordering::Relaxed)
                            {
                                state.send_log(
                                    "INFO",
                                    &format!("收到停止请求，已取消获取评论 [{}]", video.bvid),
                                );
                            } else {
                                state.send_log(
                                    "ERROR",
                                    &format!("获取评论失败 [{}]: {:#}", video.bvid, e),
                                );
                                // 接口业务错误（登录失效/风控/评论区关闭）不是网络抖动，
                                // 不计入连续失败，避免误触发限流退避和风控告警。
                                if e.downcast_ref::<comment_fetcher::CommentApiError>().is_none()
                                {
                                    state.rate_limiter.record_failure();
                                }
                            }
                        }
                    }
                },
            )
            .await;

            if video_result.is_err() {
                state.send_log(
                    "WARN",
                    &format!(
                        "视频 {} 处理超时（{}秒），跳过该视频",
                        video.bvid, PER_VIDEO_TIMEOUT_SECS
                    ),
                );
            }
        }

        // 连续失败达到阈值时提醒用户（每轮至多一次，避免刷屏）
        let failures = state.rate_limiter.failure_count();
        if failures >= FAILURE_ALERT_THRESHOLD {
            state.send_alert(
                "warning",
                "连续请求失败",
                &format!(
                    "已连续失败 {} 次，可能触发了 B站 的频率限制或被风控。\
                     建议调大「最小请求间隔」，或稍后再试。",
                    failures
                ),
            );
        }

        // 等待下次检查
        state.send_stats(
            state.history.lock().await.total_replied(),
            failures,
        ).await;
        state.send_log("INFO", &format!(
            "==== 第 {} 轮完成（本轮回复 {} 条） 等待 {} 秒 ====",
            round,
            budget.processed,
            config.bilibili.check_interval.max(1)
        ));

        if wait_for_next_round(&state, &mut reload_rx, config.bilibili.check_interval, round).await
        {
            break;
        }
    }

    let total = state.history.lock().await.total_replied();
    {
        let _lifecycle = state
            .lifecycle_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.running.store(false, Ordering::Release);
        let _ = state.event_tx.send(BotEvent::Status { running: false });
    }
    // 停止请求不再由命令层立即清掉 running，循环退出时统一推一次统计，
    // 让前端在真正停止后刷新状态。
    state
        .send_stats(total, state.rate_limiter.failure_count())
        .await;
    state.send_log("INFO", "机器人主循环已退出");
}

/// 等待下一轮。返回 `true` 表示应当退出主循环。
async fn wait_for_next_round(
    state: &Arc<BotState>,
    reload_rx: &mut broadcast::Receiver<RawConfig>,
    interval: u64,
    _round: u64,
) -> bool {
    let interval = interval.max(1);
    for _ in 0..interval {
        if state.shutdown.load(Ordering::Relaxed) {
            return true;
        }
        if state.manual_trigger.swap(false, Ordering::Relaxed) {
            state.send_log("INFO", "收到手动触发，立即开始下一轮检查");
            return false;
        }
        // 配置更新时立即打断等待，使新配置（如 check_interval）即时生效；
        // 消息仍留在通道中，由下一轮顶部排空并应用
        if !reload_rx.is_empty() {
            state.send_log("INFO", "检测到配置更新，提前结束等待以应用新配置");
            return false;
        }
        tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
    }
    false
}

/// 处理单条视频的所有评论
#[allow(clippy::too_many_arguments)]
async fn process_comments(
    state: &Arc<BotState>,
    client: &reqwest::Client,
    config: &RawConfig,
    video: &VideoInfo,
    comments: &[Comment],
    policy: RetryPolicy,
    budget: &mut RoundBudget,
) {
    let total_comments = comments.len();
    if total_comments == 0 {
        state.send_log("INFO", "视频无评论，跳过");
        return;
    }

    // ── 取会话凭证（非预览模式才需要）──
    let dry_run_now = {
        let cfg = state.config.read().await;
        cfg.reply.dry_run
    };

    let (csrf, cookie_str) = if !dry_run_now {
        let cm = state.cookie_manager.lock().await;
        let token = match cm.get_csrf_from_cookie() {
            Some(c) => c,
            None => {
                state.send_log("ERROR", "CSRF Token (bili_jct) 缺失，跳过评论处理。请确认 Cookie 包含 bili_jct 字段。");
                state.send_alert(
                    "error",
                    "登录凭证缺少 bili_jct",
                    "无法发表回复。请在「登录」页面重新扫码，或手动填写完整的 Cookie。",
                );
                return;
            }
        };

        // 回复前复验 Cookie 有效性
        {
            let verify = cm.verify_cookie().await;
            if !verify.valid {
                state.send_log("ERROR", &format!("Cookie 无效，跳过评论处理: {}", verify.message));
                state.send_alert(
                    "error",
                    "B站登录已失效",
                    &format!(
                        "{}。机器人不会再发表任何回复，请在「登录」页面重新扫码登录。",
                        verify.message
                    ),
                );
                return;
            }
        }

        (token, cm.get_cookie_str())
    } else {
        state.send_log("INFO", "🔍 预览模式已开启 —— 仅生成AI回复，不会实际发表");
        (String::new(), String::new())
    };

    let mut processed_count = 0u32;
    let mut skipped_count = 0u32;

    state.send_log("INFO", &format!(
        "开始处理视频 {} 的 {} 条评论（每轮上限 {}，已用 {}）",
        video.bvid, total_comments, budget.max_process, budget.processed
    ));

    for (i, comment) in comments.iter().enumerate() {
        if state.shutdown.load(Ordering::Relaxed) || budget.exhausted() {
            if budget.exhausted() {
                state.send_log("INFO", "达到 max_process 上限，停止处理本视频");
            }
            break;
        }

        // 实时读取两个热开关，便于运行中即时生效
        let (is_dry_run, reply_enabled) = {
            let cfg = state.config.read().await;
            (cfg.reply.dry_run, cfg.reply.enabled)
        };
        if !reply_enabled {
            state.send_log("INFO", "「启用自动回复」已关闭，中止本视频剩余评论");
            break;
        }

        // 跳过已处理的评论
        {
            let history = state.history.lock().await;
            if history.is_processed(&comment.comment_id) {
                skipped_count += 1;
                state.send_log("DEBUG", &format!(
                    "[{}/{}] ⏭ 跳过已处理: {}",
                    i + 1, total_comments, comment.user
                ));
                continue;
            }
        }

        // 已被安全门跳过的评论不再重复调用 AI（否则每轮都会重新烧 token）
        {
            let history = state.history.lock().await;
            if history.is_ignored(&comment.comment_id) {
                skipped_count += 1;
                state.send_log(
                    "DEBUG",
                    &format!(
                        "[{}/{}] ⏭ 跳过安全门已标记的评论: {}",
                        i + 1,
                        total_comments,
                        comment.user
                    ),
                );
                continue;
            }
        }

        // 跳过本人评论（仅非预览模式）
        if !is_dry_run && !config.bilibili.uid.is_empty() && comment.uid == config.bilibili.uid {
            skipped_count += 1;
            state.send_log("INFO", &format!(
                "[{}/{}] ⏭ 跳过本人评论: {}", i + 1, total_comments, comment.user
            ));
            continue;
        }

        // 应用过滤器（关键词、长度、用户黑白名单）
        if let Some(reason) = check_filters(&config.reply, comment) {
            skipped_count += 1;
            state.send_log("DEBUG", &format!("跳过评论 {}: {}", comment.comment_id, reason));
            continue;
        }

        state.send_log("INFO", &format!(
            "[{}/{}] 处理评论: {} → \"{}\"",
            i + 1, total_comments,
            comment.user,
            truncate_str(&comment.content, 40)
        ));

        // 频率控制等待
        state.rate_limiter.wait().await;

        // 上下文：楼中楼父子链 + 当前评论之前的 N 条（两者去重）
        let thread = collect_thread(comments, comment, config.reply.thread_context_max);
        let mut recent = collect_context(comments, comment, config.reply.context_comments_count);
        if !thread.is_empty() {
            let thread_ids: HashSet<&str> =
                thread.iter().map(|c| c.comment_id.as_str()).collect();
            recent.retain(|c| !thread_ids.contains(c.comment_id.as_str()));
        }
        if !thread.is_empty() || !recent.is_empty() {
            state.send_log(
                "DEBUG",
                &format!(
                    "  附带上下文: 对话链 {} 条, 其他评论 {} 条",
                    thread.len(),
                    recent.len()
                ),
            );
        }

        // 历史回复：风格示例 + 去重清单（只发送回复正文，不含用户信息）
        let (style_examples, avoid_replies) = {
            let history = state.history.lock().await;
            let styles = history.recent_replies(config.reply.style_examples_count as usize);
            let dedupe_on =
                config.reply.dedupe_threshold > 0.0 || config.ai.embedding.enabled;
            let avoid = if dedupe_on {
                history.recent_replies(8)
            } else {
                Vec::new()
            };
            (styles, avoid)
        };

        // 常客记忆：与这位用户最近的往来（只读本地历史库，不额外调用模型）
        let (memory_total, memory) = {
            let mem = &config.reply.memory;
            if mem.enabled && mem.count > 0 && !comment.uid.trim().is_empty() {
                let history = state.history.lock().await;
                let (total, rows) =
                    history.recent_interactions(&comment.uid, mem.count as usize);
                let items: Vec<MemoryExchange> = rows
                    .into_iter()
                    .map(|(content, reply)| MemoryExchange {
                        comment: content,
                        reply,
                    })
                    .collect();
                if !items.is_empty() {
                    state.send_log(
                        "DEBUG",
                        &format!(
                            "  附带常客记忆: 与 {} 互动 {} 次，注入 {} 条",
                            comment.user,
                            total,
                            items.len()
                        ),
                    );
                }
                (total, items)
            } else {
                (0, Vec::new())
            }
        };

        // 语义去重：取出近期同模型的回复向量
        let avoid_vectors = if config.ai.embedding.enabled && config.ai.embedding.candidates > 0 {
            let history = state.history.lock().await;
            history.recent_reply_vectors(
                &config.ai.embedding.model,
                config.ai.embedding.candidates as usize,
            )
        } else {
            Vec::new()
        };

        // 日预算：超限后当天不再调用 AI，避免费用失控
        let usage_today = { state.history.lock().await.ai_usage_today() };
        if ai::budget_exhausted(config, usage_today.total_tokens()) {
            let day = chrono::Local::now().format("%Y-%m-%d").to_string();
            let should_alert = {
                let mut last = state.ai_budget_alert_day.lock().await;
                if last.as_deref() != Some(day.as_str()) {
                    *last = Some(day);
                    true
                } else {
                    false
                }
            };
            if should_alert {
                state.send_alert(
                    "warning",
                    "AI 日预算已用尽",
                    &format!(
                        "今日已使用 {} tokens，超过配置的 {}。机器人今天不会再调用 AI，明天自动恢复；可在「配置 → AI」中调整 daily_token_budget。",
                        usage_today.total_tokens(),
                        config.ai.daily_token_budget
                    ),
                );
            }
            state.send_log(
                "WARN",
                &format!(
                    "AI 日预算已用尽（{}/{} tokens），本轮停止处理评论",
                    usage_today.total_tokens(),
                    config.ai.daily_token_budget
                ),
            );
            break;
        }

        state.send_log(
            "INFO",
            &format!("  => 调用 {} 生成回复...", config.ai.provider.label()),
        );
        let generation = ai::GenerationInput {
            comment,
            thread: &thread,
            recent_comments: &recent,
            video_title: Some(&video.title),
            video_desc: Some(&video.desc),
            style_examples: &style_examples,
            avoid_replies: &avoid_replies,
            memory: &memory,
            memory_total,
            memory_max_chars: config.reply.memory.max_chars.max(20) as usize,
            avoid_vectors: &avoid_vectors,
        };
        let ai_result = ai::generate_reply(client, config, &generation, policy).await;

        let ai_result = match ai_result {
            Ok(result) => {
                {
                    let history = state.history.lock().await;
                    history.record_ai_usage(
                        result.provider.label(),
                        &result.model,
                        result.usage.prompt_tokens,
                        result.usage.completion_tokens,
                        true,
                        result.action == AiAction::Skip,
                    );
                }
                if result.fallback_used {
                    state.send_log(
                        "WARN",
                        &format!("  主 provider 失败，已回退到 {}", result.provider.label()),
                    );
                }
                let mut extras = String::new();
                if result.memory_used {
                    extras.push_str(" memory=on");
                }
                if result.dedupe_rewritten {
                    extras.push_str(" dedupe=rewritten");
                }
                if let Some(score) = result.self_check_score {
                    extras.push_str(&format!(" self_check={}", score));
                }
                state.send_log(
                    "DEBUG",
                    &format!(
                        "  AI 决策: {:?} risk={} confidence={:.2}{} tokens={}{}",
                        result.action,
                        result.risk,
                        result.confidence,
                        if result.reviewed { "（已复核）" } else { "" },
                        result.usage.total(),
                        extras
                    ),
                );
                result
            }
            Err(e) => {
                {
                    let history = state.history.lock().await;
                    history.record_ai_usage(
                        config.ai.provider.label(),
                        &config.ai_model(config.ai.provider),
                        0,
                        0,
                        false,
                        false,
                    );
                }
                // AI 失败**不计入** B站 请求的失败计数：否则一次 LLM 故障会把
                // 抓评论的间隔一路推到 10 倍，纯属误伤。
                state.send_log("ERROR", &format!("AI回复生成失败: {}", e));
                continue;
            }
        };

        if ai_result.action == AiAction::Skip {
            skipped_count += 1;
            state.send_log(
                "INFO",
                &format!(
                    "  ⏭ 安全门跳过: {}（risk={}, 置信度 {:.2}）原因: {}",
                    comment.user, ai_result.risk, ai_result.confidence, ai_result.reason
                ),
            );
            if !is_dry_run && config.reply.ai_guard.store_skips {
                let history = state.history.lock().await;
                history.add_ignored(comment, &video.bvid, &ai_result.reason, &ai_result.risk);
            }
            continue;
        }

        let reply_text = ai_result.text;
        if reply_text.trim().is_empty() {
            state.send_log("WARN", &format!("AI 回复为空，跳过评论 [{}]", comment.user));
            continue;
        }

        // 添加回复前缀
        let prefix = &config.reply.prefix;
        let full_reply = if prefix.is_empty() {
            reply_text
        } else {
            format!("{}{}", prefix, reply_text)
        };

        // 超过 B站 长度上限的回复会被服务端直接拒绝，这里主动截断
        let (full_reply, truncated) = clamp_reply(&full_reply, MAX_REPLY_CHARS);
        if truncated {
            state.send_log(
                "WARN",
                &format!("AI 回复超过 {} 字符，已截断后发表", MAX_REPLY_CHARS),
            );
        }

        // 预览模式：仅日志输出生成的回复，不发表、不存历史
        if is_dry_run {
            state.send_log(
                "PREVIEW",
                &format!(
                    "[DRY RUN] {} 的回复: {}",
                    comment.user,
                    truncate_str(&full_reply, 100)
                ),
            );
            state.rate_limiter.record_success();
            processed_count += 1;
            budget.consume();
            continue;
        }

        // ── 发表回复 ──
        // root  = 楼中楼所在的根评论；parent = **被回复的那条评论**
        // 早期端口把 parent 也写成了根评论，导致回复挂到了根评论下而不是
        // 挂在被回复的子评论下（Python 用的是 comment.comment_id）。
        let root_id = comment.root_id.as_deref().unwrap_or(&comment.comment_id);
        let parent_id = comment.comment_id.as_str();

        state.rate_limiter.wait().await;
        // 生成期间用户点了停止：不要等 AI 跑完后再把回复发出去。
        if state.shutdown.load(Ordering::Relaxed) {
            state.send_log("INFO", "收到停止请求，取消发表这条回复");
            break;
        }
        match reply::reply_comment(
            client,
            &video.bvid,
            &comment.comment_id,
            &full_reply,
            &csrf,
            Some(root_id),
            Some(parent_id),
            &cookie_str,
            policy,
        ).await
        {
            Ok(None) => {
                state.send_log(
                    "INFO",
                    &format!("回复成功: {} → {}", comment.user, truncate_str(&full_reply, 50)),
                );

                // 保存到历史（去重依据）
                {
                    let history = state.history.lock().await;
                    history.add(
                        &comment.comment_id,
                        &video.bvid,
                        &video.title,
                        &comment.content,
                        &comment.user,
                        &comment.uid,
                        comment.ctime,
                        &full_reply,
                        comment.parent_id.as_deref(),
                        comment.root_id.as_deref(),
                        comment.depth,
                    );
                }
                // 语义去重：把这条回复的向量落库，供后续比对。
                // 失败只影响下一次的去重精度，不影响已经发表的回复。
                if config.ai.embedding.enabled {
                    match crate::embedding::resolve_endpoint(config) {
                        Ok(_) => {
                            // 已在关键路径之后，同样只发一次：失败只影响下次去重精度
                            let single_shot = RetryPolicy {
                                max_retries: 0,
                                ..policy
                            };
                            match crate::embedding::embed_one(
                                client,
                                config,
                                &full_reply,
                                single_shot,
                            )
                            .await
                            {
                                Ok(Some(vector)) => {
                                    let history = state.history.lock().await;
                                    history.save_reply_vector(
                                        &comment.comment_id,
                                        &config.ai.embedding.model,
                                        &vector,
                                    );
                                }
                                Ok(None) => {}
                                Err(e) => state
                                    .send_log("WARN", &format!("保存语义去重向量失败: {}", e)),
                            }
                        }
                        Err(e) => state.send_log(
                            "DEBUG",
                            &format!("语义去重未启用（配置不完整）: {}", e),
                        ),
                    }
                }

                state.rate_limiter.record_success();
                processed_count += 1;
                budget.consume();

                // 点赞评论（可选）
                if config.reply.like_enabled {
                    state.rate_limiter.wait().await;
                    match reply::like_comment(
                        client,
                        &video.bvid,
                        &comment.comment_id,
                        &csrf,
                        &cookie_str,
                        policy,
                    )
                    .await
                    {
                        Ok(true) => {}
                        Ok(false) => state.send_log("DEBUG", "点赞评论未生效（可能已点过赞）"),
                        Err(e) => state.send_log("WARN", &format!("点赞评论失败: {}", e)),
                    }
                }

                // 点赞用户最新视频（可选）
                if config.reply.like_user_video_enabled {
                    like_latest_video_of(
                        state,
                        client,
                        config,
                        comment,
                        &cookie_str,
                        policy,
                    )
                    .await;
                }

                // 回复延迟（对标 Python：仅在回复成功后等待）
                if config.reply.reply_delay > 0 {
                    tokio::time::sleep(tokio::time::Duration::from_secs(
                        config.reply.reply_delay,
                    ))
                    .await;
                }
            }
            Ok(Some(ref msg)) => {
                state.send_log("WARN", &format!("回复失败 [{}]: {}", comment.user, msg));
                state.rate_limiter.record_failure();
            }
            Err(e) => {
                state.send_log("ERROR", &format!("回复异常: {} - {}", comment.user, e));
                state.rate_limiter.record_failure();
            }
        }
    }

    // 视频处理完毕，输出汇总日志
    if dry_run_now {
        state.send_log("INFO", &format!(
            "==== 视频 {} 预览完成: 处理 {} 条, 跳过 {} 条 ====",
            video.bvid, processed_count, skipped_count
        ));
    } else {
        state.send_log("INFO", &format!(
            "==== 视频 {} 处理完成: 回复 {} 条, 跳过 {} 条 ====",
            video.bvid, processed_count, skipped_count
        ));
    }
}

/// 点赞评论者的最新视频（含「仅粉丝」门槛）
///
/// 门槛语义对标 Python：询问「**评论者**是否关注了**我**」，
/// 因此调用 `check_is_follower(comment.uid, my_uid)`。
/// 未配置 uid 时 Python 会跳过点赞，这里保持一致 —— 宁可少点赞，
/// 也不要在无法判断时把赞点给陌生人。
async fn like_latest_video_of(
    state: &Arc<BotState>,
    client: &reqwest::Client,
    config: &RawConfig,
    comment: &Comment,
    cookie_str: &str,
    policy: RetryPolicy,
) {
    let my_uid = config.bilibili.uid.trim().to_string();

    if config.reply.like_user_video_only_followers {
        if my_uid.is_empty() {
            state.send_log(
                "WARN",
                "[点赞视频] 已开启「仅点赞粉丝视频」但未配置 UID，无法判断粉丝关系，跳过点赞视频",
            );
            return;
        }

        state.rate_limiter.wait().await;
        match reply::check_is_follower(client, &comment.uid, &my_uid, cookie_str, policy).await {
            Ok(true) => {}
            Ok(false) => {
                state.send_log(
                    "INFO",
                    &format!("[点赞视频] 用户 {} 未关注你，跳过点赞视频", comment.user),
                );
                return;
            }
            Err(e) => {
                state.send_log(
                    "WARN",
                    &format!("[点赞视频] 检查粉丝关系失败，跳过点赞视频: {}", e),
                );
                return;
            }
        }
    }

    match reply::get_user_latest_video(client, &comment.uid, cookie_str, policy).await {
        Ok(Some((user_video_bvid, _title))) => {
            state.rate_limiter.wait().await;
            match reply::like_video(client, &user_video_bvid, cookie_str, policy).await {
                Ok(true) => state.send_log(
                    "INFO",
                    &format!("[点赞视频] ✓ 已点赞 {} 的最新视频 {}", comment.user, user_video_bvid),
                ),
                Ok(false) => state.send_log(
                    "WARN",
                    &format!("[点赞视频] ✗ 点赞 {} 失败", user_video_bvid),
                ),
                Err(e) => state.send_log("WARN", &format!("[点赞视频] 点赞异常: {}", e)),
            }
        }
        Ok(None) => state.send_log(
            "DEBUG",
            &format!("[点赞视频] 用户 {} 没有视频或获取失败", comment.user),
        ),
        Err(e) => state.send_log("WARN", &format!("[点赞视频] 获取最新视频失败: {}", e)),
    }
}

/// 收集评论的上下文评论。
///
/// 对标 Python：取**当前评论之前**的 N 条（同一视频的对话顺序），
/// 再补上父评论。早期端口取的是整个列表的前 N 条，于是每条评论拿到的
/// "上下文"几乎一样，这个配置项等于白设。
fn collect_context(all_comments: &[Comment], current: &Comment, max_count: u32) -> Vec<Comment> {
    if max_count == 0 {
        return Vec::new();
    }

    let mut out: Vec<Comment> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    seen.insert(current.comment_id.as_str());

    // 1) 当前评论之前的 N 条
    if let Some(idx) = all_comments
        .iter()
        .position(|c| c.comment_id == current.comment_id)
    {
        let start = idx.saturating_sub(max_count as usize);
        for c in &all_comments[start..idx] {
            if seen.insert(c.comment_id.as_str()) {
                out.push(c.clone());
            }
        }
    }

    // 2) 父评论（楼中楼场景下最有价值的上下文）
    if let Some(pid) = current.parent_id.as_deref() {
        if let Some(parent) = all_comments.iter().find(|c| c.comment_id == pid) {
            if seen.insert(parent.comment_id.as_str()) {
                out.push(parent.clone());
            }
        }
    }

    out
}

/// 收集楼中楼的父子链（从根评论到父评论，不含当前评论）。
///
/// 只取 parent_id 链，不依赖列表顺序；找不到父节点或出现环时停止。
fn collect_thread(all_comments: &[Comment], current: &Comment, max_turns: u32) -> Vec<Comment> {
    if max_turns == 0 {
        return Vec::new();
    }

    let mut chain: Vec<Comment> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    seen.insert(current.comment_id.as_str());

    let mut parent_id = current.parent_id.as_deref();
    while let Some(pid) = parent_id {
        if !seen.insert(pid) {
            break;
        }
        let Some(parent) = all_comments.iter().find(|c| c.comment_id == pid) else {
            break;
        };
        chain.push(parent.clone());
        parent_id = parent.parent_id.as_deref();
    }

    chain.reverse();
    let max = max_turns as usize;
    if chain.len() > max {
        chain.split_off(chain.len() - max)
    } else {
        chain
    }
}

/// 检查评论是否通过所有过滤器。返回 Some(原因) 表示未通过应跳过
/// 对标 Python 版 BiliCommentBot._check_filters
fn check_filters(reply_cfg: &ReplyConfig, comment: &Comment) -> Option<String> {
    // ── 长度过滤 ──
    if let Some(reason) = check_length_filter(&reply_cfg.length_filter, comment) {
        return Some(reason);
    }
    // ── 关键词过滤 ──
    if let Some(reason) = check_keyword_filter(&reply_cfg.keyword_filter, comment) {
        return Some(reason);
    }
    // ── 用户过滤 ──
    if let Some(reason) = check_user_filter(&reply_cfg.user_filter, comment) {
        return Some(reason);
    }
    None
}

/// 长度过滤
fn check_length_filter(lf: &LengthFilterConfig, comment: &Comment) -> Option<String> {
    if !lf.enabled {
        return None;
    }
    let content_len = comment.content.chars().count() as u32;
    if lf.min_length > 0 && content_len < lf.min_length {
        return Some(format!("评论长度 {} < {}", content_len, lf.min_length));
    }
    if lf.max_length > 0 && content_len > lf.max_length {
        return Some(format!("评论长度 {} > {}", content_len, lf.max_length));
    }
    None
}

/// 关键词过滤
fn check_keyword_filter(kf: &KeywordFilterConfig, comment: &Comment) -> Option<String> {
    if !kf.enabled {
        return None;
    }
    let bl_str = kf.blacklist.trim();
    let wl_str = kf.whitelist.trim();
    let match_case = kf.match_case;

    let content = if match_case {
        comment.content.clone()
    } else {
        comment.content.to_lowercase()
    };

    // 黑名单：命中任一即跳过
    if !bl_str.is_empty() {
        let keywords = split_keywords(bl_str, match_case);
        for kw in &keywords {
            if content.contains(kw) {
                return Some(format!("命中黑名单关键词: {}", kw));
            }
        }
    }

    // 白名单：根据 mode 决定匹配方式
    if !wl_str.is_empty() {
        let keywords = split_keywords(wl_str, match_case);
        let mode = kf.mode.trim().to_lowercase();
        if mode == "all" {
            if !keywords.iter().all(|kw| content.contains(kw)) {
                return Some("未包含所有白名单关键词".to_string());
            }
        } else if !keywords.iter().any(|kw| content.contains(kw)) {
            return Some("未包含任何白名单关键词".to_string());
        }
    }

    None
}

/// 拆分逗号分隔的关键词，并按 match_case 决定是否转小写
fn split_keywords(raw: &str, match_case: bool) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| if match_case { s } else { s.to_lowercase() })
        .collect()
}

/// 用户过滤
fn check_user_filter(uf: &UserFilterConfig, comment: &Comment) -> Option<String> {
    if !uf.enabled {
        return None;
    }
    let uid = &comment.uid;

    let bl_str = uf.blacklist.trim();
    let wl_str = uf.whitelist.trim();

    // 黑名单
    if !bl_str.is_empty() {
        let blacklist: Vec<&str> = bl_str.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if blacklist.iter().any(|u| u == uid) {
            return Some(format!("用户 {} 在黑名单中", uid));
        }
    }

    // 白名单
    if !wl_str.is_empty() {
        let whitelist: Vec<&str> = wl_str.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if !whitelist.iter().any(|u| u == uid) {
            return Some(format!("用户 {} 不在白名单中", uid));
        }
    }

    None
}

/// 安全截断字符串到 max_chars 个字符（UTF-8 边界安全，中文友好）
fn truncate_str(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// 把回复截断到 B站 允许的最大长度。
/// 返回 (截断后的文本, 是否发生了截断)。
fn clamp_reply(text: &str, max_chars: usize) -> (String, bool) {
    let len = text.chars().count();
    if len <= max_chars {
        (text.to_string(), false)
    } else {
        (text.chars().take(max_chars).collect(), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmt(id: &str, content: &str, parent: Option<&str>, depth: u32) -> Comment {
        Comment {
            comment_id: id.into(),
            content: content.into(),
            user: format!("user-{}", id),
            uid: "1".into(),
            ctime: 0,
            parent_id: parent.map(|p| p.to_string()),
            root_id: parent.map(|p| p.to_string()),
            depth,
            children: vec![],
        }
    }

    #[test]
    fn test_collect_context_zero_disabled() {
        let all = vec![cmt("1", "a", None, 0)];
        assert!(collect_context(&all, &all[0], 0).is_empty(), "0 表示不附带上下文");
    }

    #[test]
    fn test_collect_context_takes_preceding_comments() {
        let all = vec![
            cmt("1", "第一条", None, 0),
            cmt("2", "第二条", None, 0),
            cmt("3", "当前评论", None, 0),
        ];
        let ctx = collect_context(&all, &all[2], 2);
        let ids: Vec<&str> = ctx.iter().map(|c| c.comment_id.as_str()).collect();
        assert_eq!(ids, vec!["1", "2"], "应取当前评论之前的 2 条");
        assert!(
            !ctx.iter().any(|c| c.comment_id == "3"),
            "上下文不能包含当前评论自身"
        );
    }

    #[test]
    fn test_collect_context_limits_to_max() {
        let all = vec![
            cmt("1", "a", None, 0),
            cmt("2", "b", None, 0),
            cmt("3", "c", None, 0),
            cmt("4", "current", None, 0),
        ];
        let ctx = collect_context(&all, &all[3], 2);
        assert_eq!(ctx.len(), 2);
        let ids: Vec<&str> = ctx.iter().map(|c| c.comment_id.as_str()).collect();
        assert_eq!(ids, vec!["2", "3"], "应取最近的 2 条");
    }

    #[test]
    fn test_collect_context_includes_parent_for_nested_reply() {
        let all = vec![
            cmt("1", "主评论", None, 0),
            cmt("2", "子评论A", Some("1"), 1),
            cmt("3", "子评论B(当前)", Some("1"), 1),
        ];
        let ctx = collect_context(&all, &all[2], 1);
        let ids: Vec<&str> = ctx.iter().map(|c| c.comment_id.as_str()).collect();
        assert!(ids.contains(&"1"), "楼中楼必须带上父评论: {:?}", ids);
        assert!(ids.contains(&"2"), "也应带上前一条: {:?}", ids);
        assert!(!ids.contains(&"3"), "不含自身");
    }

    #[test]
    fn test_collect_context_no_duplicate_ids() {
        // 父评论同时也是"前一条"时不应重复
        let all = vec![cmt("1", "主评论", None, 0), cmt("2", "子评论", Some("1"), 1)];
        let ctx = collect_context(&all, &all[1], 5);
        let mut ids: Vec<&str> = ctx.iter().map(|c| c.comment_id.as_str()).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before, "上下文不应出现重复评论");
    }

    #[test]
    fn test_collect_thread_returns_root_to_parent() {
        let all = vec![
            cmt("1", "根评论", None, 0),
            cmt("2", "第一次回复", Some("1"), 1),
            cmt("3", "第二次回复", Some("2"), 2),
            cmt("4", "当前评论", Some("3"), 3),
        ];
        let thread = collect_thread(&all, &all[3], 10);
        let ids: Vec<&str> = thread.iter().map(|c| c.comment_id.as_str()).collect();
        assert_eq!(ids, vec!["1", "2", "3"], "应按根到父的顺序返回");
    }

    #[test]
    fn test_collect_thread_respects_max_turns() {
        let all = vec![
            cmt("1", "根", None, 0),
            cmt("2", "父", Some("1"), 1),
            cmt("3", "当前", Some("2"), 2),
        ];
        let thread = collect_thread(&all, &all[2], 1);
        let ids: Vec<&str> = thread.iter().map(|c| c.comment_id.as_str()).collect();
        assert_eq!(ids, vec!["2"], "只保留最近的 1 层父评论");
    }

    #[test]
    fn test_collect_thread_top_level_is_empty() {
        let all = vec![cmt("1", "主评论", None, 0)];
        assert!(collect_thread(&all, &all[0], 6).is_empty());
        assert!(collect_thread(&all, &all[0], 0).is_empty());
    }

    #[test]
    fn test_round_budget_is_global() {
        let mut b = RoundBudget::new(2);
        assert!(!b.exhausted());
        b.consume();
        assert!(!b.exhausted());
        b.consume();
        assert!(b.exhausted(), "达到上限后应停止处理");
    }

    #[test]
    fn test_round_budget_zero_stops_immediately() {
        assert!(RoundBudget::new(0).exhausted());
    }

    #[test]
    fn test_truncate_str_is_char_safe() {
        assert_eq!(truncate_str("你好世界", 2), "你好");
        assert_eq!(truncate_str("abc", 10), "abc");
    }

    #[test]
    fn test_clamp_reply_leaves_short_text_alone() {
        let (out, truncated) = clamp_reply("很短", MAX_REPLY_CHARS);
        assert_eq!(out, "很短");
        assert!(!truncated);
    }

    #[test]
    fn test_clamp_reply_truncates_long_text_at_char_boundary() {
        // 用中文构造超长文本：按字符截断，不能把多字节字符切成半个
        let long: String = "回".repeat(MAX_REPLY_CHARS + 500);
        let (out, truncated) = clamp_reply(&long, MAX_REPLY_CHARS);
        assert!(truncated, "应报告发生了截断");
        assert_eq!(out.chars().count(), MAX_REPLY_CHARS);
        // 结果仍是合法 UTF-8 且内容完整
        assert!(out.chars().all(|c| c == '回'));
    }

    #[test]
    fn test_clamp_reply_exact_boundary_is_not_truncated() {
        let exact: String = "a".repeat(MAX_REPLY_CHARS);
        let (_, truncated) = clamp_reply(&exact, MAX_REPLY_CHARS);
        assert!(!truncated, "正好等于上限不应算截断");
    }

    fn reply_cfg() -> ReplyConfig {
        ReplyConfig::default()
    }

    #[test]
    fn test_filters_disabled_by_default_pass() {
        let cfg = reply_cfg();
        assert!(check_filters(&cfg, &cmt("1", "随便一条", None, 0)).is_none());
    }

    #[test]
    fn test_keyword_blacklist_blocks() {
        let mut cfg = reply_cfg();
        cfg.keyword_filter.enabled = true;
        cfg.keyword_filter.blacklist = "广告, 加群".into();
        let hit = check_filters(&cfg, &cmt("1", "快来加群领福利", None, 0));
        assert!(hit.is_some());
        assert!(hit.unwrap().contains("加群"));
        assert!(check_filters(&cfg, &cmt("2", "视频很棒", None, 0)).is_none());
    }

    #[test]
    fn test_keyword_whitelist_any_and_all() {
        let mut cfg = reply_cfg();
        cfg.keyword_filter.enabled = true;
        cfg.keyword_filter.whitelist = "好评, 支持".into();

        cfg.keyword_filter.mode = "any".into();
        assert!(check_filters(&cfg, &cmt("1", "支持一下", None, 0)).is_none());
        assert!(check_filters(&cfg, &cmt("2", "路过", None, 0)).is_some());

        cfg.keyword_filter.mode = "all".into();
        assert!(check_filters(&cfg, &cmt("3", "支持", None, 0)).is_some());
        assert!(check_filters(&cfg, &cmt("4", "好评，支持", None, 0)).is_none());
    }

    #[test]
    fn test_keyword_match_case() {
        let mut cfg = reply_cfg();
        cfg.keyword_filter.enabled = true;
        cfg.keyword_filter.blacklist = "SPAM".into();

        cfg.keyword_filter.match_case = false;
        assert!(check_filters(&cfg, &cmt("1", "this is spam", None, 0)).is_some());

        cfg.keyword_filter.match_case = true;
        assert!(check_filters(&cfg, &cmt("2", "this is spam", None, 0)).is_none());
        assert!(check_filters(&cfg, &cmt("3", "this is SPAM", None, 0)).is_some());
    }

    #[test]
    fn test_length_filter_counts_chars_not_bytes() {
        let mut cfg = reply_cfg();
        cfg.length_filter.enabled = true;
        cfg.length_filter.min_length = 3;

        // 2 个汉字 = 6 字节，但字符数是 2，应被拦下
        assert!(check_filters(&cfg, &cmt("1", "你好", None, 0)).is_some());
        assert!(check_filters(&cfg, &cmt("2", "你好呀", None, 0)).is_none());
    }

    #[test]
    fn test_user_filter_whitelist_and_blacklist() {
        let mut cfg = reply_cfg();
        cfg.user_filter.enabled = true;
        cfg.user_filter.blacklist = "100, 200".into();

        let mut c = cmt("1", "hi", None, 0);
        c.uid = "100".into();
        assert!(check_filters(&cfg, &c).is_some());

        c.uid = "300".into();
        assert!(check_filters(&cfg, &c).is_none());

        cfg.user_filter.whitelist = "300, 400".into();
        assert!(check_filters(&cfg, &c).is_none());

        c.uid = "500".into();
        assert!(check_filters(&cfg, &c).is_some());
    }

    // ── 启动路径 ──

    /// 构造一个「一 spawn 就立刻退出」的 BotState。
    ///
    /// `shutdown` 预先置位，主循环第一次检查就会 break，因此不会发起任何网络请求。
    fn idle_state(db_name: &str, history_available: bool) -> Arc<BotState> {
        let dir = std::env::temp_dir().join("bili_bot_start_tests");
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join(db_name);
        let _ = std::fs::remove_file(&db);
        let _ = std::fs::remove_file(dir.join(format!("{}-wal", db_name)));
        let _ = std::fs::remove_file(dir.join(format!("{}-shm", db_name)));

        let (event_tx, _) = broadcast::channel(16);
        let (reload_tx, _) = broadcast::channel(4);
        let client = reqwest::Client::builder().build().expect("构建测试 HTTP 客户端失败");
        // 测试夹具默认视为已同意当前协议，协议门禁由专门的测试覆盖
        let app_config = crate::config::AppConfig::with_path(dir.join(format!("{db_name}.toml")));
        let mut accepted = RawConfig::default();
        accepted.app.agreement_version = crate::config::CURRENT_AGREEMENT_VERSION;
        let _ = app_config.save(accepted);

        Arc::new(BotState {
            config: RwLock::new(RawConfig::default()),
            app_config,
            history: Mutex::new(HistoryManager::new(&db)),
            cookie_manager: Mutex::new(CookieManager::from_client(client)),
            running: AtomicBool::new(false),
            start_time: Mutex::new(None),
            last_check: Mutex::new(None),
            event_tx,
            reload_tx,
            shutdown: AtomicBool::new(true),
            manual_trigger: AtomicBool::new(false),
            rate_limiter: RateLimiter::new(2.0, 3, 5),
            history_available,
            last_cookie_check: Mutex::new(None),
            ai_budget_alert_day: Mutex::new(None),
            lifecycle_lock: std::sync::Mutex::new(()),
            config_update_lock: Mutex::new(()),
        })
    }

    /// 回归测试：启动机器人**不允许**要求调用方处于 Tokio runtime 中。
    ///
    /// 启动时的自动运行（`tauri::Builder::setup`）与托盘菜单回调都在主线程上，
    /// 那里没有活动的 Tokio runtime。早先内部用的是 `tokio::spawn`，
    /// 会在 `start_bot` 这一行直接 panic：
    /// "there is no reactor running, must be called from the context of a Tokio 1.x runtime"。
    #[test]
    fn test_start_bot_works_outside_tokio_runtime() {
        let state = idle_state("start_outside_runtime.db", true);
        state.running.store(true, Ordering::Relaxed);

        // 若内部改回 tokio::spawn，这一行就会 panic（本测试因此失败）
        start_bot(state.clone());

        // 等被 spawn 的任务跑完「立即退出」路径
        std::thread::sleep(std::time::Duration::from_millis(500));

        assert!(
            !state.running.load(Ordering::Relaxed),
            "主循环结束后应复位 running 标记（说明任务确实跑起来了并正常退出）"
        );
    }

    /// 未同意当前用户协议 / 隐私政策时必须拒绝启动
    #[test]
    fn test_try_start_refuses_before_agreement() {
        let state = idle_state("start_no_agreement.db", true);
        let mut cfg = state.app_config.get();
        cfg.app.agreement_version = 0;
        state.app_config.save(cfg).unwrap();

        let err = try_start(&state).expect_err("未同意协议时应拒绝启动");
        assert!(err.contains("用户协议"), "错误信息应说明原因: {}", err);
        assert!(
            !state.running.load(Ordering::Relaxed),
            "被拒绝时不应把状态标成运行中"
        );
    }

    /// 历史库不可用时必须拒绝启动 —— 否则去重失效会重复回复
    #[test]
    fn test_try_start_refuses_when_history_unavailable() {
        let state = idle_state("start_no_history.db", false);
        let err = try_start(&state).expect_err("历史库不可用时应拒绝启动");
        assert!(err.contains("历史数据库不可用"), "错误信息应说明原因: {}", err);
        assert!(
            !state.running.load(Ordering::Relaxed),
            "被拒绝时不应把状态标成运行中"
        );
    }

    /// 重复启动要被拒绝，而不是起两个循环
    #[test]
    fn test_try_start_rejects_double_start() {
        let state = idle_state("start_double.db", true);
        state.running.store(true, Ordering::Relaxed);
        let err = try_start(&state).expect_err("已在运行时应拒绝");
        assert!(err.contains("已在运行中"), "错误信息: {}", err);
    }
}
