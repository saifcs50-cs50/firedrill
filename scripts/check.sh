#!/usr/bin/env bash
# The definition of done, in one command.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
FAIL=0

step() { printf '\n\033[1m▸ %s\033[0m\n' "$1"; }

step "cargo fmt --check"
cargo fmt --all -- --check || { echo "run: cargo fmt --all"; FAIL=1; }

step "cargo clippy (-D warnings, with the write-API denylist)"
CLIPPY_CONF_DIR="$ROOT" cargo clippy --workspace --all-targets --quiet -- -D warnings || FAIL=1

step "cargo clippy (Tauri app — separate workspace, same denylist)"
if [[ -d app/dist ]]; then
    (cd app/src-tauri && CLIPPY_CONF_DIR="$ROOT" cargo clippy --quiet -- -D warnings) || FAIL=1
else
    echo "  skipped: app/dist not built (run: npm run build --prefix app)"
fi

step "typescript"
if [[ -d app/node_modules ]]; then
    npm run --silent --prefix app build >/dev/null || FAIL=1
    echo "  tsc --noEmit && vite build: ok"
else
    echo "  skipped: app/node_modules not installed (run: npm install --prefix app)"
fi

step "cargo test"
cargo test --workspace --quiet || FAIL=1

step "write-surface audit"
./scripts/check-write-calls.sh || FAIL=1

if [[ "$FAIL" -eq 0 ]]; then
    printf '\n\033[32mAll checks passed.\033[0m\n'
else
    printf '\n\033[31mChecks failed.\033[0m\n'
fi
exit "$FAIL"
