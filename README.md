<p align="center">
  <img src="docs/banner.png" alt="Clippy v2.0 Banner" width="760">
</p>

<h3 align="center">Native Slint + Rust Clipboard Manager · Capture, Pin &amp; Recording · On-Demand Offline OCR &amp; Dual-Engine AI Translation</h3>

<p align="center">
  <a href="https://github.com/51hhh/Clippy/actions/workflows/build.yml"><img src="https://github.com/51hhh/Clippy/actions/workflows/build.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/51hhh/Clippy/releases/latest"><img src="https://img.shields.io/github/v/release/51hhh/Clippy?color=2563EB" alt="Release"></a>
  <a href="https://github.com/51hhh/Clippy/blob/main/LICENSE"><img src="https://img.shields.io/github/license/51hhh/Clippy" alt="License"></a>
  <a href="https://github.com/51hhh/Clippy/releases"><img src="https://img.shields.io/github/downloads/51hhh/Clippy/total" alt="Downloads"></a>
</p>

<p align="center">
  <strong>English</strong> | <a href="docs/README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <b>Quick Nav:</b>
  <a href="#why-clippy-v20">Why v2.0</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#core-capabilities-and-shortcuts">Shortcuts &amp; Platforms</a> ·
  <a href="#release-timeline">Release Timeline</a> ·
  <a href="#installation-and-offline-models">Install &amp; Models</a> ·
  <a href="#self-hosted-cloudflare-workers-ai-gateway">Free AI Gateway</a> ·
  <a href="#build-from-source-and-quality-gates">Build &amp; CI</a>
</p>

---

> [!TIP]
> **Why upgrade to Clippy v2.0.0+?** Zero Electron and zero WebView overhead. Starting with v2.0.0, Clippy's primary desktop app is rebuilt on **Slint 1.19.0 + Rust** (preserving the frozen v0.1.x Tauri 2.12.4 line under `apps/legacy-tauri/`). Idle PSS on real Linux desktops drops to **18–23 MiB** (~**85% lower** than v0.1.x's ~151 MiB), first-page 50-item queries take **23.2 µs**, and `runtime-only` packaging keeps **~183 MB** of offline OCR and translation models out of installers via on-demand SHA-256 downloads.

## Why Clippy v2.0

### 1. Memory, Size & Latency Benchmarks

| Dimension | v0.1.x (Tauri 2.12.4 + WebView) | v2.0.0+ (Slint 1.19.0 + Rust) | Engineering Basis & Measured Scope |
| --- | --- | --- | --- |
| **Linux Idle Tray Memory (PSS)** | ~151 MiB | **18–23 MiB** (27–33 MiB after opening/closing Skia Settings) | No WebView process; patched `zbus 5.19.0` eliminates 18 idle threads; SQLite `cache_size = 128`, `INCREMENTAL auto_vacuum` & `shrink_memory` |
| **Distribution & Worker Footprint** | Relies on WebKitGTK / WebView2 shell | `ocr-worker` **2.3 MB** · `translate-worker` **3.6 MB** | `runtime-only`: PP-OCRv6 (~38 MB) & Argos models (`en-zh` 70.7 MB + `zh-en` 74.5 MB, ~145 MB total) download on demand with SHA-256 verification |
| **Database Paging & Full-Text Search** | Frontend virtual list capped by DOM | First 50 items **23.2 µs** · FTS5 prefix **298 µs** | 2,000-row benchmark; `<3`-char LIKE fallback (**38.1 µs**); true SQLite `OFFSET` pagination with no 200-item ceiling |
| **Image Parsing & Wayland Capture** | Repeated full PNG decode & IPC copies | PNG header **505 ns** · Wayland region P95 **1.4 ms** | GNOME Wayland 1× direct region capture speeds up **26.8×** (from 37.5 ms) and cuts frame RGBA memory from 31.64 MiB to 0.49 MiB |
| **Offline OCR Accuracy** | External Tesseract 5 CLI | PP-OCRv6 Small + PP-LCNet line/page orientation | 144-image text benchmark non-whitespace CER reduced **3.53% → 0.50%** with 4-way orientation, paragraph & GFM table reconstruction |
| **Security & Sensitive Isolation** | Shared FTS table triggers | Sensitive prefix hit **4.2 ns** · 1 MiB SHA-256 **1.56 ms** | Honors Wayland / Windows / macOS password-manager concealed hints; standalone `search_v3_no_sensitive` FTS5 excludes sensitive items & blocks sensitive image pin/edit bypass |

### 2. Highlighted v2.0 Workflows

- **Multi-Type Clipboard & Pure-Rust Rich Preview**: Captures text, HTML, images (SHA-256 dedup), and `tmux copy-pipe-and-cancel` (inotify-driven instant pickup with 0600 backup & restore on disable). Press `Tab` for **21-language syntax highlighting**, **native GFM Markdown rendering** (headings, `NOTE/TIP/WARNING` callouts, multi-column tables, one-click code copy), sanitized HTML preview, and **29 structured developer detectors** (URL, JSON, JWT, color swatches, Cron, Unix timestamps, UUIDs, bases, hashes, and more).
- **Multi-Monitor Capture, Pure-Picture Pin, Smart Redact & Formula-to-LaTeX**:
  - **Progressive A1 Capture Toolbar & Unified `UnifiedAnnotationBar`**: Collapsible 1-row capture bar (`548 px` core + context sub-bar), left-extending undo/redo without icon shift, continuous stroke sliders (`px`), inline capsule text, fused **Style & options** popover (2D L-arc corner detection `R0..R32` + corner edge decontamination, optional/empty-by-default `DocumentWatermark`, pixel-level UI component snapping via `Tab`), one-click **Smart redact** for API keys/emails/phones, and unified **`OCR` / `QR` / `LaTeX`** recognition; paired with **`LS-PASSTHROUGH-01` 2D manual longshot** and **VP9 + Opus region recording** with built-in native library playback;
  - **In-Place Pure-Picture Pins & Native Formula / Table Workbench**: Borderless 1:1 pixel-aligned pins pop in-place at exact capture coordinates (`PinOriginRegistry` + GNOME Shell v9 pre-map placement) with a dark frosted hover micro-bar and scrollable `⋯`/context menus; detached floating **edit toolbar & adjustments popover** edit annotations in place without resizing/shifting the pin window (keeping an in-window fallback on non-GNOME Wayland), sharing **17 UI annotation tools** (plus legacy `Annotation::Step` rendering compatibility) with `10%`–workarea proportional zoom (`>= 400%` nearest-neighbor sharpening) and `Ctrl/Cmd + scroll` true-alpha dimming. **`ImageTextWindow`** pairs a 3-tab (`Text` / `Table` / `Translation`) workspace with multi-line 3+ column Markdown/TSV export & ink-cell recovery, while **`FormulaWindow`** combines Multimodal Vision LLM (with Cloudflare Workers AI `image_url` passthrough & dark-mode inversion/upscale preprocessing) and 100% offline Rust AST→SVG `resvg` live previews (`Raw`, `$...$`, `$$...$$`, `\[...\]`).
- **Standalone Codec Workbench & Action Launcher**: Press `` ` `` to open the `920×600` standalone `CodecWindow` with **21 local transforms** (Base64/URL/HTML/Unicode/Hex/ROT13, MD5/SHA, JSON, **JWT multi-field decode**, timestamps, number bases) and smart auto-suggestion; press `Ctrl/Cmd+K` for the keyboard-first Action Launcher.
- **Dual-Engine Offline & Cloud AI Translation**: Combines local offline **CTranslate2 (Argos `en ↔ zh`)** with any **OpenAI-compatible endpoint** (cloud APIs, loopback Ollama, or the bundled zero-config Cloudflare Workers AI gateway). Every surface follows **"Local Offline first → click again for Cloud refinement"**, preserving `snake_case`/`CamelCase`/paths, storing secrets in the OS keychain, and providing native in-memory MP3 speech playback.
- **6 Live Themes & Instant i18n**: Light, Dark, Nord, Solarized Light, Rose, and Midnight plus English / Simplified Chinese sync instantaneously across all 15 desktop windows and floating bars, backed by `minisign`-verified cross-platform auto-updates.

---

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/shot-main-code-dark.png" alt="Dark theme main panel with Rust syntax highlighting">
      <br><sub><b>Main Panel · Code Highlighting (Dark)</b> · Pure-Rust 21-language tokenizer &amp; async thumbnails</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/shot-main-markdown-light.png" alt="Light theme native Markdown and table preview">
      <br><sub><b>Main Panel · Native Markdown &amp; Tables (Light)</b> · Callouts, tables &amp; code chips without WebView</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/shot-main-translation-light.png" alt="Sidebar dual-engine live translation">
      <br><sub><b>Main Panel · Dual-Engine Sidebar Translation</b> · Local-first + one-click cloud refinement</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/shot-capture-toolbar.png" alt="Screenshot overlay with redesigned dual-row toolbar">
      <br><sub><b>Frozen Multi-Monitor Capture</b> · Redesigned dual-row markup, QR, OCR, longshot &amp; recording bar</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/shot-codec-window.png" alt="Standalone Codec window decoding JWT">
      <br><sub><b>Standalone Codec Window (<code>`</code>)</b> · Smart JWT / JSON detection with per-field copy cards</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/shot-settings-appearance.png" alt="Settings window with 6 live theme cards">
      <br><sub><b>Settings · 6 Live Themes &amp; Language</b> · Instant multi-window synchronization</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/shot-settings-translation.png" alt="Settings Translation page with Cloudflare Workers AI presets" width="70%">
  <br><sub><b>Settings · OpenAI-Compatible &amp; Cloudflare Workers AI Gateway</b> · One-URL setup &amp; 6 benchmarked model presets</sub>
</p>

---

## Core Capabilities and Shortcuts

<details open>
<summary><b>1. Keyboard Shortcuts Cheat Sheet (Main / Preview / Capture / Pin / Codec / Settings)</b></summary>

| Scope | Shortcut | Action |
| --- | --- | --- |
| **Global Hotkey** | `Alt+V` (macOS `Cmd+Shift+V`) | Toggle clipboard main panel |
| **Global Hotkey** | `Ctrl+2` (macOS `Cmd+2`) | Pin most recent pinnable item directly to desktop |
| **Global Hotkey** | `Ctrl+Shift+S` (macOS `Cmd+Shift+S`) | Start frozen multi-monitor screenshot overlay |
| **List Navigation** | `W` / `S` / `↑` / `↓` / `A` / `D` | Move selection; `A`/`D` switch All/Favorites &amp; expand inline action bar |
| **Quick Paste** | `Enter` / `Space` / `1–9` / `0` | Copy &amp; auto-paste focused item; digits paste top 10 entries instantly |
| **Multi-Window** | `Tab` / `` ` `` / `Ctrl+K` / `Ctrl+P` | Toggle rich preview / open `CodecWindow` / open Launcher / Pin focused item |
| **Translation** | `Ctrl+Enter` | Translate preview (Local offline first; click again for Cloud refinement) |
| **Pin Interaction** | Scroll / `Ctrl(Cmd)+Scroll` | `10%`–workarea proportional zoom (`>= 400%` pixel-sharp) / `15%..=100%` true-alpha opacity dimming |
| **Settings Tabs** | `Ctrl+1` – `Ctrl+4` | Jump between General, Screenshot, Translation, and About pages |
| **Layered Dismiss** | `Esc` | Stepwise back-out: clear search → hide search → close popup/overlay → close preview → hide panel |

</details>

<details>
<summary><b>2. Cross-Platform Capabilities &amp; Release Signing Matrix</b></summary>

| Platform | Capture &amp; Window Probing | Hotkeys &amp; Auto-Paste | Audio &amp; Native Playback | Installers &amp; Verification |
| --- | --- | --- | --- | --- |
| **Linux x64** | X11 · GNOME Shell v9 / PipeWire · KDE KWin · Sway | X11 hotkey + XTest · Wayland GlobalShortcuts / RemoteDesktop Portal | PulseAudio / PipeWire-Pulse | `.deb` (`postrm` cleans `models/`) · `.AppImage` (host PipeWire + `minisign`) |
| **Windows x64** | Windows Graphics Capture (WGC) | Native hotkeys + `SendInput` | WASAPI system / mic / mixed audio | NSIS &amp; MSI (WiX cleans `models/` · bundled PE-verified MSVC CRT) |
| **macOS Arm / Intel** | ScreenCaptureKit (12.3+) · CoreGraphics | Native hotkeys + `CGEvent` probe | CoreAudio · System (13+) / Mic (15+) | DMG + `.app.tar.gz` (Ad-Hoc signed + `minisign` update manifest) |

</details>

<details>
<summary><b>3. Architecture Data Flow &amp; 10-Crate Workspace Tree</b></summary>

```mermaid
flowchart LR
    CB["System Clipboard"]
    CW["ClipboardWatcher\n(text → HTML → image · OS concealed hints)"]
    TMUX["tmux copy-mode"]
    TW["TmuxWatcher\n(inotify)"]
    DB[("SQLite + FTS5\n(search_v3_no_sensitive)")]
    CORE["10 Shared Rust Crates\n(core / platform / storage / capture / media / vision / translate / update)"]
    SLINT["Slint 1.19.0 Native UI\n(apps/slint · 15 windows & floating bars)"]
    OCRW["clippy-ocr-worker\n(ONNX Runtime · On-demand PP-OCRv6)"]
    TRW["clippy-translate-worker\n(CTranslate2 · On-demand Argos en↔zh)"]
    CF["Cloudflare Workers AI / OpenAI-Compatible"]

    CB -- "500ms poll + self-write wake" --> CW
    CW -- "SHA-256 dedup" --> DB
    TMUX -- "copy-pipe-and-cancel" --> TW
    TW -- "CLOSE_WRITE" --> DB
    DB <--> CORE
    CORE <--> SLINT
    SLINT <--> OCRW
    SLINT <--> TRW
    CORE -. "click again for cloud" .-> CF
    CORE -- "select_clip / auto-paste" --> CB
```

```text
apps/slint/              # Primary v2.0.0+ Slint 1.19.0 native app (ui/*.slint + src/bin/*.rs + app/*.rs)
apps/ocr-worker/         # Standalone edition=2024 worker dynamically loading ONNX Runtime CPU for PP-OCRv6
apps/translate-worker/   # Standalone edition=2024 worker using ct2rs (CTranslate2) for Argos en↔zh
workers/cf-translate/    # Zero-config self-hosted Cloudflare Workers AI OpenAI-compatible gateway
crates/
├── clippy-core/         # AppConfig v3, models, 21-transform local codec suite & protocols
├── clippy-platform/     # Deployment identity, platform capture/paste/longshot/hotkeys & concealed clipboard detection
├── clippy-storage/      # SQLite + FTS5 (sensitive-isolated), true OFFSET paging, revisions & archives
├── clippy-capture/      # 17 UI tools (+Step compat), watermarks, R0..R32 corner detection/cleanup, smart redact, LaTeX SVG preview & 2D longshot
├── clippy-media/        # VP9 + Opus dual-source recording, WebM remux, thumbnails, native playback & MP3 TTS
├── clippy-vision/       # OCR scheduling, 3+ col table layout/ink recovery, formula preprocessing & rxing scanner
├── clippy-ocr-protocol/ # OCR worker binary IPC & pinned PP-OCRv6 SHA-256 manifest
├── clippy-translate/    # Local CTranslate2 + OpenAI-compatible routing & OS keychain secrets
├── clippy-update/       # minisign-verified cross-platform updater (including Windows \\?\ path normalization)
└── clippy-private-files/# 0600 / Windows DACL private file permissions & atomic writes
apps/legacy-tauri/       # Frozen v0.1.x Tauri 2.12.4 maintenance line (excluded from default CI)
```

</details>

---

## Release Timeline

```text
2026-04-26  v0.1.0 ── Initial release: SQLite/FTS5 storage, clipboard watcher & auto-paste
               │
2026-04-28  v0.1.8 ── Rich preview panel + 12 security audit fixes + dedicated favorites tab
               │
2026-05-03  v0.1.13 ─ 29 content detectors + Codec toolbox + 294 automated tests
               │
2026-09-03  v0.1.20 ─ Frozen capture overlay + Pin canvas + HiDPI resampling + translation
               │
2026-10-19  v0.1.21 ─┬─ [Frozen Line] apps/legacy-tauri/ (Tauri 2.12.4 final security hardening)
                     │
2026-12-05  v2.0.0 ──┴─ ★ [Native Main] Slint 1.19.0 + 10 Shared Rust Crates
                        │  Zero WebView · 18–23 MiB idle PSS · 17 inline pin tools
                        │  4-way longshot · VP9/Opus native playback · offline PP-OCRv6
                        │
2026-12-11  v2.0.1 ── Desktop-passthrough 2D longshot (LS-PASSTHROUGH-01)
               │       runtime-only model decoupling (~183 MB leaner installers)
               │       CTranslate2 + CF Workers AI dual engine · native Markdown
               │       Redesigned toolbar icons · concealed clipboard & FTS5 isolation
               │
2026-12-18  v2.0.2 ── ★ [Current] Unified A1/A2 toolbar · Smart redact · 2D corner arc & de-bleed
                          1:1 in-place pin · full-screen proportional zoom · detached edit bar
                          GNOME Shell v9 · visual table grid · pure-Rust offline LaTeX preview
```

| Date | Release | Key Milestones |
| --- | --- | --- |
| `2026-04-26` | **`v0.1.0`** | Initial clipboard watcher, SQLite + FTS5 indexing, global shortcut, and auto-paste |
| `2026-04-27` | **`v0.1.3 – v0.1.7`** | `Esc` dismiss flow, SVG icon refresh, autostart daemon fixes, and GNOME tray deduplication |
| `2026-04-28` | **`v0.1.8 – v0.1.10`** | Rich text preview panel, 12 security audit fixes, independent favorites view, and cache hardening |
| `2026-05-03` | **`v0.1.11 – v0.1.13`** | 29 content detectors, local codec panel, and expanded 294-test suite |
| `2026-05` | **`v0.1.15 – v0.1.16`** | AppImage Wayland compatibility, short-query LIKE + FTS prefix search, and dedup re-ranking |
| `2026-08 – 09` | **`v0.1.17 – v0.1.20`** | Frozen multi-monitor screenshot workflow, Pin canvas, HiDPI resampling, and translation pipeline |
| `2026-10-19` | **`v0.1.21`** | Frozen `v0.1.x` hardening (URL SSRF fail-closed, 0600 tmux backup, DEB packaging fix) |
| `2026-12-05` | **`v2.0.0`** | **Slint 1.19.0 + Rust native rewrite**: **18–23 MiB** idle PSS, 17 inline pin tools, 4-way longshot, VP9/Opus recording &amp; native playback, offline PP-OCRv6 |
| `2026-12-11` | **`v2.0.1`** | **Desktop-passthrough 2D manual longshot (`LS-PASSTHROUGH-01`)**, `runtime-only` model decoupling, CTranslate2 + CF Workers AI dual engine, redesigned toolbar icons, native Markdown, OCR table reconstruction, OS concealed hints &amp; `search_v3_no_sensitive` FTS isolation |
| `2026-12-18` | **`v2.0.2`** | Unified A1/A2 annotation toolbar &amp; fused style options, 2D corner arc fitting &amp; alpha de-bleed, pure-pixel snap &amp; offline `Smart redact`, **1:1 in-place pin &amp; full-screen proportional zoom**, detached zero-jitter pin editor, GNOME Shell v9, visual table grid + blank-cell recovery &amp; **pure-Rust offline LaTeX preview** |

---

## Installation and Offline Models

Download Linux `.deb`/`.AppImage`, Windows `NSIS`/`MSI`, or macOS Apple Silicon/Intel `DMG` packages from [Releases](https://github.com/51hhh/Clippy/releases/latest):

```bash
# Debian / Ubuntu (upgrades preserve models/; first v0.1.x upgrade backs up to before-slint-v0.2)
sudo dpkg -i clippy_*.deb

# Linux AppImage
chmod +x Clippy_*.AppImage && ./Clippy_*.AppImage
```

- **On-Demand Offline Models (`runtime-only`)**: v2.0.0+ installers bundle the lightweight `clippy-ocr-worker` (ONNX Runtime CPU) and `clippy-translate-worker` (CTranslate2) runtimes without bloating downloads or requiring Python/Tesseract. Open **Settings → Screenshot / Translation → Offline Models** to download **PP-OCRv6 (~38 MB)** or **Argos `en-zh`/`zh-en` (~145 MB total)** with streaming `SHA-256` verification.
- **Upgrade Preservation & Clean Uninstall**: Linux `.deb` (`DEBIAN/postrm`), Windows MSI (WiX `CustomAction`), and NSIS keep downloaded models across upgrades and automatically clean `models/` on uninstall without deleting clipboard history or config. On macOS/AppImage you can also remove models in Settings or run `clippy-slint --clean-models`.
- **Signing Notes**: Windows release builds bundle and PE-verify MSVC CRT (self-signed builds without an EV cert may trigger SmartScreen); macOS releases use Ad-Hoc signing (allow once in **System Settings → Privacy & Security**). See [apps/slint/README.md](apps/slint/README.md) for packaging details.

<details>
<summary>Tesseract 5 note for frozen v0.1.x (apps/legacy-tauri/) users only</summary>

The frozen `v0.1.x` line uses system Tesseract 5 for OCR (not required by v2.0.0+ Slint):

```bash
# Debian / Ubuntu
sudo apt install tesseract-ocr tesseract-ocr-chi-sim

# macOS (Homebrew)
brew install tesseract
```

</details>

---

## Self-Hosted Cloudflare Workers AI Gateway

Want high-quality multi-language AI translation using Cloudflare's free **10,000 Neurons/day** Workers AI quota (~**3,000 translations/day** on default `gemma4` or ~**3,800/day** on `glm`, plus 24-hour Edge Cache)? Deploy the zero-config OpenAI-compatible gateway in [`workers/cf-translate/`](workers/cf-translate/README.md):

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/51hhh/Clippy/tree/main/workers/cf-translate)

> [!IMPORTANT]
> Visiting your deployed Worker root URL (`GET /`) for the **first time** mints a unique random endpoint `https://<your-host>/s/clippy_.../v1` backed by Cloudflare's free SQLite Durable Object. Only its SHA-256 hash is stored — **the plaintext URL is shown once and hidden on refresh**, so copy it immediately (subsequent redeploys preserve it).

1. **Deploy Your Worker (pick one)**:
   - **Option A — Import repository (recommended)**: Fork `51hhh/Clippy` → Cloudflare Dashboard → **Workers & Pages → Create → Workers → Import a repository** → Production branch `main`, **Root directory** `workers/cf-translate`, Build command blank, Deploy command `npx wrangler deploy`, leave env vars/secrets empty → **Save and Deploy**.
   - **Option B — One-click button**: Click **Deploy to Cloudflare** above (if browser-side GitHub API rate limits reject the URL, use Option A).
   - **Option C — CLI**: `cd workers/cf-translate && npx wrangler login && npx wrangler deploy`.
2. **Optional Custom Domain**: Bind a Cloudflare-managed domain under Worker → **Settings → Domains & Routes → Add → Custom Domain** (e.g., `translate.yourdomain.com`) and keep the exact same `/s/clippy_.../v1` path.
3. **Connect Clippy & Dual-Engine Mode**: Open **Clippy Settings → Translation → OpenAI-compatible**, paste your random URL (leave **API Key** blank), click **Test & Fetch Models**, pick any preset card below, and save. When both **Local Offline (CTranslate2)** and **OpenAI-compatible** are enabled, Clippy always runs **Local Offline first** across Sidebar Preview, Text Workbench, and Image OCR Window, then switches the button to **Use Cloud** for instant one-click cloud refinement.

### Benchmarked Model Presets

| Alias (`Model`) | Workers AI Model ID | Highlights &amp; Estimated Daily Free Quota |
| --- | --- | --- |
| `auto` / `gemma4` | `@cf/google/gemma-4-26b-a4b-it` (thinking off) | **Recommended default**: ~1.2–2.4s, 256K ctx, best balance across literary tone &amp; tech/biomed terms (~3.3 Neurons/call, ~3,000/day) |
| `glm` / `eco` | `@cf/zai-org/glm-4.7-flash` (thinking off) | **Ultra quota / fallback**: <2s, 131K ctx, lowest cost &amp; reliable engineering terminology (~2.6 Neurons/call, ~3,800/day) |
| `sealion` / `gemma` | `@cf/aisingapore/gemma-sea-lion-v4-27b-it` | **Low-latency APAC**: steadiest ~0.8–1.3s latency across CJK &amp; SEA languages (~9.6 Neurons/call, ~1,040/day) |
| `qwen` / `pro` | `@cf/qwen/qwen3.8-27b` (thinking off) | **CJK &amp; terminology**: 262K ctx, top CJK prose polish &amp; cloud/biomed precision (~21 Neurons/call, ~475/day) |
| `gemma4-deep` / `literary` | `@cf/google/gemma-4-26b-a4b-it` (thinking on) | **Literary polish**: deeper reasoning over poetry, idioms &amp; irony (~12–25s, ~28 Neurons/call, ~355/day) |
| `mistral` / `eu` | `@cf/mistralai/mistral-small-3.1-24b-instruct` | **European &amp; long docs**: 128K ctx, steady FR/DE/ES &amp; technical prose (~10.4 Neurons/call, ~960/day) |

<details>
<summary>Token rotation, reset options &amp; live model benchmarking (npm run bench)</summary>

- **Reset / Rotate**:
  - Still have the old URL: `curl -X POST https://<host>/s/<old_token>/rotate`
  - Lost the old URL (preserves Custom Domain): Worker → **Settings → Variables and Secrets → Add** plaintext var `TOKEN_EPOCH` (e.g., `2`) → **Save and Deploy** → open `GET /` once to mint a fresh URL.
  - Full reset: delete and recreate the Worker in Cloudflare Dashboard.
- **Benchmark against your deployed Worker**:
  ```bash
  cd workers/cf-translate
  WORKER_URL="https://translate.yourdomain.com/s/clippy_.../v1" npm run bench
  ```
See [workers/cf-translate/README.md](workers/cf-translate/README.md) for complete operational docs.

</details>

---

## Build from Source and Quality Gates

Requires: Rust toolchain (pinned in `rust-toolchain.toml`), Node.js ≥ 22.12 (for release/UI contract tests), and platform native libraries.

```bash
# Ubuntu / Debian dependencies for Clippy v2.0 Slint (no libwebkit2gtk-4.1-dev required)
sudo apt install -y \
  build-essential pkg-config libfontconfig1-dev libfreetype6-dev \
  libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libxcb1-dev \
  libegl1-mesa-dev libgl1-mesa-dev libclang-dev libpipewire-0.3-dev \
  libpulse-dev libgbm-dev libdrm-dev patchelf

git clone https://github.com/51hhh/Clippy.git && cd Clippy
cargo run -p clippy-slint --release
```

```bash
# Full local quality gate (shared crates, Slint, dual workers, UI/release contracts, CF worker tests, shared Vitest & X11 regressions)
TMPDIR=/tmp ./scripts/ci-local.sh

# Frozen v0.1.x legacy maintenance check only:
./scripts/ci-local.sh --segment legacy --quick
```

Engineering docs: [CLAUDE.md](CLAUDE.md) · [AGENTS.md](AGENTS.md) · [Architecture](docs/architecture.md) · [CI/CD Gates](docs/CI.md) · [Windows Guide](docs/windows-development.md) · [Reference Guidance](docs/reference-project-guidance.md).

## Contributing, Credits & License

Issues and Pull Requests are welcome (see branch &amp; Conventional Commits rules in [AGENTS.md](AGENTS.md)).

- [Slint](https://slint.dev/) — Native desktop UI toolkit powering Clippy v2.0.0+
- [arboard](https://github.com/1Password/arboard) · [rusqlite](https://github.com/rusqlite/rusqlite) · [ashpd](https://github.com/bilelmoussaoui/ashpd) · [rxing](https://github.com/rxing-core/rxing) — Cross-platform clipboard, SQLite, XDG Portal &amp; barcode decoding
- ONNX Runtime · CTranslate2 — Powering on-demand offline PP-OCRv6 &amp; `en ↔ zh` translation
- [Tauri](https://tauri.app/) · [highlight.js](https://highlightjs.org/) · [marked](https://marked.js.org/) · [DOMPurify](https://github.com/cure53/DOMPurify) — Legacy v0.1.x stack (`apps/legacy-tauri/`)

Licensed under [MIT](LICENSE).
