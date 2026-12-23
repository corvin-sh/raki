//! Process tests for the read-only complement of receipt-backed RAL links.
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
const SPEC: &str = "spec.reqspec";
const DIR: &str = "receipts";

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("raki-ral-unlinked-{}-{id}", std::process::id()));
        std::fs::create_dir(&root).expect("isolated workspace");
        let ws = Self(root);
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/import.reqspec"),
            ws.0.join(SPEC),
        )
        .expect("real spec");
        std::fs::create_dir_all(ws.0.join("docs")).expect("source directory");
        std::fs::write(ws.0.join("docs/n.md"), "Source note.\n").expect("spec source");
        ws
    }

    fn receipt(&self, fixture: &str, timestamp: u32) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ral");
        let prefix = format!("{fixture}.ral.check-");
        let source = std::fs::read_dir(root)
            .expect("fixture directory")
            .map(|entry| entry.expect("fixture entry").path())
            .find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
            })
            .expect("real receipt fixture");
        let dest = self
            .0
            .join(DIR)
            .join(format!("{fixture}.ral.check-1-{timestamp:019}"));
        copy_tree(&source, &dest);
        dest
    }

    fn run(&self, args: &[&str]) -> Run {
        let output = Command::new(env!("CARGO_BIN_EXE_raki"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .expect("run raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    fn list(&self, format: &str) -> Run {
        self.run(&[
            "lineage",
            "--ral-receipts",
            DIR,
            "--spec",
            SPEC,
            "--unlinked",
            "--format",
            format,
        ])
    }

    fn store(&self) -> String {
        std::fs::read_to_string(self.0.join(".hueraki/store/store.txt")).expect("existing store")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create destination");
    for entry in std::fs::read_dir(from).expect("read fixture") {
        let entry = entry.expect("fixture item");
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).expect("copy fixture file");
        }
    }
}

#[test]
fn empty_store_lists_only_named_declarations_and_suggests_an_attach() {
    let ws = Workspace::new();
    ws.receipt("all", 1);
    let before = std::fs::read_dir(ws.0.join(DIR)).expect("receipts").count();
    let run = ws.list("text");
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stderr.contains("skipped 0 unaccepted receipt(s)"),
        "{run:?}"
    );
    assert!(
        run.stdout.contains(
            "all.ral line 6: function remaining postcondition nonnegative | unsat | claims=none"
        ),
        "{run:?}"
    );
    assert!(
        run.stdout.contains(
            "all.ral line 15: Inventory.reserve preserves conservation | unsat | claims=none"
        ),
        "{run:?}"
    );
    assert!(
        run.stdout.contains(
            "all.ral line 15: Inventory.close preserves conservation | unsat | claims=none"
        ),
        "{run:?}"
    );
    for path in [
        "remaining.require.positive",
        "Inventory.reserve.require.positive",
        "Inventory.reserve.require.open",
        "Inventory.reserve.require.enough",
    ] {
        assert!(
            run.stdout
                .contains(&format!(": {path} | sat | claims=none")),
            "{run:?}"
        );
    }
    for generated in [
        "precondition domain",
        "guard domain",
        "result range",
        "output stock range",
        "native capacity",
        "invariant domain",
    ] {
        assert!(!run.stdout.contains(generated), "{run:?}");
    }
    assert!(run.stdout.lines().last().unwrap().starts_with(
        "raki lineage attach --invariant ID --file all.ral --obligation remaining.require.positive --ral-receipts receipts --by EMAIL"
    ), "{run:?}");
    assert_eq!(std::fs::read_dir(ws.0.join(DIR)).unwrap().count(), before);
    assert!(
        !ws.0.join(".hueraki").exists(),
        "read-only listing created a store"
    );
}

#[test]
fn partial_links_remove_only_the_named_paths_and_do_not_mutate_store() {
    let ws = Workspace::new();
    ws.receipt("all", 1);
    let add = ws.run(&[
        "invariant",
        "add",
        "--id",
        "INV-1",
        "--claim",
        "claim_link_dies_fast",
        "--title",
        "Existing link",
        "--spec",
        SPEC,
    ]);
    assert_eq!(add.code, 0, "{add:?}");
    for path in [
        "remaining.require.positive",
        "Inventory.invariant.conservation",
    ] {
        let attach = ws.run(&[
            "lineage",
            "attach",
            "--invariant",
            "INV-1",
            "--file",
            "all.ral",
            "--obligation",
            path,
            "--ral-receipts",
            DIR,
            "--by",
            "sam@example.com",
        ]);
        assert_eq!(attach.code, 0, "{attach:?}");
    }
    let before = ws.store();
    let run = ws.list("text");
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        !run.stdout.contains("remaining.require.positive"),
        "{run:?}"
    );
    assert!(!run.stdout.contains("preserves conservation"), "{run:?}");
    assert!(
        run.stdout
            .contains("Inventory.reserve.require.enough | sat | claims=none"),
        "{run:?}"
    );
    assert!(
        run.stdout
            .contains("function remaining postcondition nonnegative | unsat | claims=none"),
        "{run:?}"
    );
    assert_eq!(ws.store(), before, "listing changed the store");
}

#[test]
fn json_is_a_stable_array_and_newest_rejected_receipts_are_counted() {
    let ws = Workspace::new();
    ws.receipt("all", 1);
    ws.receipt("bad", 1);
    let first = ws.list("json");
    let second = ws.list("json");
    assert_eq!(first.code, 0, "{first:?}");
    assert_eq!(first.stdout, second.stdout, "nondeterministic ordering");
    assert_eq!(first.stderr, second.stderr, "nondeterministic diagnostics");
    assert!(
        first.stderr.contains("skipped 1 unaccepted receipt(s)"),
        "{first:?}"
    );
    assert!(
        first.stdout.starts_with("[{\"file\":\"all.ral\","),
        "{first:?}"
    );
    assert!(first.stdout.ends_with("]\n"), "{first:?}");
    assert!(
        first
            .stdout
            .contains("\"label\":\"remaining.require.positive\",\"verdict\":\"sat\""),
        "{first:?}"
    );
    assert!(
        first
            .stdout
            .contains("\"line\":15,\"label\":\"Inventory.reserve preserves conservation\""),
        "{first:?}"
    );
    assert!(!first.stdout.contains("bad.ral"), "{first:?}");
    assert!(!first.stdout.contains("claims=none"), "{first:?}");
    // Newest rejected receipt shadows the previously accepted check.
    let newest = ws.receipt("all", 2);
    std::fs::remove_file(newest.join("proofs/obligations.json")).expect("reject newer receipt");
    let rejected = ws.list("json");
    assert_eq!(rejected.code, 0, "{rejected:?}");
    assert_eq!(rejected.stdout, "[]\n", "{rejected:?}");
    assert!(
        rejected.stderr.contains("skipped 2 unaccepted receipt(s)"),
        "{rejected:?}"
    );
    assert!(
        !ws.0.join(".hueraki").exists(),
        "read-only listing created a store"
    );
}
