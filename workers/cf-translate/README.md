# Clippy Cloudflare Workers AI 翻译网关

一个零配置、零第三方运行时依赖的轻量级 Cloudflare Worker，为 [Clippy](https://github.com/51hhh/Clippy) 提供：
- **一键部署零表单填写**：无需提前在 Cloudflare 配置 `API_KEY`、环境变量或固定模型；
- **标准 `/v1` + Bearer Token 鉴权**：部署后首次访问网关首页自动生成并持久化随机 `clippy_...` 令牌，分别填入 Clippy 的 **Endpoint（`https://<你的域名>/v1`）** 与 **System keychain API Key**（旧路径令牌 `/s/<token>/v1` 已废弃并返回 `410 Gone`）；
- **Clippy 内随时切换模型**：部署时不绑定单一模型，可在 Clippy 设置页一键切换 `gemma4` / `glm` / `sealion` / `qwen` / `gemma4-deep` / `mistral`（显式配置 `ALLOW_ANY_CF_MODEL=true` 时支持任意 `@cf/...` 模型），主模型异常时自动降级到 `glm`；
- **语言自动识别与优先级互转** + **可选 Edge Cache**（默认 `CACHE_TTL_SECONDS=0` 关闭缓存；显式开启时按 token 哈希隔离并标记 `private`）；
- **支持自定义域名直连**：绑定自有域名后，无需梯子即可在国内网络环境下流畅调用。

---

## 一、如何从本仓库创建自己的 Cloudflare Worker

### 方式 1：从现有仓库导入创建（推荐，最稳定且支持推送 `main` 自动更新）

1. 先在 GitHub 右上角 **Fork** 本仓库（`51hhh/Clippy`）到你的账号（或直接拥有仓库授权）。
2. 登录 [Cloudflare Dashboard](https://dash.cloudflare.com/) → 左侧菜单 **Workers & Pages** → **Create** → **Workers** → **Import a repository**（若尚未关联 GitHub，先按提示授权 **Cloudflare Workers and Pages** GitHub App）。
3. 选择你的 `Clippy` 仓库，按下方填写构建配置（其余保持默认即可）：
   - **Production branch**：`main`
   - **Root directory**：`workers/cf-translate`
   - **Build command**：留空
   - **Deploy command**：`npx wrangler deploy`
   - **Environment variables / Secrets**：**全部留空**（无需提前填任何 Key 或 Model）
4. 点击 **Save and Deploy**，等待约 1–2 分钟构建完成。后续同步上游仓库代码并推送到 `main`，Cloudflare 会自动重新部署，且**不会重置你的随机连接地址**。

### 方式 2：一键 Deploy 按钮

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/51hhh/Clippy/tree/main/workers/cf-translate)

点击上方按钮，选择 Git 账户后直接点击 **Deploy**（全程无需填写任何环境变量、Secret 或模型）。

> 注：如果页面出现「存储库 URL 无效 / Invalid repository URL」，通常是浏览器端对 `api.github.com` 匿名查询触发了限流，直接改用上方「方式 1：Import a repository」即可顺利完成导入。

### 方式 3：命令行（Wrangler CLI）部署

```bash
cd workers/cf-translate
npx wrangler login
npx wrangler deploy
```

部署后访问输出域名首页一次即可领取随机连接地址；本地调试可执行 `npm run dev`。

---

## 二、重要注意事项与如何在 Cloudflare 中重置地址

1. **Bearer Token 只会展示一次**：
   - 部署成功后，**首次**在浏览器访问 Worker 根路径 `https://<你的域名>/` 时，内置 Free 方案 SQLite Durable Object（`GatewayState`）会自动生成一个 `clippy_<48位十六进制>` 随机令牌，仅把它的 **SHA-256 哈希**存入持久化存储，并分别展示 `https://<你的域名>/v1` 与该 Bearer Token。
   - **请当场点击复制并妥善保存**。再次刷新或他人打开根路径 `/` 时页面不会再回显明文令牌，防止公网访客窃取你的凭据。
2. **重新部署不会刷新令牌**：
   - 推送代码触发 Cloudflare 自动构建/重新部署后，已持久化在 Durable Object 中的令牌哈希依然保留，原来的 Bearer Token 可无缝继续使用。
3. **如何在 Cloudflare 中重置或轮换令牌**：
   - **仍记得旧令牌（直接轮换）**：携带旧令牌调用 `POST /rotate`，旧令牌立即作废并返回新令牌：
     ```bash
     curl -X POST https://<你的域名>/rotate -H "Authorization: Bearer <旧token>"
     ```
   - **已忘记旧令牌或怀疑泄露（推荐：修改 `TOKEN_EPOCH`，保留自定义域名）**：
     1. 打开 Cloudflare Dashboard → 进入你的 `clippy-translate` Worker → **Settings → Variables and Secrets**。
     2. 点击 **Add** → Type 选 Plaintext，Variable name 填 **`TOKEN_EPOCH`**，Value 填任意新版本号（例如 `2` 或 `20261208`）→ **Save and Deploy**。
     3. 在浏览器重新打开一次 `https://<你的域名>/`，即可立刻领到全新的 Bearer Token（旧令牌即刻失效）。
   - **彻底重建**：也可直接在 Cloudflare Dashboard → Worker → **Settings → Delete** 删除该 Worker 后按「方式 1」重新创建（注意需重新绑定自定义域名）。

> 若配置了 `API_KEY` Secret：根路径 `/` 将不再初始化或回显 DO 令牌，`POST /rotate` 返回 `403 rotation_disabled`，鉴权严格仅校验 `API_KEY`（不会回落到 DO 令牌）。

---

## 三、绑定自定义域名（实现国内直连访问）

由于 Cloudflare 默认分配的 `*.workers.dev` 域名在中国大陆部分网络环境下无法直接连通，建议为 Worker 绑定一个你自己的子域名：

1. 将你的域名（例如 `yourdomain.com`）接入 Cloudflare DNS 托管（把域名 NS 服务器改到 Cloudflare）。
2. 打开 Cloudflare Dashboard → 左侧 **Workers & Pages** → 点击进入你的 **`clippy-translate`** Worker。
3. 切到 **Settings → Domains & Routes** → 点击 **Add** → 选择 **Custom Domain**。
4. 输入想使用的子域名（例如 `translate.yourdomain.com`）→ 点击 **Add Custom Domain**。
5. 等待约 1–2 分钟，Cloudflare 会自动添加 DNS 记录并签发 HTTPS 证书，状态变为 **Active** 即可在国内直接访问。
6. **在 Clippy 中使用自定义域名**：只需把 Endpoint 主机名替换为你的自定义域名（Bearer Token **保持不变**）：
   - 原 `workers.dev`：`https://clippy-translate.<你的子域>.workers.dev/v1`
   - 绑定域名后：**`https://translate.yourdomain.com/v1`**

---

## 四、在 Clippy 中配置链接与双引擎交互

1. 打开 **Clippy 设置 → Translation（翻译）**：
   - 将上方 **Provider** 下拉框选为 **OpenAI-compatible（兼容 OpenAI）**。
   - **Endpoint**：粘贴 **`https://<你的域名>/v1`**。
   - **System keychain API Key**：粘贴首次访问 `/` 获得的 Bearer Token（或你配置的 `API_KEY` Secret）。
   - 点击 **Test & Fetch Models**：确认连接成功并自动拉取推荐模型卡片。
   - **Model**：点击任意实测推荐卡片随时切换（推荐默认 **`gemma4`**，或按场景切 `glm` / `sealion` / `qwen` / `gemma4-deep` / `mistral`），开启 `ALLOW_ANY_CF_MODEL=true` 后也可以手填任意 `@cf/...` 模型 ID。
   - **Alternate Languages**：按顺序勾选目标语言优先级（例如 `1: zh`, `2: en`），自动检测原文并在中英及日/欧多语间按优先级翻译。
   - 打开 **Enable** 并点击 **Save provider settings**。
2. **默认本地优先，再点击一次即可使用云端**：
   - 若同时启用 **Local Offline (CTranslate2)** 与 **OpenAI-compatible**（或分别到各自标签页开启 **Enable** 并保存），Clippy 会自动保持「本地离线优先、云端第二点击切换」的工作流：
     - **剪贴板侧边预览**（纯文本 / 富文本 / 图片 OCR 文本 + `Ctrl+Enter`）：首次点击 **Translate（翻译）** 优先在本机零流量执行离线翻译；随后按钮变为 **Use Cloud（使用云端翻译）**，再点一次（或再按一次 `Ctrl+Enter`）即可立刻改用云端 AI 重新翻译。
     - **文本工具箱（Actions → Text tools / `Ctrl+K`）**：点击 **Translate** 后同样默认先用本地，完成后按钮变为 **Use Cloud**，再点一次切换云端精译对照。
     - **截图 / 图片 OCR 识字窗口**：选中行或段落后点击 **Translate Line / Paragraph** 先跑本地；再点一次（按钮变为 **Cloud Translate Line / Paragraph**）即切换云端翻译。

---

## 五、图片公式转 LaTeX 与多模态视觉透传

网关的 `POST /v1/chat/completions` 同时支持 OpenAI 风格的多模态图文载荷（仅接受 `data:image/(png|jpeg|webp);base64,...`，Clippy v2.1 的 **公式转 LaTeX** 功能默认直接复用同一端点与 Bearer Token）：

- **体积上限**：纯文本请求沿用 **`MAX_INPUT_BYTES`（默认 64 KiB）**；含 `image_url` / `input_image` 的多模态 `/v1/chat/completions` 请求放宽至 **`MAX_MULTIMODAL_BYTES`（默认 4 MiB）**，由 `readJsonBody` 结合精确字节预算分流校验（纯文本超 64 KiB 仍返回 `413 payload_too_large`）。
- **视觉载荷规整**：`prepareMessagesForModel`（[models.js](src/models.js)）在检测到多模态内容时原样透传 `messages` 中的文本与 `image_url` 块，显式剥离 Cloudflare Workers AI 严格 Schema 拒绝的 `detail` 等扩展字段，不再把图片消息当成纯文本改写或写入跨图片缓存。
- **视觉模型自动改道与同系降级**：若设置页当前选择了纯文本模型（如 `glm`、`eco`、`sealion`、`gemma`、`fast`、`llama70b`、`m2m100`），多模态请求会自动改道至默认视觉模型 `gemma4`（并在响应 `clippy_meta.vision_rerouted: true` / 请求头 `X-Clippy-Vision-Rerouted: 1` 标明）；视觉请求异常时仅在支持视觉的模型链（`llama4-scout` → `mistral` → `qwen` → `gemma4`）内自动降级并标记 `clippy_meta.fallback_used: true`，绝不错误降级到纯文本 `glm`。
- **实际模型元数据 (`clippy_meta`)**：响应 JSON 附带 `model` 与 `clippy_meta: { alias, multimodal, detected_source_language, target_language, fallback_used, vision_rerouted, cache }`，供 `FormulaWindow` 标题副栏实时展示真实执行/重路由/降级模型。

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

> 视觉与兼容别名：`gemma4` / `qwen` / `mistral` / `gemma4-deep` 与 `llama4-scout`（`@cf/meta/llama-4-scout-17b-16e-instruct`，支持多模态视觉并兼作视觉请求降级兜底）、`llama-vision`（`@cf/meta/llama-3.2-11b-vision-instruct`）均支持多模态图文识别；向后兼容保留的旧别名：`fast`/`llama`、`llama70b`、`m2m100` 仍可手动指定。若设置页当前选择了纯文本模型（如 `glm`/`sealion`），发送带图片的 LaTeX 公式识别请求时网关会自动改道至默认多模态模型 `gemma4`。

---

## 多模型实测与单元测试

```bash
# 运行 Worker 单元测试（含随机地址生成/鉴权/轮换、自由切模型与多模态 image_url 透传校验）
npm test

# 使用真实 Cloudflare Workers AI 实测对比各模型翻译效果与耗时（方式 A：用已部署 Worker + Bearer Token）
WORKER_URL="https://clippy-translate.<你的子域>.workers.dev/v1" WORKER_API_KEY="clippy_..." npm run bench

# 方式 B：使用 Account ID + API Token 直连 Cloudflare REST API 测各模型
CLOUDFLARE_ACCOUNT_ID="你的AccountID" CLOUDFLARE_API_TOKEN="你的Token" npm run bench

# 横向对比公式转 LaTeX 视觉模型效果（支持 Worker / CF 直连 / 任意 OpenAI Vision 端点）
WORKER_URL="https://clippy-translate.<你的子域>.workers.dev/v1" WORKER_API_KEY="clippy_..." npm run bench:formula -- ./equation.png
```

## 接口速览

- `GET /`：首次访问（未配置 `API_KEY` 时）生成并一次性展示随机 Bearer Token，同时提供在线多模型测试页（附带 nonce CSP、no-store、no-referrer、X-Frame-Options: DENY、nosniff）。
- `GET /health`：健康检查（不暴露令牌）。
- `POST /rotate`：携带 `Authorization: Bearer <旧token>` 立即作废旧令牌并返回新令牌（`API_KEY` 模式下返回 `403 rotation_disabled`；未初始化返回 `409 not_initialized`；所有响应附 `Cache-Control: no-store`）。
- `GET /v1/models`：列出内置模型目录（需 Bearer Token）。
- `POST /v1/chat/completions`：标准 OpenAI Chat Completions 接口（需 Bearer Token）。
- `POST /v1/translate`：轻量 JSON 接口 `{ text, source?, target?, model?, priority? }`（需 Bearer Token）。
- `/s/<token>/...`：已废弃，一律返回 `410 Gone`（`path_token_deprecated`）。

> 鉴权仅接受严格的 `Authorization: Bearer <token>` 请求头。可选环境变量：`ALLOWED_ORIGIN`（精确匹配 CORS Origin，默认不返回 `Access-Control-Allow-Origin`）、`ALLOW_ANY_CF_MODEL`（默认 `false`）、`CACHE_TTL_SECONDS`（默认 `0`）。
