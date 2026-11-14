#!/usr/bin/env bash
# ─────────────────────────────────────────────────────────────────────────────
# Safety layer 3, as a script you can read.
#
# `crates/fd-io/tests/no_write_api.rs` enforces all of this under `cargo test`.
# This script exists so a reviewer can see the same evidence in ten seconds
# without reading Rust, and so the audit can be run against a working tree that
# does not compile.
# ─────────────────────────────────────────────────────────────────────────────
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

FAIL=0
say()  { printf '%s\n' "$*"; }
pass() { printf '  \033[32m✓\033[0m %s\n' "$*"; }
fail() { printf '  \033[31m✗\033[0m %s\n' "$*"; FAIL=1; }

# Production sources only. Test fixtures must be able to create files; that is
# not the thing being guarded against.
sources() {
    find crates/*/src app/src-tauri/src -name '*.rs' 2>/dev/null | sort
}
sources_outside_fd_io() {
    sources | grep -v '^crates/fd-io/'
}

say ""
say "FireDrill write-surface audit"
say "============================="

say ""
say "1. Mutating filesystem API outside fd-io"
HITS=$(sources_outside_fd_io | xargs grep -nE \
    '(fs::(remove_file|remove_dir|remove_dir_all|rename|copy|write|create_dir|set_permissions|hard_link|soft_link)|File::create|OpenOptions)' \
    2>/dev/null | grep -vE ':[0-9]+: *(//|\*)')
if [[ -z "$HITS" ]]; then
    pass "no crate but fd-io names a mutating filesystem call"
else
    fail "mutating calls found outside fd-io:"; printf '%s\n' "$HITS" | sed 's/^/      /'
fi

say ""
say "2. Raw syscalls that bypass Clippy"
HITS=$(sources_outside_fd_io | xargs grep -nE '(^|[^A-Za-z0-9_])(libc|nix)::' 2>/dev/null \
    | grep -vE ':[0-9]+: *//')
if [[ -z "$HITS" ]]; then
    pass "no crate but fd-io reaches libc or nix"
else
    fail "raw syscalls found outside fd-io:"; printf '%s\n' "$HITS" | sed 's/^/      /'
fi

say ""
say "3. Crates declaring libc or nix"
HITS=$(grep -lE '^\s*(libc|nix)\s*=' crates/*/Cargo.toml 2>/dev/null | grep -v 'crates/fd-io/')
if [[ -z "$HITS" ]]; then
    pass "only fd-io depends on libc"
else
    fail "these crates also depend on libc or nix:"; printf '%s\n' "$HITS" | sed 's/^/      /'
fi

say ""
say "4. Lint suppressions"
ALLOWS=$(sources | xargs grep -c '^\s*#\[allow(clippy::disallowed_methods)\]' 2>/dev/null \
    | grep -v ':0$')
COUNT=$(sources | xargs grep -h -c '^\s*#\[allow(clippy::disallowed_methods)\]' 2>/dev/null \
    | paste -sd+ - | bc)
EXPECTED=4
if [[ "$ALLOWS" == "crates/fd-io/src/raw.rs:${EXPECTED}" ]]; then
    pass "exactly ${EXPECTED} write functions, all in crates/fd-io/src/raw.rs"
else
    fail "expected exactly ${EXPECTED} suppressions in crates/fd-io/src/raw.rs, found:"
    printf '%s\n' "${ALLOWS:-none}" | sed 's/^/      /'
    say "      (total across workspace: ${COUNT:-0})"
fi

say ""
say "5. Unsafe code"
HITS=$(sources | xargs grep -nE '(^|[^A-Za-z0-9_])unsafe ' 2>/dev/null \
    | grep -vE 'forbid\(|:[0-9]+: *//' | grep -v '^crates/fd-io/src/space.rs:')
if [[ -z "$HITS" ]]; then
    pass "unsafe confined to crates/fd-io/src/space.rs (the statfs read)"
else
    fail "unsafe outside fd-io/src/space.rs:"; printf '%s\n' "$HITS" | sed 's/^/      /'
fi

say ""
if [[ "$FAIL" -eq 0 ]]; then
    printf '\033[32mAudit passed.\033[0m FireDrill has one write surface: crates/fd-io/src/raw.rs\n\n'
else
    printf '\033[31mAudit FAILED.\033[0m\n\n'
fi
exit "$FAIL"
