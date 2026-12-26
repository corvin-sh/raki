//! Integration tests for a closed stdout (issue #97).
//!
//! `raki lineage ... | head -1` used to print a Rust panic (`Broken pipe`):
//! Rust ignores SIGPIPE, so the closed pipe is an EPIPE write error and the
//! std `println!` panics on it. Every stdout write of the binary now goes
//! through one sink that ends the process quietly with exit 141.
//!
//! The tests are deterministic: the read end of the pipe is closed BEFORE
//! the child is spawned (see `closed_pipe_writer`), so the child's first stdout write already fails.
//! There is no race between the child's write and the parent's close.
//!
//! Same precedent + style as `tests/cli_version.rs`: zero external test
//! crates, the compiled `raki` binary via `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RAII temp dir, same shape as the guard in `tests/extract_version.rs`.
struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-it-pipe-{tag}-{pid}-{nanos}-{seq}"));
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

fn utf8(path: &Path) -> &str {
    path.to_str().expect("utf8 path")
}

/// A two-document requirements root: `REQ-FOO-001` (approved) and
/// `REQ-FOO-002` (proposed). Enough for `ingest`, `backlog`
/// and `supersede`.
fn write_requirements_root(root: &Path) {
    for (n, status) in [("001", "approved"), ("002", "proposed")] {
        write_file(
            root,
            &format!("foo/requirements/REQ-FOO-{n}-x.md"),
            &format!(
                "---\nid: REQ-FOO-{n}\ntitle: T\nstatus: {status}\nscope: foo\n\
                 priority: high\nowner: \"@ad\"\naudience: [x]\noutcome: o\n---\n\n\
                 ## Summary\n\n"
            ),
        );
    }
}

/// A code root with one requirement comment for `extract-version`.
fn write_code_root(root: &Path) {
    write_file(
        root,
        "src/lib.rs",
        "/// REQ: must clamp\npub fn f(x: i8) -> i8 { x }\n",
    );
}

/// Run `raki <args>` with stdout open and return its stdout. `codes` are the
/// exit codes the command may end with.
fn stdout_open(args: &[&str], codes: &[i32]) -> String {
    let output = raki_env::command()
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn raki");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let code = output.status.code().expect("exit code");
    assert!(
        codes.contains(&code),
        "raki {args:?}: exit {code}, expected one of {codes:?}, stderr: {stderr:?}"
    );
    String::from_utf8(output.stdout).expect("stdout utf8")
}

/// Check one `print!` call site. With stdout open the command must write a
/// report, which proves that the closed-stdout run below reaches the same
/// `print!` and not an earlier error exit. With stdout closed it must end
/// with 141 and no panic. Stderr is not required to be empty here: some of
/// these commands write progress lines to stderr before they print.
fn assert_print_site_141(args: &[&str], open_codes: &[i32]) {
    let stdout = stdout_open(args, open_codes);
    assert!(
        !stdout.is_empty(),
        "raki {args:?}: no stdout with stdout open, the test would not reach print!"
    );
    let run = run_closed_stdout(args);
    assert_eq!(
        run.code,
        Some(141),
        "raki {args:?}: expected exit 141, stderr: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("panicked"),
        "raki {args:?}: panic on stderr: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("Broken pipe"),
        "raki {args:?}: broken-pipe message on stderr: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("cannot write to stdout"),
        "raki {args:?}: a closed pipe must not be reported: {:?}",
        run.stderr
    );
}

struct Run {
    code: Option<i32>,
    stderr: String,
}

fn checkout_reqspec() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/examples/checkout.reqspec")
        .to_str()
        .expect("utf8 path")
        .to_owned()
}

/// The write end of a pipe whose read end is already closed.
///
/// `std::io::pipe` is newer than the workspace MSRV, so the pipe comes from a
/// helper child: its stdin is a pipe, the parent keeps the write end, and the
/// only read end lives in the helper. `raki --version` never reads stdin; once
/// `wait` has returned the helper is gone and with it the read end.
fn closed_pipe_writer() -> Stdio {
    let mut helper = raki_env::command()
        .arg("--version")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn helper");
    let writer = helper.stdin.take().expect("helper stdin");
    helper.wait().expect("wait for helper");
    Stdio::from(writer)
}

/// Run `raki <args>` with a stdout pipe whose read end is already closed.
fn run_closed_stdout(args: &[&str]) -> Run {
    let writer = closed_pipe_writer();
    let output = raki_env::command()
        .args(args)
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code(),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

fn assert_quiet_141(args: &[&str]) {
    let run = run_closed_stdout(args);
    assert_eq!(
        run.code,
        Some(141),
        "raki {args:?}: expected exit 141, stderr: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("panicked"),
        "raki {args:?}: panic on stderr: {:?}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("Broken pipe"),
        "raki {args:?}: broken-pipe message on stderr: {:?}",
        run.stderr
    );
    assert_eq!(
        run.stderr, "",
        "raki {args:?}: stderr must stay empty on a closed stdout"
    );
}

#[test]
fn version_exits_141_on_closed_stdout() {
    assert_quiet_141(&["--version"]);
    assert_quiet_141(&["-V"]);
}

#[test]
fn lineage_query_exits_141_on_closed_stdout() {
    let spec = checkout_reqspec();
    assert_quiet_141(&["lineage", &spec, "claim:claim_checkout_red_center_cta"]);
}

/// The JSON envelope is written with one `println!` after the query ran; the
/// same sink covers it.
#[test]
fn lineage_json_exits_141_on_closed_stdout() {
    let spec = checkout_reqspec();
    assert_quiet_141(&[
        "lineage",
        &spec,
        "claim:claim_checkout_red_center_cta",
        "--format",
        "json",
    ]);
}

/// Multi-line output: the help text. The first line already fails, the rest
/// is never written.
#[test]
fn help_exits_141_on_closed_stdout() {
    assert_quiet_141(&[]);
}

/// A command that exits 1 with stdout open (the example spec is Unsat) still
/// ends with 141 when stdout is closed: the write fails before the verdict
/// exit code is reached.
#[test]
fn conflicts_exits_141_on_closed_stdout() {
    let spec = checkout_reqspec();
    assert_quiet_141(&["conflicts", &spec]);
}

/// With stdout open nothing changes: same bytes, exit 0, empty stderr.
#[test]
fn open_stdout_is_unchanged() {
    let output = raki_env::command()
        .arg("--version")
        .output()
        .expect("spawn raki");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    assert!(stdout.starts_with("raki "), "stdout: {stdout:?}");
    assert!(stdout.ends_with('\n'), "stdout: {stdout:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

/// A stdout write error that is NOT a broken pipe is not swallowed: it is
/// reported on stderr and the exit code is non-zero (and not 141).
/// `/dev/full` fails every write with ENOSPC; it exists on Linux only.
#[cfg(target_os = "linux")]
#[test]
fn other_stdout_error_is_reported() {
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .expect("open /dev/full");
    let output = raki_env::command()
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(full)
        .stderr(Stdio::piped())
        .output()
        .expect("spawn raki");
    let stderr = String::from_utf8(output.stderr).expect("stderr utf8");
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr:?}");
    assert!(
        stderr.starts_with("raki: cannot write to stdout: "),
        "stderr: {stderr:?}"
    );
    assert!(!stderr.contains("panicked"), "stderr: {stderr:?}");
}

// ---------------------------------------------------------------------------
// The `print!` call sites. `print!` has its own shadow macro and is the only
// caller of the flushing branch of `stdout_emit`; the tests above reach only
// `println!`. One test per `print!` call site of the binary.
// ---------------------------------------------------------------------------

/// `raki ingest` (table format) prints its report with `print!`.
#[test]
fn ingest_table_exits_141_on_closed_stdout() {
    let tmp = TempDirGuard::new("ingest");
    write_requirements_root(tmp.path());
    assert_print_site_141(&["ingest", "--root", utf8(tmp.path())], &[0, 1]);
}

/// `raki backlog` (table format) prints its report with `print!`.
#[test]
fn backlog_table_exits_141_on_closed_stdout() {
    let tmp = TempDirGuard::new("backlog");
    write_requirements_root(tmp.path());
    assert_print_site_141(&["backlog", "--root", utf8(tmp.path())], &[0, 1]);
}

/// `raki drift --from A --to B` (table format) prints its report with `print!`.
#[test]
fn diff_table_exits_141_on_closed_stdout() {
    let tmp = TempDirGuard::new("drift-from-to");
    let root = tmp.path().join("root");
    write_requirements_root(&root);
    let snapshot = stdout_open(
        &["ingest", "--root", utf8(&root), "--format", "json"],
        &[0, 1],
    );
    let snapshot_path = tmp.path().join("snapshot.json");
    std::fs::write(&snapshot_path, snapshot).expect("write snapshot");
    let path = utf8(&snapshot_path);
    assert_print_site_141(&["drift", "--from", path, "--to", path], &[0, 1]);
}

/// `raki supersede` prints its plan with `print!`.
#[test]
fn supersede_plan_exits_141_on_closed_stdout() {
    let tmp = TempDirGuard::new("supersede-dry");
    write_requirements_root(tmp.path());
    assert_print_site_141(
        &[
            "supersede",
            "REQ-FOO-001",
            "REQ-FOO-002",
            "--root",
            utf8(tmp.path()),
            "--dry-run",
        ],
        &[0],
    );
}

/// `raki extract-version` prints the spec with `print!`.
#[test]
fn extract_version_exits_141_on_closed_stdout() {
    let tmp = TempDirGuard::new("extract");
    write_code_root(tmp.path());
    assert_print_site_141(&["extract-version", utf8(tmp.path())], &[0]);
}

/// With stdout open the `print!` path writes the same bytes as before: the
/// spec that `extract-version` prints is the spec it writes to an out-path.
#[test]
fn print_site_open_stdout_is_unchanged() {
    let tmp = TempDirGuard::new("extract-open");
    let printed_root = tmp.path().join("a").join("code");
    let written_root = tmp.path().join("b").join("code");
    write_code_root(&printed_root);
    write_code_root(&written_root);
    let printed = stdout_open(&["extract-version", utf8(&printed_root)], &[0]);
    let out_path = tmp.path().join("out.reqspec");
    let silent = stdout_open(
        &["extract-version", utf8(&written_root), utf8(&out_path)],
        &[0],
    );
    assert_eq!(silent, "", "with an out-path nothing goes to stdout");
    let written = std::fs::read_to_string(&out_path).expect("read out-path");
    assert!(!printed.is_empty());
    // The spec names its code root; apart from that the two are the same.
    assert_eq!(
        printed,
        written.replace(utf8(&written_root), utf8(&printed_root))
    );
}

// ---------------------------------------------------------------------------
// A closed stdout must not lose file changes: a command that changes files
// makes the changes before it prints its report (docs/reference/cli.md,
// "Closed stdout").
// ---------------------------------------------------------------------------

fn sidecar_files(code_root: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(code_root.join(".hueraki").join("sources")) {
        Ok(read) => read
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|ext| ext == "txt"))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// `extract-version` saves the `.hueraki/sources/` sidecar before it prints.
#[test]
fn extract_version_saves_sidecar_on_closed_stdout() {
    let tmp = TempDirGuard::new("extract-sidecar");
    write_code_root(tmp.path());
    let run = run_closed_stdout(&["extract-version", utf8(tmp.path())]);
    assert_eq!(run.code, Some(141), "stderr: {:?}", run.stderr);
    assert_eq!(
        sidecar_files(tmp.path()).len(),
        1,
        "the sidecar must be saved although stdout was closed"
    );
}

/// `supersede` rewrites the documents before it prints the plan.
#[test]
fn supersede_applies_edits_on_closed_stdout() {
    let tmp = TempDirGuard::new("supersede-apply");
    write_requirements_root(tmp.path());
    let run = run_closed_stdout(&[
        "supersede",
        "REQ-FOO-001",
        "REQ-FOO-002",
        "--root",
        utf8(tmp.path()),
    ]);
    assert_eq!(run.code, Some(141), "stderr: {:?}", run.stderr);
    assert_eq!(run.stderr, "");
    let old = std::fs::read_to_string(tmp.path().join("foo/requirements/REQ-FOO-001-x.md"))
        .expect("read old doc");
    assert!(old.contains("status: superseded"), "old doc: {old}");
    assert!(old.contains("superseded_by: REQ-FOO-002"), "old doc: {old}");
}

/// A dry run still writes nothing, with stdout open or closed.
#[test]
fn supersede_dry_run_writes_nothing_on_closed_stdout() {
    let tmp = TempDirGuard::new("supersede-dry-closed");
    write_requirements_root(tmp.path());
    let old_path = tmp.path().join("foo/requirements/REQ-FOO-001-x.md");
    let before = std::fs::read_to_string(&old_path).expect("read old doc");
    let run = run_closed_stdout(&[
        "supersede",
        "REQ-FOO-001",
        "REQ-FOO-002",
        "--root",
        utf8(tmp.path()),
        "--dry-run",
    ]);
    assert_eq!(run.code, Some(141), "stderr: {:?}", run.stderr);
    let after = std::fs::read_to_string(&old_path).expect("read old doc");
    assert_eq!(before, after);
}

/// `ingest --emit-reqspec` writes the projection file before it prints.
#[test]
fn ingest_emit_reqspec_writes_file_on_closed_stdout() {
    let tmp = TempDirGuard::new("ingest-emit");
    let root = tmp.path().join("root");
    write_requirements_root(&root);
    let out_path = tmp.path().join("projection.reqspec");
    let run = run_closed_stdout(&[
        "ingest",
        "--root",
        utf8(&root),
        "--emit-reqspec",
        utf8(&out_path),
    ]);
    assert_eq!(run.code, Some(141), "stderr: {:?}", run.stderr);
    let projection = std::fs::read_to_string(&out_path).expect("projection file written");
    assert!(!projection.is_empty());
}

/// Runs `ingest --emit-reqspec` on a path whose parent directory is missing,
/// so the write of the projection file fails. Returns the exit code, stdout,
/// stderr and the path that could not be written.
fn ingest_emit_reqspec_into_missing_dir(
    tag: &str,
    extra: &[&str],
) -> (Option<i32>, String, String, String) {
    let tmp = TempDirGuard::new(tag);
    let root = tmp.path().join("root");
    write_requirements_root(&root);
    let missing = tmp.path().join("no-such-dir").join("projection.reqspec");
    let mut args = vec![
        "ingest",
        "--root",
        utf8(&root),
        "--emit-reqspec",
        utf8(&missing),
    ];
    args.extend_from_slice(extra);
    let output = raki_env::command()
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn raki");
    assert!(!missing.exists(), "the projection file must not exist");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        utf8(&missing).to_string(),
    )
}

/// The one stderr line of a failed `--emit-reqspec` write: the fixed prefix
/// with the path, then the error text of the operating system.
fn assert_emit_reqspec_write_error_line(stderr: &str, path: &str) {
    let prefix = format!("raki ingest: --emit-reqspec write to `{path}` failed: ");
    assert_eq!(stderr.lines().count(), 1, "stderr: {stderr:?}");
    assert!(stderr.ends_with('\n'), "stderr: {stderr:?}");
    let message = stderr
        .strip_prefix(prefix.as_str())
        .unwrap_or_else(|| panic!("stderr does not start with {prefix:?}: {stderr:?}"));
    assert!(!message.trim().is_empty(), "stderr: {stderr:?}");
}

/// When the file write fails in text mode, no report is printed: stdout is
/// empty, stderr has the one error line and the command ends with 2.
#[test]
fn ingest_emit_reqspec_write_failure_prints_error_only_text() {
    let (code, stdout, stderr, path) =
        ingest_emit_reqspec_into_missing_dir("ingest-emit-fail", &[]);
    assert_eq!(code, Some(2), "stderr: {stderr:?}");
    assert_eq!(stdout, "", "no report on stdout");
    assert_emit_reqspec_write_error_line(&stderr, &path);
}

/// When the file write fails under `--format json`, no report object is
/// printed: stdout is the one-line `io_error` envelope, stderr has the one
/// error line and the command ends with 2.
#[test]
fn ingest_emit_reqspec_write_failure_prints_error_only_json() {
    let (code, stdout, stderr, path) =
        ingest_emit_reqspec_into_missing_dir("ingest-emit-fail-json", &["--format", "json"]);
    assert_eq!(code, Some(2), "stderr: {stderr:?}");
    assert_emit_reqspec_write_error_line(&stderr, &path);
    assert_eq!(stdout.lines().count(), 1, "stdout: {stdout:?}");
    assert!(stdout.ends_with('\n'), "stdout: {stdout:?}");
    assert!(
        stdout.starts_with("{\"schema\":\"raki.spec-report.v1\""),
        "stdout: {stdout:?}"
    );
    for part in [
        "\"status\":\"io_error\"",
        "\"summary\":{}",
        "\"items\":[]",
        "\"kind\":\"io\"",
        "--emit-reqspec write to",
    ] {
        assert!(stdout.contains(part), "missing {part}: {stdout:?}");
    }
    for part in ["\"fatal\"", "\"discovery\""] {
        assert!(!stdout.contains(part), "report key {part}: {stdout:?}");
    }
}

/// When `supersede` cannot write its documents, the plan is still printed
/// and the error still ends the command with 2, as before the reordering.
#[test]
fn supersede_write_failure_still_prints_plan() {
    let tmp = TempDirGuard::new("supersede-fail");
    write_requirements_root(tmp.path());
    let args = [
        "supersede",
        "REQ-FOO-001",
        "REQ-FOO-002",
        "--root",
        utf8(tmp.path()),
    ];
    let old_path = tmp.path().join("foo/requirements/REQ-FOO-001-x.md");
    let new_path = tmp.path().join("foo/requirements/REQ-FOO-002-x.md");
    let old_before = std::fs::read_to_string(&old_path).expect("read old doc");
    let new_before = std::fs::read_to_string(&new_path).expect("read new doc");
    // `supersede` writes each document to a `.raki-supersede.tmp` sibling
    // first. A directory at that path makes the write fail, for any user.
    let blocker = old_path.with_extension("raki-supersede.tmp");
    std::fs::create_dir(&blocker).expect("create blocker dir");
    let output = raki_env::command()
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn raki");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr:?}");
    assert!(
        stderr.contains("raki supersede: IO failure writing temp"),
        "stderr: {stderr:?}"
    );
    // Nothing was rewritten.
    assert_eq!(
        std::fs::read_to_string(&old_path).expect("read old doc"),
        old_before
    );
    assert_eq!(
        std::fs::read_to_string(&new_path).expect("read new doc"),
        new_before
    );
    // The plan on stdout is the plan of a run whose write succeeds.
    let failed_stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    assert!(!failed_stdout.is_empty(), "the plan must be printed");
    std::fs::remove_dir(&blocker).expect("remove blocker dir");
    let plan = stdout_open(&args, &[0]);
    assert_eq!(failed_stdout, plan);
}
