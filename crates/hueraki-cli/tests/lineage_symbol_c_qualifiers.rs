//! Process tests for C qualifiers and attributes around the type name in the
//! symbol lookup of symbol-anchored lineage spans (issue #115, ADR-0009).
//!
//! In a file of no known family (`a.c`) the lookup used to misread three
//! forms, and `raki lineage attach --symbol Gate` was refused:
//!
//! * `struct Gate const g = { 0 };` counted as a second definition of `Gate`.
//!   A qualifier (`const`, `volatile`) then a variable name is a declaration.
//! * `struct __attribute__((packed)) Gate { ... };` was not seen as a
//!   definition. Attributes between the keyword and the name are skipped.
//! * `struct Gate __attribute__((unused)) final(void) { ... }` counted as a
//!   second definition. A word after an attribute is a function or variable
//!   name, even when it is a modifier word such as `final`.
//!
//! The inputs and the commands are the three repro commands of the issue.
//!
//! These spawn the compiled `raki` binary. Same style as
//! `tests/lineage_symbol_modifier_names.rs`: zero external test crates, RAII
//! temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-cqual-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>` with `cwd` as the working directory, so the default
/// `./.hueraki/store` applies and relative span files resolve.
fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

/// The spec the issue's repro commands copy to `s.reqspec`.
fn fixture_spec() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("conflict-priority-winner.reqspec")
}

/// The repro of the issue: write `content` to `a.c` next to the fixture spec
/// in a fresh directory, add one invariant, and attach `Gate` by symbol.
fn attach_gate(tag: &str, content: &str) -> Run {
    let tmp = TempDirGuard::new(tag);
    let dir = tmp.path();
    std::fs::copy(fixture_spec(), dir.join("s.reqspec")).expect("copy fixture spec");
    std::fs::write(dir.join("a.c"), content).expect("write a.c");
    let r = run_in(
        dir,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_cta_red_center",
            "--title",
            "T",
            "--spec",
            "s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "{tag}: invariant add failed: {}", r.stderr);
    run_in(
        dir,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "a.c",
            "--symbol",
            "Gate",
            "--by",
            "alice@example.com",
        ],
    )
}

/// The attach exits 0 and anchors the span on `lines` (`START-END`).
fn assert_attached(tag: &str, content: &str, lines: &str) {
    let r = attach_gate(tag, content);
    assert_eq!(
        r.code, 0,
        "{tag}: stdout: {} stderr: {}\n{content}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains(&format!(
            "appended span a.c:{lines} (anchored on symbol `Gate`)"
        )),
        "{tag}: stdout: {}",
        r.stdout
    );
}

/// The attach is refused (exit 1) and stderr holds `reason`.
fn assert_refused(tag: &str, content: &str, reason: &str) {
    let r = attach_gate(tag, content);
    assert_eq!(
        r.code, 1,
        "{tag}: stdout: {} stderr: {}\n{content}",
        r.stdout, r.stderr
    );
    assert!(r.stderr.contains(reason), "{tag}: stderr: {}", r.stderr);
}

#[test]
fn qualifier_after_the_name_is_a_declaration() {
    // Issue repro 1.
    assert_attached(
        "const",
        "struct Gate { int a; };\nstruct Gate const g = { 0 };\n",
        "1-1",
    );
    assert_attached(
        "volatile",
        "struct Gate { int a; };\nstruct Gate volatile g;\n",
        "1-1",
    );
    assert_attached(
        "brace-init",
        "struct Gate { int a; };\nstruct Gate const g{1};\n",
        "1-1",
    );
    // Alone, the declaration is no definition at all.
    assert_refused(
        "const-alone",
        "struct Gate const g = { 0 };\n",
        "no definition of it was found",
    );
}

#[test]
fn attribute_before_the_name_is_skipped() {
    // Issue repro 2.
    assert_attached(
        "packed",
        "struct __attribute__((packed)) Gate { int a; };\n",
        "1-1",
    );
    assert_attached(
        "two-groups",
        "struct __attribute__((packed)) __declspec(align(16)) Gate {\n  int a;\n};\n",
        "1-3",
    );
    assert_attached(
        "quoted-argument",
        "class __attribute__((visibility(\"default\"))) Gate : public Base {\n  int a;\n};\n",
        "1-3",
    );
    // The declaration rules still apply behind the attribute.
    assert_attached(
        "declaration",
        "struct __attribute__((packed)) Gate { int a; };\n\
         struct __attribute__((packed)) Gate g;\n\
         struct __attribute__((packed)) Gate *make(void) { return 0; }\n",
        "1-1",
    );
    // Two definitions are still refused: the claim
    // `claim_lineage_symbol_attach_needs_one_definition`.
    assert_refused(
        "two-definitions",
        "struct Gate { int a; };\nstruct __attribute__((packed)) Gate { int a; };\n",
        "2 definitions of it were found (lines 1, 2)",
    );
}

#[test]
fn modifier_word_after_an_attribute_is_a_name() {
    // Issue repro 3.
    assert_attached(
        "final-function",
        "struct Gate { int a; };\nstruct Gate __attribute__((unused)) final(void) { return; }\n",
        "1-1",
    );
    // The attribute of a definition still leads to its body.
    assert_attached(
        "attribute-body",
        "struct Gate __attribute__((packed)) {\n  int a;\n};\n",
        "1-3",
    );
    assert_refused(
        "final-function-alone",
        "struct Gate __attribute__((unused)) final(void) { return; }\n",
        "no definition of it was found",
    );
}
