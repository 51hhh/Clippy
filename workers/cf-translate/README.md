# Clippy Cloudflare Workers AI 翻译网关

一个零配置、零第三方运行时依赖的轻量级 Cloudflare Worker，为 [Clippy](https://github.com/51hhh/Clippy) 提供：
- **一键部署零表单填写**：无需提前在 Cloudflare 配置 `API_KEY`、环境变量或固定模型；
- **一行随机连接地址**：部署后首次访问网关首页自动生成并持久化 `https://<你的子域>.workers.dev/s/clippy_.../v1`，直接粘贴到 Clippy Endpoint 即可使用（无需单独填 API Key）；
- **Clippy 内随时切换模型**：部署时不绑定单一模型，可在 Clippy 设置页一键切换 `qwen` / `fast` / `gemma` / `gemma4` / `mistral` / `m2m100` 或任意 `@cf/...` 模型，主模型异常时自动降级到 `fast`；
- **语言自动识别与优先级互转** + **24 小时 Edge Cache**（免费账号每日 **10,000 Neurons** 额度，重复译文消耗 0 Neurons）。

---

## 一键部署到 Cloudflare（零配置 3 步）

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/51hhh/Clippy/tree/main/workers/cf-translate)

1. 点击上方 **Deploy to Cloudflare**，选择 Git 账户后直接点击 **Deploy**（无需填写任何环境变量、Secret 或模型）。
2. 部署成功后打开分配给你的域名首页 `https://clippy-translate.<你的子域>.workers.dev/`：
   - 网页会在首次访问时自动通过 Free 方案内置的 SQLite Durable Object 生成 **唯一随机连接地址**（形如 `https://clippy-translate.<你的子域>.workers.dev/s/clippy_.../v1`）并展示一次，点击复制保存。
   - 若怀疑泄露或忘记地址，可对原前缀发起 `POST .../rotate` 轮换，或在 Cloudflare Dashboard 重置 `GatewayState` Durable Object。
3. 打开 **Clippy 设置 → Translation → OpenAI-compatible**：
   - **Endpoint**：直接粘贴复制的随机连接地址（`.../s/clippy_.../v1`），**无需填 System keychain API Key**；
   - **Model**：点击预设标签自由切换模型（默认 `qwen`），或填入 `fast` / `sealion` / `llama70b` / `mistral` / `gemma4` / `m2m100` 及任意 `@cf/...` 模型 ID；
   - **Alternate Languages**：按顺序点选偏好语言（例如 `1: zh`, `2: en`），即可自动识别原文并在中/英之间按优先级双向互转。

---

## 命令行（Wrangler CLI）部署

```bash
cd workers/cf-translate
npx wrangler login
npx wrangler deploy
```

部署后访问输出域名首页一次即可领取随机连接地址；本地调试可执行 `npm run dev`。

---

## 支持的预设模型与自由切换说明

所有模型均可在 **Clippy 设置页** 随时切换，也可直接填写 Workers AI 任意 `@cf/...` 模型 ID：

| Model 预设别名 | Workers AI 实际模型 ID | 特点与适用场景 |
|---|---|---|
| `auto` / `qwen` | `@cf/qwen/qwen3.8-27b` | **默认主力**：<1s 延迟、关闭思考、技术文档与中英日译文最佳（~14 Neurons/次） |
| `fast` / `llama` | `@cf/meta/llama-3.1-8b-instruct-fp8-fast` | 极速省额度（~0.4s、仅 ~1.6 Neurons/次，兼作默认降级兜底） |
| `sealion` / `gemma` / `quality` | `@cf/aisingapore/gemma-sea-lion-v4-27b-it` | 亚太与中英多语高性价比（~0.5s、仅 ~6.8 Neurons/次） |
| `llama70b` / `llama3.3` | `@cf/meta/llama-3.3-70b-instruct-fp8-fast` | 70B 大参数长句润色（~0.7s、~10 Neurons/次） |
| `mistral` | `@cf/mistralai/mistral-small-3.1-24b-instruct` | 欧洲语种与长上下文文档（~0.8s、~7 Neurons/次） |
| `gemma4` | `@cf/google/gemma-4-26b-a4b-it` | 深度推理多语种旗舰（内置思考，质量极高但耗时 ~7–16s） |
| `m2m100` | `@cf/meta/m2m100-1.2b` | Meta 100 语种专用 seq2seq 翻译模型 |

---

## 多模型实测与单元测试

```bash
# 运行 Worker 单元测试（11 项，包含随机地址生成/鉴权/轮换与自由切模型）
npm test

# 使用真实 Cloudflare Workers AI 实测对比各模型效果与耗时（方式 A：用已部署随机链接直接测）
WORKER_URL="https://clippy-translate.<你的子域>.workers.dev/s/clippy_.../v1" npm run bench

# 方式 B：使用 Account ID + API Token 直连 Cloudflare REST API 测各模型
CLOUDFLARE_ACCOUNT_ID="你的AccountID" CLOUDFLARE_API_TOKEN="你的Token" npm run bench
```

## 接口速览

- `GET /`：首次访问生成并一次性展示随机连接地址，同时提供在线多模型测试页。
- `GET /health`：健康检查（不暴露随机密钥）。
- `POST /s/<token>/rotate`：立即作废旧随机地址并返回新随机地址。
- `GET /s/<token>/v1/models`：列出内置模型目录。
- `POST /s/<token>/v1/chat/completions`：标准 OpenAI Chat Completions 接口（兼容 Clippy）。
- `POST /s/<token>/v1/translate`：轻量 JSON 接口 `{ text, source?, target?, model?, priority? }`。

> 也完全兼容传统的 `Authorization: Bearer <token>` 请求头（若通过可选运维 Secret 传入 `API_KEY`，同样支持作为备用 Bearer 密钥）。
