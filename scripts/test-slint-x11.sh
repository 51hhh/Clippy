#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [[ $# -eq 0 ]]; then
  cargo build --locked -p clippy-slint --bin clippy-slint-qa --features qa-build
  set -- "${CARGO_TARGET_DIR:-target}/debug/clippy-slint-qa"
fi

renderer=${2:-winit-femtovg}
case "$renderer" in
  auto) renderer_env=(-u SLINT_BACKEND) ;;
  winit-femtovg|winit-skia-software) renderer_env=("SLINT_BACKEND=$renderer") ;;
  *) printf 'Unsupported Slint X11 test renderer %s\n' "$renderer" >&2; exit 2 ;;
esac

runtime_dir="$(mktemp -d)"
trap 'rm -rf -- "$runtime_dir"' EXIT
run_fixture() {
  env -u DISPLAY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u XAUTHORITY -u DBUS_SESSION_BUS_ADDRESS \
    -u XDG_CURRENT_DESKTOP "${renderer_env[@]}" XDG_RUNTIME_DIR="$runtime_dir" XDG_SESSION_TYPE=x11 \
    LANGUAGE=en LC_ALL=C.UTF-8 GDK_BACKEND=x11 NO_AT_BRIDGE=1 \
    xvfb-run -a -s '-screen 0 1280x800x24 -nolisten tcp' \
    dbus-run-session -- timeout --kill-after=5s 90s /usr/bin/python3 "$@"
}

run_fixture scripts/qa/slint-x11.py "$1"
run_fixture scripts/qa/slint-longshot-x11.py "$1"
SLINT_SCALE_FACTOR=1.25 run_fixture scripts/qa/slint-window-pick-x11.py "$1"
SLINT_SCALE_FACTOR=1.25 run_fixture scripts/qa/slint-desktop-x11.py "$1"
SLINT_SCALE_FACTOR=1 run_fixture scripts/qa/slint-code-scan-x11.py "$1"
SLINT_SCALE_FACTOR=1 run_fixture scripts/qa/slint-capture-scan-x11.py "$1"
SLINT_SCALE_FACTOR=1.25 run_fixture scripts/qa/slint-capture-scan-x11.py "$1"
SLINT_SCALE_FACTOR=1 run_fixture scripts/qa/slint-capture-output-x11.py "$1"
SLINT_SCALE_FACTOR=1 run_fixture scripts/qa/slint-viewer-revisions-x11.py "$1"
