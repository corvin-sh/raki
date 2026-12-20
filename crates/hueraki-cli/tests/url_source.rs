//! Process tests for issue #181: `url(...)` sources with selector
//! attributes, and the `hosts` and `signers` declarations.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`).
//! `raki check` accepts a spec that uses the whole new syntax, and reports a
//! malformed selector value like any spec that does not parse: `line M: ...`
//! on stderr, exit 1, status `parse_error`. Parsing is all that happens: the
//! URL and the `signers` path of the specs below name nothing that exists.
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
        let path = std::env::temp_dir().join(format!("raki-url-{tag}-{pid}-{nanos}-{seq}"));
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

const SHA: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const HMAC: &str = "hmac:0a1b2c3d:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A spec whose `url(...)` source is on line 9 and carries `quote_hash`
/// with the given value (quotes included by the caller), the other five
/// attributes, and a claim that cites it; with a `hosts` and a `signers` line.
fn spec(quote_hash: &str) -> String {
    format!(
        "module m
person al {{
  email = \"al@example.com\"
}}
priority P0 = 0
hosts example.com, issues.example.org
signers \"keys/allowed_signers\"
# the url source is on the next line
source ask = url(\"https://example.com/issues/7\") quote_hash {quote_hash} date 2026-12-11 role intent visibility public stated_by alice supersedes \"{HMAC}\"
source bare = url(\"https://issues.example.org/8\") quote_hash \"{HMAC}\"
requirement a
  owner al
  priority P0
  source ask
{{
  subject s.t
  must x.y == 1
}}
"
    )
}

#[test]
fn check_accepts_a_full_url_source_with_hosts_and_signers() {
    let tmp = TempDirGuard::new("ok");
    let ws = tmp.path();
    std::fs::write(ws.join("ok.reqspec"), spec(&format!("\"{SHA}\""))).expect("write spec");

    let r = run_in(ws, &["check", "ok.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stderr, "");
    assert!(
        r.stdout.contains("sources=2") && r.stdout.contains("claims=1"),
        "{}",
        r.stdout
    );

    let r = run_in(ws, &["check", "ok.reqspec", "--format", "json"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("\"status\":\"ok\""), "{}", r.stdout);

    // The `signers` path names no file and nothing was created for it:
    // the declaration is parsed, not read.
    assert!(!ws.join("keys").exists());
}

#[test]
fn check_reports_a_malformed_quote_hash_on_the_line_of_the_source() {
    let tmp = TempDirGuard::new("bad");
    let ws = tmp.path();
    // 63 hex digits instead of 64.
    let bad = format!("\"{}\"", &SHA[..SHA.len() - 1]);
    std::fs::write(ws.join("bad.reqspec"), spec(&bad)).expect("write spec");

    let diagnostic = format!(
        "line 9: source `ask`: `quote_hash` must be \"sha256:<64 hex>\", \
         \"hmac:<8 hex>:<64 hex>\" or \"hmac:<64 hex>\" in double quotes with \
         lowercase hex digits, got {bad:?}"
    );
    // The refused source binds no alias, so the claim that cites it adds
    // its own line after this one, as for any source that does not parse.
    let stderr = format!("invalid ReqSpec: bad.reqspec\n{diagnostic}\n");

    let r = run_in(ws, &["check", "bad.reqspec"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(r.stderr.starts_with(&stderr), "{}", r.stderr);
    assert_eq!(r.stdout, "");

    let r = run_in(ws, &["check", "bad.reqspec", "--format", "json"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(r.stderr.starts_with(&stderr), "{}", r.stderr);
    assert!(
        r.stdout.contains("\"status\":\"parse_error\""),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("line 9: source `ask`"), "{}", r.stdout);
}

#[test]
fn check_reports_an_uppercase_or_unquoted_quote_hash_and_a_bad_supersedes() {
    let tmp = TempDirGuard::new("more");
    let ws = tmp.path();
    for bad in [
        format!("\"{}\"", SHA.to_uppercase()),
        SHA.to_owned(),
        "\"md5:00\"".to_owned(),
    ] {
        std::fs::write(ws.join("bad.reqspec"), spec(&bad)).expect("write spec");
        let r = run_in(ws, &["check", "bad.reqspec"]);
        assert_eq!(r.code, 1, "{bad}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stderr
                .contains("line 9: source `ask`: `quote_hash` must be"),
            "{bad}: {}",
            r.stderr
        );
    }

    // `supersedes` has the grammar of `quote_hash`.
    let text = spec(&format!("\"{SHA}\"")).replace(HMAC, "hmac:zz");
    std::fs::write(ws.join("bad.reqspec"), text).expect("write spec");
    let r = run_in(ws, &["check", "bad.reqspec"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr
            .contains("line 9: source `ask`: `supersedes` must be"),
        "{}",
        r.stderr
    );
}
