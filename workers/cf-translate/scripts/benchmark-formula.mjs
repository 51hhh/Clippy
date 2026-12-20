#!/usr/bin/env node
/**
 * 公式识别（图片 -> LaTeX）多模态模型横向实测脚本。
 *
 * 支持三种调用模式（按需设置环境变量）：
 *   1) 已部署 Cloudflare Worker（测试修完透传后的真实链路）：
 *      WORKER_URL="https://<your-worker>/v1" WORKER_API_KEY="clippy_..." npm run bench:formula -- ./formula.png
 *   2) 直连 Cloudflare Workers AI REST API：
 *      CLOUDFLARE_ACCOUNT_ID="..." CLOUDFLARE_API_TOKEN="..." npm run bench:formula -- ./formula.png
 *   3) 任意兼容 OpenAI Vision 接口（如 Qwen2.5-VL / Gemini / GPT-4o / 本地 Ollama）：
 *      OPENAI_ENDPOINT="https://api.example.com/v1" OPENAI_API_KEY="sk-..." BENCH_MODELS="qwen2.5-vl-7b-instruct" \
 *      npm run bench:formula -- ./formula.png
 *
 * 可选环境变量：
 *   BENCH_MODELS="gemma4,qwen,mistral,llama4-scout,gemma4-deep"
 */

import { readFileSync } from "node:fs";
import path from "node:path";
import {
  VISION_BENCHMARK_ALIASES,
  cleanTranslatedOutput,
  extractAiText,
  resolveModel,
} from "../src/models.js";

const SYSTEM_PROMPT = [
  "You are a precision mathematical formula OCR engine.",
  "Transcribe ONLY the exact LaTeX math expression visible in the image.",
  "Rules:",
  "1. Output strictly valid amsmath LaTeX source only. Do NOT include outer $ or $$ delimiters, markdown fences, prose, or explanations.",
  "2. Preserve exact symbols, multi-letter subscripts/superscripts (use \\mathrm{...} and escape underscores as \\_), Greek letters, operators (\\cdot, \\times), fractions (\\frac{...}{...}), roots, accents, and multi-line/matrix environments (\\begin{aligned}, \\begin{cases}, \\begin{bmatrix}). Include ALL leading left-hand-side terms (e.g. f(x) = ) before \\begin{cases} or matrices.",
  "3. Strictly transcribe what is actually drawn in pixels: NEVER solve, simplify, hallucinate, or substitute an unrelated famous formula when pixels are unclear.",
].join("\n");

const USER_PROMPT = "Transcribe the mathematical formula shown in this image into raw LaTeX.";

function mimeForFile(filePath) {
  const ext = path.extname(filePath).toLowerCase();
  if (ext === ".jpg" || ext === ".jpeg") return "image/jpeg";
  if (ext === ".webp") return "image/webp";
  return "image/png";
}

function buildMessages(dataUrl) {
  return [
    { role: "system", content: SYSTEM_PROMPT },
    {
      role: "user",
      content: [
        { type: "text", text: USER_PROMPT },
        { type: "image_url", image_url: { url: dataUrl } },
      ],
    },
  ];
}

function parseModels(useOpenAiCompat) {
  const raw = process.env.BENCH_MODELS?.trim();
  const names = raw ? raw.split(",").map((s) => s.trim()).filter(Boolean) : VISION_BENCHMARK_ALIASES;
  return names.map((name) => {
    if (useOpenAiCompat) {
      return { alias: name, id: name, disableThinking: false };
    }
    return (
      resolveModel(name, {}) ?? {
        alias: name,
        id: name,
        disableThinking: false,
      }
    );
  });
}

function resolveChatCompletionsUrl(rawUrl) {
  const clean = rawUrl.trim().replace(/\/+$/, "");
  if (clean.endsWith("/chat/completions")) return clean;
  if (clean.endsWith("/v1")) return `${clean}/chat/completions`;
  return `${clean}/v1/chat/completions`;
}

function checkLatexSyntax(raw) {
  const clean = cleanTranslatedOutput(raw)
    .replace(/^```[a-z]*\s*/i, "")
    .replace(/\s*```$/i, "")
    .replace(/^\$\$|\$\$$/g, "")
    .replace(/^\$|\$$/g, "")
    .trim();
  let braceDepth = 0;
  let escaped = false;
  let balanced = true;
  for (const ch of clean) {
    if (escaped) {
      escaped = false;
      continue;
    }
    if (ch === "\\") {
      escaped = true;
      continue;
    }
    if (ch === "{") braceDepth += 1;
    else if (ch === "}") {
      braceDepth -= 1;
      if (braceDepth < 0) balanced = false;
    }
  }
  if (braceDepth !== 0) balanced = false;
  const flags = [];
  flags.push(balanced ? "花括号OK" : "花括号不配对");
  if (/<(?:think|thought)>/i.test(raw)) flags.push("含<think>");
  if (/```/.test(raw)) flags.push("含围栏");
  if (!clean) flags.push("空输出");
  return { clean, note: flags.join(" ") };
}

async function callOpenAiCompat({ endpoint, apiKey, modelName, dataUrl }) {
  const url = resolveChatCompletionsUrl(endpoint);
  const started = performance.now();
  const headers = { "Content-Type": "application/json" };
  if (apiKey) headers.Authorization = `Bearer ${apiKey}`;
  const res = await fetch(url, {
    method: "POST",
    headers,
    body: JSON.stringify({
      model: modelName,
      temperature: 0,
      max_tokens: /deep|reason|think/i.test(modelName) ? 3072 : 1024,
      messages: buildMessages(dataUrl),
    }),
  });
  const elapsedMs = Math.round(performance.now() - started);
  const textBody = await res.text();
  let data;
  try {
    data = JSON.parse(textBody);
  } catch {
    throw new Error(`HTTP ${res.status}: ${textBody.slice(0, 180)}`);
  }
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}: ${JSON.stringify(data)}`);
  }
  const content = extractAiText(data);
  const syntax = checkLatexSyntax(content);
  return {
    output: syntax.clean,
    note: [
      syntax.note,
      res.headers.get("X-Clippy-Fallback") === "1" ? `降级:${data?.model ?? ""}` : "",
      res.headers.get("X-Clippy-Cache") ? `Cache:${res.headers.get("X-Clippy-Cache")}` : "",
    ]
      .filter(Boolean)
      .join(" "),
    elapsedMs,
  };
}

async function callDirectCloudflare({ accountId, apiToken, modelSpec, dataUrl }) {
  const url = `https://api.cloudflare.com/client/v4/accounts/${accountId}/ai/run/${modelSpec.id}`;
  const payload = {
    messages: buildMessages(dataUrl),
    temperature: 0,
    max_tokens: modelSpec.disableThinking === false && /deep/i.test(modelSpec.alias) ? 3072 : 1024,
    ...(modelSpec.disableThinking ? { chat_template_kwargs: { enable_thinking: false } } : {}),
  };
  const started = performance.now();
  const res = await fetch(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${apiToken}`,
    },
    body: JSON.stringify(payload),
  });
  const elapsedMs = Math.round(performance.now() - started);
  const textBody = await res.text();
  let json;
  try {
    json = JSON.parse(textBody);
  } catch {
    throw new Error(`CF HTTP ${res.status}: ${textBody.slice(0, 180)}`);
  }
  if (!res.ok || json?.success === false) {
    throw new Error(`CF HTTP ${res.status}: ${JSON.stringify(json?.errors ?? json)}`);
  }
  const content = extractAiText(json.result);
  const syntax = checkLatexSyntax(content);
  const neurons = json?.result?.usage?.neurons;
  return {
    output: syntax.clean,
    note: [syntax.note, neurons != null ? `${Number(neurons).toFixed(1)}N` : ""].filter(Boolean).join(" "),
    elapsedMs,
  };
}

async function main() {
  const files = process.argv.slice(2).filter((arg) => !arg.startsWith("-"));
  const workerUrl = process.env.WORKER_URL?.trim();
  const workerKey = process.env.WORKER_API_KEY?.trim();
  const accountId = process.env.CLOUDFLARE_ACCOUNT_ID?.trim();
  const apiToken = process.env.CLOUDFLARE_API_TOKEN?.trim();
  const openaiEndpoint = process.env.OPENAI_ENDPOINT?.trim();
  const openaiKey = process.env.OPENAI_API_KEY?.trim();

  const useWorker = Boolean(workerUrl && workerKey);
  const useOpenAi = Boolean(openaiEndpoint);
  const useDirect = Boolean(accountId && apiToken);

  if (files.length === 0 || (!useWorker && !useDirect && !useOpenAi)) {
    console.error(
      "用法:\n" +
        "  WORKER_URL=\"https://<worker>/v1\" WORKER_API_KEY=\"clippy_...\" npm run bench:formula -- ./equation.png\n" +
        "  CLOUDFLARE_ACCOUNT_ID=\"...\" CLOUDFLARE_API_TOKEN=\"...\" npm run bench:formula -- ./equation.png\n" +
        "  OPENAI_ENDPOINT=\"https://api.example.com/v1\" OPENAI_API_KEY=\"sk-...\" BENCH_MODELS=\"qwen2.5-vl-7b-instruct\" npm run bench:formula -- ./equation.png"
    );
    process.exit(2);
  }

  const models = parseModels(useOpenAi && !useWorker && !useDirect);
  const modeLabel = useOpenAi
    ? `OpenAI-compatible (${openaiEndpoint})`
    : useWorker
      ? "Cloudflare Worker (/v1/chat/completions)"
      : "Cloudflare Workers AI 直连";
  console.log(`模式: ${modeLabel}`);
  console.log(`模型: ${models.map((m) => `${m.alias}(${m.id})`).join(", ")}\n`);

  for (const file of files) {
    const absPath = path.resolve(file);
    const bytes = readFileSync(absPath);
    const dataUrl = `data:${mimeForFile(absPath)};base64,${bytes.toString("base64")}`;
    console.log(`### 图片: ${file} (${(bytes.byteLength / 1024).toFixed(1)} KB)`);
    console.log("| 模型 | 耗时(ms) | 语法检查 | LaTeX 输出 |");
    console.log("|---|---|---|---|");
    for (const modelSpec of models) {
      try {
        const res = useOpenAi
          ? await callOpenAiCompat({
              endpoint: openaiEndpoint,
              apiKey: openaiKey,
              modelName: modelSpec.id,
              dataUrl,
            })
          : useWorker
            ? await callOpenAiCompat({
                endpoint: workerUrl,
                apiKey: workerKey,
                modelName: modelSpec.alias,
                dataUrl,
              })
            : await callDirectCloudflare({
                accountId,
                apiToken,
                modelSpec,
                dataUrl,
              });
        const oneLine = res.output.replace(/\r?\n/g, " ⏎ ").replace(/\|/g, "\\|");
        console.log(`| ${modelSpec.alias} | ${res.elapsedMs} | ${res.note} | \`${oneLine}\` |`);
      } catch (error) {
        console.log(`| ${modelSpec.alias} | - | FAILED | ${String(error.message).replace(/\|/g, "\\|")} |`);
      }
    }
    console.log("");
  }
}

main();
