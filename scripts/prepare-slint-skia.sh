#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
archive=skia-binaries-30669978c3f39a73e8a7-x86_64-unknown-linux-gnu-ganesh-gl-jpegd-jpege-pdf-vulkan.tar.gz
sha256=6e3dbc01dd725d31598513f24a3eb4cdd161eaf7530d355839f4447f01f94fbc
mkdir -p -- "${1:?Provide the Skia archive directory}"
directory=$(cd -- "$1" && pwd -P)
file="$directory/$archive"

if [[ -f "$file" ]]; then
  printf '%s  %s\n' "$sha256" "$file" | sha256sum --check >&2
else
  download=$(mktemp "$directory/.skia.XXXXXXXX")
  trap 'rm -f -- "$download"' EXIT
  curl --fail --location --silent --show-error --retry 2 --output "$download" \
    "https://github.com/rust-skia/skia-binaries/releases/download/0.157.0/$archive"
  printf '%s  %s\n' "$sha256" "$download" | sha256sum --check >&2
  mv -- "$download" "$file"
fi

license_dir="$root/target/packager/slint-skia"
mkdir -p -- "$license_dir"
tar -xOf "$file" skia-binaries/LICENSE_SKIA > "$license_dir/LICENSE-Skia.txt"
printf 'SKIA_BINARIES_URL=file://%s\n' "$file"
