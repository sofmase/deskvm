#!/bin/sh
# Build and sign deskvm (Virtualization.framework refuses unsigned callers).
# Signs a copy and moves it into place, so a running deskvm keeps its own binary intact.
set -e
cd "$(dirname "$0")"
python3 tools/check_interfaces.py
python3 tools/work_board.py
cargo build --release --locked
cp target/release/deskvm target/release/deskvm.new
codesign --force --sign - --entitlements deskvm.entitlements target/release/deskvm.new
mv -f target/release/deskvm.new target/release/deskvm
# deskvm-net: the network helper (gvproxy + Cloudflare WARP, Tailscale, WireGuard). Optional: deskvm falls
# back to gvproxy when it is missing and no private network is set.
if command -v go >/dev/null 2>&1; then
  (cd net && go build -mod=readonly -trimpath -ldflags "-s -w" -o ../target/release/deskvm-net.new .)
  python3 tools/check_net_build.py target/release/deskvm-net.new
  mv -f target/release/deskvm-net.new target/release/deskvm-net
  echo "built: $(pwd)/target/release/deskvm-net"
else
  echo "go not found: skipping deskvm-net (private networks unavailable)"
fi
echo "built: $(pwd)/target/release/deskvm"

# deskvm.app: the same binaries in a bundle (Dock name, icon, Finder, Spotlight). ./install.sh
# copies it to /Applications (or ~/Applications) and puts `deskvm` on PATH.
APP=target/release/deskvm.app.new
rm -rf target/release/deskvm.app.new
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp -R skills "$APP/Contents/Resources/skills"
market="$APP/Contents/Resources/agent-plugins"
# Ship exactly the two local catalogs and reviewed plugin files. Never package
# a developer's local configuration, plugin cache, or connection keys.
for file in .agents/plugins/marketplace.json .claude-plugin/marketplace.json \
  plugins/deskvm/.claude-plugin/plugin.json plugins/deskvm/.codex-plugin/plugin.json \
  plugins/deskvm/.mcp.json plugins/deskvm/README.md plugins/deskvm/assets/icon.png \
  plugins/deskvm/handoff.mjs plugins/deskvm/hooks/hooks.json plugins/deskvm/hooks/register.js \
  plugins/deskvm/codex/hooks.json plugins/deskvm/codex/handoff.mjs \
  plugins/deskvm/skills/deskvm/SKILL.md plugins/deskvm/chat.py; do
  mkdir -p "$market/$(dirname "$file")"
  cp "$file" "$market/$file"
done
if [ -n "${DESKVM_BROWSER_PACK:-}" ]; then
  digest=$(shasum -a 256 "$DESKVM_BROWSER_PACK" | cut -d ' ' -f 1)
  [ "$digest" = "4cdf14bea9d81bf6c0037675bd9d8adeabdb19b110f839b212909960479df4e8" ] || {
    echo 'Unrecognized DeskVM browser pack.' >&2
    exit 1
  }
  cp "$DESKVM_BROWSER_PACK" "$APP/Contents/Resources/workspace-browser-v2.tar"
fi
adapters="$APP/Contents/Resources/integrations"
mkdir -p "$adapters/mcp" "$adapters/langchain" "$adapters/access"
cp integrations/deskvm_files.py "$adapters/"
cp integrations/mcp/deskvm_mcp.py integrations/mcp/deskvm_workspaces.py "$adapters/mcp/"
cp integrations/langchain/deskvm_backend.py integrations/langchain/deskvm_tool.py "$adapters/langchain/"
cp guest/personal-vault/channel.py "$adapters/access/deskvm_channel.py"
cp integrations/access/deskvm_access.py integrations/access/deskvm_development.py integrations/access/deskvm_read_adapters.py "$adapters/access/"
cp target/release/deskvm "$APP/Contents/MacOS/deskvm"
if command -v go >/dev/null 2>&1; then
  cp target/release/deskvm-net "$APP/Contents/MacOS/deskvm-net"
fi
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>deskvm</string>
  <key>CFBundleDisplayName</key><string>deskvm</string>
  <key>CFBundleIdentifier</key><string>io.github.sofmase.deskvm.identity-preview</string>
  <key>CFBundleExecutable</key><string>deskvm</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>DeskVM workspace</string>
    <key>CFBundleURLSchemes</key><array><string>deskvm</string></array>
    <key>CFBundleTypeRole</key><string>Viewer</string>
  </dict></array>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
ICONSET=target/release/AppIcon.iconset
rm -rf target/release/AppIcon.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/icon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf target/release/AppIcon.iconset
[ -f "$APP/Contents/MacOS/deskvm-net" ] && codesign --force --sign - "$APP/Contents/MacOS/deskvm-net"
# The Mac GPU renderer (VM setting `gpu`), built by tools/gpu/build-deps.sh. Optional: without
# it the setting is unavailable.
if [ -f target/gpu/lib/libvirglrenderer.1.dylib ]; then
  if otool -L target/gpu/lib/libvirglrenderer.1.dylib target/gpu/lib/libepoxy.0.dylib | grep -E '^[[:space:]]+/(opt|usr/local|Users)/'; then
    echo "target/gpu/lib points outside the app: run tools/gpu/build-deps.sh again" >&2
    exit 1
  fi
  mkdir -p "$APP/Contents/Frameworks"
  cp target/gpu/lib/libvirglrenderer.1.dylib target/gpu/lib/libepoxy.0.dylib "$APP/Contents/Frameworks/"
  codesign --force --sign - "$APP/Contents/Frameworks/libepoxy.0.dylib" "$APP/Contents/Frameworks/libvirglrenderer.1.dylib"
else
  echo "no target/gpu/lib: skipping the Mac GPU renderer (run tools/gpu/build-deps.sh)"
fi
codesign --force --sign - --entitlements deskvm.entitlements "$APP"
rm -rf target/release/deskvm.app
mv "$APP" target/release/deskvm.app
echo "built: $(pwd)/target/release/deskvm.app"
