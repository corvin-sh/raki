//! Issue #324, ADR-0031 section 8: format markers.
//!
//! A reqspec file may start with the line `reqspec 1`; the store carries
//! `format: raki.store.v1`. A file without a marker is format 1. A marker
//! with an unknown version is an error of raki: exit 2, status
//! `malformed_input`, and nothing is written.
//!
//! The tests of the two claims are named `claim_absent_format_marker_means_v1_*`
//! and `claim_unknown_format_marker_is_an_error_*`.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "support/envelope.rs"]
mod envelope;

const SPEC: &str = "\
module shop

person alice {
  email = \"alice@example.com\"
  display_name = \"Alice\"
  team = \"product\"
}

priority P0 = 0

source note = markdown(\"docs/shop.md\") lines 1..2

policy cta_is_red
  owner alice
  priority P0
  source note
{
  forall b : shop.Button
  must b.color == \"red\"
}
";

const CLAIM: &str = "claim_cta_is_red";

/// The lineage node of [`CLAIM`].
const CLAIM_NODE: &str = "claim:claim_cta_is_red";

/// One invariant and one lineage span, as a store without a marker holds
/// them: the records a raki before the marker wrote.
const RECORDS: &str = "\
type: store_meta
port-upstream-root: ../upstream

type: invariant
id: REQ-INV-001
title: the button is red
seam: model
kind: validation
detection: manual
confidence: 3
upstream-ref: claim:claim_cta_is_red
enforcement-mechanism: runtime-check
status: implemented
adversarial-coverage: optional
claim: claim_cta_is_red

type: lineage
invariant-id: REQ-INV-001
file: src/lib.rs
line-start: 1
line-end: 2
attributed-by: alice@example.com
date: 2026-01-01
";

const MARKER: &str = "format: raki.store.v1";

/// A directory under the system temp directory, removed on drop.
struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(slug: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("raki-format-markers-{slug}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create workspace");
        Workspace { root }
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.root.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(&path, text).expect("write file");
        path
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(name)).expect("read file")
    }

    fn run(&self, args: &[&str]) -> Run {
        run_in(&self.root, args)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .current_dir(cwd)
        .env_remove("RAKI_OVERLAY_SPEC")
        .output()
        .expect("spawn raki");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// The run ended as an unknown format marker must: exit 2, one
/// `malformed_input` envelope of `command` whose first diagnostic has the
/// kind `parse`, and a stderr line that says what is unknown.
fn assert_malformed(run: &Run, command: &str, what: &str) {
    assert_eq!(
        run.code, 2,
        "{what}: stdout {} stderr {}",
        run.stdout, run.stderr
    );
    let line = envelope::assert_error_envelope(&run.stdout, command, "malformed_input", "parse");
    assert!(line.contains("unknown format marker"), "{what}: {line}");
    assert!(
        run.stderr.contains("unknown format marker"),
        "{what}: {}",
        run.stderr
    );
}

// ---------------------------------------------------------------------------
// claim_absent_format_marker_means_v1
// ---------------------------------------------------------------------------

/// A reqspec file without a marker, and the same file with `reqspec 1` as
/// its first line, give the same report in every spec command tried here.
#[test]
fn claim_absent_format_marker_means_v1_for_a_reqspec_file() {
    let ws = Workspace::new("spec-absent");
    ws.write("plain.reqspec", SPEC);
    ws.write("marked.reqspec", &format!("reqspec 1\n{SPEC}"));
    for command in [
        &["check"][..],
        &["check", "--format", "json"][..],
        &["conflicts", "--format", "json"][..],
        &["rank", "--format", "json"][..],
        &["lineage", CLAIM_NODE, "--format", "json"][..],
        &["inbox", "alice@example.com", "--format", "json"][..],
    ] {
        let invoke = |spec: &str| {
            let mut args = vec![command[0], spec];
            args.extend_from_slice(&command[1..]);
            ws.run(&args)
        };
        let plain = invoke("plain.reqspec");
        let marked = invoke("marked.reqspec");
        assert_eq!(plain.code, 0, "{command:?}: {}", plain.stderr);
        assert_eq!(marked.code, 0, "{command:?}: {}", marked.stderr);
        assert!(!plain.stdout.is_empty(), "{command:?}");
        // The spec hash is that of the bytes, which differ by the marker
        // line; everything else of the report is the same.
        assert_eq!(
            without_spec_hash(&plain.stdout),
            without_spec_hash(&marked.stdout),
            "{command:?}"
        );
    }

    // The marker may sit in both files of a layered spec.
    ws.write(
        "overlay.reqspec",
        "reqspec 1\nextends \"shop\"\nsource memo = markdown(\"docs/memo.md\") lines 1..2\nintent cta_is_red source memo\n",
    );
    ws.write(
        "overlay-plain.reqspec",
        "extends \"shop\"\nsource memo = markdown(\"docs/memo.md\") lines 1..2\nintent cta_is_red source memo\n",
    );
    let layered_plain = ws.run(&[
        "check",
        "plain.reqspec",
        "--overlay-spec",
        "overlay-plain.reqspec",
    ]);
    assert_eq!(layered_plain.code, 0, "{}", layered_plain.stderr);
    let layered_marked = ws.run(&[
        "check",
        "marked.reqspec",
        "--overlay-spec",
        "overlay.reqspec",
    ]);
    assert_eq!(layered_marked.code, 0, "{}", layered_marked.stderr);
    assert_eq!(layered_marked.stdout, layered_plain.stdout);
}

/// The stdout of a report without the value of its `spec_hash` key.
fn without_spec_hash(stdout: &str) -> String {
    let Some(start) = stdout.find("\"spec_hash\":\"") else {
        return stdout.to_owned();
    };
    let value = start + "\"spec_hash\":\"".len();
    let end = stdout[value..]
        .find('"')
        .map_or(stdout.len(), |e| value + e);
    format!("{}{}", &stdout[..value], &stdout[end..])
}

/// A store without a marker reads as the store with `format: raki.store.v1`
/// does; a write adds the marker once, as the first line, and keeps every
/// record and every key.
#[test]
fn claim_absent_format_marker_means_v1_for_a_store() {
    let ws = Workspace::new("store-absent");
    ws.write("shop.reqspec", SPEC);
    ws.write("plain/store.txt", RECORDS);
    ws.write("marked/store.txt", &format!("{MARKER}\n\n{RECORDS}"));

    let list = |store: &str| {
        let r = ws.run(&["invariant", "list", "--store", store, "--format", "json"]);
        assert_eq!(r.code, 0, "{store}: {}", r.stderr);
        r.stdout
    };
    let items = |stdout: &str| {
        let start = stdout.find("\"items\":").expect("items");
        stdout[start..].to_owned()
    };
    let plain = list("plain");
    let marked = list("marked");
    assert!(
        plain.contains("\"id\":\"REQ-INV-001\",\"status\":\"implemented\",\"lineage\":1"),
        "{plain}"
    );
    assert_eq!(items(&plain), items(&marked));
    // A read writes nothing: the store without a marker is as it was.
    assert_eq!(ws.read("plain/store.txt"), RECORDS);

    let spans = |store: &str| {
        let r = ws.run(&[
            "lineage",
            "--invariant",
            "REQ-INV-001",
            "--store",
            store,
            "--format",
            "json",
        ]);
        assert_eq!(r.code, 0, "{store}: {}", r.stderr);
        items(&r.stdout)
    };
    assert_eq!(spans("plain"), spans("marked"));

    // A write to the store without a marker saves it as format 1 with the
    // marker; the records it had keep their bytes and their keys.
    for store in ["plain", "marked"] {
        let add = ws.run(&[
            "invariant",
            "add",
            "--id",
            "REQ-INV-002",
            "--claim",
            CLAIM,
            "--title",
            "second",
            "--spec",
            "shop.reqspec",
            "--store",
            store,
        ]);
        assert_eq!(add.code, 0, "{store}: {}", add.stderr);
    }
    let saved = ws.read("plain/store.txt");
    assert_eq!(saved, ws.read("marked/store.txt"));
    assert!(saved.starts_with(&format!("{MARKER}\n\n")), "{saved}");
    assert_eq!(saved.lines().filter(|line| *line == MARKER).count(), 1);
    assert_eq!(saved.matches("format:").count(), 1, "{saved}");
    for record in RECORDS.split("\n\n") {
        assert!(saved.contains(record.trim_end()), "{record}: {saved}");
    }
    for key in ["port-upstream-root: ../upstream", "upstream-ref: claim:"] {
        assert!(saved.contains(key), "{key}: {saved}");
    }

    // A store that is not there at all is format 1 as well: the first
    // write creates it with the marker.
    let fresh = ws.run(&[
        "invariant",
        "add",
        "--id",
        "REQ-INV-001",
        "--claim",
        CLAIM,
        "--title",
        "first",
        "--spec",
        "shop.reqspec",
        "--store",
        "fresh",
    ]);
    assert_eq!(fresh.code, 0, "{}", fresh.stderr);
    assert!(ws
        .read("fresh/store.txt")
        .starts_with(&format!("{MARKER}\n\ntype: invariant\n")));
}

// ---------------------------------------------------------------------------
// claim_unknown_format_marker_is_an_error
// ---------------------------------------------------------------------------

/// A reqspec file with a marker of another version is refused by every
/// command that reads the spec: exit 2, `malformed_input`, with the version
/// and line 1 in the diagnostic.
#[test]
fn claim_unknown_format_marker_is_an_error_for_a_reqspec_file() {
    let ws = Workspace::new("spec-unknown");
    ws.write("plain.reqspec", SPEC);
    ws.write("v2.reqspec", &format!("reqspec 2\n{SPEC}"));
    ws.write("fragment.reqspec", "policy cta_is_big\n  owner alice\n  priority P0\n  source note\n{\n  forall b : shop.Button\n  must b.size == \"big\"\n}\n");
    ws.write("store/store.txt", &format!("{MARKER}\n\n{RECORDS}"));

    let spec_commands: [(&str, &[&str]); 9] = [
        ("check", &["check", "v2.reqspec", "--format", "json"]),
        (
            "conflicts",
            &["conflicts", "v2.reqspec", "--format", "json"],
        ),
        ("rank", &["rank", "v2.reqspec", "--format", "json"]),
        ("show", &["show", "v2.reqspec", "--format", "json"]),
        (
            "lineage",
            &["lineage", "v2.reqspec", CLAIM_NODE, "--format", "json"],
        ),
        (
            "inbox",
            &[
                "inbox",
                "v2.reqspec",
                "alice@example.com",
                "--format",
                "json",
            ],
        ),
        (
            "propose",
            &[
                "propose",
                "v2.reqspec",
                "--claims",
                "fragment.reqspec",
                "--format",
                "json",
            ],
        ),
        (
            "check",
            &[
                "check",
                "--coverage",
                "--spec",
                "v2.reqspec",
                "--store",
                "store",
                "--format",
                "json",
            ],
        ),
        // The overlay spec is a reqspec file too.
        (
            "check",
            &[
                "check",
                "plain.reqspec",
                "--overlay-spec",
                "v2.reqspec",
                "--format",
                "json",
            ],
        ),
    ];
    for (command, args) in spec_commands {
        let r = ws.run(args);
        assert_malformed(&r, command, &format!("{args:?}"));
        let line = r.stdout.trim_end();
        assert!(
            line.contains("\"file\":\"v2.reqspec\",\"line\":1,"),
            "{args:?}: {line}"
        );
        assert!(line.contains("unknown version `2`"), "{args:?}: {line}");
        assert!(
            r.stderr.contains("v2.reqspec: line 1: "),
            "{args:?}: {}",
            r.stderr
        );
    }

    // In text mode: exit 2, nothing on stdout, one stderr line of the
    // command.
    let text = ws.run(&["check", "v2.reqspec"]);
    assert_eq!(text.code, 2, "{}", text.stderr);
    assert!(text.stdout.is_empty(), "{}", text.stdout);
    assert!(
        text.stderr
            .starts_with("raki check: v2.reqspec: line 1: unknown format marker `reqspec 2`"),
        "{}",
        text.stderr
    );

    // A write command that reads the spec writes nothing.
    let before = ws.read("store/store.txt");
    let add = ws.run(&[
        "invariant",
        "add",
        "--id",
        "REQ-INV-002",
        "--claim",
        CLAIM,
        "--title",
        "second",
        "--spec",
        "v2.reqspec",
        "--store",
        "store",
    ]);
    assert_eq!(add.code, 2, "{}", add.stderr);
    assert!(add.stderr.contains("unknown version `2`"), "{}", add.stderr);
    assert_eq!(ws.read("store/store.txt"), before);
    assert!(!ws.root.join("store/store.lock").exists());

    // Other versions, and a marker without one, are as unknown as `2`.
    for marker in ["reqspec 1.0", "reqspec v1", "reqspec 01", "reqspec"] {
        ws.write("other.reqspec", &format!("{marker}\n{SPEC}"));
        let r = ws.run(&["check", "other.reqspec", "--format", "json"]);
        assert_malformed(&r, "check", marker);
    }

    // A spec that does not parse for another reason stays a finding
    // (ADR-0031 section 3): exit 1, `parse_error`.
    ws.write("broken.reqspec", "module shop\nnonsense here\n");
    let broken = ws.run(&["check", "broken.reqspec", "--format", "json"]);
    assert_eq!(broken.code, 1, "{}", broken.stderr);
    assert!(
        broken.stdout.contains("\"status\":\"parse_error\""),
        "{}",
        broken.stdout
    );
}

/// A store whose marker names another format or version is refused by the
/// commands that read it and by the ones that write it; the file is left
/// byte-identical.
#[test]
fn claim_unknown_format_marker_is_an_error_for_a_store() {
    let ws = Workspace::new("store-unknown");
    ws.write("shop.reqspec", SPEC);
    ws.write("src/lib.rs", "fn a() {}\nfn b() {}\n");
    for marker in [
        "format: raki.store.v2",
        "format: raki.seams.v1",
        "format: store.v1",
    ] {
        let text = format!("{marker}\n\n{RECORDS}");
        ws.write("store/store.txt", &text);

        let reads: [(&str, &[&str]); 4] = [
            (
                "invariants-list",
                &["invariant", "list", "--store", "store", "--format", "json"],
            ),
            (
                "check",
                &[
                    "check",
                    "--coverage",
                    "--store",
                    "store",
                    "--format",
                    "json",
                ],
            ),
            (
                "check",
                &[
                    "check",
                    "--coverage",
                    "--spec",
                    "shop.reqspec",
                    "--all-claims",
                    "--store",
                    "store",
                    "--format",
                    "json",
                ],
            ),
            (
                "lineage-invariant",
                &[
                    "lineage",
                    "--invariant",
                    "REQ-INV-001",
                    "--store",
                    "store",
                    "--format",
                    "json",
                ],
            ),
        ];
        for (command, args) in reads {
            let r = ws.run(args);
            assert_malformed(&r, command, &format!("{marker}: {args:?}"));
            assert!(r.stdout.contains(marker), "{args:?}: {}", r.stdout);
            assert!(r.stdout.contains(MARKER), "{args:?}: {}", r.stdout);
        }

        let attach = ws.run(&[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/lib.rs",
            "--lines",
            "1-2",
            "--by",
            "alice@example.com",
            "--store",
            "store",
            "--format",
            "json",
        ]);
        assert_malformed(&attach, "lineage-attach", marker);

        let add = ws.run(&[
            "invariant",
            "add",
            "--id",
            "REQ-INV-002",
            "--claim",
            CLAIM,
            "--title",
            "second",
            "--spec",
            "shop.reqspec",
            "--store",
            "store",
        ]);
        assert_eq!(add.code, 2, "{marker}: {}", add.stderr);
        assert!(
            add.stderr.contains("unknown format marker"),
            "{marker}: {}",
            add.stderr
        );

        // Nothing was written and no lock is left behind.
        assert_eq!(ws.read("store/store.txt"), text, "{marker}");
        assert!(!ws.root.join("store/store.lock").exists(), "{marker}");
    }
}
