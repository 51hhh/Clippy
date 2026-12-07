import { DurableObject } from "cloudflare:workers";
import { createGatewayStateHandler, handleRequest } from "./handler.js";

/**
 * 免费方案 SQLite Durable Object：首次访问自动生成并持久化随机接入令牌哈希。
 */
export class GatewayState extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.handleState = createGatewayStateHandler(ctx.storage);
  }

  fetch(request) {
    return this.handleState(request);
  }
}

export { handleRequest };

export default {
  fetch(request, env, ctx) {
    return handleRequest(request, env, ctx).catch((error) =>
      new Response(
        JSON.stringify({
          error: {
            message: error?.message || "Upstream Workers AI invocation failed.",
            code: "upstream_error",
          },
        }),
        {
          status: 502,
          headers: {
            "Content-Type": "application/json; charset=utf-8",
            "Access-Control-Allow-Origin": "*",
          },
        }
      )
    );
  },
};
