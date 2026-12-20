import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createGatewayStateHandler, handleRequest } from "../src/handler.js";
import { detectLanguage, parsePriorityList, resolveDirection } from "../src/language.js";
import { cleanTranslatedOutput, MODEL_CATALOG, resolveModel, unwrapSourceTextTag } from "../src/models.js";

function createMemoryCache() {
  const store = new Map();
  return {
    store,
    async match(req) {
      const hit = store.get(req.url);
      return hit ? hit.clone() : undefined;
    },
    async put(req, res) {
      store.set(req.url, res.clone());
    },
  };
}

function createMemoryGatewayState() {
  const instances = new Map();
  const instanceMap = (id) => {
    const key = String(id || "clippy-gateway-default");
    if (!instances.has(key)) {
      instances.set(key, new Map());
    }
    return instances.get(key);
  };
  return {
    storage: instanceMap("clippy-gateway-default"),
    idFromName(name) {
      return name;
    },
    get(id) {
      const map = instanceMap(id);
      const storage = {
        async get(key) {
          return map.get(key);
        },
        async put(key, value) {
          map.set(key, value);
        },
      };
      const handler = createGatewayStateHandler(storage);
      return {
        fetch(input, init) {
          const req = input instanceof Request ? input : new Request(input, init);
          return handler(req);
        },
      };
    },
  };
}

function bearerHeaders(token, extra = {}) {
  return {
    Authorization: `Bearer ${token}`,
    ...extra,
  };
}

function baseEnv(overrides = {}) {
  return {
    GATEWAY_STATE: createMemoryGatewayState(),
    AI: {
      async run() {
        return { response: "ok" };
      },
    },
    ...overrides,
  };
}

test("detectLanguage identifies Chinese, English, Japanese, Korean, French, German, Spanish, Russian, Arabic", () => {
  assert.equal(detectLanguage("这是一个测试，包含 `foo_bar` 代码块"), "zh");
  assert.equal(detectLanguage("Clippy translates clipboard text with low latency."), "en");
  assert.equal(detectLanguage("クリップボードの履歴をローカルに保存します。"), "ja");
  assert.equal(detectLanguage("클립보드 기록을 번역합니다."), "ko");
  assert.equal(detectLanguage("Bonjour le monde, merci pour votre aide."), "fr");
  assert.equal(detectLanguage("Guten Morgen Welt, danke für das Paket."), "de");
  assert.equal(detectLanguage("Hola mundo, muchas gracias por todo."), "es");
  assert.equal(detectLanguage("Привет мир"), "ru");
  assert.equal(detectLanguage("مرحبا بالعالم"), "ar");
  assert.equal(detectLanguage("123456 ---"), null);
});

test("resolveDirection supports configurable priority lists and automatic bidirectional swapping", () => {
  assert.deepEqual(parsePriorityList("zh-CN, en, zh, auto"), ["zh-CN", "en"]);

  const zhFirst = ["zh-CN", "en"];
  assert.equal(resolveDirection({ text: "Hello world", priority: zhFirst }).target, "zh-CN");
  assert.equal(resolveDirection({ text: "你好，世界", priority: zhFirst }).target, "en");
  assert.equal(resolveDirection({ text: "日本語のテスト", priority: zhFirst }).target, "zh-CN");
  assert.equal(
    resolveDirection({ text: "你好，世界", source: "auto", target: "zh-CN", priority: zhFirst }).target,
    "en"
  );

  const enFirst = "en,zh-CN";
  assert.equal(resolveDirection({ text: "你好，世界", priority: enFirst }).target, "en");
  assert.equal(resolveDirection({ text: "Hello world", priority: enFirst }).target, "zh-CN");
  assert.equal(resolveDirection({ text: "Bonjour le monde", priority: enFirst }).target, "en");
});

test("model resolution allows presets, gpt-4o-mini fallback, and dynamic @cf/... switching", () => {
  const env = baseEnv();
  assert.equal(resolveModel("auto", env).id, "@cf/google/gemma-4-26b-a4b-it");
  assert.equal(resolveModel("auto", env).alias, "gemma4");
  assert.equal(resolveModel("auto", env).disableThinking, true);
  assert.equal(resolveModel("", env).id, "@cf/google/gemma-4-26b-a4b-it");
  assert.equal(resolveModel("gpt-4o-mini", env).id, "@cf/google/gemma-4-26b-a4b-it");
  assert.equal(resolveModel("glm", env).id, "@cf/zai-org/glm-4.7-flash");
  assert.equal(resolveModel("glm", env).disableThinking, true);
  assert.equal(resolveModel("eco", env).id, "@cf/zai-org/glm-4.7-flash");
  assert.equal(resolveModel("sealion", env).id, "@cf/aisingapore/gemma-sea-lion-v4-27b-it");
  assert.equal(resolveModel("gemma", env).id, "@cf/aisingapore/gemma-sea-lion-v4-27b-it");
  assert.equal(resolveModel("qwen", env).id, "@cf/qwen/qwen3.8-27b");
  assert.equal(resolveModel("qwen", env).vision, true);
  assert.equal(resolveModel("qwen", env).disableThinking, true);
  assert.equal(resolveModel("gemma4-deep", env).id, "@cf/google/gemma-4-26b-a4b-it");
  assert.equal(resolveModel("gemma4-deep", env).disableThinking, false);
  assert.equal(resolveModel("literary", env).alias, "gemma4-deep");
  assert.equal(resolveModel("@cf/google/gemma-4-26b-a4b-it", env).alias, "gemma4");
  assert.equal(resolveModel("mistral", env).id, "@cf/mistralai/mistral-small-3.1-24b-instruct");
  // 兼容旧配置保留的模型别名仍可解析，但不出现在推荐目录中。
  assert.equal(resolveModel("fast", env).id, "@cf/meta/llama-3.1-8b-instruct-fp8-fast");
  assert.equal(resolveModel("llama70b", env).id, "@cf/meta/llama-3.3-70b-instruct-fp8-fast");
  assert.equal(resolveModel("m2m100", env).id, "@cf/meta/m2m100-1.2b");
  assert.equal(resolveModel("@cf/openai/gpt-oss-20b", env), null);
  assert.equal(
    resolveModel("@cf/openai/gpt-oss-20b", baseEnv({ ALLOW_ANY_CF_MODEL: "true" })).id,
    "@cf/openai/gpt-oss-20b"
  );
  assert.equal(resolveModel("not-a-cf-model", env), null);
  assert.deepEqual(
    MODEL_CATALOG.map((m) => m.alias),
    ["gemma4", "glm", "sealion", "qwen", "gemma4-deep", "mistral"]
  );
});

test("zero-config GET / mints a one-time Bearer token with CSP/security headers and hides it on repeat visits", async () => {
  const env = baseEnv();
  const firstRes = await handleRequest(new Request("https://clippy.example.workers.dev/"), env);
  assert.equal(firstRes.status, 200);
  assert.equal(firstRes.headers.get("Cache-Control"), "no-store");
  assert.equal(firstRes.headers.get("Referrer-Policy"), "no-referrer");
  assert.equal(firstRes.headers.get("X-Frame-Options"), "DENY");
  assert.equal(firstRes.headers.get("X-Content-Type-Options"), "nosniff");
  const csp = firstRes.headers.get("Content-Security-Policy") || "";
  const nonceMatch = csp.match(/script-src 'nonce-([a-f0-9]+)'/);
  assert.ok(nonceMatch, "expected per-request script nonce in CSP");
  assert.match(csp, /default-src 'none'/);
  assert.match(csp, /frame-ancestors 'none'/);
  assert.match(csp, /base-uri 'none'/);

  const firstHtml = await firstRes.text();
  assert.ok(firstHtml.includes(`<script nonce="${nonceMatch[1]}">`), "script tag must carry CSP nonce");
  assert.ok(!/\sonclick=/i.test(firstHtml), "setup page must not contain inline onclick handlers");
  assert.ok(firstHtml.includes("https://clippy.example.workers.dev/v1"), "expected canonical /v1 endpoint");
  assert.ok(!firstHtml.includes("/s/clippy_"), "setup page must not mint /s/<token>/v1 URLs");
  const match = firstHtml.match(/(clippy_[a-f0-9]{48})/);
  assert.ok(match, "expected one-time random Bearer token in initial setup HTML");
  const token = match[1];

  // 持久层只保存 SHA-256 哈希，不保存明文令牌。
  assert.notEqual(env.GATEWAY_STATE.storage.get("token_hash"), token);

  const secondRes = await handleRequest(new Request("https://clippy.example.workers.dev/"), env);
  assert.equal(secondRes.status, 200);
  const secondHtml = await secondRes.text();
  assert.ok(!secondHtml.includes(token), "token must not be exposed on subsequent GET / visits");
});

test("Bearer auth on /v1 works, rejects wrong/malformed headers, and /s/<token>/... returns 410 Gone", async () => {
  const env = baseEnv({
    AI: {
      async run(modelId, payload) {
        return { choices: [{ message: { content: `translated:${modelId}:${payload.messages?.length ?? 0}` } }] };
      },
    },
  });

  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const token = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const noAuthRes = await handleRequest(new Request("https://worker.test/v1/models"), env);
  assert.equal(noAuthRes.status, 401);
  assert.equal(noAuthRes.headers.get("X-Content-Type-Options"), "nosniff");
  assert.equal(noAuthRes.headers.get("Referrer-Policy"), "no-referrer");

  const extraSpaceAuth = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: { Authorization: `Bearer ${token} extra` },
    }),
    env
  );
  assert.equal(extraSpaceAuth.status, 401);

  const badBearerRes = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: bearerHeaders("clippy_wrongtoken123456"),
    }),
    env
  );
  assert.equal(badBearerRes.status, 401);

  for (const legacyPath of [
    `/s/${token}/v1/models`,
    `/s/${token}/v1/chat/completions`,
    `/s/${token}/rotate`,
  ]) {
    const legacyRes = await handleRequest(
      new Request(`https://worker.test${legacyPath}`, {
        method: legacyPath.endsWith("/models") ? "GET" : "POST",
      }),
      env
    );
    assert.equal(legacyRes.status, 410);
    const legacyJson = await legacyRes.json();
    assert.equal(legacyJson.error.code, "path_token_deprecated");
  }

  const modelsRes = await handleRequest(
    new Request("https://worker.test/v1/models", { headers: bearerHeaders(token) }),
    env
  );
  assert.equal(modelsRes.status, 200);
  const modelsJson = await modelsRes.json();
  assert.equal(modelsJson.data.length, 6);
  assert.equal(modelsJson.data[0].alias, "gemma4");
  assert.equal(modelsJson.data[0].badge, "Recommended");
  assert.equal(modelsJson.data[0].daily_free_quota, "~3,000");

  for (const model of ["gemma4", "glm", "qwen", "@cf/meta/llama-3.3-70b-instruct-fp8-fast"]) {
    const res = await handleRequest(
      new Request("https://worker.test/v1/chat/completions", {
        method: "POST",
        headers: bearerHeaders(token, { "Content-Type": "application/json" }),
        body: JSON.stringify({
          model,
          messages: [{ role: "user", content: "Hello world" }],
        }),
      }),
      env,
      {},
      { cache: createMemoryCache() }
    );
    assert.equal(res.status, 200);
    const json = await res.json();
    assert.match(json.choices[0].message.content, /^translated:@cf\//);
  }
});

test("POST /rotate issues a new Bearer token with no-store, invalidates the old one, and fails closed when uninitialized", async () => {
  const uninitEnv = baseEnv();
  const uninitRotate = await handleRequest(
    new Request("https://worker.test/rotate", {
      method: "POST",
      headers: bearerHeaders("clippy_anything123456789012345"),
    }),
    uninitEnv
  );
  assert.equal(uninitRotate.status, 409);
  assert.equal(uninitRotate.headers.get("Cache-Control"), "no-store");
  assert.equal((await uninitRotate.json()).error.code, "not_initialized");

  const env = baseEnv();
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const oldToken = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const badRotate = await handleRequest(
    new Request("https://worker.test/rotate", {
      method: "POST",
      headers: bearerHeaders("clippy_wrongtoken12345678901234"),
    }),
    env
  );
  assert.equal(badRotate.status, 401);
  assert.equal(badRotate.headers.get("Cache-Control"), "no-store");

  const rotateRes = await handleRequest(
    new Request("https://worker.test/rotate", {
      method: "POST",
      headers: bearerHeaders(oldToken),
    }),
    env
  );
  assert.equal(rotateRes.status, 200);
  assert.equal(rotateRes.headers.get("Cache-Control"), "no-store");
  const rotated = await rotateRes.json();
  assert.equal(rotated.endpoint, "https://worker.test/v1");
  assert.equal(rotated.rotate_url, "https://worker.test/rotate");
  assert.match(rotated.token, /^clippy_[a-f0-9]{48}$/);
  assert.notEqual(rotated.token, oldToken);

  const oldUse = await handleRequest(
    new Request("https://worker.test/v1/models", { headers: bearerHeaders(oldToken) }),
    env
  );
  assert.equal(oldUse.status, 401);

  const newUse = await handleRequest(
    new Request("https://worker.test/v1/models", { headers: bearerHeaders(rotated.token) }),
    env
  );
  assert.equal(newUse.status, 200);
});

test("API_KEY closes all three DO bypass paths (GET /, POST /rotate, and verifyPresentedToken)", async () => {
  const state = createMemoryGatewayState();
  // 先在无 API_KEY 下初始化一个合法 DO token。
  const doOnlyEnv = baseEnv({ GATEWAY_STATE: state });
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), doOnlyEnv)).text();
  const doToken = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  // 配置 API_KEY 后，所有三条绕过链均须封死。
  let initCalled = false;
  const wrappedState = {
    idFromName: (n) => state.idFromName(n),
    get: (id) => {
      const stub = state.get(id);
      return {
        fetch(input, init) {
          const url = input instanceof Request ? input.url : String(input);
          if (url.endsWith("/init")) initCalled = true;
          return stub.fetch(input, init);
        },
      };
    },
  };
  const apiKeyEnv = baseEnv({ GATEWAY_STATE: wrappedState, API_KEY: "primary-secret,secondary-secret" });

  // 1) GET / 不调用 DO /init，不生成/回显 token，显示 API_KEY secret configured
  const rootRes = await handleRequest(new Request("https://worker.test/"), apiKeyEnv);
  assert.equal(rootRes.status, 200);
  assert.equal(initCalled, false);
  const rootHtml = await rootRes.text();
  assert.ok(rootHtml.includes("API_KEY secret configured"));
  assert.ok(!/clippy_[a-f0-9]{48}/.test(rootHtml));

  // 2) POST /rotate 返回 403 rotation_disabled 且带 no-store
  const rotateRes = await handleRequest(
    new Request("https://worker.test/rotate", {
      method: "POST",
      headers: bearerHeaders("primary-secret"),
    }),
    apiKeyEnv
  );
  assert.equal(rotateRes.status, 403);
  assert.equal(rotateRes.headers.get("Cache-Control"), "no-store");
  assert.equal((await rotateRes.json()).error.code, "rotation_disabled");

  // 3) verifyPresentedToken 绝不 fall through 到 DO（已合法的 DO token 也被拒绝）
  const doTokenRes = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: bearerHeaders(doToken),
    }),
    apiKeyEnv
  );
  assert.equal(doTokenRes.status, 401);

  const badKeyRes = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: bearerHeaders("wrong-key"),
    }),
    apiKeyEnv
  );
  assert.equal(badKeyRes.status, 401);

  const okSecondaryRes = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: bearerHeaders("secondary-secret"),
    }),
    apiKeyEnv
  );
  assert.equal(okSecondaryRes.status, 200);
});

test("Gemma4 disables thinking by default, strips <think>, and separates cache from gemma4-deep", async () => {
  const seenCalls = [];
  const cache = createMemoryCache();
  const env = baseEnv({
    AI: {
      async run(modelId, payload) {
        seenCalls.push({ modelId, payload });
        return {
          choices: [{ message: { content: "<think>internal reasoning</think>\n你好，`Clippy` 世界！" } }],
        };
      },
    },
  });
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const token = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const reqWithModel = (model) =>
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: bearerHeaders(token, { "Content-Type": "application/json" }),
      body: JSON.stringify({
        model,
        temperature: 0,
        messages: [
          {
            role: "system",
            content:
              "You are a strict, professional translation engine. Translate the text inside <source_text> from the automatically detected source language into zh-CN.",
          },
          { role: "user", content: "<source_text>\nHello, `Clippy` world!\n</source_text>" },
        ],
      }),
    });

  const res = await handleRequest(reqWithModel("auto"), env, {}, { cache });
  assert.equal(res.status, 200);
  const payload = await res.json();
  assert.equal(seenCalls[0].modelId, "@cf/google/gemma-4-26b-a4b-it");
  assert.deepEqual(seenCalls[0].payload.chat_template_kwargs, { enable_thinking: false });
  assert.equal(payload.choices[0].message.content, "你好，`Clippy` 世界！");
  assert.equal(cleanTranslatedOutput("<think>truncated thinking without close"), "");

  // gemma4-deep 与 gemma4 共用同一模型 ID，但开启思考且不共享同一条缓存。
  const deepRes = await handleRequest(reqWithModel("gemma4-deep"), env, {}, { cache });
  assert.equal(deepRes.status, 200);
  assert.equal(deepRes.headers.get("X-Clippy-Cache"), "MISS");
  assert.equal(seenCalls.length, 2);
  assert.equal(seenCalls[1].modelId, "@cf/google/gemma-4-26b-a4b-it");
  assert.equal(seenCalls[1].payload.chat_template_kwargs, undefined);
});

test("m2m100 works via both /v1/chat/completions and /v1/translate", async () => {
  let captured = null;
  const env = baseEnv({
    AI: {
      async run(modelId, payload) {
        captured = { modelId, payload };
        return { translated_text: "你好世界" };
      },
    },
  });
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const token = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const res = await handleRequest(
    new Request("https://worker.test/v1/translate", {
      method: "POST",
      headers: bearerHeaders(token, { "Content-Type": "application/json" }),
      body: JSON.stringify({ text: "Hello world", model: "m2m100", priority: "zh-CN,en" }),
    }),
    env,
    {},
    { cache: createMemoryCache() }
  );

  assert.equal(res.status, 200);
  assert.deepEqual(captured, {
    modelId: "@cf/meta/m2m100-1.2b",
    payload: { text: "Hello world", source_lang: "en", target_lang: "zh" },
  });
  const json = await res.json();
  assert.equal(json.translated_text, "你好世界");
  assert.equal(json.target_language, "zh-CN");
});

test("cache is disabled by default, isolates entries per token when enabled, and falls back to glm", async () => {
  let calls = 0;
  let seenFallbackModel = null;
  const cache = createMemoryCache();
  const makeAi = () => ({
    async run(modelId) {
      calls += 1;
      if (modelId === "@cf/google/gemma-4-26b-a4b-it") {
        throw new Error("primary overloaded");
      }
      seenFallbackModel = modelId;
      return { response: "备用译文" };
    },
  });

  // 默认 CACHE_TTL_SECONDS=0：两次相同请求均 MISS
  const defaultEnv = baseEnv({ AI: makeAi() });
  const defaultHtml = await (await handleRequest(new Request("https://worker.test/"), defaultEnv)).text();
  const defaultToken = defaultHtml.match(/(clippy_[a-f0-9]{48})/)[1];
  const makeDefaultReq = () =>
    new Request("https://worker.test/v1/translate", {
      method: "POST",
      headers: bearerHeaders(defaultToken, { "Content-Type": "application/json" }),
      body: JSON.stringify({ text: "Hello default no-cache", model: "gemma4", priority: "zh-CN,en" }),
    });
  const d1 = await handleRequest(makeDefaultReq(), defaultEnv, {}, { cache });
  const d2 = await handleRequest(makeDefaultReq(), defaultEnv, {}, { cache });
  assert.equal(d1.headers.get("X-Clippy-Cache"), "MISS");
  assert.equal(d2.headers.get("X-Clippy-Cache"), "MISS");
  assert.equal(calls, 4);

  // 显式开启 CACHE_TTL_SECONDS=300：同 token HIT，异 token MISS，且 Cache-Control 为 private
  calls = 0;
  seenFallbackModel = null;
  const cachedEnv = baseEnv({
    CACHE_TTL_SECONDS: "300",
    API_KEY: "token-a,token-b",
    AI: makeAi(),
  });
  const makeReq = (tok) =>
    new Request("https://worker.test/v1/translate", {
      method: "POST",
      headers: bearerHeaders(tok, { "Content-Type": "application/json" }),
      body: JSON.stringify({ text: "Hello fallback test", model: "gemma4", priority: "zh-CN,en" }),
    });

  const first = await handleRequest(makeReq("token-a"), cachedEnv, {}, { cache });
  assert.equal(first.status, 200);
  assert.equal(first.headers.get("X-Clippy-Fallback"), "1");
  assert.equal(seenFallbackModel, "@cf/zai-org/glm-4.7-flash");
  assert.equal(first.headers.get("X-Clippy-Cache"), "MISS");
  assert.equal(first.headers.get("Cache-Control"), "private, max-age=300");
  assert.equal(calls, 2);

  const second = await handleRequest(makeReq("token-a"), cachedEnv, {}, { cache });
  assert.equal(second.status, 200);
  assert.equal(second.headers.get("X-Clippy-Cache"), "HIT");
  assert.equal(second.headers.get("Cache-Control"), "private, max-age=300");
  assert.equal(calls, 2);

  const otherToken = await handleRequest(makeReq("token-b"), cachedEnv, {}, { cache });
  assert.equal(otherToken.status, 200);
  assert.equal(otherToken.headers.get("X-Clippy-Cache"), "MISS");
  assert.equal(calls, 4);
  for (const stored of cache.store.values()) {
    assert.equal(stored.headers.get("Cache-Control"), "private, max-age=300");
  }
});

test("POST /v1/chat/completions rewrites system prompt on priority swap, sets max_tokens, and strips <thought>", async () => {
  let capturedPayload = null;
  const env = baseEnv({
    AI: {
      async run(_modelId, payload) {
        capturedPayload = payload;
        return {
          choices: [{ message: { content: "<thought>internal plan</thought>\nHello, world!" } }],
        };
      },
    },
  });
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const token = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const res = await handleRequest(
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: bearerHeaders(token, { "Content-Type": "application/json" }),
      body: JSON.stringify({
        model: "qwen",
        priority: "zh-CN,en",
        messages: [
          {
            role: "system",
            content:
              "You are a strict, professional translation engine. Translate the text inside <source_text> from the automatically detected source language into zh-CN.",
          },
          { role: "user", content: "<source_text>\n你好，世界！\n</source_text>" },
        ],
      }),
    }),
    env,
    {},
    { cache: createMemoryCache() }
  );

  assert.equal(res.status, 200);
  assert.equal(res.headers.get("X-Clippy-Direction"), "zh->en");
  assert.equal(capturedPayload.max_tokens, 2048);
  assert.match(capturedPayload.messages[0].content, /into en/);
  assert.match(capturedPayload.messages[0].content, /FAITHFUL TONE & TERMINOLOGY/);
  assert.doesNotMatch(capturedPayload.messages[0].content, /into zh-CN/);
  const json = await res.json();
  assert.equal(json.choices[0].message.content, "Hello, world!");
  assert.equal(cleanTranslatedOutput("<thought>plan</thought>\nHello"), "Hello");
});

test("changing TOKEN_EPOCH issues a fresh one-time Bearer token without breaking custom domain binding", async () => {
  const state = createMemoryGatewayState();
  const envV1 = baseEnv({ GATEWAY_STATE: state });
  const firstHtml = await (await handleRequest(new Request("https://translate.example.com/"), envV1)).text();
  const tokenV1 = firstHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const v1Models = await handleRequest(
    new Request("https://translate.example.com/v1/models", { headers: bearerHeaders(tokenV1) }),
    envV1
  );
  assert.equal(v1Models.status, 200);

  const envV2 = baseEnv({ GATEWAY_STATE: state, TOKEN_EPOCH: "2" });
  const uninitializedV1 = await handleRequest(
    new Request("https://translate.example.com/v1/models", { headers: bearerHeaders(tokenV1) }),
    envV2
  );
  assert.equal(uninitializedV1.status, 503);

  const secondHtml = await (await handleRequest(new Request("https://translate.example.com/"), envV2)).text();
  const matchV2 = secondHtml.match(/(clippy_[a-f0-9]{48})/);
  assert.ok(matchV2, "expected fresh one-time token after changing TOKEN_EPOCH");
  const tokenV2 = matchV2[1];
  assert.notEqual(tokenV2, tokenV1);

  const staleV1 = await handleRequest(
    new Request("https://translate.example.com/v1/models", { headers: bearerHeaders(tokenV1) }),
    envV2
  );
  assert.equal(staleV1.status, 401);

  const v2Models = await handleRequest(
    new Request("https://translate.example.com/v1/models", { headers: bearerHeaders(tokenV2) }),
    envV2
  );
  assert.equal(v2Models.status, 200);
});

test("shared direction corpus matches Rust clippy-translate expectations", () => {
  const corpusUrl = new URL("../../../tests/fixtures/translate-direction-corpus.json", import.meta.url);
  const corpus = JSON.parse(readFileSync(corpusUrl, "utf8"));
  for (const item of corpus) {
    assert.equal(detectLanguage(item.text), item.expected_detected, `detected mismatch for ${item.name}`);
    assert.equal(
      resolveDirection({ text: item.text, priority: ["zh", "en"] }).target,
      item.zh_first_target,
      `zh_first mismatch for ${item.name}`
    );
    assert.equal(
      resolveDirection({ text: item.text, priority: ["en", "zh"] }).target,
      item.en_first_target,
      `en_first mismatch for ${item.name}`
    );
    assert.equal(
      resolveDirection({ text: item.text, source: "auto", target: "zh-CN", priority: ["zh-CN", "en"] }).target,
      item.zh_cn_explicit_target,
      `zh_cn_explicit mismatch for ${item.name}`
    );
  }
});

test("POST /v1/chat/completions validates messages/temperature, preserves literal closing source_text tags, and enforces MAX_INPUT_BYTES via streaming", async () => {
  let capturedPayload = null;
  let calls = 0;
  const cache = createMemoryCache();
  const env = baseEnv({
    MAX_INPUT_BYTES: "256",
    AI: {
      async run(_modelId, payload) {
        calls += 1;
        capturedPayload = payload;
        return { choices: [{ message: { content: "ok" } }] };
      },
    },
  });
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const token = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  // Literal </source_text> inside user text must not truncate remaining text
  assert.equal(
    unwrapSourceTextTag("<source_text>\nalpha </source_text> beta\n</source_text>"),
    "alpha </source_text> beta"
  );

  // Invalid message elements (including disallowed roles) must return 400
  for (const badMessages of [
    [null],
    [{ role: 123, content: "hi" }],
    [{ role: "tool", content: "hi" }],
    [{ role: "function", content: "hi" }],
    [{ role: "user", content: { bad: true } }],
  ]) {
    const res = await handleRequest(
      new Request("https://worker.test/v1/chat/completions", {
        method: "POST",
        headers: bearerHeaders(token, { "Content-Type": "application/json" }),
        body: JSON.stringify({ messages: badMessages }),
      }),
      env
    );
    assert.equal(res.status, 400);
    assert.equal((await res.json()).error.code, "invalid_messages");
  }

  // Oversized streamed body without Content-Length header must stop with 413
  const encoder = new TextEncoder();
  const oversizedStream = new ReadableStream({
    start(controller) {
      controller.enqueue(encoder.encode('{"messages":[{"role":"user","content":"'));
      controller.enqueue(encoder.encode("a".repeat(300)));
      controller.enqueue(encoder.encode('"}]}'));
      controller.close();
    },
  });
  const largeRes = await handleRequest(
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: bearerHeaders(token, { "Content-Type": "application/json" }),
      body: oversizedStream,
      duplex: "half",
    }),
    env
  );
  assert.equal(largeRes.status, 413);

  // Explicit temperature is passed through to AI payload and bypasses Edge Cache
  const makeTempReq = () =>
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: bearerHeaders(token, { "Content-Type": "application/json" }),
      body: JSON.stringify({
        temperature: 0.7,
        messages: [{ role: "user", content: "<source_text>\nHello\n</source_text>" }],
      }),
    });
  const t1 = await handleRequest(makeTempReq(), env, {}, { cache });
  const t2 = await handleRequest(makeTempReq(), env, {}, { cache });
  assert.equal(t1.status, 200);
  assert.equal(t2.status, 200);
  assert.equal(capturedPayload.temperature, 0.7);
  assert.equal(t2.headers.get("X-Clippy-Cache"), "MISS");
  assert.equal(calls, 2);
});

test("multimodal /v1/chat/completions preserves image_url, strips detail, handles >64KB, reroutes text-only model, and hashes images distinctly", async () => {
  const seenCalls = [];
  const cache = createMemoryCache();
  const env = baseEnv({
    AI: {
      async run(modelId, payload) {
        seenCalls.push({ modelId, payload });
        const imgUrl = payload.messages?.[1]?.content?.[1]?.image_url?.url ?? "";
        if (modelId === "@cf/google/gemma-4-26b-a4b-it" && imgUrl.includes("FAILPRIMARY")) {
          throw new Error("vision primary overloaded");
        }
        return {
          choices: [
            {
              message: {
                content: imgUrl.includes("SECONDIMAGE")
                  ? "\\int_0^1 x\\,dx = \\frac{1}{2}"
                  : "t_{\\mathrm{imu\\_query}}(y) = t_{\\mathrm{exp\\_start}}",
              },
            },
          ],
        };
      },
    },
  });
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const token = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  // 1) 多模态图片载荷超过 64KB 时也应放行，并剔除 Cloudflare 严格校验不接受的 detail 字段
  const bigBase64A = "FIRSTIMAGE" + "A".repeat(90_000);
  const firstRes = await handleRequest(
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: bearerHeaders(token, { "Content-Type": "application/json" }),
      body: JSON.stringify({
        model: "glm", // 文本专用模型：应自动改道至默认多模态模型 gemma4
        temperature: 0,
        messages: [
          { role: "system", content: "Transcribe ONLY valid LaTeX." },
          {
            role: "user",
            content: [
              { type: "text", text: "Transcribe formula." },
              {
                type: "image_url",
                image_url: { url: `data:image/png;base64,${bigBase64A}`, detail: "high" },
              },
            ],
          },
        ],
      }),
    }),
    env,
    {},
    { cache }
  );
  assert.equal(firstRes.status, 200);
  assert.equal(firstRes.headers.get("X-Clippy-Vision-Rerouted"), "1");
  const firstJson = await firstRes.json();
  assert.equal(firstJson.clippy_meta.vision_rerouted, true);
  assert.equal(firstJson.clippy_meta.multimodal, true);
  assert.equal(firstJson.choices[0].message.content, "t_{\\mathrm{imu\\_query}}(y) = t_{\\mathrm{exp\\_start}}");

  assert.equal(seenCalls[0].modelId, "@cf/google/gemma-4-26b-a4b-it");
  assert.equal(seenCalls[0].payload.messages[0].content, "Transcribe ONLY valid LaTeX.");
  const forwardedPart = seenCalls[0].payload.messages[1].content[1];
  assert.equal(forwardedPart.type, "image_url");
  assert.equal(forwardedPart.image_url.url, `data:image/png;base64,${bigBase64A}`);
  assert.equal("detail" in forwardedPart.image_url, false);

  // 2) 不同图片 + 完全相同提示词不得命中同一缓存
  const secondRes = await handleRequest(
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: bearerHeaders(token, { "Content-Type": "application/json" }),
      body: JSON.stringify({
        model: "gemma4",
        temperature: 0,
        messages: [
          { role: "system", content: "Transcribe ONLY valid LaTeX." },
          {
            role: "user",
            content: [
              { type: "text", text: "Transcribe formula." },
              { type: "image_url", image_url: { url: "data:image/png;base64,SECONDIMAGEBBBB" } },
            ],
          },
        ],
      }),
    }),
    env,
    {},
    { cache }
  );
  assert.equal(secondRes.status, 200);
  assert.equal(secondRes.headers.get("X-Clippy-Cache"), "MISS");
  const secondJson = await secondRes.json();
  assert.equal(secondJson.choices[0].message.content, "\\int_0^1 x\\,dx = \\frac{1}{2}");

  // 3) 主视觉模型异常时只能降级到支持视觉的 llama4-scout，不得降级到纯文本 glm
  const fbRes = await handleRequest(
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: bearerHeaders(token, { "Content-Type": "application/json" }),
      body: JSON.stringify({
        model: "gemma4",
        temperature: 0,
        messages: [
          { role: "system", content: "Transcribe ONLY valid LaTeX." },
          {
            role: "user",
            content: [
              { type: "text", text: "Transcribe formula." },
              { type: "image_url", image_url: { url: "data:image/png;base64,FAILPRIMARYIMAGE" } },
            ],
          },
        ],
      }),
    }),
    env,
    {},
    { cache }
  );
  assert.equal(fbRes.status, 200);
  assert.equal(fbRes.headers.get("X-Clippy-Fallback"), "1");
  assert.equal(seenCalls.at(-1).modelId, "@cf/meta/llama-4-scout-17b-16e-instruct");
});

test("security regressions: image_url allowlist, CORS allowlist, and 502 error sanitization", async () => {
  const env = baseEnv({ API_KEY: "sec-key" });

  // Disallowed image URLs (svg, https, invalid base64 chars) must be rejected with 400
  for (const badUrl of [
    "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
    "https://evil.example/tracker.png",
    "data:image/png;base64,INVALID_UNDERSCORE",
  ]) {
    const res = await handleRequest(
      new Request("https://worker.test/v1/chat/completions", {
        method: "POST",
        headers: bearerHeaders("sec-key", { "Content-Type": "application/json" }),
        body: JSON.stringify({
          messages: [
            {
              role: "user",
              content: [
                { type: "text", text: "Describe." },
                { type: "image_url", image_url: { url: badUrl } },
              ],
            },
          ],
        }),
      }),
      env
    );
    assert.equal(res.status, 400, `expected 400 for ${badUrl}`);
    assert.equal((await res.json()).error.code, "invalid_image_url");
  }

  // CORS omits Access-Control-Allow-Origin by default and allows only exact ALLOWED_ORIGIN match
  const defaultCorsRes = await handleRequest(
    new Request("https://worker.test/health", {
      headers: { Origin: "https://untrusted.example" },
    }),
    env
  );
  assert.equal(defaultCorsRes.headers.get("Access-Control-Allow-Origin"), null);

  const allowedEnv = baseEnv({ API_KEY: "sec-key", ALLOWED_ORIGIN: "https://app.example" });
  const deniedOriginRes = await handleRequest(
    new Request("https://worker.test/health", {
      headers: { Origin: "https://evil.example" },
    }),
    allowedEnv
  );
  assert.equal(deniedOriginRes.headers.get("Access-Control-Allow-Origin"), null);

  const allowedOriginRes = await handleRequest(
    new Request("https://worker.test/health", {
      headers: { Origin: "https://app.example" },
    }),
    allowedEnv
  );
  assert.equal(allowedOriginRes.headers.get("Access-Control-Allow-Origin"), "https://app.example");

  // 502 catch in index.js does not leak raw error.message or default to Access-Control-Allow-Origin: *
  const indexSource = readFileSync(new URL("../src/index.js", import.meta.url), "utf8");
  assert.ok(!indexSource.includes("error?.message"), "index.js 502 handler must not leak raw error.message");
  assert.ok(!indexSource.includes('"Access-Control-Allow-Origin": "*"'), "index.js must not default CORS to *");
  assert.ok(indexSource.includes('"X-Content-Type-Options": "nosniff"'));
  assert.ok(indexSource.includes('"Referrer-Policy": "no-referrer"'));

  const wranglerSource = readFileSync(new URL("../wrangler.jsonc", import.meta.url), "utf8");
  const wranglerConfig = JSON.parse(wranglerSource);
  assert.equal(wranglerConfig.observability?.enabled, false);
});
