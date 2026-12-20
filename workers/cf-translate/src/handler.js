import { resolveDirection, toM2m100Lang } from "./language.js";
import {
  DEFAULT_MAX_TOKENS,
  MODEL_CATALOG,
  buildTranslationMessages,
  cleanTranslatedOutput,
  extractAiText,
  hasMultimodalContent,
  prepareMessagesForModel,
  resolveFallbackModel,
  resolveModel,
  resolveVisionModel,
} from "./models.js";
import { renderSetupPage } from "./setup-page.js";

const DEFAULT_MAX_INPUT_BYTES = 64 * 1024;
const DEFAULT_MAX_MULTIMODAL_BYTES = 4 * 1024 * 1024;
const DEFAULT_CACHE_TTL_SECONDS = 86_400;
const TOKEN_HASH_KEY = "token_hash";

function jsonResponse(payload, status = 200, extraHeaders = {}) {
  return new Response(JSON.stringify(payload), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      ...corsHeaders(),
      ...extraHeaders,
    },
  });
}

function errorResponse(status, message, code) {
  return jsonResponse({ error: { message, code } }, status);
}

function corsHeaders() {
  return {
    "Access-Control-Allow-Origin": "*",
    "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
    "Access-Control-Allow-Headers": "Authorization, Content-Type, X-Clippy-Priority",
  };
}

async function sha256Hex(value) {
  const bytes = new TextEncoder().encode(value);
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

async function sha256Bytes(value) {
  const bytes = new TextEncoder().encode(value);
  return new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
}

function equalBytesConstantTime(a, b) {
  if (a.length !== b.length) {
    return false;
  }
  if (typeof crypto?.subtle?.timingSafeEqual === "function") {
    return crypto.subtle.timingSafeEqual(a, b);
  }
  let diff = 0;
  for (let i = 0; i < a.length; i += 1) {
    diff |= a[i] ^ b[i];
  }
  return diff === 0;
}

function generateSecretToken() {
  const bytes = new Uint8Array(24);
  crypto.getRandomValues(bytes);
  const hex = Array.from(bytes)
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
  return `clippy_${hex}`;
}

/**
 * 构建 Durable Object 状态处理器：仅持久化访问令牌的 SHA-256 哈希，
 * 并保证随机连接 URL 只在首次初始化（或主动轮换）时返回一次。
 */
export function createGatewayStateHandler(storage) {
  return async function handleGatewayState(request) {
    const url = new URL(request.url);

    if (request.method === "GET" && url.pathname === "/status") {
      const existingHash = await storage.get(TOKEN_HASH_KEY);
      return jsonResponse({ initialized: Boolean(existingHash) });
    }

    if (request.method === "POST" && url.pathname === "/init") {
      const existingHash = await storage.get(TOKEN_HASH_KEY);
      if (existingHash) {
        return jsonResponse({ initialized: true, firstVisit: false });
      }
      const token = generateSecretToken();
      await storage.put(TOKEN_HASH_KEY, await sha256Hex(token));
      return jsonResponse({ initialized: true, firstVisit: true, token });
    }

    if (request.method === "POST" && url.pathname === "/verify") {
      const existingHash = await storage.get(TOKEN_HASH_KEY);
      if (!existingHash) {
        return jsonResponse({ initialized: false, valid: false });
      }
      let presented = "";
      try {
        const body = await request.json();
        presented = String(body?.token ?? "").trim();
      } catch {
        presented = "";
      }
      if (!presented) {
        return jsonResponse({ initialized: true, valid: false });
      }
      const presentedHash = await sha256Hex(presented);
      const valid = equalBytesConstantTime(
        new TextEncoder().encode(presentedHash),
        new TextEncoder().encode(String(existingHash))
      );
      return jsonResponse({ initialized: true, valid });
    }

    if (request.method === "POST" && url.pathname === "/rotate") {
      const existingHash = await storage.get(TOKEN_HASH_KEY);
      if (existingHash) {
        let currentToken = "";
        try {
          const body = await request.json();
          currentToken = String(body?.currentToken ?? "").trim();
        } catch {
          currentToken = "";
        }
        const currentHash = await sha256Hex(currentToken);
        const valid =
          Boolean(currentToken) &&
          equalBytesConstantTime(
            new TextEncoder().encode(currentHash),
            new TextEncoder().encode(String(existingHash))
          );
        if (!valid) {
          return errorResponse(401, "Invalid token for rotation.", "unauthorized");
        }
      }
      const newToken = generateSecretToken();
      await storage.put(TOKEN_HASH_KEY, await sha256Hex(newToken));
      return jsonResponse({ ok: true, token: newToken });
    }

    return errorResponse(404, "Not found.", "not_found");
  };
}

function getGatewayStub(env) {
  if (!env?.GATEWAY_STATE || typeof env.GATEWAY_STATE.idFromName !== "function") {
    return null;
  }
  const epoch = String(env?.TOKEN_EPOCH ?? "").trim();
  const stateName = epoch ? `clippy-gateway-${epoch}` : "clippy-gateway-default";
  const id = env.GATEWAY_STATE.idFromName(stateName);
  return env.GATEWAY_STATE.get(id);
}

function parseApiKeys(raw) {
  return String(raw ?? "")
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);
}

function parseSecretRoute(pathname) {
  const match = pathname.match(/^\/s\/([^/]+)(\/.*)?$/);
  if (!match) {
    return { pathToken: null, innerPath: pathname };
  }
  let token = match[1];
  try {
    token = decodeURIComponent(token);
  } catch {
    // 保留原始分段，后续校验会安全拒绝。
  }
  return {
    pathToken: token.trim(),
    innerPath: match[2] || "/",
  };
}

async function verifyPresentedToken(presented, env) {
  const configuredKeys = parseApiKeys(env?.API_KEY);
  const stub = getGatewayStub(env);

  if (!stub && configuredKeys.length === 0) {
    return {
      ok: false,
      status: 503,
      code: "gateway_not_initialized",
      message: "GATEWAY_STATE binding or API_KEY secret is not configured.",
    };
  }

  if (!presented) {
    return {
      ok: false,
      status: 401,
      code: "unauthorized",
      message: "Missing secret link token (/s/<token>/v1) or Bearer token.",
    };
  }

  if (configuredKeys.length > 0) {
    const presentedDigest = await sha256Bytes(presented);
    let matched = false;
    for (const key of configuredKeys) {
      const expectedDigest = await sha256Bytes(key);
      if (equalBytesConstantTime(presentedDigest, expectedDigest)) {
        matched = true;
      }
    }
    if (matched) {
      return { ok: true };
    }
  }

  if (stub) {
    const res = await stub.fetch("https://gateway-state.internal/verify", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ token: presented }),
    });
    const data = await res.json();
    if (!data?.initialized && configuredKeys.length === 0) {
      return {
        ok: false,
        status: 503,
        code: "gateway_not_initialized",
        message: "Open GET / once in a browser to initialize your random connection URL.",
      };
    }
    if (data?.valid) {
      return { ok: true };
    }
  }

  return { ok: false, status: 401, code: "unauthorized", message: "Invalid gateway token." };
}

async function authorize(request, env, pathToken) {
  const auth = request.headers.get("Authorization") ?? "";
  const match = auth.match(/^Bearer\s+(.+)$/i);
  const bearerToken = match ? match[1].trim() : "";
  return verifyPresentedToken(pathToken || bearerToken, env);
}

function maxInputBytes(env, { allowMultimodal = false } = {}) {
  const raw = allowMultimodal ? env?.MAX_MULTIMODAL_BYTES : env?.MAX_INPUT_BYTES;
  const fallback = allowMultimodal ? DEFAULT_MAX_MULTIMODAL_BYTES : DEFAULT_MAX_INPUT_BYTES;
  const parsed = Number.parseInt(String(raw ?? fallback), 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}

function cacheTtlSeconds(env) {
  const parsed = Number.parseInt(String(env?.CACHE_TTL_SECONDS ?? DEFAULT_CACHE_TTL_SECONDS), 10);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : DEFAULT_CACHE_TTL_SECONDS;
}

async function readJsonBody(request, limitBytes, limitName = "MAX_INPUT_BYTES") {
  const declaredLength = request.headers.get("Content-Length");
  if (declaredLength !== null) {
    const parsedLength = Number(declaredLength);
    if (Number.isFinite(parsedLength) && parsedLength > limitBytes) {
      return {
        error: errorResponse(413, `Request payload exceeds ${limitName}.`, "payload_too_large"),
      };
    }
  }

  let raw;
  let byteLength = 0;
  if (request.body && typeof request.body.getReader === "function") {
    const reader = request.body.getReader();
    const chunks = [];
    let totalBytes = 0;
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) {
          break;
        }
        if (value && value.byteLength > 0) {
          totalBytes += value.byteLength;
          if (totalBytes > limitBytes) {
            await reader.cancel().catch(() => {});
            return {
              error: errorResponse(413, `Request payload exceeds ${limitName}.`, "payload_too_large"),
            };
          }
          chunks.push(value);
        }
      }
    } catch {
      return { error: errorResponse(400, "Malformed JSON request body.", "invalid_json") };
    }
    byteLength = totalBytes;
    const merged = new Uint8Array(totalBytes);
    let offset = 0;
    for (const chunk of chunks) {
      merged.set(chunk, offset);
      offset += chunk.byteLength;
    }
    raw = new TextDecoder().decode(merged);
  } else {
    raw = await request.text();
    byteLength = new TextEncoder().encode(raw).length;
    if (byteLength > limitBytes) {
      return {
        error: errorResponse(413, `Request payload exceeds ${limitName}.`, "payload_too_large"),
      };
    }
  }

  try {
    return { body: JSON.parse(raw), byteLength };
  } catch {
    return { error: errorResponse(400, "Malformed JSON request body.", "invalid_json") };
  }
}

async function runModelWithFallback({ env, modelSpec, aiPayload, multimodal = false }) {
  const gatewayId = String(env?.AI_GATEWAY_ID ?? "").trim();
  const options = gatewayId ? { gateway: { id: gatewayId } } : undefined;

  const invoke = async (spec, payload) => {
    const rawResult = options
      ? await env.AI.run(spec.id, payload, options)
      : await env.AI.run(spec.id, payload);
    const cleaned = cleanTranslatedOutput(extractAiText(rawResult));
    if (!cleaned) {
      throw new Error(`Model ${spec.id} returned an empty response`);
    }
    return cleaned;
  };

  try {
    const text = await invoke(modelSpec, aiPayload);
    return { text, modelUsed: modelSpec, fallbackUsed: false };
  } catch (primaryError) {
    const fallback = resolveFallbackModel(modelSpec, env, { multimodal });
    if (!fallback) {
      throw primaryError;
    }
    return { fallbackTrigger: primaryError, fallback };
  }
}

async function executeTranslation({
  env,
  ctx,
  deps,
  modelSpec,
  payloadForCache,
  aiPayload,
  runFallbackBuild,
  multimodal = false,
}) {
  const ttl = cacheTtlSeconds(env);
  const cache = deps?.cache ?? (typeof caches !== "undefined" ? caches.default : null);
  let cacheRequest = null;

  if (cache && ttl > 0 && payloadForCache) {
    const keyHash = await sha256Hex(JSON.stringify(payloadForCache));
    cacheRequest = new Request(`https://cache.clippy.internal/v1/${keyHash}`, { method: "GET" });
    const hit = await cache.match(cacheRequest);
    if (hit) {
      const cachedData = await hit.json();
      return { ...cachedData, cacheStatus: "HIT" };
    }
  }

  let outcome = await runModelWithFallback({ env, modelSpec, aiPayload, multimodal });
  if (outcome.fallback) {
    const fbSpec = outcome.fallback;
    const fbPrepared = runFallbackBuild(fbSpec);
    const gatewayId = String(env?.AI_GATEWAY_ID ?? "").trim();
    const options = gatewayId ? { gateway: { id: gatewayId } } : undefined;
    const rawResult = options
      ? await env.AI.run(fbSpec.id, fbPrepared.aiPayload, options)
      : await env.AI.run(fbSpec.id, fbPrepared.aiPayload);
    const cleaned = cleanTranslatedOutput(extractAiText(rawResult));
    if (!cleaned) {
      throw outcome.fallbackTrigger;
    }
    outcome = { text: cleaned, modelUsed: fbSpec, fallbackUsed: true };
  }

  const record = {
    text: outcome.text,
    modelId: outcome.modelUsed.id,
    modelAlias: outcome.modelUsed.alias,
    fallbackUsed: outcome.fallbackUsed,
  };

  if (cache && cacheRequest && ttl > 0) {
    const toStore = new Response(JSON.stringify(record), {
      headers: {
        "Content-Type": "application/json",
        "Cache-Control": `public, max-age=${ttl}`,
      },
    });
    const writePromise = cache.put(cacheRequest, toStore);
    if (typeof ctx?.waitUntil === "function") {
      ctx.waitUntil(writePromise);
    } else {
      await writePromise;
    }
  }

  return { ...record, cacheStatus: "MISS" };
}

export async function handleRequest(request, env = {}, ctx = {}, deps = {}) {
  if (request.method === "OPTIONS") {
    return new Response(null, { status: 204, headers: corsHeaders() });
  }

  const url = new URL(request.url);
  const stub = getGatewayStub(env);
  const { pathToken, innerPath } = parseSecretRoute(url.pathname);

  if (request.method === "GET" && url.pathname === "/") {
    let initState = { initialized: false, firstVisit: false, token: null };
    if (stub) {
      const res = await stub.fetch("https://gateway-state.internal/init", { method: "POST" });
      initState = await res.json();
    }
    const html = renderSetupPage({
      origin: url.origin,
      firstVisit: Boolean(initState.firstVisit && initState.token),
      initialized: Boolean(initState.initialized || parseApiKeys(env?.API_KEY).length > 0),
      token: initState.token ?? "",
      languagePriority: String(env?.LANGUAGE_PRIORITY ?? "zh-CN,en"),
    });
    return new Response(html, {
      status: 200,
      headers: {
        "Content-Type": "text/html; charset=utf-8",
        "Cache-Control": "no-store",
      },
    });
  }

  if (request.method === "GET" && url.pathname === "/health") {
    let initialized = parseApiKeys(env?.API_KEY).length > 0;
    if (!initialized && stub) {
      const res = await stub.fetch("https://gateway-state.internal/status", { method: "GET" });
      const data = await res.json();
      initialized = Boolean(data?.initialized);
    }
    return jsonResponse({
      ok: true,
      service: "clippy-cf-translate",
      initialized,
      default_model: resolveModel("auto", env)?.id ?? null,
      models: MODEL_CATALOG.map((m) => m.alias),
      auth_mode: "random-url-and-bearer",
    });
  }

  if (request.method === "POST" && pathToken && innerPath === "/rotate") {
    if (!stub) {
      return errorResponse(503, "GATEWAY_STATE binding is unavailable.", "missing_state_binding");
    }
    const res = await stub.fetch("https://gateway-state.internal/rotate", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ currentToken: pathToken }),
    });
    const data = await res.json();
    if (!res.ok || !data?.token) {
      return errorResponse(401, "Invalid gateway token for rotation.", "unauthorized");
    }
    return jsonResponse({
      ok: true,
      endpoint: `${url.origin}/s/${data.token}/v1`,
      rotate_url: `${url.origin}/s/${data.token}/rotate`,
    });
  }

  if (!innerPath.startsWith("/v1/")) {
    return errorResponse(404, "Endpoint not found.", "not_found");
  }

  const auth = await authorize(request, env, pathToken);
  if (!auth.ok) {
    return errorResponse(auth.status, auth.message, auth.code);
  }

  if (!env?.AI || typeof env.AI.run !== "function") {
    return errorResponse(503, "Workers AI binding 'AI' is unavailable.", "missing_ai_binding");
  }

  if (request.method === "GET" && innerPath === "/v1/models") {
    return jsonResponse({
      object: "list",
      data: MODEL_CATALOG.map((entry) => ({
        id: entry.id,
        alias: entry.alias,
        type: entry.type,
        vision: Boolean(entry.vision),
        tier: entry.tier,
        badge: entry.badge,
        neurons_per_call: entry.neuronsPerCall,
        daily_free_quota: entry.dailyFreeQuota,
        description: entry.description,
      })),
    });
  }

  if (request.method !== "POST") {
    return errorResponse(405, "Method not allowed.", "method_not_allowed");
  }

  const isChatCompletions = innerPath === "/v1/chat/completions";
  const parsed = await readJsonBody(
    request,
    maxInputBytes(env, { allowMultimodal: isChatCompletions }),
    isChatCompletions ? "MAX_MULTIMODAL_BYTES" : "MAX_INPUT_BYTES"
  );
  if (parsed.error) {
    return parsed.error;
  }
  const body = parsed.body;
  const headerPriority = request.headers.get("X-Clippy-Priority");

  if (innerPath === "/v1/chat/completions") {
    if (body?.stream === true) {
      return errorResponse(400, "Streaming responses are not enabled on this gateway.", "stream_not_supported");
    }
    const validMessage = (msg) =>
      msg !== null &&
      typeof msg === "object" &&
      !Array.isArray(msg) &&
      typeof msg.role === "string" &&
      msg.role.trim().length > 0 &&
      (typeof msg.content === "string" || Array.isArray(msg.content));
    if (
      !Array.isArray(body?.messages) ||
      body.messages.length === 0 ||
      !body.messages.every(validMessage)
    ) {
      return errorResponse(
        400,
        "Expected non-empty messages array with role and content.",
        "invalid_messages"
      );
    }
    const multimodal = hasMultimodalContent(body.messages);
    if (!multimodal && parsed.byteLength > maxInputBytes(env, { allowMultimodal: false })) {
      return errorResponse(413, "Request payload exceeds MAX_INPUT_BYTES.", "payload_too_large");
    }

    let temperature = 0;
    if (body?.temperature !== undefined) {
      if (
        typeof body.temperature !== "number" ||
        !Number.isFinite(body.temperature) ||
        body.temperature < 0 ||
        body.temperature > 2
      ) {
        return errorResponse(
          400,
          "Invalid temperature; expected a finite number between 0 and 2.",
          "invalid_temperature"
        );
      }
      temperature = body.temperature;
    }

    let modelSpec = null;
    let visionRerouted = false;
    if (multimodal) {
      const visionResolved = resolveVisionModel(body?.model, env);
      if (visionResolved) {
        modelSpec = visionResolved.modelSpec;
        visionRerouted = visionResolved.rerouted;
      }
    } else {
      modelSpec = resolveModel(body?.model, env);
    }
    if (!modelSpec) {
      return errorResponse(400, `Unsupported model: ${String(body?.model ?? "")}`, "unsupported_model");
    }

    const priority = body?.priority ?? headerPriority;
    const maxTokens = body?.max_tokens;
    const prepared = prepareMessagesForModel({
      messages: body.messages,
      modelSpec,
      priority,
      defaultPriority: env?.LANGUAGE_PRIORITY,
      maxTokens,
      temperature,
    });

    if (!prepared.multimodal && !prepared.sourceText.trim()) {
      return errorResponse(400, "Translation input is empty.", "empty_input");
    }

    const allowCache = temperature === 0;
    const result = await executeTranslation({
      env,
      ctx,
      deps,
      modelSpec,
      multimodal: prepared.multimodal,
      payloadForCache: allowCache
        ? { version: 2, route: "chat", model: modelSpec.id, alias: modelSpec.alias, payload: prepared.aiPayload }
        : null,
      aiPayload: prepared.aiPayload,
      runFallbackBuild: (fbSpec) =>
        prepareMessagesForModel({
          messages: body.messages,
          modelSpec: fbSpec,
          priority,
          defaultPriority: env?.LANGUAGE_PRIORITY,
          maxTokens,
          temperature,
        }),
    });

    return jsonResponse(
      {
        id: `clippy-cf-${await sha256Hex(`${result.modelId}:${Date.now()}:${prepared.sourceText.slice(0, 32)}`).then((s) => s.slice(0, 12))}`,
        object: "chat.completion",
        created: Math.floor(Date.now() / 1000),
        model: result.modelId,
        choices: [
          {
            index: 0,
            message: {
              role: "assistant",
              content: result.text,
            },
            finish_reason: "stop",
          },
        ],
        clippy_meta: {
          alias: result.modelAlias,
          multimodal: prepared.multimodal,
          detected_source_language: prepared.direction.detectedSource,
          target_language: prepared.direction.target,
          fallback_used: result.fallbackUsed,
          vision_rerouted: visionRerouted,
          cache: result.cacheStatus,
        },
      },
      200,
      {
        "X-Clippy-Model": result.modelId,
        "X-Clippy-Cache": result.cacheStatus,
        "X-Clippy-Direction": `${prepared.direction.detectedSource ?? prepared.direction.source}->${prepared.direction.target}`,
        ...(result.fallbackUsed ? { "X-Clippy-Fallback": "1" } : {}),
        ...(visionRerouted ? { "X-Clippy-Vision-Rerouted": "1" } : {}),
      }
    );
  }

  if (innerPath === "/v1/translate") {
    const text = String(body?.text ?? "");
    if (!text.trim()) {
      return errorResponse(400, "Translation text must not be empty.", "empty_input");
    }
    const modelSpec = resolveModel(body?.model, env);
    if (!modelSpec) {
      return errorResponse(400, `Unsupported model: ${String(body?.model ?? "")}`, "unsupported_model");
    }
    const direction = resolveDirection({
      text,
      source: body?.source,
      target: body?.target,
      priority: body?.priority ?? headerPriority ?? env?.LANGUAGE_PRIORITY,
    });

    const buildPayload = (spec) => {
      if (spec.type === "nmt") {
        const src =
          (direction.detectedSource ?? direction.source) === "auto"
            ? "en"
            : (direction.detectedSource ?? direction.source);
        return {
          aiPayload: {
            text,
            source_lang: toM2m100(src),
            target_lang: toM2m100(direction.target),
          },
        };
      }
      return {
        aiPayload: {
          messages: buildTranslationMessages({
            text,
            source: direction.detectedSource ?? direction.source,
            target: direction.target,
          }),
          temperature: 0,
          max_tokens: DEFAULT_MAX_TOKENS,
          ...(spec.disableThinking ? { chat_template_kwargs: { enable_thinking: false } } : {}),
        },
      };
    };

    const primaryBuilt = buildPayload(modelSpec);
    const result = await executeTranslation({
      env,
      ctx,
      deps,
      modelSpec,
      payloadForCache: {
        route: "translate",
        model: modelSpec.id,
        alias: modelSpec.alias,
        payload: primaryBuilt.aiPayload,
      },
      aiPayload: primaryBuilt.aiPayload,
      runFallbackBuild: buildPayload,
    });

    return jsonResponse(
      {
        translated_text: result.text,
        model: result.modelId,
        alias: result.modelAlias,
        detected_source_language: direction.detectedSource,
        target_language: direction.target,
        priority: direction.priority,
        fallback_used: result.fallbackUsed,
      },
      200,
      {
        "X-Clippy-Model": result.modelId,
        "X-Clippy-Cache": result.cacheStatus,
        "X-Clippy-Direction": `${direction.detectedSource ?? direction.source}->${direction.target}`,
        ...(result.fallbackUsed ? { "X-Clippy-Fallback": "1" } : {}),
      }
    );
  }

  return errorResponse(404, "Endpoint not found.", "not_found");
}

function toM2m100(code) {
  return toM2m100Lang(code) || "en";
}
