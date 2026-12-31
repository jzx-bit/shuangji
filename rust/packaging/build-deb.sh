#!/usr/bin/env bash
set -euo pipefail

binary=$(realpath "$1")
version=$2
output=$(realpath -m "$3")
repo=$(cd "$(dirname "$0")/../.." && pwd)

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
[[ $(dpkg --print-architecture) == amd64 ]]
[[ $("$binary" --version) == "plan $version" ]]

package=$(mktemp -d)
trap 'rm -rf -- "$package"' EXIT
install -d "$package/DEBIAN" "$package/usr/bin" "$package/usr/share/applications"
install -d "$package/usr/share/icons/hicolor/256x256/apps" "$package/usr/share/doc/plan/examples"
install -m 0755 "$binary" "$package/usr/bin/plan"
install -m 0644 "$repo/rust/packaging/io.github.jzxbit.plan.desktop" "$package/usr/share/applications/"
install -m 0644 "$repo/rust/assets/plan-logo.png" \
    "$package/usr/share/icons/hicolor/256x256/apps/io.github.jzxbit.plan.png"
install -m 0644 "$repo/LICENSE" "$package/usr/share/doc/plan/copyright"
install -m 0644 "$repo/rust/assets/heading-OFL.txt" "$package/usr/share/doc/plan/"
install -m 0755 "$repo/rust/backup/plan-git-backup" "$package/usr/share/doc/plan/examples/"
install -m 0644 "$repo"/rust/backup/plan-git-backup.{service,timer} "$package/usr/share/doc/plan/examples/"

cat > "$package/DEBIAN/control" <<EOF
Package: plan
Version: $version
Section: office
Priority: optional
Architecture: amd64
Maintainer: jzx-bit <jzx-bit@users.noreply.github.com>
Installed-Size: $(du -sk "$package/usr" | cut -f1)
Depends: libc6 (>= 2.39), libgcc-s1, libgl1, libegl1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxrandr2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, fonts-noto-cjk, zenity
Description: 爽记 - Local task manager with notes, calendar and Gantt chart
 爽记 stores tasks and notes locally and exposes an optional MCP server.
EOF

mkdir -p "$output"
dpkg-deb --root-owner-group --build "$package" "$output/plan_${version}_amd64.deb"
