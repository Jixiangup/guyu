#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 3 ]; then
    printf '用法: %s <版本号> <原生可执行文件> <输出目录>\n' "$0" >&2
    exit 1
fi

version=$1
binary=$2
output=$3
if [[ ! "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    printf '需要 X.Y.Z 格式的发布版本: %s\n' "$version" >&2
    exit 1
fi

if [ "$(uname -s)" != Darwin ] || [ "$(lipo -archs "$binary")" != arm64 ]; then
    printf '需要 macOS 上的 Apple Silicon 可执行文件: %s\n' "$binary" >&2
    exit 1
fi

mkdir -p "$output"
output=$(cd "$output" && pwd -P)
artifact="guyu-console-v${version}-macos-arm64.dmg"
work=$(mktemp -d "${TMPDIR:-/tmp}/guyu-package.XXXXXXXX")
cleanup() {
    if [[ "$work" =~ /guyu-package\.[a-zA-Z0-9]{8}$ ]] && [ -d "$work" ] && [ ! -L "$work" ]; then
        rm -rf -- "$work"
    fi
}
trap cleanup EXIT

app="$work/Guyu Console.app"
mkdir -p "$app/Contents/MacOS"
install -m 755 "$binary" "$app/Contents/MacOS/guyu-console"
plutil -create xml1 "$app/Contents/Info.plist"
plist="$app/Contents/Info.plist"
plutil -insert CFBundleExecutable -string guyu-console "$plist"
plutil -insert CFBundleIdentifier -string io.github.jixiangup.guyu.console "$plist"
plutil -insert CFBundleName -string 'Guyu Console' "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -insert LSMinimumSystemVersion -string 15.0 "$plist"
plutil -insert NSHighResolutionCapable -bool YES "$plist"
plutil -lint "$plist"

# Apple Silicon requires a valid executable signature. An ad-hoc bundle has no Developer ID.
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ln -s /Applications "$work/Applications"
hdiutil create -volname 'Guyu Console' -srcfolder "$work" -format UDZO "$output/$artifact"
hdiutil verify "$output/$artifact"
(
    cd "$output"
    shasum -a 256 "$artifact" > "$artifact.sha256"
    shasum -a 256 -c "$artifact.sha256"
)
