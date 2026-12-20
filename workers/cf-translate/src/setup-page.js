import { MODEL_CATALOG } from "./models.js";

function escapeHtml(text) {
  return String(text)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/**
 * 返回零配置网关引导页 HTML：
 * - 规范端点为 `https://<host>/v1`，鉴权仅接受 `Authorization: Bearer <token>`；
 * - 若已配置 `API_KEY` secret，绝不生成或回显任何令牌；
 * - 首次访问且未配置 `API_KEY` 时仅展示一次随机 Bearer Token，刷新后隐藏；
 * - 使用每请求 nonce CSP，所有交互通过 addEventListener 绑定（无内联 onclick）。
 */
export function renderSetupPage({
  origin,
  firstVisit,
  initialized,
  apiKeyConfigured = false,
  token,
  languagePriority,
  nonce = "",
}) {
  const baseOrigin = origin.replace(/\/$/, "");
  const canonicalEndpoint = `${baseOrigin}/v1`;
  const generatedToken = !apiKeyConfigured && firstVisit && token ? token : "";
  const modelOptions = MODEL_CATALOG.map(
    (item) => `<option value="${escapeHtml(item.alias)}">${escapeHtml(item.alias)} · ${escapeHtml(item.badge)} (${escapeHtml(item.id)})</option>`
  ).join("");
  const modelRows = MODEL_CATALOG.map(
    (item) => `<tr><td><code>${escapeHtml(item.alias)}</code></td><td>${escapeHtml(item.badge)}</td><td>${escapeHtml(item.dailyFreeQuota)} 次/天</td><td><code>${escapeHtml(item.id)}</code></td><td>${escapeHtml(item.description)}</td></tr>`
  ).join("");

  const badge = apiKeyConfigured
    ? `<div class="badge ok">API_KEY secret configured</div>`
    : !initialized
      ? `<div class="badge warn">Durable Object 状态未初始化，请检查 GATEWAY_STATE 绑定</div>`
      : generatedToken
        ? `<div class="badge ok">已自动生成专属 Bearer Token（请立即复制保存，刷新页面后将自动隐藏）</div>`
        : `<div class="badge muted">Bearer Token 已生成（出于安全原因，再次打开页面不再明文回显）</div>`;

  const connectionCard = apiKeyConfigured
    ? `
  <div class="card">
    <strong>1. Clippy 接入说明（API_KEY secret configured）</strong>
    <div class="row">
      <input id="endpoint" readonly value="${escapeHtml(canonicalEndpoint)}" />
      <button type="button" id="copyEndpointBtn">复制端点</button>
    </div>
    <p style="margin: 8px 0 0;">
      当前 Worker 已通过 <code>API_KEY</code> Secret 管理鉴权，不会生成或回显内置令牌。
      在 <strong>Clippy 设置 → Translation → OpenAI-compatible</strong> 中填入上方 Endpoint 与你配置的 <code>API_KEY</code>（系统钥匙串 API Key）。
    </p>
  </div>`
    : generatedToken
      ? `
  <div class="card">
    <strong>1. 分别复制 Endpoint 与 Bearer Token 填入 Clippy</strong>
    <div style="margin-top: 8px;">
      <label for="endpoint">Endpoint</label>
      <div class="row">
        <input id="endpoint" readonly value="${escapeHtml(canonicalEndpoint)}" />
        <button type="button" id="copyEndpointBtn">复制端点</button>
      </div>
    </div>
    <div style="margin-top: 8px;">
      <label for="token">Bearer Token（API Key，仅展示这一次）</label>
      <div class="row">
        <input id="token" readonly value="${escapeHtml(generatedToken)}" />
        <button type="button" id="copyTokenBtn">复制 Token</button>
        <button type="button" class="secondary" id="rotateTokenBtn">重新随机生成</button>
      </div>
    </div>
    <ul>
      <li>打开 <strong>Clippy 设置 → Translation → OpenAI-compatible</strong>：</li>
      <li><strong>Endpoint</strong>：填入 <code>${escapeHtml(canonicalEndpoint)}</code></li>
      <li><strong>System keychain API Key</strong>：填入上方 Bearer Token（由系统钥匙串安全保存）</li>
      <li><strong>Model</strong>：可在 Clippy 设置里随时自由切换（推荐 <code>gemma4</code> / <code>glm</code> / <code>sealion</code> / <code>qwen</code> / <code>gemma4-deep</code> / <code>mistral</code>）</li>
    </ul>
  </div>`
      : `
  <div class="card">
    <strong>1. Clippy 接入说明（Endpoint + Bearer Token）</strong>
    <div class="row">
      <input id="endpoint" readonly value="${escapeHtml(canonicalEndpoint)}" />
      <button type="button" id="copyEndpointBtn">复制端点</button>
    </div>
    <p style="margin: 8px 0 0;">
      部署后首次访问本页时已生成随机 <code>clippy_...</code> Bearer Token 并只显示一次。
      请在 <strong>Clippy 设置 → Translation → OpenAI-compatible</strong> 中填入上方 Endpoint（<code>${escapeHtml(canonicalEndpoint)}</code>），并将 Token 填入系统钥匙串 API Key 字段。
    </p>
    <p style="margin: 8px 0 0; opacity: .78; font-size: .92em;">
      若忘记该 Token 或怀疑泄露：携带 <code>Authorization: Bearer &lt;旧token&gt;</code> 发送 <code>POST ${escapeHtml(baseOrigin)}/rotate</code> 可立即轮换；若已丢失原 Token，可在 Cloudflare Dashboard → Worker → Settings → Variables and Secrets 新增或修改明文变量 <code>TOKEN_EPOCH</code>（如 <code>2</code>）后重新访问本页领取新 Token。
    </p>
  </div>`;

  const nonceAttr = nonce ? ` nonce="${escapeHtml(nonce)}"` : "";

  return `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Clippy Cloudflare AI 翻译网关</title>
  <style>
    :root { color-scheme: light dark; font-family: system-ui, -apple-system, sans-serif; }
    body { max-width: 820px; margin: 32px auto; padding: 0 18px; line-height: 1.55; }
    h1 { margin-bottom: 6px; font-size: 1.6rem; }
    .sub { opacity: .75; margin-top: 0; }
    .card { border: 1px solid color-mix(in srgb, currentColor 16%, transparent); border-radius: 10px; padding: 16px 18px; margin: 16px 0; }
    .row { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; margin-top: 8px; }
    code { padding: 2px 6px; border-radius: 5px; background: color-mix(in srgb, currentColor 9%, transparent); font-size: .9em; }
    input, select, textarea, button { font: inherit; padding: 8px 10px; border-radius: 6px; border: 1px solid color-mix(in srgb, currentColor 24%, transparent); background: transparent; color: inherit; }
    input, select, textarea { width: 100%; box-sizing: border-box; }
    .row > input { flex: 1; min-width: 240px; }
    button { cursor: pointer; font-weight: 600; background: #2563eb; color: #fff; border-color: #2563eb; white-space: nowrap; }
    button.secondary { background: transparent; color: inherit; border-color: color-mix(in srgb, currentColor 25%, transparent); }
    table { width: 100%; border-collapse: collapse; font-size: .92em; margin-top: 8px; }
    th, td { text-align: left; padding: 7px 6px; border-bottom: 1px solid color-mix(in srgb, currentColor 12%, transparent); }
    .badge { display: inline-block; padding: 4px 10px; border-radius: 999px; font-size: .88em; font-weight: 600; }
    .ok { background: color-mix(in srgb, #16a34a 18%, transparent); color: #16a34a; }
    .warn { background: color-mix(in srgb, #dc2626 16%, transparent); color: #dc2626; }
    .muted { background: color-mix(in srgb, currentColor 10%, transparent); }
    .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
    @media (max-width: 640px) { .grid { grid-template-columns: 1fr; } }
    pre { white-space: pre-wrap; word-break: break-word; padding: 10px; border-radius: 6px; background: color-mix(in srgb, currentColor 7%, transparent); min-height: 44px; }
  </style>
</head>
<body>
  <h1>Clippy Cloudflare AI 翻译网关</h1>
  <p class="sub">零配置部署 · Bearer Token 鉴权 · 模型随时在 Clippy 内自由切换</p>
  ${badge}

  ${connectionCard}

  <div class="card">
    <strong>2. 在线测试与模型对比</strong>
    <div style="margin-top: 10px;">
      <label for="testEndpoint">Endpoint URL</label>
      <input id="testEndpoint" value="${escapeHtml(canonicalEndpoint)}" placeholder="${escapeHtml(canonicalEndpoint)}" />
    </div>
    <div style="margin-top: 10px;">
      <label for="testToken">Bearer Token (API Key)</label>
      <input id="testToken" type="password" value="${escapeHtml(generatedToken)}" placeholder="clippy_... 或 API_KEY" />
    </div>
    <div class="grid" style="margin-top: 10px;">
      <div>
        <label for="model">模型（Model，可随时切换）</label>
        <select id="model">${modelOptions}</select>
      </div>
      <div>
        <label for="priority">语言优先级（逗号分隔）</label>
        <input id="priority" value="${escapeHtml(languagePriority || "zh-CN,en")}" placeholder="zh-CN,en" />
      </div>
    </div>
    <div style="margin-top: 10px;">
      <label for="sourceText">待译文本</label>
      <textarea id="sourceText" rows="3">Clippy keeps \`wrangler deploy\` flags verbatim and translates the rest.</textarea>
    </div>
    <div class="row">
      <button type="button" id="runTestBtn">发送翻译测试</button>
      <span id="meta" style="font-size: .9em; opacity: .8;"></span>
    </div>
    <pre id="output">结果将显示在这里…</pre>
  </div>

  <div class="card">
    <strong>3. 可随时在 Clippy 中切换的推荐 Workers AI 模型</strong>
    <table>
      <thead><tr><th>Clippy Model</th><th>定位</th><th>估算免费额度</th><th>Workers AI 模型 ID</th><th>说明</th></tr></thead>
      <tbody>${modelRows}</tbody>
    </table>
  </div>

  <script${nonceAttr}>
    function copyInputValue(id) {
      const input = document.getElementById(id);
      if (input) navigator.clipboard?.writeText(input.value);
    }
    async function rotateToken() {
      const tokenEl = document.getElementById("token");
      const testTokenEl = document.getElementById("testToken");
      const out = document.getElementById("output");
      if (!tokenEl || !tokenEl.value) return;
      const res = await fetch("/rotate", {
        method: "POST",
        headers: { Authorization: "Bearer " + tokenEl.value }
      });
      const data = await res.json();
      if (res.ok && data.token) {
        tokenEl.value = data.token;
        if (testTokenEl) testTokenEl.value = data.token;
      } else if (out) {
        out.textContent = JSON.stringify(data, null, 2);
      }
    }
    async function runTest() {
      const out = document.getElementById("output");
      const meta = document.getElementById("meta");
      const endpoint = document.getElementById("testEndpoint").value.trim().replace(/\\/$/, "");
      const token = document.getElementById("testToken").value.trim();
      if (!endpoint || !token) {
        out.textContent = "请先填写 Endpoint（例如 https://.../v1）和 Bearer Token。";
        return;
      }
      const baseEndpoint = /\\/v1$/i.test(endpoint) ? endpoint : endpoint + "/v1";
      out.textContent = "请求中…";
      meta.textContent = "";
      const started = performance.now();
      try {
        const res = await fetch(baseEndpoint + "/translate", {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Authorization: "Bearer " + token
          },
          body: JSON.stringify({
            text: document.getElementById("sourceText").value,
            model: document.getElementById("model").value,
            priority: document.getElementById("priority").value,
            target: "auto"
          })
        });
        const elapsed = Math.round(performance.now() - started);
        const data = await res.json();
        if (!res.ok) {
          out.textContent = JSON.stringify(data, null, 2);
          return;
        }
        meta.textContent = [
          "模型: " + data.model,
          "方向: " + (data.detected_source_language || "auto") + " → " + data.target_language,
          "耗时: " + elapsed + "ms",
          "缓存: " + (res.headers.get("X-Clippy-Cache") || "MISS")
        ].join(" · ");
        out.textContent = data.translated_text || "";
      } catch (err) {
        out.textContent = String(err);
      }
    }
    document.getElementById("copyEndpointBtn")?.addEventListener("click", () => copyInputValue("endpoint"));
    document.getElementById("copyTokenBtn")?.addEventListener("click", () => copyInputValue("token"));
    document.getElementById("rotateTokenBtn")?.addEventListener("click", rotateToken);
    document.getElementById("runTestBtn")?.addEventListener("click", runTest);
  </script>
</body>
</html>`;
}
