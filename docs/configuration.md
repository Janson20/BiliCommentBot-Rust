# 配置参考

配置文件是 TOML 格式，位于用户数据目录下的 `config.toml`：

| 平台 | 路径 |
| --- | --- |
| Windows | `%APPDATA%\BiliCommentBot-RS\config.toml` |

数据目录的完整解析规则（含环境变量覆盖与旧数据迁移）见 [数据与备份](data-and-backup.md)。

## 三种修改方式

| 方式 | 适用场景 | 生效方式 |
| --- | --- | --- |
| 应用内「配置编辑」页面 | 日常调整 | 保存即热更新，机器人下一轮读取新值，无需重启 |
| 直接编辑 `config.toml` | 批量修改、脚本化部署 | 需要重启应用才会被读取 |
| 首次启动的配置向导 | 首次配置 | 向导直接写入配置文件并即时生效 |

配置只在启动时读入内存，程序不会监视文件变化。因此**应用运行期间不要手改 `config.toml`**：界面上的配置页持有启动时读到的那份内容，
再点一次保存会把它整体写回文件，手改的部分就被覆盖了。要批量改配置，先退出应用、改完再启动，或者改完重启后不要再用界面保存。
需要两套配置并行时，用 `BILICOMMENTBOT_DATA_DIR` 指向不同目录（见 [数据与备份](data-and-backup.md#数据目录在哪)），而不是改同一个文件。

**兼容性约定**

- 所有字段都可以省略，省略即使用本文档标注的默认值；旧版 `config.toml` 无需改动即可启动。
- 程序不认识的段落/字段会被原样保留（`RawConfig` 兜底）：应用启动时读到的未知字段，在界面保存时不会被抹掉。
- 不要提交含真实 Cookie 与 API Key 的 `config.toml`，仓库的 `.gitignore` 已按文件名屏蔽它。

## 最小可用配置

只要能登录 B 站并配好一个 AI 引擎，机器人就能跑起来：

```toml
[ai]
provider = "deepseek"

[deepseek]
api_key = "sk-xxxxxxxx"
model = "deepseek-flash"

[reply]
enabled = true
```

登录信息建议用应用内的扫码登录写入，而不是手工拼 Cookie。

## [bilibili]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `cookie` | `""` | B 站 Cookie 字符串。留空则依赖扫码登录后写入的 `bilibili_cookie.json` |
| `refresh_token` | `""` | 扫码登录时自动写入，用于刷新 Cookie |
| `uid` | `""` | 你的 B 站 UID，登录成功后自动填充；用于抓取投稿列表、跳过自己的评论 |
| `check_interval` | `60` | 每轮检查的间隔（秒） |
| `auto_refresh_cookie` | `true` | 是否自动刷新 Cookie |
| `cookie_refresh_interval` | `30` | Cookie 状态检查的最小间隔（分钟），避免每轮都请求 passport 接口 |
| `max_comment_pages` | `10` | 每个视频最多抓取多少页主评论（新版接口每页约 20 条）；每个楼中楼线程也最多翻这么多页（每页 10 条） |
| `max_video_pages` | `10` | 投稿视频列表最多抓取多少页 |

## [rate_limit]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `min_request_interval` | `2.0` | 两次 B 站请求之间的最小间隔（秒） |
| `max_retries` | `3` | 单个请求失败后的最大重试次数，`0` 表示不重试 |
| `retry_delay` | `5` | 重试基础延迟（秒），实际延迟为 `retry_delay * 2^n` 加随机抖动 |

重试策略同时作用于 B 站请求与 AI 调用，并遵守服务端返回的 `Retry-After`。

## [deepseek]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `api_key` | `""` | DeepSeek API Key，留空则不调用云端 AI |
| `base_url` | `https://api.deepseek.com` | API 地址 |
| `model` | `deepseek-flash` | 模型名，2026-09-10 起官方模型为 V4.1 Flash |
| `max_tokens` | `800` | 单次回复的最大 token 数 |
| `temperature` | `0.7` | 采样温度，仅在 `thinking = false` 时生效 |
| `thinking` | `false` | 是否启用思考模式，默认关闭 |
| `system_prompt` | 见下方示例 | 系统提示词，决定人设与语气 |

默认系统提示词：

```toml
system_prompt = "你是一个友善的B站UP主，请对评论做出自然、友好的回复。回复要简洁明了，控制在100字以内。"
```

`thinking = false` 的意义：线上模型默认开启思考模式，会先输出思维链再给正式回复；对评论自动回复来说既慢又贵，
且思考模式下 `temperature` 会被官方静默忽略。本项目在请求体里显式发送
`{"thinking": {"type": "disabled"}}`，不依赖服务端默认值。细节见 [AI 引擎与安全策略](ai-providers.md)。

## [ollama]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `base_url` | `http://127.0.0.1:11434` | Ollama 服务地址 |
| `model` | `qwen2.5:7b` | 本地模型名 |
| `timeout_secs` | `60` | 单次生成超时（秒），本地模型较慢可调大 |
| `system_prompt` | `""` | 留空则沿用 `[deepseek].system_prompt` |
| `max_tokens` | `200` | 单次生成的最大 token 数 |
| `temperature` | `0.7` | 采样温度 |
| `num_ctx` | `8192` | 上下文窗口。提示词含楼中楼、风格示例与评论，默认的 2048 容易被截断 |

## [openai]

任意实现标准 `/chat/completions` 与 `/models` 的服务都能接：OpenAI、OpenRouter、SiliconFlow、Moonshot、智谱、
LM Studio、vLLM、llama.cpp server 等。

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `base_url` | `https://api.openai.com/v1` | 需包含版本前缀，程序在其后拼接 `/chat/completions` 与 `/models` |
| `api_key` | `""` | 本地服务通常可留空 |
| `model` | `""` | 留空表示该引擎未配置，不参与启动与回退 |
| `max_tokens` | `800` | 单次生成的最大 token 数 |
| `temperature` | `0.7` | 采样温度 |
| `system_prompt` | `""` | 留空则沿用 `[deepseek].system_prompt` |
| `json_mode` | `true` | 是否请求 `response_format = json_object`；端点不支持时改 `false`，程序仍会容错解析 |
| `token_param` | `max_tokens` | token 上限字段名，推理模型改用 `max_completion_tokens` |
| `reasoning_effort` | `""` | `low` / `medium` / `high`；留空不发送。设置后不再发送 `temperature` |

## [ai]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `provider` | `deepseek` | 主引擎：`deepseek` / `ollama` / `openai` |
| `fallback` | `none` | 主引擎重试后仍失败时的备用引擎：`none` / `deepseek` / `ollama` / `openai` |
| `request_timeout_secs` | `45` | DeepSeek 与 OpenAI 兼容端点的单次请求超时；Ollama 用自身 `timeout_secs` |
| `daily_token_budget` | `0` | 每日 token 预算（输入 + 输出），`0` 表示不限制；超限后当天不再调用 AI |
| `input_price_per_million` | `0.0` | 输入 token 单价（元 / 百万 token），`0` 表示不估算费用 |
| `output_price_per_million` | `0.0` | 输出 token 单价（元 / 百万 token） |

### [ai.embedding]

语义去重：用 embedding 的余弦相似度判断「新回复是不是又在说同一句话」。

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `false` | 开启后改用 embedding 比对；关闭时按字符二元组（Jaccard）比对 |
| `base_url` | `""` | OpenAI 兼容的根地址，程序拼 `/embeddings`。留空时 Ollama 用 `{base_url}/v1`、OpenAI 兼容端点沿用其地址；DeepSeek 无 embedding 接口，必须显式填写 |
| `api_key` | `""` | 独立 Key，留空沿用当前 provider 的 Key |
| `model` | `text-embedding-3-small` | 向量模型，如 `bge-m3`、`nomic-embed-text` |
| `threshold` | `0.87` | 余弦相似度阈值（0~1），超过即视为重复并重写一次；`0` 关闭 |
| `candidates` | `24` | 每次比对取多少条近期回复向量 |

向量随回复落库在 `history` 库的 `reply_vectors` 表（只保留 90 天），换模型后旧向量不会被误用。
任何一步失败（端点未配置、超时、维度不一致）都会**静默退回字符相似度**，不会阻断回复本身。
语义阈值与 `[reply].dedupe_threshold` 相互独立：前者是余弦尺度，后者是字符重合尺度。

## [reply]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `true` | 自动回复总开关。关闭后只抓取与记录，不发表任何回复 |
| `prefix` | `""` | 回复前缀，拼在 AI 生成内容之前 |
| `max_process` | `10` | 每轮最多回复多少条，跨所有视频累计 |
| `reply_delay` | `2` | 两条回复之间的间隔（秒） |
| `like_enabled` | `false` | 回复成功后是否给该评论点赞 |
| `context_comments_count` | `0` | 附带多少条同视频的其他评论给 AI 参考，`0` 表示不附带 |
| `thread_context_max` | `6` | 楼中楼上下文向上追溯的父评论层数，`0` 表示不附带父评论链 |
| `style_examples_count` | `2` | 从历史回复中取多少条作为风格示例，`0` 表示关闭；只发送正文，不含用户信息 |
| `dedupe_threshold` | `0.82` | 新回复与近期回复的相似度阈值（0~1），超出则重写一次；`0` 表示关闭去重 |
| `only_bvid` | `""` | 只处理指定视频，填 BVID（如 `BV1xx411c7mD`）；留空处理全部投稿 |
| `like_user_video_enabled` | `false` | 是否点赞评论者的最新视频 |
| `like_user_video_only_followers` | `false` | 上面这一项是否只对「关注了你」的用户生效 |
| `chained_reply_enabled` | `true` | 是否递归回复楼中楼（子评论） |
| `max_reply_depth` | `3` | 楼中楼递归的最大层级 |
| `dry_run` | `false` | 预览模式：走完整流程生成回复并写日志，但不实际发表、不记录历史 |

`only_bvid` 是「目标」而不是「过滤器」：填了它就直接只处理该视频，不抓取投稿列表，因此也不再要求配置 `uid`。

### [reply.memory]

常客记忆：把与同一位用户最近的「他留言 / 你回复」注入提示词，让回复能接上前文或称呼。

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `true` | 总开关 |
| `count` | `3` | 注入最近多少条往来，`0` 表示不注入 |
| `max_chars` | `100` | 每条评论 / 回复各自截断的字符数（下限 20） |

数据来源是本机的 `history.db`，只取「已经成功发表」的记录，**不额外调用模型**，也不会上传历史库。
注入的内容用 `<user_memory>` 边界包裹并做同样的不可信文本清洗。

### [reply.self_check]

回复自检：发表前让模型以审稿人视角给回复打分，低于阈值时直接采用它给出的改写版本。

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `false` | 总开关。开启后每次生成多消耗一次调用 |
| `min_score` | `70` | 低于该分数（0~100）才采用改写版本 |

自检返回 `{"score","problems","rewrite"}`；返回内容无法解析或调用失败时一律沿用原回复，不会把 JSON 当正文发布。

### [reply.ai_guard]

AI 安全门要求模型输出结构化 JSON 决策，广告、引战、敏感、无意义评论直接跳过。

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `true` | 总开关。关闭后恢复为「模型直接返回回复正文」 |
| `skip_spam` | `true` | 跳过广告/引流 |
| `skip_toxic` | `true` | 跳过辱骂/引战 |
| `skip_sensitive` | `true` | 跳过敏感话题 |
| `skip_meaningless` | `true` | 跳过无意义灌水 |
| `min_confidence` | `0.6` | 跳过判断的置信度阈值，低于该值的跳过不生效，宁可回复也不误伤 |
| `review_low_confidence` | `true` | 置信度不足时追加一次复核调用 |
| `store_skips` | `true` | 把跳过的评论写入数据库，下一轮不再重复调用 AI |

### [reply.keyword_filter]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `false` | 总开关 |
| `whitelist` | `""` | 白名单关键词，逗号分隔；非空时评论必须命中才回复 |
| `blacklist` | `""` | 黑名单关键词，逗号分隔；命中任一即跳过 |
| `mode` | `any` | 白名单匹配方式：`any`（任一命中）/ `all`（全部命中） |
| `match_case` | `false` | 是否区分大小写 |

### [reply.length_filter]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `false` | 总开关 |
| `min_length` | `0` | 最短字符数，`0` 表示不限制 |
| `max_length` | `500` | 最长字符数，`0` 表示不限制 |

长度按字符数（Unicode 字符，不是字节）计。

### [reply.user_filter]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `false` | 总开关 |
| `whitelist` | `""` | 白名单 UID，逗号分隔；非空时只回复这些用户 |
| `blacklist` | `""` | 黑名单 UID，逗号分隔 |

## [video_cache]

投稿视频列表的磁盘缓存，用于减少每轮的视频列表请求。

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `expire_time` | `43200` | 缓存过期时间（秒），默认 12 小时 |
| `cache_file` | `video_cache.json` | 缓存文件名，相对数据目录 |

## [cache]

> [!NOTE]
> 这个段落**不产生任何行为**。Rust 版没有 Python 版那层 GET 响应缓存，`enabled` / `expire_time`
> 只为兼容旧配置而保留解析，界面也不再展示。要清缓存请改 `[video_cache]`。

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `true` | 仅解析，无行为 |
| `expire_time` | `300` | 仅解析，无行为 |

## [logging]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `level` | `INFO` | `ERROR` / `WARN` / `INFO` / `DEBUG` / `TRACE`，`WARNING` 写法也兼容 |
| `file` | `logs/bot.log` | 日志文件路径，相对路径基于数据目录；超过 5MB 自动轮转为 `bot.log.1` |
| `console` | `true` | 是否同时输出到标准输出 |

正式版没有控制台窗口，日志文件是唯一的排查手段。级别支持热更新。

## [auth]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `enabled` | `false` | 是否启用启动密码保护 |
| `password` | `""` | bcrypt 哈希，请在「系统设置」页面修改，不要手改 |

启用后应用启动会先进入锁屏，验证通过才进入主界面。

## [app]

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `autostart` | `false` | 开机自启，写入当前用户注册表 `Run` 项，无需管理员权限 |
| `close_action` | `ask` | 关闭主窗口时：`ask` 每次询问 / `tray` 最小化到托盘 / `exit` 直接退出 |
| `auto_start_bot` | `true` | 配置完整（已登录 + 已配置 AI）时启动即开始运行机器人 |
| `auto_update` | `true` | 安装版启动时自动检查并下载更新（优先 `gh-proxy.com`，失败回退 GitHub 直连）；关闭后仍可在「系统设置 → 软件更新」手动检查 |
| `setup_complete` | `false` | 是否已完成首次配置向导 |
| `agreement_version` | `0` | 已同意的《用户协议》与《隐私政策》版本（`0` 表示尚未同意）；低于软件内置协议版本时启动需在界面同意。同意前不会自动检查更新或自动启动机器人，由界面写入，不建议手改 |

## 相关文档

| 文档 | 内容 |
| --- | --- |
| [AI 引擎与安全策略](ai-providers.md) | 三家引擎的差异、回退、安全门、提示注入防护、常客记忆、语义去重、回复自检、用量预算 |
| [数据与备份](data-and-backup.md) | 数据目录、文件清单、备份迁移、卸载清理 |
| [常见问题](troubleshooting.md) | 不回复、登录失效、限流、Ollama 连不上等排查 |
