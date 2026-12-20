//! Process tests for issue #219: a second `owner`, `priority`, `source` or
//! `status` line in the header of one claim is a parse error,
//! `duplicate <field> in claim header (first at line N)`, on the line of
//! the repeat. Before, the later line replaced the first without a word.
//!
//! The three repros of the issue run through the compiled `raki` binary
//! (`env!("CARGO_BIN_EXE_raki")`): plain `raki check` exits 1 with status
//! `parse_error`, `raki check --coverage --spec` exits 2, and
//! `raki propose` refuses a fragment whose claim repeats a header field and
//! writes no proposal record.
//!
//! Same style as `tests/duplicate_declaration_ids.rs`: zero external test
//! crates, RAII temp-dir guard.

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
        let path = std::env::temp_dir().join(format!("raki-hdr-{tag}-{pid}-{nanos}-{seq}"));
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

/// Run `raki <args>` with `cwd` as the working directory.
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

/// The declarations of the spec of the issue: one person `alice`, the
/// sources `note` and `brand`. Seven lines, so a claim appended to it has
/// its `requirement` line on line 8 and its first header line on line 9.
const DECLARATIONS: &str = "module m
person alice {
  email = \"alice@example.com\"
}
priority P1 = 1
source note = markdown(\"docs/note.md\") lines 1..2
source brand = markdown(\"docs/brand.md\") lines 1..2
";

/// The claim `twosrc` of the issue with the header lines `header`.
fn claim(header: &[&str]) -> String {
    let mut text = String::from("requirement twosrc\n");
    for line in header {
        text.push_str("  ");
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("{\n  subject api\n  must api.checkout.required contains \"cart_id\"\n}\n");
    text
}

/// A workspace with `good.reqspec` (the claim with one line per field) and
/// `dup.reqspec` (the claim with the header lines `header`), and a store in
/// `store/` that holds one invariant, linked to `claim_twosrc` of the good
/// spec.
fn workspace(tmp: &TempDirGuard, header: &[&str]) -> PathBuf {
    let ws = tmp.path().to_path_buf();
    let good = claim(&["owner alice", "priority P1", "source note"]);
    std::fs::write(ws.join("good.reqspec"), format!("{DECLARATIONS}{good}"))
        .expect("write good.reqspec");
    std::fs::write(
        ws.join("dup.reqspec"),
        format!("{DECLARATIONS}{}", claim(header)),
    )
    .expect("write dup.reqspec");
    let r = run_in(
        &ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_twosrc",
            "--title",
            "guard",
            "--spec",
            "good.reqspec",
            "--store",
            "store",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
    ws
}

/// Assert how `check` reports the claim with the header lines `header`:
/// the diagnostic `line <line>: <message>` is a line of stderr, plain
/// `check` exits 1 with status `parse_error`, and `check --coverage --spec`
/// exits 2. With `only`, that diagnostic is the one diagnostic.
fn assert_repeat_is_refused(tag: &str, header: &[&str], line: usize, message: &str, only: bool) {
    let tmp = TempDirGuard::new(tag);
    let ws = workspace(&tmp, header);
    let diagnostic = format!("line {line}: {message}");

    let check_stderr = |r: &Run, what: &str| {
        assert!(
            r.stderr.starts_with("invalid ReqSpec: dup.reqspec\n"),
            "{what}: {}",
            r.stderr
        );
        assert!(
            r.stderr.lines().any(|l| l == diagnostic),
            "{what}: no `{diagnostic}` in {}",
            r.stderr
        );
        if only {
            assert_eq!(
                r.stderr,
                format!("invalid ReqSpec: dup.reqspec\n{diagnostic}\n"),
                "{what}"
            );
        }
    };

    // Plain `check`: exit 1, status `parse_error`, like every parse error.
    let r = run_in(&ws, &["check", "dup.reqspec"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stdout, "", "a spec that does not parse prints no `ok`");
    check_stderr(&r, "check");

    let r = run_in(&ws, &["check", "dup.reqspec", "--format", "json"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("\"status\":\"parse_error\""),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains(&diagnostic), "{}", r.stdout);
    check_stderr(&r, "check --format json");

    // `check --coverage --spec`: exit 2, the code of a `--spec` that does
    // not parse; an error prints no report.
    let r = run_in(
        &ws,
        &[
            "check",
            "--coverage",
            "--store",
            "store",
            "--spec",
            "dup.reqspec",
        ],
    );
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stdout, "", "an error prints no report");
    check_stderr(&r, "check --coverage --spec");

    // The same claim with one line per field parses, so the repeat is the
    // reason for the refusal.
    let r = run_in(&ws, &["check", "good.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        "ok: module=m people=1 sources=2 segments=2 claims=1\n"
    );
}

/// Repro 1 of the issue: `source note` then `source brand`, both declared.
/// `check` used to print `ok` and keep only `brand`.
#[test]
fn claim_header_two_declared_sources_are_refused_on_the_line_of_the_second() {
    assert_repeat_is_refused(
        "two-sources",
        &["owner alice", "priority P1", "source note", "source brand"],
        12,
        "duplicate source in claim header (first at line 11)",
        true,
    );
}

/// Repro 2: `source nowhere` then `source note`. The unknown alias of the
/// first line used to be replaced before anything looked it up.
#[test]
fn claim_header_source_repeated_after_an_unknown_alias_is_refused() {
    assert_repeat_is_refused(
        "unknown-first",
        &[
            "owner alice",
            "priority P1",
            "source nowhere",
            "source note",
        ],
        12,
        "duplicate source in claim header (first at line 11)",
        false,
    );
}

/// Repro 3: `owner alice` then `owner ghost`. Only `ghost` used to be
/// reported; the first owner line was dropped.
#[test]
fn claim_header_two_owner_lines_are_refused_on_the_line_of_the_second() {
    assert_repeat_is_refused(
        "two-owners",
        &["owner alice", "owner ghost", "priority P1", "source note"],
        10,
        "duplicate owner in claim header (first at line 9)",
        true,
    );
}

/// `priority` and `status` follow the same rule.
#[test]
fn claim_header_repeated_priority_and_status_are_refused() {
    assert_repeat_is_refused(
        "two-priorities",
        &["owner alice", "priority P1", "priority P1", "source note"],
        11,
        "duplicate priority in claim header (first at line 10)",
        true,
    );
    assert_repeat_is_refused(
        "two-statuses",
        &[
            "owner alice",
            "priority P1",
            "source note",
            "status accepted",
            "status waived",
        ],
        13,
        "duplicate status in claim header (first at line 12)",
        true,
    );
}

/// `raki propose`: a fragment whose claim repeats a header field does not
/// parse. Status `parse_error`, exit 1, the line numbers are those of the
/// fragment, the spec is unchanged and `--record` stores no proposal.
#[test]
fn claim_header_repeat_in_a_propose_fragment_is_a_parse_error_and_records_nothing() {
    let tmp = TempDirGuard::new("propose");
    let ws = workspace(
        &tmp,
        &["owner alice", "priority P1", "source note", "source brand"],
    );
    let spec = std::fs::read_to_string(ws.join("good.reqspec")).expect("good.reqspec");
    // The fragment: `requirement extra` on line 1, `source note` on line 4,
    // `source brand` on line 5.
    let fragment = "requirement extra\n  owner alice\n  priority P1\n  source note\n  \
                    source brand\n{\n  subject api\n  must api.cart.required contains \"sku\"\n}\n";
    std::fs::write(ws.join("extra.frag"), fragment).expect("write fragment");
    let diagnostic = "line 5: duplicate source in claim header (first at line 4)";

    for record in [false, true] {
        let mut args = vec![
            "propose",
            "good.reqspec",
            "--claims",
            "extra.frag",
            "--format",
            "json",
        ];
        if record {
            args.extend_from_slice(&["--record", "--store", "store"]);
        }
        let r = run_in(&ws, &args);
        assert_eq!(r.code, 1, "{args:?}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stdout.contains("\"status\":\"parse_error\""),
            "{args:?}: {}",
            r.stdout
        );
        assert!(r.stdout.contains(diagnostic), "{args:?}: {}", r.stdout);
        assert!(
            r.stderr.lines().any(|l| l == diagnostic),
            "{args:?}: {}",
            r.stderr
        );
        assert_eq!(
            std::fs::read_to_string(ws.join("good.reqspec")).expect("good.reqspec"),
            spec,
            "{args:?}: propose leaves the spec unchanged"
        );
    }
    let proposals = ws.join("store").join("proposals");
    let records = std::fs::read_dir(&proposals)
        .map(|dir| dir.count())
        .unwrap_or(0);
    assert_eq!(records, 0, "no proposal record under {proposals:?}");

    // The same fragment with one `source` line is accepted and recorded, so
    // the repeat is the reason for the refusal.
    std::fs::write(
        ws.join("extra.frag"),
        fragment.replace("  source brand\n", ""),
    )
    .expect("write fragment");
    let r = run_in(
        &ws,
        &[
            "propose",
            "good.reqspec",
            "--claims",
            "extra.frag",
            "--format",
            "json",
            "--record",
            "--store",
            "store",
        ],
    );
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("\"status\":\"ok\""), "{}", r.stdout);
    let records = std::fs::read_dir(&proposals)
        .map(|dir| dir.count())
        .unwrap_or(0);
    assert!(records > 0, "the clean fragment is recorded");
}
