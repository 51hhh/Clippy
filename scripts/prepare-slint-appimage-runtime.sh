#!/usr/bin/env bash
set -euo pipefail

url=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
sha256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
mkdir -p -- "${1:?Provide the AppImage runtime directory}"
directory=$(cd -- "$1" && pwd -P)
runtime="$directory/appimage-runtime-20251108-x86_64"

if [[ -f "$runtime" ]]; then
  printf '%s  %s\n' "$sha256" "$runtime" | sha256sum --check >&2
else
  download=$(mktemp "$directory/.appimage-runtime.XXXXXXXX")
  trap 'rm -f -- "$download"' EXIT
  if ! status=$(curl --fail --location --silent --show-error --output "$download" \
    --write-out '%{http_code}' "$url"); then
    [[ "$status" == 618 ]] || exit 1
    # 重新申请 Release 的临时下载地址，继续使用同一个固定资产。
    printf 'GitHub returned HTTP 618. Requesting a fresh AppImage runtime URL.\n' >&2
    curl --fail --location --silent --show-error --output "$download" \
      "$url?clippy-retry=$(date +%s%N)"
  fi
  printf '%s  %s\n' "$sha256" "$download" | sha256sum --check >&2
  mv -- "$download" "$runtime"
fi

printf 'LDAI_RUNTIME_FILE=%s\n' "$runtime"
