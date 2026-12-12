#!/usr/bin/env bash
# Sets the version everywhere and turns the changelogs' Unreleased section into that release.
# Usage: packaging/bump-version.sh X.Y.Z
set -euo pipefail

new="${1:-}"
if [[ ! "$new" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "usage: $0 X.Y.Z" >&2
    exit 2
fi
cd "$(dirname "$0")/.."
old="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)"
if [[ "$old" == "$new" ]]; then
    echo "already at $new" >&2
    exit 1
fi
old_re="${old//./\\.}"

sed -i "/^\[workspace\.package\]/,/^\[/s/^version = \"$old_re\"/version = \"$new\"/" Cargo.toml
sed -i "s/\"version\": \"$old_re\"/\"version\": \"$new\"/" apps/gui/src-tauri/tauri.conf.json
(cd apps/gui && npm version "$new" --no-git-tag-version >/dev/null)
sed -i -E "s/ufo([-_])$old_re([-_])/ufo\1$new\2/g" docs/INSTALL.md docs/INSTALL.pt-BR.md

repo="https://github.com/lucastelso/ufo"
for log in CHANGELOG.md CHANGELOG.pt-BR.md; do
    sed -i \
        -e "s|^## \[Unreleased\]$|&\n\n## [$new] - $(date +%F)|" \
        -e "s|^\[Unreleased\]: .*|[Unreleased]: $repo/compare/v$new...HEAD\n[$new]: $repo/compare/v$old...v$new|" \
        "$log"
done
cargo update --workspace --offline --quiet

echo "$old -> $new"
git diff --stat
