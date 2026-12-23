#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-}" in ""|--build-only) ;; *) echo "Usage: $0 [--build-only]" >&2; exit 2;; esac
# 应用包使用 Tauri 的三段数字版本，写入属性列表前限定格式。
version=$(plutil -extract version raw src-tauri/tauri.conf.json)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
cargo build --locked --release --manifest-path src-tauri/Cargo.toml
dest="$PWD/dist/Mouse Workbench.app"
# 图标转换或签名失败时只清理本次构建的临时目录。
work="$(mktemp -d "$PWD/.build.XXXXXX")"
trap 'rm -r "$work"' EXIT
stage="$work/Mouse Workbench.app"
iconset="$work/Icon.iconset"
mkdir -p "$stage/Contents/MacOS" "$stage/Contents/Resources" dist
cp src-tauri/target/release/mouse-workbench "$stage/Contents/MacOS/"
# 为 macOS 的各档逻辑尺寸（点）分别生成普通屏和 Retina 资源。
mkdir "$iconset"
for size in 16 32 128 256 512; do
  base="$iconset/icon_${size}x${size}"
  sips -Z "$size" src-tauri/icons/icon.png --out "$base.png" >/dev/null
  sips -Z "$((size * 2))" src-tauri/icons/icon.png --out "$base@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$stage/Contents/Resources/Icon.icns"
cat > "$stage/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>mouse-workbench</string>
<key>CFBundleIdentifier</key><string>local.mouse-workbench</string>
<key>CFBundleName</key><string>Mouse Workbench</string>
<key>CFBundleDisplayName</key><string>Mouse Workbench</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleIconFile</key><string>Icon</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$stage/Contents/Info.plist"
codesign --sign - "$stage"
codesign --verify --strict "$stage"
ditto "$stage" "$dest"
codesign --verify --strict "$dest"
file "$dest/Contents/MacOS/mouse-workbench"
if [[ "${1:-}" != --build-only ]]; then open "$dest"; fi
