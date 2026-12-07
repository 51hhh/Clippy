#!/usr/bin/env bash
# 为 cargo-packager 生成的 .deb 注入 postrm 脚本：
#   - 升级 / 中止场景（upgrade / failed-upgrade / abort-*）：保持退出并保留已下载模型；
#   - 卸载 / 清除场景（remove / purge）：清理对应命名空间下的 models/ 目录，绝不触碰数据库与 config.json。
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "用法: $0 <deb-path> <data-namespace>" >&2
  exit 2
fi

deb_path=$1
namespace=$2

if [ ! -f "$deb_path" ]; then
  echo "找不到 deb 文件: $deb_path" >&2
  exit 1
fi
if [ -z "$namespace" ] || [[ "$namespace" == *"/"* ]]; then
  echo "非法的数据命名空间: $namespace" >&2
  exit 1
fi

work_dir=$(mktemp -d)
trap 'rm -rf -- "$work_dir"' EXIT

dpkg-deb -R "$deb_path" "$work_dir"

cat > "$work_dir/DEBIAN/postrm" <<EOF
#!/bin/sh
set -eu

case "\${1:-}" in
  remove|purge)
    ;;
  *)
    exit 0
    ;;
esac

clean_user_models() {
  home_dir="\$1"
  [ -n "\$home_dir" ] || return 0
  target="\$home_dir/.local/share/$namespace/models"
  if [ -d "\$target" ]; then
    rm -rf -- "\$target"
  fi
}

invoking_user="\${SUDO_USER:-}"
if [ -z "\$invoking_user" ] && [ -n "\${PKEXEC_UID:-}" ] && command -v getent >/dev/null 2>&1; then
  invoking_user=\$(getent passwd "\$PKEXEC_UID" | cut -d: -f1 || true)
fi

if [ -n "\$invoking_user" ] && command -v getent >/dev/null 2>&1; then
  user_home=\$(getent passwd "\$invoking_user" | cut -d: -f6 || true)
  clean_user_models "\$user_home"
else
  for dir in /home/* /root; do
    [ -d "\$dir" ] && clean_user_models "\$dir"
  done
fi

exit 0
EOF

chmod 0755 "$work_dir/DEBIAN/postrm"
repacked="$work_dir/repacked.deb"
dpkg-deb -b "$work_dir" "$repacked" >/dev/null
mv -f -- "$repacked" "$deb_path"
