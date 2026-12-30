#!/usr/bin/env bash
# Installs the release build for the current user: program, icon and an entry
# in the application menu. Run again to update. `--uninstall` removes them;
# music, settings and library stay in either case.
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
id=custom-music-player
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin/$id
icons=$data/icons/hicolor
icon=$icons/scalable/apps/$id.svg
entry=$data/applications/$id.desktop

# KDE's taskbar only looks in icon folders that existed when it started. Tell it
# to look again. Harmless on other desktops.
refresh_icons() {
    if command -v gdbus > /dev/null; then
        gdbus emit --session --object-path /KIconLoader \
            --signal org.kde.KIconLoader.iconChanged 0 2> /dev/null || true
    fi
}

if [[ ${1:-} == --uninstall ]]; then
    rm -f "$bin" "$icon" "$icons"/*/apps/"$id.png" "$entry"
    refresh_icons
    echo "Removed. Your library and settings are still there."
    exit
fi

(cd "$repo" && cargo build --release -p app)
install -Dm755 "$repo/target/release/app" "$bin"
install -Dm644 "$repo/packaging/$id.svg" "$icon"
# Plain sizes too, for programs that do not draw SVG icons.
if command -v rsvg-convert > /dev/null; then
    for size in 32 48 64 128 256; do
        mkdir -p "$icons/${size}x$size/apps"
        rsvg-convert -w "$size" -h "$size" "$icon" -o "$icons/${size}x$size/apps/$id.png"
    done
fi
mkdir -p "$(dirname "$entry")"
sed "s|@EXEC@|\"$bin\"|" "$repo/packaging/$id.desktop" > "$entry"
if command -v update-desktop-database > /dev/null; then
    update-desktop-database "$(dirname "$entry")" || true
fi
refresh_icons
echo "Installed. Look for \"Custom Music Player\" in the application menu."
