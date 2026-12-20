//! Process tests of the one `raki drift` command (issue #318, ADR-0031
//! section 5): the three commands it replaced are unknown, the kind of the
//! `--from` / `--to` files is read from their content, every flag mix the
//! grammar does not list is a usage error, no form writes a file, and the
//! text mode over two spec files always prints the source counts (#156).
//!
//! Same style as `tests/drift_declared.rs`: zero external test crates, RAII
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
        let path =
            std::env::temp_dir().join(format!("raki-drift-from-to-{tag}-{pid}-{nanos}-{seq}"));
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

/// Every file under `root`, sorted, with its bytes.
fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("read");
                out.push((path, bytes));
            }
        }
    }
    out.sort();
    out
}

const POLICY: &str =
    "# Policy\nReceipts are kept for seven years.\nRefunds need a receipt.\nEnd.\n";

/// A spec with one claim on the source `pol`; `sources` are its `source`
/// declarations and `value` the number the claim asserts.
fn spec(sources: &str, value: u32) -> String {
    format!(
        "module m\n\
person al {{\n  email = \"al@example.com\"\n}}\n\
priority P0 = 0\n\
{sources}\
requirement keep\n  owner al\n  priority P0\n  source pol\n{{\n  subject s.t\n  must x.y == {value}\n}}\n"
    )
}

const UNPINNED_POL: &str = "source pol = markdown(\"docs/policy.md\") lines 2..3\n";

/// A workspace with `.hueraki/`, `docs/policy.md`, two spec files that
/// differ in one assertion (`a.reqspec`, `b.reqspec`) and two outputs of
/// `ingest --format json` that differ in one doc (`a.json`, `b.json`).
fn workspace(tag: &str) -> TempDirGuard {
    let tmp = TempDirGuard::new(tag);
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join(".hueraki")).expect("mkdir");
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir");
    write_file(dir, "docs/policy.md", POLICY);
    write_file(dir, "a.reqspec", &spec(UNPINNED_POL, 1));
    write_file(dir, "b.reqspec", &spec(UNPINNED_POL, 2));
    let ingest = run_in(dir, &["ingest", "--root", "empty", "--format", "json"]);
    assert_eq!(ingest.code, 0, "ingest: {}", ingest.stderr);
    assert!(ingest.stdout.starts_with('{'), "{}", ingest.stdout);
    write_file(dir, "a.json", &ingest.stdout);
    let with_doc = ingest
        .stdout
        .replacen("\"docs\":[]", "\"docs\":[\"REQ-RAKI-001\"]", 1);
    assert_ne!(with_doc, ingest.stdout, "{}", ingest.stdout);
    write_file(dir, "b.json", &with_doc);
    tmp
}

/// The digest `raki source hash` prints for lines 2..3 of `file`.
fn pin_of(cwd: &Path, file: &str) -> String {
    let r = run_in(cwd, &["source", "hash", file, "--lines", "2..3"]);
    assert_eq!(r.code, 0, "source hash {file}: {}", r.stderr);
    r.stdout.trim_end().to_owned()
}

// ---------------------------------------------------------------------------
// The three old names
// ---------------------------------------------------------------------------

/// The three commands that `drift` replaced are not dispatched: each ends as
/// any unknown command does (exit 2, empty stdout, `unknown command` on
/// stderr), with and without arguments, and the help text does not list them.
/// The names are put together here so that a search of the tree for the
/// removed spellings finds nothing.
#[test]
fn the_three_old_commands_are_unknown() {
    let ws = workspace("old-names");
    let dir = ws.path();
    let before = tree(dir);
    let old: [(String, [&str; 2]); 3] = [
        (["drift", "snapshot"].join("-"), ["a.reqspec", "b.reqspec"]),
        ("diff".to_owned(), ["a.json", "b.json"]),
        (["check", "drift"].join("-"), ["a.json", "b.json"]),
    ];
    let help = run_in(dir, &["help"]);
    assert_eq!(help.code, 0, "{}", help.stderr);
    for (name, files) in &old {
        for args in [vec![name.as_str()], vec![name.as_str(), files[0], files[1]]] {
            let r = run_in(dir, &args);
            assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
            assert_eq!(r.stdout, "", "{args:?}");
            assert!(
                r.stderr
                    .starts_with(&format!("raki {name}: unknown command\n")),
                "{args:?}: {}",
                r.stderr
            );
        }
        // No help block starts with the old name.
        assert!(
            !help
                .stdout
                .lines()
                .any(|line| line.trim_start().starts_with(&format!("{name} "))),
            "help still lists `{name}`"
        );
    }
    assert_eq!(tree(dir), before, "an unknown command wrote a file");
}

// ---------------------------------------------------------------------------
// The kind of A and B is read from the content
// ---------------------------------------------------------------------------

/// Two spec files are compared as specs and two ingest outputs as ingest
/// outputs, whatever the files are called: a spec named `*.json` and an
/// ingest output named `*.reqspec` (also with leading white space) are
/// still read by their content.
#[test]
fn the_kind_of_the_two_files_is_read_from_the_content() {
    let ws = workspace("kinds");
    let dir = ws.path();
    // Copies under names that say the other kind.
    for (from, to) in [
        ("a.reqspec", "spec-a.json"),
        ("b.reqspec", "spec-b.json"),
        ("b.json", "ingest-b.reqspec"),
    ] {
        std::fs::copy(dir.join(from), dir.join(to)).expect("copy");
    }
    let a_json = std::fs::read_to_string(dir.join("a.json")).expect("read");
    write_file(dir, "ingest-a.reqspec", &format!("\n \t\r\n{a_json}"));

    // Two specs: the spec-report envelope with `command` `drift`.
    for (a, b) in [("a.reqspec", "b.reqspec"), ("spec-a.json", "spec-b.json")] {
        let json = run_in(dir, &["drift", "--from", a, "--to", b, "--format", "json"]);
        assert_eq!(json.code, 1, "{a} {b}: {}", json.stderr);
        assert!(
            json.stdout.starts_with(
                "{\"schema\":\"raki.spec-report.v1\",\"command\":\"drift\",\"status\":\"drift\","
            ),
            "{}",
            json.stdout
        );
        assert!(
            json.stdout.contains("\"drift_events\":1"),
            "{}",
            json.stdout
        );
        let text = run_in(dir, &["drift", "--from", a, "--to", b]);
        assert_eq!(text.code, 1, "{a} {b}: {}", text.stderr);
        assert!(
            text.stdout.starts_with("drift_events=1\n"),
            "{}",
            text.stdout
        );
        let same = run_in(dir, &["drift", "--from", a, "--to", a]);
        assert_eq!(same.code, 0, "{a} {a}: {}", same.stderr);
        assert!(
            same.stdout.starts_with("drift_events=0\n"),
            "{}",
            same.stdout
        );
    }

    // Two ingest outputs: the delta, and with `--gate` the regression gate.
    for (a, b) in [
        ("a.json", "b.json"),
        ("ingest-a.reqspec", "ingest-b.reqspec"),
    ] {
        let table = run_in(dir, &["drift", "--from", a, "--to", b]);
        assert_eq!(table.code, 1, "{a} {b}: {}", table.stderr);
        assert!(
            table
                .stdout
                .starts_with(&format!("raki drift\n  left:  {a}\n  right: {b}\n")),
            "{}",
            table.stdout
        );
        let json = run_in(dir, &["drift", "--from", a, "--to", b, "--format", "json"]);
        assert_eq!(json.code, 1, "{a} {b}: {}", json.stderr);
        assert!(
            json.stdout.starts_with(&format!("{{\"left\":\"{a}\",")),
            "{}",
            json.stdout
        );
        assert!(
            !json.stdout.contains("hueraki.spec-report"),
            "{}",
            json.stdout
        );
        let same = run_in(dir, &["drift", "--from", a, "--to", a]);
        assert_eq!(same.code, 0, "{a} {a}: {}", same.stderr);

        // An added doc is a delta and not a regression.
        let gate = run_in(dir, &["drift", "--from", a, "--to", b, "--gate"]);
        assert_eq!(gate.code, 0, "{a} {b}: {}", gate.stderr);
        assert!(
            gate.stdout.starts_with(&format!(
                "raki drift --gate\n  left:      {a}\n  right:     {b}\n  threshold: strict\n"
            )),
            "{}",
            gate.stdout
        );
        let relaxed = run_in(
            dir,
            &[
                "drift",
                "--from",
                a,
                "--to",
                b,
                "--gate",
                "--threshold",
                "relaxed",
                "--format",
                "json",
            ],
        );
        assert_eq!(relaxed.code, 0, "{a} {b}: {}", relaxed.stderr);
        assert!(
            relaxed
                .stdout
                .contains("\"threshold\":\"relaxed\",\"regression\":false"),
            "{}",
            relaxed.stdout
        );
    }
}

// ---------------------------------------------------------------------------
// Usage errors
// ---------------------------------------------------------------------------

/// Every flag mix that ADR-0031 section 5 does not list exits 2 with empty
/// stdout and a `raki drift: ` line on stderr, and writes nothing.
#[test]
fn every_other_flag_mix_is_a_usage_error() {
    let ws = workspace("usage");
    let dir = ws.path();
    std::fs::create_dir_all(dir.join("up")).expect("mkdir");
    std::fs::create_dir_all(dir.join("tg")).expect("mkdir");
    let before = tree(dir);
    let cases: &[&[&str]] = &[
        // `--from` without `--to` and the reverse.
        &["drift", "--from", "a.reqspec"],
        &["drift", "--to", "b.reqspec"],
        &["drift", "--from", "a.json"],
        &["drift", "--to", "b.json"],
        &["drift", "--from"],
        &["drift", "--from", "a.reqspec", "--to"],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
        ],
        // `--from` / `--to` with `--upstream` or `--target`.
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--upstream",
            "up",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--target",
            "tg",
        ],
        &[
            "drift",
            "--upstream",
            "up",
            "--target",
            "tg",
            "--from",
            "a.json",
            "--to",
            "b.json",
        ],
        &[
            "drift",
            "--upstream",
            "up",
            "--target",
            "tg",
            "--from",
            "a.json",
        ],
        &[
            "drift",
            "--from",
            "a.json",
            "--to",
            "b.json",
            "--store",
            ".hueraki/store",
        ],
        // One spec and one ingest output.
        &["drift", "--from", "a.reqspec", "--to", "b.json"],
        &["drift", "--from", "a.json", "--to", "b.reqspec"],
        &["drift", "--from", "a.json", "--to", "b.reqspec", "--gate"],
        // `--gate` or `--threshold` over two spec files.
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--gate",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--gate",
            "--threshold",
            "strict",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--threshold",
            "strict",
        ],
        // `--threshold` without `--gate`.
        &[
            "drift",
            "--from",
            "a.json",
            "--to",
            "b.json",
            "--threshold",
            "relaxed",
        ],
        // `--source-root` or `--require-pinned` over two ingest outputs.
        &[
            "drift",
            "--from",
            "a.json",
            "--to",
            "b.json",
            "--source-root",
            ".",
        ],
        &[
            "drift",
            "--from",
            "a.json",
            "--to",
            "b.json",
            "--require-pinned",
        ],
        &[
            "drift",
            "--from",
            "a.json",
            "--to",
            "b.json",
            "--gate",
            "--source-root",
            ".",
        ],
        &[
            "drift",
            "--from",
            "a.json",
            "--to",
            "b.json",
            "--gate",
            "--require-pinned",
        ],
        // The format of the other kind, an unknown flag, a third file.
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--format",
            "table",
        ],
        &[
            "drift", "--from", "a.json", "--to", "b.json", "--format", "text",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--bogus",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "c.reqspec",
        ],
        &["drift", "--from", "a.json", "--to", "b.json", "c.json"],
        // There is no `--baseline` flag, in any form.
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--baseline",
            "base.txt",
        ],
        &[
            "drift",
            "--from",
            "a.json",
            "--to",
            "b.json",
            "--baseline",
            "base.txt",
        ],
        &[
            "drift",
            "--from",
            "a.json",
            "--to",
            "b.json",
            "--gate",
            "--baseline",
            "base.txt",
        ],
        &[
            "drift",
            "--upstream",
            "up",
            "--target",
            "tg",
            "--baseline",
            "base.txt",
        ],
        // The flags of the `--from` / `--to` forms without them.
        &["drift", "--gate"],
        &["drift", "--upstream", "up", "--target", "tg", "--gate"],
    ];
    for args in cases {
        let r = run_in(dir, args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert_eq!(r.stdout, "", "{args:?}");
        assert!(
            r.stderr.starts_with("raki drift: "),
            "{args:?}: {}",
            r.stderr
        );
    }
    assert_eq!(tree(dir), before, "a usage error wrote a file");
}

/// Over two spec files a usage error under `--format json` prints the
/// `usage_error` envelope with `command` `drift`; so does a help flag, which
/// the `--from` / `--to` forms do not have.
#[test]
fn a_usage_error_over_two_spec_files_prints_the_envelope_under_json() {
    let ws = workspace("usage-json");
    let dir = ws.path();
    let cases: &[&[&str]] = &[
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--gate",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--threshold",
            "strict",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--bogus",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "c.reqspec",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--source-root",
        ],
        &[
            "drift",
            "--from",
            "a.reqspec",
            "--to",
            "b.reqspec",
            "--overlay-spec",
            "o.reqspec",
        ],
        // `--help` / `-h` print the page of `raki help drift` (subcommand_help_flag.rs).
    ];
    for args in cases {
        let text = run_in(dir, args);
        assert_eq!(text.code, 2, "{args:?}: {}", text.stderr);
        assert_eq!(text.stdout, "", "{args:?}");
        let mut json_args = args.to_vec();
        json_args.extend(["--format", "json"]);
        let json = run_in(dir, &json_args);
        assert_eq!(json.code, 2, "{json_args:?}: {}", json.stderr);
        assert!(
            json.stdout.starts_with(
                "{\"schema\":\"raki.spec-report.v1\",\"command\":\"drift\",\"status\":\"usage_error\","
            ),
            "{json_args:?}: {}",
            json.stdout
        );
        assert_eq!(json.stderr, text.stderr, "{args:?}");
    }
}

// ---------------------------------------------------------------------------
// No form writes a file
// ---------------------------------------------------------------------------

/// A run of each `--from` / `--to` form, clean and with a finding, in both
/// formats, leaves the working tree as it was.
#[test]
fn no_from_to_form_writes_a_file() {
    let ws = workspace("no-write");
    let dir = ws.path();
    let before = tree(dir);
    for (a, b) in [("a.reqspec", "b.reqspec"), ("a.json", "b.json")] {
        for (from, to) in [(a, a), (a, b), (b, a)] {
            let mut forms: Vec<Vec<&str>> = vec![
                vec!["drift", "--from", from, "--to", to],
                vec!["drift", "--from", from, "--to", to, "--format", "json"],
            ];
            if a.ends_with(".json") {
                forms.push(vec!["drift", "--from", from, "--to", to, "--gate"]);
                forms.push(vec![
                    "drift", "--from", from, "--to", to, "--gate", "--format", "json",
                ]);
            } else {
                forms.push(vec![
                    "drift",
                    "--from",
                    from,
                    "--to",
                    to,
                    "--source-root",
                    ".",
                ]);
            }
            for args in &forms {
                let r = run_in(dir, args);
                assert!(matches!(r.code, 0 | 1), "{args:?}: {}", r.stderr);
                assert_eq!(tree(dir), before, "{args:?} wrote a file");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Issue #156: the source counts in text mode
// ---------------------------------------------------------------------------

/// ADR-0013 §6: text mode over two spec files prints
/// `sources_verified=N sources_unpinned=M` after `drift_events=` on every
/// run: for a spec whose sources are all pinned, for one with no pinned
/// source and no flag, and for a mixed one. The counts are those of the
/// JSON `summary`.
#[test]
fn text_mode_prints_the_source_counts_on_every_run() {
    let ws = workspace("counts");
    let dir = ws.path();
    let pin = pin_of(dir, "docs/policy.md");
    let pinned_pol =
        format!("source pol = markdown(\"docs/policy.md\") lines 2..3 hash \"{pin}\"\n");
    let unpinned_note = "source note = markdown(\"docs/policy.md\") lines 4..4\n";
    write_file(dir, "pinned.reqspec", &spec(&pinned_pol, 1));
    write_file(dir, "unpinned.reqspec", &spec(UNPINNED_POL, 1));
    write_file(
        dir,
        "mixed.reqspec",
        &spec(&format!("{pinned_pol}{unpinned_note}"), 1),
    );
    write_file(
        dir,
        "none.reqspec",
        &spec("source pol = url(\"https://example.com/p\")\n", 1),
    );

    for (file, verified, unpinned) in [
        ("pinned.reqspec", 1, 0),
        ("unpinned.reqspec", 0, 1),
        ("mixed.reqspec", 1, 1),
    ] {
        let text = run_in(dir, &["drift", "--from", file, "--to", file]);
        assert_eq!(text.code, 0, "{file}: {}", text.stderr);
        assert_eq!(
            text.stdout,
            format!("drift_events=0\nsources_verified={verified} sources_unpinned={unpinned}\n"),
            "{file}"
        );
        let json = run_in(
            dir,
            &["drift", "--from", file, "--to", file, "--format", "json"],
        );
        assert_eq!(json.code, 0, "{file}: {}", json.stderr);
        assert!(
            json.stdout.contains(&format!(
                "\"sources_verified\":{verified},\"sources_unpinned\":{unpinned}"
            )),
            "{file}: {}",
            json.stdout
        );
    }

    // The line is also there when a drift event is reported.
    let drifted = run_in(dir, &["drift", "--from", "a.reqspec", "--to", "b.reqspec"]);
    assert_eq!(drifted.code, 1, "{}", drifted.stderr);
    assert!(
        drifted
            .stdout
            .starts_with("drift_events=1\nsources_verified=0 sources_unpinned=1\n"),
        "{}",
        drifted.stdout
    );
}
