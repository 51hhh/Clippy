import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { CRT_FILES, inspectPe, verifyLocalRuntimeClosure } from "./verify-windows-qa-runtime.mjs";

const bundle = process.argv[2];
const libraries = new Map();
for (const entry of readdirSync(bundle)) {
  const lower = entry.toLowerCase();
  if (!lower.endsWith(".dll")) continue;
  if (!CRT_FILES.has(lower)) throw new Error(`Unexpected translate DLL: ${entry}`);
  libraries.set(lower, inspectPe(readFileSync(join(bundle, entry))));
}
const worker = inspectPe(readFileSync(join(bundle, "clippy-translate-worker.exe")));
console.log(verifyLocalRuntimeClosure(worker, libraries).join(", "));
