//! Process tests for the work bound of the symbol lookup behind
//! symbol-anchored lineage spans (issue #108, ADR-0009).
//!
//! For each definition of the symbol the scanner used to walk to the end of
//! the file when the definition never closed. A file of repeated unclosed
//! definitions (`fn a(){` a hundred thousand times, about 1 MiB, far below
//! the 8 MiB read cap) made the lookup quadratic: `raki lineage attach
//! --symbol` did not finish within 20 seconds on it, and every reader of a
//! symbol-anchored span does the same lookup. The lookup now has one work
//! allowance per file; a lookup that uses it up is refused with its own
//! reason and never resolved to a range.
//!
//! Every `raki` process here runs under a deadline: it is killed and the
//! test fails when the deadline passes, so a regression cannot hang the run.
//!
//! These spawn the compiled `raki` binary. Same style as
//! `tests/lineage_symbol_regex.rs`: zero external test crates, RAII temp-dir
//! guard, `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Every `raki` run of this file must exit within this time.
const DEADLINE: Duration = Duration::from_secs(10);

/// Size of the hostile files: a little over 1 MiB.
const HOSTILE_BYTES: usize = 1024 * 1024 + 4096;

/// The read cap of a lineage target (`MAX_TARGET_BYTES`).
const READ_CAP_BYTES: usize = 8 * 1024 * 1024;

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
        let path = std::env::temp_dir().join(format!("raki-scan-{tag}-{pid}-{nanos}-{seq}"));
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

fn read_store(ws: &Path) -> String {
    std::fs::read_to_string(ws.join(".hueraki/store/store.txt")).expect("read store.txt")
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>` with `cwd` as the working directory, so the default
/// `./.hueraki/store` applies and relative span files resolve.
///
/// The child must exit within [`DEADLINE`]. When it does not, it is killed
/// and the test panics. Its output goes to files, not pipes, so a child that
/// prints much cannot block on a full pipe while this waits.
fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let out_path = cwd.join(format!(".raki-test-{seq}.stdout"));
    let err_path = cwd.join(format!(".raki-test-{seq}.stderr"));
    let out = std::fs::File::create(&out_path).expect("create stdout file");
    let err = std::fs::File::create(&err_path).expect("create stderr file");
    let started = Instant::now();
    let mut child = raki_env::command()
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .spawn()
        .expect("spawn raki");
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait for raki") {
            break status;
        }
        if started.elapsed() >= DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "raki {args:?} did not exit within {} s and was killed",
                DEADLINE.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let read = |path: &Path| {
        let text =
            String::from_utf8(std::fs::read(path).expect("read output file")).expect("output utf8");
        let _ = std::fs::remove_file(path);
        text
    };
    Run {
        code: status.code().unwrap_or(-1),
        stdout: read(&out_path),
        stderr: read(&err_path),
    }
}

const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n";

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

/// `unit` repeated until the text is at least [`HOSTILE_BYTES`] long.
fn repeated(unit: &str) -> String {
    let text = unit.repeat(HOSTILE_BYTES / unit.len() + 1);
    assert!(text.len() >= 1024 * 1024 && text.len() < READ_CAP_BYTES);
    text
}

/// Why the attach of a hostile file is refused.
#[derive(Clone, Copy, PartialEq)]
enum Refusal {
    /// The lookup used up its work allowance.
    ScanLimit,
    /// Every definition closes: there are just very many of them.
    Ambiguous,
}

/// One hostile file: its tag, its name, its content, the symbol looked up
/// and the reason the lookup must give.
struct Hostile {
    tag: &'static str,
    file: &'static str,
    content: String,
    symbol: &'static str,
    refusal: Refusal,
}

fn hostile(
    tag: &'static str,
    file: &'static str,
    content: String,
    symbol: &'static str,
    refusal: Refusal,
) -> Hostile {
    Hostile {
        tag,
        file,
        content,
        symbol,
        refusal,
    }
}

/// Files of one line repeated, each a little over 1 MiB.
fn hostile_files() -> Vec<Hostile> {
    use Refusal::{Ambiguous, ScanLimit};
    let unclosed = |tag, file, unit: &str| hostile(tag, file, repeated(unit), "a", ScanLimit);
    vec![
        // Rust
        unclosed("rs-brace", "src/f.rs", "fn a(){\n"),
        unclosed("rs-paren", "src/f.rs", "fn a(\n"),
        unclosed("rs-oneline", "src/f.rs", "fn a(){ "),
        unclosed("rs-generic", "src/f.rs", "fn a<T>(\n"),
        unclosed("rs-angle", "src/f.rs", "fn a<\n"),
        unclosed("rs-const", "src/f.rs", "const a: u8 = [\n"),
        hostile(
            "rs-balanced",
            "src/f.rs",
            repeated("fn a(){}\n"),
            "a",
            Ambiguous,
        ),
        hostile(
            "rs-scoped",
            "src/f.rs",
            format!("impl G {{\n{}}}\n", repeated("fn a(){}\n")),
            "G::a",
            Ambiguous,
        ),
        hostile(
            "rs-scoped-unclosed",
            "src/f.rs",
            format!("impl G {{\n{}", repeated("fn a(){\n")),
            "G::a",
            ScanLimit,
        ),
        // Python
        unclosed("py-paren", "src/f.py", "def a(\n"),
        unclosed("py-oneline", "src/f.py", "def a( "),
        hostile(
            "py-indented",
            "src/f.py",
            repeated("def a():\n "),
            "a",
            Ambiguous,
        ),
        hostile(
            "py-scoped",
            "src/f.py",
            format!("class G:\n{}", repeated("  def a(): pass\n")),
            "G.a",
            Ambiguous,
        ),
        // TypeScript
        unclosed("ts-function", "src/f.ts", "function a(){\n"),
        unclosed("ts-method", "src/f.ts", "a(){\n"),
        unclosed("ts-call", "src/f.ts", "a(\n"),
        unclosed("ts-generic", "src/f.ts", "a<T>(\n"),
        unclosed("ts-angle", "src/f.ts", "a<\n"),
        unclosed("ts-return-type", "src/f.ts", "a(): x\n"),
        unclosed("ts-type", "src/f.ts", "type a<\n"),
        unclosed("ts-const", "src/f.ts", "const a = [\n"),
        hostile(
            "ts-regex",
            "src/f.ts",
            format!("function a() {{}}\n{}\n", repeated("=/[")),
            "a",
            ScanLimit,
        ),
        // Go
        unclosed("go-method", "src/f.go", "func (g *G) a(\n"),
        unclosed("go-receiver", "src/f.go", "func (g *G) a(){\n"),
        // No known family
        unclosed("c-struct", "src/f.c", "struct a {\n"),
        unclosed("c-oneline", "src/f.c", "struct a { "),
    ]
}

/// Assert that `r` is a refused attach of `h`: non-zero exit and one line on
/// stderr that names the symbol and the file and gives the expected reason.
fn assert_refused(h: &Hostile, r: &Run) {
    let tag = h.tag;
    assert_eq!(
        r.code, 1,
        "{tag}: stdout: {} stderr: {}",
        r.stdout, r.stderr
    );
    assert_eq!(
        r.stderr.trim_end().lines().count(),
        1,
        "{tag}: {}",
        r.stderr
    );
    assert!(r.stderr.len() < 1024, "{tag}: {} bytes", r.stderr.len());
    assert!(
        r.stderr.contains(&format!("`{}`", h.symbol))
            && r.stderr.contains(&format!("`{}`", h.file)),
        "{tag}: {}",
        r.stderr
    );
    match h.refusal {
        Refusal::ScanLimit => {
            assert!(
                r.stderr.contains("the scan limit was exceeded"),
                "{tag}: {}",
                r.stderr
            );
            assert!(!r.stderr.contains("no definition"), "{tag}: {}", r.stderr);
        }
        Refusal::Ambiguous => {
            assert!(
                r.stderr.contains("definitions of it were found (lines ")
                    && r.stderr.contains(" more); it must have exactly one"),
                "{tag}: {}",
                r.stderr
            );
        }
    }
    assert!(!r.stdout.contains("appended span"), "{tag}: {}", r.stdout);
}

// ---------------------------------------------------------------------------
// attach
// ---------------------------------------------------------------------------

#[test]
fn attach_of_a_hostile_file_is_refused_within_the_deadline() {
    for h in hostile_files() {
        let tmp = TempDirGuard::new(h.tag);
        let ws = workspace(&tmp);
        write_file(&ws, h.file, &h.content);
        add_invariant(&ws, "REQ-INV-001");
        let before = read_store(&ws);

        let r = attach_symbol(&ws, "REQ-INV-001", h.file, h.symbol);
        assert_refused(&h, &r);
        // Nothing was written: no span, and the invariant is not implemented.
        let after = read_store(&ws);
        assert_eq!(after, before, "{}", h.tag);
        assert!(!after.contains(h.file), "{}: {after}", h.tag);
    }
}

/// The scope filter of a scoped symbol (`Q::z`) looks for the qualifier in
/// the header of every block. The header here is one identifier of over
/// 1 MiB and the qualifier is 60000 bytes of the same letter: every position
/// of the header starts an occurrence of the qualifier that is not a whole
/// word. Looking again from each of them is file size times qualifier
/// length; the filter must compare the one identifier once.
#[test]
fn a_long_qualifier_against_a_long_header_is_refused_within_the_deadline() {
    let run = "a".repeat(HOSTILE_BYTES);
    let qualifier = "a".repeat(60_000);
    for (tag, file, content, symbol) in [
        (
            "rs-long-qualifier",
            "src/f.rs",
            format!("impl {run} {{\nfn z(){{}}\nfn z(){{}}\n}}\n"),
            format!("{qualifier}::z"),
        ),
        (
            "py-long-qualifier",
            "src/f.py",
            format!("class {run}:\n  def z(): pass\n  def z(): pass\n"),
            format!("{qualifier}.z"),
        ),
    ] {
        assert!(content.len() >= 1024 * 1024 && content.len() < READ_CAP_BYTES);
        let tmp = TempDirGuard::new(tag);
        let ws = workspace(&tmp);
        write_file(&ws, file, &content);
        add_invariant(&ws, "REQ-INV-001");
        let before = read_store(&ws);

        // The header does not name the qualifier (it is a longer name), so
        // both definitions are kept: ambiguous.
        let r = attach_symbol(&ws, "REQ-INV-001", file, &symbol);
        assert_eq!(r.code, 1, "{tag}: stdout: {}", r.stdout);
        assert_eq!(r.stderr.trim_end().lines().count(), 1, "{tag}");
        assert!(
            r.stderr.contains(&format!("`{symbol}`"))
                && r.stderr.contains(&format!("`{file}`"))
                && r.stderr
                    .contains("2 definitions of it were found (lines 2, 3)"),
            "{tag}: {} bytes on stderr",
            r.stderr.len()
        );
        assert!(!r.stdout.contains("appended span"), "{tag}: {}", r.stdout);
        assert_eq!(read_store(&ws), before, "{tag}");
    }
}

/// The scope filter of a qualified symbol asks once per scope header whether
/// the header names the qualifier. Here the file is 1 MiB of headers of no
/// more than two bytes (`{}` pairs in Rust, `x` lines in Python) and the
/// qualifier is 100000 bytes long: looking at the whole qualifier for each
/// header is file size times qualifier length. A header shorter than the
/// qualifier must be refused without reading the qualifier.
#[test]
fn a_long_qualifier_against_many_short_headers_is_refused_within_the_deadline() {
    let qualifier = "a".repeat(100_000);
    let py_lines = HOSTILE_BYTES / 2;
    for (tag, file, content, symbol, lines) in [
        (
            "rs-short-headers",
            "src/f.rs",
            format!(
                "{}\nfn z(){{}}\nfn z(){{}}\n",
                "{}".repeat(HOSTILE_BYTES / 2)
            ),
            format!("{qualifier}::z"),
            "2, 3".to_string(),
        ),
        (
            "py-short-headers",
            "src/f.py",
            format!("{}def z(): pass\ndef z(): pass\n", "x\n".repeat(py_lines)),
            format!("{qualifier}.z"),
            format!("{}, {}", py_lines + 1, py_lines + 2),
        ),
    ] {
        assert!(content.len() >= 1024 * 1024 && content.len() < READ_CAP_BYTES);
        let tmp = TempDirGuard::new(tag);
        let ws = workspace(&tmp);
        write_file(&ws, file, &content);
        add_invariant(&ws, "REQ-INV-001");
        let before = read_store(&ws);

        // No header names the qualifier, so both definitions are kept:
        // ambiguous.
        let r = attach_symbol(&ws, "REQ-INV-001", file, &symbol);
        assert_eq!(r.code, 1, "{tag}: stdout: {}", r.stdout);
        assert_eq!(r.stderr.trim_end().lines().count(), 1, "{tag}");
        assert!(
            r.stderr.contains(&format!("`{symbol}`"))
                && r.stderr.contains(&format!("`{file}`"))
                && r.stderr
                    .contains(&format!("2 definitions of it were found (lines {lines})")),
            "{tag}: {} bytes on stderr",
            r.stderr.len()
        );
        assert!(!r.stdout.contains("appended span"), "{tag}: {}", r.stdout);
        assert_eq!(read_store(&ws), before, "{tag}");
    }
}

/// A Rust raw string with a `#` guard of 400000 and 400000 quotes in it,
/// each followed by one `#`: none of them closes the string. Each quote must
/// be told apart by the `#` run right after it, not by a count over the next
/// 400000 bytes, or masking the file is quadratic. The file is honest: its
/// one definition resolves.
#[test]
fn a_raw_string_with_a_long_guard_resolves_within_the_deadline() {
    let guard = "#".repeat(400_000);
    let quotes = "\"#".repeat(400_000);
    let content = format!("fn a() {{\n    let _ = r{guard}\"{quotes}\"{guard};\n}}\n");
    assert!(content.len() >= 1024 * 1024 && content.len() < READ_CAP_BYTES);
    let tmp = TempDirGuard::new("rs-raw-guard");
    let ws = workspace(&tmp);
    write_file(&ws, "src/f.rs", &content);
    add_invariant(&ws, "REQ-INV-001");

    let r = attach_symbol(&ws, "REQ-INV-001", "src/f.rs", "a");
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains("appended span src/f.rs:1-3 (anchored on symbol `a`)"),
        "{}",
        r.stdout
    );
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(r.stdout.contains(r#""state":"ok""#), "{}", r.stdout);
}

// ---------------------------------------------------------------------------
// readers
// ---------------------------------------------------------------------------

/// A small valid file for `h`: one definition of the symbol, in the language
/// and in the scope the hostile file uses.
fn valid_source(h: &Hostile) -> &'static str {
    match (h.file.rsplit('.').next(), h.symbol) {
        (Some("rs"), "a") => "fn a() -> bool {\n    true\n}\n",
        (Some("rs"), _) => "impl G {\n    fn a() -> bool {\n        true\n    }\n}\n",
        (Some("py"), "a") => "def a():\n    return True\n",
        (Some("py"), _) => "class G:\n    def a(self):\n        return True\n",
        (Some("ts"), _) => "function a(): boolean {\n  return true;\n}\n",
        (Some("go"), _) => "package m\n\nfunc (g *G) a() bool {\n\treturn true\n}\n",
        _ => "struct a {\n  int x;\n};\n",
    }
}

#[test]
fn readers_report_a_span_broken_when_its_file_turns_hostile() {
    for h in hostile_files() {
        let tag = h.tag;
        let tmp = TempDirGuard::new(tag);
        let ws = workspace(&tmp);
        write_file(&ws, h.file, valid_source(&h));
        add_invariant(&ws, "REQ-INV-001");
        let r = attach_symbol(&ws, "REQ-INV-001", h.file, h.symbol);
        assert_eq!(r.code, 0, "{tag}: attach failed: {}", r.stderr);
        assert!(
            r.stdout.contains(&format!("appended span {}:", h.file))
                && r.stdout
                    .contains(&format!("(anchored on symbol `{}`)", h.symbol)),
            "{tag}: {}",
            r.stdout
        );

        let r = run_in(&ws, &CLOSURE_JSON);
        assert_eq!(
            r.code, 0,
            "{tag}: stdout: {} stderr: {}",
            r.stdout, r.stderr
        );

        // The file is replaced by the hostile one.
        write_file(&ws, h.file, &h.content);

        let r = run_in(&ws, &CLOSURE_JSON);
        assert_eq!(
            r.code, 1,
            "{tag}: stdout: {} stderr: {}",
            r.stdout, r.stderr
        );
        assert!(
            r.stdout.contains(r#""status":"stale-lineage""#)
                && r.stdout.contains(r#""state":"broken""#)
                && r.stdout
                    .contains(r#""span_states":{"ok":0,"changed":0,"out-of-range":0,"broken":1}"#),
            "{tag}: {}",
            r.stdout
        );
        assert!(!r.stdout.contains(r#""state":"ok""#), "{tag}: {}", r.stdout);
        let reason = match h.refusal {
            Refusal::ScanLimit => "the scan limit was exceeded",
            Refusal::Ambiguous => "definitions of it were found",
        };
        assert!(
            r.stdout.contains(reason) || r.stderr.contains(reason),
            "{tag}: stdout: {} stderr: {}",
            r.stdout,
            r.stderr
        );
        assert!(r.stdout.len() < 4096, "{tag}: {} bytes", r.stdout.len());

        let r = run_in(&ws, &["lineage", "--invariant", "REQ-INV-001"]);
        assert_eq!(r.code, 0, "{tag}: {}", r.stderr);
        assert!(
            r.stdout.contains("(stale: broken target)"),
            "{tag}: {}",
            r.stdout
        );
        assert!(!r.stderr.contains("semantic-drift:"), "{tag}: {}", r.stderr);

        // Attaching again does not refresh the span from the hostile file.
        let before = read_store(&ws);
        let r = attach_symbol(&ws, "REQ-INV-001", h.file, h.symbol);
        assert_refused(&h, &r);
        assert_eq!(read_store(&ws), before, "{tag}");
    }
}

// ---------------------------------------------------------------------------
// honest large files
// ---------------------------------------------------------------------------

/// A file just under the read cap: `filler(n)` lines, the definition `target`
/// once in the middle, then more filler. Returns the text and the 1-based
/// line the definition starts on.
fn large_file(filler: impl Fn(usize) -> String, target: &str) -> (String, usize) {
    let goal = READ_CAP_BYTES - 64 * 1024;
    let mut text = String::with_capacity(READ_CAP_BYTES);
    let mut n = 0usize;
    while text.len() < goal / 2 {
        text.push_str(&filler(n));
        n += 1;
    }
    let line = text.lines().count() + 1;
    text.push_str(target);
    while text.len() < goal {
        text.push_str(&filler(n));
        n += 1;
    }
    assert!(n > 20_000, "{n} filler definitions");
    assert!(text.len() > READ_CAP_BYTES * 9 / 10 && text.len() < READ_CAP_BYTES);
    (text, line)
}

fn assert_large_file_resolves(tag: &str, file: &str, text: &str, symbol: &str, lines: &str) {
    let tmp = TempDirGuard::new(tag);
    let ws = workspace(&tmp);
    write_file(&ws, file, text);
    add_invariant(&ws, "REQ-INV-001");
    let r = attach_symbol(&ws, "REQ-INV-001", file, symbol);
    assert_eq!(
        r.code, 0,
        "{tag}: stdout: {} stderr: {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains(&format!(
            "appended span {file}:{lines} (anchored on symbol `{symbol}`)"
        )),
        "{tag}: {}",
        r.stdout
    );
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(
        r.code, 0,
        "{tag}: stdout: {} stderr: {}",
        r.stdout, r.stderr
    );
    assert!(r.stdout.contains(r#""state":"ok""#), "{tag}: {}", r.stdout);
}

#[test]
fn a_large_honest_rust_file_is_within_the_scan_limit() {
    // Tens of thousands of other functions, each one calling `target` and
    // holding nested blocks, and one definition of `target`.
    let (text, line) = large_file(
        |n| {
            format!(
                "/// Calls target.\npub fn caller_{n}(x: u32) -> u32 {{\n    if x > {n} {{\n        \
                 return target(x, {n});\n    }}\n    let v = [target(x, 1), target(1, x)];\n    \
                 v[0] + v[1] // target\n}}\n\n"
            )
        },
        "pub fn target(a: u32, b: u32) -> u32 {\n    if a > b {\n        a - b\n    } else {\n        \
         b - a\n    }\n}\n\n",
    );
    assert_large_file_resolves(
        "big-rs",
        "src/big.rs",
        &text,
        "target",
        &format!("{line}-{}", line + 6),
    );
}

#[test]
fn a_large_honest_typescript_file_is_within_the_scan_limit() {
    // In a JS/TS file every call `target(...)` is also tried as a method
    // definition, and a class may hold a method of the same name: more scan
    // work per occurrence than in Rust.
    let (text, line) = large_file(
        |n| {
            format!(
                "export class Caller{n} {{\n  run(x: number): number {{\n    if (x > {n}) {{\n      \
                 return target(x, {n});\n    }}\n    const v = [target(x, 1), target(1, x)];\n    \
                 return v.map((y) => {{ return target(y, y); }})[0]; // target\n  }}\n}}\n\n"
            )
        },
        "export function target(a: number, b: number): number {\n  if (a > b) {\n    return a - b;\n  \
         }\n  return b - a;\n}\n\n",
    );
    assert_large_file_resolves(
        "big-ts",
        "src/big.ts",
        &text,
        "target",
        &format!("{line}-{}", line + 5),
    );
}

#[test]
fn a_large_honest_python_file_with_a_scoped_symbol_is_within_the_scan_limit() {
    // Tens of thousands of classes, each with a method `check`: the scope
    // picks one. Every definition is scanned once and the scope filter is
    // one pass.
    let (text, line) = large_file(
        |n| {
            format!(
                "class Gate{n}:\n    \"\"\"A gate.\"\"\"\n\n    def check(self, x):\n        if x > {n}:\n            \
                 return self.check(x - 1)\n        return [x, {n}]\n\n\n"
            )
        },
        "class Target:\n    def check(self, x):\n        return x\n\n\n",
    );
    assert_large_file_resolves(
        "big-py",
        "src/big.py",
        &text,
        "Target.check",
        &format!("{}-{}", line + 1, line + 2),
    );
}
