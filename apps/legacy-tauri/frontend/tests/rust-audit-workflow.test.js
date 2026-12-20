// @vitest-environment node
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const repository = resolve(process.cwd(), "../../..");
const workflow = readFileSync(resolve(repository, ".github/workflows/build.yml"), "utf8")
  .replace(/\r\n/g, "\n");

describe("Rust 依赖审计使用进程退出码作为门禁", () => {
  it("固定 cargo-audit 官方二进制与摘要且不依赖 GitHub Checks API", () => {
    expect(workflow).toContain('release="cargo-audit-x86_64-unknown-linux-musl-v0.22.2"');
    expect(workflow).toContain(
      "https://github.com/rustsec/rustsec/releases/download/cargo-audit/v0.22.2/$release.tgz",
    );
    expect(workflow).toContain(
      "7fb9497f8594b389e5fce5ef9b92db08432996895b2e0c5a0167a69ed445c428",
    );
    expect(workflow).toContain("target/cargo-audit/bin/cargo-audit audit");
    expect(workflow).toContain(
      "target/cargo-audit/bin/cargo-audit audit --no-fetch --file apps/ocr-worker/Cargo.lock",
    );
    expect(workflow).toContain(
      "target/cargo-audit/bin/cargo-audit audit --no-fetch --file apps/translate-worker/Cargo.lock",
    );
    expect(workflow).toContain(
      "target/cargo-audit/bin/cargo-audit audit --no-fetch --file apps/legacy-tauri/native/vendor/xcap/Cargo.lock",
    );
    expect(workflow).not.toContain("rustsec/audit-check@");
    expect(workflow).not.toContain("checks: write");
  });
});
