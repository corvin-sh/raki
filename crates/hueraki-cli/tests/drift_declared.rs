//! Process tests of current `raki drift` and `raki drift --from A --to B` behaviour
//! that the declared claims of ADR-0006 and ADR-0013 state and no other test
//! showed (self-reversal step 6, batch 5, issue #237). No product code was
//! changed for them: each test pins what the binary already does.
//!
//! * `raki drift` skips the comparison with the recorded port root when the
//!   store cannot be read;
//! * the source root of `drift --from A --to B` is the nearest ancestor of the
//!   current spec that holds `.hueraki/`, whatever the previous spec is;
//! * an absolute source path under the source root is read;
//! * `--require-pinned` refuses before any pinned file is read, and counts
//!   markdown sources only.
//!
//! Same style as `tests/gate_vacuity.rs`: zero external test crates, RAII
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
            std::env::temp_dir().join(format!("raki-drift-declared-{tag}-{pid}-{nanos}-{seq}"));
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

fn s(path: &Path) -> String {
    path.to_str().expect("utf8 path").to_owned()
}

// ---------------------------------------------------------------------------
// ADR-0006 §4: `raki drift` and a store that cannot be read
// ---------------------------------------------------------------------------

/// With a recorded port root, another `--upstream` is refused with exit 2.
/// Once the store cannot be read (its text is no store, or the file is not
/// readable) there is nothing to compare: the same call is a normal run.
#[test]
fn drift_skips_the_root_check_when_the_store_cannot_be_read() {
    let tmp = TempDirGuard::new("unreadable-store");
    let ws = tmp.path().join("ws");
    let source = "pub fn guard() -> bool {\n    true\n}\n";
    write_file(&ws, "src/lib.rs", source);
    write_file(tmp.path(), "other/src/lib.rs", source);
    let r = run_in(&ws, &["port", "--upstream", ".", "--target", "."]);
    assert_eq!(r.code, 0, "port: {}", r.stderr);
    let store_txt = ws.join(".hueraki/store/store.txt");
    let recorded = std::fs::read_to_string(&store_txt).expect("store");
    assert_eq!(
        recorded,
        "format: raki.store.v1\n\ntype: store_meta\nport-upstream-root: .\n"
    );

    let other = ["drift", "--upstream", "../other", "--target", "."];
    let refused = run_in(&ws, &other);
    assert_eq!(refused.code, 2, "{}", refused.stderr);
    assert_eq!(refused.stdout, "");
    assert!(
        refused
            .stderr
            .contains("is not the directory the last `raki port` scanned"),
        "{}",
        refused.stderr
    );

    // The run without any store: what "not refused" looks like.
    std::fs::remove_file(&store_txt).expect("remove store");
    let normal = run_in(&ws, &other);
    assert_eq!(normal.code, 0, "{}", normal.stderr);
    assert_eq!(normal.stdout, "drift: 0 row(s) with status != matched\n");

    // A store file that does not parse.
    std::fs::write(
        &store_txt,
        format!("{recorded}\ntype: nonsense\nnot a field line\n"),
    )
    .expect("write store");
    let r = run_in(&ws, &other);
    assert_eq!(r.code, 0, "malformed store: {}", r.stderr);
    assert_eq!(r.stdout, normal.stdout);
    assert!(!r.stderr.contains("port-upstream-root"), "{}", r.stderr);

    // A store file that cannot be opened.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&store_txt, &recorded).expect("write store");
        assert_eq!(run_in(&ws, &other).code, 2, "readable again: refused");
        std::fs::set_permissions(&store_txt, std::fs::Permissions::from_mode(0o000))
            .expect("chmod");
        // A privileged user reads the file anyway; the case cannot be made.
        if std::fs::read(&store_txt).is_err() {
            let r = run_in(&ws, &other);
            assert_eq!(r.code, 0, "unreadable store: {}", r.stderr);
            assert_eq!(r.stdout, normal.stdout);
            assert!(!r.stderr.contains("port-upstream-root"), "{}", r.stderr);
        }
        std::fs::set_permissions(&store_txt, std::fs::Permissions::from_mode(0o644))
            .expect("chmod back");
    }
}

// ---------------------------------------------------------------------------
// ADR-0013 §5, §6: `raki drift --from A --to B`
// ---------------------------------------------------------------------------

const POLICY: &str =
    "# Policy\nReceipts are kept for seven years.\nRefunds need a receipt.\nEnd.\n";
const POLICY_EDITED: &str =
    "# Policy\nReceipts are kept for two years.\nRefunds need a receipt.\nEnd.\n";

/// A spec with one claim on the source `pol`, declared by `pol_line`, and
/// `extra` further declarations before the claim.
fn drift_spec(pol_line: &str, extra: &str) -> String {
    format!(
        "module m\n\
person al {{\n  email = \"al@example.com\"\n}}\n\
priority P0 = 0\n\
{pol_line}\n\
{extra}\
requirement keep\n  owner al\n  priority P0\n  source pol\n{{\n  subject s.t\n  must x.y == 1\n}}\n"
    )
}

/// The digest `raki source hash` prints for lines 2..3 of `file`.
fn pin_of(cwd: &Path, file: &str) -> String {
    let r = run_in(cwd, &["source", "hash", file, "--lines", "2..3"]);
    assert_eq!(r.code, 0, "source hash {file}: {}", r.stderr);
    r.stdout.trim_end().to_owned()
}

/// The value of the first `"key":<number>` pair in `json`.
fn json_number_field(json: &str, key: &str) -> u64 {
    let marker = format!("\"{key}\":");
    let start = json
        .find(&marker)
        .unwrap_or_else(|| panic!("no field `{key}` in: {json}"))
        + marker.len();
    let digits: String = json[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("field `{key}` is not a number in: {json}"))
}

/// Two nested trees that both hold `.hueraki/` and `docs/policy.md`: the
/// policy of `outer/inner` is as pinned, the one of `outer` is edited. The
/// spec lies in `outer/inner/specs`. Returns `outer`.
fn nested_trees(tmp: &TempDirGuard) -> PathBuf {
    let outer = tmp.path().join("outer");
    std::fs::create_dir_all(outer.join(".hueraki")).expect("mkdir");
    std::fs::create_dir_all(outer.join("inner/.hueraki")).expect("mkdir");
    write_file(&outer, "docs/policy.md", POLICY_EDITED);
    write_file(&outer, "inner/docs/policy.md", POLICY);
    let pin = pin_of(&outer, "inner/docs/policy.md");
    write_file(
        &outer,
        "inner/specs/s.reqspec",
        &drift_spec(
            &format!("source pol = markdown(\"docs/policy.md\") lines 2..3 hash \"{pin}\""),
            "",
        ),
    );
    outer
}

/// Of two ancestors that hold `.hueraki/` the nearer one is the source root,
/// and it is looked for from the current spec, not from the previous one and
/// not from the working directory. `--source-root` comes before both.
#[test]
fn the_source_root_is_the_nearest_hueraki_ancestor_of_the_current_spec() {
    let tmp = TempDirGuard::new("nearest");
    let outer = nested_trees(&tmp);
    let inner_spec = s(&outer.join("inner/specs/s.reqspec"));
    // A third tree with its own `.hueraki/`, an edited policy and a copy of
    // the spec.
    let third = tmp.path().join("third");
    std::fs::create_dir_all(third.join(".hueraki")).expect("mkdir");
    write_file(&third, "docs/policy.md", POLICY_EDITED);
    std::fs::copy(&inner_spec, third.join("copy.reqspec")).expect("copy spec");
    let third_spec = s(&third.join("copy.reqspec"));

    // Nearest ancestor of the current spec: `outer/inner`, whose policy is
    // as pinned. From every working directory.
    for cwd in [outer.as_path(), &outer.join("inner/specs"), &third] {
        let r = run_in(cwd, &["drift", "--from", &inner_spec, "--to", &inner_spec]);
        assert_eq!(r.code, 0, "from {}: {}", cwd.display(), r.stderr);
        assert_eq!(
            r.stdout,
            "drift_events=0\nsources_verified=1 sources_unpinned=0\n"
        );
        // The previous spec in another tree changes nothing.
        let r = run_in(cwd, &["drift", "--from", &third_spec, "--to", &inner_spec]);
        assert_eq!(r.code, 0, "from {}: {}", cwd.display(), r.stderr);
        // The current spec in the other tree: that tree's policy is read.
        let r = run_in(cwd, &["drift", "--from", &inner_spec, "--to", &third_spec]);
        assert_eq!(r.code, 1, "from {}: {}", cwd.display(), r.stderr);
        assert_eq!(r.stdout.matches("kind=SourceContentChanged").count(), 1);
    }

    // The flag wins over the nearest ancestor: `outer` holds the edited file.
    let r = run_in(
        &outer.join("inner"),
        &[
            "drift",
            "--from",
            &inner_spec,
            "--to",
            &inner_spec,
            "--source-root",
            &s(&outer),
        ],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(r.stdout.starts_with("drift_events=1\n"), "{}", r.stdout);
}

/// An absolute source path is held to the rule of a relative one: under the
/// source root it is read and verified, outside it is not opened (exit 2).
#[test]
fn an_absolute_source_path_under_the_source_root_is_read() {
    let tmp = TempDirGuard::new("absolute");
    let outer = nested_trees(&tmp);
    let inner = outer.join("inner");
    let pin = pin_of(&inner, "docs/policy.md");
    let inside = s(&inner.join("docs/policy.md"));
    write_file(
        &inner,
        "specs/abs.reqspec",
        &drift_spec(
            &format!("source pol = markdown(\"{inside}\") lines 2..3 hash \"{pin}\""),
            "",
        ),
    );
    let snapshot = [
        "drift",
        "--from",
        "specs/abs.reqspec",
        "--to",
        "specs/abs.reqspec",
    ];
    let r = run_in(&inner, &snapshot);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "drift_events=0\nsources_verified=1 sources_unpinned=0\n"
    );
    // It is read: an edit of the cited lines is drift.
    write_file(&inner, "docs/policy.md", POLICY_EDITED);
    assert_eq!(run_in(&inner, &snapshot).code, 1);

    // The same lines in a file outside the root, by its absolute path.
    write_file(tmp.path(), "elsewhere.md", POLICY);
    let outside = s(&tmp.path().join("elsewhere.md"));
    write_file(
        &inner,
        "specs/abs.reqspec",
        &drift_spec(
            &format!("source pol = markdown(\"{outside}\") lines 2..3 hash \"{pin}\""),
            "",
        ),
    );
    let r = run_in(&inner, &snapshot);
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert!(r.stderr.contains("outside the source root"), "{}", r.stderr);
    assert!(!r.stdout.contains("drift_events"), "{}", r.stdout);
}

/// `--require-pinned` refuses a spec with an unpinned markdown source before
/// a pinned file is read: the file of the pinned source is missing, which is
/// exit 2 without the flag and exit 2 with it. `openapi`, `pdf` and `code`
/// sources, whose files do not exist either, are not named in the refusal,
/// not counted as unpinned and not looked for.
#[test]
fn require_pinned_refuses_before_a_pinned_file_is_read_and_counts_markdown_only() {
    let tmp = TempDirGuard::new("require-pinned");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(ws.join(".hueraki")).expect("mkdir");
    write_file(&ws, "docs/policy.md", POLICY);
    let pin = pin_of(&ws, "docs/policy.md");
    let extra = "source note = markdown(\"docs/nowhere.md\") lines 1..2\n\
source api = openapi(\"api.yaml\")\n\
source book = pdf(\"book.pdf\") page 3\n\
source impl = code(\"src/lib.rs\") hash \"abc\"\n";
    write_file(
        &ws,
        "specs/s.reqspec",
        &drift_spec(
            &format!("source pol = markdown(\"docs/policy.md\") lines 2..3 hash \"{pin}\""),
            extra,
        ),
    );
    let json = [
        "drift",
        "--from",
        "specs/s.reqspec",
        "--to",
        "specs/s.reqspec",
        "--format",
        "json",
    ];

    // Without the flag: one verified, one unpinned (the markdown one); the
    // three other kinds are not counted and their missing files are no error.
    let r = run_in(&ws, &json);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(json_number_field(&r.stdout, "sources_verified"), 1);
    assert_eq!(json_number_field(&r.stdout, "sources_unpinned"), 1);
    assert_eq!(r.stderr, "");

    // The pinned file goes away: it cannot be verified, exit 2.
    std::fs::remove_file(ws.join("docs/policy.md")).expect("remove");
    let r = run_in(&ws, &json);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stdout.contains(r#""status":"missing_input""#),
        "{}",
        r.stdout
    );

    // With the flag the run is refused first: the missing file is not found
    // out, because no file is read.
    let mut args = json.to_vec();
    args.push("--require-pinned");
    let r = run_in(&ws, &args);
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains(r#""status":"refused""#), "{}", r.stdout);
    assert_eq!(
        r.stderr,
        "raki drift: --require-pinned: source note (docs/nowhere.md lines 1..2) \
         has no hash clause\n"
    );
    for alias in ["source pol", "source api", "source book", "source impl"] {
        assert!(!r.stderr.contains(alias), "{alias}: {}", r.stderr);
        assert!(!r.stdout.contains(alias), "{alias}: {}", r.stdout);
    }
    assert!(!r.stdout.contains("is missing"), "{}", r.stdout);
}
