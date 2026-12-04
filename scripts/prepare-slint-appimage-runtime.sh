#!/usr/bin/env bash
set -euo pipefail

runtime_url=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
runtime_sha256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
# cargo-packager 0.11.8 下载 AppRun-x86_64 后只设置 0764 权限，在 umask 0022 下复制进 AppDir
# 会变成 0744，新版 appimagetool 会因缺少组/其他用户执行位拒绝打包；按固定摘要预置为 0755 后 packager 会直接复用。
apprun_url=https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64
apprun_sha256=f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f

download_verified() {
  local url=$1
  local sha256=$2
  local dest=$3
  local mode=$4
  local directory
  directory=$(dirname -- "$dest")
  mkdir -p -- "$directory"

  if [[ -f "$dest" ]]; then
    printf '%s  %s\n' "$sha256" "$dest" | sha256sum --check >&2
  else
    local download
    local status=""
    download=$(mktemp "$directory/.appimage-download.XXXXXXXX")
    if ! status=$(curl --fail --location --silent --show-error --output "$download" \
      --write-out '%{http_code}' "$url"); then
      if [[ "$status" != "618" ]]; then
        rm -f -- "$download"
        exit 1
      fi
      # 重新申请 Release 的临时下载地址，继续使用同一个固定资产。
      printf 'GitHub returned HTTP 618. Requesting a fresh AppImage asset URL.\n' >&2
      if ! curl --fail --location --silent --show-error --output "$download" \
        "$url?clippy-retry=$(date +%s%N)"; then
        rm -f -- "$download"
        exit 1
      fi
    fi
    if ! printf '%s  %s\n' "$sha256" "$download" | sha256sum --check >&2; then
      rm -f -- "$download"
      exit 1
    fi
    mv -- "$download" "$dest"
  fi

  chmod "$mode" -- "$dest"
}

mkdir -p -- "${1:?Provide the AppImage runtime directory}"
directory=$(cd -- "$1" && pwd -P)
runtime="$directory/appimage-runtime-20251108-x86_64"
download_verified "$runtime_url" "$runtime_sha256" "$runtime" 0755

cache_root="$HOME/.cache"
if [[ "${XDG_CACHE_HOME:-}" == /* ]]; then
  cache_root="$XDG_CACHE_HOME"
fi
packager_appimage_dir="$cache_root/.cargo-packager/AppImage"
mkdir -p -- "$packager_appimage_dir"
download_verified "$apprun_url" "$apprun_sha256" "$packager_appimage_dir/AppRun-x86_64" 0755

printf 'LDAI_RUNTIME_FILE=%s\n' "$runtime"
