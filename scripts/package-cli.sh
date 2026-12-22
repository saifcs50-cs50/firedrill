#!/usr/bin/env bash
# Build the CLI for Intel Macs and pack it into out/. Publishes nothing.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

TARGET=x86_64-apple-darwin
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
NAME="firedrill-$VERSION-$TARGET"

# Rewrite build paths, for both the Rust code and the bundled C SQLite.
export RUSTFLAGS="--remap-path-prefix=$ROOT=firedrill --remap-path-prefix=$HOME=build"
export CFLAGS="-ffile-prefix-map=$ROOT=firedrill -ffile-prefix-map=$HOME=build"

cargo build --release --locked --package fd-cli --target "$TARGET"

# A published binary must not carry the builder's home folder, and so their username.
if grep -a -q -F "$HOME" "target/$TARGET/release/firedrill"; then
    echo "error: the binary contains $HOME" >&2
    exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/$NAME" out
cp "target/$TARGET/release/firedrill" LICENSE README.md "$STAGE/$NAME/"
tar -czf "out/$NAME.tar.gz" -C "$STAGE" "$NAME"
shasum -a 256 "out/$NAME.tar.gz"
