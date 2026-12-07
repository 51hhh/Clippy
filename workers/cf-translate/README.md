# Clippy Cloudflare Workers AI 翻译网关

一个零配置、零第三方运行时依赖的轻量级 Cloudflare Worker，为 [Clippy](https://github.com/51hhh/Clippy) 提供：
- **一键部署零表单填写**：无需提前在 Cloudflare 配置 `API_KEY`、环境变量或固定模型；
- **一行随机连接地址**：部署后首次访问网关首页自动生成并持久化 `https://<你的子域>.workers.dev/s/clippy_.../v1`，直接粘贴到 Clippy Endpoint 即可使用（无需单独填 API Key）；
- **Clippy 内随时切换模型**：部署时不绑定单一模型，可在 Clippy 设置页一键切换 `gemma4` / `glm` / `sealion` / `qwen` / `gemma4-deep` / `mistral` 或任意 `@cf/...` 模型，主模型异常时自动降级到 `glm`；
- **语言自动识别与优先级互转** + **24 小时 Edge Cache**（免费账号每日 **10,000 Neurons** 额度，`gemma4` 默认约 **3,000 次/天**、`glm` 约 **3,800 次/天**，重复译文消耗 0 Neurons）。

---

## 一键部署到 Cloudflare（零配置 3 步）

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/51hhh/Clippy/tree/main/workers/cf-translate)

1. 点击上方 **Deploy to Cloudflare**，选择 Git 账户后直接点击 **Deploy**（无需填写任何环境变量、Secret 或模型）。
2. 部署成功后打开分配给你的域名首页 `https://clippy-translate.<你的子域>.workers.dev/`：
   - 网页会在首次访问时自动通过 Free 方案内置的 SQLite Durable Object 生成 **唯一随机连接地址**（形如 `https://clippy-translate.<你的子域>.workers.dev/s/clippy_.../v1`）并展示一次，点击复制保存。
   - 若怀疑泄露或忘记地址，可对原前缀发起 `POST .../rotate` 轮换，或在 Cloudflare Dashboard 重置 `GatewayState` Durable Object。
3. 打开 **Clippy 设置 → Translation → OpenAI-compatible**：
   - **Endpoint**：直接粘贴复制的随机连接地址（`.../s/clippy_.../v1`），**无需填 System keychain API Key**；
   - **Model**：点击推荐卡片自由切换模型（默认 `gemma4`），或切换到 `glm` / `sealion` / `qwen` / `gemma4-deep` / `mistral` 及任意 `@cf/...` 模型 ID；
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

| Model 预设别名 | Workers AI 实际模型 ID | 实测耗时与免费额度 | 定位与适用场景 |
|---|---|---|---|
| `auto` / `gemma4` | `@cf/google/gemma-4-26b-a4b-it`（非思考） | ~1.2–2.4s · **~3.3 Neurons/次**（~3,000 次/天） | **综合性价比推荐（默认）**：256K 上下文，文学韵味、反讽格言、CS/生物医药术语与日译中兼优 |
| `glm` / `eco` | `@cf/zai-org/glm-4.7-flash`（非思考） | ~0.8–2.1s · **~2.6 Neurons/次**（~3,800 次/天） | **极致额度 / 默认降级兜底**：免费额度最高，工程与专业术语准确，防注入稳健 |
| `sealion` / `gemma` | `@cf/aisingapore/gemma-sea-lion-v4-27b-it` | **~0.8–1.3s** · ~9.6 Neurons/次（~1,040 次/天） | **极速稳态亚太**：响应延迟最稳，中/英/日与东南亚语种流利自然 |
| `qwen` / `pro` | `@cf/qwen/qwen3.8-27b`（非思考） | ~1.5–2.5s · ~21 Neurons/次（~475 次/天） | **中英雅译与工程/生物旗舰**：262K 上下文，中文雅致与云原生/生物医药术语最精准 |
| `gemma4-deep` / `literary` / `quality` | `@cf/google/gemma-4-26b-a4b-it`（开启思考） | ~12–25s · ~28 Neurons/次（~355 次/天） | **文学韵味精译**：深度推敲古诗意象、双关与反讽语气，长散文与金句最佳 |
| `mistral` / `eu` | `@cf/mistralai/mistral-small-3.1-24b-instruct` | ~2.5s · ~10.4 Neurons/次（~960 次/天） | **欧洲语种与长文档**：128K 上下文，法/德/西等欧洲语及长技术文档稳健 |

> 向后兼容保留的旧别名：`fast`/`llama`（Llama 3.1 8B，性价比与安全性低于 `glm`）、`llama70b`、`m2m100`（纯 seq2seq NMT，会破坏行内代码）仍可在 Model 中手动指定。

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
