#!/bin/sh
# Build the firmware and publish it as a GitHub release with two files:
#   lensface-fw.bin    the app alone, which faces on Wi-Fi install by themselves
#   lensface-full.bin  bootloader, partition table and app, which the Mac flasher writes over USB
# The tag is v<version> from firmware/Cargo.toml, so raise the version there first.
set -eu
cd "$(dirname "$0")/../firmware"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
tag="v$version"
if [ -n "$(git status --porcelain)" ]; then
    echo "Commit your changes first, so the release matches a commit." >&2
    exit 1
fi
if gh release view "$tag" >/dev/null 2>&1; then
    echo "Release $tag exists already. Raise the version in firmware/Cargo.toml." >&2
    exit 1
fi

[ -f "$HOME/export-esp.sh" ] && . "$HOME/export-esp.sh"
cargo build --release
out=target/xtensa-esp32s3-espidf/release
image=target/lensface-fw.bin
full=target/lensface-full.bin
# with the table, or espflash measures the image against a 4 MB default layout and refuses it
espflash save-image --chip esp32s3 --flash-size 16mb --partition-table partitions.csv "$out/lensface-fw" "$image"
espflash save-image --chip esp32s3 --merge --skip-padding --flash-size 16mb --flash-mode qio \
    --bootloader "$out/bootloader.bin" --partition-table partitions.csv "$out/lensface-fw" "$full"

git push origin HEAD
gh release create "$tag" "$image" "$full" --target "$(git rev-parse HEAD)" --title "$tag" --generate-notes
