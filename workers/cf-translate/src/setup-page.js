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
 * - 首次访问展示自动生成的一行随机连接地址（直接填 Clippy Endpoint，无需单独 API Key）；
 * - 后续访问隐藏随机令牌明文，防止外部打开根域名窃取链接。
 */
export function renderSetupPage({ origin, firstVisit, initialized, token, languagePriority }) {
  const baseOrigin = origin.replace(/\/$/, "");
  const generatedEndpoint = firstVisit && token ? `${baseOrigin}/s/${token}/v1` : "";
  const modelOptions = MODEL_CATALOG.map(
    (item) => `<option value="${escapeHtml(item.alias)}">${escapeHtml(item.alias)} · ${escapeHtml(item.badge)} (${escapeHtml(item.id)})</option>`
  ).join("");
  const modelRows = MODEL_CATALOG.map(
    (item) => `<tr><td><code>${escapeHtml(item.alias)}</code></td><td>${escapeHtml(item.badge)}</td><td>${escapeHtml(item.dailyFreeQuota)} 次/天</td><td><code>${escapeHtml(item.id)}</code></td><td>${escapeHtml(item.description)}</td></tr>`
  ).join("");

  const badge = !initialized
    ? `<div class="badge warn">Durable Object 状态未初始化，请检查 GATEWAY_STATE 绑定</div>`
    : firstVisit
      ? `<div class="badge ok">已自动生成专属随机连接地址（请立即复制保存，刷新页面后将自动隐藏）</div>`
      : `<div class="badge muted">随机连接地址已生成（出于安全原因，再次打开页面不再明文回显）</div>`;

  const connectionCard = firstVisit
    ? `
  <div class="card">
    <strong>1. 复制这一行链接填入 Clippy（无需单独填 API Key）</strong>
    <div class="row">
      <input id="endpoint" readonly value="${escapeHtml(generatedEndpoint)}" />
      <button type="button" onclick="copyEndpoint()">复制连接地址</button>
      <button type="button" class="secondary" onclick="rotateEndpoint()">重新随机生成</button>
    </div>
    <ul>
      <li>打开 <strong>Clippy 设置 → Translation → OpenAI-compatible</strong>：</li>
      <li><strong>Endpoint</strong>：粘贴上方链接即可（内含随机密钥）</li>
      <li><strong>Model</strong>：可在 Clippy 设置里随时自由切换（推荐 <code>gemma4</code> / <code>glm</code> / <code>sealion</code> / <code>qwen</code> / <code>gemma4-deep</code> / <code>mistral</code> 或任意 <code>@cf/...</code>）</li>
    </ul>
  </div>`
    : `
  <div class="card">
    <strong>1. Clippy 接入说明（一行随机连接地址）</strong>
    <p style="margin: 8px 0 0;">
      部署后首次访问本页时已生成形如 <code>${escapeHtml(baseOrigin)}/s/clippy_.../v1</code> 的唯一连接地址并只显示一次。
      将其粘贴到 <strong>Clippy 设置 → Translation → OpenAI-compatible → Endpoint</strong> 即可使用（无需单独填写 API Key），模型可随时在 Clippy 中自由切换。
    </p>
    <p style="margin: 8px 0 0; opacity: .78; font-size: .92em;">
      若忘记该地址或怀疑泄露：对原地址前缀发送 <code>POST .../rotate</code> 可立即轮换；若已丢失原链接，可在 Cloudflare Dashboard → Worker → Settings → Variables and Secrets 新增或修改明文变量 <code>TOKEN_EPOCH</code>（如 <code>2</code>，保留已绑定的自定义域名）后重新访问本页领取新地址，或在 Dashboard 删除重建 Worker。
    </p>
  </div>`;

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
  <p class="sub">零配置部署 · 一行随机连接地址 · 模型随时在 Clippy 内自由切换</p>
  ${badge}

  ${connectionCard}

  <div class="card">
    <strong>2. 在线测试与模型对比</strong>
    <div style="margin-top: 10px;">
      <label>随机连接地址（Endpoint URL）</label>
      <input id="testEndpoint" value="${escapeHtml(generatedEndpoint)}" placeholder="${escapeHtml(baseOrigin)}/s/clippy_.../v1" />
    </div>
    <div class="grid" style="margin-top: 10px;">
      <div>
        <label>模型（Model，可随时切换）</label>
        <select id="model">${modelOptions}</select>
      </div>
      <div>
        <label>语言优先级（逗号分隔）</label>
        <input id="priority" value="${escapeHtml(languagePriority || "zh-CN,en")}" placeholder="zh-CN,en" />
      </div>
    </div>
    <div style="margin-top: 10px;">
      <label>待译文本</label>
      <textarea id="sourceText" rows="3">Clippy keeps \`wrangler deploy\` flags verbatim and translates the rest.</textarea>
    </div>
    <div class="row">
      <button type="button" onclick="runTest()">发送翻译测试</button>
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

  <script>
    function copyEndpoint() {
      const input = document.getElementById("endpoint");
      if (input) navigator.clipboard?.writeText(input.value);
    }
    async function rotateEndpoint() {
      const endpointEl = document.getElementById("endpoint");
      const testEl = document.getElementById("testEndpoint");
      if (!endpointEl) return;
      const base = endpointEl.value.replace(/\\/v1\\/?$/, "");
      const res = await fetch(base + "/rotate", { method: "POST" });
      const data = await res.json();
      if (res.ok && data.endpoint) {
        endpointEl.value = data.endpoint;
        if (testEl) testEl.value = data.endpoint;
      }
    }
    async function runTest() {
      const out = document.getElementById("output");
      const meta = document.getElementById("meta");
      const endpoint = document.getElementById("testEndpoint").value.trim().replace(/\\/$/, "");
      if (!endpoint) {
        out.textContent = "请先粘贴随机连接地址（例如 https://.../s/clippy_.../v1）";
        return;
      }
      const baseEndpoint = /\\/v1$/i.test(endpoint) ? endpoint : endpoint + "/v1";
      out.textContent = "请求中…";
      meta.textContent = "";
      const started = performance.now();
      try {
        const res = await fetch(baseEndpoint + "/translate", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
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
  </script>
</body>
</html>`;
}
