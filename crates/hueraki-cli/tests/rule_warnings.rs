//! Process tests for the rule warnings: a body line that parses but does not
//! say what it seems to say (`docs/reqspec.md` section "Rule warnings").
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`).
//! No external test crates.

#![forbid(unsafe_code)]

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-rule-warnings-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).expect("write file");
    }

    fn raki(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .current_dir(&self.0)
            .env_remove("RAKI_OVERLAY_SPEC")
            .output()
            .expect("run raki")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const HEAD: &str = r#"module shop

person omar {
  email = "omar@example.com"
}

priority P1 = 1

source note = markdown("note.md") lines 1..2
"#;

/// A claim of nine lines or more; its body starts at its sixth line.
fn claim(name: &str, body: &str) -> String {
    format!("\nrequirement {name}\n  owner omar\n  priority P1\n  source note\n{{\n{body}\n}}\n")
}

const WHERE_A: &str = "  subject shop.cart\n  where cart.mode == fast\n  must cart.limit == 1";
const WHERE_B: &str = "  subject shop.cart\n  where cart.mode == slow\n  must cart.limit == 2";
const MUST_NOT: &str = "  subject shop.cart\n  must not cart.open == true";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `raki check` names both traps with claim, line and the right form, on
/// stderr in both formats and in `diagnostics`, and still exits 0.
#[test]
fn claim_rule_line_traps_are_warned_by_check_without_changing_the_exit_code() {
    let dir = TempDir::new();
    dir.write(
        "shop.reqspec",
        &format!("{HEAD}{}{}", claim("fast", WHERE_A), claim("ban", MUST_NOT)),
    );
    for format in ["text", "json"] {
        let out = dir.raki(&["check", "shop.reqspec", "--format", format]);
        let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
        for part in [
            "raki: advisory — shop.reqspec: line 17: rule warning: claim=claim_fast kind=where_without_forall: ",
            "write `forall x : <Term>` in place of the `subject` line",
            "raki: advisory — shop.reqspec: line 27: rule warning: claim=claim_ban kind=not_in_name: ",
            "write `must_not cart.open == true`",
        ] {
            assert_eq!(stderr.matches(part).count(), 1, "{part}: {stderr}");
        }
        if format == "json" {
            for line in ["17", "27"] {
                let start = format!(
                    "{{\"kind\":\"parse\",\"file\":null,\"line\":{line},\"severity\":\"warning\",\
                     \"message\":\"line {line}: rule warning: claim="
                );
                assert_eq!(stdout.matches(&start).count(), 1, "{stdout}");
            }
            assert!(stdout.contains("\"status\":\"ok\""), "{stdout}");
        } else {
            assert!(!stdout.contains("rule warning"), "{stdout}");
        }
    }
}

/// `raki propose` warns about the claims file with its own lines, and the
/// status, the exit code and the solver result stay what the rules give:
/// two `where` lines under `subject` still clash, and `must not` still
/// clashes with nothing.
#[test]
fn claim_rule_line_traps_are_warned_by_propose_and_solved_as_before() {
    let dir = TempDir::new();
    let open = claim("open", "  subject shop.cart\n  must cart.open == true");
    dir.write(
        "shop.reqspec",
        &format!("{HEAD}{}{open}", claim("fast", WHERE_A)),
    );
    for (body, line, kind, exit) in [
        (WHERE_B, 8, "where_without_forall", 1),
        (MUST_NOT, 8, "not_in_name", 0),
    ] {
        dir.write("new.frag", &claim("new", body));
        let out = dir.raki(&[
            "propose",
            "shop.reqspec",
            "--claims",
            "new.frag",
            "--format",
            "json",
        ]);
        let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
        assert_eq!(out.status.code(), Some(exit), "{stdout}{stderr}");
        let warning = format!("line {line}: rule warning: claim=claim_new kind={kind}: ");
        assert!(
            stderr.contains(&format!("raki: advisory — new.frag: {warning}")),
            "{stderr}"
        );
        assert_eq!(stdout.matches(&warning).count(), 1, "{stdout}");
        // The warning of the spec itself is not one of the claims file.
        assert!(!stdout.contains("claim=claim_fast kind"), "{stdout}");
    }
    // The forms the warnings advise do what the writer meant.
    let guarded = |mode: &str, limit: u8| {
        format!("  forall c : shop.Cart\n  where c.mode == {mode}\n  must c.limit == {limit}")
    };
    dir.write(
        "shop.reqspec",
        &format!("{HEAD}{}{open}", claim("fast", &guarded("fast", 1))),
    );
    for (body, exit) in [
        (guarded("slow", 2), 0),
        (
            "  subject shop.cart\n  must_not cart.open == true".to_owned(),
            1,
        ),
    ] {
        dir.write("new.frag", &claim("new", &body));
        let out = dir.raki(&["propose", "shop.reqspec", "--claims", "new.frag"]);
        assert_eq!(out.status.code(), Some(exit), "{}", text(&out.stdout));
        assert!(!text(&out.stderr).contains("rule warning"));
    }
}

/// An MCP caller of `check` gets the warning in the envelope.
#[test]
fn claim_rule_line_traps_are_warned_through_mcp_check() {
    let dir = TempDir::new();
    dir.write("shop.reqspec", &format!("{HEAD}{}", claim("ban", MUST_NOT)));
    let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
        .arg("mcp")
        .current_dir(&dir.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("run raki mcp");
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"check","arguments":{"spec":"shop.reqspec"}}}"#;
    writeln!(child.stdin.take().expect("stdin"), "{call}").expect("write call");
    let out = child.wait_with_output().expect("raki mcp ends");
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("rule warning: claim=claim_ban kind=not_in_name"),
        "{stdout}"
    );
    assert!(stdout.contains("\"isError\":false"), "{stdout}");
}
