#!/usr/bin/env bash
# Sign a built FireDrill bundle with the stable local identity.
#
# Falls back to ad-hoc signing with a loud warning rather than failing, because
# a build you cannot run is worse than a build that re-prompts for Full Disk
# Access. The warning explains the consequence.
#
#     ./scripts/sign.sh path/to/FireDrill.app
set -euo pipefail

TARGET="${1:-}"
IDENTITY_NAME="${FIREDRILL_SIGNING_IDENTITY:-FireDrill Dev}"
ENTITLEMENTS="$(cd "$(dirname "$0")/.." && pwd)/app/src-tauri/entitlements.plist"

if [[ -z "$TARGET" ]]; then
    echo "usage: $0 <path-to-.app-or-binary>" >&2
    exit 2
fi
if [[ ! -e "$TARGET" ]]; then
    echo "error: $TARGET does not exist" >&2
    exit 1
fi

if security find-identity -v -p codesigning | grep -q "$IDENTITY_NAME"; then
    echo "→ Signing $TARGET as '$IDENTITY_NAME'"
    codesign --force --deep --options runtime \
        --entitlements "$ENTITLEMENTS" \
        --sign "$IDENTITY_NAME" \
        "$TARGET"
else
    echo "⚠  '$IDENTITY_NAME' not found in your keychain."
    echo "   Falling back to ad-hoc signing. macOS will re-prompt for Full Disk"
    echo "   Access on EVERY rebuild until you run:"
    echo
    echo "       ./scripts/make-signing-cert.sh"
    echo
    codesign --force --deep --sign - "$TARGET"
fi

echo "→ Verifying…"
codesign --verify --verbose=2 "$TARGET"
codesign --display --verbose=2 "$TARGET" 2>&1 | grep -E "^(Identifier|Authority|TeamIdentifier|Signature)" || true
echo "✓ Signed."
