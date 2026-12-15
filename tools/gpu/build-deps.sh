#!/bin/sh
# Builds the Mac GPU renderer that deskvm loads at run time (src/virgl.rs): libepoxy and
# virglrenderer from pinned sources, with deskvm's macOS patches, into target/gpu/lib.
# build.sh copies that folder into deskvm.app/Contents/Frameworks when it exists.
#
# Needs git, meson, ninja and pkg-config (for example from Homebrew) and the Xcode command line
# tools. Run it once; run it again after changing the pins or the patches.
set -e
cd "$(dirname "$0")/../.."
root=$(pwd)
work=$root/target/gpu/src
prefix=$root/target/gpu/prefix
out=$root/target/gpu/lib

EPOXY_URL=https://github.com/anholt/libepoxy.git
EPOXY_REV=1.5.10
VIRGL_URL=https://gitlab.freedesktop.org/virgl/virglrenderer.git
VIRGL_REV=00f0626ffb5f93f7b5afbb082f2cae5ac98f6c18

fetch() { # url rev dir
  if [ ! -d "$3/.git" ]; then
    git clone --quiet "$1" "$3"
  fi
  git -C "$3" fetch --quiet --tags origin
  git -C "$3" checkout --quiet --force "$2"
  git -C "$3" clean --quiet -fdx
}

mkdir -p "$work"
rm -rf "$prefix" "$out"

fetch "$EPOXY_URL" "$EPOXY_REV" "$work/libepoxy"
meson setup "$work/libepoxy/build" "$work/libepoxy" --buildtype=release --prefix="$prefix" \
  -Degl=no -Dglx=no -Dx11=false -Dtests=false
ninja -C "$work/libepoxy/build" install

fetch "$VIRGL_URL" "$VIRGL_REV" "$work/virglrenderer"
# macOS's OpenGL 4.1 core profile needs a few changes (GLSL directives,
# integer vertex inputs, multisampling); the patch's header lists them.
git -C "$work/virglrenderer" apply "$root/tools/gpu/virglrenderer-macos.patch"
PKG_CONFIG_PATH="$prefix/lib/pkgconfig" meson setup "$work/virglrenderer/build" "$work/virglrenderer" \
  --buildtype=release --prefix="$prefix" -Dtests=false -Dvenus=false -Dvideo=false
ninja -C "$work/virglrenderer/build" install

# Assemble in a scratch folder: target/gpu/lib appears only once the libraries are complete.
stage=$root/target/gpu/lib.new
rm -rf "$stage"
mkdir -p "$stage"
cp "$prefix/lib/libepoxy.0.dylib" "$prefix/lib/libvirglrenderer.1.dylib" "$stage/"
chmod u+w "$stage"/*.dylib
# Load libepoxy from beside virglrenderer, wherever the app is.
install_name_tool -id @rpath/libepoxy.0.dylib "$stage/libepoxy.0.dylib"
install_name_tool -id @rpath/libvirglrenderer.1.dylib "$stage/libvirglrenderer.1.dylib"
epoxy=$(otool -L "$stage/libvirglrenderer.1.dylib" | awk '/libepoxy/ {print $1}')
install_name_tool -change "$epoxy" @loader_path/libepoxy.0.dylib "$stage/libvirglrenderer.1.dylib"
if otool -L "$stage/libvirglrenderer.1.dylib" "$stage/libepoxy.0.dylib" | grep -E '^[[:space:]]+/(opt|usr/local|Users)/' ; then
  echo "a GPU library still points outside the app" >&2
  exit 1
fi
mv "$stage" "$out"
echo "built: $out"
