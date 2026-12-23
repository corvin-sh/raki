//! Real ordinary RAL receipts, isolated before each preservation attack.
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ral");
        let fixture = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("all.ral.check-")
            })
            .expect("real all.ral receipt");
        let destination = std::env::temp_dir().join(format!(
            "raki-ral-preservation-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&destination).unwrap();
        let ws = Self(destination);
        let receipt = ws.receipt();
        copy_tree(&fixture, &receipt);
        std::fs::write(
            ws.file("program.ral"),
            std::fs::read(receipt.join("source.ral")).unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(ws.file("spec")).unwrap();
        std::fs::create_dir_all(ws.file("docs")).unwrap();
        std::fs::write(ws.file("docs/policy.md"), "policy\n").unwrap();
        std::fs::write(
            ws.file("spec/s.reqspec"),
            "module accounts\nperson sam {\n  email = \"sam@example.com\"\n}\npriority P0 = 0\nsource note = markdown(\"docs/policy.md\") lines 1..1\nterm Inventory owner sam \"Inventory\"\n  attr stock : Integer\npolicy link\n  owner sam\n  priority P0\n  status proposed\n  source note\n{\n  forall i : accounts.Inventory\n  must i.stock >= 0\n}\n",
        )
        .unwrap();
        let add = ws.run(&[
            "invariant",
            "add",
            "--id",
            "INV-1",
            "--claim",
            "claim_link",
            "--title",
            "Preservation",
            "--spec",
            "spec/s.reqspec",
        ]);
        assert_eq!(add.0, 0, "{add:?}");
        ws
    }

    fn file(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }

    fn receipt(&self) -> PathBuf {
        self.file("receipts/program.ral.check-1-0000000000000000001")
    }

    fn proof(&self, file: &str) -> PathBuf {
        let run = std::fs::read_dir(self.receipt().join("proofs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("run-")
            })
            .unwrap();
        run.join(file)
    }

    fn replace_label(&self, number: &str, old: &str, replacement: &str) {
        let path = self.proof(&format!("{number}.smt2"));
        let original = std::fs::read_to_string(&path).unwrap();
        assert!(
            original.lines().next().unwrap().ends_with(old),
            "{original}"
        );
        std::fs::write(&path, original.replacen(old, replacement, 1)).unwrap();
    }

    fn change_kind(&self, number: &str, domains: &str, stdout: &str) {
        std::fs::write(
            self.receipt().join("proofs/obligations.json"),
            format!("{{\"count\":20,\"domains\":{domains},\"schema\":\"ral.obligations.v1\"}}"),
        )
        .unwrap();
        std::fs::write(self.proof(&format!("{number}.stdout")), stdout).unwrap();
    }

    fn attach(&self, path: &str) -> (i32, String, String) {
        self.run(&[
            "lineage",
            "attach",
            "--invariant",
            "INV-1",
            "--file",
            "program.ral",
            "--obligation",
            path,
            "--ral-receipts",
            "receipts",
            "--by",
            "sam@example.com",
        ])
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_raki"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    fn assert_refused(&self, path: &str, diagnostic: &str) {
        let result = self.attach(path);
        assert_eq!(result.0, 1, "{result:?}");
        assert!(result.2.contains(diagnostic), "{result:?}");
        assert!(
            !self.file(".hueraki/store/store.txt").exists()
                || !std::fs::read_to_string(self.file(".hueraki/store/store.txt"))
                    .unwrap()
                    .contains("status: implemented")
        );
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn real_receipt_links_both_ordinary_and_keyed_transitions() {
    for path in [
        "Inventory.invariant.conservation",
        "Inventory.close.require.open2",
        "Inventory.close.ensure.closed",
    ] {
        let ws = Workspace::new();
        let result = ws.attach(path);
        assert_eq!(result.0, 0, "{path}: {result:?}");
    }
}

#[test]
fn preserving_label_needs_every_owner_once_even_with_valid_saved_stdout() {
    for (replacement, reason) in [
        (
            "Inventory.close output status range",
            "no preservation query",
        ),
        (
            "Inventory.reserve preserves conservation",
            "duplicate preservation query",
        ),
        (
            "Inventory.ghost preserves conservation",
            "unexpected preservation owner",
        ),
        (
            "Inventory.close.extra preserves conservation",
            "unexpected preservation owner",
        ),
    ] {
        let ws = Workspace::new();
        ws.replace_label(
            "00019",
            "Inventory.close preserves conservation",
            replacement,
        );
        ws.assert_refused("Inventory.invariant.conservation", reason);
    }
}

#[test]
fn sat_domain_cannot_replace_unsat_preservation_or_postcondition() {
    let ws = Workspace::new();
    ws.change_kind("00019", "[1,6,7,16,19]", "sat\n");
    ws.assert_refused("Inventory.invariant.conservation", "is not unsat");

    let ws = Workspace::new();
    ws.change_kind("00016", "[1,6,7]", "unsat\n");
    ws.assert_refused("Inventory.close.require.open2", "wrong sat kind");

    let ws = Workspace::new();
    ws.change_kind("00020", "[1,6,7,16,20]", "sat\n");
    ws.assert_refused("Inventory.close.ensure.closed", "wrong unsat kind");
}

#[test]
fn declared_transaction_participants_need_their_own_queries() {
    for keyword in ["transaction", "keyed transaction"] {
        let ws = Workspace::new();
        let addition = format!("\n{keyword} transfer(order: Inventory, spare: Inventory)() {{}}\n");
        let source = std::fs::read_to_string(ws.file("program.ral")).unwrap() + &addition;
        std::fs::write(ws.file("program.ral"), &source).unwrap();
        std::fs::write(ws.receipt().join("source.ral"), source).unwrap();
        ws.assert_refused(
            "Inventory.invariant.conservation",
            "transaction transfer preserves order.conservation",
        );
    }
}

#[test]
fn malformed_transition_group_cannot_link_unclaimed_preservation() {
    let ws = Workspace::new();
    let source = std::fs::read_to_string(ws.file("program.ral")).unwrap();
    assert!(source.contains("keyed transition close() {"));
    let changed = source.replacen(
        "keyed transition close() {",
        "keyed transition close(); {",
        1,
    );
    std::fs::write(ws.file("program.ral"), &changed).unwrap();
    std::fs::write(ws.receipt().join("source.ral"), changed).unwrap();
    ws.assert_refused(
        "Inventory.invariant.conservation",
        "unexpected preservation owner",
    );
}
