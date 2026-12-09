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
# custom-protocol embeds the built frontend instead of loading the Vite dev server.
cargo build --release -p ufo-gui --features custom-protocol

echo "==> .rpm and .deb"
cargo generate-rpm -p crates/daemon -o "$out/"
cargo deb -p ufo-daemon --no-build -o "$out/"

echo "==> AppImage (GUI only)"
(cd apps/gui && npx tauri build --bundles appimage)
cp target/release/bundle/appimage/*.AppImage "$out/"

echo "==> done"
ls -lh "$out"
