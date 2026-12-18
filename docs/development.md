# 开发与发版

面向要改代码或自己构建安装包的开发者。只想知道怎么用，看 [README](../README.md)。

## 环境要求

| 依赖 | 版本 | 用途 |
| --- | --- | --- |
| Rust | 1.94 或更高 | `rust-version` 声明在 `src-tauri/Cargo.toml`；Tauri 2.13 与 `tauri-plugin-dialog` 2.9 要求 1.94（单实例锁用到的 `File::try_lock` 自 1.89 稳定） |
| Node.js | 18 或更高 | 前端构建（Vite 5 + Svelte 4），CI 用 20 |
| Visual Studio Build Tools | 含「使用 C++ 的桌面开发」 | MSVC 链接器与 Windows SDK |
| WebView2 Runtime | — | Windows 11 内置、Windows 10 通常随 Edge 预装；缺失时界面无法渲染，装 Evergreen Runtime 即可 |
| WiX Toolset v3 | — | 仅打包 MSI 需要，NSIS 不需要 |

## 本地运行

```powershell
git clone https://github.com/Janson20/BiliCommentBot-Rust.git
cd BiliCommentBot-Rust

npm install
npm run tauri dev     # 开发模式，前端热更新，Rust 端改动会重新编译
```

首次编译要下载并构建全部 Rust 依赖，视网络与机器性能需要数分钟。

## 构建安装包

```powershell
npm run tauri build
```

产物位置：

| 产物 | 路径 |
| --- | --- |
| 可执行文件 | `src-tauri/target/release/bili-comment-bot-rs.exe`（cargo 产出的原始二进制，安装包里会按 productName 改名） |
| MSI 安装包 | `src-tauri/target/release/bundle/msi/` |
| NSIS 安装包 | `src-tauri/target/release/bundle/nsis/` |

发行版启用 LTO、`opt-level = "s"`、`strip`、`codegen-units = 1`（见 `Cargo.toml` 的 `[profile.release]`），
构建耗时明显长于 debug，换来更小的体积。

## 测试与检查

```powershell
npm run build                          # 必须先有 dist/：tauri::generate_context! 在编译期内嵌前端产物
cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
```

- 单元测试分布在各模块的 `#[cfg(test)] mod tests` 里，当前共 136 个，覆盖签名、BVID 转换、配置兼容、
  提示词清洗与相似度、常客记忆注入、embedding 解析与余弦相似度、重试策略、日志轮转、路径解析与旧数据迁移、单实例锁等。
- 跑 `cargo check` / `cargo test` 前如果没构建过前端，会因为缺少 `dist/` 直接编译失败，先 `npm run build`。
- 测试与开发模式的数据都落在 `src-tauri/target/dev-data`，不会污染 `%APPDATA%` 下的正式数据。

## 目录结构

```mermaid
flowchart LR
    subgraph FE[前端 Svelte]
        P[pages: 仪表盘/登录/配置/日志/历史/设置/向导]
        L[lib: api / stores / router / setup]
    end
    subgraph BE[Rust 后端]
        C[commands.rs: 35 个 Tauri 命令]
        U[updater*.rs: 自动更新]
        B[bot.rs: 主循环]
        A[ai.rs + prompt.rs]
        D[启动与系统集成]
        H[history.rs: SQLite]
    end
    subgraph EXT[外部]
        BI[B站 Web/APP 接口]
        MODELS[DeepSeek / Ollama / OpenAI 兼容]
    end

    P --> L
    L -- invoke / event --> C
    C --> B
    C --> H
    C --> U
    B --> A
    B --> BI
    B --> H
    A --> MODELS
    D --> B
```

| 模块 | 职责 |
| --- | --- |
| `src-tauri/src/main.rs` | 启动流程：旧数据迁移、日志初始化、托盘、单实例锁、窗口显隐、自动启动机器人 |
| `commands.rs` | 前后端唯一接口，35 个 `#[tauri::command]`（含 AI 试跑 `preview_ai_reply` 与自动更新命令） |
| `bot.rs` | 主循环编排：拉视频 → 拉评论 → 过滤 → AI → 发表 → 落库，处理每轮预算与配置热更新 |
| `config.rs` | TOML 解析（`RawConfig` 保留未知字段）与运行时配置 |
| `ai.rs` / `prompt.rs` | 统一 AI 调度、回退、安全门、常客记忆注入、相似度去重、回复自检、用量统计；提示词构建与注入防护 |
| `deepseek.rs` / `ollama.rs` / `openai.rs` | 三个 provider 的请求与响应解析 |
| `embedding.rs` | 语义去重的 embedding 客户端：端点推断、批量向量请求、余弦相似度、向量编解码 |
| `comment_fetcher.rs` / `video_fetcher.rs` | 评论与楼中楼、投稿列表与视频缓存 |
| `reply.rs` | 发表回复、点赞评论、点赞用户视频、粉丝判断 |
| `history.rs` | `history.db` 的建表、查询、去重、跳过记录、用量汇总、常客往来与回复向量 |
| `rate_limiter.rs` | 请求间隔、指数退避重试（`RetryPolicy`）、`Retry-After` 处理 |
| `http_client.rs` / `app_sign.rs` / `bvid.rs` | UA 轮换与 APP 参数、BiliDroid 签名、BVID 与 AID 互转 |
| `cookie.rs` | 扫码登录、Cookie 持久化、刷新、校验 |
| `paths.rs` | 数据目录解析与旧数据迁移 |
| `logger.rs` | 文件日志、级别热更新、5MB 轮转 |
| `desktop.rs` / `autostart.rs` / `single_instance.rs` | 托盘与关窗行为、注册表自启、单实例文件锁 |
| `updater.rs` / `updater_remote.rs` / `updater_download.rs` | 自动更新状态机、GitHub Releases 检查与 SHA-256 校验、gh-proxy.com 优先下载（失败回退 GitHub 直连）与安装程序启动 |
| `src-tauri/capabilities/default.json` | Tauri 2 权限声明：只允许主窗口监听事件、选择目录和打开外部链接（替代 v1 allowlist） |
| `src/pages/*.svelte` | 七个页面；`src/lib/api.js` 封装全部 `invoke` 调用 |
| `src-tauri/config.example.toml` | 带注释的配置参考，不含任何凭证 |

## 发版

`release.py` 负责把版本号同步到四处、提交、打 tag 并推送，由 GitHub Actions 完成构建与发布：

```powershell
python release.py 1.1.0 --dry-run   # 预览
python release.py 1.1.0             # 正式发版
```

它会：

1. 校验版本号为 `x.y.z`、工作区干净、tag 不存在、`origin` 已配置；
2. 同步 `package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`、`src/pages/Settings.svelte` 的版本号；
3. 提交 `chore: bump version to x.y.z`、打 `vx.y.z` tag、推送；
4. tag 触发 `release.yml`：安装 WiX、构建 MSI 与 NSIS、生成 `SHA256SUMS.txt` 校验文件、按约定式提交生成 Release 说明并上传产物。

## CI

| 工作流 | 触发 | 内容 |
| --- | --- | --- |
| `ci.yml` | push 到 `main`、PR、手动 | Node 20 + Rust stable：`npm ci` → `npm run build` → `cargo clippy --all-targets -- -D warnings` → `cargo test` → 校验运行时数据文件未被跟踪 |
| `release.yml` | 推送 `v*` tag | Windows 构建并发布，附带 MSI、NSIS 安装包与 `SHA256SUMS.txt` 校验文件 |

## 提交约定

使用[约定式提交](https://www.conventionalcommits.org/zh-hans/)，说明用中文，例如：

```text
feat(ai): 支持 OpenAI 兼容端点
fix(bot): 修正楼中楼 parent 指向
docs: 更新安装与配置说明
```

Release 说明是按提交信息自动生成的，写清楚类型与范围能省掉后续手工整理。
