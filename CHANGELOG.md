# Changelog

本项目使用[约定式提交](https://www.conventionalcommits.org/zh-hans/)，发布说明由 CI 按提交信息自动生成。
本文件用于记录**尚未发版的改动**；已发布的版本请见 [Releases](https://github.com/Janson20/BiliCommentBot-Rust/releases)。

## Unreleased

### 自动更新（2026-12）

- 新增应用内自动更新：MSI / NSIS 安装版启动后自动检查 GitHub Releases，发现新版本自动下载安装包，
  通过发布包附带的 `SHA256SUMS.txt` 校验后再由用户确认重启安装。
- 安装包下载优先经 `gh-proxy.com` 镜像，失败自动回退 GitHub 直连；校验值优先从 GitHub 官方地址获取。
- 发布工作流新增 `SHA256SUMS.txt` 校验文件；缺少校验文件的发布会被拒绝自动更新。
- 新增 `[app] auto_update`（默认开启）与「系统设置 → 软件更新」面板，支持手动检查、进度显示、
  发布说明查看、打开发布页；开发模式与便携版只提示更新，不执行自动安装。
- 更新包缓存位于数据目录 `updates\`，「清空所有数据」时一并移入回收站。

### 框架升级到 Tauri 2（2026-12）

- 桌面框架由 Tauri 1.6 升级到 Tauri 2.13：系统托盘改用 `TrayIconBuilder` / `MenuItem` API，
  关窗询问与单实例提示改用官方 `dialog` 插件，打开外部链接迁移到官方 `opener` 插件，
  窗口查找改为 `get_webview_window`，前端 `invoke` 改从 `@tauri-apps/api/core` 导入。
- 新增 `src-tauri/capabilities/default.json`，用 Tauri 2 权限能力替代 v1 allowlist：
  只允许主窗口监听后端事件、选择目录和打开外部链接。
- 最低 Rust 版本提升到 1.94（Tauri 2.13 与 dialog 插件 2.9 的要求）；发布工作流改用项目内的
  Tauri 2 CLI，不再额外安装 `tauri-cli` 1.6，发布环境 Node.js 统一为 20。

### 评论获取修复（2026-12）

- 主评论改为使用网页端当前的 `/x/v2/reply/main` 游标分页接口（旧 `/x/v2/reply`
  对普通请求只返回 3 条主评论、后续页为空），并为楼中楼翻页加上与主评论相同的页数上限、
  跳过明显没有回复的空线程，避免在热门视频上短时间内发出大量请求。
- 修复拉取评论和楼中楼时未携带登录 Cookie 的问题：此前即使重新扫码登录，评论请求仍以未登录态发出，
  可能只能拿到少量评论或空列表，并被显示为「视频无评论，跳过」。现在会在评论请求中带上当前登录 Cookie。
- 扫码登录解析 `Set-Cookie` 时只保留 `name=value`，不再把 `Path` / `Domain` / `Expires` 等
  属性塞进后续请求的 Cookie 头。
- 自动刷新 Cookie 成功后同步写回 `config.toml` 和内存配置；此前只更新
  `bilibili_cookie.json`，重启时会被 `config.toml` 里的旧 Cookie 覆盖。
- Cookie 刷新失败时不再先写入响应中的 `Set-Cookie`，避免失败响应把原本可用的登录凭证覆盖坏。
- 评论请求补齐网页端常见请求头（Referer / Origin / Accept），并把 HTTP 412、
  风控 HTML 拦截页等非 JSON 响应作为可重试错误处理，避免再显示成 `code=-1 message=`。
- 加载旧版保存的 Cookie 时过滤掉 `Path` / `Domain` / `Expires` 等 Set-Cookie 属性，
  避免历史遗留的污染 Cookie 继续随评论请求发送。
- 主评论进一步改为网页实际使用的 `/x/v2/reply/wbi/main` WBI 签名接口，并缓存签名密钥；
  未签名接口在部分环境下会持续返回风控页，导致所有视频都报「获取评论请求失败」。
- 评论失败日志改为输出完整错误链，不再只显示外层「获取评论请求失败」。
- 评论接口返回业务错误（登录失效、风控、评论区关闭等）时，日志会显示原始 `code` 和 `message`，
  不再静默当作「无评论」，也不会误计入网络连续失败次数。
- 评论翻页/子评论获取现在逐请求经过全局频率控制，单个视频的整体超时从 120 秒放宽到
  600 秒，避免评论多或本地模型较慢时中途取消（极端情况下可能在「已发表未写历史」的
  窗口取消，导致下轮重复回复）。
- 修复停止/重启竞态：停止时不再立即把运行状态置为 false，而是等主循环真正退出后才允许
  重新启动，避免旧循环被新启动重置 `shutdown` 后与新循环同时回复；生成完但尚未发表的
  回复会在检测到停止后取消。

### 停止与配置一致性修复（2026-12）

- 修复停止时在视频循环中提前返回导致跳过清理逻辑的问题：此前 `running` 可能永远保持
  `true`，界面一直显示运行中且无法重新启动；现在所有退出路径都会统一清理运行状态。
- 停止请求现在可以中断评论翻页、楼中楼递归、WBI 密钥刷新以及限流/重试退避等待，
  不必等当前视频最长 600 秒的超时结束。
- 手动「刷新 Cookie」成功后同步回写 `config.toml` 与内存配置，避免重启时被旧配置覆盖。
- 启动/停止状态切换增加生命周期锁并使用原子比较交换，避免界面与托盘并发操作启动两个主循环。
- 配置保存改为持单把写锁完成，并新增原子「读取-修改-保存」更新；自动刷新 Cookie、扫码登录、
  手动设置 Cookie、密码与开机自启等修改不再互相覆盖。
- 翻页途中刷新 WBI 签名密钥失败时保留已获取的评论，不再丢弃前几页数据。

### AI 记忆与质量门（2026-12）

- 新增常客记忆（`[reply.memory]`，默认开启）：按评论者 UID 从本地 `history.db` 取出最近几次
  「他留言 / 你回复」，拼成 `<user_memory>` 注入提示词，回复能接上前文或称呼。只读本地数据、
  不额外调用模型；条数与单条长度可配（`count` / `max_chars`），内容同样经过不可信文本清洗。
- 新增语义去重（`[ai.embedding]`，默认关闭）：回复发表成功时把 embedding 落库到新表 `reply_vectors`
  （按模型名隔离、保留 90 天），下次生成时与最近若干条向量做余弦比对，超过阈值就重写一次。
  端点只要求 OpenAI 兼容的 `/embeddings`；未配置、超时、维度不一致时自动退回原有字符二元组比对，
  不会阻断回复。语义阈值与 `dedupe_threshold` 相互独立（余弦尺度与字符重合尺度不能混用）。
- 新增回复自检（`[reply.self_check]`，默认关闭）：正文生成、去重通过后再调用一次，要求模型输出
  `{score, problems, rewrite}`；低于 `min_score` 且给出 `rewrite` 时采用改写版本。解析失败或调用失败
  一律沿用原回复，避免把 JSON 当正文发布。
- 新增「试跑」：配置页「AI」标签内可对任意评论跑完整生成流程，显示决策、风险、置信度、token、
  耗时、自检分数与是否因重复重写，不发表、不写历史；与正式流程共用同一套提示词与回退逻辑。
- 生成入口由 11 个位置参数重构成 `GenerationInput` 结构体，新增上下文时不必再改签名。
- 数据库新增 `reply_vectors` 表（`comment_id` 主键、`model`、`dims`、`vector` BLOB）；`clear` 与
  「清空所有数据」会一并清理它。旧配置无需修改：新字段均有默认值，未知字段仍原样保留。
### AI 能力升级（2026-11）

- 新增 OpenAI 兼容 provider（`[ai] provider = "openai"` + `[openai]` 段），支持
  OpenAI / OpenRouter / SiliconFlow / LM Studio / vLLM 等标准 `/chat/completions` 端点。
  支持 `max_tokens` 与 `max_completion_tokens` 字段切换、`reasoning_effort`、JSON 模式开关；
  本地服务可留空 API Key。配置页新增「保存并测试连接」与「获取模型列表」。
- 新增 `[ai] fallback`：主 provider 按 `[rate_limit]` 重试后仍失败时回退到备用 provider 一次，
  日志与界面标明本次是否走了回退。
- 新增 AI 安全门（`[reply.ai_guard]`，默认开启）：单次调用返回
  `{action, reason, risk, confidence, reply}`，广告/引战/敏感/无意义评论跳过；
  低于 `min_confidence` 的判断不生效，可追加一次复核。跳过记录写入
  `ignored_comments` 表，下一轮不再调用 AI。
- 新增提示注入防护：不可信文本用边界标签包裹并清洗 HTML/XML 标签与控制字符，
  系统提示词声明其不可执行；评论正文截断到 2000 字符。
- 上下文升级：楼中楼按根评论到父评论的链路传入；历史回复作为风格示例；
  新回复与近期回复的字符二元组相似度超过 `dedupe_threshold` 时重写一次。
  新增 `thread_context_max` / `style_examples_count` / `dedupe_threshold`。
- 新增 AI 用量统计：解析 DeepSeek / OpenAI / Ollama 的 token 用量，落库到
  `ai_usage_daily`；仪表盘显示今日调用量、token、跳过数、失败数与估算费用；
  `[ai] daily_token_budget` 超限后当天暂停 AI 并推送提醒。
- 配置页补齐 Ollama 的 `system_prompt` / `max_tokens` / `temperature` 输入项。
- Ollama 新增 `num_ctx`（默认 8192）：提示词包含楼中楼、风格示例与评论，默认 2048 的
  上下文窗口容易被截断；本地显存不足时可以调小。
- 旧配置无需修改：新字段均有默认值，缺失时按默认值解析；未知字段仍原样保留。
- 新增单元测试覆盖提示词注入清洗、JSON 决策解析、相似度、配置兼容、跳过记录与
  AI 用量汇总；单元测试由 84 个增加到 120 个。

### 适配 DeepSeek API 更新

- 默认模型由 `deepseek-v4-flash` 改为 `deepseek-flash`：官方 2026-09-10 上线 V4.1 Flash 后，
  上一代 V4 Flash 已退役（旧模型名仅暂时转发到 V4.1 Flash）。向导里的默认值与占位文字一并同步。
- 新增 `[deepseek] thinking` 开关并**默认关闭**。新模型默认开启思考模式，而思考模式下
  `temperature` 会被官方静默忽略、思维链还会占用输出预算并拉长响应时间；本项目会显式发送
  `{"thinking": {"type": "disabled"}}`，不依赖服务端默认值。关闭后 `temperature` 才真正生效。
  配置页「DeepSeek」标签新增对应开关与说明。
- `[deepseek] max_tokens` 默认值由 200 提到 800，避免正式回复被输出预算截断；
  `[ollama] max_tokens` 保持 200 不变（本地模型速度较慢，改为独立默认值）。

### 安全（重要）

- 运行时数据（`config.toml` / `bilibili_cookie.json` / `history.db` / `video_cache.json` / `logs/`）
  从进程工作目录迁移到用户数据目录 `%APPDATA%\BiliCommentBot-RS`，并支持旧数据自动迁移。
  此前数据写在 CWD，而快捷方式与注册表自启的 CWD 并不可控，既可能读到另一份配置，也可能因安装目录
  无写权限而静默保存失败。
- 旧版本把含 Cookie 与 API Key 的 `config.toml` 写进了 `src-tauri/`，并被提交到公开仓库。
  现已从版本控制与**全部历史**中移除，`.gitignore` 改为不带根锚定的匹配，CI 会校验运行时数据文件
  未被跟踪。
  > [!IMPORTANT]
  > 如果你曾 clone 过该仓库：泄露过的 B站 会话与 API Key 必须吊销（光删文件不够）。
- `tauri.conf.json` 收窄 allowlist：移除未使用的 `fs`（此前为 `**` 全盘读写）、`path`、`process`、
  `clipboard`、`protocol`，`dialog` 收窄为 `open`；同步精简 `Cargo.toml` 的 tauri features。
- 手动填写的 Cookie 改为**先校验再落盘**，校验失败时回滚原有凭证。
- 新增单实例保护（数据目录下的文件锁，进程退出即释放），避免两个实例抢同一份历史库。

### 修复

- **`reply.enabled` 现在真正生效**：此前后端从不读取该字段，用户关掉「启用自动回复」后机器人
  依然在公开发布回复。
- **`[logging]` 现在真正生效**：新增文件日志（级别 / 文件 / 控制台，支持热更新，5MB 自动轮转）。
  此前只用 `env_logger` 写 stderr，而正式版 `windows_subsystem = "windows"` 没有控制台，
  等于日志被全部丢弃。
- **`rate_limit.max_retries` / `retry_delay` 现在真正生效**：新增 `RetryPolicy` 重试层，覆盖全部
  B站 请求与 DeepSeek/Ollama 调用，支持 `Retry-After`，补齐 `+412` 限流码并覆盖所有接口。
- **`cookie_refresh_interval` 现在真正生效**：避免每一轮都去请求 passport 接口。
- **修复点赞用户视频**：补齐会话 Cookie（此前是未登录请求）；纠正「仅点赞粉丝视频」的 UID 传参方向
  （此前问的是"我有没有关注对方"）；未配置 UID 时按 Python 语义跳过。
- **楼中楼 `parent` 指向被回复的那条评论**（此前指向根评论，回复挂错位置）。
- **评论顺序改为主评论在前、子评论在后**，并加入跨页去重。
- **`max_reply_depth` 层级与 Python 版一致**（此前深一层，请求量更大）。
- **`max_process` 改为每轮跨所有视频累计**（此前每个视频各算一份，有 N 个视频时可能发出 N 倍回复）。
- **`only_bvid` 恢复为「目标」而非「过滤器」**：指定后只处理该视频，不再抓取投稿列表，也不再要求 `uid`。
- **`context_comments_count` 取当前评论之前的 N 条 + 父评论**（此前取列表前 N 条，等于每条评论拿到的
  上下文都一样）。
- **`history.db` 打不开时不再 panic**：标记为不可用并拒绝启动机器人（避免重复回复），给出明确提示。
- **「清空所有数据」不再清空程序目录**：改为只处理数据目录内的已知文件，并把清单展示在确认框里；
  没有可清理文件时不再谎称"应用即将退出"。
- **Ollama 支持 `system_prompt` / `max_tokens` / `temperature`**（此前硬编码，自定义人设对本地模型无效）。
- **界面移除失效开关**：未实现的 HTTP 响应缓存（`cache.*`）与始终惰性的 `reply.only_new`。
- **首次配置向导**：第 4 步的密码此前从未保存却在摘要里显示「已设置」；二维码过期后无法重新生成；
  「清除历史」一键即删；锁屏输错密码无反馈；日志级别 `WARNING` 与后端 `WARN` 不匹配导致该筛选项永远为空；
  视频列表刷新按钮点了没反应 —— 均已修复。

### 新增

- `[app] auto_start_bot`（默认开启）：配置完整（已登录 + 已配好 AI）时启动即开始运行机器人。
  此前「开机自启」只会拉起一个待在托盘里不干活的图标，与 README 的承诺不符。
- **异常提醒横幅**：登录失效 / 缺少 `bili_jct` / 连续失败达到阈值时，通过新的 `alert` 事件在界面上
  常驻提示。
- **托盘菜单**新增「启动机器人 / 停止机器人 / 立即检查」。
- `config.example.toml`：带注释的完整配置字段参考（不含任何凭证）。
- CI（`.github/workflows/ci.yml`）：push/PR 触发 `cargo clippy -D warnings` + 单元测试 + 前端构建，
  并校验运行时数据文件没有被纳入版本控制。此前只有 tag 触发的 release 工作流。
- 回复长度超出 B站 上限时主动截断并告警，而不是提交后被服务端拒绝。
- 手改 `config.toml` 的未知字段在界面保存后会被保留（`RawConfig` 增加未知字段兜底）。

### 工程

- 移除 4 个未使用依赖（`toml_edit` / `thiserror` / `url` / `uuid`）。
- 新增 `[profile.release]`（LTO / strip / `opt-level=s` / `codegen-units=1`），
  二进制由 13.2MB 降到 6.2MB。
- 单元测试由 19 个增加到 84 个，clippy 0 警告，前端构建 0 警告（此前 54 条）。
- 新增 `src-tauri/.cargo/config.toml`：开发与测试的数据目录隔离到 `target/dev-data`，
  避免运行时数据混进源码目录。

### 文档

- 重构 README：按「定位 → 功能 → 快速开始 → 配置 → 工作方式 → 文档索引 → 常见问题」组织，移除全部 emoji
  与 ASCII 目录树，改用 mermaid 流程图与表格；修正过时信息：Rust 版本要求（1.75 → 1.89）、安装包体积
  （实测 NSIS 2.32 MB / MSI 3.16 MB）、前端产物体积（202 KB，gzip 56 KB）、单元测试数量（120 个）。
- 新增 `docs/` 分册：`configuration.md`（全部字段与默认值）、`ai-providers.md`（引擎选型、回退、安全门、
  提示注入防护、用量预算）、`data-and-backup.md`（数据目录、备份迁移、清理与安全须知）、
  `development.md`（构建、测试、`release.py`、CI）、`troubleshooting.md`（按现象排查）。
- 新增 `LICENSE`（MIT）：此前只有 README 与 `Cargo.toml` 里的许可证声明，仓库没有许可证正文。
- README 的「更新记录」改为指向 [CHANGELOG.md](CHANGELOG.md) 与 Releases，避免同一份变更两处维护、内容漂移。
