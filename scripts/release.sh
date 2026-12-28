#!/bin/sh
# Build the firmware and publish it as a GitHub release, which faces on Wi-Fi then install.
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
image=target/lensed-face-fw.bin
espflash save-image --chip esp32s3 target/xtensa-esp32s3-espidf/release/lensed-face-fw "$image"

git push origin HEAD
gh release create "$tag" "$image" --target "$(git rev-parse HEAD)" --title "$tag" --generate-notes
