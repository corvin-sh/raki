//! Process tests for names that are also modifier words in the symbol lookup
//! of symbol-anchored lineage spans (issue #110, ADR-0009).
//!
//! In a file of no known family a word such as `final`, `internal` or `with`
//! between a type name and its body marks a definition (`struct Gate final {`,
//! `class Gate internal constructor(...) {`). In C the same word can be the
//! name of a variable: `struct Gate internal = { 0 };` used to count as a
//! second definition of `Gate`, and the attach was refused as ambiguous. The
//! byte after the word now decides: `=`, `;`, `[`, `,` or `)` make it a
//! variable or a parameter, anything else a modifier.
//!
//! These spawn the compiled `raki` binary. Same style as
//! `tests/lineage_symbol_regex.rs`: zero external test crates, RAII temp-dir
//! guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-modname-{tag}-{pid}-{nanos}-{seq}"));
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

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir for write_file");
    }
    std::fs::write(&path, content).expect("write_file");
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

const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n";

/// The one real definition of `Gate` in the C examples: lines 1-3.
const GATE: &str = "struct Gate {\n  int a;\n};\n";

/// Write `content` to `file` in a fresh workspace with one invariant, and run
/// `raki lineage attach` without `--lines` (the symbol-anchored form) on
/// `Gate`.
fn attach_gate(tag: &str, file: &str, content: &str) -> Run {
    let tmp = TempDirGuard::new(tag);
    let ws = tmp.path().join("ws");
    write_file(&ws, "spec/s.reqspec", SPEC);
    write_file(&ws, file, content);
    let r = run_in(
        &ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "Author may not approve",
            "--spec",
            "spec/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
    run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            file,
            "--symbol",
            "Gate",
            "--by",
            "al@example.com",
        ],
    )
}

/// `Gate` in `content` resolves to exactly one definition, on `lines`
/// (`START-END`).
fn assert_resolves(tag: &str, file: &str, content: &str, lines: &str) {
    let r = attach_gate(tag, file, content);
    assert_eq!(
        r.code, 0,
        "{tag}: stdout: {} stderr: {}\n{content}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains(&format!(
            "appended span {file}:{lines} (anchored on symbol `Gate`)"
        )),
        "{tag}: {}\n{content}",
        r.stdout
    );
}

/// `content` holds no definition of `Gate`: the attach is refused.
fn assert_not_found(tag: &str, file: &str, content: &str) {
    let r = attach_gate(tag, file, content);
    assert_ne!(
        r.code, 0,
        "{tag}: stdout: {} stderr: {}\n{content}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("no definition of it was found"),
        "{tag}: {}\n{content}",
        r.stderr
    );
    assert!(!r.stdout.contains("appended span"), "{tag}: {}", r.stdout);
}

// ---------------------------------------------------------------------------
// the issue's example
// ---------------------------------------------------------------------------

#[test]
fn a_c_variable_named_internal_is_not_a_second_definition() {
    let content = "struct Gate { int a; };\n\n\nstruct Gate internal = { 0 };\n";
    let r = attach_gate("issue", "a.c", content);
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains("appended span a.c:1-1 (anchored on symbol `Gate`)"),
        "{}",
        r.stdout
    );
    assert!(
        !r.stderr.contains("definitions of it were found"),
        "{}",
        r.stderr
    );

    // The two lines of the issue, one after the other.
    assert_resolves(
        "issue-adjacent",
        "a.c",
        "struct Gate { int a; };\nstruct Gate internal = { 0 };\n",
        "1-1",
    );
    // The form that always worked.
    assert_resolves(
        "issue-g",
        "a.c",
        "struct Gate { int a; };\nstruct Gate g = { 0 };\n",
        "1-1",
    );
}

#[test]
fn a_variable_named_like_any_modifier_word_is_not_a_definition() {
    for word in [
        "final",
        "sealed",
        "abstract",
        "private",
        "protected",
        "public",
        "internal",
        "constructor",
        "extends",
        "implements",
        "with",
        "permits",
        "where",
    ] {
        assert_resolves(
            &format!("brace-{word}"),
            "src/a.c",
            &format!("{GATE}\nstruct Gate {word} = {{ 0 }};\n"),
            "1-3",
        );
    }
}

#[test]
fn only_a_variable_named_like_a_modifier_is_not_found() {
    assert_not_found("only", "a.c", "struct Gate internal = { 0 };\n");
    assert_not_found("only-final", "a.c", "struct Gate final = { 0 };\n");
}

#[test]
fn other_declaration_forms_with_a_modifier_name_stay_not_definitions() {
    for (tag, declaration) in [
        ("semi", "struct Gate internal;\n"),
        ("array", "struct Gate final[2];\n"),
        ("comma", "struct Gate with, where;\n"),
        ("call", "struct Gate internal = make();\n"),
        (
            "param",
            "int use(struct Gate internal) {\n  return internal.a;\n}\n",
        ),
    ] {
        assert_resolves(tag, "a.c", &format!("{GATE}\n{declaration}"), "1-3");
        assert_not_found(&format!("{tag}-alone"), "a.c", declaration);
    }
}

// ---------------------------------------------------------------------------
// definitions that use a modifier word
// ---------------------------------------------------------------------------

#[test]
fn definitions_with_a_modifier_word_still_resolve() {
    for (tag, file, content, lines) in [
        (
            "cpp-final",
            "a.cpp",
            "struct Gate final {\n  int a;\n};\n",
            "1-3",
        ),
        (
            "cpp-final-base",
            "a.cpp",
            "class Gate final : public Base {\n  int a;\n};\n",
            "1-3",
        ),
        (
            "java-extends",
            "A.java",
            "class Gate extends Base {\n  int a;\n}\n",
            "1-3",
        ),
        (
            "java-implements",
            "A.java",
            "class Gate implements A, B {\n  int a;\n}\n",
            "1-3",
        ),
        (
            "java-permits",
            "A.java",
            "class Gate permits A, B {\n  int a;\n}\n",
            "1-3",
        ),
        (
            "scala-with",
            "a.scala",
            "class Gate extends A with B {\n  def x = 1\n}\n",
            "1-3",
        ),
        (
            "scala-private",
            "a.scala",
            "class Gate private (val a: Int) {\n  def x = 1\n}\n",
            "1-3",
        ),
        (
            "kt-internal",
            "a.kt",
            "class Gate internal constructor(val a: Int) {\n  fun x() = 1\n}\n",
            "1-3",
        ),
        (
            "cs-where",
            "a.cs",
            "class Gate<T> where T : new() {\n  int a;\n}\n",
            "1-3",
        ),
        // `sealed`, `abstract`, `public` and `protected` where the language
        // puts them.
        (
            "java-sealed",
            "A.java",
            "public sealed class Gate permits A, B {\n  int a;\n}\n",
            "1-3",
        ),
        (
            "java-abstract",
            "A.java",
            "public abstract class Gate {\n  int a;\n}\n",
            "1-3",
        ),
        (
            "kt-public",
            "a.kt",
            "class Gate public constructor(val a: Int) {\n  fun x() = 1\n}\n",
            "1-3",
        ),
        (
            "scala-protected",
            "a.scala",
            "class Gate protected (val a: Int) {\n  def x = 1\n}\n",
            "1-3",
        ),
        (
            "cpp-public-base",
            "a.cpp",
            "class Gate : public Base {\n  int a;\n};\n",
            "1-3",
        ),
    ] {
        assert_resolves(tag, file, content, lines);
    }
}

// ---------------------------------------------------------------------------
// C attributes
// ---------------------------------------------------------------------------

#[test]
fn a_struct_with_an_attribute_before_its_body_is_a_definition() {
    assert_resolves(
        "attribute",
        "a.c",
        "struct Gate __attribute__((packed)) {\n  int a;\n};\n",
        "1-3",
    );
}

#[test]
fn a_struct_with_a_declspec_before_its_body_is_a_definition() {
    assert_resolves(
        "declspec",
        "a.c",
        "struct Gate __declspec(align(16)) {\n  int a;\n};\n",
        "1-3",
    );
}

/// What follows the closing paren of an attribute decides, not its `(`: a
/// function that returns the struct and a variable of the struct type are
/// declarations, and so is a variable declared with `alignas`.
#[test]
fn an_attribute_on_a_function_or_a_variable_is_not_a_second_definition() {
    for (tag, rest) in [
        (
            "attribute-function",
            "struct Gate __attribute__((unused)) make(void) {\n  return 0;\n}\n",
        ),
        (
            "attribute-variable",
            "struct Gate __attribute__((unused)) g = { 0 };\n",
        ),
        (
            "declspec-function",
            "struct Gate __declspec(dllexport) make(void) {\n  return 0;\n}\n",
        ),
        (
            "declspec-variable",
            "struct Gate __declspec(dllexport) g = { 0 };\n",
        ),
        ("alignas-variable", "struct Gate alignas(16) g = { 0 };\n"),
        // A word that is not a modifier after the attribute: the generic
        // rule must not read the `g` after `const` as a definition.
        (
            "attribute-const-variable",
            "struct Gate __attribute__((unused)) const g = { 0 };\n",
        ),
        // No word after the closing paren, but `*`, `&` or `;`.
        (
            "attribute-pointer-function",
            "struct Gate __attribute__((unused)) *make(void) {\n  return 0;\n}\n",
        ),
        (
            "attribute-reference-function",
            "struct Gate __attribute__((unused)) &make(void) {\n  return g;\n}\n",
        ),
        (
            "declspec-pointer-function",
            "struct Gate __declspec(dllexport) *make(void) {\n  return 0;\n}\n",
        ),
        (
            "attribute-forward-declaration",
            "struct Gate __attribute__((unused));\n",
        ),
    ] {
        assert_resolves(tag, "a.c", &format!("{GATE}{rest}"), "1-3");
        assert_not_found(&format!("{tag}-alone"), "a.c", rest);
    }
}

#[test]
fn a_function_that_returns_the_struct_is_still_not_a_definition() {
    assert_not_found(
        "returns",
        "a.c",
        "struct Gate make(void) {\n  struct Gate g;\n  return g;\n}\n",
    );
    assert_not_found(
        "returns-pointer",
        "a.c",
        "struct Gate *make(void) {\n  return 0;\n}\n",
    );
    assert_resolves(
        "returns-next-to-definition",
        "a.c",
        &format!("{GATE}\nstruct Gate make(void) {{\n  struct Gate g;\n  return g;\n}}\n"),
        "1-3",
    );
}
