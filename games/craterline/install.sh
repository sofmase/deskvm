#!/bin/sh
# Install Craterline system-wide. Run from the source directory: sudo ./install.sh [desktop-user]
set -e
SRC=$(cd "$(dirname "$0")" && pwd)
DEST=/opt/craterline
USER_NAME=${1:-${SUDO_USER:-$(id -un)}}

rm -rf "$DEST"
mkdir -p "$DEST/craterline/sfx"
install -m 644 "$SRC/main.py" "$DEST/main.py"
install -m 644 "$SRC"/craterline/*.py "$DEST/craterline/"
install -m 644 "$SRC"/craterline/sfx/*.wav "$SRC/craterline/sfx/CREDITS.md" "$DEST/craterline/sfx/"
python3 -m compileall -q "$DEST" || true

cat > /usr/local/bin/craterline <<'SH'
#!/bin/sh
exec python3 /opt/craterline/main.py "$@"
SH
chmod 755 /usr/local/bin/craterline

for s in 48 64 128 256; do
  mkdir -p /usr/share/icons/hicolor/${s}x${s}/apps
  SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy python3 "$DEST/main.py" --make-icon \
    /usr/share/icons/hicolor/${s}x${s}/apps/craterline.png --size $s
done
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -f /usr/share/icons/hicolor || true

cat > /usr/share/applications/craterline.desktop <<'DESK'
[Desktop Entry]
Type=Application
Version=1.0
Name=Craterline
GenericName=Artillery Game
Comment=Turn-based tank artillery on destructible ground
Exec=/usr/local/bin/craterline
Icon=craterline
Terminal=false
Categories=Game;StrategyGame;
Keywords=artillery;tanks;turn-based;strategy;
StartupWMClass=craterline
DESK
chmod 644 /usr/share/applications/craterline.desktop
command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/share/applications || true

HOME_DIR=$(getent passwd "$USER_NAME" | cut -d: -f6)
DESKTOP_DIR=$(sudo -u "$USER_NAME" xdg-user-dir DESKTOP 2>/dev/null || echo "$HOME_DIR/Desktop")
if [ -d "$DESKTOP_DIR" ]; then
  install -o "$USER_NAME" -m 755 /usr/share/applications/craterline.desktop "$DESKTOP_DIR/craterline.desktop"
  command -v gio >/dev/null && sudo -u "$USER_NAME" gio set "$DESKTOP_DIR/craterline.desktop" metadata::trusted true 2>/dev/null || true
fi
echo "Craterline installed: $DEST, /usr/local/bin/craterline, menu entry, $DESKTOP_DIR/craterline.desktop"
