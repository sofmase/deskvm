#!/bin/sh
set -eu

root=${1:-}
install -d "$root/etc/deskvm/desktop" "$root/usr/lib/systemd/user/deskvm-coherence.service.d"

cat > "$root/etc/deskvm/desktop/bar.json" <<'EOF'
{
  "position": "bottom",
  "layer": "top",
  "height": 42,
  "modules-left": ["custom/apps", "custom/firefox", "custom/terminal", "custom/files", "custom/game"],
  "modules-right": ["clock"],
  "custom/apps": { "format": "Applications", "on-click": "fuzzel", "tooltip": false },
  "custom/firefox": { "format": "Firefox", "on-click": "firefox-esr", "tooltip": false },
  "custom/terminal": { "format": "Terminal", "on-click": "command -v konsole >/dev/null && konsole --separate || foot", "tooltip": false },
  "custom/files": { "format": "Files", "on-click": "dolphin", "tooltip": false },
  "custom/game": { "format": "Craterline", "on-click": "craterline", "tooltip": false },
  "clock": { "format": "{:%H:%M}", "tooltip-format": "{:%A, %B %d}" }
}
EOF

cat > "$root/etc/deskvm/desktop/bar.css" <<'EOF'
* {
  font-family: "DejaVu Sans", sans-serif;
  font-size: 13px;
}
window#waybar {
  background: #141d2a;
  color: #edf2f9;
  border-top: 1px solid #36455b;
}
label {
  padding: 0 14px;
}
#custom-apps {
  font-weight: bold;
  background: #263c5b;
}
label:hover {
  background: #30415a;
}
#clock {
  color: #c1ccdb;
}
EOF

cat > "$root/usr/lib/systemd/user/deskvm-desktop.service" <<'EOF'
[Unit]
Description=DeskVM desktop launcher
PartOf=deskvm-coherence.service
Wants=deskvm-background.service

[Service]
ExecStart=/usr/bin/waybar --config /etc/deskvm/desktop/bar.json --style /etc/deskvm/desktop/bar.css
Restart=on-failure
RestartSec=2
EOF

cat > "$root/usr/lib/systemd/user/deskvm-background.service" <<'EOF'
[Unit]
Description=DeskVM desktop background
PartOf=deskvm-desktop.service

[Service]
ExecStart=/usr/bin/swaybg --color #233147
Restart=on-failure
RestartSec=2
EOF

printf '[Unit]\nWants=deskvm-desktop.service\n' > "$root/usr/lib/systemd/user/deskvm-coherence.service.d/desktop.conf"
