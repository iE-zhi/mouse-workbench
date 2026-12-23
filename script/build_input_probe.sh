#!/bin/bash
# 构建独立的原生输入接收端。不会打开应用、安装登录项或调整 macOS 权限。
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p dist
stage=$(mktemp -d "$PWD/dist/.input-probe.XXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/Pointer Input Probe.app"
dest="$PWD/dist/Pointer Input Probe.app"
if [[ -e "$dest" || -L "$dest" ]]; then
  printf '已有采样包，未覆盖：%s\n' "$dest" >&2
  exit 2
fi
mkdir -p "$app/Contents/MacOS"
xcrun swiftc -parse-as-library -warnings-as-errors -target arm64-apple-macos13 \
  -module-cache-path "$stage/modules" \
  test-fixtures/input/native-scroll.swift -o "$app/Contents/MacOS/pointer-input-probe"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.mouse-workbench.input-probe</string>
<key>CFBundleExecutable</key><string>pointer-input-probe</string>
<key>CFBundleName</key><string>Pointer Input Probe</string>
<key>CFBundleDisplayName</key><string>Pointer Input Probe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --sign - "$app"
codesign --verify --strict "$app"
file -b "$app/Contents/MacOS/pointer-input-probe" | grep 'Mach-O.*arm64'
mv -n "$app" "$dest"
[[ ! -e "$app" ]] || { printf '没有替换已存在的采样包。\n' >&2; exit 2; }
codesign --verify --strict "$dest"
printf '%s\n' "$dest"
