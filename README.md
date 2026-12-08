<p align="center">
  <img src="docs/banner.png" alt="Clippy Banner" width="600">
</p>

<p align="center">
  <strong>A lightweight, blazing-fast cross-platform clipboard manager</strong>
</p>

<p align="center">
  <a href="https://github.com/51hhh/Clippy/actions/workflows/build.yml">
    <img src="https://github.com/51hhh/Clippy/actions/workflows/build.yml/badge.svg" alt="CI">
  </a>
  <a href="https://github.com/51hhh/Clippy/releases/latest">
    <img src="https://img.shields.io/github/v/release/51hhh/Clippy?color=blue" alt="Release">
  </a>
  <a href="https://github.com/51hhh/Clippy/blob/main/LICENSE">
    <img src="https://img.shields.io/github/license/51hhh/Clippy" alt="License">
  </a>
  <a href="https://github.com/51hhh/Clippy/releases">
    <img src="https://img.shields.io/github/downloads/51hhh/Clippy/total" alt="Downloads">
  </a>
</p>

<p align="center">
  <a href="README.md">English</a> | <a href="docs/README.zh-CN.md">中文</a>
</p>

---

Clippy lives in your system tray, watches the clipboard in the background, and lets you search and recall anything you've copied — text, HTML, images — with a single hotkey.

Clippy v2.0.0 uses **Slint 1.19.0 + Rust** for a native desktop experience (with the legacy v0.1.x **Tauri 2.12.4** maintenance line preserved under `apps/legacy-tauri/`). No Electron.

## Screenshots

<table>
  <tr>
    <td align="center"><img src="docs/image1.png" width="300"><br><sub>Clipboard list</sub></td>
    <td align="center"><img src="docs/image4.png" width="500"><br><sub>Code preview with syntax highlighting</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/image2.png" width="300"><br><sub>Settings &amp; themes</sub></td>
    <td align="center"><img src="docs/image3.png" width="500"><br><sub>Image preview + settings</sub></td>
  </tr>
</table>

## Features

- **Multi-type clipboard** — Captures text, HTML, and images with SHA-256 deduplication
- **tmux integration** — Captures tmux copy-mode via `copy-pipe-and-cancel`, inotify-driven instant detection, and restores the user's original bindings when disabled
- **Rich text preview** — Press `Tab` to open the preview panel:
  - Code highlighting — pure Rust tokenizer supporting 21 languages
  - Markdown rendering — scoring-based detection with GFM tables, lists, and code blocks
  - Safe HTML preview — sanitized rich-text rendering with URL metadata lookup
  - Image preview — inline PNG with resolution info and one-click viewer/editor
- **Instant search** — SQLite FTS5 full-text search with sensitive items isolated from FTS indices
- **Floating panel** — Borderless native Slint popup, global hotkey toggle, auto-hide on blur
- **Keyboard-driven** — Full keyboard navigation with vim-style keys (`WASD`), shortcuts, and Launcher (`Ctrl/Cmd+K`)
- **Codec toolbox** — Standalone `CodecWindow` (`~`) with 21 transforms (Base64/URL/HTML/Unicode/Hex/ROT13, MD5/SHA, JSON/JWT/URL parsing, timestamps, number bases) and smart format suggestions
- **Global shortcuts** — X11 / Windows / macOS native hotkeys (`global-hotkey`) + Wayland (XDG GlobalShortcuts Portal / GNOME gsettings)
- **Automatic paste** — X11 restores the previous target window; Wayland reuses a persistent RemoteDesktop Portal session and falls back to copy-only when unavailable
- **Screenshot & Recording workflow** — One frozen overlay does everything: click empty space for the whole screen, click a window to grab it, or drag a free area; plus 4-way auto longshot scrolling, QR/barcode scanning (`rxing`), and VP9 + Opus dual-source region recording with native playback
- **Pin & Annotation** — Unified Pin workspaces and Canvas editor with 16+ tools, image adjustments, undo/redo, pixel effects, and single-canvas export
- **Editable PNG projects** — Saves a flattened preview with SQLite-managed source & revision history (and legacy self-contained project PNG import); dragging an edited PNG back onto Clippy resumes editing
- **Offline OCR & Translation** — Runtime-bundled **PP-OCRv6 Small** (`clippy-ocr-worker`) with on-demand model download, plus dual-engine translation: local offline **CTranslate2** (`en ↔ zh` Argos models) and any **OpenAI-compatible** endpoint (cloud LLMs, loopback Ollama, or the bundled [Cloudflare Workers AI gateway](workers/cf-translate/README.md)) with automatic language detection, priority-ordered bidirectional swapping, system keychain secrets, and sensitive-content protection
- **6 themes** — Light, Dark, Nord, Solarized, Rose, Midnight synced live across all open windows
- **Favorites** — Pin clips to a dedicated tab, immune to history cleanup
- **Auto update** — Built-in updater with minisign verification via GitHub Releases
- **i18n** — English and Simplified Chinese with live switching

## Install

Grab the latest Linux `.deb`/`.AppImage`, Windows NSIS/MSI, or macOS Intel/Apple Silicon DMG from [Releases](https://github.com/51hhh/Clippy/releases/latest).

```bash
# Debian / Ubuntu
sudo dpkg -i clippy_*.deb

# AppImage
chmod +x Clippy_*.AppImage && ./Clippy_*.AppImage
```

**OCR & Offline Translation in v2.0.0 Slint packages** follow a `runtime-only` model: packages bundle `clippy-ocr-worker` (ONNX Runtime CPU runtime) and `clippy-translate-worker` (CTranslate2 runtime), while PP-OCRv6 Small models (`~38 MB`) and Argos `en ↔ zh` models are downloaded on demand in Settings with SHA-256 verification into the fixed user model directory (preserved on upgrade, cleaned on uninstall). See the [Slint guide](apps/slint/README.md) for details.

**OCR in the frozen v0.1.x legacy line** (`apps/legacy-tauri/`) uses system Tesseract 5:
```bash
# Debian / Ubuntu
sudo apt install tesseract-ocr tesseract-ocr-chi-sim

# macOS (Homebrew; MacPorts is also supported)
brew install tesseract
```
*(Without Tesseract, `v0.1.x` legacy works normally with OCR unavailable; v2.0.0 Slint packages do not depend on Tesseract or Python.)*

## Self-Hosted Cloudflare Workers AI Translation Gateway

Want high-quality, multi-language AI translation using Cloudflare's free **10,000 Neurons/day** Workers AI quota (~3,000 translations/day with `gemma4`, or ~3,800/day with `glm`)? Deploy the standalone OpenAI-compatible gateway in [`workers/cf-translate/`](workers/cf-translate/README.md):

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/51hhh/Clippy/tree/main/workers/cf-translate)

### Setup: Create Your Own Worker & Connect Clippy

1. **Create your Worker from this repository** (choose one):
   - **Option A — Import a repository (recommended)**: Fork `51hhh/Clippy` → Cloudflare Dashboard → **Workers & Pages → Create → Workers → Import a repository** → set **Production branch** `main`, **Root directory** `workers/cf-translate`, **Build command** blank, **Deploy command** `npx wrangler deploy`, and leave all env vars/secrets empty → **Save and Deploy**.
   - **Option B — One-click button**: Click **Deploy to Cloudflare** above (no env vars or model lock-in needed). *(If the deploy page rejects the URL due to browser-side GitHub API rate limits, use Option A.)*
   - **Option C — CLI**: `cd workers/cf-translate && npx wrangler login && npx wrangler deploy`.
2. **Copy your one-time random URL**:
   - Visit your Worker root URL (`https://<your-worker>.workers.dev/`) **once**; it mints a unique random connection URL (`https://<your-worker>.workers.dev/s/clippy_.../v1`) using Cloudflare's free SQLite Durable Object (`GatewayState`).
   - **Important notices**:
     - The plaintext URL is **shown only once** on that first visit (only its SHA-256 hash is stored); refresh hides it permanently.
     - Subsequent auto-deploys / code syncs **preserve** your random link.
     - **How to reset in Cloudflare**:
       - If you still have the old URL: `curl -X POST https://<host>/s/<old_token>/rotate`.
       - If you lost the old URL (recommended — preserves Custom Domain): Cloudflare Dashboard → Worker → **Settings → Variables and Secrets → Add** plaintext variable **`TOKEN_EPOCH`** (e.g. `2`) → **Save and Deploy** → open `GET /` once to mint a new link.
       - Full reset: delete and recreate the Worker in Cloudflare Dashboard (**Settings → Delete**).
3. **Optional Custom Domain (for Mainland China access)**:
   - Since `*.workers.dev` is typically unreachable directly from Mainland China, bind a domain hosted on Cloudflare DNS via Worker → **Settings → Domains & Routes → Add → Custom Domain** (e.g. `translate.yourdomain.com`).
   - Once Active (~1–2 min, automatic DNS & SSL), keep the same `/s/clippy_.../v1` path and replace only the host: `https://translate.yourdomain.com/s/clippy_.../v1`.
4. **Configure in Clippy & Use Dual-Engine Mode (Local first, click again for Cloud)**:
   - Open **Clippy Settings → Translation**: set **Provider** to **OpenAI-compatible**, paste your random link into **Endpoint** (leave **API Key** blank), click **Test & Fetch Models**, pick any preset card (`gemma4` default, `glm`, `sealion`, `qwen`, `gemma4-deep`, `mistral`) or custom `@cf/...` ID, set **Alternate Languages** (e.g. `1: zh`, `2: en`), enable it, and **Save provider settings**.
   - When both **Local Offline (CTranslate2)** and **OpenAI-compatible** are enabled, Clippy always runs **Local Offline** first across **Clipboard Side Preview** (text & image OCR + `Ctrl+Enter`), **Text Tools Workbench**, and the **Image OCR Window**, then turns the button into **Use Cloud** / **Cloud Translate Line|Paragraph** so a single extra click re-translates via Cloud AI.

### Supported Model Aliases & Benchmarking

| Alias | Workers AI Model ID | Highlights |
|---|---|---|
| `auto` / `gemma4` | `@cf/google/gemma-4-26b-a4b-it` (thinking off) | **Recommended default**: ~1.2–2.4s, 256K ctx, best balance across literary tone & tech/biomed terms (~3.3 Neurons/call, ~3,000/day) |
| `glm` / `eco` | `@cf/zai-org/glm-4.7-flash` (thinking off) | **Ultra Quota / Fallback**: <2s, highest free daily quota & accurate tech terms (~2.6 Neurons/call, ~3,800/day) |
| `sealion` / `gemma` | `@cf/aisingapore/gemma-sea-lion-v4-27b-it` | **Low Latency**: steadiest 0.8–1.3s APAC/CJK speed (~9.6 Neurons/call, ~1,040/day) |
| `qwen` / `pro` | `@cf/qwen/qwen3.8-27b` (thinking off) | **CJK & Terms**: 262K ctx, top CJK prose polish & SRE/biomed terminology (~21 Neurons/call, ~475/day) |
| `gemma4-deep` / `literary` | `@cf/google/gemma-4-26b-a4b-it` (thinking on) | **Literary Polish**: deeper reasoning over poetry, irony & idioms (~12–25s, ~28 Neurons/call) |
| `mistral` / `eu` | `@cf/mistralai/mistral-small-3.1-24b-instruct` | **European & Long Docs**: 128K ctx, steady French/German/Spanish & tech prose (~10.4 Neurons/call) |

Run live comparisons across models with your Cloudflare account or deployed Worker:
```bash
cd workers/cf-translate
CLOUDFLARE_ACCOUNT_ID=... CLOUDFLARE_API_TOKEN=... npm run bench
# Or directly with your single deployed Worker URL:
WORKER_URL="https://clippy-translate.<your-subdomain>.workers.dev/s/clippy_.../v1" npm run bench
```

## Build from Source

Requires: Rust toolchain (pinned in `rust-toolchain.toml`), Node.js ≥ 22.12 (for release/contract scripts), and native system libraries.

```bash
# Ubuntu / Debian build dependencies for Clippy v2.0.0 Slint
sudo apt install -y \
  build-essential pkg-config libfontconfig1-dev libfreetype6-dev \
  libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libxcb1-dev \
  libegl1-mesa-dev libgl1-mesa-dev libclang-dev libpipewire-0.3-dev \
  libpulse-dev libgbm-dev libdrm-dev patchelf

git clone https://github.com/51hhh/Clippy.git && cd Clippy
cargo run -p clippy-slint --release
```

For full QA/release packaging instructions (including `clippy-ocr-worker`, `clippy-translate-worker`, and `cargo-packager`), see [apps/slint/README.md](apps/slint/README.md). *(To build the frozen v0.1.x Tauri maintenance line under `apps/legacy-tauri/`, install `libwebkit2gtk-4.1-dev` / Tauri v2 dependencies and run `./scripts/ci-local.sh --segment legacy`.)*

## Tech Stack

| Layer | Technology |
|-------|-----------|
| UI Framework | Slint 1.19.0 + FemtoVG / Skia Software (v2.0.0+); Tauri 2.12.4 + WebView (`v0.1.x` legacy) |
| Core & Platform | Rust — `arboard`, `rusqlite`, `sha2`, `image`, `rxing`, `ashpd`, `global-hotkey` |
| Workers & AI | `clippy-ocr-worker` (ONNX Runtime CPU / PP-OCRv6), `clippy-translate-worker` (CTranslate2), optional [Cloudflare Workers AI gateway](workers/cf-translate/README.md) |
| Storage | SQLite + FTS5 (standalone FTS5 index excluding sensitive entries) |
| Packaging | Cargo workspace + `cargo-packager` (`deb`, `AppImage`, `NSIS`, `MSI`, `DMG`) |

## Architecture

See [docs/architecture.md](docs/architecture.md) for current ownership, capture/Pin/translation flows, and platform boundaries.

Reference-project findings and integration boundaries are summarized in [docs/reference-project-guidance.md](docs/reference-project-guidance.md).

```mermaid
flowchart LR
    CB["System Clipboard"]
    CW["ClipboardWatcher\n(text → HTML → image)"]
    DB[("SQLite + FTS5\n(non-sensitive FTS)")]
    CORE["Clippy Core & Platform\n(crates/*)"]
    SLINT["Slint Native UI\n(apps/slint)"]
    OCRW["clippy-ocr-worker\n(PP-OCRv6 ONNX)"]
    TRW["clippy-translate-worker\n(CTranslate2 / Cloud AI)"]
    TRAY["System Tray & Hotkeys"]
    TMUX["tmux copy-mode"]
    TW["TmuxWatcher\n(inotify)"]

    CB -- "poll 500ms" --> CW
    CW -- "SHA-256 dedup" --> DB
    TMUX -- "copy-pipe-and-cancel" --> TW
    TW -- "inotify CLOSE_WRITE" --> DB
    DB <--> CORE
    CORE <--> SLINT
    SLINT <--> OCRW
    SLINT <--> TRW
    TRAY -- "toggle / settings" --> SLINT
    CORE -- "select_clip / paste" --> CB
```

## Project Structure

```
apps/slint/                     # Primary v2.0.0+ Slint native desktop app
├── src/
│   ├── bin/                    # clippy-slint.rs & clippy-slint-qa.rs
│   ├── lib.rs / app.rs         # Event loop, tray, hotkeys & state coordination
│   └── app/                    # Clipboard, capture, longshot, recording, pins, settings, vision, tools
├── ui/                         # Slint components & 12 windows/bars (*.slint)
├── i18n/                       # Gettext PO translations (zh-CN)
└── Packager*.toml              # Production & QA installer manifests

apps/ocr-worker/                # Standalone PP-OCRv6 worker (ONNX Runtime CPU)
apps/translate-worker/          # Standalone offline translation worker (CTranslate2 / ct2rs)
workers/cf-translate/           # Optional OpenAI-compatible Cloudflare Workers AI gateway
crates/                         # UI-agnostic shared Rust crates (10 crates)
├── clippy-{core,platform,storage,capture,media}/
└── clippy-{vision,ocr-protocol,translate,update,private-files}/

apps/legacy-tauri/              # Frozen v0.1.x Tauri v2 + ES Module/React maintenance line
```

## Development

```bash
cargo run -p clippy-slint                                         # Run v2.0 Slint native app
cargo test --locked -p clippy-core -p clippy-platform -p clippy-storage -p clippy-slint -- --test-threads=1
cargo clippy --locked -p clippy-slint --all-targets -- -D warnings
node --test scripts/slint-release.test.mjs scripts/check-slint-ui-contracts.test.mjs workers/cf-translate/test/worker.test.mjs
TMPDIR=/tmp ./scripts/ci-local.sh                                 # Full local gate (core + Slint + X11 regressions)
./scripts/ci-local.sh --segment legacy --quick                    # Frozen v0.1.x legacy check
```

## Contributing

Contributions welcome. Please open an issue first to discuss changes.

1. Fork → branch (`git checkout -b feat/my-feature`)
2. Commit (`git commit -m 'feat: add feature'`)
3. Push → Pull Request

## Credits

- [Slint](https://slint.dev/) — Native UI toolkit powering Clippy v2.0.0+
- [arboard](https://github.com/1Password/arboard) — Cross-platform clipboard
- [rusqlite](https://github.com/rusqlite/rusqlite) — SQLite for Rust
- [ashpd](https://github.com/bilelmoussaoui/ashpd) — XDG Portal bindings
- [Tauri](https://tauri.app/) · [highlight.js](https://highlightjs.org/) · [marked](https://marked.js.org/) · [DOMPurify](https://github.com/cure53/DOMPurify) — Legacy v0.1.x stack (`apps/legacy-tauri/`)

## License

[MIT](LICENSE)
