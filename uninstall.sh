#!/usr/bin/env bash
# Removes PhoneBox Desk from ~/.local (undoes install.sh), including its login autostart
# entry. Screenshots are kept.
#   --with-companion   also remove the companion services (companion/uninstall.sh)
set -euo pipefail
cd "$(dirname "$0")"

companion=0
for arg in "$@"; do
  case "$arg" in
    --with-companion) companion=1 ;;
    *)
      echo "usage: $0 [--with-companion]" >&2
      exit 2
      ;;
  esac
done

rm -f "$HOME/.local/bin/phonebox-desk"
rm -f "$HOME/.local/share/applications/cz.jinksen.PhoneBoxDesk.desktop"
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/cz.jinksen.PhoneBoxDesk.svg"
rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/cz.jinksen.PhoneBoxDesk.desktop"
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
echo "Removed: ~/.local/bin/phonebox-desk, its .desktop file, autostart entry and icon"
echo "Kept: screenshots in ~/Pictures/PhoneBox (delete them yourself if you no longer need them)"

if [ "$companion" -eq 1 ]; then
  ./companion/uninstall.sh
fi
