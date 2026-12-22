#!/bin/sh
# Собирает dist/Handplot.app и zip для релиза.
#   scripts/bundle.sh
set -eu
cd "$(dirname "$0")/.."

VER=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/app/Cargo.toml | head -1)
ARCH=$(uname -m)
APP=dist/Handplot.app
ZIP="dist/Handplot-$VER-macos-$ARCH.zip"

# без путей домашней папки внутри программы (0x1f — разделитель, пробелы в пути не мешают)
SEP=$(printf '\037')
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=home${SEP}--remap-path-prefix=$PWD=handplot"
export CARGO_ENCODED_RUSTFLAGS
cargo build --release --locked -p handplot --target-dir target/bundle

rm -rf "$APP" "$ZIP"
mkdir -p "$APP/Contents/MacOS"
cp target/bundle/release/handplot "$APP/Contents/MacOS/handplot"
strip -x "$APP/Contents/MacOS/handplot"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Handplot</string>
<key>CFBundleDisplayName</key><string>Handplot</string>
<key>CFBundleIdentifier</key><string>local.handplot</string>
<key>CFBundleExecutable</key><string>handplot</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$VER</string>
<key>CFBundleVersion</key><string>$VER</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeName</key><string>Lecture</string><key>CFBundleTypeRole</key><string>Viewer</string>
<key>CFBundleTypeExtensions</key><array><string>hpl</string><string>md</string><string>docx</string><string>svg</string><string>txt</string></array>
</dict></array>
</dict></plist>
PLIST
plutil -lint "$APP/Contents/Info.plist"
# подпись без сертификата разработчика (ad hoc)
codesign --force -s - "$APP"
codesign --verify --strict "$APP"
ditto -c -k --keepParent "$APP" "$ZIP"
shasum -a 256 "$ZIP"
