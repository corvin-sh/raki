//! Process tests for invariants on new code (issue #79, ADR-0006):
//! `raki invariant add`, the relative `port-upstream-root` that `raki port`
//! records, and the `raki drift` refusal on an upstream mismatch.
//!
//! These spawn the compiled `raki` binary (stdout/stderr split, exit codes,
//! working directory), which cannot live as an inline `#[cfg(test)]` block in
//! `main.rs`. Same style as `tests/claim_link.rs`: zero external test crates,
//! RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-newinv-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        // Canonical, so that paths printed by raki can be compared verbatim.
        TempDirGuard(path.canonicalize().expect("canonical temp dir"))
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
/// `./.hueraki/store` and `./.hueraki/hueraki.toml` apply.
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

const SOURCE: &str = "//! REQ-X-001 guard\npub fn guard() -> bool { true }\n";

/// Two claims, `claim_a` and `claim_b`.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

const SPEC_REL: &str = "spec/s.reqspec";

const ADD_USAGE: &str = "usage: raki invariant add --id <id> --claim <claim-id> --title <text> \
     [--spec <path>] [--store <dir>] [--seam <seam>] [--kind <kind>]";

/// The first block of every saved `store.txt` (ADR-0031 section 8).
const STORE_MARKER: &str = "format: raki.store.v1\n\n";

/// The block `invariant add --id REQ-INV-001 --claim claim_a --title "Guard
/// holds"` saves, as it stands in `store.txt`.
const ADDED_BLOCK: &str = "type: invariant\n\
id: REQ-INV-001\n\
title: Guard holds\n\
seam: model\n\
kind: validation\n\
detection: manual\n\
confidence: 3\n\
upstream-ref: claim:claim_a\n\
enforcement-mechanism: runtime-check\n\
status: proposed\n\
adversarial-coverage: optional\n\
claim: claim_a\n";

/// A workspace `<tmp>/ws` with `src/lib.rs` and `spec/s.reqspec`. `raki port`
/// has not run: there is no `.hueraki` directory at all.
fn bare_workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/lib.rs", SOURCE);
    write_file(&ws, SPEC_REL, SPEC);
    ws
}

fn store_txt(ws: &Path) -> PathBuf {
    ws.join(".hueraki/store/store.txt")
}

fn read_store(ws: &Path) -> String {
    std::fs::read_to_string(store_txt(ws)).expect("read store.txt")
}

fn add(ws: &Path, id: &str, claim: &str, title: &str) -> Run {
    run_in(
        ws,
        &[
            "invariant",
            "add",
            "--id",
            id,
            "--claim",
            claim,
            "--title",
            title,
            "--spec",
            SPEC_REL,
        ],
    )
}

/// The value of the `port-upstream-root:` line of the store, if any.
fn recorded_root(ws: &Path) -> Option<String> {
    read_store(ws)
        .lines()
        .find_map(|l| l.strip_prefix("port-upstream-root: ").map(str::to_owned))
}

fn port(cwd: &Path, upstream: &str, target: &str) -> Run {
    let r = run_in(cwd, &["port", "--upstream", upstream, "--target", target]);
    assert_eq!(r.code, 0, "port failed: {}", r.stderr);
    r
}

fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

// ---------------------------------------------------------------------------
// `raki invariant add`
// ---------------------------------------------------------------------------

#[test]
fn add_saves_one_proposed_manual_block_without_any_port() {
    let tmp = TempDirGuard::new("add-ok");
    let ws = bare_workspace(&tmp);

    let r = add(&ws, "REQ-INV-001", "claim_a", "Guard holds");
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout
            .contains("raki invariant add: added REQ-INV-001 (status: proposed, claim: claim_a)"),
        "{}",
        r.stdout
    );
    assert_eq!(r.stderr, "");

    // No port artifact was needed or created.
    assert!(!ws.join(".hueraki/port").exists());

    // Exactly one block, with the documented fields and no provenance.
    let store = read_store(&ws);
    assert_eq!(store, format!("{STORE_MARKER}{ADDED_BLOCK}"));
    assert!(!store.contains("source-candidate-id"));
    assert!(!store.contains("source-graph-hash"));
    assert!(!store.contains("store_meta"));

    // Open + save leaves the file byte-identical: rename there and back runs
    // `Store::open` and `Store::save` twice over the same records.
    for (from, to) in [
        ("REQ-INV-001", "REQ-INV-TMP"),
        ("REQ-INV-TMP", "REQ-INV-001"),
    ] {
        let r = run_in(&ws, &["invariant", "rename", "--from", from, "--to", to]);
        assert_eq!(r.code, 0, "rename failed: {}", r.stderr);
    }
    assert_eq!(read_store(&ws), format!("{STORE_MARKER}{ADDED_BLOCK}"));

    // A second, different id is a second block; the first is untouched.
    let r = run_in(
        &ws,
        &[
            "invariant",
            "add",
            "--title",
            "  Padded title  ",
            "--seam",
            "auth",
            "--kind",
            "bound",
            "--claim",
            "claim_b",
            "--spec",
            SPEC_REL,
            "--id",
            "REQ-INV-002",
        ],
    );
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    let store = read_store(&ws);
    assert!(
        store.starts_with(&format!("{STORE_MARKER}{ADDED_BLOCK}")),
        "{store}"
    );
    assert_eq!(store.matches("type: invariant\n").count(), 2);
    assert!(store.contains(
        "id: REQ-INV-002\ntitle: Padded title\nseam: auth\nkind: bound\ndetection: manual\n"
    ));
    assert!(store.contains("upstream-ref: claim:claim_b\n"));
    assert!(store.ends_with("claim: claim_b\n"));
}

#[test]
fn add_honors_store_flag_and_config_requirements_key() {
    let tmp = TempDirGuard::new("add-cfg");
    let ws = bare_workspace(&tmp);
    write_file(
        &ws,
        ".hueraki/hueraki.toml",
        "requirements = \"spec/s.reqspec\"\n",
    );

    // No --spec: the spec comes from `requirements` in .hueraki/hueraki.toml.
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
            "Guard holds",
            "--store",
            "elsewhere/store",
        ],
    );
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(!store_txt(&ws).exists());
    assert_eq!(
        std::fs::read_to_string(ws.join("elsewhere/store/store.txt")).expect("custom store"),
        format!("{STORE_MARKER}{ADDED_BLOCK}")
    );
}

#[test]
fn add_is_create_only_and_promote_onto_an_added_id_conflicts() {
    let tmp = TempDirGuard::new("add-dup");
    let ws = bare_workspace(&tmp);

    // Id added by hand, then added again.
    assert_eq!(add(&ws, "REQ-INV-001", "claim_a", "Guard holds").code, 0);
    let before = read_store(&ws);
    let r = add(&ws, "REQ-INV-001", "claim_b", "Another title");
    assert_eq!(r.code, 2, "stdout: {}", r.stdout);
    assert_eq!(r.stdout, "");
    assert!(
        r.stderr
            .contains("raki invariant add: invariant `REQ-INV-001` already exists"),
        "{}",
        r.stderr
    );
    assert_eq!(read_store(&ws), before);

    // Id promoted from a candidate, then added.
    port(&ws, ".", ".");
    let r = run_in(&ws, &["invariant", "list", "--candidates"]);
    assert_eq!(r.code, 0, "candidates list failed: {}", r.stderr);
    let candidate = r
        .stdout
        .lines()
        .find(|l| l.contains(" tag "))
        .and_then(|l| l.split(' ').next())
        .unwrap_or_else(|| panic!("no tag candidate in:\n{}", r.stdout))
        .to_owned();
    let r = run_in(
        &ws,
        &[
            "invariant",
            "promote",
            "--candidate",
            &candidate,
            "--id",
            "REQ-INV-P",
        ],
    );
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
    let before = read_store(&ws);
    let r = add(&ws, "REQ-INV-P", "claim_a", "Guard holds");
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("invariant `REQ-INV-P` already exists"),
        "{}",
        r.stderr
    );
    assert_eq!(read_store(&ws), before);

    // `promote --id` onto an id created by `invariant add`: the existing
    // id-conflict error, and nothing written.
    let r = run_in(
        &ws,
        &[
            "invariant",
            "promote",
            "--candidate",
            &candidate,
            "--id",
            "REQ-INV-001",
        ],
    );
    assert_eq!(r.code, 2, "stdout: {}", r.stdout);
    assert!(
        r.stderr
            .contains("raki invariant promote: id conflict: `REQ-INV-001`"),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("id `REQ-INV-001` is already taken"),
        "{}",
        r.stderr
    );
    assert_eq!(read_store(&ws), before);
}

#[test]
fn add_validates_claim_like_promote_and_writes_nothing_on_failure() {
    let tmp = TempDirGuard::new("add-claim");
    let ws = bare_workspace(&tmp);
    write_file(&ws, "spec/broken.reqspec", "this is not a reqspec {{{\n");
    assert_eq!(add(&ws, "REQ-INV-001", "claim_a", "Guard holds").code, 0);
    let before = read_store(&ws);

    // (claim args, expected exit code). Each is run through `invariant add`
    // and through `promote`; only the command name may differ in stderr.
    let cases: [(&[&str], i32); 7] = [
        (&["--claim", "claim_nope", "--spec", SPEC_REL], 1),
        (&["--claim", "a", "--spec", SPEC_REL], 1),
        (&["--claim", "claim_a", "--spec", "spec/missing.reqspec"], 2),
        (&["--claim", "claim_a", "--spec", "spec/broken.reqspec"], 1),
        // No --spec and no .hueraki/hueraki.toml: nothing to validate against.
        (&["--claim", "claim_a"], 2),
        (&["--claim", "", "--spec", SPEC_REL], 2),
        (&["--claim", "claim_a", "--spec", ""], 2),
    ];
    for (claim_args, code) in cases {
        let mut args = vec![
            "invariant",
            "add",
            "--id",
            "REQ-INV-NEW",
            "--title",
            "New rule",
        ];
        args.extend_from_slice(claim_args);
        let added = run_in(&ws, &args);
        assert_eq!(added.code, code, "{claim_args:?}: {}", added.stderr);
        assert_eq!(added.stdout, "", "{claim_args:?}");
        assert_eq!(read_store(&ws), before, "{claim_args:?} changed the store");

        let mut args = vec![
            "invariant",
            "promote",
            "--candidate",
            "INV-CAND-00000000deadbeef",
        ];
        args.extend_from_slice(claim_args);
        let promoted = run_in(&ws, &args);
        assert_eq!(promoted.code, code, "{claim_args:?}: {}", promoted.stderr);
        let strip_usage = |text: &str| -> String {
            text.lines()
                .filter(|l| !l.starts_with("usage: "))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(
            strip_usage(&added.stderr),
            strip_usage(&promoted.stderr).replace("raki invariant promote:", "raki invariant add:"),
            "{claim_args:?}: same message as `raki invariant promote --claim`"
        );
    }

    // The unknown-claim message names the claim and the spec, and hints.
    let r = add(&ws, "REQ-INV-NEW", "a", "New rule");
    assert!(
        r.stderr
            .contains("raki invariant add: unknown claim `a`: no claim with that id in"),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("(did you mean `claim_a`?)"),
        "{}",
        r.stderr
    );

    // The spec from the config file is used when --spec is absent, and a
    // failure there writes nothing either.
    write_file(
        &ws,
        ".hueraki/hueraki.toml",
        "requirements = \"spec/s.reqspec\"\n",
    );
    let r = run_in(
        &ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-NEW",
            "--title",
            "New rule",
            "--claim",
            "claim_nope",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stderr.contains("unknown claim `claim_nope`"),
        "{}",
        r.stderr
    );
    assert_eq!(read_store(&ws), before);
}

#[test]
fn add_usage_errors_exit_2_and_write_nothing() {
    let tmp = TempDirGuard::new("add-usage");
    let ws = bare_workspace(&tmp);

    let full = [
        ("--id", "REQ-INV-001"),
        ("--claim", "claim_a"),
        ("--title", "Guard holds"),
    ];
    let mut cases: Vec<Vec<String>> = Vec::new();
    for required in ["--id", "--claim", "--title"] {
        // Missing, empty, whitespace-only (id/title), and without a value:
        // once as the last argument, once directly followed by another flag.
        let others: Vec<String> = full
            .iter()
            .filter(|(flag, _)| *flag != required)
            .flat_map(|(flag, value)| [(*flag).to_owned(), (*value).to_owned()])
            .collect();
        let spec = ["--spec".to_owned(), SPEC_REL.to_owned()];
        cases.push([others.clone(), spec.to_vec()].concat());
        cases.push(
            [
                others.clone(),
                spec.to_vec(),
                vec![required.to_owned(), String::new()],
            ]
            .concat(),
        );
        cases.push([others.clone(), spec.to_vec(), vec![required.to_owned()]].concat());
        cases.push([vec![required.to_owned()], others.clone(), spec.to_vec()].concat());
        if required != "--claim" {
            cases.push(
                [
                    others.clone(),
                    spec.to_vec(),
                    vec![required.to_owned(), "   ".to_owned()],
                ]
                .concat(),
            );
        }
    }
    let complete: Vec<String> = full
        .iter()
        .flat_map(|(flag, value)| [(*flag).to_owned(), (*value).to_owned()])
        .chain(["--spec".to_owned(), SPEC_REL.to_owned()])
        .collect();
    for extra in [
        vec!["--bogus"],
        vec!["--candidate", "INV-CAND-00000000deadbeef"],
        vec!["stray"],
        vec!["--seam", "nope"],
        vec!["--kind", "nope"],
        vec!["--store"],
    ] {
        cases.push(
            [
                complete.clone(),
                extra.into_iter().map(str::to_owned).collect(),
            ]
            .concat(),
        );
    }
    cases.push(Vec::new());

    for case in cases {
        let mut args = vec!["invariant", "add"];
        args.extend(case.iter().map(String::as_str));
        let r = run_in(&ws, &args);
        assert_eq!(r.code, 2, "{case:?}: stderr {}", r.stderr);
        assert_eq!(r.stdout, "", "{case:?}");
        assert!(
            r.stderr.starts_with("raki invariant add: "),
            "{case:?}: {}",
            r.stderr
        );
        assert!(r.stderr.contains(ADD_USAGE), "{case:?}: {}", r.stderr);
        assert!(!ws.join(".hueraki").exists(), "{case:?} wrote something");
    }

    // An unknown flag is named.
    let r = run_in(&ws, &["invariant", "add", "--bogus"]);
    assert!(r.stderr.contains("unknown flag `--bogus`"), "{}", r.stderr);

    // The `invariant` noun lists `add` in its usage; the plural noun is an
    // unknown command (issue #316).
    let r = run_in(&ws, &["invariant"]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains(ADD_USAGE), "{}", r.stderr);
    assert!(r.stderr.contains("raki invariant remove --id <id>"));
    let r = run_in(&ws, &["invariants", "add"]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("unknown command"), "{}", r.stderr);
    let r = run_in(&ws, &["help", "invariant"]);
    assert!(
        format!("{}{}", r.stdout, r.stderr)
            .contains("invariant add --id <id> --claim <claim-id> --title <text>"),
        "`raki help invariant` lists `invariant add`"
    );
}

#[test]
fn added_invariant_lists_fails_closure_then_attach_implements_it() {
    let tmp = TempDirGuard::new("add-flow");
    let ws = bare_workspace(&tmp);
    assert_eq!(add(&ws, "REQ-INV-001", "claim_a", "Guard holds").code, 0);

    let r = run_in(&ws, &["invariant", "list"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, "REQ-INV-001  proposed  lineage=0\n");

    // No span yet: closure counts it as a failure.
    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 1, "stdout: {}", r.stdout);
    assert!(
        r.stdout
            .starts_with("coverage: total=1 failures=1 claim_failures=0\n"),
        "{}",
        r.stdout
    );
    let r = run_in(&ws, &["check", "--coverage", "--verbose"]);
    assert_eq!(r.code, 1);
    assert!(r.stdout.contains("REQ-INV-001"), "{}", r.stdout);
    let claim_closure = [
        "check",
        "--coverage",
        "--spec",
        SPEC_REL,
        "--claim",
        "claim_a",
    ];
    let r = run_in(&ws, &claim_closure);
    assert_ne!(r.code, 0, "claim_a is not implemented yet: {}", r.stdout);

    // One attach, as for a promoted invariant.
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/lib.rs",
            "--lines",
            "1-2",
            "--by",
            "al@example.com",
            "--claim",
            "claim_a",
            "--spec",
            SPEC_REL,
        ],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);

    let r = run_in(&ws, &["invariant", "list"]);
    assert_eq!(r.stdout, "REQ-INV-001  implemented  lineage=1\n");
    let store = read_store(&ws);
    assert!(
        store.contains("detection: manual\n") && store.contains("status: implemented\n"),
        "{store}"
    );

    let r = run_in(&ws, &claim_closure);
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");

    // The claim listing shows the hand-added invariant like a promoted one.
    let r = run_in(&ws, &["lineage", SPEC_REL, "claim:claim_a"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(r.stdout.contains("REQ-INV-001"), "{}", r.stdout);
}

// ---------------------------------------------------------------------------
// `raki port` — relative `port-upstream-root`
// ---------------------------------------------------------------------------

#[test]
fn port_records_the_upstream_relative_to_the_target() {
    let tmp = TempDirGuard::new("port-rel");
    let ws = bare_workspace(&tmp);
    let outside = tmp.path().join("upstream");
    write_file(&outside, "src/lib.rs", SOURCE);
    let abs_ws = s(&ws);
    let abs = tmp.path().to_string_lossy().into_owned();

    // Equal directories: `.` — in every spelling and from every cwd.
    port(&ws, ".", ".");
    assert_eq!(recorded_root(&ws).as_deref(), Some("."));
    let equal = read_store(&ws);
    assert_eq!(
        equal,
        format!("{STORE_MARKER}type: store_meta\nport-upstream-root: .\n")
    );
    for (cwd, upstream, target) in [
        (tmp.path(), abs_ws.as_str(), abs_ws.as_str()),
        (tmp.path(), "ws", "ws"),
        (ws.as_path(), "./src/..", abs_ws.as_str()),
        (ws.join("src").as_path(), "..", ".."),
    ] {
        port(cwd, upstream, target);
        assert_eq!(read_store(&ws), equal, "{upstream} / {target}");
    }

    // Upstream inside the target: the path below it, `/` separators.
    write_file(&ws, "crates/core/src/lib.rs", SOURCE);
    port(&ws, "crates/core/src", ".");
    assert_eq!(recorded_root(&ws).as_deref(), Some("crates/core/src"));
    let inside = read_store(&ws);
    port(tmp.path(), &format!("{abs}/ws/crates/core/src"), "ws");
    assert_eq!(read_store(&ws), inside);

    // Upstream outside the target: leading `..` segments.
    port(&ws, "../upstream", ".");
    assert_eq!(recorded_root(&ws).as_deref(), Some("../upstream"));
    let out = read_store(&ws);
    // Second run, same directories, other spelling: byte-identical.
    port(tmp.path(), &s(&outside), &abs_ws);
    assert_eq!(read_store(&ws), out);
    port(&ws, "../upstream", ".");
    assert_eq!(read_store(&ws), out);

    // Target nested below the upstream.
    let nested = ws.join("deep/target");
    port(&ws, ".", "deep/target");
    assert_eq!(recorded_root(&nested).as_deref(), Some("../.."));

    // Never an absolute path, whatever was typed.
    for root in [&ws, &nested] {
        let store = read_store(root);
        assert!(!store.contains(&abs), "absolute path in {store}");
        assert!(!store.contains("port-upstream-root: /"), "{store}");
    }
}

#[test]
fn port_keeps_invariants_and_second_run_is_byte_identical() {
    let tmp = TempDirGuard::new("port-twice");
    let ws = bare_workspace(&tmp);
    assert_eq!(add(&ws, "REQ-INV-001", "claim_a", "Guard holds").code, 0);

    port(&ws, ".", ".");
    let first = read_store(&ws);
    assert_eq!(
        first,
        format!("{STORE_MARKER}type: store_meta\nport-upstream-root: .\n\n{ADDED_BLOCK}")
    );
    port(&ws, ".", ".");
    assert_eq!(read_store(&ws), first);
    port(tmp.path(), &s(&ws), &s(&ws));
    assert_eq!(read_store(&ws), first);
}

#[test]
fn legacy_absolute_root_still_opens_and_the_next_port_replaces_it() {
    let tmp = TempDirGuard::new("port-legacy");
    let ws = bare_workspace(&tmp);
    let other = tmp.path().join("other");
    write_file(&other, "src/lib.rs", SOURCE);

    // A store as an older raki left it: an absolute root naming another tree.
    port(&ws, ".", ".");
    assert_eq!(add(&ws, "REQ-INV-001", "claim_a", "Guard holds").code, 0);
    let legacy = format!(
        "type: store_meta\nport-upstream-root: {}\n\n{ADDED_BLOCK}",
        s(&other)
    );
    std::fs::write(store_txt(&ws), &legacy).expect("write legacy store");

    // Every store-reading command still opens it.
    let r = run_in(&ws, &["invariant", "list"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, "REQ-INV-001  proposed  lineage=0\n");
    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 1, "stderr: {}", r.stderr);
    assert!(r
        .stdout
        .starts_with("coverage: total=1 failures=1 claim_failures=0\n"));
    let r = run_in(&ws, &["lineage", "--invariant", "REQ-INV-001"]);
    assert!(!r.stderr.contains("parse error"), "{}", r.stderr);
    let r = run_in(&ws, &["lineage", SPEC_REL, "claim:claim_a"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    // Writers keep the legacy value as it is: only `port` owns it.
    let r = add(&ws, "REQ-INV-002", "claim_b", "Second rule");
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(recorded_root(&ws), Some(s(&other)));
    let r = run_in(&ws, &["invariant", "remove", "--id", "REQ-INV-002"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    // The save added the format marker (ADR-0031 section 8); the records
    // are those of the legacy store.
    assert_eq!(read_store(&ws), format!("{STORE_MARKER}{legacy}"));

    // `raki drift` ignores an absolute value: no refusal, whatever --upstream
    // is, exactly as before the relative form existed.
    for upstream in [".", "../other"] {
        let r = run_in(&ws, &["drift", "--upstream", upstream, "--target", "."]);
        assert_eq!(r.code, 0, "{upstream}: {}", r.stderr);
        assert_eq!(r.stdout, "drift: 0 row(s) with status != matched\n");
        assert!(!r.stderr.contains("port-upstream-root"), "{}", r.stderr);
    }

    // The next port replaces the absolute value by the relative form.
    port(&ws, ".", ".");
    assert_eq!(
        read_store(&ws),
        format!("{STORE_MARKER}type: store_meta\nport-upstream-root: .\n\n{ADDED_BLOCK}")
    );
}

// ---------------------------------------------------------------------------
// `raki drift` — upstream-mismatch refusal
// ---------------------------------------------------------------------------

#[test]
fn drift_refuses_an_upstream_other_than_the_one_port_scanned() {
    let tmp = TempDirGuard::new("drift-mismatch");
    let ws = bare_workspace(&tmp);
    let other = tmp.path().join("other");
    write_file(&other, "src/lib.rs", SOURCE);
    write_file(&ws, "crates/core/src/lib.rs", SOURCE);

    // Scanned: the whole tree (`.`).
    port(&ws, ".", ".");
    let store_before = read_store(&ws);

    // Asked for: another directory, outside and inside the target.
    for (upstream, asked) in [
        ("../other", other.clone()),
        ("crates/core", ws.join("crates/core")),
    ] {
        for format in [&[][..], &["--format", "json"][..]] {
            let mut args = vec!["drift", "--upstream", upstream, "--target", "."];
            args.extend_from_slice(format);
            let r = run_in(&ws, &args);
            assert_eq!(r.code, 2, "{upstream}: stderr {}", r.stderr);
            if format.is_empty() {
                assert_eq!(r.stdout, "", "nothing on stdout before the refusal");
            } else {
                // ADR-0031 section 3: one line, the `refused` envelope; no
                // drift report.
                assert_eq!(r.stdout.lines().count(), 1, "{}", r.stdout);
                assert!(
                    r.stdout.starts_with(
                        "{\"schema\":\"raki.spec-report.v1\",\"command\":\"drift\",\
                         \"status\":\"refused\",\"summary\":{},\"items\":[],\
                         \"diagnostics\":[{\"kind\":\"refused\","
                    ),
                    "{}",
                    r.stdout
                );
            }
            assert!(
                r.stderr.starts_with("raki drift: --upstream "),
                "{}",
                r.stderr
            );
            // Both directories and the command to run.
            assert!(r.stderr.contains(&s(&asked)), "asked dir: {}", r.stderr);
            assert!(
                r.stderr.contains(&format!("records {} ", s(&ws))),
                "scanned dir: {}",
                r.stderr
            );
            assert!(
                r.stderr
                    .contains(&format!("raki port --upstream {upstream} --target .")),
                "{}",
                r.stderr
            );
            // The candidate note of a normal run is not printed.
            assert!(!r.stderr.contains("candidate(s) not yet linked"));
        }
    }
    assert_eq!(
        read_store(&ws),
        store_before,
        "drift never writes the store"
    );

    // The recorded root in any spelling: a normal run.
    let abs_ws = s(&ws);
    let mut normal: Option<(String, String)> = None;
    for (cwd, upstream, target) in [
        (ws.as_path(), ".", "."),
        (ws.as_path(), abs_ws.as_str(), "."),
        (ws.as_path(), "src/..", abs_ws.as_str()),
        (tmp.path(), "ws", "ws"),
    ] {
        let r = run_in(cwd, &["drift", "--upstream", upstream, "--target", target]);
        assert_eq!(r.code, 0, "{upstream}/{target}: {}", r.stderr);
        assert_eq!(r.stdout, "drift: 0 row(s) with status != matched\n");
        assert!(r.stderr.contains("candidate(s) not yet linked"));
        match &normal {
            None => normal = Some((r.stdout, r.stderr)),
            Some((stdout, stderr)) => {
                assert_eq!((&r.stdout, &r.stderr), (stdout, stderr));
            }
        }
    }
    let (normal_stdout, normal_stderr) = normal.expect("one normal run");

    // After the port the message asked for, the other upstream is accepted
    // and the first one is refused.
    port(&ws, "../other", ".");
    assert_eq!(recorded_root(&ws).as_deref(), Some("../other"));
    let r = run_in(&ws, &["drift", "--upstream", "../other", "--target", "."]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    let r = run_in(&ws, &["drift", "--upstream", ".", "--target", "."]);
    assert_eq!(r.code, 2);
    assert_eq!(r.stdout, "");
    assert!(r.stderr.contains(&s(&other)), "{}", r.stderr);

    // A recorded directory that no longer exists is still a mismatch.
    std::fs::remove_dir_all(&other).expect("remove other");
    let r = run_in(&ws, &["drift", "--upstream", ".", "--target", "."]);
    assert_eq!(r.code, 2, "stderr: {}", r.stderr);
    assert!(r.stderr.contains(&s(&other)), "{}", r.stderr);

    // No recorded root (the line removed): exactly the normal run again.
    port(&ws, ".", ".");
    std::fs::write(store_txt(&ws), "").expect("empty store");
    for upstream in [".", "crates/core"] {
        let r = run_in(&ws, &["drift", "--upstream", upstream, "--target", "."]);
        assert_eq!(r.code, 0, "{upstream}: {}", r.stderr);
        assert_eq!(r.stdout, normal_stdout);
        assert_eq!(r.stderr, normal_stderr);
    }
    // No store directory at all.
    std::fs::remove_dir_all(ws.join(".hueraki/store")).expect("remove store");
    let r = run_in(
        &ws,
        &["drift", "--upstream", "crates/core", "--target", "."],
    );
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, normal_stdout);
}

/// A directory name that starts like a drive letter (`c:up`) is a relative
/// root that port itself wrote, not an absolute path of an older raki: drift
/// still compares it with `--upstream`.
#[cfg(unix)]
#[test]
fn drift_checks_a_recorded_root_that_looks_like_a_drive_letter() {
    let tmp = TempDirGuard::new("drift-colon-dir");
    let ws = bare_workspace(&tmp);
    let other = tmp.path().join("other");
    write_file(&other, "src/lib.rs", SOURCE);
    write_file(&ws, "c:up/src/lib.rs", SOURCE);

    let r = port(&ws, "c:up", ".");
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(recorded_root(&ws).as_deref(), Some("./c:up"));
    let store_before = read_store(&ws);

    // The recorded directory in any spelling: accepted.
    for upstream in ["c:up", "./c:up", s(&ws.join("c:up")).as_str()] {
        let r = run_in(&ws, &["drift", "--upstream", upstream, "--target", "."]);
        assert_eq!(r.code, 0, "{upstream}: stderr {}", r.stderr);
    }
    // Another directory: refused, with both directories named.
    let r = run_in(&ws, &["drift", "--upstream", "../other", "--target", "."]);
    assert_eq!(r.code, 2, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, "");
    assert!(r.stderr.contains(&s(&other)), "{}", r.stderr);
    assert!(r.stderr.contains(&s(&ws.join("c:up"))), "{}", r.stderr);
    assert_eq!(read_store(&ws), store_before);

    // The bare form (no `./`) is resolved the same way, never skipped.
    std::fs::write(
        store_txt(&ws),
        store_before.replace("port-upstream-root: ./c:up", "port-upstream-root: c:up"),
    )
    .expect("rewrite store");
    assert_eq!(recorded_root(&ws).as_deref(), Some("c:up"));
    let r = run_in(&ws, &["drift", "--upstream", "../other", "--target", "."]);
    assert_eq!(r.code, 2, "stderr: {}", r.stderr);
    let r = run_in(&ws, &["drift", "--upstream", "c:up", "--target", "."]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);

    // A second port of the same directories is byte-identical.
    port(&ws, "c:up", ".");
    assert_eq!(read_store(&ws), store_before);
}

/// `--id` and `--title` are stored one per line: a control character inside
/// either value is a usage error (exit 2) and nothing is written.
#[test]
fn add_rejects_control_characters_in_id_and_title() {
    let tmp = TempDirGuard::new("add-control");
    let ws = bare_workspace(&tmp);
    let before = std::fs::read(store_txt(&ws)).ok();

    for (id, title, flag) in [
        ("REQ-INV\n001", "Guard holds", "--id"),
        ("REQ-INV\t001", "Guard holds", "--id"),
        ("REQ-INV-001\nstatus: implemented", "Guard holds", "--id"),
        ("REQ-INV-001", "Guard\nholds", "--title"),
        ("REQ-INV-001", "Guard\tholds", "--title"),
        ("REQ-INV-001", "Guard holds\nstatus: implemented", "--title"),
        ("REQ-INV-001", "Guard\u{1b}holds", "--title"),
        ("REQ-\u{7f}INV-001", "Guard holds", "--id"),
    ] {
        let r = add(&ws, id, "claim_a", title);
        assert_eq!(r.code, 2, "{id:?} {title:?}: stderr {}", r.stderr);
        assert_eq!(r.stdout, "", "{id:?} {title:?}");
        assert!(
            r.stderr
                .contains(&format!("{flag} must not contain control characters")),
            "{id:?} {title:?}: {}",
            r.stderr
        );
        assert!(r.stderr.contains("raki invariant add --id"), "{}", r.stderr);
        assert_eq!(
            std::fs::read(store_txt(&ws)).ok(),
            before,
            "{id:?} {title:?}"
        );
    }

    // Leading or trailing whitespace is trimmed, not refused.
    let r = add(&ws, "REQ-INV-001\n", "claim_a", "\tGuard holds\n");
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    let store = read_store(&ws);
    assert!(store.contains("title: Guard holds\n"), "{store}");
}

#[test]
fn recorded_root_never_widens_read_confinement() {
    // A store that claims the whole machine was scanned (`../../..` up to `/`)
    // and a span pointing outside the workspace: closure and lineage must not
    // read that file because of the recorded root.
    let tmp = TempDirGuard::new("confine");
    let ws = bare_workspace(&tmp);
    let secret = tmp.path().join("outside/secret.rs");
    write_file(tmp.path(), "outside/secret.rs", SOURCE);
    assert_eq!(add(&ws, "REQ-INV-001", "claim_a", "Guard holds").code, 0);
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/lib.rs",
            "--lines",
            "1-2",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);

    let depth = ws.components().count();
    let up_to_root = vec![".."; depth].join("/");
    let honest = read_store(&ws);
    let with_root = |root: &str| {
        format!("type: store_meta\nport-upstream-root: {root}\n\n{honest}")
            .replace("file: src/lib.rs", &format!("file: {}", s(&secret)))
    };
    let run_all = |ws: &Path| -> Vec<(i32, String, String)> {
        [
            &["check", "--coverage", "--verbose"][..],
            &["check", "--coverage", "--strict"][..],
            &["lineage", "--invariant", "REQ-INV-001"][..],
        ]
        .iter()
        .map(|args| {
            let r = run_in(ws, args);
            (r.code, r.stdout, r.stderr)
        })
        .collect()
    };

    // Baseline: the same out-of-tree span with a root that names the target.
    std::fs::write(store_txt(&ws), with_root(".")).expect("write store");
    let baseline = run_all(&ws);
    // The recorded root widened to `/`, relative and absolute spelling: the
    // commands behave exactly as in the baseline.
    for root in [up_to_root.as_str(), "/", "../outside"] {
        std::fs::write(store_txt(&ws), with_root(root)).expect("write store");
        assert_eq!(run_all(&ws), baseline, "root `{root}` changed the reads");
    }
}
