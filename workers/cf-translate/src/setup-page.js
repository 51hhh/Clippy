import { MODEL_CATALOG } from "./models.js";

function escapeHtml(text) {
  return String(text)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/**
 * 返回自部署引导页 HTML，展示可直接复制到 Clippy 设置页的 /v1 连接地址及在线调试面板。
 * 页面绝不回显服务端 API_KEY。
 */
export function renderSetupPage({ origin, defaultModel, languagePriority, keyConfigured }) {
  const endpoint = `${origin.replace(/\/$/, "")}/v1`;
  const modelOptions = MODEL_CATALOG.map(
    (item) => `<option value="${escapeHtml(item.alias)}">${escapeHtml(item.alias)} (${escapeHtml(item.id)})</option>`
  ).join("");
  const modelRows = MODEL_CATALOG.map(
    (item) => `<tr><td><code>${escapeHtml(item.alias)}</code></td><td><code>${escapeHtml(item.id)}</code></td><td>${escapeHtml(item.description)}</td></tr>`
  ).join("");
  const statusBanner = keyConfigured
    ? `<div class="badge ok">API_KEY Secret 已配置（鉴权已启用）</div>`
    : `<div class="badge warn">未检测到 API_KEY Secret，请先运行 wrangler secret put API_KEY 或在控制台 Variables &amp; Secrets 中配置</div>`;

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
    button { cursor: pointer; font-weight: 600; background: #2563eb; color: #fff; border-color: #2563eb; white-space: nowrap; }
    button.secondary { background: transparent; color: inherit; border-color: color-mix(in srgb, currentColor 25%, transparent); }
    table { width: 100%; border-collapse: collapse; font-size: .92em; margin-top: 8px; }
    th, td { text-align: left; padding: 7px 6px; border-bottom: 1px solid color-mix(in srgb, currentColor 12%, transparent); }
    .badge { display: inline-block; padding: 4px 10px; border-radius: 999px; font-size: .88em; font-weight: 600; }
    .ok { background: color-mix(in srgb, #16a34a 18%, transparent); color: #16a34a; }
    .warn { background: color-mix(in srgb, #dc2626 16%, transparent); color: #dc2626; }
    .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
    @media (max-width: 640px) { .grid { grid-template-columns: 1fr; } }
    pre { white-space: pre-wrap; word-break: break-word; padding: 10px; border-radius: 6px; background: color-mix(in srgb, currentColor 7%, transparent); min-height: 44px; }
  </style>
</head>
<body>
  <h1>Clippy Cloudflare AI 翻译网关</h1>
  <p class="sub">OpenAI 兼容 + 语言自动识别与优先级互转 · 支持免费 Workers AI 每日 10,000 Neurons</p>
  ${statusBanner}

  <div class="card">
    <strong>1. Clippy 接入参数（设置 → Translation → OpenAI-compatible）</strong>
    <div class="row">
      <input id="endpoint" readonly value="${escapeHtml(endpoint)}" />
      <button type="button" onclick="copyEndpoint()">复制 Endpoint</button>
    </div>
    <ul>
      <li><strong>Endpoint</strong>：<code>${escapeHtml(endpoint)}</code></li>
      <li><strong>Model</strong>：填 <code>auto</code>（当前默认 <code>${escapeHtml(defaultModel)}</code>）或任一下方别名</li>
      <li><strong>API Key</strong>：填入部署时配置的 <code>API_KEY</code> Secret</li>
      <li><strong>默认语言优先级</strong>：<code>${escapeHtml(languagePriority)}</code>（中文自动译英文、英文及其他语种按优先级自动译中文）</li>
    </ul>
  </div>

  <div class="card">
    <strong>2. 在线测试与模型对比</strong>
    <div class="grid" style="margin-top: 10px;">
      <div>
        <label>API Key（仅当前浏览器使用）</label>
        <input id="apiKey" type="password" placeholder="输入你的 API_KEY" />
      </div>
      <div>
        <label>模型（Model）</label>
        <select id="model">${modelOptions}</select>
      </div>
      <div>
        <label>语言优先级（逗号分隔）</label>
        <input id="priority" value="${escapeHtml(languagePriority)}" placeholder="zh-CN,en" />
      </div>
      <div>
        <label>指定目标语（可选，留空自动互转）</label>
        <input id="target" placeholder="auto" />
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
    <strong>3. 支持的模型别名目录</strong>
    <table>
      <thead><tr><th>Clippy 填写</th><th>Workers AI 模型 ID</th><th>说明</th></tr></thead>
      <tbody>${modelRows}</tbody>
    </table>
  </div>

  <script>
    function copyEndpoint() {
      const input = document.getElementById("endpoint");
      navigator.clipboard?.writeText(input.value);
    }
    async function runTest() {
      const out = document.getElementById("output");
      const meta = document.getElementById("meta");
      const key = document.getElementById("apiKey").value.trim();
      out.textContent = "请求中…";
      meta.textContent = "";
      const started = performance.now();
      try {
        const res = await fetch("/v1/translate", {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            ...(key ? { Authorization: "Bearer " + key } : {})
          },
          body: JSON.stringify({
            text: document.getElementById("sourceText").value,
            model: document.getElementById("model").value,
            priority: document.getElementById("priority").value,
            target: document.getElementById("target").value.trim() || "auto"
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
