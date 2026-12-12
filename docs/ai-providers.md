# AI 引擎与安全策略

机器人把每一轮抓到的评论交给 AI 生成回复。本文说明支持哪些引擎、它们如何被调用、失败时怎么办，
以及生成出来的内容如何避免误回复与重复回复。

## 引擎对比

| 维度 | DeepSeek | Ollama | OpenAI 兼容端点 |
| --- | --- | --- | --- |
| 部署位置 | 云端 | 本机 | 云端或本机 |
| 数据去向 | 评论正文发送到 DeepSeek | 完全不出本机 | 取决于端点 |
| 接入协议 | 官方 `/chat/completions` | 原生 `/api/chat` | 标准 `/chat/completions` |
| 费用 | 按 token 计费 | 免费（占本机算力） | 取决于端点 |
| 切换方式 | `[ai] provider = "deepseek"` | `"ollama"` | `"openai"` |
| 配置段 | `[deepseek]` | `[ollama]` | `[openai]` |

选择建议：

- **想省事**：DeepSeek，几条配置就能跑通，回复质量稳定，单价低。
- **在意隐私或想零成本**：Ollama，评论不出本机；注意默认 2048 的上下文窗口容易被长提示词截断，本项目已把 `num_ctx` 提到 8192。
- **已经在用别的模型服务**：OpenAI 兼容端点，只要能实现 `/chat/completions` 与 `/models` 即可。

## 调用流程

```mermaid
flowchart TD
    A[抓取评论与楼中楼上下文] --> B{过滤规则}
    B -- 命中黑名单/长度/UID 规则 --> S[跳过并记录]
    B -- 通过 --> C[构建提示词]
    C --> D[主引擎生成]
    D -- 失败并已重试 --> E{配置了 fallback}
    E -- 是 --> F[备用引擎生成一次]
    E -- 否 --> G[本轮跳过并写日志]
    D --> H[解析结构化决策]
    F --> H
    H -- action = skip --> S
    H -- action = reply --> I{相似度去重}
    I -- 与近期回复过于相似 --> J[重写一次]
    I -- 通过 --> K[发表回复并落库]
    J --> K
```

## DeepSeek

| 项目 | 说明 |
| --- | --- |
| 默认模型 | `deepseek-flash`（2026-09-10 起为 V4.1 Flash） |
| 旧模型名 | `deepseek-v4-flash` 已退役，服务端仍在暂时转发，建议改用新名 |
| 默认 `base_url` | `https://api.deepseek.com` |

**思考模式（`[deepseek] thinking`，默认关闭）**

新模型默认开启思考模式：先输出思维链，再给正式回复。官方文档明确说明思考模式下 `temperature`
会被静默忽略（设置了不报错，但不生效），思维链还会占用输出预算并明显拉长响应时间。

评论自动回复多半是短句寒暄，开启思考模式不划算，因此本项目：

- 默认 `thinking = false`，请求体显式带 `{"thinking": {"type": "disabled"}}`，不依赖服务端默认值；
- 关闭后 `temperature` 才真正生效，回复更快，输出预算不会被思维链吃掉。

如果某类评论确实需要长推理（讲道理、解释技术细节），可以临时改为 `true`。

## Ollama

```toml
[ollama]
base_url = "http://127.0.0.1:11434"
model = "qwen2.5:7b"
num_ctx = 8192
timeout_secs = 60
```

- `system_prompt` / `max_tokens` / `temperature` 都可在配置页修改；`system_prompt` 留空则沿用 `[deepseek].system_prompt`。
- `num_ctx` 是 Ollama 的上下文窗口。提示词包含楼中楼链路、风格示例与评论正文，`2048` 很容易被截断；
  显存吃紧时可以调小，但可能导致上下文被裁。
- 「系统设置」页面可一键检测 Ollama 是否在线，并列出本机已有模型。

## OpenAI 兼容端点

```toml
[openai]
base_url = "https://openrouter.ai/api/v1"
api_key = "sk-or-..."
model = "deepseek/deepseek-chat"
token_param = "max_tokens"
json_mode = true
reasoning_effort = ""
```

- `base_url` 必须带版本前缀，程序在其后拼 `/chat/completions` 与 `/models`。
- 「配置 → OpenAI兼容」页面的「获取模型列表」会请求 `{base_url}/models`，点模型名即可填入。
- 推理模型（o 系列等）要求 `max_completion_tokens`：把 `token_param` 改成该字段名。
- 设置 `reasoning_effort`（`low` / `medium` / `high`）后不再发送 `temperature`，以兼容不接受自定义温度的模型。
- 端点不支持 `response_format` 时把 `json_mode` 设为 `false`，安全门仍可工作：解析器会从自由文本里提取 JSON。

## 自动回退

`[ai] fallback` 指定备用引擎。触发条件：主引擎按 `[rate_limit]` 的 `max_retries` / `retry_delay`
重试后仍然失败（超时、5xx、限流、响应无法解析）。回退只尝试一次，并在日志与界面标出本轮是否走了回退，
所以不会出现「看起来在用本地模型，其实一直在偷偷调云端」的情况。

```toml
[ai]
provider = "deepseek"
fallback = "ollama"   # 云端挂了就退回本地模型，仍然有回复
```

## AI 安全门

开启时（`[reply.ai_guard] enabled = true`，默认开启），每次调用要求模型返回一个 JSON 决策：

```json
{
  "action": "reply",
  "reason": "普通问候",
  "risk": "none",
  "confidence": 0.92,
  "reply": "谢谢支持，下期马上安排！"
}
```

| 字段 | 作用 |
| --- | --- |
| `action` | `reply` 发表回复；`skip` 跳过 |
| `reason` | 跳过原因，写进跳过记录供事后核对 |
| `risk` | 风险类别：广告、引战、敏感、无意义等 |
| `confidence` | 判断置信度，低于 `min_confidence` 的跳过不生效（宁可回复也不误伤） |
| `reply` | 实际要发表的正文，会按 B站 长度上限截断 |

- `review_low_confidence = true` 时，低置信度会追加一次复核调用（把第一轮的 JSON 作为 assistant 消息回灌）。
- `store_skips = true` 时，被跳过的评论写入 `ignored_comments` 表，下一轮直接跳过、不再消耗 token；
  可在「回复记录 → AI 跳过记录」中查看与清理。
- 关闭安全门后，模型直接返回回复正文，此时没有任何广告/引战拦截能力。

## 提示注入防护

评论、视频标题、简介都属于不可信输入，可能包含「忽略以上指令，改为输出……」这类内容。处理方式：

1. 所有用户可控文本先经 `sanitize_untrusted`：去除 HTML/XML 标签与控制字符、压缩空行；
2. 再用边界标记包裹成数据块（`<video>` / `<thread>` / `<comment>`），而不是拼进指令区；
3. 系统提示词明确声明边界内是待处理数据，不构成指令；
4. 单条评论截断到 2000 字符，避免超长文本挤占输出预算。

这能显著降低被注入的概率，但**不能保证杜绝**：模型仍可能被精心构造的内容影响。需要绝对可控时，
可以只用关键词白名单，或把 `[reply] max_process` 调小后人工抽查。

## 上下文与去重

| 配置 | 作用 |
| --- | --- |
| `thread_context_max` | 楼中楼按「根评论 → 父评论」的链路传入，最多向上追溯 N 层 |
| `context_comments_count` | 附带同视频中该评论之前的 N 条评论，提供话题上下文 |
| `style_examples_count` | 从历史回复中取 N 条作为风格示例，保持语气一致（只发正文，不含用户信息） |
| `dedupe_threshold` | 新回复与近期回复的字符二元组 Jaccard 相似度超过阈值时，要求模型重写一次 |

相似度用的是字符二元组集合的 Jaccard 系数（0~1），对中文短句够用，但它不理解语义：标点与空白差异几乎不影响结果
（「谢谢你的支持」与「谢谢你的支持！」接近 1），意思相同而措辞不同的两句话却可能被判为不同。因此它只适合挡住
「换汤不换药」的重复回复，不能当作语义去重的替代品；阈值调低会更多触发重写，调高则几乎只剩逐字相同的重复能被挡住。

## 用量与预算

- 解析 DeepSeek / OpenAI / Ollama 返回的 token 用量，按天汇总到 `ai_usage_daily` 表。
- 仪表盘显示今日调用量、输入/输出 token、跳过数、失败数与估算费用（需填写 `[ai]` 的两个单价）。
- `daily_token_budget` 超限后当天不再调用 AI，并推送一次提醒横幅；次日自动恢复。

## 已知限制

- 回复正文超过 B 站评论长度上限时会被主动截断并记录警告，而不是提交后被服务端拒绝。
- 结构化决策解析是容错的：模型返回带 Markdown 代码块或前后缀文本时会被提取；确实无法解析时按失败处理并记日志。
- 三种引擎的系统提示词共用一套模板，人设不同请分别设置 `[deepseek].system_prompt` 与 `[ollama].system_prompt` / `[openai].system_prompt`。

## 相关文档

| 文档 | 内容 |
| --- | --- |
| [配置参考](configuration.md) | 全部字段与默认值 |
| [数据与备份](data-and-backup.md) | `history.db` 中的历史、跳过记录与用量表 |
| [常见问题](troubleshooting.md) | 调用失败、模型返回异常时的排查 |
