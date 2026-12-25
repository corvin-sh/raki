//! Process tests that keep the documented `raki` examples honest (issue #54).
//!
//! The tests read `docs/reference/cli.md` and `docs/reqspec.md` at test time,
//! find every `sh` code block that states an exit code, run it with the
//! compiled binary (`env!("CARGO_BIN_EXE_raki")`) and compare the result with
//! what the page says. Nothing about the examples is hard-coded here: a
//! changed example in the docs is a changed test.
//!
//! The conventions the docs follow, and this file enforces:
//!
//! - A command ends with `# exit N`: the process must exit with `N`.
//! - An `sh` block with exactly one such command, directly followed (blank
//!   lines only) by a `json` or `text` block, is a verbatim example: that
//!   block is the complete stdout, byte for byte. A `json` block is one line.
//! - `# stdout: <text>` / `# stderr: <text>` after a command: the stream of
//!   that command contains `<text>`.
//! - `# same stdout as above`: the command printed exactly what the documented
//!   command before it printed.
//! - A block is run from the repository root. Files it creates with
//!   `cat > NAME <<'EOF'` are written to a scratch directory and the name is
//!   replaced by that path in the commands of the block.
//! - `<!-- doc-test: fresh-dir -->` on the line before a block runs it in a
//!   new empty directory instead; `<!-- doc-test: same-dir -->` continues in
//!   that directory, keeping its shell variables. `store-unchanged` in the
//!   marker asserts that the block leaves `.hueraki/store/store.txt` as it
//!   was. `$RAKI_REPO` is the repository root.
//!
//! The shell subset is small on purpose: `raki ...` (with `\` continuation
//! and a `<<'EOF'` here-document as stdin), `mkdir -p`, `cp`, `cat > FILE`
//! and `NAME=$(raki ... | head -n 1 | cut -d' ' -f1)`. Any other line in a
//! checked block fails the test, so an example cannot be skipped silently.
//!
//! Same style as the sibling process tests: no external crates.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

const ENVELOPE_PREFIX: &str = r#"{"schema":"raki.spec-report.v1","command":""#;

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
        let path = std::env::temp_dir().join(format!("raki-doc-{tag}-{pid}-{nanos}-{seq}"));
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

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

// ---------------------------------------------------------------------------
// Markdown: fenced code blocks
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Block {
    lang: String,
    lines: Vec<String>,
    /// 1-based line of the opening fence.
    line: usize,
    /// The `<!-- doc-test: ... -->` text on the line before the fence.
    marker: Option<String>,
    /// Only blank lines stand between the previous block and this one.
    follows_directly: bool,
}

fn fenced_blocks(doc: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut current: Option<Block> = None;
    let mut prose_since_block = true;
    let mut previous_line = "";
    for (idx, line) in doc.lines().enumerate() {
        match current.take() {
            Some(mut block) => {
                if line.trim_end() == "```" {
                    blocks.push(block);
                    prose_since_block = false;
                } else {
                    block.lines.push(line.to_string());
                    current = Some(block);
                }
            }
            None => {
                if let Some(lang) = line.strip_prefix("```") {
                    let marker = previous_line
                        .trim()
                        .strip_prefix("<!-- doc-test:")
                        .and_then(|rest| rest.strip_suffix("-->"))
                        .map(|m| m.trim().to_string());
                    current = Some(Block {
                        lang: lang.trim().to_string(),
                        lines: Vec::new(),
                        line: idx + 1,
                        marker,
                        follows_directly: !prose_since_block,
                    });
                } else if !line.trim().is_empty() {
                    prose_since_block = true;
                }
            }
        }
        previous_line = line;
    }
    assert!(current.is_none(), "unterminated code fence");
    blocks
}

// ---------------------------------------------------------------------------
// The shell subset
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum Stmt {
    Raki {
        args: Vec<String>,
        stdin: Option<String>,
        exit: Option<i32>,
    },
    WriteFile {
        name: String,
        content: String,
    },
    Mkdir(Vec<String>),
    Cp(String, String),
    /// `NAME=$(raki ... | head -n 1 | cut -d' ' -f1)`
    AssignFirstField {
        var: String,
        args: Vec<String>,
    },
    StdoutHas(String),
    StderrHas(String),
    SameStdoutAsAbove,
}

/// Split one logical shell line into words. Handles `'...'`, `"..."`,
/// `$NAME` (outside single quotes) and a trailing `# comment`.
fn tokenize(line: &str, vars: &BTreeMap<String, String>) -> (Vec<String>, Option<String>) {
    let chars: Vec<char> = line.chars().collect();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut i = 0;
    let expand = |i: &mut usize, word: &mut String| {
        let start = *i + 1;
        let mut end = start;
        while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
            end += 1;
        }
        let name: String = chars[start..end].iter().collect();
        assert!(!name.is_empty(), "bare `$` in `{line}`");
        let value = vars
            .get(&name)
            .unwrap_or_else(|| panic!("undefined variable `${name}` in `{line}`"));
        word.push_str(value);
        *i = end;
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
                i += 1;
            }
            '#' if !in_word => {
                let comment: String = chars[i + 1..].iter().collect();
                return (words, Some(comment.trim().to_string()));
            }
            '\'' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    word.push(chars[i]);
                    i += 1;
                }
                assert!(i < chars.len(), "unterminated ' in `{line}`");
                i += 1;
            }
            '"' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '$' {
                        expand(&mut i, &mut word);
                    } else {
                        word.push(chars[i]);
                        i += 1;
                    }
                }
                assert!(i < chars.len(), "unterminated \" in `{line}`");
                i += 1;
            }
            '$' => {
                in_word = true;
                expand(&mut i, &mut word);
            }
            _ => {
                in_word = true;
                word.push(c);
                i += 1;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    (words, None)
}

fn exit_of(comment: Option<&str>) -> Option<i32> {
    let rest = comment?.strip_prefix("exit ")?;
    Some(
        rest.trim()
            .parse()
            .unwrap_or_else(|_| panic!("bad exit code in `# exit {rest}`")),
    )
}

/// True when the block states at least one exit code, i.e. it is a checked
/// example. Blocks without one (syntax sketches) are not run.
fn is_checked(block: &Block) -> bool {
    block.marker.is_some()
        || block.lines.iter().any(|l| {
            l.rsplit_once('#')
                .is_some_and(|(_, c)| exit_of(Some(c.trim())).is_some())
        })
}

/// Parse a checked `sh` block. Variables are expanded while parsing, so a
/// statement may use what an earlier `AssignFirstField` of an earlier block
/// set; assignments of the same block are resolved by `run_block`, which
/// parses and runs statement by statement.
fn parse_next(
    lines: &[String],
    pos: &mut usize,
    vars: &BTreeMap<String, String>,
    at: &str,
) -> Option<Stmt> {
    while *pos < lines.len() && lines[*pos].trim().is_empty() {
        *pos += 1;
    }
    if *pos >= lines.len() {
        return None;
    }
    // Join `\` continuations into one logical line.
    let mut logical = String::new();
    loop {
        let raw = lines[*pos].trim_end();
        *pos += 1;
        match raw.strip_suffix('\\') {
            Some(head) => {
                logical.push_str(head.trim_end());
                logical.push(' ');
                assert!(*pos < lines.len(), "{at}: `\\` on the last line");
                // Indentation of the continued line is not significant.
                continue;
            }
            None => {
                logical.push_str(raw.trim_start());
                break;
            }
        }
    }
    let logical = logical.trim().to_string();

    if let Some(comment) = logical.strip_prefix('#') {
        let comment = comment.trim();
        return Some(if let Some(text) = comment.strip_prefix("stdout: ") {
            Stmt::StdoutHas(text.to_string())
        } else if let Some(text) = comment.strip_prefix("stderr: ") {
            Stmt::StderrHas(text.to_string())
        } else if comment == "same stdout as above" {
            Stmt::SameStdoutAsAbove
        } else {
            panic!("{at}: unknown directive comment `# {comment}`")
        });
    }

    const FIRST_FIELD: &str = " | head -n 1 | cut -d' ' -f1)";
    if let Some((var, rest)) = logical.split_once("=$(raki ") {
        if !var.is_empty() && var.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
            let inner = rest
                .strip_suffix(FIRST_FIELD)
                .unwrap_or_else(|| panic!("{at}: unsupported command substitution `{logical}`"));
            let (args, _) = tokenize(inner, vars);
            return Some(Stmt::AssignFirstField {
                var: var.to_string(),
                args,
            });
        }
    }

    let (mut words, comment) = tokenize(&logical, vars);
    assert!(!words.is_empty(), "{at}: empty command `{logical}`");
    let heredoc = words
        .iter()
        .position(|w| w.starts_with("<<"))
        .map(|idx| words.remove(idx)[2..].to_string());
    let body = heredoc.map(|delimiter| {
        let mut body = String::new();
        loop {
            assert!(
                *pos < lines.len(),
                "{at}: here-document `{delimiter}` not closed"
            );
            let line = &lines[*pos];
            *pos += 1;
            if line == &delimiter {
                break;
            }
            body.push_str(line);
            body.push('\n');
        }
        body
    });
    let command = words.remove(0);
    Some(match command.as_str() {
        "raki" => Stmt::Raki {
            args: words,
            stdin: body,
            exit: exit_of(comment.as_deref()),
        },
        "cat" => {
            assert!(
                words.len() == 2 && words[0] == ">" && body.is_some(),
                "{at}: only `cat > FILE <<'EOF'` is supported, got `{logical}`"
            );
            Stmt::WriteFile {
                name: words.remove(1),
                content: body.unwrap_or_default(),
            }
        }
        "mkdir" => {
            assert!(
                words.first().is_some_and(|w| w == "-p") && words.len() > 1,
                "{at}: only `mkdir -p DIR...` is supported"
            );
            Stmt::Mkdir(words.split_off(1))
        }
        "cp" => {
            assert_eq!(words.len(), 2, "{at}: only `cp FROM TO` is supported");
            let to = words.remove(1);
            Stmt::Cp(words.remove(0), to)
        }
        other => panic!("{at}: unsupported command `{other}` in a checked example"),
    })
}

// ---------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Run {
    args: Vec<String>,
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_raki(cwd: &Path, args: &[String], stdin: Option<&str>) -> Run {
    let mut child = raki_env::command()
        .current_dir(cwd)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn raki");
    if let Some(text) = stdin {
        // Dropping the handle closes the pipe so the child sees EOF.
        let mut pipe = child.stdin.take().expect("stdin pipe");
        pipe.write_all(text.as_bytes()).expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait for raki");
    Run {
        args: args.to_vec(),
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

/// Where a block runs.
enum Place<'a> {
    /// From the repository root; created files go to `scratch`.
    Root { root: &'a Path, scratch: &'a Path },
    /// Inside a directory of its own.
    Dir(&'a Path),
}

/// What running one document found.
#[derive(Default)]
struct Report {
    /// Commands whose exit code was asserted.
    exit_checked: usize,
    /// Commands whose complete stdout was compared with a doc block.
    verbatim: Vec<Run>,
    /// Blocks run in a directory of their own (`fresh-dir` / `same-dir`).
    session_blocks: usize,
    /// Blocks that asserted an unchanged store.
    store_unchanged_blocks: usize,
    /// `# same stdout as above` assertions.
    same_stdout: usize,
}

/// Run one checked block. Returns the runs with an asserted exit code.
fn run_block(
    block: &Block,
    place: &Place,
    vars: &mut BTreeMap<String, String>,
    history: &mut Vec<Run>,
    report: &mut Report,
    at: &str,
) -> Vec<Run> {
    let cwd = match place {
        Place::Root { root, .. } => *root,
        Place::Dir(dir) => *dir,
    };
    // Root mode: name of a created file -> its path in the scratch dir.
    let mut created: BTreeMap<String, String> = BTreeMap::new();
    let mut checked = Vec::new();
    let mut pos = 0;
    while let Some(stmt) = parse_next(&block.lines, &mut pos, vars, at) {
        match stmt {
            Stmt::Raki { args, stdin, exit } => {
                let args: Vec<String> = args
                    .into_iter()
                    .map(|a| created.get(&a).cloned().unwrap_or(a))
                    .collect();
                let run = run_raki(cwd, &args, stdin.as_deref());
                if let Some(expected) = exit {
                    assert_eq!(
                        run.code, expected,
                        "{at}: `raki {}` is documented with exit {expected}\nstdout: {}\nstderr: {}",
                        args.join(" "),
                        run.stdout,
                        run.stderr
                    );
                    report.exit_checked += 1;
                    checked.push(run.clone());
                }
                history.push(run);
            }
            Stmt::WriteFile { name, content } => {
                let path = match place {
                    Place::Root { scratch, .. } => {
                        assert!(
                            !name.contains('/'),
                            "{at}: a file created in a repo-root example must be a bare name"
                        );
                        let path = scratch.join(&name);
                        created.insert(name, path.to_string_lossy().into_owned());
                        path
                    }
                    Place::Dir(dir) => dir.join(&name),
                };
                std::fs::write(&path, content).expect("write example file");
            }
            Stmt::Mkdir(dirs) => {
                let Place::Dir(dir) = place else {
                    panic!("{at}: `mkdir` needs a `doc-test: fresh-dir` block");
                };
                for d in dirs {
                    std::fs::create_dir_all(dir.join(d)).expect("mkdir -p");
                }
            }
            Stmt::Cp(from, to) => {
                let Place::Dir(dir) = place else {
                    panic!("{at}: `cp` needs a `doc-test: fresh-dir` block");
                };
                std::fs::copy(dir.join(from), dir.join(to)).expect("cp");
            }
            Stmt::AssignFirstField { var, args } => {
                let run = run_raki(cwd, &args, None);
                let value = run
                    .stdout
                    .lines()
                    .next()
                    .and_then(|l| l.split(' ').next())
                    .unwrap_or("")
                    .to_string();
                assert!(
                    !value.is_empty(),
                    "{at}: `{var}=$(raki {} ...)` gave no value\nstdout: {}\nstderr: {}",
                    args.join(" "),
                    run.stdout,
                    run.stderr
                );
                vars.insert(var, value);
            }
            Stmt::StdoutHas(text) => {
                let last = history.last().expect("`# stdout:` after a command");
                assert!(
                    last.stdout.contains(&text),
                    "{at}: stdout of `raki {}` lacks `{text}`\nstdout: {}",
                    last.args.join(" "),
                    last.stdout
                );
            }
            Stmt::StderrHas(text) => {
                let last = history.last().expect("`# stderr:` after a command");
                assert!(
                    last.stderr.contains(&text),
                    "{at}: stderr of `raki {}` lacks `{text}`\nstderr: {}",
                    last.args.join(" "),
                    last.stderr
                );
            }
            Stmt::SameStdoutAsAbove => {
                assert!(history.len() >= 2, "{at}: nothing above to compare with");
                let last = &history[history.len() - 1];
                let above = &history[history.len() - 2];
                assert!(
                    !above.stdout.is_empty(),
                    "{at}: the command above printed nothing"
                );
                assert_eq!(
                    last.stdout,
                    above.stdout,
                    "{at}: `raki {}` and `raki {}` are documented with the same stdout",
                    last.args.join(" "),
                    above.args.join(" ")
                );
                assert_eq!(last.code, above.code, "{at}: and with the same exit code");
                report.same_stdout += 1;
            }
        }
    }
    checked
}

/// Run every checked example of `docs/<rel>`.
fn check_doc(rel: &str) -> Report {
    let root = repo_root();
    let text = std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
    let blocks = fenced_blocks(&text);
    let scratch = TempDirGuard::new("scratch");
    let mut session: Option<TempDirGuard> = None;
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    vars.insert("RAKI_REPO".into(), root.to_string_lossy().into_owned());
    let mut history: Vec<Run> = Vec::new();
    let mut report = Report::default();

    for (idx, block) in blocks.iter().enumerate() {
        if block.lang != "sh" || !is_checked(block) {
            continue;
        }
        let at = format!("{rel}:{}", block.line);
        let marker = block.marker.as_deref().unwrap_or("");
        let words: Vec<&str> = marker.split_whitespace().collect();
        for word in &words {
            assert!(
                ["fresh-dir", "same-dir", "store-unchanged"].contains(word),
                "{at}: unknown doc-test marker word `{word}`"
            );
        }
        if words.contains(&"fresh-dir") {
            session = Some(TempDirGuard::new("session"));
        }
        let in_session = words.contains(&"fresh-dir") || words.contains(&"same-dir");
        let checked = if in_session {
            let dir = session
                .as_ref()
                .unwrap_or_else(|| panic!("{at}: `same-dir` before any `fresh-dir`"))
                .path()
                .to_path_buf();
            let store = dir.join(".hueraki/store/store.txt");
            let before = std::fs::read(&store).ok();
            let checked = run_block(
                block,
                &Place::Dir(&dir),
                &mut vars,
                &mut history,
                &mut report,
                &at,
            );
            report.session_blocks += 1;
            if words.contains(&"store-unchanged") {
                assert!(before.is_some(), "{at}: no store to compare");
                assert_eq!(
                    std::fs::read(&store).ok(),
                    before,
                    "{at}: the block is documented as writing nothing to the store"
                );
                report.store_unchanged_blocks += 1;
            }
            checked
        } else {
            assert!(
                words.is_empty(),
                "{at}: `{marker}` needs fresh-dir or same-dir"
            );
            run_block(
                block,
                &Place::Root {
                    root: &root,
                    scratch: scratch.path(),
                },
                &mut vars,
                &mut history,
                &mut report,
                &at,
            )
        };
        assert!(
            !checked.is_empty(),
            "{at}: a checked block must state at least one `# exit N`"
        );

        // A single command directly followed by a json/text block: that block
        // is the complete stdout.
        let Some(output) = blocks.get(idx + 1) else {
            continue;
        };
        let verbatim = output.follows_directly && (output.lang == "json" || output.lang == "text");
        if !verbatim || in_session {
            continue;
        }
        assert_eq!(
            checked.len(),
            1,
            "{at}: an example with an output block must hold exactly one checked command"
        );
        let run = &checked[0];
        let mut expected = output.lines.join("\n");
        expected.push('\n');
        if output.lang == "json" {
            assert_eq!(
                output.lines.len(),
                1,
                "{rel}:{}: a JSON output block is the single stdout line",
                output.line
            );
        }
        assert_eq!(
            run.stdout,
            expected,
            "{rel}:{}: the block is documented as the stdout of `raki {}`",
            output.line,
            run.args.join(" ")
        );
        report.verbatim.push(run.clone());
    }

    // No envelope line may sit in the page without having been compared: a
    // JSON block that shows a spec-report envelope is always a verbatim one.
    let envelope_blocks = blocks
        .iter()
        .filter(|b| b.lines.iter().any(|l| l.starts_with(ENVELOPE_PREFIX)))
        .count();
    let envelope_verified = report
        .verbatim
        .iter()
        .filter(|r| r.stdout.starts_with(ENVELOPE_PREFIX))
        .count();
    assert_eq!(
        envelope_blocks, envelope_verified,
        "{rel}: every block showing a spec-report envelope must be the checked output of the command before it"
    );
    report
}

/// The verbatim run of `raki <command> ...` whose stdout is an envelope with
/// the given status.
fn envelope_run<'a>(report: &'a Report, command: &str, status: &str) -> Option<&'a Run> {
    let head = format!(r#"{ENVELOPE_PREFIX}{command}","status":"{status}","summary":"#);
    report.verbatim.iter().find(|r| r.stdout.starts_with(&head))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn cli_reference_examples_match_the_binary() {
    let report = check_doc("docs/reference/cli.md");

    // One verbatim JSON example per spec-report command, with the documented
    // status and exit code, all against the checkout example.
    for (command, status, code) in [
        ("check", "ok", 0),
        ("conflicts", "conflicts", 1),
        ("propose", "conflicts", 1),
        ("inbox", "ok", 0),
        ("lineage", "ok", 0),
        ("drift", "drift", 1),
        ("rank", "ok", 0),
        ("show", "ok", 0),
    ] {
        let run = envelope_run(&report, command, status).unwrap_or_else(|| {
            panic!("cli.md has no verbatim `{command}` example with status `{status}`")
        });
        assert_eq!(run.code, code, "{command}");
        assert!(
            run.args
                .iter()
                .any(|a| a == "docs/examples/checkout.reqspec"),
            "the `{command}` example must use docs/examples/checkout.reqspec: {:?}",
            run.args
        );
        assert!(
            !run.stdout.contains("..."),
            "the `{command}` example output must not be abbreviated"
        );
    }
    let drift = envelope_run(&report, "drift", "drift").expect("drift");
    assert!(drift
        .args
        .iter()
        .any(|a| a == "docs/examples/checkout-next.reqspec"));
    let lineage = envelope_run(&report, "lineage", "ok").expect("lineage");
    assert!(lineage
        .args
        .iter()
        .any(|a| a == "claim:claim_checkout_red_center_cta"));
    let inbox = envelope_run(&report, "inbox", "ok").expect("inbox");
    assert!(inbox.args.iter().any(|a| a == "alice@example.com"));

    // The unreadable-file example.
    let unreadable = envelope_run(&report, "check", "missing_input").expect("unreadable example");
    assert_eq!(unreadable.code, 2);
    assert!(unreadable.args.iter().any(|a| a == "/no/such/file.reqspec"));

    // `propose`: once from stdin, once from a file, same stdout.
    let propose = envelope_run(&report, "propose", "conflicts").expect("propose");
    let fragment_at = propose
        .args
        .iter()
        .position(|a| a == "--claims")
        .expect("--claims");
    assert_eq!(propose.args[fragment_at + 1], "-");
    assert!(report.same_stdout >= 1, "the --claims FILE example");

    // The Worked example: text output of `check` and `conflicts --explain`.
    let text_run = |args: &[&str]| {
        report
            .verbatim
            .iter()
            .find(|r| r.args == args)
            .unwrap_or_else(|| panic!("no verbatim text example for `raki {}`", args.join(" ")))
    };
    let check = text_run(&["check", "docs/examples/checkout.reqspec"]);
    assert_eq!(
        check.stdout,
        "ok: module=checkout people=2 sources=4 segments=4 claims=6\n"
    );
    assert_eq!(check.code, 0);
    let explain = text_run(&["conflicts", "docs/examples/checkout.reqspec", "--explain"]);
    assert_eq!(explain.code, 1);
    assert!(explain.stdout.starts_with("status=Unsat constraints=8 "));
    assert!(explain.stdout.contains("\nunsat_core="));

    // The Claim link walkthrough ran in a directory of its own, and the
    // error-case block left the store alone.
    assert!(report.session_blocks >= 2, "walkthrough and error cases");
    assert!(report.store_unchanged_blocks >= 1);
}

#[test]
fn reqspec_doc_examples_match_the_binary() {
    let report = check_doc("docs/reqspec.md");

    let check = report
        .verbatim
        .iter()
        .find(|r| r.args == ["check", "docs/examples/checkout.reqspec"])
        .expect("reqspec.md shows `raki check docs/examples/checkout.reqspec` with its output");
    assert_eq!(check.code, 0);

    // The fragment example: valid for the checkout spec, exit 0.
    let propose = envelope_run(&report, "propose", "ok")
        .expect("reqspec.md shows a propose fragment example with its JSON result");
    assert_eq!(propose.code, 0);
    assert_eq!(propose.args[0], "propose");
    assert_eq!(propose.args[1], "docs/examples/checkout.reqspec");
    assert!(propose.args.iter().any(|a| a == "--claims"));
}

#[test]
fn shell_subset_parses_the_documented_forms() {
    let mut vars = BTreeMap::new();
    vars.insert("SPEC".to_string(), "/r/a b.reqspec".to_string());

    let (words, comment) = tokenize(
        r#"raki check "$SPEC" 'x y' --format json   # exit 2"#,
        &vars,
    );
    assert_eq!(
        words,
        ["raki", "check", "/r/a b.reqspec", "x y", "--format", "json"]
    );
    assert_eq!(exit_of(comment.as_deref()), Some(2));
    // `#` inside a word is not a comment.
    let (words, comment) = tokenize("raki lineage s a#b", &vars);
    assert_eq!(words, ["raki", "lineage", "s", "a#b"]);
    assert!(comment.is_none());

    let lines: Vec<String> = [
        "raki propose spec --claims - \\",
        "  --format json <<'EOF'   # exit 1",
        "requirement x",
        "EOF",
        "# stdout: \"status\":\"conflicts\"",
        "CAND=$(raki invariant list --candidates | head -n 1 | cut -d' ' -f1)",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut pos = 0;
    match parse_next(&lines, &mut pos, &vars, "t") {
        Some(Stmt::Raki { args, stdin, exit }) => {
            assert_eq!(
                args,
                ["propose", "spec", "--claims", "-", "--format", "json"]
            );
            assert_eq!(stdin.as_deref(), Some("requirement x\n"));
            assert_eq!(exit, Some(1));
        }
        other => panic!("{other:?}"),
    }
    match parse_next(&lines, &mut pos, &vars, "t") {
        Some(Stmt::StdoutHas(text)) => assert_eq!(text, r#""status":"conflicts""#),
        other => panic!("{other:?}"),
    }
    match parse_next(&lines, &mut pos, &vars, "t") {
        Some(Stmt::AssignFirstField { var, args }) => {
            assert_eq!(var, "CAND");
            assert_eq!(args, ["invariant", "list", "--candidates"]);
        }
        other => panic!("{other:?}"),
    }
    assert!(parse_next(&lines, &mut pos, &vars, "t").is_none());

    let blocks = fenced_blocks(
        "a\n\n<!-- doc-test: fresh-dir -->\n```sh\nraki x   # exit 0\n```\n\n```json\n{}\n```\nprose\n```text\nt\n```\n",
    );
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0].marker.as_deref(), Some("fresh-dir"));
    assert!(is_checked(&blocks[0]));
    assert!(blocks[1].follows_directly && blocks[1].lang == "json");
    assert!(!blocks[2].follows_directly);
}
