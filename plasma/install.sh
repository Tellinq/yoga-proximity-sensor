#!/bin/bash
# Sets up prox for KDE Plasma: the systemd user service and the system tray widget.
# Expects the binary at ~/.config/niri/scripts/prox, like the niri config. Safe to run again.
set -euo pipefail

here=$(dirname "$(realpath "$0")")
units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user

mkdir -p "$units"
install -m644 "$here/yoga-prox.service" "$units/"
systemctl --user daemon-reload
systemctl --user enable yoga-prox.service

kpackagetool6 --type Plasma/Applet --upgrade "$here/applet" &>/dev/null ||
    kpackagetool6 --type Plasma/Applet --install "$here/applet"

if [[ ${XDG_CURRENT_DESKTOP:-} == *KDE* ]]; then
    systemctl --user restart yoga-prox.service
fi
echo "done; settings: ~/.config/yoga-prox.conf (or prox set KEY VALUE); logs: journalctl --user -u yoga-prox"
