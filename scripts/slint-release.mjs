#!/usr/bin/env node

import { copyFileSync, createReadStream, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { artifactName, selectUpdaterPlatforms, SLINT_UPDATER_PLATFORMS } from "./generate-updater-manifest.mjs";
import { resolveReleaseBackend, parseReleaseTag } from "./resolve-release-backend.mjs";
import { CRT_FILES } from "./verify-windows-qa-runtime.mjs";

const repository = new URL("../", import.meta.url);
const packagerTemplate = "apps/slint/Packager.toml";
const qaPackagerTemplate = "apps/slint/Packager.qa.toml";
const defaultWindowsCrtConfig = "target/packager/slint-ocr-crt/tauri.windows.qa-runtime.conf.json";
const bundle = "target/packager/slint-release";
const assets = "target/packager/slint-release-assets";

const platforms = {
  "linux-x64": {
    formats: ["deb", "AppImage"], updaters: ["linux-x86_64", "slint-linux-x86_64-deb"], identifier: "com.clippy.app",
    minimumSystemVersion: "Ubuntu 22.04", platform: "linux", recordingPlayback: "pulseaudio", renderer: "skia-software",
  },
  "windows-x64": {
    formats: ["exe", "msi"], updaters: ["windows-x86_64", "slint-windows-x86_64-msi"], identifier: "com.clippy.app",
    minimumSystemVersion: "Windows 10", platform: "windows", recordingPlayback: "wasapi", renderer: "femtovg",
  },
  "macos-aarch64": {
    formats: ["dmg", "app.tar.gz"], updaters: ["darwin-aarch64"], identifier: "com.clippy.desktop",
    minimumSystemVersion: "11.0", platform: "macos", recordingPlayback: "coreaudio", renderer: "femtovg",
  },
  "macos-x64": {
    formats: ["dmg", "app.tar.gz"], updaters: ["darwin-x86_64"], identifier: "com.clippy.desktop",
    minimumSystemVersion: "11.0", platform: "macos", recordingPlayback: "coreaudio", renderer: "femtovg",
  },
};

function absolute(path) {
  return fileURLToPath(new URL(path, repository));
}

function read(path) {
  return readFileSync(absolute(path), "utf8").replace(/\r\n?/g, "\n");
}

function packageInfo(tag, platform, sha, signing) {
  const release = checkVersions(tag);
  const profile = platforms[platform];
  if (!profile || !/^[0-9a-f]{40}$/.test(sha ?? "") || !/^[a-z-]+$/.test(signing ?? "")) {
    throw new Error("Expected platform, release SHA and signing mode");
  }
  const ocr = JSON.parse(read("target/packager/slint-ocr/OCR-BUNDLE.json"));
  if (ocr.platform !== platform) throw new Error("Offline OCR bundle does not match the release platform");
  return {
    commit: sha, version: release.version, platform, signing,
    backend: release.backend, framework: release.framework, framework_version: release.frameworkVersion,
    tauri: "not included", renderer: profile.renderer, identity: profile.identifier,
    recording_playback: profile.recordingPlayback,
    minimum_system_version: profile.minimumSystemVersion, installer_versions: installVersions(tag),
    ocr_runtime: ocr.runtime,
  };
}

export function installVersions(tag) {
  const { core, prerelease, build } = parseReleaseTag(tag);
  const [major, minor, patch] = core;
  const base = core.join(".");
  let rank = 99n;
  if (prerelease) {
    const match = /^(alpha|beta|rc)\.([1-9]\d?)$/.exec(prerelease);
    if (!match) throw new Error("Slint installers require a prerelease such as alpha.1, beta.1 or rc.1");
    const sequence = BigInt(match[2]);
    const [start, limit] = { alpha: [0n, 29n], beta: [29n, 30n], rc: [59n, 39n] }[match[1]];
    if (sequence > limit) throw new Error("Slint installer prerelease sequence is out of range");
    rank = start + sequence;
  }
  const nativePatch = patch * 100n + rank;
  if (major > 255n || minor > 255n || nativePatch > 65535n) {
    throw new Error("Slint installer version exceeds Windows numeric limits");
  }
  return {
    deb: `${base}${prerelease ? `~${prerelease}` : ""}${build ? `+${build}` : ""}`,
    windows: `${major}.${minor}.${nativePatch}`,
    macosShort: base,
    macosBuild: `${major}.${minor}.${nativePatch}`,
  };
}

export function checkVersions(tag) {
  const release = resolveReleaseBackend(tag);
  if (release.backend !== "slint") throw new Error("Expected a Slint tag");
  const crateManifests = readdirSync(absolute("crates"), { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => `crates/${entry.name}/Cargo.toml`)
    .sort();
  const manifests = [
    "apps/slint/Cargo.toml",
    packagerTemplate,
    qaPackagerTemplate,
    "apps/ocr-worker/Cargo.toml",
    "apps/translate-worker/Cargo.toml",
    ...crateManifests,
  ];
  for (const manifestPath of manifests) {
    const version = /^version = "([^"]+)"$/m.exec(read(manifestPath))?.[1];
    if (version !== release.version) {
      throw new Error(`${manifestPath} version ${version ?? "(missing)"} does not match tag ${tag}`);
    }
  }
  installVersions(tag);
  return release;
}

function resolveTemplatePaths(templatePath, template) {
  return template.replace(/"((?:\.\.?\/|third-party-licenses\/)[^"]+|Info\.macos\.plist)"/g, (_, relative) => {
    const path = resolve(dirname(absolute(templatePath)), relative).replaceAll("\\", "/");
    return JSON.stringify(path);
  });
}

export function appendWindowsCrtResources(template, crtConfigPath) {
  const configuration = JSON.parse(readFileSync(crtConfigPath, "utf8"));
  const resources = configuration?.bundle?.resources;
  if (!resources || Array.isArray(resources) || typeof resources !== "object") {
    throw new Error("Windows CRT resource config is missing bundle.resources");
  }
  const seenDlls = new Set();
  let sawManifest = false;
  const entries = [];
  for (const [sourcePath, destination] of Object.entries(resources)) {
    const target = String(destination);
    const normalizedTarget = target.toLowerCase();
    if (!sourcePath || typeof sourcePath !== "string") {
      throw new Error("Windows CRT resource source path is invalid");
    }
    if (target === "licenses/windows-qa-vc-runtime.json") {
      if (sawManifest) throw new Error("Duplicate Windows CRT manifest resource");
      sawManifest = true;
    } else if (!target.includes("/") && !target.includes("\\") && CRT_FILES.has(normalizedTarget)) {
      if (seenDlls.has(normalizedTarget)) {
        throw new Error(`Duplicate Windows CRT DLL resource: ${target}`);
      }
      seenDlls.add(normalizedTarget);
    } else {
      throw new Error(`Unexpected Windows CRT resource target: ${target}`);
    }
    entries.push(`  { src = ${JSON.stringify(sourcePath.replaceAll("\\", "/"))}, target = ${JSON.stringify(target)} },`);
  }
  for (const required of ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"]) {
    if (!seenDlls.has(required)) throw new Error(`Missing core Windows CRT resource: ${required}`);
  }
  if (!sawManifest) throw new Error("Missing Windows CRT provenance manifest resource");
  if (!template.includes("resources = [")) {
    throw new Error("Packager template is missing resources array");
  }
  return template.replace("resources = [", `resources = [\n${entries.join("\n")}`);
}

function prepareQaWindows(crtConfigPath) {
  const configPath = crtConfigPath ? resolve(crtConfigPath) : absolute(defaultWindowsCrtConfig);
  mkdirSync(absolute("target/packager"), { recursive: true });
  let template = resolveTemplatePaths(qaPackagerTemplate, read(qaPackagerTemplate));
  template = appendWindowsCrtResources(template, configPath);
  writeFileSync(absolute("target/packager/Packager.slint-qa.toml"), template);
}

function prepare(tag, platform, sha, signing) {
  const info = packageInfo(tag, platform, sha, signing);
  const profile = platforms[platform];
  const versions = info.installer_versions;
  const suffix = profile.platform === "windows" ? ".exe" : "";
  const binaries = absolute("target/packager/slint-binaries");
  mkdirSync(binaries, { recursive: true });
  copyFileSync(absolute(`target/release/clippy-slint${suffix}`), join(binaries, `clippy-app${suffix}`));

  const config = absolute("target/packager/Packager.slint-release.toml");
  const metadata = absolute("target/packager/BUILD-INFO.json");
  writeFileSync(metadata, `${JSON.stringify(info, null, 2)}\n`);
  let template = read(packagerTemplate);
  const version = profile.platform === "macos" ? versions.macosShort
    : profile.platform === "windows" ? versions.windows : versions.deb;
  template = resolveTemplatePaths(
    packagerTemplate,
    template.replace(/^version = ".*"$/m, `version = "${version}"`)
      .replace(/^identifier = ".*"$/m, `identifier = "${profile.identifier}"`),
  ).replace("resources = [", `resources = [\n  { src = ${JSON.stringify(metadata.replaceAll("\\", "/"))}, target = "BUILD-INFO.json" },`);
  if (profile.platform === "macos") {
    const plist = read("apps/slint/Info.macos.plist").replace("</dict>", `  <key>CFBundleVersion</key>
  <string>${versions.macosBuild}</string>
</dict>`);
    writeFileSync(absolute("target/packager/slint-release-info.plist"), plist);
  }
  if (profile.platform === "windows") {
    const crtConfig = process.env.SLINT_WINDOWS_CRT_CONFIG
      ? resolve(process.env.SLINT_WINDOWS_CRT_CONFIG)
      : absolute(defaultWindowsCrtConfig);
    template = appendWindowsCrtResources(template, crtConfig);
    const thumbprint = process.env.WINDOWS_CERTIFICATE_THUMBPRINT;
    if (!/^[A-F0-9]{40}$/.test(thumbprint ?? "")) throw new Error("Windows signing certificate is missing");
    template += `\ncertificate-thumbprint = "${thumbprint}"\ndigest-algorithm = "sha256"\ntimestamp-url = "http://timestamp.digicert.com"\ntsp = true\n`;
  }
  writeFileSync(config, template);
}

export function updaterAssetNames(platform, version) {
  return selectUpdaterPlatforms(platforms[platform].updaters).map((spec) => artifactName(spec, version));
}

function releaseAssetName(platform, version, extension) {
  return updaterAssetNames(platform, version).find((name) => name.endsWith(`.${extension}`))
    ?? `Clippy_${version}_${platform}.${extension}`;
}

async function assetDigest(path) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest("hex");
}

async function collect(tag, platform, sha, signing) {
  const info = packageInfo(tag, platform, sha, signing);
  const profile = platforms[platform];
  const bundledInfo = JSON.parse(read("target/packager/BUILD-INFO.json"));
  if (JSON.stringify(bundledInfo) !== JSON.stringify(info)) throw new Error("Bundle provenance does not match the release request");
  const directory = absolute(assets);
  const entries = readdirSync(absolute(bundle), { withFileTypes: true });
  mkdirSync(directory, { recursive: true });
  const packages = [];
  for (const extension of profile.formats) {
    const matches = entries.filter((entry) => entry.isFile() && entry.name.endsWith(`.${extension}`));
    if (matches.length !== 1) throw new Error(`Expected one ${extension} installer, found ${matches.length}`);
    const name = releaseAssetName(platform, info.version, extension);
    const path = join(directory, name);
    copyFileSync(join(absolute(bundle), matches[0].name), path);
    packages.push({ name, sha256: await assetDigest(path) });
  }
  writeFileSync(join(directory, `BUILD-INFO-${platform}.json`), `${JSON.stringify({ ...info, packages }, null, 2)}\n`);
}

export async function verifyReleaseAssets(directory, version, sha) {
  if (!/^[0-9a-f]{40}$/.test(sha ?? "")) throw new Error("Expected the release commit SHA");
  const expectedFiles = new Set(["latest.json"]);
  for (const [platform, profile] of Object.entries(platforms)) {
    const infoName = `BUILD-INFO-${platform}.json`;
    expectedFiles.add(infoName);
    const info = JSON.parse(readFileSync(join(directory, infoName), "utf8"));
    if (info.commit !== sha || info.version !== version || info.backend !== "slint"
        || info.platform !== platform || info.identity !== profile.identifier
        || info.recording_playback !== profile.recordingPlayback || info.renderer !== profile.renderer) {
      throw new Error(`Installer provenance mismatch for ${platform}`);
    }
    if (info.packages.length !== profile.formats.length) {
      throw new Error(`Unexpected installer inventory for ${platform}`);
    }
    for (const extension of profile.formats) {
      const name = releaseAssetName(platform, version, extension);
      expectedFiles.add(name);
      const declared = info.packages.find((asset) => asset.name === name);
      if (!declared || declared.sha256 !== await assetDigest(join(directory, name))) {
        throw new Error(`Installer digest mismatch for ${name}`);
      }
    }
    for (const updaterAsset of updaterAssetNames(platform, version)) {
      expectedFiles.add(`${updaterAsset}.sig`);
    }
  }
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (entry.name.startsWith(".verify-updater-")) continue;
    if (!entry.isFile() || !expectedFiles.has(entry.name)) {
      throw new Error(`Unexpected release asset in staging directory: ${entry.name}`);
    }
  }
}

function decodeSigningEnvelope(contents, name) {
  const encoded = contents.trim();
  const decoded = Buffer.from(encoded, "base64");
  if (!decoded.length || decoded.toString("base64") !== encoded) {
    throw new Error(`Invalid base64 signing envelope for ${name}`);
  }
  return decoded;
}

export function decodeInstallerSignature(contents, name) {
  const decoded = decodeSigningEnvelope(contents, name);
  const comment = decoded.toString("utf8").split(/\r?\n/)[2];
  if (comment?.match(/^trusted comment: timestamp:[0-9]+\tfile:(.+)$/)?.[1] !== name) {
    throw new Error(`Signature names a different installer than ${name}`);
  }
  return decoded;
}

async function verifyDraft(tag, sha, directory) {
  const { version } = checkVersions(tag);
  await verifyReleaseAssets(directory, version, sha);
  const legacy = JSON.parse(read("apps/legacy-tauri/native/tauri.conf.json"));
  const temporary = mkdtempSync(join(directory, ".verify-updater-"));
  try {
    const publicKey = join(temporary, "legacy.pub");
    writeFileSync(publicKey, decodeSigningEnvelope(legacy.plugins.updater.pubkey, "legacy public key"));
    for (const spec of SLINT_UPDATER_PLATFORMS) {
      const name = artifactName(spec, version);
      const installer = join(directory, name);
      const signature = join(temporary, "installer.minisig");
      const encoded = readFileSync(`${installer}.sig`, "utf8");
      writeFileSync(signature, decodeInstallerSignature(encoded, name));
      execFileSync("minisign", ["-Vm", installer, "-p", publicKey, "-x", signature]);
      console.log(`Verified updater signature for ${name}`);
    }
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [action, tag, ...args] = process.argv.slice(2);
  if (action === "check") checkVersions(tag);
  else if (action === "prepare") prepare(tag, ...args);
  else if (action === "prepare-qa-windows") prepareQaWindows(tag);
  else if (action === "collect") await collect(tag, ...args);
  else if (action === "updater-names") console.log(updaterAssetNames(args[0], checkVersions(tag).version).join("\n"));
  else if (action === "updater-platforms") console.log(SLINT_UPDATER_PLATFORMS.map((spec) => spec.key).join(","));
  else if (action === "verify-draft") await verifyDraft(tag, ...args);
  else throw new Error("Use check, prepare, prepare-qa-windows, collect, updater-names, updater-platforms or verify-draft");
}
