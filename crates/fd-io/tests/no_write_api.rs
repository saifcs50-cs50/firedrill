//! Safety layer 3 — the gates Clippy cannot enforce.
//!
//! Clippy's `disallowed_methods` catches `std::fs::remove_file`. It does not
//! catch `libc::unlink`, and it does not notice when someone silences it with
//! an `#[allow]`. This test does both, and it runs under `cargo test`, which is
//! already the definition-of-done command.
//!
//! It reads source files as text on purpose. A structural analysis would be
//! more precise and far easier to fool; a grep over the actual bytes on disk is
//! what a reviewer would do, and it fails loudly when the shape of the code
//! changes underneath it.

use std::path::{Path, PathBuf};

/// The one file allowed to write. Everything else in the workspace must not.
const AUDITED_WRITE_SURFACE: &str = "crates/fd-io/src/raw.rs";

/// Four write functions, four allows. Change this only alongside a deliberate,
/// reviewed change to the audited surface.
const EXPECTED_ALLOW_COUNT: usize = 4;

const ALLOW_ATTRIBUTE: &str = "#[allow(clippy::disallowed_methods)]";

/// Mutating APIs that must not appear in any crate but fd-io.
const FORBIDDEN_WRITE_CALLS: &[&str] = &[
    "fs::remove_file",
    "fs::remove_dir",
    "fs::remove_dir_all",
    "fs::rename",
    "fs::copy",
    "fs::write",
    "fs::create_dir",
    "fs::set_permissions",
    "fs::hard_link",
    "fs::soft_link",
    "File::create",
    "OpenOptions",
];

/// Escape hatches that bypass Clippy entirely.
const FORBIDDEN_LOW_LEVEL: &[&str] = &[
    "libc::unlink",
    "libc::rmdir",
    "libc::rename",
    "libc::truncate",
    "libc::open",
    "nix::",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root is two levels above crates/fd-io")
        .to_path_buf()
}

/// Every production `.rs` file in the workspace. Test files are deliberately
/// excluded: fixtures must create files, and that is not the thing being
/// guarded against.
fn production_sources() -> Vec<PathBuf> {
    let root = workspace_root();
    let mut out = Vec::new();
    for base in [root.join("crates"), root.join("app/src-tauri/src")] {
        collect_rs(&base, &mut out);
    }
    out.retain(|p| {
        let text = p.to_string_lossy();
        text.contains("/src/") || text.ends_with("/src")
    });
    out.sort();
    out
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name == "target" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Substring match that will not fire in the middle of a longer identifier.
///
/// Written after a bare `contains("nix::")` matched `std::os::unix::fs` — a
/// read-only import. A gate that cries wolf gets deleted, so it has to be right.
fn contains_token(line: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(offset) = line[from..].find(needle) {
        let start = from + offset;
        let preceding = line[..start].chars().next_back();
        let boundary = preceding.is_none_or(|c| !c.is_alphanumeric() && c != '_');
        if boundary {
            return true;
        }
        from = start + needle.len();
    }
    false
}

fn relative(path: &Path) -> String {
    path.strip_prefix(workspace_root())
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

#[test]
fn the_workspace_has_exactly_one_audited_write_surface() {
    let mut found: Vec<(String, usize)> = Vec::new();

    for path in production_sources() {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        // Count attributes, not prose. This module's own documentation names
        // the attribute, and that must not inflate the audit.
        let count = text
            .lines()
            .filter(|line| line.trim_start().starts_with(ALLOW_ATTRIBUTE))
            .count();
        if count > 0 {
            found.push((relative(&path), count));
        }
    }

    assert_eq!(
        found.len(),
        1,
        "exactly one production file may silence the write lint, found: {found:?}"
    );
    assert_eq!(
        found[0].0, AUDITED_WRITE_SURFACE,
        "the audited write surface moved; if that is intentional, update this test deliberately"
    );
    assert_eq!(
        found[0].1, EXPECTED_ALLOW_COUNT,
        "{AUDITED_WRITE_SURFACE} now has {} write functions instead of {EXPECTED_ALLOW_COUNT}. \
         Every one of them is a way to modify a filesystem — review the addition on purpose.",
        found[0].1
    );
}

#[test]
fn no_crate_but_fd_io_names_the_mutating_filesystem_api() {
    let mut violations = Vec::new();

    for path in production_sources() {
        let relative_path = relative(&path);
        if relative_path.starts_with("crates/fd-io/") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };

        for (number, line) in text.lines().enumerate() {
            // Documentation may name these; executable code may not.
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") || trimmed.starts_with("*") {
                continue;
            }
            for needle in FORBIDDEN_WRITE_CALLS {
                if contains_token(line, needle) {
                    violations.push(format!("{relative_path}:{}: {needle}", number + 1));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "these files reach the filesystem outside fd-io:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn no_crate_but_fd_io_bypasses_clippy_with_raw_syscalls() {
    let mut violations = Vec::new();

    for path in production_sources() {
        let relative_path = relative(&path);
        if relative_path.starts_with("crates/fd-io/") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (number, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            for needle in FORBIDDEN_LOW_LEVEL {
                if contains_token(line, needle) {
                    violations.push(format!("{relative_path}:{}: {needle}", number + 1));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "raw syscalls bypass every lint in this project:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn only_fd_io_depends_on_libc_or_nix() {
    let root = workspace_root();
    let mut offenders = Vec::new();

    let Ok(crates) = std::fs::read_dir(root.join("crates")) else {
        panic!("crates directory should exist");
    };

    for entry in crates.flatten() {
        let manifest = entry.path().join("Cargo.toml");
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();

        let declares = text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .any(|l| l.trim_start().starts_with("libc") || l.trim_start().starts_with("nix"));

        if declares && name != "fd-io" {
            offenders.push(name);
        }
    }

    assert!(
        offenders.is_empty(),
        "only fd-io may depend on libc or nix; these crates also do: {offenders:?}"
    );
}

#[test]
fn unsafe_code_is_confined_to_the_one_place_that_needs_it() {
    let mut offenders = Vec::new();

    for path in production_sources() {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let relative_path = relative(&path);

        for (number, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") || trimmed.starts_with("#!") {
                continue;
            }
            // `unsafe_op_in_unsafe_fn` in a lint attribute is not unsafe code.
            if trimmed.contains("unsafe ") && !trimmed.contains("forbid(") {
                offenders.push(format!("{relative_path}:{}", number + 1));
            }
        }
    }

    // `statfs` is the only FFI call FireDrill makes, and it only reads.
    assert!(
        offenders
            .iter()
            .all(|o| o.starts_with("crates/fd-io/src/space.rs")),
        "unsafe code outside fd-io/src/space.rs: {offenders:?}"
    );
}
