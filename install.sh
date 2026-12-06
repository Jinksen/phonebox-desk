#!/usr/bin/env bash
# Builds PhoneBox Desk and installs it for the current user (~/.local, no root needed).
#   --autostart        also start the app at login (~/.config/autostart)
#   --with-companion   also install the companion services (companion/install.sh)
set -euo pipefail
cd "$(dirname "$0")"

autostart=0
companion=0
for arg in "$@"; do
  case "$arg" in
    --autostart) autostart=1 ;;
    --with-companion) companion=1 ;;
    *)
      echo "usage: $0 [--autostart] [--with-companion]" >&2
      exit 2
      ;;
  esac
done

cargo build --release
install -Dm755 target/release/phonebox-desk "$HOME/.local/bin/phonebox-desk"
install -Dm644 data/cz.jinksen.PhoneBoxDesk.desktop "$HOME/.local/share/applications/cz.jinksen.PhoneBoxDesk.desktop"
install -Dm644 data/cz.jinksen.PhoneBoxDesk.svg "$HOME/.local/share/icons/hicolor/scalable/apps/cz.jinksen.PhoneBoxDesk.svg"
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
echo "Installed: ~/.local/bin/phonebox-desk (shows up in the app menu as \"PhoneBox\")"

if [ "$autostart" -eq 1 ]; then
  install -Dm644 data/cz.jinksen.PhoneBoxDesk.desktop \
    "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/cz.jinksen.PhoneBoxDesk.desktop"
  echo "Autostart: PhoneBox Desk starts at login"
fi

if [ "$companion" -eq 1 ]; then
  ./companion/install.sh
fi
