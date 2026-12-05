#!/usr/bin/env bash
# Removes PhoneBox Desk from ~/.local (undoes install.sh). Screenshots are kept.
set -euo pipefail
rm -f "$HOME/.local/bin/phonebox-desk"
rm -f "$HOME/.local/share/applications/cz.jinksen.PhoneBoxDesk.desktop"
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/cz.jinksen.PhoneBoxDesk.svg"
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
echo "Removed: ~/.local/bin/phonebox-desk, its .desktop file and icon"
echo "Kept: screenshots in ~/Pictures/PhoneBox (delete them yourself if you no longer need them)"
