import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { buildQaBuildInfo, parseArguments } from "./qa-build-info.mjs";
import { formatGitHubOutput, resolveReleaseBackend } from "./resolve-release-backend.mjs";
import { artifactName, buildUpdaterManifest, SLINT_UPDATER_PLATFORMS, UPDATER_PLATFORMS } from "./generate-updater-manifest.mjs";
import { checkVersions, decodeInstallerSignature, installVersions, updaterAssetNames, verifyReleaseAssets } from "./slint-release.mjs";
import { appendWindowsCrtResources } from "./slint-release.mjs";

function readRepoText(relativePath) {
  return readFileSync(new URL(relativePath, import.meta.url), "utf8").replace(/\r\n?/g, "\n");
}

test("native versions keep alpha, beta, RC and stable in the same upgrade order", () => {
  const tags = ["v0.2.0-alpha.1", "v0.2.0-beta.1", "v0.2.0-rc.1", "v0.2.0", "v0.2.1-alpha.1"];
  const versions = tags.map(installVersions);
  assert.deepEqual(versions.map((value) => value.deb),
    ["0.2.0~alpha.1", "0.2.0~beta.1", "0.2.0~rc.1", "0.2.0", "0.2.1~alpha.1"]);
  assert.deepEqual(versions.map((value) => value.windows), ["0.2.1", "0.2.30", "0.2.60", "0.2.99", "0.2.101"]);
  assert.deepEqual(versions.map((value) => value.macosBuild), versions.map((value) => value.windows));
  assert.throws(() => installVersions("v0.2.0-beta.31"), /out of range/);
});

test("Slint drafts require the legacy updater names and matching installer digests", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "clippy-updater-assets-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const version = "0.2.1-rc.1";
  const commit = "a".repeat(40);
  const linuxPayload = `Clippy_${version}_amd64.AppImage`;
  const matrix = [
    ["linux-x64", "com.clippy.app", "pulseaudio", "skia-software", [linuxPayload, `Clippy_${version}_linux-x64.deb`]],
    ["windows-x64", "com.clippy.app", "wasapi", "femtovg", [`Clippy_${version}_x64-setup.exe`, `Clippy_${version}_windows-x64.msi`]],
    ["macos-aarch64", "com.clippy.desktop", "coreaudio", "femtovg", [`Clippy_${version}_aarch64.app.tar.gz`, `Clippy_${version}_macos-aarch64.dmg`]],
    ["macos-x64", "com.clippy.desktop", "coreaudio", "femtovg", [`Clippy_${version}_x64.app.tar.gz`, `Clippy_${version}_macos-x64.dmg`]],
  ];
  for (const [platform, identity, recording_playback, renderer, names] of matrix) {
    const packages = names.map((name) => {
      const contents = `Installer fixture ${name}`;
      writeFileSync(join(directory, name), contents);
      return { name, sha256: createHash("sha256").update(contents).digest("hex") };
    });
    const info = { commit, version, platform, identity, backend: "slint", recording_playback, renderer, packages };
    writeFileSync(join(directory, `BUILD-INFO-${platform}.json`), JSON.stringify(info));
  }
  await verifyReleaseAssets(directory, version, commit);
  await assert.rejects(verifyReleaseAssets(directory, version, "b".repeat(40)), /provenance mismatch/);
  const linuxInfo = join(directory, "BUILD-INFO-linux-x64.json");
  const originalInfo = readFileSync(linuxInfo, "utf8");
  writeFileSync(linuxInfo, JSON.stringify({ ...JSON.parse(originalInfo), recording_playback: "external" }));
  await assert.rejects(verifyReleaseAssets(directory, version, commit), /provenance mismatch for linux-x64/);
  writeFileSync(linuxInfo, JSON.stringify({ ...JSON.parse(originalInfo), renderer: "femtovg" }));
  await assert.rejects(verifyReleaseAssets(directory, version, commit), /provenance mismatch for linux-x64/);
  writeFileSync(linuxInfo, originalInfo);
  writeFileSync(join(directory, "ocr-bundle.tar.gz"), "stray intermediate bundle");
  await assert.rejects(verifyReleaseAssets(directory, version, commit), /Unexpected release asset/);
  rmSync(join(directory, "ocr-bundle.tar.gz"));
  appendFileSync(join(directory, linuxPayload), "changed");
  await assert.rejects(verifyReleaseAssets(directory, version, commit), /Installer digest mismatch/);
});

test("Slint drafts keep SemVer prereleases out of the stable update feed", () => {
  assert.match(formatGitHubOutput(resolveReleaseBackend("v0.2.0-rc.1")), /^is_prerelease=true$/m);
  assert.match(formatGitHubOutput(resolveReleaseBackend("v0.2.0")), /^is_prerelease=false$/m);
  const workflow = readRepoText("../.github/workflows/release.yml");
  assert.match(workflow, /is_prerelease: \$\{\{ steps\.release_route\.outputs\.is_prerelease \}\}/);
  const draft = workflow.split("- name: Attach Slint installers and update feed to a draft")[1];
  assert.match(draft, /SLINT_RELEASE_PRERELEASE: \$\{\{ needs\.check-version\.outputs\.is_prerelease \}\}/);
  const commands = draft.replace(/\\\n\s+/g, " ").split("\n");
  for (const operation of ["create", "edit"]) {
    const command = commands.find((line) => line.trimStart().startsWith(`gh release ${operation} `));
    assert.ok(command?.includes('--prerelease="$SLINT_RELEASE_PRERELEASE"'), `draft ${operation}`);
  }
});

test("the Slint feed keeps legacy targets and routes existing MSI installs to the signed MSI", () => {
  const version = "0.2.1";
  const specs = SLINT_UPDATER_PLATFORMS;
  const platformKeys = specs.map((spec) => spec.key);
  const baseUrl = "https://github.com/51hhh/Clippy/releases/download/v0.2.1";
  const options = {
    version, baseUrl, pubDate: "2026-11-30T10:00:00Z",
    signatures: Object.fromEntries(specs.map(({ key }) => [key, `signature of ${key}`])),
  };
  const legacy = buildUpdaterManifest(options);
  const native = buildUpdaterManifest({ ...options, platformKeys });
  assert.deepEqual(Object.keys(legacy.platforms), UPDATER_PLATFORMS.map(({ key }) => key));
  assert.deepEqual(Object.keys(native.platforms), [...platformKeys, "windows-x86_64-msi"]);
  for (const spec of UPDATER_PLATFORMS) {
    assert.deepEqual(native.platforms[spec.key], legacy.platforms[spec.key]);
  }
  assert.equal(native.platforms["linux-x86_64-deb"], undefined);
  assert.ok(native.platforms["slint-linux-x86_64-deb"]);
  assert.deepEqual(native.platforms["windows-x86_64-msi"], native.platforms["slint-windows-x86_64-msi"]);
  assert.deepEqual(updaterAssetNames("linux-x64", version), [
    "Clippy_0.2.1_amd64.AppImage", "Clippy_0.2.1_linux-x64.deb",
  ]);
  assert.deepEqual(updaterAssetNames("windows-x64", version), [
    "Clippy_0.2.1_x64-setup.exe", "Clippy_0.2.1_windows-x64.msi",
  ]);
  for (const spec of specs) {
    assert.equal(native.platforms[spec.key].url, `${baseUrl}/${artifactName(spec, version)}`);
  }
});

test("signer fixtures bind the versioned file name to the manifest asset", () => {
  const signature = readRepoText("../crates/clippy-update/tests/fixtures/appimage-signature.txt");
  assert.ok(decodeInstallerSignature(signature, "Clippy_0.2.1_amd64.AppImage").length);
  assert.throws(() => decodeInstallerSignature(signature, "Clippy_0.2.2_amd64.AppImage"), /different installer/);
  assert.throws(() => decodeInstallerSignature(signature, "Clippy_0.2.1_linux-x64.deb"), /different installer/);
});

test("Slint QA workflows pass valid playback fields to the metadata builder", () => {
  const native = readRepoText("../.github/workflows/native-qa.yml");
  const macos = readRepoText("../.github/workflows/slint-macos-qa.yml");
  for (const [platform, player, workflow] of [
    ["linux-x64", "pulseaudio", native],
    ["windows-x64", "wasapi", native],
    ["macos-x64", "coreaudio", macos],
  ]) {
    const option = workflow.match(new RegExp(`--field (recording[-_]playback=${player})(?=\\s|$)`));
    assert.ok(option, `missing QA playback field for ${platform}`);
    const report = buildQaBuildInfo({
      backend: "slint", platform, signing: "test", sha: "a".repeat(40), fields: [option[1]],
    });
    assert.ok(report.split("\n").includes(`recording_playback=${player}`));
  }
});

test("Slint release builds Linux with Skia Software and native playback", () => {
  const workflow = readRepoText("../.github/workflows/release.yml");
  const release = `${workflow.split("\n  build-slint:\n")[1].split("\n  update-slint-release:\n")[0]}\n${readRepoText("../.github/workflows/slint-release-package.yml")}`;
  const manifest = readRepoText("../apps/slint/Cargo.toml");
  const packager = readRepoText("../apps/slint/Packager.toml");
  assert.match(release, /build_args=\(--features recording-playback-native\)/);
  assert.match(release, /build_args=\(--no-default-features --features linux-release\)/);
  assert.match(release, /cargo build .*--bin clippy-slint "\$\{build_args\[@\]\}"/);
  assert.match(manifest, /^linux-release = \["slint\/renderer-skia-software", "native-recording-audio", "recording-playback-native"\]$/m);
  assert.match(release, /libpipewire-0\.3-dev libpulse-dev /);
  assert.match(packager, /\[deb\]\n[^]*?^depends = \[[^\n]*"libfreetype6"[^\n]*"libpulse0"\]/m);
  for (const format of ["deb", "appimage"]) {
    const files = packager.split(`[${format}.files]\n`)[1].split("\n[")[0];
    assert.match(files, /LICENSE-Skia\.txt" = "\/usr\/lib\/clippy-app\/licenses\/Skia\.txt"/);
  }
});

test("Slint packages supply Winit's dynamically loaded X11 libraries", () => {
  for (const name of ["Packager.toml", "Packager.qa.toml"]) {
    const packager = readRepoText(`../apps/slint/${name}`);
    const deb = packager.split("\n[deb]\n")[1].split("\n[")[0];
    const appimage = packager.split("\n[appimage]\n")[1].split("\n[")[0];
    assert.match(packager, /x11-appimage-runtime-notices\.txt" = "[^"\n]*\/X11-AppImage-Runtime\.txt"/);
    for (const library of ["libx11-6", "libx11-xcb1", "libxcursor1", "libxi6"]) {
      assert.ok(deb.includes(`"${library}"`), `${name} deb must depend on ${library}`);
    }
    for (const library of ["libXcursor.so.1", "libXi.so.6", "libXrender.so.1"]) {
      assert.ok(appimage.includes(`"${library}"`), `${name} AppImage must include ${library}`);
    }
  }
});

test("Slint AppImages use the host PipeWire runtime", () => {
  for (const name of ["Packager.toml", "Packager.qa.toml"]) {
    const packager = readRepoText(`../apps/slint/${name}`);
    const appimage = packager.split("\n[appimage]\n")[1].split("\n[")[0];
    const exclusions = appimage.match(/^excluded-libraries = \[([^\n]+)\]$/m)?.[1] ?? "";
    for (const library of ["libpipewire-*.so*", "libspa-*.so*"]) {
      assert.ok(exclusions.includes(`"${library}"`), `${name} AppImage must exclude ${library}`);
    }
  }
});

test("Intel OCR preparation pins the same full checkout SHA as macOS packaging", () => {
  const native = readRepoText("../.github/workflows/native-qa.yml");
  const macos = readRepoText("../.github/workflows/slint-macos-qa.yml");
  const intel = native.split("\n  prepare-slint-intel-ocr:\n")[1].split("\n  build-slint-macos:\n")[0];
  const checkout = /^\s*- uses: actions\/checkout@(\S+)/m;
  const pin = intel.match(checkout)?.[1];
  assert.match(pin ?? "", /^[a-f0-9]{40}$/);
  assert.equal(pin, macos.match(checkout)?.[1]);
});

test("Linux x64 Slint QA reports Skia Software and the optional renderer comparison", () => {
  const base = [
    "--backend", "slint", "--platform", "linux-x64", "--signing", "test",
    "--sha", "a".repeat(40), "--output", "QA-BUILD.txt",
  ];
  assert.match(buildQaBuildInfo(parseArguments(base)), /^renderer=femtovg$/m);
  for (const renderer of ["skia-software", "femtovg+skia-software"]) {
    const options = parseArguments([...base, "--renderer", renderer]);
    assert.ok(buildQaBuildInfo(options).split("\n").includes(`renderer=${renderer}`));
    assert.throws(() => buildQaBuildInfo({ ...options, platform: "windows-x64" }), /Linux x64/);
  }
  assert.throws(() => buildQaBuildInfo({ ...parseArguments(base), renderer: "skia" }), /Slint QA 包/);
});

test("Slint About tab retains AboutSlint and packages ship rxing Apache-2.0 license", () => {
  const settings = readRepoText("../apps/slint/ui/settings.slint");
  assert.match(settings, /import \{[^}]*\bAboutSlint\b[^}]*\} from "std-widgets\.slint"/);
  assert.match(settings, /\bAboutSlint\s*\{/);
  for (const name of ["Packager.toml", "Packager.qa.toml"]) {
    const packager = readRepoText(`../apps/slint/${name}`);
    assert.match(packager, /rxing-0\.9\.2\.txt"[^}]*target = "licenses\/THIRD-PARTY-LICENSES-rxing-0\.9\.2\.txt"/);
  }
});

test("appendWindowsCrtResources injects verified DLLs and rejects unknown or incomplete targets", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "clippy-win-crt-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const configPath = join(directory, "tauri.windows.qa-runtime.conf.json");
  const baseTemplate = readRepoText("../apps/slint/Packager.toml");
  writeFileSync(configPath, JSON.stringify({
    bundle: {
      resources: {
        "C:\\stage\\msvcp140.dll": "msvcp140.dll",
        "C:\\stage\\vcruntime140.dll": "vcruntime140.dll",
        "C:\\stage\\vcruntime140_1.dll": "vcruntime140_1.dll",
        "C:\\stage\\windows-qa-vc-runtime.json": "licenses/windows-qa-vc-runtime.json",
      },
    },
  }));
  const merged = appendWindowsCrtResources(baseTemplate, configPath);
  for (const target of ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll", "licenses/windows-qa-vc-runtime.json"]) {
    assert.ok(merged.includes(`target = ${JSON.stringify(target)}`), `missing CRT target ${target}`);
  }

  writeFileSync(configPath, JSON.stringify({
    bundle: {
      resources: {
        "C:\\stage\\msvcp140.dll": "ocr/msvcp140.dll",
        "C:\\stage\\vcruntime140.dll": "vcruntime140.dll",
        "C:\\stage\\vcruntime140_1.dll": "vcruntime140_1.dll",
        "C:\\stage\\windows-qa-vc-runtime.json": "licenses/windows-qa-vc-runtime.json",
      },
    },
  }));
  assert.throws(() => appendWindowsCrtResources(baseTemplate, configPath), /Unexpected Windows CRT resource/);
});

test("release and CI workflows keep Intel OCR split, clean checkout, CRT checks and OCR crates", () => {
  const release = readRepoText("../.github/workflows/release.yml");
  const releaseWorker = readRepoText("../.github/workflows/slint-release-package.yml");
  const ocrBundleAction = readRepoText("../.github/actions/slint-ocr-bundle/action.yml");
  const build = readRepoText("../.github/workflows/build.yml");
  const nativeQa = readRepoText("../.github/workflows/native-qa.yml");
  const ciLocal = readRepoText("../scripts/ci-local.sh");
  const ciWindows = readRepoText("../scripts/ci-windows.ps1");

  assert.doesNotMatch(release, /slint-release-ocr-/);
  assert.match(release, /\n  prepare-slint-intel-ocr:\n[\s\S]*macos-worker-target:\s*'11\.0'/);
  assert.match(release, /name:\s*slint-ocr-stage-macos-x64-\$\{\{\s*github\.sha\s*\}\}/);
  assert.match(release, /\n  build-slint:\n[\s\S]*?\n    needs:\s*\[check-version,\s*release-preflight\]\n/);
  assert.match(release, /\n  build-slint-macos-intel:\n[\s\S]*?\n    needs:\s*\[check-version,\s*release-preflight,\s*prepare-slint-intel-ocr\]\n/);
  assert.match(release, /update-slint-release:[\s\S]*needs:\s*\[check-version,\s*release-preflight,\s*build-slint,\s*build-slint-macos-intel\]/);
  assert.match(release, /_x64-setup\.exe\)/);
  assert.match(release, /_macos-aarch64\.dmg\)/);
  assert.match(release, /SmartScreen/);

  assert.doesNotMatch(releaseWorker, />\s*slint-dependencies\.txt\b/);
  assert.match(releaseWorker, /cache-targets:\s*\$\{\{\s*runner\.os != 'Windows'\s*\}\}/);
  assert.match(releaseWorker, /libxkbcommon-x11\.so\.0 libXcursor\.so\.1 libXi\.so\.6 libXrender\.so\.1/);
  assert.match(releaseWorker, /SLINT_WINDOWS_CRT_CONFIG:/);
  assert.match(releaseWorker, /verify-slint-ocr-msi\.ps1[\s\S]*-RuntimeManifest/);
  assert.match(releaseWorker, /name:\s*slint-ocr-stage-macos-x64-\$\{\{\s*github\.sha\s*\}\}/);
  assert.match(releaseWorker, /uses:\s*actions\/cache@[0-9a-f]{40}/);
  assert.match(ocrBundleAction, /clippy-slint-ocr-cache\/ort-prebuilt-/);

  assert.match(nativeQa, /prepare-qa-windows/);
  assert.match(nativeQa, /verify-slint-ocr-msi\.ps1[\s\S]*-RuntimeManifest/);

  for (const [label, text] of [["build.yml", build], ["ci-local.sh", ciLocal], ["ci-windows.ps1", ciWindows]]) {
    assert.match(text, /-p clippy-ocr-protocol\b/, `${label} must check clippy-ocr-protocol`);
    assert.match(text, /apps\/ocr-worker\/Cargo\.toml/, `${label} must check apps/ocr-worker`);
    assert.match(text, /apps\/translate-worker\/Cargo\.toml/, `${label} must check apps/translate-worker`);
  }
  assert.match(releaseWorker, /scripts\/inject-deb-postrm\.sh/, "slint-release-package.yml must inject .deb postrm");
  assert.match(nativeQa, /scripts\/inject-deb-postrm\.sh/, "native-qa.yml must inject .deb postrm");
  assert.match(releaseWorker, /slint-translate-bundle/, "slint-release-package.yml must stage translate worker");
  assert.match(nativeQa, /slint-translate-bundle/, "native-qa.yml must stage translate worker");
  const verifyMsi = readRepoText("./verify-slint-ocr-msi.ps1");
  assert.match(verifyMsi, /prepare-slint-translate\.py/, "verify-slint-ocr-msi.ps1 must smoke test translate bundle");
  assert.match(verifyMsi, /verify-slint-translate-pe\.mjs/, "verify-slint-ocr-msi.ps1 must verify translate PE CRT closure");
  const wixMain = readRepoText("../apps/slint/package-assets/windows/wix-main.wxs");
  assert.match(wixMain, /Id="RemoveClippyModels"[^>]*DllEntry="WixQuietExec"[\s\S]*Execute="commit"/, "MSI uninstall model cleanup must commit quietly");
  assert.doesNotMatch(wixMain, /Id="RemoveClippyModels"[\s\S]*Execute="immediate"/, "MSI uninstall model cleanup must not run immediate");
  for (const name of ["Packager.toml", "Packager.qa.toml"]) {
    const packager = readRepoText(`../apps/slint/${name}`);
    assert.match(packager, /target = "translate"/, `${name} must bundle translate worker resource`);
    assert.match(packager, /translate-worker-licenses\.md/, `${name} must bundle translate worker third-party licenses`);
  }
  const translateCargo = readRepoText("../apps/translate-worker/Cargo.toml");
  assert.match(translateCargo, /sentencepiece\s*=\s*\{[^}]*"static"/, "translate-worker must statically link sentencepiece");
  const translateCargoConfig = readRepoText("../apps/translate-worker/.cargo/config.toml");
  assert.match(translateCargoConfig, /target-feature=\+crt-static/, "translate-worker must enable +crt-static on Windows MSVC");
  const translateBundleAction = readRepoText("../.github/actions/slint-translate-bundle/action.yml");
  assert.match(translateBundleAction, /cd apps\/translate-worker && cargo build --locked --release --target-dir \.\.\/\.\.\/target/);
  for (const [label, text] of [
    ["build.yml", build],
    ["slint-translate-bundle", translateBundleAction],
    ["ci-local.sh", ciLocal],
    ["ci-windows.ps1", ciWindows],
  ]) {
    assert.doesNotMatch(
      text,
      /cargo(?:\.exe)?\s+(?:build|clippy|test)\b[^\n]*apps\/translate-worker\/Cargo\.toml/,
      `${label} must run translate-worker build/clippy/test from apps/translate-worker so .cargo/config.toml applies`,
    );
  }
  assert.match(build, /timeout-minutes:\s*45/);
  assert.match(build, /packaged_paddle_rejects_models_changed_before_lazy_loading/);
  assert.match(build, /Slint Linux Skia Software clippy/);
  assert.match(build, /Slint macOS native playback clippy/);
  assert.match(build, /verify-xcap-patch\.mjs/);
  assert.match(build, /tests\/windows-qa-runtime\.test\.js/);
});

test("v2.0.1 release contracts align manifests, installer ordering and backend routing", () => {
  assert.deepEqual(installVersions("v2.0.1-rc.1"), {
    deb: "2.0.1~rc.1",
    windows: "2.0.160",
    macosShort: "2.0.1",
    macosBuild: "2.0.160",
  });
  assert.deepEqual(installVersions("v2.0.1"), {
    deb: "2.0.1",
    windows: "2.0.199",
    macosShort: "2.0.1",
    macosBuild: "2.0.199",
  });
  assert.deepEqual(resolveReleaseBackend("v2.0.1"), {
    tag: "v2.0.1",
    version: "2.0.1",
    prerelease: null,
    build: null,
    backend: "slint",
    framework: "Slint",
    frameworkVersion: "1.19.0",
    excludedFramework: "Tauri",
  });
  const checked = checkVersions("v2.0.1");
  assert.equal(checked.version, "2.0.1");
  assert.equal(checked.backend, "slint");
});

test("buildQaBuildInfo and appendWindowsCrtResources handle Windows CRLF checkouts", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "clippy-crlf-fixture-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  mkdirSync(join(directory, "apps/slint"), { recursive: true });
  for (const relative of ["apps/slint/Cargo.toml", "apps/slint/Packager.qa.toml"]) {
    const crlf = readRepoText(`../${relative}`).replace(/\n/g, "\r\n");
    writeFileSync(join(directory, relative), crlf);
  }
  const report = buildQaBuildInfo(
    { backend: "slint", platform: "windows-x64", signing: "test", sha: "a".repeat(40) },
    directory,
  );
  for (const expected of ["version=2.0.1", "framework_version=1.19.0", "identity=com.clippy.qa.slint"]) {
    assert.ok(report.split("\n").includes(expected), `missing CRLF QA field ${expected}`);
  }

  const crtConfig = join(directory, "tauri.windows.qa-runtime.conf.json");
  writeFileSync(crtConfig, JSON.stringify({
    bundle: {
      resources: {
        "C:\\stage\\msvcp140.dll": "msvcp140.dll",
        "C:\\stage\\vcruntime140.dll": "vcruntime140.dll",
        "C:\\stage\\vcruntime140_1.dll": "vcruntime140_1.dll",
        "C:\\stage\\windows-qa-vc-runtime.json": "licenses/windows-qa-vc-runtime.json",
      },
    },
  }));
  const crlfTemplate = readRepoText("../apps/slint/Packager.toml").replace(/\n/g, "\r\n");
  const merged = appendWindowsCrtResources(crlfTemplate, crtConfig);
  assert.match(merged, /target = "msvcp140\.dll"/);
  assert.match(merged, /target = "licenses\/windows-qa-vc-runtime\.json"/);
});

test("Linux AppImage runtime script pre-stages AppRun-x86_64 with mode 0755", () => {
  const script = readRepoText("./prepare-slint-appimage-runtime.sh");
  assert.match(script, /f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f/);
  assert.match(script, /\/AppRun-x86_64/);
  assert.match(script, /0755/);
});

test("inject-deb-postrm.sh repacks cleanly without embedding repacked.deb and guards symlinks", (t) => {
  try {
    execFileSync("dpkg-deb", ["--version"], { stdio: "ignore" });
  } catch {
    t.skip("dpkg-deb not available on host");
    return;
  }
  const dir = mkdtempSync(join(tmpdir(), "clippy-deb-postrm-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const pkg = join(dir, "pkg");
  mkdirSync(join(pkg, "DEBIAN"), { recursive: true });
  mkdirSync(join(pkg, "usr/bin"), { recursive: true });
  writeFileSync(join(pkg, "usr/bin/clippy-app"), "stub");
  writeFileSync(
    join(pkg, "DEBIAN/control"),
    "Package: clippy\nVersion: 2.0.0\nArchitecture: amd64\nMaintainer: Clippy\nDescription: test stub\n",
  );
  const deb = join(dir, "clippy_2.0.0_amd64.deb");
  execFileSync("dpkg-deb", ["-b", pkg, deb]);

  const script = fileURLToPath(new URL("./inject-deb-postrm.sh", import.meta.url));
  execFileSync("bash", [script, deb, "com.clippy.app"]);

  const contents = execFileSync("dpkg-deb", ["-c", deb], { encoding: "utf8" });
  assert.doesNotMatch(contents, /repacked\.deb/, "repacked.deb must not be archived inside payload");
  const postrm = execFileSync("dpkg-deb", ["-I", deb, "postrm"], { encoding: "utf8" });
  assert.match(postrm, /remove\|purge/);
  assert.match(postrm, /ns_dir="\$share_dir\/com\.clippy\.app"/);
  assert.match(postrm, /target="\$ns_dir\/models"/);
  assert.match(postrm, /\[ ! -L "\$target" \]/);
});
