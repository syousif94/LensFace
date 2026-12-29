#!/bin/bash
# Publish the Windows and Linux flasher: tags flasher-rs-v<version> (from flasher-rs/Cargo.toml)
# and pushes it. The flasher-rs GitHub workflow builds the files and creates the release.
set -euo pipefail
cd "$(dirname "$0")/.."

[ -z "$(git status --porcelain)" ] || { echo "Commit or stash your changes first." >&2; exit 1; }
version=$(sed -n 's/^version = "\(.*\)"/\1/p' flasher-rs/Cargo.toml | head -1)
tag="flasher-rs-v$version"
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null || git ls-remote --exit-code --tags origin "$tag" >/dev/null 2>&1; then
  echo "$tag already exists. Raise the version in flasher-rs/Cargo.toml." >&2; exit 1
fi
(cd flasher-rs && cargo test --locked)
git push origin HEAD
git tag "$tag"
git push origin "refs/tags/$tag"
echo "Pushed $tag. Watch the build: gh run watch \$(gh run list --workflow flasher-rs --limit 1 --json databaseId -q '.[0].databaseId')"
