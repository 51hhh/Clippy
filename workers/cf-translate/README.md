# Clippy Cloudflare Workers AI 翻译网关

一个零第三方运行时依赖的轻量级 Cloudflare Worker，为 [Clippy](https://github.com/51hhh/Clippy) 提供 **OpenAI 兼容翻译接口**、**语言自动识别 + 优先级自动互转** 以及 **多开放模型切换/自动降级**。

> 所有 Cloudflare 账号（含 Free 免费计划）每日自带 **10,000 Neurons** 免费额度，按 `qwen` 估算可免费翻译约 **1,800 次/天**；配合 24 小时 Edge Cache，相同文本重复翻译消耗 **0 Neurons**。

---

## 一键部署到 Cloudflare

点击下方按钮即可将本目录直接部署到你自己的 Cloudflare 账号：

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/51hhh/Clippy/tree/main/workers/cf-translate)

### 部署步骤（3 步拿到接入地址）
1. 点击上方 **Deploy to Cloudflare**，登录 Cloudflare 并授权仓库克隆。
2. 部署向导会自动绑定 **Workers AI (`AI`)**，并在表单中提示你填写必填密钥：
   - **`API_KEY`**：自定义一个高强度访问密码（例如 `openssl rand -hex 24`），防止外部白嫖你的额度；支持英文逗号分隔多把 Key。
   - 可选变量：`DEFAULT_MODEL`（默认 `qwen`）、`FALLBACK_MODEL`（默认 `fast`）、`LANGUAGE_PRIORITY`（默认 `zh-CN,en`）。
3. 部署成功后打开浏览器访问分配给你的域名（`https://clippy-translate.<你的子域>.workers.dev/`）：
   - 网页首页会自动展示可直接复制的 **Endpoint URL**（末尾带 `/v1`）并内置**在线翻译测试面板**。

---

## 命令行（Wrangler CLI）部署

```bash
cd workers/cf-translate

# 1. 登录并部署 Worker
npx wrangler login
npx wrangler deploy

# 2. 写入访问鉴权密钥（必填，否则 /v1/* 接口默认 Fail-Closed 返回 503）
npx wrangler secret put API_KEY
```

本地调试可复制 `.dev.vars.example` 为 `.dev.vars` 并填入密钥（已被 `.gitignore` 忽略），然后执行 `npm run dev` 启动本地调试服务。

---

## 在 Clippy 中接入

打开 **Clippy 设置 → Translation**：
1. 在 **Provider** 下拉框选择 **`OpenAI-compatible`** 并开启开关（也可同时保留 **`Local Offline (CTranslate2)`** 排在前面，形成“本地中英离线优先 + Cloudflare AI 全语种与高质量兜底”）。
2. **Endpoint**：填写 `https://clippy-translate.<你的子域>.workers.dev/v1`（无需手动拼接 `/chat/completions`）。
3. **Model**：填写 `auto`（指向环境变量 `DEFAULT_MODEL`），或直接填下方任意别名。
4. **System keychain → API key**：填写部署时设置的 `API_KEY` → 点击 **Store credentials**。
5. **Alternate Languages**：按顺序勾选常用语言（如 `1: zh`, `2: en`），即可实现**自动识别 + 双向互转**（英文自动翻中文、中文自动翻英文，其它语种自动翻第一优先级语言）。
6. 点击底部的 **Save provider settings**。

---

## 支持的模型别名与特点

| 别名（`Model` 填此项） | Workers AI 实际模型 ID | 特点与适用场景 |
|---|---|---|
| `auto` / `qwen` | `@cf/qwen/qwen3-30b-a3b-fp8` | **默认推荐**：3B 激活 MoE，中英日及代码/Markdown 保真极佳，已自动抑制 `<think>` |
| `fast` / `llama` | `@cf/meta/llama-3.1-8b-instruct-fp8-fast` | 极速低延迟，适合短句与欧美语种 |
| `gemma` / `quality` | `@cf/google/gemma-3-12b-it` | 多语种复杂长句与文学润色质量高 |
| `gemma4` | `@cf/google/gemma-4-26b-a4b-it` | 旗舰开放多语种大模型 |
| `mistral` | `@cf/mistralai/mistral-small-3.1-24b-instruct` | 欧洲语种与超长文本 |
| `m2m100` | `@cf/meta/m2m100-1.2b` | Meta 100 语种专用 seq2seq 翻译模型，无提示词废话 |

---

## 多模型实测与单元测试

```bash
# 运行 Worker 全量本地单元测试
npm test

# 使用真实 Cloudflare Workers AI 实测对比各模型效果与耗时（方式 A：部署前直连 CF API）
CLOUDFLARE_ACCOUNT_ID="你的AccountID" \
CLOUDFLARE_API_TOKEN="你的WorkersAI权限Token" \
BENCH_PRIORITY="zh-CN,en" \
npm run bench

# 方式 B：直接评测已部署的 Worker
WORKER_URL="https://clippy-translate.<你的子域>.workers.dev" \
WORKER_API_KEY="你的API_KEY" \
npm run bench
```

## 接口与环境变量速览

- `GET /`：自部署引导与在线翻译测试页（绝不回显服务端密钥）。
- `GET /health`：健康检查。
- `GET /v1/models`：列出支持的模型别名目录（需 Bearer 鉴权）。
- `POST /v1/chat/completions`：标准 OpenAI Chat Completions 接口。
- `POST /v1/translate`：轻量 JSON 接口，支持 `{ text, source?, target?, model?, priority? }`。

| 环境变量 / Secret | 默认值 | 说明 |
|---|---|---|
| `API_KEY` *(Secret)* | 必填 | Bearer 访问密钥（逗号分隔可配多把） |
| `DEFAULT_MODEL` | `qwen` | 请求 `model="auto"` 或留空时的默认模型 |
| `FALLBACK_MODEL` | `fast` | 主模型失败时的自动降级模型（留空关闭） |
| `LANGUAGE_PRIORITY` | `zh-CN,en` | 自动识别后的目标语言优先级顺序 |
| `ALLOW_ANY_CF_MODEL` | `false` | 设为 `"true"` 允许直接传未列在白名单的 `@cf/...` 模型 |
| `CACHE_TTL_SECONDS` | `86400` | Edge Cache 缓存秒数（`0` 关闭缓存） |
| `MAX_INPUT_BYTES` | `65536` | 单次请求体积上限 |
| `AI_GATEWAY_ID` | `""` | 可选填入 Cloudflare AI Gateway ID 以启用日志与限流看板 |
