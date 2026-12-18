<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="88" alt="BiliCommentBot-RS 应用图标：B 站风格的对话机器人">
</p>

<h1 align="center">BiliCommentBot-RS</h1>

<p align="center"><strong>B站评论自动回复机器人，Rust + Tauri 2 桌面应用，模型可跑在云端也可以跑在本机。</strong></p>

<p align="center">
  <a href="https://github.com/Janson20/BiliCommentBot-Rust/actions/workflows/ci.yml"><img src="https://github.com/Janson20/BiliCommentBot-Rust/actions/workflows/ci.yml/badge.svg" alt="CI 状态"></a>
  <a href="https://github.com/Janson20/BiliCommentBot-Rust/releases"><img src="https://img.shields.io/github/v/release/Janson20/BiliCommentBot-Rust?label=release" alt="最新版本"></a>
  <a href="https://github.com/Janson20/BiliCommentBot-Rust/releases"><img src="https://img.shields.io/github/downloads/Janson20/BiliCommentBot-Rust/total" alt="下载量"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="许可证 MIT"></a>
  <a href="https://github.com/Janson20/BiliCommentBot-Rust/releases"><img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-lightgrey" alt="平台 Windows 10/11 x64"></a>
  <a href="docs/development.md"><img src="https://img.shields.io/badge/rust-1.94%2B-orange" alt="Rust 1.94 及以上"></a>
  <a href="https://tauri.app"><img src="https://img.shields.io/badge/Tauri-2.13-24C8DB" alt="Tauri 2.13"></a>
</p>

<p align="center">
  <a href="#这是什么">这是什么</a> ·
  <a href="#功能">功能</a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#配置">配置</a> ·
  <a href="#工作方式">工作方式</a> ·
  <a href="#文档">文档</a> ·
  <a href="#常见问题">常见问题</a> ·
  <a href="#开发与贡献">开发与贡献</a>
</p>

---

## 这是什么

**BiliCommentBot-RS 是一个 B站评论自动回复桌面机器人。** 它定时轮询你投稿视频下的新评论，按关键词、长度、用户 UID 规则过滤，把通过过滤的评论交给 AI 生成回复，再以你的账号发表；每一步都写入本地 SQLite，用于去重、跳过记录与用量统计。

它解决的问题很具体：UP 主想回评论但回不过来，而直接让大模型自由发挥又容易踩坑——广告灌水也回、引战也回、同一句话换个说法反复回。所以这里有三层约束：

- **生成前过滤**：关键词、长度、UID 黑白名单，命中即跳过，不消耗 token；
- **生成时判断**：AI 安全门要求模型输出结构化决策，广告、引战、敏感、无意义评论直接跳过，并给出风险与置信度；
- **生成后校验**：与近期回复做相似度比对，过于相似就重写一次。

整个应用是 Windows 原生桌面程序，不依赖 Docker、不需要开浏览器：安装包 NSIS 版 2.79 MB、MSI 版 3.82 MB（Tauri 2.13 本地构建产物实测），前端脚本与样式约 205 KB、gzip 后约 59 KB，所有配置与历史都在本机 `%APPDATA%\BiliCommentBot-RS`。

> [!NOTE]
> 当前稳定版为 v1.0.0；`main` 分支含尚未发版的改动，逐条记录在 [CHANGELOG.md](CHANGELOG.md)。

---

## 功能

### AI 回复

- **三种引擎可切换** - DeepSeek（云端）、Ollama（本地模型）、任意 OpenAI 兼容端点（OpenAI / OpenRouter / SiliconFlow / LM Studio / vLLM 等），改一行配置即可换。[配置说明](docs/configuration.md)
- **失败自动回退** - 主引擎按重试策略耗尽后，按 `[ai] fallback` 切换到备用引擎一次，日志与界面标明本轮是否走了回退。[细节](docs/ai-providers.md)
- **AI 安全门** - 单次调用返回 `{action, reason, risk, confidence, reply}`，广告、引战、敏感、无意义评论跳过；低置信度的跳过不生效，可追加一次复核。[细节](docs/ai-providers.md)
- **提示注入防护** - 视频标题、简介、评论全部先清洗 HTML/XML 标签与控制字符，再用 `<video>` / `<thread>` / `<comment>` 边界包裹为不可信数据；正文截断到 2000 字符。[细节](docs/ai-providers.md)
- **上下文与去重** - 楼中楼按「根评论 → 父评论」链路传入，历史回复作为风格示例，新回复与近期回复的字符二元组相似度超阈值时重写一次。
- **常客记忆** - 按评论者 UID 从本地历史库取出最近几次往来，拼成 `<user_memory>` 注入提示词，回复能接上前文或称呼；只读本地、不额外调用模型，默认开启。
- **语义去重** - 可选 `[ai.embedding]`：用 OpenAI 兼容的 `/embeddings` 把回复落成向量，余弦相似度超阈值就重写一次，能识别「换一种说法」的重复；端点不可用时自动退回字符比对。
- **回复自检** - 可选 `[reply.self_check]`：发表前由模型以审稿人视角打 0~100 分，低于阈值直接采用它给出的改写版本；多一次调用，默认关闭。
- **试跑** - 配置页「AI」标签内用任意评论跑完整流程，显示决策、风险、置信度、token、耗时与自检分数，不发表、不写历史。
- **用量与预算** - 解析三家引擎的 token 用量并落库，仪表盘显示今日调用量、跳过数、失败数与估算费用；日预算耗尽后当天停止调用 AI 并提醒。

### 回复控制

- **三重过滤** - 关键词黑白名单（支持 `any` / `all` 匹配与大小写开关）、评论长度区间、用户 UID 黑白名单，可分别开关。
- **上限与节奏** - `max_process` 是每轮跨所有视频的累计上限；另有请求最小间隔、单条回复间隔、指数退避重试。
- **预览模式** - `[reply] dry_run = true` 时走完整流程生成回复并写日志，但不发表、不记历史，适合先看效果再放开。
- **楼中楼递归** - 递归回复子评论，层级由 `max_reply_depth` 控制，回复挂到被回复的那条评论下，并做跨页去重。
- **点赞可选** - 回复后点赞该评论；可选点赞评论者的最新视频，并限制为「只对关注了你的用户」。
- **长度保护** - 超过 B站 1000 字符上限的回复会被主动截断并记录警告，而不是提交后被服务端拒绝。

### 运行与运维

- **托盘常驻** - 关闭窗口时按 `[app] close_action` 询问 / 最小化到托盘 / 直接退出；托盘菜单提供显示主窗口、启动机器人、停止机器人、立即检查、退出程序。
- **开机自启** - 写入当前用户注册表 `Run` 项（无需管理员权限），开机后带 `--minimized` 静默启动到托盘不弹窗。
- **启动即工作** - `[app] auto_start_bot` 让配置完整的机器在启动时自动开始运行，而不只是拉起一个待在托盘的图标。
- **异常横幅** - 登录失效、缺少 `bili_jct`、连续失败达 5 次时，界面上常驻横幅提醒，不只写进日志。
- **日志落盘** - 按 `[logging]` 写入 `logs/bot.log`，级别支持热更新，超过 5MB 自动轮转；正式版没有控制台，日志文件是唯一排查手段。
- **单实例保护** - 数据目录下的 `app.lock` 文件锁，重复启动会提示并退出，进程崩溃由系统释放锁。
- **自动更新** - 安装版启动后自动检查 GitHub Releases，发现新版本后自动下载并校验 SHA-256，完成后再由你确认重启安装；安装包下载优先走 `gh-proxy.com` 镜像，失败自动回退 GitHub 直连。可在「系统设置 → 软件更新」手动检查或关闭启动自动检查。

### 界面

- **首次配置向导** - 登录 B站 → 选 AI 引擎 → 回复设置 → 安全设置 → 完成，约 2~3 分钟；也支持从 Python 版一键迁移配置与历史。
- **配置热更新** - 界面保存后立即生效，机器人不必重启；程序不认识的配置字段在保存时会被原样保留，不会被界面抹掉。
- **七个页面** - 仪表盘、扫码登录、配置编辑、日志查看、回复历史、系统设置、首次向导；「立即检查」可手动触发下一轮扫描。
- **密码锁屏** - 启用后启动即锁屏，密码用 bcrypt 哈希存储，旧版 SHA-256 哈希会自动升级。
- **数据统一存放** - 配置、Cookie、历史库、缓存、日志都在 `%APPDATA%\BiliCommentBot-RS`，升级重装不丢，旧版本遗留在程序目录的数据首次启动自动迁移。

---

## 快速开始

### 1. 下载安装

从 [Releases](https://github.com/Janson20/BiliCommentBot-Rust/releases) 下载任意一种安装包，双击安装：

| 安装包 | 大小 | 说明 |
| --- | --- | --- |
| `BiliCommentBot-RS_<版本>_x64-setup.exe`（NSIS） | 约 2.8 MB | 推荐，安装快，自带卸载程序 |
| `BiliCommentBot-RS_<版本>_x64_en-US.msi`（MSI） | 约 3.8 MB | 适合企业环境用组策略分发 |

系统要求：Windows 10 / 11 x64。界面依赖 WebView2 运行时：Windows 11 已内置，Windows 10 一般随 Microsoft Edge 预装；若提示缺失，装一次微软的 Evergreen Runtime 即可。

安装后可在应用内「系统设置 → 软件更新」检查并安装新版本：启动时会自动检查并下载更新（`[app] auto_update` 默认开启），安装包优先从 `gh-proxy.com` 下载，失败回退 GitHub 直连；发布包附带 `SHA256SUMS.txt`，安装前会校验文件完整性。开发模式与便携版只提示更新，不执行自动安装。

### 2. 走完首次向导

首次启动自动弹出向导，整个流程约 2~3 分钟：

| 步骤 | 你需要做的 | 能否跳过 |
| --- | --- | --- |
| 1 登录 B站 | 用 B站 App 扫码，或手动粘贴 Cookie（会先校验） | 否 |
| 2 选择 AI 引擎 | 填 DeepSeek API Key，或选本地 Ollama（可自动检测） | 否 |
| 3 回复设置 | 前缀、每轮处理数、楼中楼、是否点赞 | 是 |
| 4 安全设置 | 设置启动密码 | 是 |
| 5 完成 | 确认配置摘要，进入仪表盘 | — |

向导里也可以选「从旧版迁移」，直接指向 Python 版 BiliCommentBot 的项目文件夹，一次性导入 `config.toml`、Cookie、历史与视频缓存，不必重新扫码。

### 3. 先预览，再放开

正式开跑前建议先验证生成质量，本步骤不会发表任何内容。在「配置 → 回复」勾选「预览模式」（即 `[reply] dry_run = true`）并保存，
或直接改配置文件的对应字段：

```toml
[reply]
dry_run = true
```

点仪表盘的「立即检查」，在「日志查看」里会看到每轮抓到的视频数、评论数与生成的回复正文。确认满意后取消预览模式即可。

更快的验证方式：打开「配置 → AI」标签底部的「试跑」，输入一段评论点一次，就能看到完整的决策、回复、
token 与耗时，不需要等下一轮抓取，也不会发表任何内容。

### 4. 确认它真的在工作

侧边栏底部的状态点变绿并显示「运行中」，日志里按顺序出现这几行即为正常：

```text
机器人已启动
获取到 3 个视频
BV1xxxxxxxxx 获取到 42 条评论（含楼中楼）
```

没看到新评论时，注意 `check_interval` 默认是 60 秒一轮，且已回复过的评论不会重复回复。

### 5. 自己编译（可选）

| 依赖 | 版本要求 |
| --- | --- |
| Rust | 1.94 或更高（Tauri 2.13 与 dialog 插件需要） |
| Node.js | 18 或更高 |
| Visual Studio Build Tools | 需勾选「使用 C++ 的桌面开发」 |
| WiX Toolset v3 | 仅打包 MSI 时需要 |

```powershell
npm install
npm run tauri dev      # 开发模式
npm run tauri build    # 产出 exe + MSI + NSIS
```

更完整的构建、测试与发版流程见 [开发与发版](docs/development.md)。

---

## 配置

配置文件是 TOML，位于用户数据目录（Windows 为 `%APPDATA%\BiliCommentBot-RS\config.toml`）；日常调整直接用界面「配置编辑」页面即可，保存即生效。

最小可用配置：

```toml
[ai]
provider = "deepseek"

[deepseek]
api_key = "sk-xxxxxxxx"
model = "deepseek-flash"

[reply]
enabled = true
```

常用段落一览：

| 段落 | 管什么 | 文档 |
| --- | --- | --- |
| `[bilibili]` | 登录状态、检查间隔、抓取页数上限 | [配置参考](docs/configuration.md#bilibili) |
| `[ai]` `[deepseek]` `[ollama]` `[openai]` | 用哪个引擎、回退顺序、超时与预算 | [AI 引擎](docs/ai-providers.md) |
| `[ai.embedding]` | 语义去重的向量端点、模型与阈值 | [AI 引擎](docs/ai-providers.md#语义去重) |
| `[reply]` 及子表 | 总开关、前缀、上限、楼中楼、过滤、安全门、常客记忆、回复自检 | [配置参考](docs/configuration.md#reply) |
| `[rate_limit]` | 请求间隔、重试次数与退避基数 | [配置参考](docs/configuration.md#rate_limit) |
| `[logging]` `[auth]` `[app]` | 日志、启动密码、托盘与自启 | [配置参考](docs/configuration.md#logging) |

带注释的完整字段说明见 [`src-tauri/config.example.toml`](src-tauri/config.example.toml)，它只是参考文件，程序不会读取它。

---

## 数据与备份

所有运行时数据集中在一个目录，备份就是复制这个目录：

| 文件 | 内容 |
| --- | --- |
| `config.toml` | 全部配置，含 Cookie 与 API Key |
| `bilibili_cookie.json` | 扫码登录的会话凭证 |
| `history.db` | 回复历史、去重依据、AI 跳过记录、每日用量、语义去重向量（SQLite） |
| `video_cache.json` | 投稿视频列表缓存 |
| `logs\bot.log` | 运行日志，5MB 轮转 |

「系统设置 → 清空所有数据」会先列出清单再要求输入确认文字，只处理数据目录内的已知文件并移入回收站；卸载程序**不会**删除这个目录。目录解析规则、迁移与多实例用法见 [数据与备份](docs/data-and-backup.md)。

> [!IMPORTANT]
> 历史版本曾把含 B站会话 Cookie 与 API Key 的 `config.toml` 提交进公开仓库（已从版本控制与历史中移除）。**如果你曾 clone 过该仓库，必须吊销当时泄露的 B站 会话与 API Key**——删除文件并不能挽回已泄露的凭证。

---

## 工作方式

```mermaid
flowchart TD
    T[定时器: check_interval] --> V[拉取投稿视频列表]
    V --> C[拉取评论与楼中楼]
    C --> F{过滤规则}
    F -- 命中关键词/长度/UID --> X[跳过并记日志]
    F -- 通过 --> M[读取常客记忆]
    M --> S{AI 安全门}
    S -- 广告/引战/敏感/无意义 --> Y[写入跳过记录, 下轮不再调用]
    S -- 可回复 --> G{相似度去重: 字符 / 语义}
    G -- 与近期回复过于相似 --> R[重写一次]
    G -- 通过 --> Q{回复自检}
    R --> Q
    Q -- 分数低于阈值 --> W[采用改写版本]
    Q -- 通过或未开启 --> P[发表回复 / 可选点赞]
    W --> P
    P --> DB[(history.db: 历史 / 用量 / 向量)]
```

关键取舍：

- **本地优先**：不做云端账号体系，不收集任何遥测；评论是否离开本机，取决于你选的引擎。
- **失败可见**：登录失效、连续失败、预算耗尽都会推到界面横幅，而不是只在日志里留一行。
- **重试有上限**：所有 B站 请求与 AI 调用共用一个 `RetryPolicy`，限流码 `-509`、`-412`、`-799`、`412`、`10403` 都按指数退避处理，并遵守 `Retry-After`。
- **增强项都可关**：常客记忆只读本地库、不产生调用；语义去重与回复自检分别需要向量端点与额外一次生成，默认关闭，失败时自动降级而不是让回复失败。

### 与 Python 版的关系

本仓库是 [BiliCommentBot（Python Web UI 版）](https://github.com/Janson20/BiliCommentBot) 的完整移植，配置文件格式保持一致，可从向导直接迁移。

| 维度 | Python Web UI 版 | Rust Tauri 版 |
| --- | --- | --- |
| 启动方式 | `python main.py` 后开浏览器 | 双击 exe，系统托盘常驻 |
| 安装包 | 需 Python 环境 / Docker | 2.79 MB（NSIS）/ 3.82 MB（MSI） |
| 后端运行时 | Python 解释器 | 无，静态编译进单个 exe |
| 新增能力 | — | 配置向导、Ollama 本地模型、OpenAI 兼容端点、AI 安全门、用量预算、托盘与开机自启 |

---

## 文档

| 从这里开始 | 你会找到什么 |
| --- | --- |
| [配置参考](docs/configuration.md) | 每个配置段、字段、默认值与语义，含旧配置兼容说明 |
| [AI 引擎与安全策略](docs/ai-providers.md) | 三家引擎差异与选型、回退机制、安全门字段、提示注入防护、常客记忆、语义去重、回复自检、用量预算 |
| [数据与备份](docs/data-and-backup.md) | 数据目录解析顺序、文件清单、备份迁移、升级与清理、安全须知 |
| [开发与发版](docs/development.md) | 环境要求、目录结构、测试与 clippy、`release.py` 发版、CI 工作流 |
| [常见问题与排查](docs/troubleshooting.md) | 不回复、登录失效、限流、Ollama 连不上、历史库损坏等按现象排查 |
| [CHANGELOG.md](CHANGELOG.md) | 未发版改动；已发布版本见 [Releases](https://github.com/Janson20/BiliCommentBot-Rust/releases) |
| [config.example.toml](src-tauri/config.example.toml) | 带注释的完整配置参考，不含任何凭证 |

---

## 常见问题

**会不会把评论发到不该去的地方？**
取决于你选的引擎：Ollama 全程在本机，评论不离开电脑；DeepSeek 与 OpenAI 兼容端点会把评论正文与上下文发到对应服务商。项目本身没有任何遥测与云端账号。

**会不会在我不在的时候乱回复？**
建议第一次先把 `dry_run` 设成 `true` 观察一轮。正式运行时仍有三道闸：过滤规则、AI 安全门、`max_process` 每轮上限；随时可从界面或托盘菜单停止，停止会等待当前操作收尾并取消尚未发表的回复。

**API Key 与 Cookie 存在哪？安全吗？**
存在本机 `%APPDATA%\BiliCommentBot-RS\config.toml`，明文。共用电脑请启用启动密码——它只挡界面，不加密磁盘文件。详见[数据与备份](docs/data-and-backup.md#安全须知)。

**开机自启后机器人会自动开始吗？**
会。配置完整（已登录 + 已配好 AI）且 `[app] auto_start_bot = true`（默认）时，启动后自动进入运行状态，窗口静默留在托盘。

**支持 Windows 以外的系统吗？**
目前只在 Windows 10/11 x64 上构建与测试。代码层面路径解析、托盘都有非 Windows 分支，但开机自启只实现了 Windows 注册表，其他平台需要自行处理。

**回复质量不满意怎么办？**
先改 `system_prompt`（决定人设与语气），再调 `temperature`（DeepSeek 需先关闭思考模式才生效），必要时打开 `[reply] style_examples_count` 让它模仿你的历史回复。细节见 [AI 引擎](docs/ai-providers.md)。

更多按现象排查的条目见 [常见问题与排查](docs/troubleshooting.md)。

---

## 开发与贡献

```powershell
npm install
npm run build          # 先生成 dist/，Rust 编译期内嵌前端产物
cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test             # 当前 136 个单元测试
```

- 提交遵循[约定式提交](https://www.conventionalcommits.org/zh-hans/)，说明用中文（`feat:` / `fix(scope):` / `docs:` 等），Release 说明由 CI 自动生成。
- 提 PR 前请跑通 `cargo clippy --all-targets -- -D warnings` 与 `cargo test`；涉及界面的改动请附上前后截图。
- 不要提交 `config.toml`、`bilibili_cookie.json`、`history.db`、`video_cache.json`、`logs/` 等运行时文件，CI 会检查并直接失败。
- 测试与开发模式的数据落在 `src-tauri/target/dev-data`，不会碰你正在用的正式数据。

完整的目录结构、模块职责与发版流程见 [开发与发版](docs/development.md)。

---

## 许可证与免责声明

本项目以 [MIT 许可证](LICENSE) 发布。

使用的是 B站 的公开 Web/APP 接口，未获得官方授权；接口可能随时变更，导致功能失效。使用本工具造成的一切后果（包括但不限于账号被限制、评论被删除）由使用者自行承担。请合理设置请求间隔与每轮上限，不要用它刷评论或进行任何形式的骚扰。
