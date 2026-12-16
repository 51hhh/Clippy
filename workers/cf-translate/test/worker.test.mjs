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
  assert.equal(resolveModel("@cf/openai/gpt-oss-20b", env).id, "@cf/openai/gpt-oss-20b");
  assert.equal(resolveModel("not-a-cf-model", env), null);
  assert.deepEqual(
    MODEL_CATALOG.map((m) => m.alias),
    ["gemma4", "glm", "sealion", "qwen", "gemma4-deep", "mistral"]
  );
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
  const modelsJson = await modelsRes.json();
  assert.equal(modelsJson.data.length, 6);
  assert.equal(modelsJson.data[0].alias, "gemma4");
  assert.equal(modelsJson.data[0].badge, "Recommended");
  assert.equal(modelsJson.data[0].daily_free_quota, "~3,000");

  // 直接用随机路径 URL 即可调通不同模型，无需 Bearer API Key。
  for (const model of ["gemma4", "glm", "qwen", "@cf/meta/llama-3.3-70b-instruct-fp8-fast"]) {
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
    new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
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

test("cache hits avoid duplicate AI calls and primary failure defaults to fallback model glm", async () => {
  let calls = 0;
  let seenFallbackModel = null;
  const cache = createMemoryCache();
  const env = baseEnv({
    AI: {
      async run(modelId) {
        calls += 1;
        if (modelId === "@cf/google/gemma-4-26b-a4b-it") {
          throw new Error("primary overloaded");
        }
        seenFallbackModel = modelId;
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
      body: JSON.stringify({ text: "Hello fallback test", model: "gemma4", priority: "zh-CN,en" }),
    });

  const first = await handleRequest(makeReq(), env, {}, { cache });
  assert.equal(first.status, 200);
  assert.equal(first.headers.get("X-Clippy-Fallback"), "1");
  assert.equal(seenFallbackModel, "@cf/zai-org/glm-4.7-flash");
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
  assert.match(capturedPayload.messages[0].content, /FAITHFUL TONE & TERMINOLOGY/);
  assert.doesNotMatch(capturedPayload.messages[0].content, /into zh-CN/);
  const json = await res.json();
  assert.equal(json.choices[0].message.content, "Hello, world!");
  assert.equal(cleanTranslatedOutput("<thought>plan</thought>\nHello"), "Hello");
});

test("changing TOKEN_EPOCH issues a fresh one-time URL without breaking custom domain binding", async () => {
  const state = createMemoryGatewayState();
  const envV1 = baseEnv({ GATEWAY_STATE: state });
  const firstHtml = await (await handleRequest(new Request("https://translate.example.com/"), envV1)).text();
  const tokenV1 = firstHtml.match(/(clippy_[a-f0-9]{48})/)[1];

  const v1Models = await handleRequest(new Request(`https://translate.example.com/s/${tokenV1}/v1/models`), envV1);
  assert.equal(v1Models.status, 200);

  const envV2 = baseEnv({ GATEWAY_STATE: state, TOKEN_EPOCH: "2" });
  const uninitializedV1 = await handleRequest(
    new Request(`https://translate.example.com/s/${tokenV1}/v1/models`),
    envV2
  );
  assert.equal(uninitializedV1.status, 503);

  const secondHtml = await (await handleRequest(new Request("https://translate.example.com/"), envV2)).text();
  const matchV2 = secondHtml.match(/(clippy_[a-f0-9]{48})/);
  assert.ok(matchV2, "expected fresh one-time token after changing TOKEN_EPOCH");
  const tokenV2 = matchV2[1];
  assert.notEqual(tokenV2, tokenV1);

  const staleV1 = await handleRequest(new Request(`https://translate.example.com/s/${tokenV1}/v1/models`), envV2);
  assert.equal(staleV1.status, 401);

  const v2Models = await handleRequest(new Request(`https://translate.example.com/s/${tokenV2}/v1/models`), envV2);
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

  // Invalid message elements must return 400
  for (const badMessages of [[null], [{ role: 123, content: "hi" }], [{ role: "user", content: { bad: true } }]]) {
    const res = await handleRequest(
      new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ messages: badMessages }),
      }),
      env
    );
    assert.equal(res.status, 400);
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
    new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: oversizedStream,
      duplex: "half",
    }),
    env
  );
  assert.equal(largeRes.status, 413);

  // Explicit temperature is passed through to AI payload and bypasses Edge Cache
  const makeTempReq = () =>
    new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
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
        if (modelId === "@cf/google/gemma-4-26b-a4b-it" && imgUrl.includes("FAIL_PRIMARY")) {
          throw new Error("vision primary overloaded");
        }
        return {
          choices: [
            {
              message: {
                content: imgUrl.includes("SECOND_IMAGE")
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
  const bigBase64A = "FIRST_IMAGE_" + "A".repeat(90_000);
  const firstRes = await handleRequest(
    new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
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
    new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        model: "gemma4",
        temperature: 0,
        messages: [
          { role: "system", content: "Transcribe ONLY valid LaTeX." },
          {
            role: "user",
            content: [
              { type: "text", text: "Transcribe formula." },
              { type: "image_url", image_url: { url: "data:image/png;base64,SECOND_IMAGE_BBBB" } },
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
    new Request(`https://worker.test/s/${token}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        model: "gemma4",
        temperature: 0,
        messages: [
          { role: "system", content: "Transcribe ONLY valid LaTeX." },
          {
            role: "user",
            content: [
              { type: "text", text: "Transcribe formula." },
              { type: "image_url", image_url: { url: "data:image/png;base64,FAIL_PRIMARY_IMAGE" } },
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
