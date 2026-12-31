#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
bin="compresso-zero"
id="org.zero.CompressO"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
dest="$HOME/.local/bin"

cargo build --release
mkdir -p "$dest" "$data/applications"
tmp=$(mktemp "$dest/.$bin.XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
install -m755 "${CARGO_TARGET_DIR:-target}/release/$bin" "$tmp"
mv -fT "$tmp" "$dest/$bin"
for asset in Poppins-Regular.ttf Poppins-SemiBold.ttf Poppins-OFL.txt; do
    install -Dm644 "assets/$asset" "$data/$id/$asset"
done
install -Dm644 "assets/$id.png" "$data/icons/hicolor/512x512/apps/$id.png"
install -Dm644 "assets/$id-256.png" "$data/icons/hicolor/256x256/apps/$id.png"
if command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -f -t "$data/icons/hicolor" 2>/dev/null || true
fi
desktop="$data/applications/$id.desktop"
while IFS= read -r line; do
    if [[ $line = Exec=* ]]; then
        printf 'Exec="%s" %s\n' "$dest/$bin" "${line##* }"
    else
        printf '%s\n' "$line"
    fi
done < "$id.desktop" > "$desktop"
if command -v update-desktop-database >/dev/null; then
    update-desktop-database "$data/applications"
fi
printf 'Instalado en %s\n' "$dest/$bin"
