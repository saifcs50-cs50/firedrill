#!/usr/bin/env bash
# ─────────────────────────────────────────────────────────────────────────────
# Create a stable self-signed code-signing identity for FireDrill.
#
# WHY THIS EXISTS
#
# Several FireDrill features need Full Disk Access. macOS ties a TCC grant to
# the binary's code signature. An ad-hoc signature (`codesign -s -`) is
# different on every build, so the grant is invalidated and the user is
# re-prompted every single time you rebuild. Signing every build with one
# stable self-signed identity makes the grant survive rebuilds.
#
# YOU MUST RUN THIS YOURSELF. It writes to your login keychain and macOS will
# prompt for your password. Run it once, then never again.
#
#     ./scripts/make-signing-cert.sh
#
# This identity is for local development only. It is not an Apple Developer ID
# and produces builds that only your own machine trusts.
# ─────────────────────────────────────────────────────────────────────────────
set -euo pipefail

IDENTITY_NAME="${FIREDRILL_SIGNING_IDENTITY:-FireDrill Dev}"
KEYCHAIN="${HOME}/Library/Keychains/login.keychain-db"
# LibreSSL is used deliberately: OpenSSL 3 defaults to PKCS#12 encryption that
# the macOS keychain cannot import without `-legacy`.
OPENSSL="/usr/bin/openssl"
# Throwaway password for a temporary .p12 that is deleted when the script exits.
P12_PASSWORD="$("$OPENSSL" rand -hex 16)"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

if security find-identity -v -p codesigning | grep -q "$IDENTITY_NAME"; then
    echo "✓ '$IDENTITY_NAME' already exists. Nothing to do."
    echo "  Delete it from Keychain Access first if you want to recreate it."
    exit 0
fi

echo "→ Generating a 10-year self-signed code-signing certificate…"
"$OPENSSL" req -x509 -newkey rsa:2048 -sha256 -days 3650 -nodes \
    -keyout "$WORK/key.pem" -out "$WORK/cert.pem" \
    -subj "/CN=${IDENTITY_NAME}/O=FireDrill/OU=Local Development" \
    -addext "basicConstraints=critical,CA:FALSE" \
    -addext "keyUsage=critical,digitalSignature" \
    -addext "extendedKeyUsage=critical,codeSigning" \
    2>/dev/null

echo "→ Packaging into PKCS#12…"
"$OPENSSL" pkcs12 -export \
    -out "$WORK/firedrill.p12" \
    -inkey "$WORK/key.pem" -in "$WORK/cert.pem" \
    -name "$IDENTITY_NAME" \
    -passout "pass:${P12_PASSWORD}"

echo "→ Importing into your login keychain (macOS will prompt)…"
security import "$WORK/firedrill.p12" \
    -k "$KEYCHAIN" \
    -P "$P12_PASSWORD" \
    -T /usr/bin/codesign \
    -T /usr/bin/security

echo "→ Trusting it for code signing (macOS will prompt again)…"
security add-trusted-cert -r trustRoot -p codeSign -k "$KEYCHAIN" "$WORK/cert.pem"

echo "→ Allowing codesign to use the key without prompting on every build…"
# Without this, every single build pops an "allow access to key" dialog.
security set-key-partition-list \
    -S apple-tool:,apple:,codesign: \
    -s -k "" "$KEYCHAIN" >/dev/null 2>&1 || \
    echo "  (skipped — you may get a keychain prompt on the first signed build)"

echo
if security find-identity -v -p codesigning | grep -q "$IDENTITY_NAME"; then
    echo "✓ Done. '$IDENTITY_NAME' is ready."
    security find-identity -v -p codesigning | grep "$IDENTITY_NAME"
    echo
    echo "Every build is now signed with it by scripts/sign.sh, so the Full Disk"
    echo "Access grant you give FireDrill will survive rebuilds."
else
    echo "✗ The identity was not created. Check the output above."
    exit 1
fi
