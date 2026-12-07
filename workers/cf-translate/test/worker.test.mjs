import { strict as assert } from "node:assert";
import { test } from "node:test";
import { createGatewayStateHandler, handleRequest } from "../src/handler.js";
import { detectLanguage, parsePriorityList, resolveDirection } from "../src/language.js";
import { cleanTranslatedOutput, resolveModel } from "../src/models.js";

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
  const map = new Map();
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
    storage: map,
    idFromName(name) {
      return name;
    },
    get() {
      return {
        fetch(input, init) {
          const req = input instanceof Request ? input : new Request(input, init);
          return handler(req);
        },
      };
    },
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
  assert.equal(resolveModel("auto", env).id, "@cf/qwen/qwen3.8-27b");
  assert.equal(resolveModel("", env).id, "@cf/qwen/qwen3.8-27b");
  assert.equal(resolveModel("gpt-4o-mini", env).id, "@cf/qwen/qwen3.8-27b");
  assert.equal(resolveModel("fast", env).id, "@cf/meta/llama-3.1-8b-instruct-fp8-fast");
  assert.equal(resolveModel("sealion", env).id, "@cf/aisingapore/gemma-sea-lion-v4-27b-it");
  assert.equal(resolveModel("gemma", env).id, "@cf/aisingapore/gemma-sea-lion-v4-27b-it");
  assert.equal(resolveModel("llama70b", env).id, "@cf/meta/llama-3.3-70b-instruct-fp8-fast");
  assert.equal(resolveModel("gemma4", env).id, "@cf/google/gemma-4-26b-a4b-it");
  assert.equal(resolveModel("mistral", env).id, "@cf/mistralai/mistral-small-3.1-24b-instruct");
  assert.equal(resolveModel("m2m100", env).id, "@cf/meta/m2m100-1.2b");
  assert.equal(resolveModel("@cf/zai-org/glm-4.7-flash", env).id, "@cf/zai-org/glm-4.7-flash");
  assert.equal(resolveModel("not-a-cf-model", env), null);
});

test("zero-config GET / mints a one-time random /s/<token>/v1 URL and hides it on repeat visits", async () => {
  const env = baseEnv();
  const firstRes = await handleRequest(new Request("https://clippy.example.workers.dev/"), env);
  assert.equal(firstRes.status, 200);
  assert.equal(firstRes.headers.get("Cache-Control"), "no-store");
  const firstHtml = await firstRes.text();
  const match = firstHtml.match(/https:\/\/clippy\.example\.workers\.dev\/s\/(clippy_[a-f0-9]{48})\/v1/);
  assert.ok(match, "expected one-time random endpoint in initial setup HTML");
  const token = match[1];

  // 持久层只保存 SHA-256 哈希，不保存明文令牌。
  assert.notEqual(env.GATEWAY_STATE.storage.get("token_hash"), token);

  const secondRes = await handleRequest(new Request("https://clippy.example.workers.dev/"), env);
  assert.equal(secondRes.status, 200);
  const secondHtml = await secondRes.text();
  assert.ok(!secondHtml.includes(token), "token must not be exposed on subsequent GET / visits");
});

test("random path URL /s/<token>/v1 works without Authorization header and rejects wrong tokens", async () => {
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

  const badPathRes = await handleRequest(new Request("https://worker.test/s/clippy_wrongtoken123456/v1/models"), env);
  assert.equal(badPathRes.status, 401);

  const modelsRes = await handleRequest(new Request(`https://worker.test/s/${token}/v1/models`), env);
  assert.equal(modelsRes.status, 200);

  // 直接用随机路径 URL 即可调通不同模型，无需 Bearer API Key。
  for (const model of ["qwen", "fast", "gemma4", "@cf/meta/llama-3.3-70b-instruct-fp8-fast"]) {
    const res = await handleRequest(
      new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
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

test("POST /s/<token>/rotate issues a new random endpoint and invalidates the old one", async () => {
  const env = baseEnv();
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const oldToken = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const rotateRes = await handleRequest(
    new Request(`https://worker.test/s/${oldToken}/rotate`, { method: "POST" }),
    env
  );
  assert.equal(rotateRes.status, 200);
  const rotated = await rotateRes.json();
  assert.match(rotated.endpoint, /^https:\/\/worker\.test\/s\/clippy_[a-f0-9]{48}\/v1$/);
  assert.ok(!rotated.endpoint.includes(oldToken));

  const oldUse = await handleRequest(new Request(`https://worker.test/s/${oldToken}/v1/models`), env);
  assert.equal(oldUse.status, 401);

  const newUse = await handleRequest(new Request(`${rotated.endpoint}/models`), env);
  assert.equal(newUse.status, 200);
});

test("optional API_KEY override still works via Bearer auth without GATEWAY_STATE initialization", async () => {
  const env = baseEnv({ API_KEY: "primary-secret,secondary-secret" });
  const badKeyRes = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: { Authorization: "Bearer wrong-key" },
    }),
    env
  );
  assert.equal(badKeyRes.status, 401);

  const okSecondaryRes = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: { Authorization: "Bearer secondary-secret" },
    }),
    env
  );
  assert.equal(okSecondaryRes.status, 200);
});

test("Qwen3 <think> tags are stripped and /v1/chat/completions stays OpenAI-compatible", async () => {
  const seenCalls = [];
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

  const res = await handleRequest(
    new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        model: "auto",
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
    }),
    env,
    {},
    { cache: createMemoryCache() }
  );

  assert.equal(res.status, 200);
  const payload = await res.json();
  assert.equal(seenCalls[0].modelId, "@cf/qwen/qwen3.8-27b");
  assert.deepEqual(seenCalls[0].payload.chat_template_kwargs, { enable_thinking: false });
  assert.equal(payload.choices[0].message.content, "你好，`Clippy` 世界！");
  assert.equal(cleanTranslatedOutput("<think>truncated thinking without close"), "");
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
    new Request(`https://worker.test/s/${token}/v1/translate`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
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

test("cache hits avoid duplicate AI calls and primary failure defaults to fallback model fast", async () => {
  let calls = 0;
  const cache = createMemoryCache();
  const env = baseEnv({
    AI: {
      async run(modelId) {
        calls += 1;
        if (modelId === "@cf/qwen/qwen3.8-27b") {
          throw new Error("primary overloaded");
        }
        return { response: "备用译文" };
      },
    },
  });
  const initHtml = await (await handleRequest(new Request("https://worker.test/"), env)).text();
  const token = initHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const makeReq = () =>
    new Request(`https://worker.test/s/${token}/v1/translate`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ text: "Hello fallback test", model: "qwen", priority: "zh-CN,en" }),
    });

  const first = await handleRequest(makeReq(), env, {}, { cache });
  assert.equal(first.status, 200);
  assert.equal(first.headers.get("X-Clippy-Fallback"), "1");
  assert.equal(first.headers.get("X-Clippy-Cache"), "MISS");
  assert.equal(calls, 2);

  const second = await handleRequest(makeReq(), env, {}, { cache });
  assert.equal(second.status, 200);
  assert.equal(second.headers.get("X-Clippy-Cache"), "HIT");
  assert.equal(calls, 2);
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
    new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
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
  assert.doesNotMatch(capturedPayload.messages[0].content, /into zh-CN/);
  const json = await res.json();
  assert.equal(json.choices[0].message.content, "Hello, world!");
  assert.equal(cleanTranslatedOutput("<thought>plan</thought>\nHello"), "Hello");
});
