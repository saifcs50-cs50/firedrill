#!/usr/bin/env bash
# Start the app in development mode.
#
# Checks the things that silently produce a confusing failure — missing node
# modules, a missing signing identity — before handing over to Tauri.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [[ ! -d app/node_modules ]]; then
    echo "→ Installing frontend dependencies…"
    npm install --prefix app
fi

IDENTITY_NAME="${FIREDRILL_SIGNING_IDENTITY:-FireDrill Dev}"
if ! security find-identity -v -p codesigning 2>/dev/null | grep -q "$IDENTITY_NAME"; then
    echo "⚠  No stable signing identity ('$IDENTITY_NAME')."
    echo "   macOS will re-prompt for Full Disk Access on every rebuild until you run:"
    echo "       ./scripts/make-signing-cert.sh"
    echo
fi

exec bash -c 'cd app/src-tauri && cargo tauri dev'
