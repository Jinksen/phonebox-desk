#!/usr/bin/env bash
# Builds PhoneBox Desk and installs it for the current user (~/.local, no root needed).
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release
install -Dm755 target/release/phonebox-desk "$HOME/.local/bin/phonebox-desk"
install -Dm644 data/cz.jinksen.PhoneBoxDesk.desktop "$HOME/.local/share/applications/cz.jinksen.PhoneBoxDesk.desktop"
install -Dm644 data/cz.jinksen.PhoneBoxDesk.svg "$HOME/.local/share/icons/hicolor/scalable/apps/cz.jinksen.PhoneBoxDesk.svg"
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
echo "Installed: ~/.local/bin/phonebox-desk (shows up in the app menu as \"PhoneBox\")"
