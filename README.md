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
  - Code highlighting — auto-detects 21 languages via highlight.js
  - Markdown rendering — scoring-based detection with GFM support
  - HTML safe render — DOMPurify-sanitized rich text preview
  - Image preview — inline PNG with resolution info
- **Instant search** — SQLite FTS5 full-text search, millisecond results
- **Floating panel** — Borderless popup, global hotkey toggle, auto-hide on blur
- **Keyboard-driven** — Full keyboard navigation with vim-style keys (WASD)
- **Codec toolbox** — Base64/URL/HTML/Unicode/Hex/ROT13, MD5/SHA, JSON/JWT/URL parsing, timestamps and number bases
- **Global shortcuts** — X11 (`tauri-plugin-global-shortcut`) + Wayland (XDG Portal / gsettings)
- **Automatic paste** — X11 restores the previous target window; Wayland reuses a persistent RemoteDesktop Portal session and falls back to copy-only when unavailable
- **Screenshot workflow** — One frozen overlay does everything: click empty space for the whole screen, click a window to grab it, or drag a free area; the full toolbar sits next to the selection and the selection stays re-framable; the check mark copies the cropped and annotated image straight to the clipboard
- **Annotation** — 16 tools in three groups (select/draw/effects) with image adjustments, undo/redo and a single-canvas export, shared by the overlay and Pin windows
- **Editable PNG projects** — Saves a flattened preview together with the canonical source and edit operations in one PNG; drag that project PNG onto the main window to continue editing, while ordinary images continue to enter through the clipboard automatically
- **Translation** — Dual-engine translation: local offline **CTranslate2** (`en ↔ zh` Argos models downloaded on demand) plus any **OpenAI-compatible** endpoint (cloud LLMs, loopback Ollama, or the bundled [Cloudflare Workers AI gateway](workers/cf-translate/README.md)), with automatic language detection, priority-ordered bidirectional swapping, system keychain secrets, timeout/retry, and sensitive-content protection
- **6 themes** — Light, Dark, Nord, Solarized, Rose, Midnight
- **Favorites** — Pin clips to a dedicated tab, immune to history cleanup
- **Auto update** — Built-in updater via GitHub Releases
- **i18n** — English and Simplified Chinese

## Install

Grab the latest Linux `.deb`/`.AppImage`, Windows NSIS/MSI, or macOS Intel/Apple Silicon DMG from [Releases](https://github.com/51hhh/Clippy/releases/latest).

```bash
# Debian / Ubuntu
sudo dpkg -i clippy_*.deb

# AppImage
chmod +x Clippy_*.AppImage && ./Clippy_*.AppImage
```

**OCR in the v2.0.0 Slint packages** bundles the `clippy-ocr-worker` runtime (ONNX Runtime CPU); PP-OCRv6 Small models (`~38 MB`) can be downloaded on demand in Settings into the fixed user model directory (preserved on upgrade, cleaned on uninstall). See the [Slint guide](apps/slint/README.md) for details.

**OCR in v0.1.x and Slint source builds without the bundled models** uses Tesseract 5. On Linux, the app provides an Install button. On other platforms it shows the manual installation command.

```bash
# Debian / Ubuntu
sudo apt install tesseract-ocr tesseract-ocr-chi-sim

# macOS (Homebrew; MacPorts is also supported)
brew install tesseract
```

On Windows, install a current Tesseract 5 build, then restart Clippy. Clippy checks `CLIPPY_TESSERACT_PATH`, a future bundled sidecar, the process `PATH`, and conventional Linux/macOS/Windows install locations in that order. Without Tesseract, Clippy works normally and only OCR is unavailable.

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

Requires: Rust toolchain, Node.js ≥ 22.12, Tauri v2 system dependencies.

```bash
sudo apt install -y \
  libwebkit2gtk-4.1-dev build-essential curl wget file \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev pkg-config xdg-utils

cargo install tauri-cli --version "^2"

git clone https://github.com/51hhh/Clippy.git && cd Clippy
cd apps/legacy-tauri/frontend && npm install && cd ../../..
cargo tauri build --config apps/legacy-tauri/native/tauri.ci.conf.json
```

Output: `target/release/bundle/`

> **Tip**: The local-build overlay disables updater signing, so no release private key is required. Official release builds use the base config plus `TAURI_SIGNING_PRIVATE_KEY`. If the pre-built deb doesn't work on your distro (e.g. system library mismatch), building from source ensures full compatibility with your system.

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Framework | Slint 1.19.0 (v2.0.0+); Tauri 2.12.4 (v0.1.x legacy) |
| Backend | Rust — arboard, rusqlite, sha2, image, ashpd |
| Frontend | Vanilla HTML / CSS / JS (ES Modules) |
| Preview | highlight.js · marked · DOMPurify |
| Database | SQLite + FTS5 |
| Build | Vite (multi-page) |

## Architecture

See [docs/architecture.md](docs/architecture.md) for current ownership, capture/Pin/translation flows, and platform boundaries.

Reference-project findings and integration boundaries are summarized in [docs/reference-project-guidance.md](docs/reference-project-guidance.md).

```mermaid
flowchart LR
    CB["System Clipboard"]
    CW["ClipboardWatcher\n(text → HTML → image)"]
    DB[("SQLite + FTS5")]
    BE["Rust Backend\n(Tauri IPC)"]
    FE["Frontend\n(list + preview)"]
    TRAY["System Tray"]
    TMUX["tmux copy-mode"]
    TW["TmuxWatcher\n(inotify)"]

    CB -- "poll 500ms" --> CW
    CW -- "SHA-256 dedup" --> DB
    CW -- "emit event" --> FE
    TMUX -- "copy-pipe-and-cancel" --> TW
    TW -- "inotify CLOSE_WRITE" --> DB
    TW -- "emit event" --> FE
    FE -- "invoke" --> BE
    BE -- "query / write" --> DB
    TRAY -- "toggle / settings" --> BE
    FE -- "select_clip" --> CB
```

## Project Structure

```
apps/legacy-tauri/frontend/   # Legacy Tauri frontend (v0.1.x)
├── index.html                # Main panel (list + preview)
├── settings.html             # Settings window
├── js/
│   ├── api.ts                # Typed Tauri IPC wrapper (sole boundary)
│   ├── ipc-types.ts          # Rust serde payload contracts
│   ├── app.js                # Entry + keyboard routing
│   ├── clipboard-react-facade.js # Stable facade for the React list
│   ├── preview-panel.js      # Preview state/detection dispatcher
│   ├── preview/              # Code, metadata, format, content and crypto renderers
│   ├── search-bar.js         # Search UI
│   └── settings.js           # Settings logic
├── react/main/               # List state, virtualization and row rendering
├── styles/                   # CSS
└── i18n/                     # en, zh-CN

apps/legacy-tauri/native/src/                # Rust backend
├── lib.rs                    # App init + plugin setup
├── commands.rs               # AppState + compatibility re-exports
├── commands/                 # Clipboard, settings, tmux, capture, OCR, URL commands
├── clipboard_watcher.rs      # Clipboard polling thread
├── storage.rs                # SQLite/FTS5 core and search
├── storage/                  # Maintenance, stats, URL cache and storage tests
├── config.rs                 # JSON config
├── models.rs                 # Data models
├── gsettings_shortcuts.rs    # Wayland shortcut support
├── tray_icon.rs              # Themed tray icon
├── paste/                    # X11, Wayland Portal and copy-only coordinator
├── capture/                  # CaptureSession and monitor overlays
├── pin/                      # Unified PinManager and window lifecycle
└── translation/              # Providers, errors, request IDs and keyring secrets

apps/slint/                   # Native Slint application (v2.0.0+)
├── src/main.rs               # Rust entrypoint
├── ui/                       # Slint components
└── slint-project.json        # Language edition and main UI
```

## Development

```bash
cd apps/legacy-tauri/frontend && npx tauri dev --config ../native/tauri.conf.json
cargo run -p clippy-slint                    # Native v2.0 Slint app
cd apps/legacy-tauri/native && cargo check --all-targets     # Compile check
cd apps/legacy-tauri/native && cargo test                   # Unit tests
cd apps/legacy-tauri/native && cargo clippy --all-targets -- -D warnings  # Lint
cd apps/legacy-tauri/frontend && npx vitest run # Frontend tests
./scripts/ci-local.sh                        # Full local gate + DOM/Xvfb smoke
```

## Contributing

Contributions welcome. Please open an issue first to discuss changes.

1. Fork → branch (`git checkout -b feat/my-feature`)
2. Commit (`git commit -m 'feat: add feature'`)
3. Push → Pull Request

## Credits

- [Tauri](https://tauri.app/) — Smaller, faster, more secure desktop apps
- [Slint](https://slint.dev/) — Native UI toolkit powering Clippy v2.0.0+
- [arboard](https://github.com/1Password/arboard) — Cross-platform clipboard
- [rusqlite](https://github.com/rusqlite/rusqlite) — SQLite for Rust
- [ashpd](https://github.com/bilelmoussaoui/ashpd) — XDG Portal bindings
- [highlight.js](https://highlightjs.org/) — Syntax highlighting
- [marked](https://marked.js.org/) — Markdown parser
- [DOMPurify](https://github.com/cure53/DOMPurify) — HTML sanitizer

## License

[MIT](LICENSE)
