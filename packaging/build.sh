#!/usr/bin/env bash
# Builds the release binaries, then the .rpm and .deb (daemon + CLI + GUI) and the GUI-only
# AppImage into target/packages/.
#
# Needs: the pinned Rust toolchain, Node.js with npm, the WebKitGTK 4.1 development files,
# cargo-generate-rpm and cargo-deb (`cargo install cargo-generate-rpm cargo-deb`). The AppImage
# step downloads linuxdeploy the first time.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/target/packages"
cd "$root"
mkdir -p "$out"

echo "==> web frontend"
(cd apps/gui && npm ci && npm run build)

echo "==> release binaries"
cargo build --release -p ufo-daemon -p ufo-cli
# custom-protocol embeds the built frontend instead of loading the Vite dev server. Cleaning
# first guarantees a fresh binary, never one an earlier bundler run has marked.
cargo clean --release -p ufo-gui
cargo build --release -p ufo-gui --features custom-protocol

echo "==> .rpm and .deb"
cargo generate-rpm -p crates/daemon -o "$out/"
cargo deb -p ufo-daemon --no-build -o "$out/"

echo "==> AppImage (GUI only)"
# A separate target directory: the bundler marks the binary it bundles as an AppImage, and
# that binary must not end up in the .rpm or .deb.
(cd apps/gui && CARGO_TARGET_DIR="$root/target/appimage" npx tauri build --bundles appimage)
cp target/appimage/release/bundle/appimage/*.AppImage "$out/"

echo "==> done"
ls -lh "$out"
