//! Integration tests for the claim link (issue #53): `raki invariant promote --claim`,
//! `raki lineage attach --claim`, and the `raki lineage <spec> claim:<id>`
//! listing of linked invariants and code spans.
//!
//! These spawn the compiled `raki` binary (stdout/stderr split, exit codes,
//! working directory), which cannot live as an inline `#[cfg(test)]` block in
//! `main.rs`. Same style as `tests/lineage_followups.rs`: zero external test
//! crates, RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-claim-{tag}-{pid}-{nanos}-{seq}"));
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
/// `./.hueraki/port`, `./.hueraki/store` and `./.hueraki/hueraki.toml` apply.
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

/// `docs/examples/checkout.reqspec` — declares `CLAIM_A` and `CLAIM_B`.
fn checkout_spec() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/examples/checkout.reqspec")
        .canonicalize()
        .expect("checkout.reqspec")
        .to_string_lossy()
        .into_owned()
}

const CLAIM_A: &str = "claim_checkout_red_center_cta";
const CLAIM_B: &str = "claim_brand_primary_cta_color";

const SOURCE: &str = "//! REQ-AUTH-001 — tokens must be validated before use\n\
     pub fn validate_token(_t: &str) -> bool { true }\n\
     pub fn refresh_token(_t: &str) -> bool { true }\n\
     pub fn revoke_token(_t: &str) -> bool { true }\n";

/// A ported workspace: `<tmp>/target` holds `.hueraki/port` with at least
/// three candidates and a `src/lib.rs` to attach spans to. Returns the target
/// directory and the sorted candidate ids.
fn seed_and_port(tmp: &TempDirGuard) -> (PathBuf, Vec<String>) {
    let upstream = tmp.path().join("upstream");
    let target = tmp.path().join("target");
    write_file(&upstream, "src/lib.rs", SOURCE);
    write_file(&target, "src/lib.rs", SOURCE);
    let up = upstream.to_string_lossy().into_owned();
    let tg = target.to_string_lossy().into_owned();
    let r = run_in(tmp.path(), &["port", "--upstream", &up, "--target", &tg]);
    assert_eq!(r.code, 0, "port failed: {}", r.stderr);
    let drafts = target.join(".hueraki/port/req-inv-drafts");
    let mut ids: Vec<String> = std::fs::read_dir(&drafts)
        .expect("read drafts dir")
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().and_then(|x| x.to_str()) == Some("txt"))
                .then(|| p.file_stem().and_then(|s| s.to_str()).map(String::from))
                .flatten()
        })
        .collect();
    ids.sort();
    assert!(ids.len() >= 3, "expected >= 3 candidates, got {ids:?}");
    (target, ids)
}

fn store_txt(target: &Path) -> PathBuf {
    target.join(".hueraki/store/store.txt")
}

fn read_store(target: &Path) -> String {
    std::fs::read_to_string(store_txt(target)).expect("read store.txt")
}

/// The `type: invariant` / `type: lineage` blocks of `store` whose text
/// contains `needle`, each ending in a newline.
fn blocks_with(store: &str, kind: &str, needle: &str) -> Vec<String> {
    store
        .split("\n\n")
        .map(|b| format!("{}\n", b.trim_end()))
        .filter(|b| b.starts_with(&format!("type: {kind}\n")) && b.contains(needle))
        .collect()
}

/// The raw text of the JSON array stored under `"key":[...]` (first match).
/// The arrays read here hold flat objects of strings/numbers/null, so the
/// first `]` closes them.
fn json_array<'a>(json: &'a str, key: &str) -> &'a str {
    let marker = format!("\"{key}\":[");
    let start = json
        .find(&marker)
        .unwrap_or_else(|| panic!("no `{key}` array in {json}"))
        + marker.len();
    let end = json[start..].find(']').expect("array end") + start;
    &json[start..end]
}

/// The `status` that `check --coverage --format json` reports for `id`.
fn closure_status(closure_json: &str, id: &str) -> String {
    let marker = format!("{{\"id\":\"{id}\",\"status\":\"");
    let start = closure_json
        .find(&marker)
        .unwrap_or_else(|| panic!("`{id}` not in closure report {closure_json}"))
        + marker.len();
    let end = closure_json[start..].find('"').expect("status end") + start;
    closure_json[start..end].to_owned()
}

#[test]
fn promote_with_claim_then_attach_then_lineage_lists_links_and_closure_follows() {
    let tmp = TempDirGuard::new("flow");
    let (target, cands) = seed_and_port(&tmp);
    let spec = checkout_spec();
    let node_a = format!("claim:{CLAIM_A}");

    // A missing store: the claim node still resolves, with nothing linked.
    let r = run_in(&target, &["lineage", &spec, &node_a]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(r.stdout.contains(&format!("node={node_a} ")));
    assert!(r.stdout.contains("upstream=") && r.stdout.contains("downstream="));
    assert!(r.stdout.contains("edge="));
    assert!(!r.stdout.contains("invariant=") && !r.stdout.contains("span="));
    let text_before_links = r.stdout;
    let r = run_in(&target, &["lineage", &spec, &node_a, "--format", "json"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(r.stdout.contains("\"invariants\":[]"), "{}", r.stdout);
    assert!(r.stdout.contains("\"spans\":[]"), "{}", r.stdout);

    // Invariant A: the claim is on the invariant record.
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--id",
            "REQ-INV-A",
            "--claim",
            CLAIM_A,
            "--spec",
            &spec,
        ],
    );
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
    assert!(
        r.stdout.contains(&format!(
            "raki invariant promote: promoted {} → REQ-INV-A (status: proposed)",
            cands[0]
        )),
        "success line changed: {}",
        r.stdout
    );
    let store = read_store(&target);
    let inv_a = blocks_with(&store, "invariant", "id: REQ-INV-A\n");
    assert_eq!(inv_a.len(), 1);
    assert!(inv_a[0].contains(&format!("claim: {CLAIM_A}\n")), "{store}");

    // Invariant B: promoted without a claim; one of its spans gets the link.
    // Invariant C: linked to another claim.
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[1],
            "--id",
            "REQ-INV-B",
        ],
    );
    assert_eq!(r.code, 0, "promote B failed: {}", r.stderr);
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[2],
            "--id",
            "REQ-INV-C",
            "--claim",
            CLAIM_B,
            "--spec",
            &spec,
        ],
    );
    assert_eq!(r.code, 0, "promote C failed: {}", r.stderr);

    // Before any attach the linked invariant is listed as proposed and the
    // closure check reports it with a failing status.
    let r = run_in(&target, &["lineage", &spec, &node_a, "--format", "json"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(
        json_array(&r.stdout, "invariants"),
        r#"{"id":"REQ-INV-A","status":"proposed"}"#
    );
    assert_eq!(json_array(&r.stdout, "spans"), "");
    let closure = run_in(&target, &["check", "--coverage", "--format", "json"]);
    assert_eq!(closure.code, 1, "closure must fail before the attach");
    let before = closure_status(&closure.stdout, "REQ-INV-A");
    assert_ne!(before, "ok");
    assert_eq!(before, "missing-lineage");

    // Attach: A without --claim (listed through the invariant's own link),
    // B with --claim (listed through the span), C for the other claim.
    let attach = |invariant: &str, lines: &str, claim: Option<&str>| -> Run {
        let mut args = vec![
            "lineage",
            "attach",
            "--invariant",
            invariant,
            "--file",
            "src/lib.rs",
            "--lines",
            lines,
            "--by",
            "alice@example.com",
            "--date",
            "2026-01-02",
        ];
        if let Some(claim) = claim {
            args.extend(["--claim", claim, "--spec", &spec]);
        }
        run_in(&target, &args)
    };
    let r = attach("REQ-INV-A", "2-2", None);
    assert_eq!(r.code, 0, "attach A failed: {}", r.stderr);
    let r = attach("REQ-INV-B", "3-3", Some(CLAIM_A));
    assert_eq!(r.code, 0, "attach B failed: {}", r.stderr);
    assert!(
        r.stdout
            .contains("raki lineage attach: REQ-INV-B — appended span src/lib.rs:3-3"),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains("raki lineage attach: REQ-INV-B: proposed → implemented"),
        "{}",
        r.stdout
    );
    // A second span of B without the link, and C's span for the other claim.
    let r = attach("REQ-INV-B", "1-1", None);
    assert_eq!(r.code, 0, "attach B (unlinked span) failed: {}", r.stderr);
    let r = attach("REQ-INV-C", "4-4", Some(CLAIM_B));
    assert_eq!(r.code, 0, "attach C failed: {}", r.stderr);

    let store = read_store(&target);
    let b_linked = blocks_with(&store, "lineage", "line-start: 3\n");
    assert_eq!(b_linked.len(), 1);
    assert!(b_linked[0].contains("invariant-id: REQ-INV-B\n"));
    assert!(
        b_linked[0].contains(&format!("claim: {CLAIM_A}\n")),
        "{store}"
    );
    // No claim line where no --claim was given.
    for needle in ["line-start: 2\n", "line-start: 1\n"] {
        let block = blocks_with(&store, "lineage", needle);
        assert_eq!(block.len(), 1);
        assert!(!block[0].contains("claim:"), "{store}");
    }
    assert!(!blocks_with(&store, "invariant", "id: REQ-INV-B\n")[0].contains("claim:"));

    // Text listing: the graph lines are unchanged, the links are appended.
    let r = run_in(&target, &["lineage", &spec, &node_a]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout.starts_with(&text_before_links),
        "node/upstream/downstream/edge lines must be unchanged:\n{}",
        r.stdout
    );
    let added: Vec<&str> = r.stdout[text_before_links.len()..].lines().collect();
    assert_eq!(
        added,
        [
            "invariant=REQ-INV-A status=implemented",
            "invariant=REQ-INV-B status=implemented",
            "span=REQ-INV-A src/lib.rs:2-2",
            "span=REQ-INV-B src/lib.rs:3-3",
        ]
    );

    // JSON listing: same links under `summary`, `items` still only edges.
    let r = run_in(&target, &["lineage", &spec, &node_a, "--format", "json"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    let json = r.stdout.trim();
    assert!(json.starts_with(r#"{"schema":"raki.spec-report.v1","command":"lineage","status":"ok","summary":{"node":{"id":"claim:claim_checkout_red_center_cta","kind":"claim","label":"#), "{json}");
    assert!(json.contains("\"upstream\":[") && json.contains("\"downstream\":["));
    assert_eq!(
        json_array(json, "invariants"),
        r#"{"id":"REQ-INV-A","status":"implemented"},{"id":"REQ-INV-B","status":"implemented"}"#
    );
    assert_eq!(
        json_array(json, "spans"),
        concat!(
            r#"{"invariant":"REQ-INV-A","file":"src/lib.rs","line_start":2,"line_end":2,"symbol":null},"#,
            r#"{"invariant":"REQ-INV-B","file":"src/lib.rs","line_start":3,"line_end":3,"symbol":null}"#
        )
    );
    let items = json_array(json, "items");
    let edge_lines = text_before_links
        .lines()
        .filter(|l| l.starts_with("edge="))
        .count();
    assert!(edge_lines > 0);
    assert_eq!(items.matches("\"relation\":").count(), edge_lines);
    assert_eq!(items.matches("{\"from\":").count(), edge_lines);
    assert!(!items.contains("REQ-INV-"), "items must hold only edges");

    // The other claim lists only its own invariant and span.
    let r = run_in(
        &target,
        &[
            "lineage",
            &spec,
            &format!("claim:{CLAIM_B}"),
            "--format",
            "json",
        ],
    );
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(
        json_array(&r.stdout, "invariants"),
        r#"{"id":"REQ-INV-C","status":"implemented"}"#
    );
    assert_eq!(
        json_array(&r.stdout, "spans"),
        r#"{"invariant":"REQ-INV-C","file":"src/lib.rs","line_start":4,"line_end":4,"symbol":null}"#
    );

    // `--store <dir>` names the store explicitly; an empty one links nothing.
    let store_dir = target.join(".hueraki/store");
    let store_s = store_dir.to_string_lossy().into_owned();
    let r = run_in(
        tmp.path(),
        &["lineage", &spec, &node_a, "--store", &store_s],
    );
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(r.stdout.contains("invariant=REQ-INV-A status=implemented"));
    let empty = tmp.path().join("empty-store");
    std::fs::create_dir_all(&empty).unwrap();
    let empty_s = empty.to_string_lossy().into_owned();
    let r = run_in(
        tmp.path(),
        &[
            "lineage", &spec, &node_a, "--format", "json", "--store", &empty_s,
        ],
    );
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(r.stdout.contains("\"invariants\":[]") && r.stdout.contains("\"spans\":[]"));

    // A non-claim node gets no link listing.
    let r = run_in(&target, &["lineage", &spec, "owner:alice@example.com"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(!r.stdout.contains("invariant=") && !r.stdout.contains("span="));
    let r = run_in(
        &target,
        &[
            "lineage",
            &spec,
            "owner:alice@example.com",
            "--format",
            "json",
        ],
    );
    assert!(!r.stdout.contains("\"invariants\"") && !r.stdout.contains("\"spans\""));

    // Closure: every invariant the claim lists is now `ok` in the unchanged
    // `check --coverage --format json` report.
    let closure = run_in(&target, &["check", "--coverage", "--format", "json"]);
    assert_eq!(closure.code, 0, "coverage: {}", closure.stdout);
    assert!(closure
        .stdout
        .starts_with("{\"total\":3,\"failures\":0,\"entries\":["));
    for id in ["REQ-INV-A", "REQ-INV-B"] {
        assert!(json_array(json, "invariants").contains(&format!("\"id\":\"{id}\"")));
        assert_eq!(closure_status(&closure.stdout, id), "ok");
    }
}

#[test]
fn unknown_claim_is_an_error_and_leaves_the_store_unchanged() {
    let tmp = TempDirGuard::new("unknown");
    let (target, cands) = seed_and_port(&tmp);
    let spec = checkout_spec();

    // `raki port` already wrote the store (its `store_meta` block only).
    let ported = read_store(&target);
    assert!(!ported.contains("type: invariant"));
    let unchanged = |target: &Path| read_store(target) == ported;

    // promote: nothing is promoted.
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--id",
            "REQ-INV-A",
            "--claim",
            "claim_no_such_claim",
            "--spec",
            &spec,
        ],
    );
    assert_eq!(r.code, 1, "stdout={} stderr={}", r.stdout, r.stderr);
    assert!(r.stderr.contains("claim_no_such_claim"), "{}", r.stderr);
    assert!(r.stdout.is_empty());
    assert!(unchanged(&target), "nothing may be written");

    // The bare claim name is not the claim id.
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--claim",
            "checkout_red_center_cta",
            "--spec",
            &spec,
        ],
    );
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains(CLAIM_A), "hint expected: {}", r.stderr);
    assert!(unchanged(&target));

    // An unreadable or unparsable spec names the spec path.
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--claim",
            CLAIM_A,
            "--spec",
            "missing/spec.reqspec",
        ],
    );
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("missing/spec.reqspec"), "{}", r.stderr);
    write_file(&target, "broken.reqspec", "this is not a reqspec\n");
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--claim",
            CLAIM_A,
            "--spec",
            "broken.reqspec",
        ],
    );
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("broken.reqspec"), "{}", r.stderr);
    assert!(unchanged(&target));

    // Flags without a value, and --spec on its own, are usage errors.
    for args in [
        &["invariant", "promote", "--candidate", &cands[0], "--claim"][..],
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--claim",
            CLAIM_A,
            "--spec",
        ][..],
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--spec",
            &spec,
        ][..],
    ] {
        let r = run_in(&target, args);
        assert_eq!(r.code, 2, "args {args:?}: {}", r.stderr);
        assert!(
            r.stderr.contains("--claim") || r.stderr.contains("--spec"),
            "{}",
            r.stderr
        );
        assert!(r.stdout.is_empty(), "{}", r.stdout);
        assert!(unchanged(&target));
    }

    // lineage attach: no span attached, no proposed → implemented flip.
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--id",
            "REQ-INV-A",
        ],
    );
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
    let before = read_store(&target);
    assert!(before.contains("status: proposed\n"));
    for (spec_arg, code, named) in [
        (spec.as_str(), 1, "claim_no_such_claim"),
        ("missing/spec.reqspec", 2, "missing/spec.reqspec"),
        ("broken.reqspec", 1, "broken.reqspec"),
    ] {
        let r = run_in(
            &target,
            &[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-A",
                "--file",
                "src/lib.rs",
                "--lines",
                "2-2",
                "--by",
                "alice@example.com",
                "--claim",
                "claim_no_such_claim",
                "--spec",
                spec_arg,
            ],
        );
        assert_eq!(r.code, code, "stdout={} stderr={}", r.stdout, r.stderr);
        assert!(r.stderr.contains(named), "{}", r.stderr);
        assert!(r.stdout.is_empty());
        assert_eq!(read_store(&target), before, "store must be unchanged");
    }
}

#[test]
fn spec_comes_from_hueraki_toml_when_spec_flag_is_absent() {
    let tmp = TempDirGuard::new("config");
    let (target, cands) = seed_and_port(&tmp);
    let attach_args = |claim: &'static str| {
        vec![
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-A",
            "--file",
            "src/lib.rs",
            "--lines",
            "2-2",
            "--by",
            "alice@example.com",
            "--claim",
            claim,
        ]
    };

    // `raki port` already wrote the store (its `store_meta` block only).
    let ported = read_store(&target);
    assert!(!ported.contains("type: invariant"));
    let unchanged = |target: &Path| read_store(target) == ported;

    // Neither --spec nor a config: an error, nothing written.
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--claim",
            CLAIM_A,
        ],
    );
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("--spec"), "{}", r.stderr);
    assert!(r.stdout.is_empty());
    assert!(unchanged(&target));

    // A config without the key is the same error.
    write_file(&target, ".hueraki/hueraki.toml", "version = 1\n");
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--claim",
            CLAIM_A,
        ],
    );
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("hueraki.toml"), "{}", r.stderr);
    assert!(unchanged(&target));

    // The file `raki init` writes: a path relative to the directory that
    // holds `.hueraki`.
    std::fs::copy(checkout_spec(), target.join("requirements.reqspec")).unwrap();
    write_file(
        &target,
        ".hueraki/hueraki.toml",
        "version = 1\nrequirements = \"requirements.reqspec\"\n",
    );
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--claim",
            "claim_nope",
        ],
    );
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("claim_nope"), "{}", r.stderr);
    assert!(unchanged(&target));

    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--id",
            "REQ-INV-A",
            "--claim",
            CLAIM_A,
        ],
    );
    assert_eq!(r.code, 0, "promote via config failed: {}", r.stderr);
    assert!(read_store(&target).contains(&format!("claim: {CLAIM_A}\n")));

    let before = read_store(&target);
    let r = run_in(&target, &attach_args("claim_nope"));
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("claim_nope"), "{}", r.stderr);
    assert_eq!(read_store(&target), before);

    let r = run_in(&target, &attach_args(CLAIM_B));
    assert_eq!(r.code, 0, "attach via config failed: {}", r.stderr);
    let store = read_store(&target);
    let span = blocks_with(&store, "lineage", "invariant-id: REQ-INV-A\n");
    assert_eq!(span.len(), 1);
    assert!(span[0].contains(&format!("claim: {CLAIM_B}\n")), "{store}");

    // --spec wins over the config.
    write_file(
        &target,
        ".hueraki/hueraki.toml",
        "requirements = \"does-not-exist.reqspec\"\n",
    );
    let r = run_in(&target, &attach_args(CLAIM_B));
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("does-not-exist.reqspec"), "{}", r.stderr);
    let spec = checkout_spec();
    let mut args = attach_args(CLAIM_B);
    args.extend(["--spec", &spec]);
    let r = run_in(&target, &args);
    assert_eq!(r.code, 0, "--spec must override the config: {}", r.stderr);
}

#[test]
fn without_claim_nothing_is_read_and_no_claim_line_is_written() {
    let tmp = TempDirGuard::new("noclaim");
    let (target, cands) = seed_and_port(&tmp);
    // A config that points at a missing spec: it must never be consulted.
    write_file(
        &target,
        ".hueraki/hueraki.toml",
        "requirements = \"does-not-exist.reqspec\"\n",
    );

    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--id",
            "REQ-INV-A",
        ],
    );
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
    assert!(r.stderr.is_empty(), "{}", r.stderr);
    let r = run_in(
        &target,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-A",
            "--file",
            "src/lib.rs",
            "--lines",
            "2-2",
            "--by",
            "alice@example.com",
        ],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    assert!(r.stderr.is_empty(), "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "raki lineage attach: REQ-INV-A — appended span src/lib.rs:2-2\n\
         raki lineage attach: REQ-INV-A: proposed → implemented\n"
    );
    assert!(!read_store(&target).contains("claim:"));
}

#[test]
fn repromote_with_claim_is_a_noop_that_keeps_the_record() {
    let tmp = TempDirGuard::new("noop");
    let (target, cands) = seed_and_port(&tmp);
    let spec = checkout_spec();
    let promote = |claim: Option<&str>| -> Run {
        let mut args = vec![
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--id",
            "REQ-INV-A",
        ];
        if let Some(claim) = claim {
            args.extend(["--claim", claim, "--spec", &spec]);
        }
        run_in(&target, &args)
    };

    let r = promote(Some(CLAIM_A));
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
    let before = read_store(&target);
    assert!(before.contains(&format!("claim: {CLAIM_A}\n")));

    for claim in [Some(CLAIM_A), Some(CLAIM_B), None] {
        let r = promote(claim);
        assert_eq!(r.code, 0, "re-promote failed: {}", r.stderr);
        assert!(r.stdout.contains("no-op"), "{}", r.stdout);
        assert_eq!(read_store(&target), before, "re-promote must not rewrite");
    }
}

/// A store written before the claim link existed: no `claim:` line anywhere.
const OLD_STORE: &str = "type: invariant\n\
     id: REQ-INV-OLD\n\
     title: signature validate_token\n\
     seam: resource\n\
     kind: feature-presence\n\
     detection: signature\n\
     confidence: 2\n\
     upstream-ref: src/lib.rs:2\n\
     enforcement-mechanism: runtime-check\n\
     status: implemented\n\
     adversarial-coverage: not-applicable\n\
     source-candidate-id: INV-CAND-51a4571beb9910f1\n\
     source-graph-hash: 7b02e6393ddd36fa\n\
     \n\
     type: lineage\n\
     invariant-id: REQ-INV-OLD\n\
     file: src/lib.rs\n\
     line-start: 2\n\
     line-end: 2\n\
     attributed-by: alice@example.com\n\
     date: 2026-01-02\n";

#[test]
fn old_format_store_still_loads_in_lineage_closure_and_attach() {
    let tmp = TempDirGuard::new("oldstore");
    let target = tmp.path().join("target");
    write_file(&target, "src/lib.rs", SOURCE);
    write_file(&target, ".hueraki/store/store.txt", OLD_STORE);
    let spec = checkout_spec();

    let r = run_in(&target, &["lineage", "--invariant", "REQ-INV-OLD"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout.contains("invariant=REQ-INV-OLD matches=1"),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains("REQ-INV-OLD src/lib.rs:2-2"),
        "{}",
        r.stdout
    );

    let r = run_in(&target, &["check", "--coverage", "--format", "json"]);
    assert_eq!(r.code, 0, "coverage: {} {}", r.stdout, r.stderr);
    assert_eq!(closure_status(&r.stdout, "REQ-INV-OLD"), "ok");

    // No record carries a claim, so no claim lists anything.
    let r = run_in(
        &target,
        &[
            "lineage",
            &spec,
            &format!("claim:{CLAIM_A}"),
            "--format",
            "json",
        ],
    );
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(r.stdout.contains("\"invariants\":[]") && r.stdout.contains("\"spans\":[]"));

    // A further attach loads and re-saves the old records byte for byte.
    let r = run_in(
        &target,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-OLD",
            "--file",
            "src/lib.rs",
            "--lines",
            "3-3",
            "--by",
            "bob@example.com",
            "--date",
            "2026-02-03",
        ],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    let store = read_store(&target);
    assert!(
        store.starts_with(&format!("format: raki.store.v1\n\n{OLD_STORE}")),
        "old records changed:\n{store}"
    );
    assert!(!store.contains("claim:"));
    assert_eq!(blocks_with(&store, "lineage", "REQ-INV-OLD").len(), 2);

    // And a claim can be linked on top of the old store.
    let r = run_in(
        &target,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-OLD",
            "--file",
            "src/lib.rs",
            "--lines",
            "4-4",
            "--by",
            "bob@example.com",
            "--claim",
            CLAIM_A,
            "--spec",
            &spec,
        ],
    );
    assert_eq!(r.code, 0, "attach --claim failed: {}", r.stderr);
    let r = run_in(&target, &["lineage", &spec, &format!("claim:{CLAIM_A}")]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(r
        .stdout
        .contains("invariant=REQ-INV-OLD status=implemented"));
    assert!(r.stdout.contains("span=REQ-INV-OLD src/lib.rs:4-4"));
    assert!(!r.stdout.contains("span=REQ-INV-OLD src/lib.rs:2-2"));
}

#[test]
fn legacy_two_file_store_still_loads() {
    let tmp = TempDirGuard::new("legacy");
    let target = tmp.path().join("target");
    write_file(&target, "src/lib.rs", SOURCE);
    let (inv, lin) = OLD_STORE.split_once("\ntype: lineage\n").unwrap();
    let inv = inv.strip_prefix("type: invariant\n").unwrap();
    write_file(&target, ".hueraki/store/invariants.txt", inv);
    write_file(&target, ".hueraki/store/lineage.txt", lin);

    let r = run_in(&target, &["lineage", "--invariant", "REQ-INV-OLD"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout.contains("invariant=REQ-INV-OLD matches=1"),
        "{}",
        r.stdout
    );
    let r = run_in(&target, &["check", "--coverage", "--format", "json"]);
    assert_eq!(r.code, 0, "coverage: {} {}", r.stdout, r.stderr);
    assert_eq!(closure_status(&r.stdout, "REQ-INV-OLD"), "ok");
}

#[test]
fn usage_and_help_document_the_claim_link() {
    let tmp = TempDirGuard::new("usage");
    let r = run_in(tmp.path(), &["invariant", "promote", "--bogus"]);
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("[--claim <claim-id> [--spec <path>]]"),
        "{}",
        r.stderr
    );
    let r = run_in(tmp.path(), &["lineage", "attach", "--bogus"]);
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("[--claim <claim-id> [--spec <path>]]"),
        "{}",
        r.stderr
    );

    let r = run_in(tmp.path(), &["help", "lineage"]);
    let help = format!("{}{}", r.stdout, r.stderr);
    for needle in [
        "lineage <path> <node-id> [--format json|text]",
        "lineage <path> claim:<id> [--store <dir>] [--format json|text]",
        "--claim <claim-id>",
        "--spec <path>",
    ] {
        assert!(help.contains(needle), "help lacks `{needle}`:\n{help}");
    }
}

/// `lineage attach` for `invariant` on `src/lib.rs:<lines>`; `extra` is
/// appended to the arguments (`--claim`, `--spec`, `--symbol`, `--date`).
fn attach_span(target: &Path, invariant: &str, lines: &str, extra: &[&str]) -> Run {
    let mut args = vec![
        "lineage",
        "attach",
        "--invariant",
        invariant,
        "--file",
        "src/lib.rs",
        "--lines",
        lines,
        "--by",
        "alice@example.com",
    ];
    args.extend_from_slice(extra);
    run_in(target, &args)
}

#[test]
fn reattach_keeps_the_claim_link_unless_a_new_claim_is_given() {
    let tmp = TempDirGuard::new("refresh");
    let (target, cands) = seed_and_port(&tmp);
    let spec = checkout_spec();
    let node_a = format!("claim:{CLAIM_A}");
    let node_b = format!("claim:{CLAIM_B}");
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--id",
            "REQ-INV-A",
        ],
    );
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);

    let r = attach_span(
        &target,
        "REQ-INV-A",
        "2-2",
        &["--date", "2026-01-02", "--claim", CLAIM_A, "--spec", &spec],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    assert!(r.stdout.contains("appended span src/lib.rs:2-2"));

    // Refresh without --claim: the record is updated in place (new date) and
    // the stored claim link survives. No spec is needed for this.
    let r = attach_span(&target, "REQ-INV-A", "2-2", &["--date", "2026-03-04"]);
    assert_eq!(r.code, 0, "re-attach failed: {}", r.stderr);
    assert!(
        r.stdout
            .contains("raki lineage attach: REQ-INV-A — refreshed span in place src/lib.rs:2-2"),
        "{}",
        r.stdout
    );
    let store = read_store(&target);
    let span = blocks_with(&store, "lineage", "line-start: 2\n");
    assert_eq!(span.len(), 1, "{store}");
    assert!(span[0].contains("date: 2026-03-04\n"), "{store}");
    assert!(span[0].contains(&format!("claim: {CLAIM_A}\n")), "{store}");
    let r = run_in(&target, &["lineage", &spec, &node_a]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout.contains("span=REQ-INV-A src/lib.rs:2-2"),
        "{}",
        r.stdout
    );

    // Refresh with the same --claim keeps it too.
    let r = attach_span(
        &target,
        "REQ-INV-A",
        "2-2",
        &["--date", "2026-03-05", "--claim", CLAIM_A, "--spec", &spec],
    );
    assert_eq!(r.code, 0, "re-attach failed: {}", r.stderr);
    assert!(r.stdout.contains("refreshed span in place"));
    let store = read_store(&target);
    let span = blocks_with(&store, "lineage", "line-start: 2\n");
    assert_eq!(span.len(), 1, "{store}");
    assert!(span[0].contains(&format!("claim: {CLAIM_A}\n")), "{store}");

    // Refresh with another --claim moves the link.
    let r = attach_span(
        &target,
        "REQ-INV-A",
        "2-2",
        &["--claim", CLAIM_B, "--spec", &spec],
    );
    assert_eq!(r.code, 0, "re-attach failed: {}", r.stderr);
    assert!(r.stdout.contains("refreshed span in place"));
    let store = read_store(&target);
    let span = blocks_with(&store, "lineage", "line-start: 2\n");
    assert_eq!(span.len(), 1, "{store}");
    assert!(span[0].contains(&format!("claim: {CLAIM_B}\n")), "{store}");
    assert!(!store.contains(&format!("claim: {CLAIM_A}\n")), "{store}");
    let r = run_in(&target, &["lineage", &spec, &node_a]);
    assert!(!r.stdout.contains("span="), "{}", r.stdout);
    let r = run_in(&target, &["lineage", &spec, &node_b]);
    assert!(
        r.stdout.contains("span=REQ-INV-A src/lib.rs:2-2"),
        "{}",
        r.stdout
    );

    // The link belongs to one span: another span of the same invariant, and
    // the same lines under a symbol (a distinct span), do not inherit it.
    let r = attach_span(&target, "REQ-INV-A", "3-3", &[]);
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    let r = attach_span(&target, "REQ-INV-A", "2-2", &["--symbol", "validate_token"]);
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    assert!(r.stdout.contains("appended span"), "{}", r.stdout);
    let store = read_store(&target);
    assert_eq!(store.matches("\nclaim: ").count(), 1, "{store}");

    // A span that never had a link gets none on refresh.
    let r = attach_span(&target, "REQ-INV-A", "3-3", &["--date", "2026-03-06"]);
    assert_eq!(r.code, 0, "re-attach failed: {}", r.stderr);
    assert!(r.stdout.contains("refreshed span in place"));
    let store = read_store(&target);
    assert!(
        !blocks_with(&store, "lineage", "line-start: 3\n")[0].contains("claim:"),
        "{store}"
    );
}

#[test]
fn span_symbol_is_listed_in_text_and_json() {
    let tmp = TempDirGuard::new("symbol");
    let (target, cands) = seed_and_port(&tmp);
    let spec = checkout_spec();
    let node_a = format!("claim:{CLAIM_A}");
    let r = run_in(
        &target,
        &[
            "invariant",
            "promote",
            "--candidate",
            &cands[0],
            "--id",
            "REQ-INV-A",
        ],
    );
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
    let r = attach_span(
        &target,
        "REQ-INV-A",
        "2-2",
        &[
            "--symbol",
            "validate_token",
            "--claim",
            CLAIM_A,
            "--spec",
            &spec,
        ],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    let r = attach_span(
        &target,
        "REQ-INV-A",
        "3-3",
        &["--claim", CLAIM_A, "--spec", &spec],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);

    let r = run_in(&target, &["lineage", &spec, &node_a]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    let spans: Vec<&str> = r
        .stdout
        .lines()
        .filter(|l| l.starts_with("span="))
        .collect();
    assert_eq!(
        spans,
        [
            "span=REQ-INV-A src/lib.rs:2-2 symbol=validate_token",
            "span=REQ-INV-A src/lib.rs:3-3",
        ]
    );

    let r = run_in(&target, &["lineage", &spec, &node_a, "--format", "json"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(
        json_array(&r.stdout, "spans"),
        concat!(
            r#"{"invariant":"REQ-INV-A","file":"src/lib.rs","line_start":2,"line_end":2,"symbol":"validate_token"},"#,
            r#"{"invariant":"REQ-INV-A","file":"src/lib.rs","line_start":3,"line_end":3,"symbol":null}"#
        )
    );
}

#[test]
fn store_flag_without_a_value_is_a_usage_error() {
    let tmp = TempDirGuard::new("storeflag");
    let spec = checkout_spec();
    let node_a = format!("claim:{CLAIM_A}");

    let r = run_in(tmp.path(), &["lineage", &spec, &node_a, "--store"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.stdout, "", "no listing on a usage error");
    assert!(
        r.stderr.contains("raki lineage: --store needs a directory"),
        "{}",
        r.stderr
    );

    // An empty value is no directory either.
    let r = run_in(tmp.path(), &["lineage", &spec, &node_a, "--store", ""]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("--store needs a directory"));

    let r = run_in(
        tmp.path(),
        &["lineage", &spec, &node_a, "--format", "json", "--store"],
    );
    assert_eq!(r.code, 2);
    assert!(
        r.stdout.contains(
            r#""command":"lineage","status":"usage_error","summary":{},"items":[],"diagnostics":[{"kind":"usage","file":null,"line":null,"severity":"error","message":"--store needs a directory"}]"#
        ),
        "{}",
        r.stdout
    );
}

#[test]
fn unreadable_store_fails_when_named_and_is_an_advisory_by_default() {
    let tmp = TempDirGuard::new("badstore");
    let spec = checkout_spec();
    let node_a = format!("claim:{CLAIM_A}");
    // A store.txt that is not a store: `Store::open` rejects it.
    let target = tmp.path().join("target");
    write_file(&target, ".hueraki/store/store.txt", "not a store\n");
    let named = tmp.path().join("named");
    write_file(&named, "store.txt", "not a store\n");
    let named_s = named.to_string_lossy().into_owned();

    // Named with --store: a hard failure, nothing listed.
    let r = run_in(
        tmp.path(),
        &["lineage", &spec, &node_a, "--store", &named_s],
    );
    assert_eq!(r.code, 2);
    assert_eq!(
        r.stdout, "",
        "no listing when the named store is unreadable"
    );
    assert!(
        r.stderr.contains(&format!(
            "raki lineage: failed to open store at {named_s}: "
        )),
        "{}",
        r.stderr
    );
    let r = run_in(
        tmp.path(),
        &[
            "lineage", &spec, &node_a, "--format", "json", "--store", &named_s,
        ],
    );
    assert_eq!(r.code, 2);
    assert!(
        r.stdout.contains(
            r#""command":"lineage","status":"malformed_input","summary":{},"items":[],"diagnostics":[{"kind":"parse","file":null,"line":null,"severity":"error","message":"failed to open store at "#
        ),
        "{}",
        r.stdout
    );
    assert!(!r.stdout.contains("\"invariants\""), "{}", r.stdout);

    // The default store: the graph query still answers, with an advisory and
    // an empty link listing.
    let r = run_in(&target, &["lineage", &spec, &node_a]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stderr
            .contains("raki lineage: failed to open store at .hueraki/store: "),
        "{}",
        r.stderr
    );
    assert!(r.stdout.contains(&format!("node={node_a} ")));
    assert!(r.stdout.contains("upstream=") && r.stdout.contains("edge="));
    assert!(!r.stdout.contains("invariant=") && !r.stdout.contains("span="));

    let r = run_in(&target, &["lineage", &spec, &node_a, "--format", "json"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stderr.contains("failed to open store at .hueraki/store"),
        "{}",
        r.stderr
    );
    assert!(r.stdout.contains(r#""status":"ok""#));
    assert!(r.stdout.contains("\"invariants\":[]") && r.stdout.contains("\"spans\":[]"));
    assert!(r.stdout.contains("\"items\":[{\"from\":"), "{}", r.stdout);
    assert!(
        r.stdout
            .contains(r#""diagnostics":[{"kind":"note","file":null,"line":null,"severity":"info","message":"failed to open store at .hueraki/store: "#)
            && r.stdout.contains(r#" (claim links not listed)"}]"#),
        "{}",
        r.stdout
    );

    // A non-claim node never opens the store, so a damaged one is not reported.
    let r = run_in(&target, &["lineage", &spec, "owner:alice@example.com"]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stderr, "");
}
