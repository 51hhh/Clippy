import { strict as assert } from "node:assert";
import { test } from "node:test";
import { handleRequest } from "../src/index.js";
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

function baseEnv(overrides = {}) {
  return {
    API_KEY: "primary-secret,secondary-secret",
    DEFAULT_MODEL: "qwen",
    FALLBACK_MODEL: "fast",
    LANGUAGE_PRIORITY: "zh-CN,en",
    ALLOW_ANY_CF_MODEL: "false",
    CACHE_TTL_SECONDS: "86400",
    MAX_INPUT_BYTES: "65536",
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

  // 优先级为 中文, 英文：英文->中文，中文->英文，日文->中文
  const zhFirst = ["zh-CN", "en"];
  assert.equal(resolveDirection({ text: "Hello world", priority: zhFirst }).target, "zh-CN");
  assert.equal(resolveDirection({ text: "你好，世界", priority: zhFirst }).target, "en");
  assert.equal(resolveDirection({ text: "日本語のテスト", priority: zhFirst }).target, "zh-CN");
  // 若客户端误传入 target=zh-CN 且原文就是中文，自动切换到次优先级 en
  assert.equal(
    resolveDirection({ text: "你好，世界", source: "auto", target: "zh-CN", priority: zhFirst }).target,
    "en"
  );

  // 优先级为 英文, 中文：中文->英文，英文->中文，法文->英文
  const enFirst = "en,zh-CN";
  assert.equal(resolveDirection({ text: "你好，世界", priority: enFirst }).target, "en");
  assert.equal(resolveDirection({ text: "Hello world", priority: enFirst }).target, "zh-CN");
  assert.equal(resolveDirection({ text: "Bonjour le monde", priority: enFirst }).target, "en");
});

test("model resolution enforces whitelist unless ALLOW_ANY_CF_MODEL=true", () => {
  const env = baseEnv();
  assert.equal(resolveModel("auto", env).id, "@cf/qwen/qwen3-30b-a3b-fp8");
  assert.equal(resolveModel("", env).id, "@cf/qwen/qwen3-30b-a3b-fp8");
  assert.equal(resolveModel("fast", env).id, "@cf/meta/llama-3.1-8b-instruct-fp8-fast");
  assert.equal(resolveModel("gemma", env).id, "@cf/google/gemma-3-12b-it");
  assert.equal(resolveModel("m2m100", env).id, "@cf/meta/m2m100-1.2b");
  assert.equal(resolveModel("@cf/meta/m2m100-1.2b", env).id, "@cf/meta/m2m100-1.2b");
  assert.equal(resolveModel("@cf/some/expensive-unlisted", env), null);
  assert.equal(
    resolveModel("@cf/some/custom-model", baseEnv({ ALLOW_ANY_CF_MODEL: "true" })).id,
    "@cf/some/custom-model"
  );
});

test("auth fails closed without API_KEY and supports multiple comma-separated keys", async () => {
  const missingKeyRes = await handleRequest(
    new Request("https://worker.test/v1/models"),
    baseEnv({ API_KEY: "" })
  );
  assert.equal(missingKeyRes.status, 503);

  const badKeyRes = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: { Authorization: "Bearer wrong-key" },
    }),
    baseEnv()
  );
  assert.equal(badKeyRes.status, 401);

  const okSecondaryRes = await handleRequest(
    new Request("https://worker.test/v1/models", {
      headers: { Authorization: "Bearer secondary-secret" },
    }),
    baseEnv()
  );
  assert.equal(okSecondaryRes.status, 200);
  const body = await okSecondaryRes.json();
  assert.ok(body.data.some((m) => m.alias === "qwen"));
});

test("GET / setup page displays /v1 endpoint without leaking API_KEY secrets", async () => {
  const res = await handleRequest(
    new Request("https://clippy.example.workers.dev/"),
    baseEnv({ API_KEY: "super-secret-do-not-leak" })
  );
  assert.equal(res.status, 200);
  const html = await res.text();
  assert.match(html, /https:\/\/clippy\.example\.workers\.dev\/v1/);
  assert.doesNotMatch(html, /super-secret-do-not-leak/);
});

test("Qwen3 <think> tags are stripped and /v1/chat/completions stays OpenAI-compatible", async () => {
  const seenCalls = [];
  const env = baseEnv({
    AI: {
      async run(modelId, payload) {
        seenCalls.push({ modelId, payload });
        return {
          choices: [
            {
              message: {
                content: "<think>internal reasoning</think>\n你好，`Clippy` 世界！",
              },
            },
          ],
        };
      },
    },
  });

  const res = await handleRequest(
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: {
        Authorization: "Bearer primary-secret",
        "Content-Type": "application/json",
      },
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
  assert.equal(seenCalls[0].modelId, "@cf/qwen/qwen3-30b-a3b-fp8");
  assert.match(seenCalls[0].payload.messages[0].content, /\/no_think/);
  assert.equal(payload.choices[0].message.content, "你好，`Clippy` 世界！");
  assert.equal(cleanTranslatedOutput("<think>truncated thinking without close"), "");
});

test("m2m100 adapter extracts text and languages from OpenAI messages", async () => {
  let captured = null;
  const env = baseEnv({
    AI: {
      async run(modelId, payload) {
        captured = { modelId, payload };
        return { translated_text: "Hello world" };
      },
    },
  });

  const res = await handleRequest(
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: {
        Authorization: "Bearer primary-secret",
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        model: "m2m100",
        priority: "en,zh-CN",
        messages: [{ role: "user", content: "你好，世界" }],
      }),
    }),
    env,
    {},
    { cache: createMemoryCache() }
  );

  assert.equal(res.status, 200);
  assert.deepEqual(captured, {
    modelId: "@cf/meta/m2m100-1.2b",
    payload: { text: "你好，世界", source_lang: "zh", target_lang: "en" },
  });
  const json = await res.json();
  assert.equal(json.choices[0].message.content, "Hello world");
});

test("cache hits avoid duplicate AI calls and primary failure falls back to secondary model", async () => {
  let calls = 0;
  const cache = createMemoryCache();
  const env = baseEnv({
    AI: {
      async run(modelId) {
        calls += 1;
        if (modelId === "@cf/qwen/qwen3-30b-a3b-fp8") {
          throw new Error("primary overloaded");
        }
        return { response: "备用译文" };
      },
    },
  });

  const makeReq = () =>
    new Request("https://worker.test/v1/translate", {
      method: "POST",
      headers: {
        Authorization: "Bearer primary-secret",
        "Content-Type": "application/json",
      },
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

test("POST /v1/translate works with m2m100 without ReferenceError", async () => {
  let captured = null;
  const env = baseEnv({
    AI: {
      async run(modelId, payload) {
        captured = { modelId, payload };
        return { translated_text: "你好世界" };
      },
    },
  });

  const res = await handleRequest(
    new Request("https://worker.test/v1/translate", {
      method: "POST",
      headers: {
        Authorization: "Bearer primary-secret",
        "Content-Type": "application/json",
      },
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

  const res = await handleRequest(
    new Request("https://worker.test/v1/chat/completions", {
      method: "POST",
      headers: {
        Authorization: "Bearer primary-secret",
        "Content-Type": "application/json",
      },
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
