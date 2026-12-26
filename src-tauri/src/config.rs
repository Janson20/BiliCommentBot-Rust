/// 配置管理模块 —— 完全兼容 Python 版 BiliCommentBot 的 config.toml 格式
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

// ════════════════════════════════════════════════════════════════
//  配置数据结构
// ════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BilibiliConfig {
    #[serde(default)]
    pub cookie: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub uid: String,
    #[serde(default = "default_check_interval")]
    pub check_interval: u64,
    #[serde(default = "default_true")]
    pub auto_refresh_cookie: bool,
    #[serde(default = "default_cookie_refresh_interval")]
    pub cookie_refresh_interval: u64,
    #[serde(default = "default_max_pages")]
    pub max_comment_pages: u32,
    #[serde(default = "default_max_pages")]
    pub max_video_pages: u32,
}

impl Default for BilibiliConfig {
    fn default() -> Self {
        Self {
            cookie: String::new(),
            refresh_token: String::new(),
            uid: String::new(),
            check_interval: default_check_interval(),
            auto_refresh_cookie: true,
            cookie_refresh_interval: default_cookie_refresh_interval(),
            max_comment_pages: default_max_pages(),
            max_video_pages: default_max_pages(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RateLimitConfig {
    #[serde(default = "default_min_request_interval")]
    pub min_request_interval: f64,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_retry_delay")]
    pub retry_delay: u64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            min_request_interval: default_min_request_interval(),
            max_retries: default_max_retries(),
            retry_delay: default_retry_delay(),
        }
    }
}

/// HTTP 响应缓存配置。
///
/// ⚠️ 当前**未实现**：Rust 版没有 Python 版的 GET 响应缓存层，这两个字段仅为了
/// 兼容旧 `config.toml` 而保留解析，不产生任何行为。前端已不再展示它们
/// （避免"界面有开关但后端不读"的情况）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheConfig {
    #[serde(default = "default_cache_expire")]
    pub expire_time: u64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            expire_time: default_cache_expire(),
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoCacheConfig {
    #[serde(default = "default_video_cache_expire")]
    pub expire_time: u64,
    #[serde(default = "default_video_cache_file")]
    pub cache_file: String,
}

impl Default for VideoCacheConfig {
    fn default() -> Self {
        Self {
            expire_time: default_video_cache_expire(),
            cache_file: default_video_cache_file(),
        }
    }
}

/// 缺省系统提示词（配置留空时使用）
pub const DEFAULT_SYSTEM_PROMPT: &str =
    "你是一个友善的B站UP主，请对评论做出自然、友好的回复。回复要简洁明了，控制在100字以内。";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepseekConfig {
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_deepseek_base_url")]
    pub base_url: String,
    #[serde(default = "default_deepseek_model")]
    pub model: String,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f64,
    /// 是否使用「思考模式」。
    ///
    /// 2026-09-10 起线上模型**默认开启**思考模式（effort = high）：模型先输出一段
    /// 思维链再给正式回复。对评论自动回复这种场景并不划算，而且官方文档明确说明
    /// **思考模式下 `temperature` 不生效**（设了不报错但会被忽略），思维链还会占用
    /// 输出预算、拉长响应时间。因此本项目的默认值是 `false`（关闭）。
    #[serde(default = "default_thinking")]
    pub thinking: bool,
    #[serde(default = "default_system_prompt")]
    pub system_prompt: String,
}

impl Default for DeepseekConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            base_url: default_deepseek_base_url(),
            model: default_deepseek_model(),
            max_tokens: default_max_tokens(),
            temperature: default_temperature(),
            thinking: default_thinking(),
            system_prompt: default_system_prompt(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaConfig {
    #[serde(default = "default_ollama_base_url")]
    pub base_url: String,
    #[serde(default = "default_ollama_model")]
    pub model: String,
    #[serde(default = "default_ollama_timeout")]
    pub timeout_secs: u64,
    /// 系统提示词。留空则沿用 `[deepseek].system_prompt`，
    /// 避免「换了 Ollama 之后自定义人设就失效」。
    #[serde(default)]
    pub system_prompt: String,
    /// 单次生成的最大 token 数
    #[serde(default = "default_ollama_max_tokens")]
    pub max_tokens: u32,
    /// 采样温度
    #[serde(default = "default_temperature")]
    pub temperature: f64,
    /// 上下文窗口（Ollama 的 num_ctx）。提示词包含楼中楼、风格示例与评论，
    /// 默认 2048 的窗口容易被截断，这里给本地模型留足空间。
    #[serde(default = "default_ollama_num_ctx")]
    pub num_ctx: u32,
}

impl Default for OllamaConfig {
    fn default() -> Self {
        Self {
            base_url: default_ollama_base_url(),
            model: default_ollama_model(),
            timeout_secs: default_ollama_timeout(),
            system_prompt: String::new(),
            max_tokens: default_ollama_max_tokens(),
            temperature: default_temperature(),
            num_ctx: default_ollama_num_ctx(),
        }
    }
}

/// OpenAI 兼容端点配置。
///
/// 不绑定具体厂商：OpenAI、OpenRouter、SiliconFlow、LM Studio、vLLM 等只要实现
/// 标准 `/chat/completions` 与 `/models` 即可接入。`base_url` 应包含版本前缀
/// （例如 `https://api.openai.com/v1`），程序会在其后拼接路径。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiConfig {
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_openai_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f64,
    /// 系统提示词。留空则沿用 `[deepseek].system_prompt`。
    #[serde(default)]
    pub system_prompt: String,
    /// 是否请求 JSON 模式（`response_format: {"type":"json_object"}`）。
    /// 个别兼容端点不支持该字段时可以关闭；程序仍会按提示词要求 JSON 并做容错解析。
    #[serde(default = "default_true")]
    pub json_mode: bool,
    /// 请求体里的 token 上限字段名：`max_tokens` 或 `max_completion_tokens`。
    /// 新版推理模型（o 系列等）通常要求后者。
    #[serde(default = "default_openai_token_param")]
    pub token_param: String,
    /// 推理强度（`reasoning_effort`）。留空则不发送；可选 low / medium / high。
    #[serde(default)]
    pub reasoning_effort: String,
}

impl Default for OpenAiConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            base_url: default_openai_base_url(),
            model: String::new(),
            max_tokens: default_max_tokens(),
            temperature: default_temperature(),
            system_prompt: String::new(),
            json_mode: true,
            token_param: default_openai_token_param(),
            reasoning_effort: String::new(),
        }
    }
}

/// AI 回复安全门配置。
///
/// 开启后每次生成都会要求模型输出结构化 JSON 决策（是否回复 / 风险类别 / 置信度），
/// 广告、引战、敏感、无意义内容会被直接跳过并记录原因，避免公开回复带来风险。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiGuardConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub skip_spam: bool,
    #[serde(default = "default_true")]
    pub skip_toxic: bool,
    #[serde(default = "default_true")]
    pub skip_sensitive: bool,
    #[serde(default = "default_true")]
    pub skip_meaningless: bool,
    /// 低于该置信度时跳过的判断不生效（宁可回复也不误伤）
    #[serde(default = "default_guard_confidence")]
    pub min_confidence: f64,
    /// 置信度不足时追加一次复核调用
    #[serde(default = "default_true")]
    pub review_low_confidence: bool,
    /// 是否把跳过的评论写入数据库，避免下一轮重复调用 AI
    #[serde(default = "default_true")]
    pub store_skips: bool,
}

impl Default for AiGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            skip_spam: true,
            skip_toxic: true,
            skip_sensitive: true,
            skip_meaningless: true,
            min_confidence: default_guard_confidence(),
            review_low_confidence: true,
            store_skips: true,
        }
    }
}

/// 常客记忆配置（`[reply.memory]`）。
///
/// 把与同一位用户最近的「他留言 / 你回复」注入提示词，让回复能接上前文。
/// 只读本地历史库、不额外调用模型，所以默认开启。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 注入最近多少条往来（0=不注入）
    #[serde(default = "default_memory_count")]
    pub count: u32,
    /// 每条评论 / 回复各自截断的字符数，控制上下文体积
    #[serde(default = "default_memory_max_chars")]
    pub max_chars: u32,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            count: default_memory_count(),
            max_chars: default_memory_max_chars(),
        }
    }
}

/// 回复自检配置（`[reply.self_check]`）。
///
/// 发表前让模型以审稿人身份给回复打 0~100 分，低于阈值时直接采用它给出的
/// 改写版本。每次生成会多消耗一次调用，因此默认关闭。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelfCheckConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 低于该分数才采用改写版本（0~100）
    #[serde(default = "default_self_check_min_score")]
    pub min_score: u32,
}

impl Default for SelfCheckConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            min_score: default_self_check_min_score(),
        }
    }
}

/// 语义去重配置（`[ai.embedding]`）。
///
/// 用 embedding 余弦相似度判断「新回复是不是又在说同一句话」，比字符二元组
/// 更能识别换了说法的重复。留空 `base_url` 时按当前 provider 推断端点；
/// 任何一步失败都会自动退回字符相似度，不影响正常回复。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingConfig {
    #[serde(default)]
    pub enabled: bool,
    /// OpenAI 兼容的 `/embeddings` 根地址；留空则按当前 provider 推断
    #[serde(default)]
    pub base_url: String,
    /// 独立 API Key；留空则用当前 provider 的 Key
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_embedding_model")]
    pub model: String,
    /// 余弦相似度阈值（0~1，越大越宽松）。语义相似度天然比字符相似度高
    #[serde(default = "default_embedding_threshold")]
    pub threshold: f64,
    /// 参与比对的历史回复条数
    #[serde(default = "default_embedding_candidates")]
    pub candidates: u32,
}

impl Default for EmbeddingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: String::new(),
            api_key: String::new(),
            model: default_embedding_model(),
            threshold: default_embedding_threshold(),
            candidates: default_embedding_candidates(),
        }
    }
}

/// 关键词过滤配置
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeywordFilterConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 白名单关键词（逗号分隔），评论必须匹配才回复；留空则不限制
    #[serde(default)]
    pub whitelist: String,
    /// 黑名单关键词（逗号分隔），匹配任一则跳过
    #[serde(default)]
    pub blacklist: String,
    /// 白名单匹配模式：any（任一匹配）或 all（全部匹配）
    #[serde(default = "default_keyword_mode")]
    pub mode: String,
    /// 是否区分大小写
    #[serde(default)]
    pub match_case: bool,
}

fn default_keyword_mode() -> String { "any".into() }

/// 评论长度过滤配置
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LengthFilterConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 最短长度（0=不限制）
    #[serde(default)]
    pub min_length: u32,
    /// 最长长度（0=不限制）
    #[serde(default = "default_length_max")]
    pub max_length: u32,
}

fn default_length_max() -> u32 { 500 }

/// 用户过滤配置
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserFilterConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 白名单 UID（逗号分隔），仅回复这些用户
    #[serde(default)]
    pub whitelist: String,
    /// 黑名单 UID（逗号分隔），屏蔽这些用户
    #[serde(default)]
    pub blacklist: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplyConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub prefix: String,
    /// ⚠️ 保留字段，**不产生行为**：去重始终生效（由 `history.db` 的
    /// `comment_id UNIQUE` 保证）。Python 版里这个开关同样是惰性的，
    /// 前端已不再展示，以免给出"关掉就会回复全部旧评论"的错误预期。
    #[serde(default = "default_true")]
    pub only_new: bool,
    #[serde(default = "default_max_process")]
    pub max_process: u32,
    #[serde(default = "default_reply_delay")]
    pub reply_delay: u64,
    #[serde(default)]
    pub like_enabled: bool,
    #[serde(default)]
    pub context_comments_count: u32,
    /// 楼中楼上下文最多向上追溯多少层（0=不附带父评论链）
    #[serde(default = "default_thread_context_max")]
    pub thread_context_max: u32,
    /// 从历史回复里取多少条作为风格示例（0=关闭）
    #[serde(default = "default_style_examples")]
    pub style_examples_count: u32,
    /// 新回复与近期回复的相似度阈值，超过则重写一次；0=关闭去重
    #[serde(default = "default_dedupe_threshold")]
    pub dedupe_threshold: f64,
    #[serde(default)]
    pub only_bvid: String,
    #[serde(default)]
    pub like_user_video_enabled: bool,
    #[serde(default)]
    pub like_user_video_only_followers: bool,
    #[serde(default = "default_true")]
    pub chained_reply_enabled: bool,
    #[serde(default = "default_max_reply_depth")]
    pub max_reply_depth: u32,
    /// 预览模式：走完整流程生成AI回复并记录日志，但不实际发表、不存历史
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub ai_guard: AiGuardConfig,
    /// 常客记忆：把与同一用户的最近往来注入提示词
    #[serde(default)]
    pub memory: MemoryConfig,
    /// 回复自检：发表前打分，低于阈值采用改写版本
    #[serde(default)]
    pub self_check: SelfCheckConfig,
    #[serde(default)]
    pub keyword_filter: KeywordFilterConfig,
    #[serde(default)]
    pub length_filter: LengthFilterConfig,
    #[serde(default)]
    pub user_filter: UserFilterConfig,
}

impl Default for ReplyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            prefix: String::new(),
            only_new: true,
            max_process: default_max_process(),
            reply_delay: default_reply_delay(),
            like_enabled: false,
            context_comments_count: 0,
            thread_context_max: default_thread_context_max(),
            style_examples_count: default_style_examples(),
            dedupe_threshold: default_dedupe_threshold(),
            only_bvid: String::new(),
            like_user_video_enabled: false,
            like_user_video_only_followers: false,
            chained_reply_enabled: true,
            max_reply_depth: default_max_reply_depth(),
            dry_run: false,
            ai_guard: AiGuardConfig::default(),
            memory: MemoryConfig::default(),
            self_check: SelfCheckConfig::default(),
            keyword_filter: KeywordFilterConfig::default(),
            length_filter: LengthFilterConfig::default(),
            user_filter: UserFilterConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
    #[serde(default = "default_log_level")]
    pub level: String,
    #[serde(default = "default_log_file")]
    pub file: String,
    #[serde(default = "default_true")]
    pub console: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: default_log_level(),
            file: default_log_file(),
            console: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuthConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub password: String,
}

/// AI 提供商选择
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum AiProvider {
    #[default]
    Deepseek,
    Ollama,
    /// 任意 OpenAI 兼容端点（OpenAI / OpenRouter / SiliconFlow / LM Studio / vLLM 等）
    Openai,
}

impl AiProvider {
    pub fn label(self) -> &'static str {
        match self {
            AiProvider::Deepseek => "DeepSeek",
            AiProvider::Ollama => "Ollama",
            AiProvider::Openai => "OpenAI 兼容",
        }
    }
}

/// 主 provider 失败后的备用 provider
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AiFallback {
    #[default]
    None,
    Deepseek,
    Ollama,
    Openai,
}

impl AiFallback {
    pub fn as_provider(self) -> Option<AiProvider> {
        match self {
            AiFallback::None => None,
            AiFallback::Deepseek => Some(AiProvider::Deepseek),
            AiFallback::Ollama => Some(AiProvider::Ollama),
            AiFallback::Openai => Some(AiProvider::Openai),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default)]
    pub provider: AiProvider,
    /// 主 provider 请求失败（重试后仍失败）时尝试的备用 provider。
    /// `none` 表示不启用回退。
    #[serde(default)]
    pub fallback: AiFallback,
    /// DeepSeek / OpenAI 兼容端点的单次请求超时（秒）；Ollama 仍使用自己的
    /// `[ollama] timeout_secs`（本地模型通常更慢）。
    #[serde(default = "default_ai_request_timeout")]
    pub request_timeout_secs: u64,
    /// 每日 token 预算（输入 + 输出，0=不限制）。超限后当天不再调用 AI。
    #[serde(default)]
    pub daily_token_budget: u64,
    /// 输入 token 单价（元 / 百万 token，0=不估算费用）
    #[serde(default)]
    pub input_price_per_million: f64,
    /// 输出 token 单价（元 / 百万 token，0=不估算费用）
    #[serde(default)]
    pub output_price_per_million: f64,
    /// 语义去重用的 embedding 端点
    #[serde(default)]
    pub embedding: EmbeddingConfig,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: AiProvider::Deepseek,
            fallback: AiFallback::None,
            request_timeout_secs: default_ai_request_timeout(),
            daily_token_budget: 0,
            input_price_per_million: 0.0,
            output_price_per_million: 0.0,
            embedding: EmbeddingConfig::default(),
        }
    }
}

/// 关闭主窗口时的行为
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    /// 每次关闭都弹窗询问
    Ask,
    /// 直接最小化（隐藏）到系统托盘，机器人继续后台运行
    Tray,
    /// 直接退出程序
    Exit,
}

/// 当前《用户协议》与《隐私政策》的版本号。
///
/// 必须与前端 `src/lib/legal.js` 的 `LEGAL_VERSION` 保持一致：配置里的
/// `[app] agreement_version` 低于该值（或缺失）时，启动界面要求用户重新同意，
/// 同意前不会自动检查更新或自动启动机器人。
pub const CURRENT_AGREEMENT_VERSION: u32 = 1;

/// 桌面程序行为配置（开机自启 / 关闭窗口行为 / 首次向导状态 / 启动即运行）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUiConfig {
    /// 开机自启：写入注册表 Run 项，开机后静默启动到系统托盘
    #[serde(default)]
    pub autostart: bool,
    /// 关闭主窗口时的行为：ask / tray / exit
    #[serde(default = "default_close_action")]
    pub close_action: String,
    /// 启动时若配置已完整（已登录 + 已配置 AI）就自动开始运行机器人。
    /// 开机自启只负责把程序拉起来，没有这一项就等于"开机自启但机器人不工作"。
    #[serde(default = "default_true")]
    pub auto_start_bot: bool,
    /// 启动时自动检查并下载更新；关闭后仍可在「系统设置」手动检查
    #[serde(default = "default_true")]
    pub auto_update: bool,
    /// 是否已完成首次配置向导；完成后不再自动弹出向导
    #[serde(default)]
    pub setup_complete: bool,
    /// 已同意的《用户协议》与《隐私政策》版本；0 = 尚未同意
    #[serde(default)]
    pub agreement_version: u32,
}

impl Default for AppUiConfig {
    fn default() -> Self {
        Self {
            autostart: false,
            close_action: default_close_action(),
            auto_start_bot: true,
            auto_update: true,
            setup_complete: false,
            agreement_version: 0,
        }
    }
}

impl RawConfig {
    /// 指定的 provider 是否已经配置到「可以发起请求」的程度。
    ///
    /// DeepSeek 必须有 API Key；Ollama / OpenAI 兼容端点允许无 Key（本地服务），
    /// 但必须有地址与模型名。
    pub fn ai_provider_configured(&self, provider: AiProvider) -> bool {
        match provider {
            AiProvider::Deepseek => !self.deepseek.api_key.trim().is_empty(),
            AiProvider::Ollama => {
                !self.ollama.base_url.trim().is_empty() && !self.ollama.model.trim().is_empty()
            }
            AiProvider::Openai => {
                !self.openai.base_url.trim().is_empty() && !self.openai.model.trim().is_empty()
            }
        }
    }

    /// 当前选中的 provider 是否已配置完整
    pub fn is_ai_configured(&self) -> bool {
        self.ai_provider_configured(self.ai.provider)
    }

    /// 某个 provider 当前使用的模型名（用于日志 / 用量统计）
    pub fn ai_model(&self, provider: AiProvider) -> String {
        match provider {
            AiProvider::Deepseek => self.deepseek.model.clone(),
            AiProvider::Ollama => self.ollama.model.clone(),
            AiProvider::Openai => self.openai.model.clone(),
        }
    }
}

impl AppUiConfig {
    /// 解析 close_action，非法值按 ask 处理（兼容手改配置文件）
    pub fn close_action_kind(&self) -> CloseAction {
        match self.close_action.trim().to_ascii_lowercase().as_str() {
            "tray" | "minimize" | "minimize_to_tray" => CloseAction::Tray,
            "exit" | "quit" | "close" => CloseAction::Exit,
            _ => CloseAction::Ask,
        }
    }
}

/// 顶层配置 —— 完全兼容 Python 版 config.toml 的 section 结构
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RawConfig {
    #[serde(default)]
    pub bilibili: BilibiliConfig,
    #[serde(default)]
    pub rate_limit: RateLimitConfig,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub video_cache: VideoCacheConfig,
    #[serde(default)]
    pub deepseek: DeepseekConfig,
    #[serde(default)]
    pub ollama: OllamaConfig,
    /// OpenAI 兼容端点（新增 section，旧配置没有时使用默认值）
    #[serde(default)]
    pub openai: OpenAiConfig,
    #[serde(default)]
    pub reply: ReplyConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    /// AI 提供商选择（新增字段，Python 版无此字段，兼容处理）
    #[serde(default)]
    pub ai: AiConfig,
    /// 桌面程序行为（新增字段，Python 版无此字段，兼容处理）
    #[serde(default)]
    pub app: AppUiConfig,
    /// 未知字段 / 未知 section 的兜底存放。
    ///
    /// 没有它的话，手改 `config.toml` 添加的自定义字段会在界面保存配置时被静默
    /// 丢弃（Python 版会原样写回）。这里原样保留并写回。
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, toml::Value>,
}

// ════════════════════════════════════════════════════════════════
//  默认值函数
// ════════════════════════════════════════════════════════════════

fn default_true() -> bool { true }
fn default_check_interval() -> u64 { 60 }
fn default_cookie_refresh_interval() -> u64 { 30 }
fn default_max_pages() -> u32 { 10 }
fn default_min_request_interval() -> f64 { 2.0 }
fn default_max_retries() -> u32 { 3 }
fn default_retry_delay() -> u64 { 5 }
fn default_cache_expire() -> u64 { 300 }
fn default_video_cache_expire() -> u64 { 43200 }
fn default_video_cache_file() -> String { "video_cache.json".into() }
fn default_deepseek_base_url() -> String { "https://api.deepseek.com".into() }
/// 当前 DeepSeek 模型名。
///
/// 2026-09-10 起 V4.1 Flash 上线，官方模型名为 `deepseek-flash`；
/// 上一代的 `deepseek-v4-flash` 已退役（旧名仅暂时转发到 V4.1 Flash），
/// 因此这里改用新名字。
fn default_deepseek_model() -> String { "deepseek-flash".into() }
/// DeepSeek 单次回复的最大 token 数
fn default_max_tokens() -> u32 { 800 }
/// Ollama 单次生成的最大 token 数（本地模型较慢，保守一些）
fn default_ollama_max_tokens() -> u32 { 200 }
fn default_temperature() -> f64 { 0.7 }
/// 默认关闭思考模式：评论回复要的是快、短、可复现，且 temperature 要能生效
fn default_thinking() -> bool { false }
fn default_system_prompt() -> String {
    DEFAULT_SYSTEM_PROMPT.into()
}
fn default_ollama_base_url() -> String { "http://127.0.0.1:11434".into() }
fn default_ollama_model() -> String { "qwen2.5:7b".into() }
fn default_ollama_timeout() -> u64 { 60 }
fn default_ollama_num_ctx() -> u32 { 8192 }
fn default_openai_base_url() -> String { "https://api.openai.com/v1".into() }
fn default_openai_token_param() -> String { "max_tokens".into() }
fn default_ai_request_timeout() -> u64 { 45 }
fn default_guard_confidence() -> f64 { 0.6 }
fn default_memory_count() -> u32 { 3 }
fn default_memory_max_chars() -> u32 { 100 }
fn default_self_check_min_score() -> u32 { 70 }
fn default_embedding_model() -> String { "text-embedding-3-small".into() }
fn default_embedding_threshold() -> f64 { 0.87 }
fn default_embedding_candidates() -> u32 { 24 }
fn default_thread_context_max() -> u32 { 6 }
fn default_style_examples() -> u32 { 2 }
fn default_dedupe_threshold() -> f64 { 0.82 }
fn default_max_process() -> u32 { 10 }
fn default_reply_delay() -> u64 { 2 }
fn default_max_reply_depth() -> u32 { 3 }
fn default_log_level() -> String { "INFO".into() }
fn default_log_file() -> String { "logs/bot.log".into() }
fn default_close_action() -> String { "ask".into() }

// ════════════════════════════════════════════════════════════════
//  运行时配置管理器 (AppConfig)
// ════════════════════════════════════════════════════════════════

#[derive(Clone)]
pub struct AppConfig {
    inner: Arc<RwLock<ConfigState>>,
}

struct ConfigState {
    config: RawConfig,
    file_path: PathBuf,
}

const CONFIG_FILE_NAME: &str = "config.toml";

impl AppConfig {    /// 新建配置管理器，自动尝试从用户数据目录加载 config.toml
    pub fn new() -> Self {
        Self::with_path(Self::default_config_path())
    }

    /// 指定配置文件路径创建（测试与迁移用）
    pub fn with_path(file_path: PathBuf) -> Self {
        let config = Self::load_or_default(&file_path);
        Self {
            inner: Arc::new(RwLock::new(ConfigState { config, file_path })),
        }
    }

    /// 获取当前配置的只读副本
    pub fn get(&self) -> RawConfig {
        self.inner.read().unwrap().config.clone()
    }

    /// 更新配置并保存到文件
    pub fn save(&self, new_config: RawConfig) -> Result<()> {
        let mut state = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::write_config_file(&state.file_path, &new_config)?;
        // 文件写入成功后再更新内存，避免写盘失败时内存与磁盘不一致
        state.config = new_config;
        Ok(())
    }

    /// 原子地读取-修改-保存配置。
    ///
    /// 修改闭包在当前最新配置的副本上执行，全程持有写锁，避免并发保存时
    /// 用旧快照覆盖其他模块刚写入的字段（例如自动刷新后的 Cookie）。
    pub fn update<F>(&self, mutate: F) -> Result<RawConfig>
    where
        F: FnOnce(&mut RawConfig),
    {
        let mut state = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut new_config = state.config.clone();
        mutate(&mut new_config);
        Self::write_config_file(&state.file_path, &new_config)?;
        state.config = new_config.clone();
        Ok(new_config)
    }

    /// 重新从磁盘加载配置
    pub fn reload(&self) -> Result<RawConfig> {
        let mut state = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let config = Self::load_or_default(&state.file_path);
        state.config = config.clone();
        Ok(config)
    }

    /// 获取配置文件路径
    pub fn file_path(&self) -> PathBuf {
        self.inner.read().unwrap().file_path.clone()
    }

    // ── 内部方法 ──

    /// 串行化配置文件写入（调用方需持有 `self.inner` 的写锁）。
    fn write_config_file(file_path: &PathBuf, config: &RawConfig) -> Result<()> {
        let content = toml::to_string_pretty(config).context("序列化配置失败")?;
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).context("创建配置目录失败")?;
        }
        fs::write(file_path, &content).context("写入配置文件失败")?;
        Ok(())
    }

    /// 配置文件在用户数据目录下（不使用 CWD，原因见 `paths` 模块文档）
    fn default_config_path() -> PathBuf {
        crate::paths::data_dir().join(CONFIG_FILE_NAME)
    }

    fn load_or_default(path: &PathBuf) -> RawConfig {
        if !path.exists() {
            log::info!("配置文件不存在，将使用默认配置: {:?}", path);
            return RawConfig::default();
        }
        match fs::read_to_string(path) {
            Ok(content) => match toml::from_str::<RawConfig>(&content) {
                Ok(cfg) => {
                    log::info!("成功加载配置文件: {:?}", path);
                    cfg
                }
                Err(e) => {
                    log::error!("配置文件解析失败: {}，将使用默认配置", e);
                    RawConfig::default()
                }
            },
            Err(e) => {
                log::error!("读取配置文件失败: {}，将使用默认配置", e);
                RawConfig::default()
            }
        }
    }
}

impl std::fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppConfig")
            .field("file_path", &self.inner.read().unwrap().file_path)
            .finish_non_exhaustive()
    }
}

// ════════════════════════════════════════════════════════════════
//  测试
// ════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let cfg = RawConfig::default();
        assert_eq!(cfg.bilibili.check_interval, 60);
        assert_eq!(cfg.deepseek.base_url, "https://api.deepseek.com");
        assert_eq!(cfg.rate_limit.max_retries, 3);
        assert_eq!(cfg.reply.max_process, 10);
        assert!(!cfg.app.autostart);
        assert_eq!(cfg.app.close_action_kind(), CloseAction::Ask);
    }

    #[test]
    fn test_close_action_parsing() {
        let mut app = AppUiConfig::default();
        assert_eq!(app.close_action_kind(), CloseAction::Ask);
        for value in ["tray", "minimize", " MINIMIZE_TO_TRAY "] {
            app.close_action = value.into();
            assert_eq!(app.close_action_kind(), CloseAction::Tray, "value={value}");
        }
        for value in ["exit", "quit", "CLOSE"] {
            app.close_action = value.into();
            assert_eq!(app.close_action_kind(), CloseAction::Exit, "value={value}");
        }
        app.close_action = "随便写的".into();
        assert_eq!(app.close_action_kind(), CloseAction::Ask);
    }

    #[test]
    fn test_config_roundtrip() {
        let cfg = RawConfig::default();
        let toml_str = toml::to_string_pretty(&cfg).unwrap();
        let parsed: RawConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.bilibili.check_interval, cfg.bilibili.check_interval);
        assert_eq!(parsed.deepseek.model, cfg.deepseek.model);
        assert_eq!(parsed.app.close_action, cfg.app.close_action);
    }

    /// DeepSeek 默认值必须跟上官方的模型更名（2026-09-10：V4.1 Flash = `deepseek-flash`）
    #[test]
    fn test_deepseek_defaults_follow_official_model_rename() {
        let cfg = RawConfig::default();
        assert_eq!(
            cfg.deepseek.model, "deepseek-flash",
            "旧名 deepseek-v4-flash 已退役，默认值应为官方新名"
        );
        assert_eq!(cfg.deepseek.base_url, "https://api.deepseek.com");
        assert_eq!(cfg.deepseek.max_tokens, 800);
        assert_eq!(cfg.deepseek.temperature, 0.7);
    }

    /// 改 max_tokens 默认值时不应顺手改动 Ollama 的默认值（本地模型保守一些）
    #[test]
    fn test_ollama_max_tokens_default_is_independent() {
        let cfg = RawConfig::default();
        assert_eq!(cfg.ollama.max_tokens, 200, "Ollama 默认应保持 200");
        assert_eq!(cfg.deepseek.max_tokens, 800, "DeepSeek 默认应为 800");
    }

    /// 未写 model 字段的旧配置应回落到新默认值
    #[test]
    fn test_missing_model_falls_back_to_new_default() {
        let parsed: RawConfig = toml::from_str("[deepseek]\napi_key = \"sk-x\"\n").unwrap();
        assert_eq!(parsed.deepseek.model, "deepseek-flash");
        assert_eq!(parsed.deepseek.max_tokens, 800);
    }

    /// 旧版（无 [app] 段）配置文件仍应能正常解析
    #[test]
    fn test_config_without_app_section() {
        let legacy = r#"
[bilibili]
uid = "123"
[auth]
enabled = false
password = ""
"#;
        let parsed: RawConfig = toml::from_str(legacy).unwrap();
        assert_eq!(parsed.bilibili.uid, "123");
        assert!(!parsed.app.autostart);
        assert_eq!(parsed.app.close_action_kind(), CloseAction::Ask);
    }

    /// 首次向导标记：默认 false，写入后能正确往返（旧配置缺该字段时按 false 处理）
    #[test]
    fn test_setup_complete_roundtrip() {
        let cfg = RawConfig::default();
        assert!(!cfg.app.setup_complete);

        let mut done = cfg.clone();
        done.app.setup_complete = true;
        let toml_str = toml::to_string_pretty(&done).unwrap();
        assert!(toml_str.contains("setup_complete = true"));

        let parsed: RawConfig = toml::from_str(&toml_str).unwrap();
        assert!(parsed.app.setup_complete);

        // 手写配置未写该字段时不应解析失败
        let manual: RawConfig = toml::from_str("[app]\nautostart = true\n").unwrap();
        assert!(manual.app.autostart);
        assert!(!manual.app.setup_complete);
    }

    /// 协议同意版本：默认 0（未同意），写入后能正确往返；旧配置缺该字段按未同意处理
    #[test]
    fn test_agreement_version_roundtrip() {
        let cfg = RawConfig::default();
        assert_eq!(cfg.app.agreement_version, 0);
        assert!(CURRENT_AGREEMENT_VERSION >= 1);

        let mut accepted = cfg.clone();
        accepted.app.agreement_version = CURRENT_AGREEMENT_VERSION;
        let toml_str = toml::to_string_pretty(&accepted).unwrap();
        assert!(toml_str.contains(&format!(
            "agreement_version = {}",
            CURRENT_AGREEMENT_VERSION
        )));

        let parsed: RawConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.app.agreement_version, CURRENT_AGREEMENT_VERSION);

        // 手写配置未写该字段时应视为尚未同意
        let manual: RawConfig = toml::from_str("[app]\nsetup_complete = true\n").unwrap();
        assert!(manual.app.setup_complete);
        assert_eq!(manual.app.agreement_version, 0);
    }

    /// 配置文件必须落在用户数据目录，绝不能是 CWD
    /// （历史上正是 CWD 相对路径导致真实凭证被写进源码目录并提交）
    #[test]
    fn test_default_config_path_is_under_data_dir() {
        let path = AppConfig::default_config_path();
        assert!(path.is_absolute(), "配置路径应为绝对路径: {:?}", path);
        assert_eq!(path, crate::paths::config_file());
        assert!(
            path.starts_with(crate::paths::data_dir()),
            "配置路径应位于数据目录下: {:?}",
            path
        );
    }

    /// 旧配置缺 `auto_start_bot` 时默认开启，保证「开机自启」真的会让机器人工作
    #[test]
    fn test_auto_start_bot_default_and_legacy_parse() {
        assert!(AppUiConfig::default().auto_start_bot);
        let legacy: RawConfig = toml::from_str("[app]\nautostart = true\n").unwrap();
        assert!(legacy.app.auto_start_bot);

        let off: RawConfig = toml::from_str("[app]\nauto_start_bot = false\n").unwrap();
        assert!(!off.app.auto_start_bot);
    }

    /// 手改配置里的未知 section 在「读入 → 写回」过程中必须原样保留
    #[test]
    fn test_unknown_keys_survive_roundtrip() {
        let raw = r#"
[bilibili]
uid = "123"

[my_custom_section]
note = "手写的备注"
number = 42

[reply]
prefix = "hi"
"#;
        let parsed: RawConfig = toml::from_str(raw).unwrap();
        assert_eq!(parsed.bilibili.uid, "123");
        assert!(parsed.extra.contains_key("my_custom_section"));

        let written = toml::to_string_pretty(&parsed).expect("应能序列化带未知字段的配置");
        assert!(
            written.contains("my_custom_section"),
            "未知 section 应被写回:\n{}",
            written
        );
        assert!(written.contains("手写的备注"), "未知字段的值应保留");
        assert!(written.contains("number = 42"));

        let reparsed: RawConfig = toml::from_str(&written).unwrap();
        assert!(reparsed.extra.contains_key("my_custom_section"));
    }

    /// 新增 AI 配置的默认值必须是「可直接跑」的保守配置
    #[test]
    fn test_ai_defaults() {
        let cfg = RawConfig::default();
        assert_eq!(cfg.ai.provider, AiProvider::Deepseek);
        assert_eq!(cfg.ai.fallback, AiFallback::None);
        assert_eq!(cfg.ai.request_timeout_secs, 45);
        assert_eq!(cfg.ai.daily_token_budget, 0);
        assert_eq!(cfg.ollama.num_ctx, 8192);
        assert_eq!(cfg.openai.base_url, "https://api.openai.com/v1");
        assert_eq!(cfg.openai.token_param, "max_tokens");
        assert!(cfg.openai.json_mode);
        assert_eq!(cfg.reply.thread_context_max, 6);
        assert_eq!(cfg.reply.style_examples_count, 2);
        assert!((cfg.reply.dedupe_threshold - 0.82).abs() < f64::EPSILON);
        assert!(cfg.reply.ai_guard.enabled, "安全门默认开启");
        assert!((cfg.reply.ai_guard.min_confidence - 0.6).abs() < f64::EPSILON);
    }

    /// 旧配置没有 [ai] / [openai] / [reply.ai_guard] 时必须能用默认值解析
    #[test]
    fn test_legacy_config_without_new_ai_sections() {
        let legacy = "[deepseek]\napi_key = \"sk-x\"\n\n[reply]\nprefix = \"hi\"\n";
        let parsed: RawConfig = toml::from_str(legacy).unwrap();
        assert_eq!(parsed.ai.provider, AiProvider::Deepseek);
        assert_eq!(parsed.ai.fallback, AiFallback::None);
        assert_eq!(parsed.ai.request_timeout_secs, 45);
        assert!(parsed.reply.ai_guard.enabled);
        assert_eq!(parsed.reply.prefix, "hi");
        assert!(parsed.is_ai_configured());
    }

    /// 新增的记忆 / 自检 / embedding 段缺失时按默认值解析（旧配置无感升级）
    #[test]
    fn test_legacy_config_gets_new_ai_defaults() {
        let legacy = "[deepseek]\napi_key = \"sk-x\"\n";
        let parsed: RawConfig = toml::from_str(legacy).unwrap();
        assert!(parsed.reply.memory.enabled, "常客记忆默认开启");
        assert_eq!(parsed.reply.memory.count, 3);
        assert_eq!(parsed.reply.memory.max_chars, 100);
        assert!(!parsed.reply.self_check.enabled, "自检默认关闭（多一次调用）");
        assert_eq!(parsed.reply.self_check.min_score, 70);
        assert!(!parsed.ai.embedding.enabled, "语义去重默认关闭（需要端点）");
        assert_eq!(parsed.ai.embedding.model, "text-embedding-3-small");
        assert!((parsed.ai.embedding.threshold - 0.87).abs() < f64::EPSILON);
        assert_eq!(parsed.ai.embedding.candidates, 24);
    }

    /// 新段落必须能往返序列化，界面保存时不能丢
    #[test]
    fn test_new_ai_sections_roundtrip() {
        let mut cfg = RawConfig::default();
        cfg.reply.memory.count = 5;
        cfg.reply.self_check.enabled = true;
        cfg.ai.embedding.enabled = true;
        cfg.ai.embedding.model = "bge-m3".into();
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("[reply.memory]"), "写出内容:\n{}", text);
        assert!(text.contains("[reply.self_check]"), "写出内容:\n{}", text);
        assert!(text.contains("[ai.embedding]"), "写出内容:\n{}", text);

        let parsed: RawConfig = toml::from_str(&text).unwrap();
        assert_eq!(parsed.reply.memory.count, 5);
        assert!(parsed.reply.self_check.enabled);
        assert_eq!(parsed.ai.embedding.model, "bge-m3");
    }

    /// OpenAI 兼容 provider 的往返序列化与「是否已配置」判断
    #[test]
    fn test_openai_provider_roundtrip_and_readiness() {
        let mut cfg = RawConfig::default();
        cfg.ai.provider = AiProvider::Openai;
        cfg.ai.fallback = AiFallback::Ollama;
        cfg.openai.model = "test-model".into();

        assert!(cfg.is_ai_configured(), "有地址与模型名即可用（本地服务可无 Key）");
        let toml_str = toml::to_string_pretty(&cfg).unwrap();
        assert!(toml_str.contains("[openai]"));
        assert!(toml_str.contains("test-model"));

        let parsed: RawConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.ai.provider, AiProvider::Openai);
        assert_eq!(parsed.ai.fallback, AiFallback::Ollama);
        assert_eq!(parsed.openai.model, "test-model");

        cfg.openai.model.clear();
        assert!(!cfg.is_ai_configured());
    }

    /// 示例配置必须始终能被当前版本解析，避免文档与代码漂移
    #[test]
    fn test_example_config_parses() {
        let raw = include_str!("../config.example.toml");
        let parsed: RawConfig = toml::from_str(raw).expect("config.example.toml 应能解析");
        assert_eq!(parsed.ai.provider, AiProvider::Deepseek);
        assert!(parsed.reply.ai_guard.enabled);
        assert_eq!(parsed.openai.token_param, "max_tokens");
    }

    /// 未知的顶层标量字段也要保留
    #[test]
    fn test_unknown_scalar_key_survives_roundtrip() {
        let raw = "my_flag = true\n\n[bilibili]\nuid = \"1\"\n";
        let parsed: RawConfig = toml::from_str(raw).unwrap();
        let written = toml::to_string_pretty(&parsed).unwrap();
        assert!(written.contains("my_flag = true"), "写回内容:\n{}", written);
        // 已知字段不能丢
        assert_eq!(parsed.bilibili.uid, "1");
    }
}
