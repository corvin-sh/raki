//! Process tests for issue #184 / ADR-0018: the intent state `raki check`
//! prints for every `url(...)` source, the flags `--strict-sources`,
//! `--public` and `--require-intent`, `extends` and `--overlay-spec`.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own. The overlay is named by `--overlay` or by
//! `RAKI_OVERLAY` inside that directory, and `RAKI_OVERLAY` of the caller is
//! removed from every run, so no test reads a real overlay or the tree of
//! this repository. Snapshots are written by `support/overlay.rs` in the
//! files the snap command wrote before it was cut (issue #310).
//!
//! Same style as `tests/overlay_spec.rs`: zero external test crates, RAII temp-dir
//! guard.

#![forbid(unsafe_code)]
#![cfg(unix)]

#[path = "support/overlay.rs"]
mod overlay;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const URL: &str = "https://example.com/issues/7";
const OTHER_URL: &str = "https://example.com/issues/8";
const QUOTE: &str = "The checkout button must stay red.\nIt is the brand colour.\n";
const CHANGED_QUOTE: &str = "The checkout button may be any colour.\n";

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A temp directory with a spec, an overlay directory name and nothing
/// else. Removed on drop.
struct Workspace(PathBuf);

impl Workspace {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-intent-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        Workspace(path)
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn overlay(&self) -> PathBuf {
        self.0.join("overlay")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(path, text).expect("write file");
    }

    /// Run `raki <args>` in the workspace with the given environment.
    fn run_env(&self, args: &[&str], env: &[(&str, &Path)]) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        command
            .current_dir(&self.0)
            .args(args)
            .env_remove("RAKI_OVERLAY")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in env {
            command.env(name, value);
        }
        let output = command.output().expect("run raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_env(args, &[])
    }

    /// `raki check <args> --overlay overlay`.
    fn check(&self, args: &[&str]) -> Run {
        let mut all = vec!["check"];
        all.extend_from_slice(args);
        all.extend_from_slice(&["--overlay", "overlay"]);
        self.run(&all)
    }

    /// Write the overlay `overlay` as the cut snap command did
    /// (issue #310): `add`, `refresh` or `purge`.
    fn snap(&self, args: &[&str]) -> String {
        let mut all = args.to_vec();
        all.extend_from_slice(&["--overlay", "overlay"]);
        overlay::snap(&self.0, &all)
    }

    /// Store `text` as the quote of `url` under `alias` and return the
    /// finished `source` line.
    fn add(&self, url: &str, alias: &str, text: &str, extra: &[&str]) -> String {
        self.write("quote.txt", text);
        let mut args = vec![
            "add",
            "--url",
            url,
            "--quote-file",
            "quote.txt",
            "--alias",
            alias,
        ];
        args.extend_from_slice(extra);
        self.snap(&args).trim_end().to_owned()
    }

    /// Record a re-fetch of `url` with `text`.
    fn refresh(&self, url: &str, text: &str) {
        self.write("refetch.txt", text);
        self.snap(&["refresh", "--url", url, "--quote-file", "refetch.txt"]);
    }

    /// The one file of `overlay/<dir>` whose name ends with `suffix`.
    fn overlay_file(&self, dir: &str, suffix: &str) -> PathBuf {
        let mut found: Vec<PathBuf> = std::fs::read_dir(self.overlay().join(dir))
            .expect("overlay dir")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.to_string_lossy().ends_with(suffix))
            .collect();
        assert_eq!(found.len(), 1, "{dir}/*{suffix}: {found:?}");
        found.remove(0)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every file under `dir`, by relative path, with its bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .expect("under root")
                .display()
                .to_string();
            if path.is_dir() {
                out.insert(format!("{rel}/"), Vec::new());
                walk(root, &path, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The head every test spec shares: module `shop`, the host of the test
/// URLs, one person and one priority.
const HEAD: &str = "module shop
hosts example.com
person al {
  email = \"al@example.com\"
}
priority P0 = 0
";

/// A requirement that cites the source `alias`.
fn claim(name: &str, alias: &str) -> String {
    format!(
        "requirement {name}
  owner al
  priority P0
  source {alias}
{{
  subject checkout.{name}
  must design_ui.color == red
}}
"
    )
}

/// A spec of module `shop` with the given `source` lines and one claim that
/// cites `cite`.
fn spec(source_lines: &[&str], cite: &str) -> String {
    let mut text = HEAD.to_owned();
    for line in source_lines {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&claim("red_cta", cite));
    text
}

fn hash_of(source_line: &str) -> String {
    let rest = source_line
        .split("quote_hash \"")
        .nth(1)
        .expect("a quote_hash");
    rest.split('"').next().expect("closing quote").to_owned()
}

// ---------------------------------------------------------------------------
// The seven states
// ---------------------------------------------------------------------------

#[test]
fn verified_source_is_evidence_and_keeps_exit_0() {
    let ws = Workspace::new("verified");
    let line = ws.add(URL, "ask", QUOTE, &["--role", "intent"]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    let before = files(ws.root());

    let text = ws.check(&["spec.reqspec"]);
    assert_eq!(text.code, 0, "{text:?}");
    assert_eq!(text.stderr, "");
    assert_eq!(
        text.stdout,
        "source ask: current\n\
         intent: sources=1 current=1 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=1 segments=1 claims=1\n"
    );

    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(
        json.stdout.starts_with(
            "{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\"status\":\"ok\","
        ),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.contains(&format!(
            "\"items\":[{{\"alias\":\"ask\",\"url\":\"{URL}\",\"state\":\"current\",\"origin\":\"public\",\"evidence\":true}}]"
        )),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout
            .contains("\"url_sources\":1,\"current\":1,\"flagged\":0,\"lost\":0,"),
        "{}",
        json.stdout
    );
    assert!(!json.stdout.contains("exit_code"), "{}", json.stdout);

    // `check` wrote nothing, in the overlay or beside it.
    assert_eq!(files(ws.root()), before);
}

#[test]
fn link_only_source_has_no_hash_and_is_not_evidence() {
    let ws = Workspace::new("no-hash");
    let line = format!("source link = url(\"{URL}\") visibility public");
    ws.write("spec.reqspec", &spec(&[&line], "link"));
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert!(
        run.stdout.starts_with(
            "source link: unchecked (no quote_hash)\nintent: sources=1 current=0 flagged=0 lost=0\nok: "
        ),
        "{}",
        run.stdout
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert!(
        json.stdout.contains(
            "\"state\":\"unchecked\",\"origin\":\"public\",\"evidence\":false,\"detail\":\"no quote_hash\""
        ),
        "{}",
        json.stdout
    );
}

#[test]
fn unchecked_without_a_snapshot_and_without_the_salt() {
    let ws = Workspace::new("unchecked");
    // A hash with no snapshot in the overlay, and no overlay at all.
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    let none = ws.run(&["check", "spec.reqspec", "--overlay", "no-such-overlay"]);
    assert_eq!(none.code, 0, "{none:?}");
    assert_eq!(none.stderr, "");
    assert!(
        none.stdout
            .starts_with("source ask: unchecked (no snapshot)\nintent: sources=1 current=0 "),
        "{}",
        none.stdout
    );

    // A private hash whose salt is gone is never `edited`.
    let private = Workspace::new("unchecked-salt");
    let line = private.add(URL, "ask", QUOTE, &["--private"]);
    private.write("spec.reqspec", &spec(&[&line], "ask"));
    assert!(private
        .check(&["spec.reqspec"])
        .stdout
        .starts_with("source ask: current\n"));
    let kid = hash_of(&line).split(':').nth(1).expect("kid").to_owned();
    std::fs::remove_dir_all(private.overlay().join("salts")).expect("remove salts");
    let run = private.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout.contains(&format!(
            "\"state\":\"unchecked\",\"origin\":\"public\",\"evidence\":false,\"detail\":\"salt {kid} not present\""
        )),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("\"status\":\"ok\""), "{}", run.stdout);

    // A snapshot whose text file is gone.
    let gone = Workspace::new("unchecked-text");
    let line = gone.add(URL, "ask", QUOTE, &[]);
    gone.write("spec.reqspec", &spec(&[&line], "ask"));
    std::fs::remove_file(gone.overlay_file("snap", ".txt")).expect("remove text");
    let run = gone.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout
            .starts_with("source ask: unchecked (snapshot has no text)\n"),
        "{}",
        run.stdout
    );
}

#[test]
fn changed_snapshot_text_exits_1_with_the_line_on_stdout() {
    let ws = Workspace::new("changed-snapshot");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    std::fs::write(ws.overlay_file("snap", ".txt"), CHANGED_QUOTE).expect("edit snapshot");

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stdout,
        "source ask: edited (snapshot text does not match the hash)\n\
         intent: sources=1 current=0 flagged=1 lost=0\n"
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"drift\""),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout
            .contains("\"state\":\"edited\",\"origin\":\"public\",\"evidence\":false"),
        "{}",
        json.stdout
    );
}

/// `claim_check_flagged_source_fails`: a statement that changed at its
/// source is exit 1, with the state line on stdout and no `ok:` line.
#[test]
fn claim_check_flagged_source_fails_holds_for_drift() {
    let ws = Workspace::new("drift");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));

    // A re-fetch that differs in spacing and line endings only.
    ws.refresh(
        URL,
        "  The checkout   button must stay red.\r\nIt is the brand colour.\r\n\r\n",
    );
    let same = ws.check(&["spec.reqspec"]);
    assert_eq!(same.code, 0, "{same:?}");
    assert!(
        same.stdout.starts_with("source ask: current\n"),
        "{}",
        same.stdout
    );

    ws.refresh(URL, CHANGED_QUOTE);
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stdout,
        "source ask: edited (quote changed at source)\n\
         intent: sources=1 current=0 flagged=1 lost=0\n"
    );
    assert!(!run.stdout.contains("ok:"), "{}", run.stdout);
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"drift\"")
            && json.stdout.contains(
                "\"state\":\"edited\",\"origin\":\"public\",\"evidence\":false,\"detail\":\"quote changed at source\""
            )
            && json.stdout.contains("\"flagged\":1"),
        "{}",
        json.stdout
    );

    // The statement is back: the latest re-fetch decides.
    ws.refresh(URL, QUOTE);
    assert_eq!(ws.check(&["spec.reqspec"]).code, 0);
}

/// `claim_check_flagged_source_fails`: a statement deleted at its source is
/// exit 1 as well.
#[test]
fn claim_check_flagged_source_fails_holds_for_a_deleted_statement() {
    let ws = Workspace::new("deleted");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    ws.snap(&["refresh", "--url", URL, "--deleted"]);

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stdout,
        "source ask: edited (deleted at source)\n\
         intent: sources=1 current=0 flagged=1 lost=1\n"
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"drift\"")
            && json.stdout.contains(
                "\"state\":\"edited\",\"origin\":\"public\",\"evidence\":false,\"detail\":\"deleted at source\""
            ),
        "{}",
        json.stdout
    );
}

#[test]
fn purged_source_is_unchecked_with_exit_0_and_require_intent_makes_it_an_error() {
    let ws = Workspace::new("purged");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    ws.snap(&["purge", &hash_of(&line), "--by", "al@example.com"]);

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert_eq!(
        run.stdout,
        "source ask: unchecked (purged)\n\
         intent: sources=1 current=0 flagged=0 lost=1\n\
         ok: module=shop people=1 sources=1 segments=1 claims=1\n"
    );

    // --require-intent, before and after the path.
    for args in [
        ["spec.reqspec", "--require-intent"],
        ["--require-intent", "spec.reqspec"],
    ] {
        let strict = ws.check(&args);
        assert_eq!(strict.code, 1, "{strict:?}");
        assert_eq!(strict.stderr, "error: intent-lost: ask (purged)\n");
        assert_eq!(
            strict.stdout,
            "source ask: unchecked (purged)\nintent: sources=1 current=0 flagged=0 lost=1\n"
        );
    }
    let json = ws.check(&["spec.reqspec", "--require-intent", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\"")
            && json
                .stdout
                .contains("\"diagnostics\":[{\"kind\":\"source\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"intent-lost: ask (purged)\"}]")
            && json.stdout.contains(
                "\"state\":\"unchecked\",\"origin\":\"public\",\"evidence\":false,\"detail\":\"purged\""
            ),
        "{}",
        json.stdout
    );

    // A deleted statement is an error under the flag too.
    let deleted = Workspace::new("require-deleted");
    let line = deleted.add(URL, "ask", QUOTE, &[]);
    deleted.write("spec.reqspec", &spec(&[&line], "ask"));
    deleted.snap(&["refresh", "--url", URL, "--deleted"]);
    let run = deleted.check(&["spec.reqspec", "--require-intent"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, "error: intent-lost: ask (deleted at source)\n");
}

#[test]
fn superseded_source_names_its_successor_whatever_the_overlay_says() {
    let ws = Workspace::new("superseded");
    let old = ws.add(URL, "old_ask", QUOTE, &[]);
    let new = ws.add(OTHER_URL, "new_ask", CHANGED_QUOTE, &[]);
    let new = format!("{new} supersedes \"{}\"", hash_of(&old));
    ws.write("spec.reqspec", &spec(&[&old, &new], "new_ask"));
    // The old statement is gone at its source: `replaced` still wins.
    ws.snap(&["refresh", "--url", URL, "--deleted"]);

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        run.stdout,
        "source old_ask: replaced by new_ask\n\
         source new_ask: current\n\
         intent: sources=2 current=1 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=2 segments=2 claims=1\n"
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert!(
        json.stdout.contains(
            "\"state\":\"replaced\",\"origin\":\"public\",\"evidence\":false,\"detail\":\"by new_ask\""
        ),
        "{}",
        json.stdout
    );

    // After a purge of the old statement as well.
    ws.snap(&["purge", &hash_of(&old), "--by", "al@example.com"]);
    let run = ws.check(&["spec.reqspec", "--require-intent"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout
            .starts_with("source old_ask: replaced by new_ask\n"),
        "{}",
        run.stdout
    );
}

/// `claim_check_only_verified_is_evidence`: an `unchecked` source (no
/// snapshot, no quote hash, purged) and a `replaced` one are reported, keep exit 0 and count as
/// nothing.
#[test]
fn claim_check_only_verified_is_evidence_holds_for_the_four_other_states() {
    let ws = Workspace::new("evidence");
    let purged = ws.add(URL, "purged_ask", QUOTE, &[]);
    ws.snap(&["purge", &hash_of(&purged), "--by", "al@example.com"]);
    let old = ws.add(OTHER_URL, "old_ask", CHANGED_QUOTE, &[]);
    let unknown = format!(
        "source unknown_ask = url(\"https://example.com/issues/9\") quote_hash \"sha256:{}\" visibility public",
        "ab".repeat(32)
    );
    let link = "source link = url(\"https://example.com/issues/10\")".to_owned();
    // The successor has no snapshot: it supersedes and is itself unchecked.
    let successor = format!(
        "source next_ask = url(\"https://example.com/issues/11\") quote_hash \"sha256:{}\" supersedes \"{}\"",
        "cd".repeat(32),
        hash_of(&old)
    );
    ws.write(
        "spec.reqspec",
        &spec(&[&unknown, &link, &old, &purged, &successor], "link"),
    );

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert_eq!(
        run.stdout,
        "source unknown_ask: unchecked (no snapshot)\n\
         source link: unchecked (no quote_hash)\n\
         source old_ask: replaced by next_ask\n\
         source purged_ask: unchecked (purged)\n\
         source next_ask: unchecked (no snapshot)\n\
         intent: sources=5 current=0 flagged=0 lost=1\n\
         ok: module=shop people=1 sources=5 segments=5 claims=1\n"
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(
        json.stdout.contains("\"current\":0,") && !json.stdout.contains("\"verified\""),
        "{}",
        json.stdout
    );
    assert_eq!(json.stdout.matches("\"evidence\":false").count(), 5);
    assert!(
        !json.stdout.contains("\"evidence\":true"),
        "{}",
        json.stdout
    );
}

#[test]
fn state_lines_follow_the_order_of_the_spec_and_show_stated_by() {
    let ws = Workspace::new("order");
    let zed = ws.add(URL, "zed", QUOTE, &["--stated-by", "al"]);
    let mid = ws.add(
        OTHER_URL,
        "mid",
        CHANGED_QUOTE,
        &["--stated-by", "al@example.com"],
    );
    let abe = format!("source abe = url(\"{URL}\") stated_by @reporter");
    ws.write("spec.reqspec", &spec(&[&zed, &mid, &abe], "zed"));

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        run.stdout,
        "source zed: current stated_by=al (self, unverified)\n\
         source mid: current stated_by=al@example.com (self, unverified)\n\
         source abe: unchecked (no quote_hash) stated_by=@reporter (forge handle; unvouched)\n\
         intent: sources=3 current=2 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=3 segments=3 claims=1\n"
    );
    // No signature is checked yet: nothing reads as attested or vouched.
    assert!(!run.stdout.contains(", verified)"), "{}", run.stdout);
    assert!(!run.stdout.contains("vouched by"), "{}", run.stdout);
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert!(
        json.stdout
            .contains("\"stated_by\":\"al\",\"stated_by_kind\":\"self\"")
            && json
                .stdout
                .contains("\"stated_by\":\"@reporter\",\"stated_by_kind\":\"forge_handle\""),
        "{}",
        json.stdout
    );
}

// ---------------------------------------------------------------------------
// A spec without `url(...)` sources, the overlay resolution, bad records
// ---------------------------------------------------------------------------

#[test]
fn spec_without_url_sources_prints_what_it_printed_before() {
    let ws = Workspace::new("plain");
    let line = "source note = markdown(\"docs/note.md\") lines 1..2";
    ws.write("spec.reqspec", &spec(&[line], "note"));
    // A broken overlay is not even read.
    ws.write("overlay/snap/00000000000000000000000000000000.meta", "junk");

    let text = ws.check(&["spec.reqspec"]);
    assert_eq!(text.code, 0, "{text:?}");
    assert_eq!(text.stderr, "");
    assert_eq!(
        text.stdout,
        "ok: module=shop people=1 sources=1 segments=1 claims=1\n"
    );
    let plain = ws.run(&["check", "spec.reqspec"]);
    assert_eq!(plain.stdout, text.stdout);

    let json = ws.run(&["check", "spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(
        json.stdout.starts_with(
            "{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\"status\":\"ok\",\"summary\":{\"module\":\"shop\",\"people\":1,\"sources\":1,\"segments\":1,\"claims\":1,\"subjects_unbound\":1,\"spec_hash\":\""
        ) && json.stdout.ends_with("\"},\"items\":[],\"diagnostics\":[]}\n"),
        "{}",
        json.stdout
    );
}

#[test]
fn overlay_is_the_flag_then_the_environment_then_the_default() {
    let ws = Workspace::new("resolution");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    let overlay = ws.overlay();

    // RAKI_OVERLAY names the overlay.
    let env = ws.run_env(&["check", "spec.reqspec"], &[("RAKI_OVERLAY", &overlay)]);
    assert!(env.stdout.starts_with("source ask: current\n"), "{env:?}");
    // --overlay wins over RAKI_OVERLAY.
    let flag = ws.run_env(
        &["check", "spec.reqspec", "--overlay", "elsewhere"],
        &[("RAKI_OVERLAY", &overlay)],
    );
    assert!(
        flag.stdout
            .starts_with("source ask: unchecked (no snapshot)\n"),
        "{flag:?}"
    );
    // Neither: `.raki/overlay` under the working directory.
    let default = ws.run(&["check", "spec.reqspec"]);
    assert!(
        default
            .stdout
            .starts_with("source ask: unchecked (no snapshot)\n"),
        "{default:?}"
    );
    std::fs::create_dir_all(ws.root().join(".raki")).expect("mkdir");
    std::fs::rename(&overlay, ws.root().join(".raki/overlay")).expect("move overlay");
    let default = ws.run(&["check", "spec.reqspec"]);
    assert!(
        default.stdout.starts_with("source ask: current\n"),
        "{default:?}"
    );
}

#[test]
fn overlay_record_that_does_not_parse_exits_65_and_never_verifies() {
    // A snapshot record.
    let ws = Workspace::new("bad-snap");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    std::fs::write(ws.overlay_file("snap", ".meta"), "not a record\n").expect("break record");
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 2, "{run:?}");
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("is not a snapshot record"),
        "{}",
        run.stderr
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 2, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"malformed_input\"")
            && !json.stdout.contains("\"current\""),
        "{}",
        json.stdout
    );

    // A re-fetch record.
    let ws = Workspace::new("bad-refetch");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    ws.refresh(URL, QUOTE);
    std::fs::write(
        ws.overlay_file("refetch", ".meta"),
        "schema: raki.snap-refetch.v1\nstate: maybe\n",
    )
    .expect("break record");
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 2, "{run:?}");
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("is not a re-fetch record"),
        "{}",
        run.stderr
    );
}

// ---------------------------------------------------------------------------
// --strict-sources
// ---------------------------------------------------------------------------

/// Run `check` on one spec with and without `--strict-sources` and return
/// the strict run. Without the flag the condition must be silent.
fn strict_pair(ws: &Workspace) -> Run {
    let plain = ws.check(&["spec.reqspec"]);
    assert_eq!(plain.code, 0, "{plain:?}");
    assert_eq!(plain.stderr, "");
    ws.check(&["--strict-sources", "spec.reqspec"])
}

/// `claim_strict_sources_refuses_unsafe_source`: a host outside the `hosts`
/// list.
#[test]
fn claim_strict_sources_refuses_unsafe_source_holds_for_unknown_host() {
    let ws = Workspace::new("unknown-host");
    let line = "source ask = url(\"https://evil.example.org/issues/7\") visibility public";
    ws.write("spec.reqspec", &spec(&[line], "ask"));
    let run = strict_pair(&ws);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr,
        "error: unknown-host: ask (host evil.example.org is not in the hosts list)\n"
    );
    assert!(!run.stdout.contains("ok:"), "{}", run.stdout);
    let json = ws.check(&["spec.reqspec", "--strict-sources", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\"")
            && json.stdout.contains(
                "\"diagnostics\":[{\"kind\":\"source\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"unknown-host: ask (host evil.example.org is not in the hosts list)\"}]"
            )
            && json.stdout.contains("\"state\":\"unchecked\""),
        "{}",
        json.stdout
    );

    // A source on a listed host with a visibility passes the strict check.
    let fine = Workspace::new("strict-ok");
    let line = fine.add(URL, "ask", QUOTE, &[]);
    fine.write("spec.reqspec", &spec(&[&line], "ask"));
    let run = strict_pair(&fine);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert!(run.stdout.ends_with("claims=1\n"), "{}", run.stdout);
}

#[test]
fn strict_sources_reports_no_visibility() {
    let ws = Workspace::new("no-visibility");
    let line = format!("source ask = url(\"{URL}\")");
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    let run = strict_pair(&ws);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr,
        "error: no-visibility: ask (the source has no visibility attribute)\n"
    );
}

#[test]
fn strict_sources_reports_private_unsalted() {
    let ws = Workspace::new("private-unsalted");
    let public = ws.add(URL, "ask", QUOTE, &[]);
    let line = public.replace("visibility public", "visibility private");
    assert_ne!(line, public);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    let run = strict_pair(&ws);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr,
        "error: private-unsalted: ask (visibility private with a sha256: hash)\n"
    );

    // A private source with a keyed hash is fine.
    let salted = Workspace::new("private-salted");
    let line = salted.add(URL, "ask", QUOTE, &["--private"]);
    salted.write("spec.reqspec", &spec(&[&line], "ask"));
    let run = strict_pair(&salted);
    assert_eq!(run.code, 0, "{run:?}");
}

#[test]
fn strict_sources_reports_out_of_tree_markdown_sources() {
    let ws = Workspace::new("out-of-tree");
    let lines = [
        "source inside = markdown(\"docs/a/../note.md\") lines 1..2",
        "source absolute = markdown(\"/etc/hostname\") lines 1..1",
        "source climbs = markdown(\"docs/../../secret.md\") lines 1..2",
    ];
    ws.write("spec.reqspec", &spec(&lines, "inside"));
    let run = strict_pair(&ws);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr,
        "error: out-of-tree: absolute (/etc/hostname)\n\
         error: out-of-tree: climbs (docs/../../secret.md)\n"
    );
    // No `url(...)` source: the flag still prints the `intent:` line.
    assert_eq!(run.stdout, "intent: sources=0 current=0 flagged=0 lost=0\n");
}

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[test]
fn strict_sources_reports_overlay_files_tracked_by_git() {
    let ws = Workspace::new("overlay-tracked");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));

    // Outside any git repository: no error.
    let run = strict_pair(&ws);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");

    if !git(ws.root(), &["init", "-q"]) {
        eprintln!("git is not available: the tracked half of the test is skipped");
        return;
    }
    // In a repository, ignored by its own `.gitignore`: no error.
    assert!(git(ws.root(), &["add", "."]));
    let run = strict_pair(&ws);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");

    // Committed by force: .gitignore, the text and the record.
    assert!(git(ws.root(), &["add", "-f", "overlay"]));
    let run = strict_pair(&ws);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, "error: overlay-tracked: 3 overlay file(s)\n");
    assert!(
        run.stdout.starts_with("source ask: current\n") && !run.stdout.contains("ok:"),
        "{}",
        run.stdout
    );

    // An overlay that is not there: no error.
    let absent = ws.run(&[
        "check",
        "spec.reqspec",
        "--strict-sources",
        "--overlay",
        "no-such-overlay",
    ]);
    assert_eq!(absent.code, 0, "{absent:?}");
    assert_eq!(absent.stderr, "");
}

#[test]
fn check_starts_git_only_under_strict_sources() {
    let ws = Workspace::new("no-spawn");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    // A `git` that records that it ran and lists two files.
    let marker = ws.root().join("git-ran");
    ws.write(
        "bin/git",
        &format!(
            "#!/bin/sh\necho ran >> '{}'\nprintf 'a\\0b\\0'\n",
            marker.display()
        ),
    );
    let fake = ws.root().join("bin/git");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let bin = ws.root().join("bin");
    let path: [(&str, &Path); 1] = [("PATH", &bin)];

    for args in [
        &["check", "spec.reqspec", "--overlay", "overlay"][..],
        &["check", "spec.reqspec", "--overlay", "overlay", "--public"],
        &[
            "check",
            "spec.reqspec",
            "--overlay",
            "overlay",
            "--require-intent",
            "--format",
            "json",
        ],
    ] {
        let run = ws.run_env(args, &path);
        assert_eq!(run.code, 0, "{run:?}");
        assert!(!marker.exists(), "{args:?} started git");
    }

    let strict = ws.run_env(
        &[
            "check",
            "spec.reqspec",
            "--overlay",
            "overlay",
            "--strict-sources",
        ],
        &path,
    );
    assert!(marker.exists(), "--strict-sources did not ask git");
    assert_eq!(strict.code, 1, "{strict:?}");
    assert_eq!(strict.stderr, "error: overlay-tracked: 2 overlay file(s)\n");

    // A machine without git: no error.
    let empty = ws.root().join("empty-bin");
    std::fs::create_dir_all(&empty).expect("mkdir");
    let none = ws.run_env(
        &[
            "check",
            "spec.reqspec",
            "--overlay",
            "overlay",
            "--strict-sources",
        ],
        &[("PATH", &empty)],
    );
    assert_eq!(none.code, 0, "{none:?}");
    assert_eq!(none.stderr, "");
}

// ---------------------------------------------------------------------------
// --public, extends, --overlay-spec
// ---------------------------------------------------------------------------

/// `claim_public_refuses_private_source`: a private source declared in the
/// public file is an error under `--public`, and only there.
#[test]
fn claim_public_refuses_private_source_holds_for_the_public_file() {
    let ws = Workspace::new("public");
    let private = ws.add(URL, "op_note", QUOTE, &["--private"]);
    let public = ws.add(OTHER_URL, "ask", CHANGED_QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&private, &public], "ask"));

    let plain = ws.check(&["spec.reqspec"]);
    assert_eq!(plain.code, 0, "{plain:?}");
    assert_eq!(plain.stderr, "");

    let run = ws.check(&["spec.reqspec", "--public"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, "error: private-in-public: op_note\n");
    assert_eq!(
        run.stdout,
        "source op_note: current\nsource ask: current\nintent: sources=2 current=2 flagged=0 lost=0\n"
    );
    let json = ws.check(&["--public", "--format", "json", "spec.reqspec"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\"")
            && json
                .stdout
                .contains("\"diagnostics\":[{\"kind\":\"private_in_public\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"private-in-public: op_note\"}]"),
        "{}",
        json.stdout
    );
}

/// `claim_public_refuses_private_source`: the same private source declared
/// in the `--overlay-spec` file is exempt.
#[test]
fn claim_public_refuses_private_source_exempts_the_overlay_spec() {
    let ws = Workspace::new("overlay-spec");
    let private = ws.add(URL, "op_note", QUOTE, &["--private"]);
    let public = ws.add(OTHER_URL, "ask", CHANGED_QUOTE, &[]);
    ws.write("public.reqspec", &spec(&[&public], "ask"));
    // The overlay claim cites a person, a priority and a source of the
    // public file, and its own private source.
    ws.write(
        "overlay.reqspec",
        &format!(
            "# kept out of the public tree\nextends \"shop\"\n{private}\n{}{}",
            claim("private_reason", "op_note"),
            claim("public_reason", "ask")
        ),
    );

    let args = [
        "public.reqspec",
        "--overlay-spec",
        "overlay.reqspec",
        "--public",
        "--strict-sources",
    ];
    let run = ws.check(&args);
    assert_eq!(run.code, 0, "{run:?}");
    // Issue #216: with an overlay spec, the note that `check` does not solve.
    assert_eq!(
        run.stderr,
        "raki check: note: --overlay-spec overlay.reqspec is parsed with public.reqspec, not solved; run `raki conflicts public.reqspec --overlay-spec overlay.reqspec` to find conflicts between the two files\n"
    );
    assert_eq!(
        run.stdout,
        "source ask: current\n\
         source op_note: current\n\
         intent: sources=2 current=2 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=2 segments=2 claims=3\n"
    );
    let mut json_args = args.to_vec();
    json_args.extend_from_slice(&["--format", "json"]);
    let json = ws.check(&json_args);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(
        json.stdout.contains(&format!(
            "{{\"alias\":\"ask\",\"url\":\"{OTHER_URL}\",\"state\":\"current\",\"origin\":\"public\",\"evidence\":true}}"
        )) && json.stdout.contains(&format!(
            "{{\"alias\":\"op_note\",\"url\":\"{URL}\",\"state\":\"current\",\"origin\":\"overlay\",\"evidence\":true}}"
        )) && json.stdout.contains("\"claims\":3"),
        "{}",
        json.stdout
    );
    assert!(
        !json.stdout.contains("previous_spec_hash"),
        "{}",
        json.stdout
    );

    // The public file alone knows nothing of the overlay source.
    let alone = ws.check(&["public.reqspec", "--public"]);
    assert_eq!(alone.code, 0, "{alone:?}");
    assert!(
        alone.stdout.ends_with("sources=1 segments=1 claims=1\n"),
        "{}",
        alone.stdout
    );
}

#[test]
fn spec_that_starts_with_extends_is_checked_alone() {
    let ws = Workspace::new("extends");
    let private = ws.add(URL, "op_note", QUOTE, &["--private"]);
    ws.write(
        "overlay.reqspec",
        &format!(
            "extends \"shop\"\nperson al {{\n  email = \"al@example.com\"\n}}\npriority P0 = 0\n{private}\n{}",
            claim("private_reason", "op_note")
        ),
    );
    let run = ws.check(&["overlay.reqspec", "--public"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert!(
        !run.stderr
            .contains("unexpected top-level statement: extends"),
        "{}",
        run.stderr
    );
    assert_eq!(
        run.stdout,
        "source op_note: current\n\
         intent: sources=1 current=1 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=1 segments=1 claims=1\n"
    );
    let json = ws.check(&["overlay.reqspec", "--format", "json"]);
    assert!(
        json.stdout
            .contains("\"state\":\"current\",\"origin\":\"overlay\",\"evidence\":true"),
        "{}",
        json.stdout
    );

    // `extends` anywhere else is a diagnostic on its line.
    ws.write("late.reqspec", "module shop\n\nextends \"shop\"\n");
    let late = ws.check(&["late.reqspec"]);
    assert_eq!(late.code, 1, "{late:?}");
    assert_eq!(
        late.stderr,
        "invalid ReqSpec: late.reqspec\nline 3: `extends` must be the first statement of the spec\n"
    );
}

#[test]
fn overlay_spec_diagnostics_name_the_overlay_file_and_its_own_lines() {
    let ws = Workspace::new("overlay-diagnostics");
    let link = format!("source ask = url(\"{URL}\") visibility public");
    ws.write("public.reqspec", &spec(&[&link], "ask"));

    // Line 4 of the overlay file is not a statement.
    ws.write(
        "overlay.reqspec",
        "extends \"shop\"\n\n# a comment\nbogus statement\n",
    );
    let run = ws.check(&["public.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stdout, "");
    assert_eq!(
        run.stderr,
        "invalid ReqSpec: overlay.reqspec\nline 4: unexpected top-level statement: bogus statement\n"
    );
    let json = ws.check(&[
        "public.reqspec",
        "--overlay-spec",
        "overlay.reqspec",
        "--format",
        "json",
    ]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"parse_error\"")
            && json.stdout.contains(
                "\"diagnostics\":[{\"kind\":\"parse\",\"file\":\"overlay.reqspec\",\"line\":4,\"severity\":\"error\",\"message\":\"overlay.reqspec: line 4: unexpected top-level statement: bogus statement\"}]"
            ),
        "{}",
        json.stdout
    );

    // A `module` line in the overlay file.
    ws.write("overlay.reqspec", "extends \"shop\"\nmodule shop\n");
    let run = ws.check(&["public.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.stderr
            .starts_with("invalid ReqSpec: overlay.reqspec\nline 2: "),
        "{}",
        run.stderr
    );

    // No `extends` at the start: both files are named.
    ws.write("overlay.reqspec", &claim("extra", "ask"));
    let run = ws.check(&["public.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stdout, "");
    assert_eq!(
        run.stderr,
        "raki check: --overlay-spec overlay.reqspec must start with `extends \"shop\"`, the module of public.reqspec\n"
    );

    // Another module.
    ws.write("overlay.reqspec", "extends \"billing\"\n");
    let run = ws.check(&["public.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr,
        "raki check: --overlay-spec overlay.reqspec extends \"billing\", but public.reqspec is module \"shop\"\n"
    );

    // A malformed `extends`.
    ws.write("overlay.reqspec", "\nextends shop\n");
    let run = ws.check(&["public.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr,
        "invalid ReqSpec: overlay.reqspec\nline 2: expected `extends \"<module>\"`, got: extends shop\n"
    );

    // A file that cannot be read.
    let run = ws.check(&["public.reqspec", "--overlay-spec", "missing.reqspec"]);
    assert_eq!(run.code, 2, "{run:?}");
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr
            .starts_with("raki check: failed to read missing.reqspec: "),
        "{}",
        run.stderr
    );
}

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

#[test]
fn flags_stand_before_or_after_the_path_and_with_format() {
    let ws = Workspace::new("flag-order");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    ws.write("overlay.reqspec", "extends \"shop\"\n");
    let expected = ws.check(&["spec.reqspec"]);
    assert_eq!(expected.code, 0, "{expected:?}");

    let lists: [&[&str]; 6] = [
        &["check", "--overlay", "overlay", "spec.reqspec"],
        &[
            "check",
            "--strict-sources",
            "--public",
            "--require-intent",
            "spec.reqspec",
            "--overlay",
            "overlay",
        ],
        &[
            "check",
            "spec.reqspec",
            "--overlay",
            "overlay",
            "--public",
            "--strict-sources",
            "--require-intent",
        ],
        &[
            "check",
            "--overlay-spec",
            "overlay.reqspec",
            "--overlay",
            "overlay",
            "spec.reqspec",
        ],
        &[
            "check",
            "--format",
            "text",
            "--overlay",
            "overlay",
            "spec.reqspec",
        ],
        &[
            "check",
            "--public",
            "spec.reqspec",
            "--format",
            "text",
            "--overlay",
            "overlay",
        ],
    ];
    for list in lists {
        let run = ws.run(list);
        assert_eq!(run.code, 0, "{list:?}: {run:?}");
        assert_eq!(run.stdout, expected.stdout, "{list:?}");
        // Issue #216: with an overlay spec, the note that `check` does not
        // solve; nothing else.
        let note = if list.contains(&"--overlay-spec") {
            "raki check: note: --overlay-spec overlay.reqspec is parsed with spec.reqspec, not solved; run `raki conflicts spec.reqspec --overlay-spec overlay.reqspec` to find conflicts between the two files\n"
        } else {
            ""
        };
        assert_eq!(run.stderr, note, "{list:?}");
    }
    let json = ws.run(&[
        "check",
        "--strict-sources",
        "--format",
        "json",
        "--overlay",
        "overlay",
        "spec.reqspec",
    ]);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(json.stdout.contains("\"status\":\"ok\""), "{}", json.stdout);
}

#[test]
fn bad_arguments_exit_64_with_empty_stdout() {
    let ws = Workspace::new("usage");
    ws.write("spec.reqspec", &spec(&[], "nothing"));
    let lists: [(&[&str], &str); 11] = [
        (
            &["check", "spec.reqspec", "--public", "--public"],
            "raki check: --public given more than once\n",
        ),
        (
            &[
                "check",
                "--strict-sources",
                "spec.reqspec",
                "--strict-sources",
            ],
            "raki check: --strict-sources given more than once\n",
        ),
        (
            &[
                "check",
                "--require-intent",
                "--require-intent",
                "spec.reqspec",
            ],
            "raki check: --require-intent given more than once\n",
        ),
        (
            &["check", "spec.reqspec", "--overlay", "a", "--overlay", "b"],
            "raki check: --overlay given more than once\n",
        ),
        (
            &[
                "check",
                "spec.reqspec",
                "--overlay-spec",
                "a",
                "--overlay-spec",
                "b",
            ],
            "raki check: --overlay-spec given more than once\n",
        ),
        (
            &["check", "spec.reqspec", "--overlay"],
            "raki check: --overlay requires a value\n",
        ),
        (
            &["check", "--overlay-spec"],
            "raki check: --overlay-spec requires a value\n",
        ),
        (
            &["check", "--public", "--bogus", "spec.reqspec"],
            "raki check: unknown flag `--bogus`\n",
        ),
        (
            &["check", "spec.reqspec", "--bogus"],
            "raki check: unexpected argument `--bogus`\n",
        ),
        (
            &["check", "spec.reqspec", "other.reqspec", "--public"],
            "raki check: unexpected argument `other.reqspec`\n",
        ),
        (&["check", "--public"], "raki check: missing ReqSpec path\n"),
    ];
    for (list, stderr) in lists {
        let run = ws.run(list);
        assert_eq!(run.code, 2, "{list:?}: {run:?}");
        assert_eq!(run.stdout, "", "{list:?}");
        assert_eq!(run.stderr, stderr, "{list:?}");
    }

    // With a valid `--format json` the usage error is the envelope.
    let json = ws.run(&[
        "check",
        "spec.reqspec",
        "--public",
        "--public",
        "--format",
        "json",
    ]);
    assert_eq!(json.code, 2, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"usage_error\""),
        "{}",
        json.stdout
    );

    // A flag-first closure invocation is still the closure oracle.
    let closure = ws.run(&["check", "--coverage", "--bogus"]);
    assert_eq!(closure.code, 2, "{closure:?}");
    assert!(!closure.stderr.contains("ReqSpec"), "{}", closure.stderr);
}

// ---------------------------------------------------------------------------
// The overlay as `check` reads it (ADR-0017). Nothing writes the overlay
// since issue #310 cut the snap command; these tests hand-write it.
// ---------------------------------------------------------------------------

/// `claim_overlay_layout`: `check` reads a snapshot as `snap/ID.meta` and
/// `snap/ID.txt` of the overlay, takes the text byte for byte, and reads a
/// legacy `salt` file without ever writing one.
#[test]
fn claim_overlay_layout_holds_for_check() {
    let ws = Workspace::new("layout");
    let line = ws.add(URL, "ask", QUOTE, &[]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    let meta = ws.overlay_file("snap", ".meta");
    let text = ws.overlay_file("snap", ".txt");
    assert_eq!(meta.with_extension("txt"), text);
    assert_eq!(std::fs::read(&text).expect("text"), QUOTE.as_bytes());
    let before = files(ws.root());
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stdout.starts_with("source ask: current\n"), "{run:?}");

    // A text that differs in one word is no longer the snapshot.
    std::fs::write(&text, CHANGED_QUOTE).expect("edit text");
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    std::fs::write(&text, QUOTE).expect("restore text");

    // A legacy salt is read and never rewritten.
    let salt = b"0123456789abcdef0123456789abcdef";
    std::fs::write(ws.overlay().join("salt"), salt).expect("legacy salt");
    let mode = std::fs::Permissions::from_mode(0o600);
    std::fs::set_permissions(ws.overlay().join("salt"), mode).expect("salt mode");
    let before_salt = files(ws.root());
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(files(ws.root()), before_salt);
    assert_ne!(before, before_salt);
}

/// `claim_overlay_modes_are_owner_only`: no `check` run creates, changes or
/// widens a file or directory of the overlay, whatever it finds there.
#[test]
fn claim_overlay_modes_are_owner_only_holds_as_check_creates_nothing() {
    let ws = Workspace::new("modes");
    let line = ws.add(URL, "ask", QUOTE, &["--private"]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    let salts = ws.overlay().join("salts");
    let mode_of = |path: &Path| {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o7777
    };
    let kid = hash_of(&line).split(':').nth(1).expect("kid").to_owned();
    assert_eq!(mode_of(&salts.join(&kid)), 0o600);
    let before = files(ws.root());
    for args in [
        &["spec.reqspec"][..],
        &["spec.reqspec", "--format", "json"][..],
        &["spec.reqspec", "--require-intent"][..],
    ] {
        let run = ws.check(args);
        assert_eq!(run.code, 0, "{args:?}: {run:?}");
    }
    assert_eq!(files(ws.root()), before);
    assert_eq!(mode_of(&salts.join(&kid)), 0o600);
}

/// `claim_no_command_writes_the_bare_legacy_hash`: a legacy salt verifies
/// both `hmac:KID:HEX` of its kid and the bare legacy `hmac:HEX`, and no
/// run writes either form to the overlay.
#[test]
fn claim_no_command_writes_the_bare_legacy_hash_holds_for_check() {
    let ws = Workspace::new("legacy");
    let salt = b"legacy salt bytes of the overlay";
    let kid_form = hueraki_core::intent::quote_hash(QUOTE, Some(salt));
    let normalized = hueraki_core::intent::normalize_quote(QUOTE);
    let bare = format!(
        "hmac:{}",
        hueraki_core::intent::hmac_sha256(salt, normalized.as_bytes())
    );
    let a = overlay::add_with_hash(&ws.overlay(), URL, "ask", QUOTE, &kid_form, true);
    let b = overlay::add_with_hash(&ws.overlay(), OTHER_URL, "old", QUOTE, &bare, true);
    std::fs::write(ws.overlay().join("salt"), salt).expect("legacy salt");
    std::fs::set_permissions(
        ws.overlay().join("salt"),
        std::fs::Permissions::from_mode(0o600),
    )
    .expect("salt mode");
    ws.write("spec.reqspec", &spec(&[a.trim_end(), b.trim_end()], "ask"));
    let before = files(ws.root());
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout
            .starts_with("source ask: current\nsource old: current\n"),
        "{run:?}"
    );
    assert_eq!(files(ws.root()), before);
}

/// `claim_salt_mode_warning_changes_no_result`: a salt file whose mode is
/// not 0600 gives a `salt-mode` warning on stderr; stdout and the exit code
/// are what they are without it.
#[test]
fn claim_salt_mode_warning_changes_no_result_holds_for_check() {
    let ws = Workspace::new("salt-mode");
    let line = ws.add(URL, "ask", QUOTE, &["--private"]);
    ws.write("spec.reqspec", &spec(&[&line], "ask"));
    let quiet = ws.check(&["spec.reqspec"]);
    assert_eq!(quiet.code, 0, "{quiet:?}");
    assert_eq!(quiet.stderr, "");

    let kid = hash_of(&line).split(':').nth(1).expect("kid").to_owned();
    let path = ws.overlay().join("salts").join(&kid);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let loud = ws.check(&["spec.reqspec"]);
    assert_eq!(loud.code, quiet.code, "{loud:?}");
    assert_eq!(loud.stdout, quiet.stdout);
    assert!(
        loud.stderr.contains("warning: salt-mode: ")
            && loud.stderr.contains("has mode 0644, expected 0600"),
        "{}",
        loud.stderr
    );
}
