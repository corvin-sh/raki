//! Process tests for JS/TS regular-expression literals in the symbol lookup
//! of symbol-anchored lineage spans (issue #107, ADR-0009).
//!
//! A brace inside a regex literal (`/}/`) used to end the definition early:
//! the span was stored on a short range and a later edit below it went
//! unseen. The scanner now masks a regex literal like a string, and tells it
//! from a division by the code token before the `/`.
//!
//! These spawn the compiled `raki` binary. Same style as
//! `tests/lineage_symbol_anchor.rs`: zero external test crates, RAII temp-dir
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
        let path = std::env::temp_dir().join(format!("raki-regex-{tag}-{pid}-{nanos}-{seq}"));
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

/// The example of issue #107: `g` is on lines 1-4.
const ISSUE_SOURCE: &str = "\
function g(s: string) {
  const re = /}/;
  return re.test(s);
}
";

const CLOSURE_JSON: [&str; 5] = ["check", "--coverage", "--strict", "--format", "json"];

/// A workspace `<tmp>/ws` with a spec and an empty store.
fn workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "spec/s.reqspec", SPEC);
    ws
}

fn add_invariant(ws: &Path, id: &str) {
    let r = run_in(
        ws,
        &[
            "invariant",
            "add",
            "--id",
            id,
            "--claim",
            "claim_a",
            "--title",
            "Author may not approve",
            "--spec",
            "spec/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
}

/// `raki lineage attach` without `--lines`: the symbol-anchored form.
fn attach_symbol(ws: &Path, id: &str, file: &str, symbol: &str) -> Run {
    run_in(
        ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            id,
            "--file",
            file,
            "--symbol",
            symbol,
            "--by",
            "al@example.com",
        ],
    )
}

/// Write `content` to `file` in a fresh workspace, attach `symbol` and
/// assert the attach lands on `lines` (`START-END`).
fn assert_resolves(tag: &str, file: &str, content: &str, symbol: &str, lines: &str) {
    let tmp = TempDirGuard::new(tag);
    let ws = workspace(&tmp);
    write_file(&ws, file, content);
    add_invariant(&ws, "REQ-INV-001");
    let r = attach_symbol(&ws, "REQ-INV-001", file, symbol);
    assert_eq!(
        r.code, 0,
        "{tag}: stdout: {} stderr: {}\n{content}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains(&format!(
            "appended span {file}:{lines} (anchored on symbol `{symbol}`)"
        )),
        "{tag}: {}\n{content}",
        r.stdout
    );
}

/// `function g` with `body` as its lines 2.., a `return` line and the closing
/// brace, then one more statement so a range that runs too far shows. Returns
/// the text and the line of the closing brace.
fn function_with(body: &str) -> (String, usize) {
    let text = format!("function g(s: string) {{\n{body}\n  return s;\n}}\nconst after = 1;\n");
    let end = text.lines().count() - 1;
    (text, end)
}

/// The issue's workspace: `src/g.ts` ([`ISSUE_SOURCE`]) with one
/// symbol-anchored span on `g`, attached on lines 1-4.
fn issue_workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = workspace(tmp);
    write_file(&ws, "src/g.ts", ISSUE_SOURCE);
    add_invariant(&ws, "REQ-INV-001");
    let r = attach_symbol(&ws, "REQ-INV-001", "src/g.ts", "g");
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    assert!(
        r.stdout
            .contains("appended span src/g.ts:1-4 (anchored on symbol `g`)"),
        "{}",
        r.stdout
    );
    ws
}

fn assert_changed(ws: &Path, line_start: u32, line_end: u32) {
    let r = run_in(ws, &CLOSURE_JSON);
    assert_eq!(r.code, 1, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        format!(
            r#"{{"total":1,"failures":1,"entries":[{{"id":"REQ-INV-001","status":"stale-lineage","reason":"1 span(s) changed, 0 out of range, 0 broken","spans":[{{"file":"src/g.ts","line_start":{line_start},"line_end":{line_end},"state":"changed"}}]}}],"span_states":{{"ok":0,"changed":1,"out-of-range":0,"broken":0}},"strict":true}}"#
        )
    );
}

// ---------------------------------------------------------------------------
// the issue's example
// ---------------------------------------------------------------------------

#[test]
fn a_closing_brace_in_a_regex_literal_does_not_end_the_definition() {
    let tmp = TempDirGuard::new("issue");
    let ws = issue_workspace(&tmp);

    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        r#"{"total":1,"failures":0,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{"file":"src/g.ts","line_start":1,"line_end":4,"state":"ok"}]}],"span_states":{"ok":1,"changed":0,"out-of-range":0,"broken":0},"strict":true}"#
    );
}

#[test]
fn an_edit_below_the_regex_line_is_reported_as_changed() {
    // Line 3.
    let tmp = TempDirGuard::new("edit3");
    let ws = issue_workspace(&tmp);
    write_file(
        &ws,
        "src/g.ts",
        &ISSUE_SOURCE.replace("  return re.test(s);\n", "  return !re.test(s);\n"),
    );
    assert_changed(&ws, 1, 4);

    // Line 4 (the closing brace gets a trailing statement).
    let tmp = TempDirGuard::new("edit4");
    let ws = issue_workspace(&tmp);
    write_file(
        &ws,
        "src/g.ts",
        "function g(s: string) {\n  const re = /}/;\n  return re.test(s);\n} // edited\n",
    );
    assert_changed(&ws, 1, 4);
}

#[test]
fn lines_inserted_above_the_function_leave_the_span_ok() {
    let tmp = TempDirGuard::new("above");
    let ws = issue_workspace(&tmp);
    write_file(
        &ws,
        "src/g.ts",
        &format!("// header\nconst n = 4 / 2;\n\n{ISSUE_SOURCE}"),
    );
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains(r#""spans":[{"file":"src/g.ts","line_start":4,"line_end":7,"state":"ok"}]"#),
        "{}",
        r.stdout
    );
}

#[test]
fn an_opening_brace_in_a_regex_literal_no_longer_hides_the_definition() {
    assert_resolves(
        "open",
        "src/g.ts",
        "function g(s: string) {\n  const re = /{/;\n  return re.test(s);\n}\n",
        "g",
        "1-4",
    );
}

// ---------------------------------------------------------------------------
// the inside of a regex literal
// ---------------------------------------------------------------------------

#[test]
fn escapes_and_character_classes_do_not_end_the_regex_literal() {
    for (tag, line) in [
        ("class", "  const re = /[/}]/;"),
        ("escape", "  const re = /\\/}/;"),
        ("flags", "  const re = /\\}{/g;"),
        ("classesc", "  const re = /[\\]/}{]+/giu;"),
    ] {
        let (text, end) = function_with(line);
        assert_resolves(tag, "src/g.ts", &text, "g", &format!("1-{end}"));
    }
}

#[test]
fn a_quote_or_a_backtick_in_a_regex_literal_does_not_mask_the_code_after_it() {
    for (tag, line) in [
        ("dquote", "  const re = /\"/; if (s) { s = s + 1; }"),
        ("squote", "  const re = /'/; if (s) { s = s + 1; }"),
        // An unpaired backtick used to open a template that ran to the end
        // of the file.
        (
            "backtick",
            "  const re = /`/;\n  if (s) {\n    s = `${s}`;\n  }",
        ),
        (
            "call",
            "  s = s.replace(/[\"'`]/g, '');\n  if (s) {\n    s = '}';\n  }",
        ),
    ] {
        let (text, end) = function_with(line);
        assert_resolves(tag, "src/g.ts", &text, "g", &format!("1-{end}"));
    }
}

// ---------------------------------------------------------------------------
// regex or division
// ---------------------------------------------------------------------------

#[test]
fn a_division_is_not_read_as_a_regex_literal() {
    for (tag, line) in [
        ("plain", "  const r = a / b; const q = (a) / 2 / c;"),
        // Were the first `/` a regex opener, `/ y } /` would hide a brace.
        ("brace", "  const o = { v: x / y } / z;"),
        ("index", "  const o = { v: a[0] / y } / z;"),
        ("paren", "  if (s) { s = (a) / 2 } s = b / 2;"),
        ("number", "  if (s) { s = 4 / 2 } s = b / 2;"),
        ("string", "  if (s) { s = 'a' / 2 } s = b / 2;"),
        ("postfix", "  if (s) { s = i++ / 2 } s = b / 2;"),
    ] {
        let (text, end) = function_with(line);
        assert_resolves(tag, "src/g.ts", &text, "g", &format!("1-{end}"));
    }
}

#[test]
fn a_regex_literal_after_a_keyword_or_an_operator_is_masked() {
    for (tag, line) in [
        ("return", "  if (s) return /}/.test(s);"),
        ("typeof", "  const t = typeof /{/;"),
        ("arg", "  s = s.split(/}/).join(',');"),
        ("comma", "  s = f(s, /{/);"),
        ("colon", "  const o = s ? /}/ : /{/;"),
        ("arrow", "  const f = () => /{/;"),
        ("comment", "  const re = /* why */ /}/;"),
    ] {
        let (text, end) = function_with(line);
        assert_resolves(tag, "src/g.ts", &text, "g", &format!("1-{end}"));
    }
}

#[test]
fn a_regex_literal_never_runs_past_the_end_of_its_line() {
    // `= /` is a regex position, and no `/` closes it on the line: nothing
    // is masked, so the `/}/`-looking text two lines down cannot pair with it.
    let (text, end) = function_with("  const half = s.length\n    / 2;\n  const t = '/';");
    assert_resolves("stray", "src/g.ts", &text, "g", &format!("1-{end}"));

    let (text, end) = function_with("  const x = (\n    / 2);\n  if (s) { s = 1 / 2; }");
    assert_resolves("stray2", "src/g.ts", &text, "g", &format!("1-{end}"));
}

#[test]
fn comments_in_script_files_are_still_comments() {
    for (tag, line) in [
        ("line", "  const a = 1; // } /{/ '"),
        ("block", "  const a = 1; /* } /{/ ' */"),
        ("blockml", "  /* }\n   * /{/\n   */"),
    ] {
        let (text, end) = function_with(line);
        assert_resolves(tag, "src/g.ts", &text, "g", &format!("1-{end}"));
    }
}

// ---------------------------------------------------------------------------
// JSX
// ---------------------------------------------------------------------------

#[test]
fn jsx_closing_tags_do_not_open_a_regex_literal() {
    assert_resolves(
        "jsx",
        "src/view.tsx",
        "export function View({ x, y }: Props) {\n  return <a>{x}</a><b>{y}</b>;\n}\n\nexport const after = 1;\n",
        "View",
        "1-3",
    );
    assert_resolves(
        "jsxself",
        "src/view.jsx",
        "function View(props) {\n  return (\n    <div>\n      <img src={props.src} /><br />\n      <p title=\"t\">{props.x}</p>\n    </div>\n  );\n}\n\nconst after = 1;\n",
        "View",
        "1-8",
    );
}

// ---------------------------------------------------------------------------
// other languages
// ---------------------------------------------------------------------------

#[test]
fn the_regex_rule_is_not_applied_outside_script_files() {
    // `= /` would be a regex position in a Script file, and the second `/`
    // would close it and hide the brace in between.
    assert_resolves(
        "rust",
        "src/m.rs",
        "fn g(a: u32, b: u32) -> u32 {\n    let v = [a / b, if a > b { a / b } else { b }];\n    v[0] / 2\n}\n\nfn after() {}\n",
        "g",
        "1-4",
    );
    assert_resolves(
        "go",
        "src/m.go",
        "package m\n\nfunc g(a, b int) int {\n\tv := a / b\n\tif v > 1 { v = v / 2 }\n\treturn v / 2\n}\n\nfunc after() {}\n",
        "g",
        "3-7",
    );
    assert_resolves(
        "python",
        "src/m.py",
        "def g(a, b):\n    v = {'k': a / b}\n    return v['k'] / 2\n\n\ndef after():\n    pass\n",
        "g",
        "1-3",
    );
    assert_resolves(
        "other",
        "src/m.kt",
        "fun g(a: Int, b: Int): Int {\n    val v = a / b\n    if (v > 1) { return v / 2 }\n    return v\n}\n\nfun after() {}\n",
        "g",
        "1-5",
    );
}
