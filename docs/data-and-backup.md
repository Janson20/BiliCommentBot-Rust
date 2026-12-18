# 数据与备份

所有运行时数据都集中在一个目录里，**不在安装目录、也不在进程的当前工作目录**。备份、迁移、排查问题都只围绕这个目录。

## 数据目录在哪

解析顺序（取第一个命中项）：

| 优先级 | 规则 | 结果 |
| --- | --- | --- |
| 1 | 环境变量 `BILICOMMENTBOT_DATA_DIR` | 使用该路径 |
| 2 | Windows 有 `%APPDATA%` | `%APPDATA%\BiliCommentBot-RS` |
| 3 | 其它平台，或没有 `APPDATA` | 可执行文件同级的 `BiliCommentBot-RS\` |
| 4 | 以上都失败 | 当前目录下的 `BiliCommentBot-RS\` |

Windows 上通常是：

```text
C:\Users\<你的用户名>\AppData\Roaming\BiliCommentBot-RS\
```

「系统设置 → 清空所有数据」的确认框里会直接显示当前生效的数据目录，不必猜。

> [!NOTE]
> 开发模式（`npm run tauri dev`）与 `cargo test` 通过 `src-tauri/.cargo/config.toml` 把
> `BILICOMMENTBOT_DATA_DIR` 指向 `src-tauri/target/dev-data`，所以调试不会污染你正在用的正式数据。

## 文件清单

| 文件 | 内容 | 是否含敏感信息 |
| --- | --- | --- |
| `config.toml` | 全部配置，含 Cookie 与 API Key | 是 |
| `bilibili_cookie.json` | 扫码登录写入的会话凭证 | 是 |
| `history.db` | 回复历史、去重依据、AI 跳过记录、每日用量、回复向量（SQLite） | 是（含评论内容与 UID） |
| `history.db-wal` / `history.db-shm` | SQLite 的 WAL 与共享内存文件，正常运行时会存在 | 是 |
| `video_cache.json` | 投稿视频列表缓存 | 否 |
| `app.lock` | 单实例锁文件，进程退出即释放 | 否 |
| `logs\bot.log` | 运行日志，超过 5MB 轮转为 `bot.log.1` | 是（日志可能带 UID 与回复正文） |
| `updates\` | 自动更新下载的安装包缓存，由 SHA-256 校验；清空数据时一并移入回收站 | 否 |
| `history.json` / `history.json.bak` | 旧版 JSON 历史，首次启动会迁移进 `history.db` | 是 |

`history.db` 里的表：

| 表 | 用途 |
| --- | --- |
| `history` | 已回复的评论 ID、正文、时间，是去重的依据 |
| `ignored_comments` | AI 安全门跳过的评论及原因，避免每轮重复调用 AI |
| `ai_usage_daily` | 每日调用量、输入/输出 token、跳过数、失败数 |
| `reply_vectors` | 语义去重用的回复向量（`model` / `dims` / `vector` BLOB），按模型隔离并只保留 90 天 |

## 备份与迁移

**备份**：关闭程序后复制整个数据目录即可。运行中复制也没问题，但 SQLite 正在写入时可能拿到不一致的快照，
所以更稳妥的做法是先退出程序。

**换机器**：把整个目录拷到新机器的同一位置（`%APPDATA%\BiliCommentBot-RS`），启动即恢复登录状态、
配置与历史；不需要重新扫码。

**多份配置**：想同时维护两套配置（例如云端模型与本地模型各一套），可以用环境变量指向不同目录：

```powershell
$env:BILICOMMENTBOT_DATA_DIR = "D:\BiliBot-data\ollama"
& "<安装目录>\BiliCommentBot-RS.exe"
```

两个目录互不影响，各自的 `app.lock` 也互不冲突，因此可以同时运行两个实例——但**不要**让同一个 B 站账号
在两个实例里同时回复同一批评论，历史库是分开的，去重不会共享。

## 从旧版本升级

旧版本把数据写在进程的工作目录（开发模式是 `src-tauri/`，安装后是安装目录）。新版本首次启动时自动迁移：

- 来源：当前工作目录、可执行文件所在目录；
- 目标：上表的数据目录；
- 规则：**只在目标文件不存在时迁移**，绝不覆盖已有数据；跨盘符时退化为复制后删除；
- 日志目录 `logs\` 同样整体迁移。

迁移完成后原位置的文件会被移走（不是复制），所以不要在两个位置同时保留不同版本。

## 清空与卸载

**清空所有数据**（「系统设置 → 清空所有数据」）：

1. 确认框先列出将被处理的文件清单，需要输入确认文字；
2. 停止机器人、关闭数据库连接（WAL checkpoint 刷盘）；
3. 只把数据目录内的已知文件**移入回收站**，不会碰程序目录或工作目录；
4. 没有可清理文件时不会退出应用，而是提示「没有可清理的数据文件」。

**卸载**：卸载程序**不会**删除数据目录（刻意为之，避免误删历史）。想彻底清理，先清空数据再卸载，
或卸载后手动删除 `%APPDATA%\BiliCommentBot-RS`。

## 安全须知

> [!IMPORTANT]
> 历史版本曾把含 B 站会话 Cookie 与 API Key 的 `config.toml` 提交进公开仓库，并从版本控制历史中移除。
> 如果你曾 clone 过该仓库，**必须吊销当年泄露过的 B 站会话与 API Key**——删除文件不足以挽回已经泄露的凭证。

现有防护：

- `.gitignore` 按文件名（不带根锚定）屏蔽 `config.toml`、`bilibili_cookie.json`、`history.db`、`video_cache.json`、`logs`、`*.log`；
- CI 的 `ci.yml` 会遍历 `git ls-files`，一旦发现这些文件被跟踪就构建失败；
- 手动填写 Cookie 时**先校验再落盘**，校验失败会完整回滚到原有凭证；
- 前端只用 `invoke` / `event.listen` / `dialog.open` / `opener.openUrl`，Tauri 2 通过 `src-tauri/capabilities/default.json` 最小授权：`core:event:default`、`dialog:allow-open`、`opener:allow-open-url`、`opener:allow-default-urls`。

另外注意：`config.toml` 与 `bilibili_cookie.json` 是明文存储的，任何能读你用户目录的进程都能拿到。
共用电脑时请启用 `[auth]` 启动密码——它只挡住界面，不能保护磁盘上的文件。

## 相关文档

| 文档 | 内容 |
| --- | --- |
| [配置参考](configuration.md) | `config.toml` 全部字段与默认值 |
| [AI 引擎与安全策略](ai-providers.md) | 用量统计与跳过记录的含义 |
| [常见问题](troubleshooting.md) | 历史库打不开、重复启动、日志在哪 |
