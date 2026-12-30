#!/usr/bin/env bash
# Installs the release build for the current user: program, icon and an entry
# in the application menu. Run again to update. `--uninstall` removes them;
# music, settings and library stay in either case.
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
id=custom-music-player
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin/$id
icon=$data/icons/hicolor/scalable/apps/$id.svg
entry=$data/applications/$id.desktop

if [[ ${1:-} == --uninstall ]]; then
    rm -f "$bin" "$icon" "$entry"
    echo "Removed. Your library and settings are still there."
    exit
fi

(cd "$repo" && cargo build --release -p app)
install -Dm755 "$repo/target/release/app" "$bin"
install -Dm644 "$repo/packaging/$id.svg" "$icon"
mkdir -p "$(dirname "$entry")"
sed "s|@EXEC@|\"$bin\"|" "$repo/packaging/$id.desktop" > "$entry"
if command -v update-desktop-database > /dev/null; then
    update-desktop-database "$(dirname "$entry")" || true
fi
echo "Installed. Look for \"Custom Music Player\" in the application menu."
