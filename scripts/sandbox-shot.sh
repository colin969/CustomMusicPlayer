#!/usr/bin/env bash
# Runs the real app in an invisible KWin with throwaway XDG dirs and takes a
# screenshot. Never touches the desktop session or the user's library DB.
# Usage: scripts/sandbox-shot.sh [output.png] [seconds-before-shot]
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
out=$(realpath -m "${1:-$repo/target/ui-shots/app.png}")
delay=${2:-4}
mkdir -p "$(dirname "$out")"
rm -f "$out"
cargo build -q -p app --manifest-path "$repo/Cargo.toml"
box=$(mktemp -d "${TMPDIR:-/tmp}/cmp-sandbox.XXXXXX")

cleanup() {
    # D-Bus-activated helpers outlive the session; only ours carry $box.
    for env in /proc/[0-9]*/environ; do
        pid=${env//[!0-9]/}
        if [[ $pid != "$$" ]] && grep -qz -- "=$box/" "$env" 2>/dev/null; then
            kill "$pid" 2>/dev/null || true
        fi
    done
    sleep 0.5
    rm -rf "$box"
}
trap cleanup EXIT

# Debug builds use their own folder names.
mkdir -p "$box/data" "$box/config/custom-music-player-dev" "$box/cache"
[[ -d $repo/test_audio ]] &&
    printf 'library_roots = ["%s"]\n' "$repo/test_audio" >"$box/config/custom-music-player-dev/config.toml"
cat >"$box/session.sh" <<S
"$repo/target/debug/app" >"$box/app.log" 2>&1 &
app=\$!
sleep $delay
kill -0 \$app || echo "app exited early" >>"$box/app.log"
# A blank screen (window not up yet) compresses to a few KB: try again.
for _ in 1 2 3 4 5; do
    timeout 15 spectacle -b -n -f -o "$out"
    [ "\$(stat -c %s "$out" 2>/dev/null || echo 0)" -gt 15000 ] && break
    sleep 2
done
kill \$app
S
env XDG_DATA_HOME="$box/data" XDG_CONFIG_HOME="$box/config" XDG_CACHE_HOME="$box/cache" \
    timeout 60 dbus-run-session kwin_wayland --virtual --width 1280 --height 860 \
    --no-lockscreen --socket "cmp-qa-$$" --exit-with-session "bash $box/session.sh" \
    >"$box/kwin.log" 2>&1 || true
cat "$box/app.log"
[[ $(stat -c %s "$out" 2>/dev/null || echo 0) -gt 15000 ]] || { tail -20 "$box/kwin.log" >&2; echo "no screenshot, or a blank one" >&2; exit 1; }
echo "$out"
