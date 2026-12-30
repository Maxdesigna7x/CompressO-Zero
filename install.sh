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
install -Dm644 "assets/$id.png" "$data/icons/hicolor/256x256/apps/$id.png"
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
