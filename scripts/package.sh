#!/usr/bin/env bash
# Builds the Linux download: target/package/custom-music-player-<version>-linux-<arch>.tar.xz
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo"
id=custom-music-player
version=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/app/Cargo.toml)
name=$id-$version-linux-$(uname -m)
out=target/package
dir=$out/$name

# Stripped: a fifth smaller.
CARGO_PROFILE_RELEASE_STRIP=true cargo build --release --locked -p app

rm -rf "$dir" "$dir".tar.xz*
mkdir -p "$dir/icons"
install -m755 target/release/app "$dir/$id"
install -m755 scripts/install.sh "$dir/install.sh"
install -m644 "packaging/$id.svg" "packaging/$id.desktop" "$dir/"
install -m644 README.md LICENSE "$dir/"
# The README's picture is not in the package.
sed -i '/^!\[/d' "$dir/README.md"
for size in 32 48 64 128 256; do
    rsvg-convert -w "$size" -h "$size" "packaging/$id.svg" -o "$dir/icons/$size.png"
done
mkdir -p "$dir/licences"
install -m644 crates/app/assets/fonts/OFL.txt "$dir/licences/Noto-Sans-CJK.txt"
scripts/licences.py > "$dir/licences/libraries.txt"

tar -C "$out" --owner=0 --group=0 -cJf "$dir.tar.xz" "$name"
(cd "$out" && sha256sum "$name.tar.xz" > "$name.tar.xz.sha256")
ls -lh "$dir.tar.xz"
