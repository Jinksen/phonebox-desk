#!/usr/bin/env bash
# Removes the PhoneBox companion services installed by companion/install.sh.
# The PhoneBox agent (phonebox.service) and its configuration are not touched.
set -euo pipefail

bin_dir="$HOME/.local/bin"
share_dir="$HOME/.local/share/phonebox"
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
units=(
  phonebox-power-sync-boot.service
  phonebox-power-sync-shutdown.service
)
# Older installs also shipped a notification bridge. Remove it if it is still there.
legacy_units=(phonebox-notify-bridge.service)

systemctl --user disable --now "${units[@]}" "${legacy_units[@]}" 2>/dev/null || true
for unit in "${units[@]}" "${legacy_units[@]}"; do
  rm -f "$unit_dir/$unit"
done
systemctl --user daemon-reload

rm -f "$bin_dir/phonebox-power-sync" "$bin_dir/phonebox-notify-bridge"
rm -f "$share_dir/notify-card.html"
rmdir "$share_dir" 2>/dev/null || true

echo "Removed: phonebox-power-sync and its user units"
echo "Also removed an older notification bridge, if one was installed"
