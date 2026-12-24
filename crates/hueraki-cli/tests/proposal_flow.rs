//! Process tests for the stored `raki propose --record`, `raki approve` and
//! `raki apply` (issue #124, ADR-0015): a spec write goes through raki.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own. One test per claim, named after the
//! claim, plus the happy path and the gates. Same style as the sibling
//! process tests (the dependency-free JSON parser of `propose.rs` is
//! repeated here): no external test crates.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// Minimal JSON parser (RFC 8259). Strict: rejects trailing input, unescaped
// control characters, bad escapes, and non-JSON number tokens such as `NaN`.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> &Json {
        match self {
            Json::Obj(fields) => fields
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
                .unwrap_or_else(|| panic!("missing key `{key}` in {self:?}")),
            other => panic!("`{key}` requested on a non-object: {other:?}"),
        }
    }

    fn str(&self) -> &str {
        match self {
            Json::Str(s) => s,
            other => panic!("expected a string, got {other:?}"),
        }
    }

    fn num(&self) -> f64 {
        match self {
            Json::Num(n) => *n,
            other => panic!("expected a number, got {other:?}"),
        }
    }

    fn arr(&self) -> &[Json] {
        match self {
            Json::Arr(items) => items,
            other => panic!("expected an array, got {other:?}"),
        }
    }

    fn strings(&self) -> Vec<&str> {
        self.arr().iter().map(Json::str).collect()
    }

    /// The `message` of every entry of a `diagnostics` array. Each entry
    /// must be an object with exactly the five keys of ADR-0031 section 4,
    /// in order: `kind`, `file`, `line`, `severity`, `message`.
    fn messages(&self) -> Vec<&str> {
        self.arr()
            .iter()
            .map(|entry| {
                let keys: Vec<&str> = match entry {
                    Json::Obj(fields) => fields.iter().map(|(k, _)| k.as_str()).collect(),
                    other => panic!("a diagnostic is not an object: {other:?}"),
                };
                assert_eq!(
                    keys,
                    ["kind", "file", "line", "severity", "message"],
                    "{entry:?}"
                );
                assert!(
                    ["error", "warning", "info"].contains(&entry.get("severity").str()),
                    "{entry:?}"
                );
                entry.get("kind").str();
                entry.get("message").str()
            })
            .collect()
    }
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

fn parse_json(text: &str) -> Result<Json, String> {
    let mut parser = Parser {
        chars: text.chars().peekable(),
    };
    parser.skip_ws();
    let value = parser.value()?;
    parser.skip_ws();
    match parser.chars.next() {
        None => Ok(value),
        Some(c) => Err(format!("trailing input starting at `{c}`")),
    }
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while matches!(self.chars.peek(), Some(' ' | '\n' | '\r' | '\t')) {
            self.chars.next();
        }
    }

    fn expect(&mut self, want: char) -> Result<(), String> {
        match self.chars.next() {
            Some(c) if c == want => Ok(()),
            other => Err(format!("expected `{want}`, got {other:?}")),
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Result<Json, String> {
        for want in word.chars() {
            self.expect(want)?;
        }
        Ok(value)
    }

    fn value(&mut self) -> Result<Json, String> {
        match self.chars.peek().copied() {
            Some('{') => self.object(),
            Some('[') => self.array(),
            Some('"') => self.string().map(Json::Str),
            Some('t') => self.literal("true", Json::Bool(true)),
            Some('f') => self.literal("false", Json::Bool(false)),
            Some('n') => self.literal("null", Json::Null),
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            other => Err(format!("unexpected token start {other:?}")),
        }
    }

    fn object(&mut self) -> Result<Json, String> {
        self.expect('{')?;
        let mut fields = Vec::new();
        self.skip_ws();
        if self.chars.peek() == Some(&'}') {
            self.chars.next();
            return Ok(Json::Obj(fields));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            if fields.iter().any(|(k, _)| *k == key) {
                return Err(format!("duplicate key `{key}`"));
            }
            self.skip_ws();
            self.expect(':')?;
            self.skip_ws();
            let value = self.value()?;
            fields.push((key, value));
            self.skip_ws();
            match self.chars.next() {
                Some(',') => {}
                Some('}') => return Ok(Json::Obj(fields)),
                other => return Err(format!("expected `,` or `}}`, got {other:?}")),
            }
        }
    }

    fn array(&mut self) -> Result<Json, String> {
        self.expect('[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.chars.peek() == Some(&']') {
            self.chars.next();
            return Ok(Json::Arr(items));
        }
        loop {
            self.skip_ws();
            items.push(self.value()?);
            self.skip_ws();
            match self.chars.next() {
                Some(',') => {}
                Some(']') => return Ok(Json::Arr(items)),
                other => return Err(format!("expected `,` or `]`, got {other:?}")),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let mut code = 0u32;
        for _ in 0..4 {
            let digit = self
                .chars
                .next()
                .and_then(|c| c.to_digit(16))
                .ok_or_else(|| "bad \\u escape".to_owned())?;
            code = code * 16 + digit;
        }
        Ok(code)
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut out = String::new();
        loop {
            match self.chars.next() {
                None => return Err("unterminated string".to_owned()),
                Some('"') => return Ok(out),
                Some('\\') => match self.chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{0008}'),
                    Some('f') => out.push('\u{000c}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let mut code = self.hex4()?;
                        if (0xD800..0xDC00).contains(&code) {
                            self.expect('\\')?;
                            self.expect('u')?;
                            let low = self.hex4()?;
                            if !(0xDC00..0xE000).contains(&low) {
                                return Err("bad low surrogate".to_owned());
                            }
                            code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                        }
                        out.push(char::from_u32(code).ok_or("bad code point")?);
                    }
                    other => return Err(format!("bad escape {other:?}")),
                },
                Some(c) if (c as u32) < 0x20 => {
                    return Err(format!("unescaped control character U+{:04X}", c as u32));
                }
                Some(c) => out.push(c),
            }
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let mut text = String::new();
        if self.chars.peek() == Some(&'-') {
            text.push('-');
            self.chars.next();
        }
        let mut int_digits = 0;
        while let Some(c) = self.chars.peek().copied().filter(char::is_ascii_digit) {
            text.push(c);
            self.chars.next();
            int_digits += 1;
        }
        if int_digits == 0 || (int_digits > 1 && text.trim_start_matches('-').starts_with('0')) {
            return Err(format!("bad number `{text}`"));
        }
        if self.chars.peek() == Some(&'.') {
            text.push('.');
            self.chars.next();
            let mut frac_digits = 0;
            while let Some(c) = self.chars.peek().copied().filter(char::is_ascii_digit) {
                text.push(c);
                self.chars.next();
                frac_digits += 1;
            }
            if frac_digits == 0 {
                return Err(format!("bad number `{text}`"));
            }
        }
        if matches!(self.chars.peek(), Some('e' | 'E')) {
            text.push('e');
            self.chars.next();
            if let Some(sign) = self
                .chars
                .peek()
                .copied()
                .filter(|c| matches!(c, '+' | '-'))
            {
                text.push(sign);
                self.chars.next();
            }
            let mut exp_digits = 0;
            while let Some(c) = self.chars.peek().copied().filter(char::is_ascii_digit) {
                text.push(c);
                self.chars.next();
                exp_digits += 1;
            }
            if exp_digits == 0 {
                return Err(format!("bad number `{text}`"));
            }
        }
        text.parse::<f64>()
            .map(Json::Num)
            .map_err(|err| format!("bad number `{text}`: {err}"))
    }
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Exit code of every raki error (ADR-0031 section 2); the JSON `status`
/// says which one.
const EXIT_ERROR: i32 = 2;

const SCHEMA: &str = "raki.proposal.v1";
const STORE: &str = ".hueraki/store";
const SPEC: &str = "spec.reqspec";
const BY: &str = "alice@example.com";
/// What the approval record holds for `BY`: the alias of the declared
/// person, never the email (issue #188).
const BY_ALIAS: &str = "alice";

/// The base spec: a P0 claim and a P1 claim that contradict each other (a
/// conflict the spec already has, resolved by priority).
const BASE_SPEC: &str = include_str!("fixtures/conflict-priority-winner.reqspec");

/// Contradicts nothing.
const CLEAN_FRAGMENT: &str = "\
requirement cart_badge
  owner alice
  priority P1
  source note
{
  subject checkout.cart_badge
  must design_ui.radius == design_ui.Radius.small
}
";

/// Loses to the P0 claim (resolved) and ties with `cta_red_center`, P1
/// against P1 (escalated: an open conflict).
const TYING_FRAGMENT: &str = "\
requirement cta_blue
  owner alice
  priority P1
  source note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.blue_500
}
";

/// Declares a lower priority and loses to both claims of the spec: two
/// introduced conflicts, both resolved, none open.
const LOSING_FRAGMENT: &str = "\
priority P2 = 2
requirement cta_blue
  owner alice
  priority P2
  source note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.blue_500
}
";

/// Syntax error on fragment line 6.
const BROKEN_FRAGMENT: &str = "\
requirement broken_one
  owner alice
  priority P1
{
  subject checkout.thing
  this is not a statement
}
";

/// A refused `apply` call: what it shows, its arguments, the exit code, the
/// status and `next`.
type RefusedCall<'a> = (&'a str, Vec<&'a str>, i32, &'a str, Vec<&'a str>);

/// A refused `approve` call: what it shows, its arguments, the exit code,
/// the status and the one command `next` names.
type ApproveCase<'a> = (&'a str, Vec<&'a str>, i32, &'a str, &'a str);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temp directory with `spec.reqspec` (the base spec) and the fragment
/// files. Commands run with it as cwd. Removed on drop.
struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(tag: &str) -> Self {
        Self::with_spec(tag, BASE_SPEC)
    }

    fn with_spec(tag: &str, spec: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("raki-proposal-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&root).expect("create temp dir");
        let ws = Workspace { root };
        ws.write(SPEC, spec);
        ws.write("clean.frag", CLEAN_FRAGMENT);
        ws.write("tying.frag", TYING_FRAGMENT);
        ws.write("losing.frag", LOSING_FRAGMENT);
        ws.write("broken.frag", BROKEN_FRAGMENT);
        ws
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(path, content).expect("write file");
    }

    fn run_with_stdin_bytes(&self, args: &[&str], stdin: Option<&[u8]>) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        command
            .args(args)
            .current_dir(&self.root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        let mut child = command.spawn().expect("spawn raki");
        if let Some(bytes) = stdin {
            let mut pipe = child.stdin.take().expect("stdin is piped");
            let _ = pipe.write_all(bytes);
        }
        let output = child.wait_with_output().expect("wait for raki");
        Run {
            code: output.status.code().expect("raki exited with a code"),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
        }
    }

    fn run_with_stdin(&self, args: &[&str], stdin: Option<&str>) -> Run {
        self.run_with_stdin_bytes(args, stdin.map(str::as_bytes))
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_with_stdin(args, None)
    }

    /// `run`, kept as the name the setup helpers use.
    fn raki(&self, args: &[&str]) -> Run {
        self.run(args)
    }

    fn spec(&self) -> Vec<u8> {
        std::fs::read(self.root.join(SPEC)).expect("read spec")
    }

    fn store_dir(&self) -> PathBuf {
        self.root.join(STORE)
    }

    /// Every file under the store directory with its bytes.
    fn store(&self) -> BTreeMap<String, Vec<u8>> {
        snapshot(&self.store_dir())
    }

    /// Every file of the workspace with its bytes: the spec, the fragments
    /// and the store directory.
    fn everything(&self) -> BTreeMap<String, Vec<u8>> {
        snapshot(&self.root)
    }

    /// The names of the files of proposal `id` under `proposals/`.
    fn proposal_files(&self, id: &str) -> Vec<String> {
        self.store()
            .keys()
            .filter(|name| name.contains(id))
            .map(|name| {
                name.rsplit_once('.')
                    .map_or(name.clone(), |(_, suffix)| suffix.to_owned())
            })
            .collect()
    }

    /// `propose --record` of `fragment`, in text mode: the proposal id.
    fn propose(&self, fragment: &str) -> String {
        let r = self.raki(&["propose", SPEC, "--claims", fragment, "--record"]);
        assert!(r.code == 0 || r.code == 1, "propose: {}", r.stderr);
        text_value(&r.stdout, "proposal")
            .unwrap_or_else(|| panic!("no proposal id in {:?} / {}", r.stdout, r.stderr))
            .to_owned()
    }

    /// `approve` of `id`, in text mode: the approval token.
    fn approve(&self, id: &str) -> String {
        let r = self.raki(&["approve", "--proposal", id, "--by", BY]);
        assert_eq!(r.code, 0, "approve: {}", r.stderr);
        r.stdout.lines().next().expect("token line").to_owned()
    }

    /// Put a lock file in the store directory that a running process holds:
    /// this test process, which is not the `raki` under test.
    fn hold_lock(&self) {
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let content = format!(
            "pid: {}\nstarted: {started}\nholder: raki other-session\n",
            std::process::id()
        );
        std::fs::create_dir_all(self.store_dir()).expect("mkdir store");
        std::fs::write(self.store_dir().join("store.lock"), content).expect("write lock");
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Every regular file under `dir` with its bytes, keyed by relative path.
/// An absent directory is an empty map.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("under root")
                    .to_string_lossy()
                    .into_owned();
                out.insert(rel, std::fs::read(&path).expect("read file"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The value of the stdout line `key=value` (or of `key=value` at the start
/// of a line with more fields).
fn text_value<'a>(stdout: &'a str, key: &str) -> Option<&'a str> {
    stdout.lines().find_map(|line| {
        line.split(' ')
            .next()
            .and_then(|field| field.strip_prefix(key))
            .and_then(|rest| rest.strip_prefix('='))
    })
}

/// The version of ADR-0012 §3, computed here and not by the code under test:
/// FNV-1a 64-bit of the bytes, as 16 lowercase hex digits.
fn version_of(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn is_lower_hex(value: &str, count: usize) -> bool {
    value.len() == count
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_proposal_id(value: &str) -> bool {
    value
        .strip_prefix("prop-")
        .is_some_and(|digits| is_lower_hex(digits, 32))
}

fn is_approval_token(value: &str) -> bool {
    value
        .strip_prefix("appr-")
        .is_some_and(|digits| is_lower_hex(digits, 64))
}

/// True for a snake_case name.
fn is_snake_case(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Check what every JSON response of the three commands must satisfy
/// (ADR-0015 §7) and return it parsed: stdout is exactly one line holding
/// one object whose first keys are `schema`, `command`, `status` and whose
/// last keys are `next` and `diagnostics`; there is no `exit_code` key;
/// every top-level key and the status are snake_case; `next` is `next`.
fn checked_response(r: &Run, command: &str, status: &str, next: &[&str]) -> Json {
    /// The `diagnostics[].kind` of an error status (ADR-0031 section 3).
    fn error_kind(status: &str) -> Option<&'static str> {
        Some(match status {
            "usage_error" => "usage",
            "malformed_input" => "parse",
            "missing_input" => "not_found",
            "io_error" => "io",
            "busy" => "busy",
            "hash_mismatch" => "hash_mismatch",
            "not_permitted" => "not_permitted",
            "refused" => "refused",
            _ => return None,
        })
    }
    assert!(
        r.stdout.ends_with('\n') && r.stdout.trim_end_matches('\n').lines().count() == 1,
        "stdout must be exactly one line, got {:?}; stderr: {}",
        r.stdout,
        r.stderr
    );
    let json = parse_json(&r.stdout)
        .unwrap_or_else(|err| panic!("stdout is not valid JSON ({err}): {}", r.stdout));
    let Json::Obj(fields) = &json else {
        panic!("a response must be an object");
    };
    let keys: Vec<&str> = fields.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(&keys[..3], ["schema", "command", "status"], "{keys:?}");
    assert!(!keys.contains(&"exit_code"), "{keys:?}");
    for key in &keys {
        assert!(is_snake_case(key), "key `{key}` is not snake_case");
    }
    assert_eq!(json.get("command").str(), command);
    assert_eq!(json.get("status").str(), status, "stderr: {}", r.stderr);
    assert!(is_snake_case(json.get("status").str()));
    assert_eq!(json.get("next").strings(), next, "next of `{status}`");
    let messages = json.get("diagnostics").messages();
    if let Some(kind) = error_kind(status) {
        // ADR-0031 section 3: a call that ends with exit 2 prints the
        // `raki.spec-report.v1` error envelope; `proposal` and `next`
        // follow its six keys.
        assert_eq!(r.code, 2, "`{status}` is an error status: {}", r.stderr);
        assert_eq!(
            &keys[..7],
            [
                "schema",
                "command",
                "status",
                "summary",
                "items",
                "diagnostics",
                "proposal"
            ],
            "{keys:?}"
        );
        assert_eq!(keys[keys.len() - 1], "next", "{keys:?}");
        assert_eq!(json.get("schema").str(), "raki.spec-report.v1");
        assert_eq!(json.get("summary"), &Json::Obj(Vec::new()));
        assert!(json.get("items").arr().is_empty());
        assert!(!messages.is_empty(), "an error has a diagnostic");
        for entry in json.get("diagnostics").arr() {
            assert_eq!(entry.get("kind").str(), kind, "{entry:?}");
            assert_eq!(entry.get("severity").str(), "error", "{entry:?}");
        }
    } else {
        assert!(r.code == 0 || r.code == 1, "`{status}`: exit {}", r.code);
        assert_eq!(&keys[keys.len() - 2..], ["next", "diagnostics"], "{keys:?}");
        assert_eq!(json.get("schema").str(), SCHEMA);
    }
    json
}

/// The line a replay prints in JSON mode for the first answer `first`
/// (ADR-0016 §7): the stored response with `"replayed":true` added as its
/// last key and nothing else changed.
fn marked_replayed(first: &str) -> String {
    let line = first
        .trim_end_matches('\n')
        .strip_suffix('}')
        .expect("a response is one JSON object");
    format!("{line},\"replayed\":true}}\n")
}

/// Append `--format json` to `args`.
fn json_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut all = args.to_vec();
    all.extend(["--format", "json"]);
    all
}

/// The id of the one escalated conflict of the tying fragment, from the
/// proposal record.
fn open_conflict_of(ws: &Workspace, id: &str) -> String {
    let record = std::fs::read_to_string(
        ws.store_dir()
            .join("proposals")
            .join(format!("{id}.proposal")),
    )
    .expect("proposal record");
    let open: Vec<&str> = record
        .lines()
        .filter_map(|line| line.strip_prefix("conflict: "))
        .filter(|line| line.contains(" escalate "))
        .filter_map(|line| line.split(' ').next())
        .collect();
    assert_eq!(open.len(), 1, "{record}");
    open[0].to_owned()
}

// ---------------------------------------------------------------------------
// The happy path
// ---------------------------------------------------------------------------

/// propose, approve, apply, then `raki check` of the written spec: the spec
/// is, byte for byte, the candidate text the checker evaluated (the spec
/// followed by the fragment), in text mode and in JSON mode, with the
/// fragment from a file and from stdin.
#[test]
fn propose_approve_apply_writes_the_checked_text_and_the_spec_still_parses() {
    {
        // Text mode.
        let ws = Workspace::new("happy-text");
        let before = ws.spec();
        let read_only = ws.run(&["propose", SPEC, "--claims", "clean.frag"]);
        assert_eq!(read_only.code, 0, "{}", read_only.stderr);
        assert!(ws.store().is_empty(), "the read-only form wrote something");

        let proposed = ws.run(&["propose", SPEC, "--claims", "clean.frag", "--record"]);
        assert_eq!(proposed.code, 0, "{}", proposed.stderr);
        // The text of the read-only form, then the proposal lines.
        assert!(
            proposed.stdout.starts_with(&read_only.stdout),
            "{}",
            proposed.stdout
        );
        let id = text_value(&proposed.stdout, "proposal")
            .expect("proposal id")
            .to_owned();
        assert!(is_proposal_id(&id), "{id}");
        assert_eq!(
            text_value(&proposed.stdout, "spec_hash"),
            Some(version_of(&before).as_str())
        );
        assert!(proposed.stdout.ends_with("next=approve\n"));
        assert_eq!(ws.spec(), before, "propose wrote the spec");
        assert_eq!(ws.proposal_files(&id), ["fragment", "proposal"]);
        assert_eq!(
            ws.store()[&format!("proposals/{id}.fragment")],
            CLEAN_FRAGMENT.as_bytes()
        );
        let record =
            String::from_utf8(ws.store()[&format!("proposals/{id}.proposal")].clone()).unwrap();
        for line in [
            format!("proposal: {id}"),
            format!("spec: {SPEC}"),
            format!("spec-version: {}", version_of(&before)),
            "verdict: ok".to_owned(),
        ] {
            assert!(record.lines().any(|l| l == line), "`{line}` in {record}");
        }

        let approved = ws.run(&["approve", "--proposal", &id, "--by", BY]);
        assert_eq!(approved.code, 0, "{}", approved.stderr);
        let token = approved.stdout.lines().next().expect("token").to_owned();
        assert!(is_approval_token(&token), "{token}");
        assert!(approved.stdout.ends_with("next=apply\n"));
        assert_eq!(ws.spec(), before, "approve wrote the spec");
        let approval =
            String::from_utf8(ws.store()[&format!("proposals/{id}.approval")].clone()).unwrap();
        assert!(
            approval.contains(&format!("approved-by: {BY_ALIAS}\n")),
            "{approval}"
        );
        assert!(approval.contains("via: pipe\n"), "{approval}");
        let date = approval
            .lines()
            .find_map(|l| l.strip_prefix("approved-on: "))
            .expect("date");
        assert!(
            date.len() == 10 && date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-',
            "{date}"
        );

        let applied = ws.run(&["apply", "--proposal", &id, "--token", &token]);
        assert_eq!(applied.code, 0, "{}", applied.stderr);
        let expected = format!("{BASE_SPEC}{CLEAN_FRAGMENT}");
        assert_eq!(ws.spec(), expected.as_bytes(), "the applied spec");
        assert_eq!(
            text_value(&applied.stdout, "old_spec_hash"),
            Some(version_of(&before).as_str())
        );
        assert!(applied.stdout.contains(&format!(
            " new_spec_hash={}\n",
            version_of(expected.as_bytes())
        )));
        assert!(applied.stdout.ends_with("next=\n"), "{}", applied.stdout);
        assert_eq!(
            ws.proposal_files(&id),
            ["applied", "approval", "fragment", "proposal"]
        );
        let record =
            String::from_utf8(ws.store()[&format!("proposals/{id}.applied")].clone()).unwrap();
        assert!(
            record.contains(&format!(
                "new-spec-version: {}\n",
                version_of(expected.as_bytes())
            )),
            "{record}"
        );
        assert!(!ws.store_dir().join("store.lock").exists());
        assert!(!ws.store_dir().join("store.txt").exists());
        let check = ws.run(&["check", SPEC]);
        assert_eq!(check.code, 0, "{}", check.stderr);
        assert!(check.stdout.contains("claims=3"), "{}", check.stdout);

        // JSON mode, the fragment on stdin, a spec without a final newline.
        let ws = Workspace::with_spec("happy-json", BASE_SPEC.trim_end());
        let before = ws.spec();
        let read_only = ws.run_with_stdin(
            &["propose", SPEC, "--claims", "-", "--format", "json"],
            Some(CLEAN_FRAGMENT),
        );
        let read_only = parse_json(&read_only.stdout).expect("read-only envelope");
        let proposed = ws.run_with_stdin(
            &[
                "propose", SPEC, "--claims", "-", "--record", "--format", "json",
            ],
            Some(CLEAN_FRAGMENT),
        );
        assert_eq!(proposed.code, 0, "{}", proposed.stderr);
        let json = checked_response(&proposed, "propose", "ok", &["approve"]);
        let id = json.get("proposal").str().to_owned();
        assert!(is_proposal_id(&id));
        assert_eq!(json.get("verdict").str(), "ok");
        assert_eq!(json.get("spec").str(), SPEC);
        assert_eq!(json.get("spec_hash").str(), version_of(&before));
        assert_eq!(json.get("items"), read_only.get("items"));
        for key in [
            "module",
            "proposed_claims",
            "conflicts",
            "existing_conflicts",
        ] {
            assert_eq!(
                json.get("summary").get(key),
                read_only.get("summary").get(key),
                "summary.{key}"
            );
        }

        let approved = ws.run(&json_args(&["approve", "--proposal", &id, "--by", BY]));
        assert_eq!(approved.code, 0, "{}", approved.stderr);
        let json = checked_response(&approved, "approve", "approved", &["apply"]);
        assert_eq!(json.get("proposal").str(), id);
        assert_eq!(json.get("approved_by").str(), BY_ALIAS);
        assert_eq!(json.get("via").str(), "pipe");
        assert_eq!(json.get("spec_hash").str(), version_of(&before));
        assert!(json.get("resolutions").arr().is_empty());
        let token = json.get("token").str().to_owned();
        assert!(is_approval_token(&token));

        let applied = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
        assert_eq!(applied.code, 0, "{}", applied.stderr);
        let json = checked_response(&applied, "apply", "applied", &[]);
        let expected = format!("{}\n{CLEAN_FRAGMENT}", BASE_SPEC.trim_end());
        assert_eq!(ws.spec(), expected.as_bytes(), "the applied spec");
        assert_eq!(json.get("old_spec_hash").str(), version_of(&before));
        assert_eq!(
            json.get("new_spec_hash").str(),
            version_of(expected.as_bytes())
        );
        assert_eq!(ws.run(&["check", SPEC]).code, 0);
    }
}

/// None of the three commands writes `store.txt`: the store version is the
/// same before and after a whole run, and the commands that open the store
/// read a store directory that holds proposal files.
#[test]
fn a_whole_run_leaves_store_txt_and_the_store_hash_unchanged() {
    let ws = Workspace::new("store-txt");
    let added = ws.raki(&[
        "invariant",
        "add",
        "--id",
        "REQ-INV-001",
        "--claim",
        "claim_cta_red_center",
        "--title",
        "The primary action is red",
        "--spec",
        SPEC,
    ]);
    assert_eq!(added.code, 0, "{}", added.stderr);
    let store_txt = || std::fs::read(ws.store_dir().join("store.txt")).expect("store.txt");
    let listed = |ws: &Workspace| {
        let r = ws.run(&["invariant", "list", "--format", "json"]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        parse_json(&r.stdout).expect("store report")
    };
    let before = store_txt();
    let report = listed(&ws);
    assert_eq!(
        report.get("summary").get("store_hash").str(),
        version_of(&before)
    );

    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    let applied = ws.raki(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let pending = ws.propose("tying.frag");

    assert_eq!(store_txt(), before, "store.txt was written");
    assert_eq!(listed(&ws), report, "the store report changed");
    // `Store::open` reads the store as before.
    let closure = ws.raki(&["check", "--coverage"]);
    assert_eq!(closure.code, 1, "{}", closure.stderr);
    assert!(closure
        .stdout
        .contains("coverage: total=1 failures=1 claim_failures=0"));
    assert_eq!(ws.proposal_files(&pending), ["fragment", "proposal"]);
}

// ---------------------------------------------------------------------------
// claim_apply_needs_approved_proposal
// ---------------------------------------------------------------------------

/// `claim_apply_needs_approved_proposal`: `apply` writes the spec only for a
/// proposal in state approved whose token matches. A pending, unknown,
/// applied or malformed proposal id, a missing or wrong token and the token
/// of another proposal are each refused with an exit code that is neither 0
/// nor 1, and the spec file and the proposal state stay byte-identical.
#[test]
fn claim_apply_needs_approved_proposal() {
    const UNKNOWN: &str = "prop-0123456789abcdef0123456789abcdef";
    {
        let ws = Workspace::new("apply-gate");
        let pending = ws.propose("clean.frag");
        let approved = ws.propose("clean.frag");
        let approved_token = ws.approve(&approved);
        let other = ws.propose("clean.frag");
        let other_token = ws.approve(&other);
        assert!(approved_token != other_token);
        let digest =
            String::from_utf8(ws.store()[&format!("proposals/{approved}.approval")].clone())
                .unwrap()
                .lines()
                .find_map(|l| l.strip_prefix("token-sha256: ").map(str::to_owned))
                .expect("token digest");
        let wrong = format!("appr-{}", "0".repeat(64));
        let usage = 2;

        // (what, arguments, exit code, status, next)
        let cases: Vec<RefusedCall<'_>> = vec![
            (
                "apply before approve",
                vec!["apply", "--proposal", &pending, "--token", &approved_token],
                EXIT_ERROR,
                "not_permitted",
                vec!["approve"],
            ),
            (
                "unknown proposal",
                vec!["apply", "--proposal", UNKNOWN, "--token", &approved_token],
                2,
                "missing_input",
                vec!["propose"],
            ),
            (
                "malformed proposal id",
                vec![
                    "apply",
                    "--proposal",
                    "prop-123",
                    "--token",
                    &approved_token,
                ],
                usage,
                "usage_error",
                vec!["apply"],
            ),
            (
                "no proposal id",
                vec!["apply", "--token", &approved_token],
                usage,
                "usage_error",
                vec!["apply"],
            ),
            (
                "missing token",
                vec!["apply", "--proposal", &approved],
                usage,
                "usage_error",
                vec!["apply"],
            ),
            (
                "token flag without a value",
                vec!["apply", "--proposal", &approved, "--token"],
                usage,
                "usage_error",
                vec!["apply"],
            ),
            (
                "wrong token",
                vec!["apply", "--proposal", &approved, "--token", &wrong],
                EXIT_ERROR,
                "not_permitted",
                vec!["apply"],
            ),
            (
                "empty token",
                vec!["apply", "--proposal", &approved, "--token", ""],
                EXIT_ERROR,
                "not_permitted",
                vec!["apply"],
            ),
            (
                "the stored digest as the token",
                vec!["apply", "--proposal", &approved, "--token", &digest],
                EXIT_ERROR,
                "not_permitted",
                vec!["apply"],
            ),
            (
                "the token of another proposal",
                vec!["apply", "--proposal", &approved, "--token", &other_token],
                EXIT_ERROR,
                "not_permitted",
                vec!["apply"],
            ),
            (
                "the proposal id as the token",
                vec!["apply", "--proposal", &approved, "--token", &approved],
                EXIT_ERROR,
                "not_permitted",
                vec!["apply"],
            ),
        ];
        let before = ws.everything();
        for (what, args, code, status, next) in &cases {
            let shown = what.to_string();
            let r = ws.run(args);
            assert_eq!(r.code, *code, "{shown}: {}", r.stderr);
            assert!(r.code != 0 && r.code != 1, "{shown}");
            assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
            assert!(r.stderr.contains("raki apply: "), "{shown}: {}", r.stderr);
            assert!(
                r.stderr
                    .contains(&format!("raki apply: next: {}", next.join(", "))),
                "{shown}: {}",
                r.stderr
            );
            assert_eq!(ws.everything(), before, "{shown}: something was written");

            let r = ws.run(&json_args(args));
            assert_eq!(r.code, *code, "{shown} json: {}", r.stderr);
            checked_response(&r, "apply", status, next);
            assert_eq!(
                ws.everything(),
                before,
                "{shown} json: something was written"
            );
        }

        // The approved proposal with its own token is applied; after that it
        // is refused as applied, with any token.
        let r = ws.run(&["apply", "--proposal", &approved, "--token", &approved_token]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(ws.spec(), format!("{BASE_SPEC}{CLEAN_FRAGMENT}").as_bytes());
        let before = ws.everything();
        for token in [&approved_token, &other_token] {
            let r = ws.run(&json_args(&[
                "apply",
                "--proposal",
                &approved,
                "--token",
                token,
            ]));
            assert_eq!(r.code, EXIT_ERROR, "{}", r.stderr);
            checked_response(&r, "apply", "not_permitted", &[]);
            assert_eq!(ws.everything(), before, "an applied proposal was written");
        }
    }
}

// ---------------------------------------------------------------------------
// claim_approve_refuses_open_conflicts
// ---------------------------------------------------------------------------

/// `claim_approve_refuses_open_conflicts`: a proposal whose verdict is
/// `conflicts` is refused by `approve` while an introduced conflict is open
/// (escalated). The refusal names the open conflict, exits non-zero and
/// leaves the proposal pending. With `--resolve CONFLICT=CLAIM` for the open
/// conflict the approval is recorded, the resolution with it. A proposal
/// whose introduced conflicts are all resolved needs none.
#[test]
fn claim_approve_refuses_open_conflicts() {
    {
        let ws = Workspace::new("open-conflicts");
        let proposed = ws.run(&json_args(&[
            "propose",
            SPEC,
            "--claims",
            "tying.frag",
            "--record",
        ]));
        assert_eq!(proposed.code, 1, "{}", proposed.stderr);
        let json = checked_response(&proposed, "propose", "conflicts", &["approve", "propose"]);
        assert_eq!(json.get("verdict").str(), "conflicts");
        let id = json.get("proposal").str().to_owned();
        let outcomes: Vec<&str> = json
            .get("items")
            .arr()
            .iter()
            .map(|item| item.get("outcome").str())
            .collect();
        assert_eq!(outcomes.len(), 2, "{outcomes:?}");
        assert!(outcomes.contains(&"resolved") && outcomes.contains(&"escalate"));
        let open = json
            .get("items")
            .arr()
            .iter()
            .find(|item| item.get("outcome").str() == "escalate")
            .expect("escalated item")
            .get("id")
            .str()
            .to_owned();
        let settled = json
            .get("items")
            .arr()
            .iter()
            .find(|item| item.get("outcome").str() == "resolved")
            .expect("resolved item")
            .get("id")
            .str()
            .to_owned();
        assert_eq!(open_conflict_of(&ws, &id), open);
        let record =
            String::from_utf8(ws.store()[&format!("proposals/{id}.proposal")].clone()).unwrap();
        assert!(record.contains("verdict: conflicts\n"), "{record}");
        assert!(
            record.contains(&format!(
                "conflict: {open} hard_contradiction escalate claim_cta_blue,claim_cta_red_center\n"
            )),
            "{record}"
        );
        assert!(
            record.contains(&format!(
                "conflict: {settled} hard_contradiction resolved claim_cta_blue,claim_cta_brand_green\n"
            )),
            "{record}"
        );

        // Refused: text and JSON. The proposal stays pending.
        let before = ws.everything();
        let refused = ws.run(&["approve", "--proposal", &id, "--by", BY]);
        assert_eq!(refused.code, EXIT_ERROR, "{}", refused.stderr);
        assert!(refused.stdout.is_empty(), "{}", refused.stdout);
        assert!(
            refused
                .stderr
                .contains(&format!("1 open conflict(s): {open}")),
            "{}",
            refused.stderr
        );
        assert!(refused
            .stderr
            .contains("raki approve: next: approve, propose"));
        let refused = ws.run(&json_args(&["approve", "--proposal", &id, "--by", BY]));
        assert_eq!(refused.code, EXIT_ERROR, "{}", refused.stderr);
        let json = checked_response(
            &refused,
            "approve",
            "not_permitted",
            &["approve", "propose"],
        );
        assert_eq!(json.get("open_conflicts").strings(), [open.as_str()]);
        assert_eq!(ws.everything(), before, "a refused approve wrote something");
        assert_eq!(ws.proposal_files(&id), ["fragment", "proposal"]);

        // A resolution that does not fit the open conflict is a usage error.
        let winner = format!("{open}=claim_cta_blue");
        let bad_resolutions = [
            open.clone(),
            format!("{open}=claim_cta_brand_green"),
            format!("{settled}=claim_cta_blue"),
            "conflict_equality_0000000000000000=claim_cta_blue".to_owned(),
        ];
        for bad in &bad_resolutions {
            let r = ws.run(&json_args(&[
                "approve",
                "--proposal",
                &id,
                "--by",
                BY,
                "--resolve",
                bad,
            ]));
            assert_eq!(r.code, 2, "{bad}: {}", r.stderr);
            checked_response(&r, "approve", "usage_error", &["approve"]);
            assert_eq!(ws.everything(), before, "{bad}: something was written");
        }
        let twice = ws.run(&[
            "approve",
            "--proposal",
            &id,
            "--by",
            BY,
            "--resolve",
            &winner,
            "--resolve",
            &winner,
        ]);
        assert_eq!(twice.code, 2, "{}", twice.stderr);
        // A pending proposal cannot be applied, whatever its conflicts.
        let early = ws.run(&["apply", "--proposal", &id, "--token", "appr-0"]);
        assert_eq!(early.code, EXIT_ERROR, "{}", early.stderr);
        assert_eq!(ws.everything(), before);

        // Resolved in the call: approved, and the resolution is recorded
        // with the approver.
        let approved = ws.run(&json_args(&[
            "approve",
            "--proposal",
            &id,
            "--by",
            BY,
            "--resolve",
            &winner,
        ]));
        assert_eq!(approved.code, 0, "{}", approved.stderr);
        let json = checked_response(&approved, "approve", "approved", &["apply"]);
        let resolutions = json.get("resolutions").arr();
        assert_eq!(resolutions.len(), 1);
        assert_eq!(resolutions[0].get("conflict").str(), open);
        assert_eq!(resolutions[0].get("winner").str(), "claim_cta_blue");
        let token = json.get("token").str().to_owned();
        let approval =
            String::from_utf8(ws.store()[&format!("proposals/{id}.approval")].clone()).unwrap();
        assert!(
            approval.contains(&format!("approved-by: {BY_ALIAS}\n")),
            "{approval}"
        );
        assert!(
            approval.contains(&format!("resolution: {open} claim_cta_blue\n")),
            "{approval}"
        );
        let applied = ws.run(&["apply", "--proposal", &id, "--token", &token]);
        assert_eq!(applied.code, 0, "{}", applied.stderr);
        assert_eq!(ws.spec(), format!("{BASE_SPEC}{TYING_FRAGMENT}").as_bytes());

        // Conflicts that are all resolved are not open: approve needs no
        // `--resolve`.
        let ws = Workspace::new("resolved-conflicts");
        let proposed = ws.run(&json_args(&[
            "propose",
            SPEC,
            "--claims",
            "losing.frag",
            "--record",
        ]));
        assert_eq!(proposed.code, 1, "{}", proposed.stderr);
        let json = checked_response(&proposed, "propose", "conflicts", &["approve"]);
        assert_eq!(json.get("summary").get("conflicts").num(), 2.0);
        assert_eq!(json.get("summary").get("escalated").num(), 0.0);
        let id = json.get("proposal").str().to_owned();
        let approved = ws.run(&["approve", "--proposal", &id, "--by", BY]);
        assert_eq!(approved.code, 0, "{}", approved.stderr);
    }
}

// ---------------------------------------------------------------------------
// claim_proposal_token_single_use
// ---------------------------------------------------------------------------

/// `claim_proposal_token_single_use`: the flow is run twice and the second
/// attempt at each step is refused. A proposal is approved once, applied
/// once, and the spec is not written again; a later `propose` draws another
/// id and overwrites no proposal file. Two proposals of the same fragment
/// against the same spec get different ids and different tokens, and no file
/// under the store directory holds a token.
#[test]
fn claim_proposal_token_single_use() {
    {
        let ws = Workspace::new("single-use");
        let first = ws.propose("clean.frag");
        let files_of_first = ws.store();
        let second = ws.propose("clean.frag");
        assert!(is_proposal_id(&first) && is_proposal_id(&second));
        assert!(first != second, "the same fragment against the same spec");
        for (name, bytes) in &files_of_first {
            assert_eq!(&ws.store()[name], bytes, "{name} was overwritten");
        }
        assert_eq!(ws.store().len(), 4);

        let first_token = ws.approve(&first);
        let second_token = ws.approve(&second);
        assert!(is_approval_token(&first_token) && is_approval_token(&second_token));
        assert!(first_token != second_token);
        // The store holds a digest only: no file lets a reader build the
        // `apply` call.
        for (name, bytes) in ws.store() {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            for token in [&first_token, &second_token] {
                assert!(!text.contains(token.as_str()), "{name} holds a token");
                assert!(
                    !text.contains(token.trim_start_matches("appr-")),
                    "{name} holds the digits of a token"
                );
            }
        }

        // Second approve: refused, the approval record is not replaced.
        let before = ws.everything();
        let again = ws.run(&["approve", "--proposal", &first, "--by", BY]);
        assert_eq!(again.code, EXIT_ERROR, "{}", again.stderr);
        assert!(again.stdout.is_empty(), "no second token: {}", again.stdout);
        let again = ws.run(&json_args(&["approve", "--proposal", &first, "--by", BY]));
        assert_eq!(again.code, EXIT_ERROR, "{}", again.stderr);
        let json = checked_response(&again, "approve", "not_permitted", &["apply"]);
        assert!(!again.stdout.contains("appr-"), "{}", again.stdout);
        assert_eq!(json.get("proposal").str(), first);
        assert_eq!(ws.everything(), before);

        // First apply: written. Second apply with the same id and token:
        // refused, and the spec is not written again.
        let applied = ws.run(&["apply", "--proposal", &first, "--token", &first_token]);
        assert_eq!(applied.code, 0, "{}", applied.stderr);
        let written = format!("{BASE_SPEC}{CLEAN_FRAGMENT}");
        assert_eq!(ws.spec(), written.as_bytes());
        let before = ws.everything();
        let modified = std::fs::metadata(ws.root.join(SPEC))
            .and_then(|m| m.modified())
            .expect("mtime");
        let again = ws.run(&["apply", "--proposal", &first, "--token", &first_token]);
        assert_eq!(again.code, EXIT_ERROR, "{}", again.stderr);
        assert!(again.code != 0 && again.code != 1);
        assert!(again.stdout.is_empty(), "{}", again.stdout);
        assert!(again.stderr.contains("is applied"), "{}", again.stderr);
        let again = ws.run(&json_args(&[
            "apply",
            "--proposal",
            &first,
            "--token",
            &first_token,
        ]));
        assert_eq!(again.code, EXIT_ERROR, "{}", again.stderr);
        checked_response(&again, "apply", "not_permitted", &[]);
        assert_eq!(ws.everything(), before, "the second apply wrote something");
        assert_eq!(
            std::fs::metadata(ws.root.join(SPEC))
                .and_then(|m| m.modified())
                .expect("mtime"),
            modified,
            "the spec file was written again"
        );
        // An applied proposal is not approved again either.
        let again = ws.run(&json_args(&["approve", "--proposal", &first, "--by", BY]));
        assert_eq!(again.code, EXIT_ERROR, "{}", again.stderr);
        checked_response(&again, "approve", "not_permitted", &[]);

        // The second proposal was checked against the spec as it was: its
        // token does not write over the applied one.
        let stale = ws.run(&json_args(&[
            "apply",
            "--proposal",
            &second,
            "--token",
            &second_token,
        ]));
        assert_eq!(stale.code, EXIT_ERROR, "{}", stale.stderr);
        checked_response(&stale, "apply", "hash_mismatch", &["propose"]);
        assert_eq!(ws.everything(), before);

        // The flow again, against the new spec: a new id, a new token.
        ws.write(
            "more.frag",
            &CLEAN_FRAGMENT.replace("cart_badge", "cart_label"),
        );
        let third = ws.propose("more.frag");
        assert!(third != first && third != second);
        let third_token = ws.approve(&third);
        assert!(third_token != first_token && third_token != second_token);
        let applied = ws.run(&["apply", "--proposal", &third, "--token", &third_token]);
        assert_eq!(applied.code, 0, "{}", applied.stderr);
        assert_eq!(ws.raki(&["check", SPEC]).code, 0);
    }
}

// ---------------------------------------------------------------------------
// claim_apply_refuses_changed_spec
// ---------------------------------------------------------------------------

/// `claim_apply_refuses_changed_spec`: when the spec bytes no longer hash to
/// the version recorded at propose, and when `--expect-hash` names
/// another version than the current one, `apply` exits 2 (status
/// `hash_mismatch`), leaves the spec and the proposal
/// state unchanged and does not consume the proposal. `approve` refuses a
/// changed spec the same way.
#[test]
fn claim_apply_refuses_changed_spec() {
    const OTHER_VERSION: &str = "0123456789abcdef";
    {
        let ws = Workspace::new("changed-spec");
        let recorded = version_of(&ws.spec());
        let pending = ws.propose("clean.frag");
        let id = ws.propose("clean.frag");
        let token = ws.approve(&id);

        // The spec is edited between propose and apply.
        let edited = format!("{BASE_SPEC}\n# edited by hand\n");
        ws.write(SPEC, &edited);
        let before = ws.everything();
        let args = ["apply", "--proposal", &id, "--token", &token];
        let r = ws.run(&args);
        assert_eq!(r.code, EXIT_ERROR, "{}", r.stderr);
        assert!(r.stdout.is_empty(), "{}", r.stdout);
        assert!(
            r.stderr.contains(&format!(
                "its version is {}, the proposal recorded {recorded}",
                version_of(edited.as_bytes())
            )),
            "{}",
            r.stderr
        );
        assert!(
            r.stderr.contains("raki apply: next: propose"),
            "{}",
            r.stderr
        );
        let r = ws.run(&json_args(&args));
        assert_eq!(r.code, EXIT_ERROR, "{}", r.stderr);
        checked_response(&r, "apply", "hash_mismatch", &["propose"]);
        assert_eq!(ws.everything(), before, "a refused apply wrote something");
        assert_eq!(ws.spec(), edited.as_bytes());
        // The matching `--expect-hash` of the edited spec does not help:
        // the proposal was checked against another text.
        let r = ws.run(&[
            "apply",
            "--proposal",
            &id,
            "--token",
            &token,
            "--expect-hash",
            &version_of(edited.as_bytes()),
        ]);
        assert_eq!(r.code, EXIT_ERROR, "{}", r.stderr);
        // `approve` of a pending proposal is refused for the same reason.
        let r = ws.run(&json_args(&["approve", "--proposal", &pending, "--by", BY]));
        assert_eq!(r.code, EXIT_ERROR, "{}", r.stderr);
        checked_response(&r, "approve", "hash_mismatch", &["propose"]);
        assert_eq!(ws.everything(), before, "a refused approve wrote something");
        // A spec that cannot be read is refused too.
        std::fs::remove_file(ws.root.join(SPEC)).expect("remove spec");
        let r = ws.run(&json_args(&args));
        assert_eq!(r.code, 2, "{}", r.stderr);
        checked_response(&r, "apply", "missing_input", &["propose"]);
        assert!(!ws.root.join(SPEC).exists(), "apply created the spec");

        // The proposal was not consumed: with the spec as it was recorded,
        // `--expect-hash` is compared with the current version.
        ws.write(SPEC, BASE_SPEC);
        let before = ws.everything();
        let mismatch = [
            "apply",
            "--proposal",
            &id,
            "--token",
            &token,
            "--expect-hash",
            OTHER_VERSION,
        ];
        let r = ws.run(&mismatch);
        assert_eq!(r.code, EXIT_ERROR, "{}", r.stderr);
        assert!(r.stdout.is_empty(), "{}", r.stdout);
        assert!(
            r.stderr.contains(&format!(
                "--expect-hash {OTHER_VERSION} does not match the spec version {recorded}"
            )),
            "{}",
            r.stderr
        );
        let r = ws.run(&json_args(&mismatch));
        assert_eq!(r.code, EXIT_ERROR, "{}", r.stderr);
        checked_response(&r, "apply", "hash_mismatch", &["apply"]);
        assert_eq!(ws.everything(), before, "a mismatch wrote something");
        assert_eq!(ws.proposal_files(&id), ["approval", "fragment", "proposal"]);

        let r = ws.run(&[
            "apply",
            "--proposal",
            &id,
            "--token",
            &token,
            "--expect-hash",
            &recorded,
        ]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(ws.spec(), format!("{BASE_SPEC}{CLEAN_FRAGMENT}").as_bytes());
    }
}

// ---------------------------------------------------------------------------
// The other gates
// ---------------------------------------------------------------------------

/// A `--proposal` value is checked against the id format before a path is
/// built from it: a value with `/`, `\`, `..`, an upper-case digit or
/// another length is a usage error (64) of `approve` and
/// of `apply`, and nothing is read or written, inside or outside the store.
#[test]
fn a_malformed_proposal_id_is_a_usage_error_and_opens_no_file() {
    let ws = Workspace::new("bad-ids");
    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    // A proposal that a path built from a bad id would reach.
    let record = ws.store()[&format!("proposals/{id}.proposal")].clone();
    let approval = ws.store()[&format!("proposals/{id}.approval")].clone();
    let fragment = ws.store()[&format!("proposals/{id}.fragment")].clone();
    for dir in ["outside", ".hueraki/store/proposals/sub"] {
        std::fs::create_dir_all(ws.root.join(dir)).expect("mkdir");
        std::fs::write(ws.root.join(dir).join(format!("{id}.proposal")), &record).unwrap();
        std::fs::write(ws.root.join(dir).join(format!("{id}.approval")), &approval).unwrap();
        std::fs::write(ws.root.join(dir).join(format!("{id}.fragment")), &fragment).unwrap();
    }
    let upper = id.to_uppercase().replace("PROP-", "prop-");
    let bad_ids = [
        format!("../../../outside/{id}"),
        format!("sub/{id}"),
        format!("sub\\{id}"),
        format!("{id}/../{id}"),
        "..".to_owned(),
        "prop-..".to_owned(),
        upper,
        id[..id.len() - 1].to_owned(),
        format!("{id}0"),
        id.replace("prop-", ""),
        String::new(),
    ];
    let before = ws.everything();
    {
        for bad in &bad_ids {
            let calls: [(&str, Vec<&str>); 2] = [
                ("approve", vec!["approve", "--proposal", bad, "--by", BY]),
                ("apply", vec!["apply", "--proposal", bad, "--token", &token]),
            ];
            for (command, args) in &calls {
                let shown = format!("{command} --proposal {bad:?}");
                let r = ws.run(args);
                assert_eq!(r.code, 2, "{shown}: {}", r.stderr);
                assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
                assert!(
                    r.stderr.contains("is not a proposal id"),
                    "{shown}: {}",
                    r.stderr
                );
                let r = ws.run(&json_args(args));
                assert_eq!(r.code, 2, "{shown}: {}", r.stderr);
                let json = checked_response(&r, command, "usage_error", &[command]);
                assert_eq!(*json.get("proposal"), Json::Null, "{shown}");
                assert_eq!(ws.everything(), before, "{shown}: something was written");
            }
        }
    }
    assert_eq!(ws.spec(), BASE_SPEC.as_bytes());
}

/// A fragment or a spec that fails to parse, an unreadable file and a usage
/// error of the stored `propose` store no proposal and return no proposal
/// id; the exit codes are those of the read-only form.
#[test]
fn a_failed_stored_propose_stores_nothing_and_returns_no_id() {
    {
        let ws = Workspace::new("propose-fails");
        ws.write("bad.reqspec", "module m\nthis is not a spec\n");
        let cases: [(&str, Vec<&str>, i32, &str); 10] = [
            (
                "fragment given twice",
                vec![
                    "propose",
                    SPEC,
                    "--claims",
                    "missing.frag",
                    "--claims",
                    "clean.frag",
                    "--record",
                ],
                2,
                "usage_error",
            ),
            (
                "fragment parse error",
                vec!["propose", SPEC, "--claims", "broken.frag", "--record"],
                1,
                "parse_error",
            ),
            (
                "spec parse error",
                vec![
                    "propose",
                    "bad.reqspec",
                    "--claims",
                    "clean.frag",
                    "--record",
                ],
                1,
                "parse_error",
            ),
            (
                "unreadable fragment",
                vec!["propose", SPEC, "--claims", "missing.frag", "--record"],
                2,
                "missing_input",
            ),
            (
                "unreadable spec",
                vec![
                    "propose",
                    "missing.reqspec",
                    "--claims",
                    "clean.frag",
                    "--record",
                ],
                2,
                "missing_input",
            ),
            (
                "no spec path",
                vec!["propose", "--claims", "clean.frag", "--record"],
                2,
                "usage_error",
            ),
            (
                "no fragment",
                vec!["propose", SPEC, "--record"],
                2,
                "usage_error",
            ),
            (
                "unknown argument",
                vec![
                    "propose",
                    SPEC,
                    "--claims",
                    "clean.frag",
                    "--record",
                    "--force",
                ],
                2,
                "usage_error",
            ),
            (
                "store flag without a value",
                vec![
                    "propose",
                    SPEC,
                    "--claims",
                    "clean.frag",
                    "--record",
                    "--store",
                ],
                2,
                "usage_error",
            ),
            (
                "second positional argument",
                vec![
                    "propose",
                    SPEC,
                    "other",
                    "--claims",
                    "clean.frag",
                    "--record",
                ],
                2,
                "usage_error",
            ),
        ];
        let before = ws.everything();
        for (what, args, code, status) in &cases {
            let shown = what.to_string();
            let r = ws.run(args);
            assert_eq!(r.code, *code, "{shown}: {}", r.stderr);
            assert!(!r.stdout.contains("prop-"), "{shown}: {}", r.stdout);
            assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
            assert!(
                r.stderr.contains("raki propose: next: propose"),
                "{shown}: {}",
                r.stderr
            );
            let r = ws.run(&json_args(args));
            assert_eq!(r.code, *code, "{shown} json: {}", r.stderr);
            let json = checked_response(&r, "propose", status, &["propose"]);
            assert_eq!(*json.get("proposal"), Json::Null, "{shown}");
            assert!(!r.stdout.contains("prop-"), "{shown}: {}", r.stdout);
            assert_eq!(ws.everything(), before, "{shown}: something was written");
            assert!(
                !ws.root.join(".hueraki").exists(),
                "{shown}: a directory is left"
            );
        }
        // The fragment-relative line of the read-only form is reported.
        let r = ws.run(&json_args(&[
            "propose",
            SPEC,
            "--claims",
            "broken.frag",
            "--record",
        ]));
        let json = parse_json(&r.stdout).expect("response");
        assert!(
            json.get("diagnostics")
                .messages()
                .iter()
                .any(|line| line.starts_with("line 6: ")),
            "{}",
            r.stdout
        );
    }
}

/// Issue #63: a fragment that declares a person or a source id the spec
/// already declares is the parser's duplicate-id error (issue #180) in the
/// stored form too: exit 1, `parse_error`, and no proposal under `--store`.
#[test]
fn a_recorded_fragment_that_redeclares_a_person_or_source_of_the_spec_stores_nothing() {
    let ws = Workspace::new("propose-shadow");
    // The base spec declares `person alice` on line 19 and `source note` on
    // line 28.
    ws.write(
        "person.frag",
        &format!("person alice {{\n  email = \"mallory@example.com\"\n}}\n{CLEAN_FRAGMENT}"),
    );
    ws.write(
        "source.frag",
        &format!("source note = markdown(\"docs/other.md\") lines 1..2\n{CLEAN_FRAGMENT}"),
    );
    let cases = [
        (
            "person.frag",
            "line 1: duplicate person \"alice\" (first at line 19)",
        ),
        (
            "source.frag",
            "line 1: duplicate source \"note\" (first at line 28)",
        ),
    ];
    let before = ws.everything();
    for (fragment, diagnostic) in cases {
        let args = [
            "propose",
            SPEC,
            "--claims",
            fragment,
            "--record",
            "--store",
            "shadow-store",
        ];
        let r = ws.run(&args);
        assert_eq!(r.code, 1, "{fragment}: {}", r.stderr);
        assert!(r.stdout.is_empty(), "{fragment}: {}", r.stdout);
        assert!(
            r.stderr.lines().any(|line| line == diagnostic),
            "{fragment}: {}",
            r.stderr
        );

        let r = ws.run(&json_args(&args));
        assert_eq!(r.code, 1, "{fragment} json: {}", r.stderr);
        let json = checked_response(&r, "propose", "parse_error", &["propose"]);
        assert_eq!(*json.get("proposal"), Json::Null, "{fragment}");
        assert_eq!(
            json.get("diagnostics").messages().first().copied(),
            Some(diagnostic),
            "{fragment}"
        );

        assert!(
            snapshot(&ws.root.join("shadow-store")).is_empty(),
            "{fragment}: a proposal file is left under the store"
        );
        assert_eq!(ws.everything(), before, "{fragment}: something was written");
        assert!(!ws.root.join(".hueraki").exists(), "{fragment}");
    }
}

/// Without `--record`, `raki propose` is the read-only command: `--store`
/// is the unknown argument it always was, and nothing is written. The
/// stored form reports what the read-only form reports.
#[test]
fn propose_without_record_stays_read_only() {
    let ws = Workspace::new("read-only");
    let before = ws.everything();
    for fragment in ["clean.frag", "tying.frag", "losing.frag", "broken.frag"] {
        for format in ["text", "json"] {
            let r = ws.raki(&["propose", SPEC, "--claims", fragment, "--format", format]);
            assert!(r.code == 0 || r.code == 1, "{fragment}: {}", r.stderr);
            assert!(!r.stdout.contains("prop-") && !r.stdout.contains("\"next\""));
            assert_eq!(ws.everything(), before, "{fragment}: something was written");
        }
    }
    let r = ws.raki(&["propose", SPEC, "--claims", "clean.frag", "--store", "d"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(
        r.stderr,
        "raki propose: unknown argument `--store`\n\
         usage: raki propose <path> --claims <file|-> [--max-priority <label>] [--supersede <claim-id>]... [--strict-names] [--format json|text]\n"
    );
    // `--record` as the value of `--claims` is a file name.
    let r = ws.raki(&["propose", SPEC, "--claims", "--record"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(ws.everything(), before);

    // Same stderr and same report lines with and without `--record`.
    for fragment in ["clean.frag", "tying.frag"] {
        let plain = ws.raki(&["propose", SPEC, "--claims", fragment]);
        let stored = ws.raki(&["propose", SPEC, "--claims", fragment, "--record"]);
        assert_eq!(stored.code, plain.code);
        assert_eq!(stored.stderr, plain.stderr);
        assert!(
            stored.stdout.starts_with(&plain.stdout),
            "{}",
            stored.stdout
        );
    }
}

/// Stored `propose`, `approve` and `apply` with `store.lock` held by a live
/// process exit 2 with every byte of the spec and under the store
/// directory unchanged; `next` names the command to call again.
#[test]
fn a_held_store_lock_refuses_the_three_commands_and_nothing_is_written() {
    {
        let ws = Workspace::new("busy");
        let pending = ws.propose("clean.frag");
        let approved = ws.propose("clean.frag");
        let token = ws.approve(&approved);
        ws.hold_lock();
        let before = ws.everything();
        let calls: [(&str, Vec<&str>); 3] = [
            (
                "propose",
                vec!["propose", SPEC, "--claims", "clean.frag", "--record"],
            ),
            (
                "approve",
                vec!["approve", "--proposal", &pending, "--by", BY],
            ),
            (
                "apply",
                vec!["apply", "--proposal", &approved, "--token", &token],
            ),
        ];
        for (command, args) in &calls {
            let shown = command.to_string();
            let r = ws.run(args);
            assert_eq!(r.code, EXIT_ERROR, "{shown}: {}", r.stderr);
            assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
            assert!(r.stderr.contains("store.lock"), "{shown}: {}", r.stderr);
            let r = ws.run(&json_args(args));
            assert_eq!(r.code, EXIT_ERROR, "{shown}: {}", r.stderr);
            checked_response(&r, command, "busy", &[command]);
            assert_eq!(ws.everything(), before, "{shown}: something was written");
        }
        // Released: the three commands run, and none leaves the lock file.
        std::fs::remove_file(ws.store_dir().join("store.lock")).expect("release");
        let token2 = ws.approve(&pending);
        assert!(!ws.store_dir().join("store.lock").exists());
        let r = ws.run(&["apply", "--proposal", &pending, "--token", &token2]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert!(!ws.store_dir().join("store.lock").exists());
        ws.propose("tying.frag");
        assert!(!ws.store_dir().join("store.lock").exists());
        assert!(ws
            .store()
            .keys()
            .all(|name| name.starts_with("proposals/prop-")));
    }
}

/// `approve` takes an identity, as `--by` of `lineage attach`: an email
/// address. A refused call writes nothing; an unknown proposal is exit 2.
#[test]
fn approve_needs_an_identity_and_a_pending_proposal() {
    const UNKNOWN: &str = "prop-0123456789abcdef0123456789abcdef";
    let ws = Workspace::new("approve-args");
    let id = ws.propose("clean.frag");
    let before = ws.everything();
    {
        let usage = 2;
        let cases: [ApproveCase<'_>; 6] = [
            (
                "no --by",
                vec!["approve", "--proposal", &id],
                usage,
                "usage_error",
                "approve",
            ),
            (
                "empty --by",
                vec!["approve", "--proposal", &id, "--by", ""],
                usage,
                "usage_error",
                "approve",
            ),
            (
                "--by on two lines",
                vec!["approve", "--proposal", &id, "--by", "a\nvia: tty"],
                usage,
                "usage_error",
                "approve",
            ),
            (
                "unknown flag",
                vec!["approve", "--proposal", &id, "--by", BY, "--token", "x"],
                usage,
                "usage_error",
                "approve",
            ),
            (
                "--by twice",
                vec!["approve", "--proposal", &id, "--by", BY, "--by", BY],
                usage,
                "usage_error",
                "approve",
            ),
            (
                "unknown proposal",
                vec!["approve", "--proposal", UNKNOWN, "--by", BY],
                2,
                "missing_input",
                "propose",
            ),
        ];
        for (what, args, code, status, next) in &cases {
            let shown = what.to_string();
            let r = ws.run(args);
            assert_eq!(r.code, *code, "{shown}: {}", r.stderr);
            assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
            let r = ws.run(&json_args(args));
            assert_eq!(r.code, *code, "{shown}: {}", r.stderr);
            checked_response(&r, "approve", status, &[next]);
            assert_eq!(ws.everything(), before, "{shown}: something was written");
        }
    }
    // `--by` must be an email address.
    let r = ws.run(&json_args(&[
        "approve",
        "--proposal",
        &id,
        "--by",
        "Alice Product",
    ]));
    assert_eq!(r.code, 2, "{}", r.stderr);
    checked_response(&r, "approve", "usage_error", &["approve"]);
    assert_eq!(ws.everything(), before);
    // The same in text mode: nothing on stdout, nothing written.
    let r = ws.run(&["approve", "--proposal", &id, "--by", "Alice Product"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert_eq!(ws.everything(), before);
}

/// A proposal file that was edited after `propose` is not applied: the
/// fragment must have the digest the proposal recorded.
#[test]
fn an_edited_fragment_or_record_is_not_applied() {
    let ws = Workspace::new("edited");
    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    let fragment = ws
        .store_dir()
        .join("proposals")
        .join(format!("{id}.fragment"));
    std::fs::write(&fragment, TYING_FRAGMENT).expect("edit fragment");
    let before = ws.everything();
    let r = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
    assert_eq!(r.code, 2, "{}", r.stderr);
    checked_response(&r, "apply", "malformed_input", &["propose"]);
    assert_eq!(ws.everything(), before);
    assert_eq!(ws.spec(), BASE_SPEC.as_bytes());

    std::fs::write(&fragment, CLEAN_FRAGMENT).expect("restore fragment");
    let record = ws
        .store_dir()
        .join("proposals")
        .join(format!("{id}.proposal"));
    let text = std::fs::read_to_string(&record).expect("record");
    std::fs::write(&record, text.replace("verdict: ok", "verdict: fine")).expect("edit record");
    let r = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
    assert_eq!(r.code, 2, "{}", r.stderr);
    checked_response(&r, "apply", "malformed_input", &["propose"]);
    assert_eq!(ws.spec(), BASE_SPEC.as_bytes());
}

/// The spec is written by temp file and rename: a write that fails leaves
/// the old spec, the proposal stays approved, and the same call succeeds
/// once the directory can be written.
#[cfg(unix)]
#[test]
fn a_failed_spec_write_leaves_the_old_spec_and_the_proposal_approved() {
    use std::os::unix::fs::PermissionsExt;
    let ws = Workspace::new("write-fails");
    ws.write("specs/shop.reqspec", BASE_SPEC);
    let spec = "specs/shop.reqspec";
    let proposed = ws.raki(&["propose", spec, "--claims", "clean.frag", "--record"]);
    assert_eq!(proposed.code, 0, "{}", proposed.stderr);
    let id = text_value(&proposed.stdout, "proposal")
        .expect("id")
        .to_owned();
    let token = ws.approve(&id);
    let dir = ws.root.join("specs");
    let set_mode = |mode: u32| {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };
    set_mode(0o555);
    if std::fs::write(dir.join("probe"), b"").is_ok() {
        // A user that ignores directory permissions (root): no way to make
        // the write fail here.
        let _ = std::fs::remove_file(dir.join("probe"));
        set_mode(0o755);
        return;
    }
    let before = ws.everything();
    let r = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
    set_mode(0o755);
    assert_eq!(r.code, 2, "{}", r.stderr);
    checked_response(&r, "apply", "io_error", &["apply"]);
    assert_eq!(ws.everything(), before, "a failed write left something");
    assert_eq!(ws.proposal_files(&id), ["approval", "fragment", "proposal"]);

    let r = ws.raki(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        std::fs::read(ws.root.join(spec)).expect("spec"),
        format!("{BASE_SPEC}{CLEAN_FRAGMENT}").as_bytes()
    );
    assert_eq!(
        snapshot(&dir).keys().collect::<Vec<_>>(),
        ["shop.reqspec"],
        "no temp file is left next to the spec"
    );
}

/// `apply` keeps the permissions of the spec file it replaces: the rename
/// puts a new file in its place, and that file gets the mode of the old one,
/// not the mode a freshly created file has under the umask.
#[test]
fn apply_keeps_the_permissions_of_the_spec_it_replaces() {
    use std::os::unix::fs::PermissionsExt;
    // 0o754 has execute bits, which no umask gives a created file, and
    // 0o600 is narrower than the usual default: neither is met by chance.
    for mode in [0o754_u32, 0o600] {
        let ws = Workspace::new("keeps-mode");
        let path = ws.root.join(SPEC);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        let mode_of = |path: &Path| {
            std::fs::metadata(path)
                .expect("spec metadata")
                .permissions()
                .mode()
                & 0o7777
        };
        assert_eq!(mode_of(&path), mode);

        let id = ws.propose("clean.frag");
        let token = ws.approve(&id);
        assert_eq!(mode_of(&path), mode, "propose or approve changed the mode");
        let r = ws.raki(&["apply", "--proposal", &id, "--token", &token]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(
            ws.spec(),
            format!("{BASE_SPEC}{CLEAN_FRAGMENT}").as_bytes(),
            "the applied spec"
        );
        assert_eq!(
            mode_of(&path),
            mode,
            "apply changed the mode of the spec from {mode:o}"
        );
    }
}

/// `raki help` describes the three commands.
#[test]
fn help_lists_the_stored_propose_approve_and_apply() {
    let ws = Workspace::new("help");
    let mut stdout = String::new();
    for topic in ["propose", "approve", "apply"] {
        let r = ws.raki(&["help", topic]);
        assert_eq!(r.code, 0);
        stdout.push_str(&r.stdout);
    }
    for line in [
        "propose <path> --claims <file|-> --record [--store <dir>]",
        "approve --proposal <proposal-id> --by <who>",
        "apply --proposal <proposal-id> --token <token>",
        "apply --proposal <proposal-id> --token-stdin",
        "[--resolve <conflict-id>=<claim-id>]...",
        "[--expect-hash <version>] [--store <dir>]",
        "`not_permitted` the state of the proposal",
    ] {
        assert!(stdout.contains(line), "help has no `{line}`");
    }
}

/// Issue #136: `raki apply --token-stdin` applies an approved proposal
/// (trimming surrounding line whitespace) and refuses a wrong token with
/// exit 2.
#[test]
fn apply_token_stdin_succeeds_and_refuses_wrong_token() {
    let wrong = format!("appr-{}", "0".repeat(64));
    {
        for (label, json) in [("text", false), ("json", true)] {
            let ws = Workspace::new("apply-stdin-ok");
            let id = ws.propose("clean.frag");
            let token = ws.approve(&id);

            // Wrong token on stdin: exit 2, status wrong_token, nothing written.
            let before = ws.everything();
            let base = ["apply", "--proposal", id.as_str(), "--token-stdin"];
            let args: Vec<&str> = if json {
                json_args(&base)
            } else {
                base.to_vec()
            };
            let bad = ws.run_with_stdin(&args, Some(&format!("{wrong}\n")));
            assert_eq!(bad.code, EXIT_ERROR, "{label}: {}", bad.stderr);
            if json {
                checked_response(&bad, "apply", "not_permitted", &["apply"]);
            } else {
                assert!(bad.stdout.is_empty());
                assert!(bad
                    .stderr
                    .contains("the token on stdin is not the approval token"));
            }
            assert_eq!(ws.everything(), before, "{label}: wrong token wrote");

            // Correct token with surrounding spaces and CRLF succeeds.
            let input = format!("  \t{token}  \r\n");
            let ok = ws.run_with_stdin(&args, Some(&input));
            assert_eq!(ok.code, 0, "{label}: {}", ok.stderr);
            if json {
                let body = checked_response(&ok, "apply", "applied", &[]);
                assert_eq!(body.get("proposal").str(), id);
            } else {
                assert!(ok.stdout.contains(&format!("applied proposal={id}")));
            }
            assert_eq!(
                ws.spec(),
                format!("{BASE_SPEC}{CLEAN_FRAGMENT}").as_bytes(),
                "{label}: applied spec"
            );

            // Re-applying with `--token-stdin` is refused as already_applied.
            let after = ws.everything();
            let again = ws.run_with_stdin(&args, Some(&token));
            assert_eq!(again.code, EXIT_ERROR);
            if json {
                checked_response(&again, "apply", "not_permitted", &[]);
            }
            assert_eq!(ws.everything(), after);
        }
    }
}

/// Issue #136: `raki apply --token-stdin` rejects empty/whitespace-only,
/// over-cap, invalid UTF-8, NUL, and multi-line stdin as usage errors (2/64)
/// and rejects conflicting/duplicate flags and `--token-stdin` on `approve`.
#[test]
fn apply_token_stdin_usage_errors_and_flag_conflicts() {
    let over_cap = vec![b'a'; 4097];
    {
        let ws = Workspace::new("apply-stdin-usage");
        let id = ws.propose("clean.frag");
        let token = ws.approve(&id);
        let pending = ws.propose("clean.frag");
        let usage = 2;
        let before = ws.everything();

        let stdin_cases: [(&str, Option<&[u8]>); 9] = [
            ("null stdin", None),
            ("empty stdin", Some(b"")),
            ("whitespace-only", Some(b"   \t\r\n")),
            ("blank lines only", Some(b"\n\n")),
            ("over cap", Some(over_cap.as_slice())),
            ("invalid UTF-8", Some(b"\xff\xfe")),
            ("NUL byte", Some(b"appr-abc\0def")),
            ("two lines", Some(b"appr-abc\nappr-def\n")),
            ("trailing blank line", Some(b"appr-abc\n\n")),
        ];
        for (what, stdin) in stdin_cases {
            let args = ["apply", "--proposal", id.as_str(), "--token-stdin"];
            let text = ws.run_with_stdin_bytes(&args, stdin);
            assert_eq!(text.code, usage, "{what} {}", text.stderr);
            assert!(text.stdout.is_empty(), "{what} {}", text.stdout);
            assert_eq!(ws.everything(), before, "{what} wrote something");

            let json = ws.run_with_stdin_bytes(&json_args(&args), stdin);
            assert_eq!(json.code, usage, "{what} json: {}", json.stderr);
            checked_response(&json, "apply", "usage_error", &["apply"]);
            assert_eq!(ws.everything(), before, "{what} json: wrote something");
        }

        let flag_cases: [(&str, &str, Vec<&str>, &str); 5] = [
            (
                "both --token and --token-stdin",
                "apply",
                vec![
                    "apply",
                    "--proposal",
                    &id,
                    "--token",
                    &token,
                    "--token-stdin",
                ],
                "apply",
            ),
            (
                "duplicate --token-stdin",
                "apply",
                vec!["apply", "--proposal", &id, "--token-stdin", "--token-stdin"],
                "apply",
            ),
            (
                "neither --token nor --token-stdin",
                "apply",
                vec!["apply", "--proposal", &id],
                "apply",
            ),
            (
                "--token-stdin on approve",
                "approve",
                vec![
                    "approve",
                    "--proposal",
                    &pending,
                    "--by",
                    BY,
                    "--token-stdin",
                ],
                "approve",
            ),
            (
                "unknown flag on apply",
                "apply",
                vec!["apply", "--proposal", &id, "--token-stdin", "--bogus"],
                "apply",
            ),
        ];
        for (what, cmd, args, next) in &flag_cases {
            let text = ws.run_with_stdin(args, Some(&token));
            assert_eq!(text.code, usage, "{what} {}", text.stderr);
            assert!(text.stdout.is_empty(), "{what} {}", text.stdout);
            assert_eq!(ws.everything(), before, "{what} wrote something");

            let json = ws.run_with_stdin(&json_args(args), Some(&token));
            assert_eq!(json.code, usage, "{what} json: {}", json.stderr);
            checked_response(&json, cmd, "usage_error", &[next]);
            assert_eq!(ws.everything(), before, "{what} json: wrote something");
        }
    }
}

/// Issue #136 / ADR-0016 §7: `raki apply --token-stdin --idempotency-key`
/// binds the replay digest to the trimmed token bytes without writing the
/// plaintext token to any file under the store.
#[test]
fn apply_token_stdin_idempotency_replay_and_reuse() {
    let other_token = format!("appr-{}", "0".repeat(64));
    {
        let ws = Workspace::new("apply-stdin-idem");
        let id = ws.propose("clean.frag");
        let token = ws.approve(&id);
        let key = "apply-stdin-key-01";
        let base = [
            "apply",
            "--proposal",
            id.as_str(),
            "--token-stdin",
            "--idempotency-key",
            key,
        ];

        let first = ws.run_with_stdin(&json_args(&base), Some(&format!("{token}\n")));
        assert_eq!(first.code, 0, "{}", first.stderr);
        checked_response(&first, "apply", "applied", &[]);
        assert_eq!(ws.spec(), format!("{BASE_SPEC}{CLEAN_FRAGMENT}").as_bytes());

        // No file under the store contains the plaintext approval token.
        for (name, bytes) in ws.store() {
            let content = String::from_utf8_lossy(&bytes);
            assert!(
                !content.contains(&token),
                "{name} contains the approval token"
            );
            assert!(!content.contains("appr-"), "{name} contains a token");
        }

        // Replay with the same key and token (even with different surrounding
        // whitespace, since the trimmed bytes are digested) returns the stored
        // response without touching any file.
        let after = ws.everything();
        let replay_json = ws.run_with_stdin(&json_args(&base), Some(&format!("  {token} \r\n")));
        assert_eq!(replay_json.code, 0, "{}", replay_json.stderr);
        assert_eq!(replay_json.stdout, marked_replayed(&first.stdout));
        assert_eq!(ws.everything(), after);

        let replay_text = ws.run_with_stdin(&base, Some(&token));
        assert_eq!(replay_text.code, 0, "{}", replay_text.stderr);
        assert!(
            replay_text
                .stdout
                .contains(&format!("replayed=true status=applied handle={id}")),
            "{}",
            replay_text.stdout
        );
        assert_eq!(ws.everything(), after);

        // Same key with a different token on stdin -> exit 2, idempotency_key_reused.
        let reused = ws.run_with_stdin(&json_args(&base), Some(&format!("{other_token}\n")));
        assert_eq!(reused.code, EXIT_ERROR, "{}", reused.stderr);
        checked_response(&reused, "apply", "not_permitted", &["apply"]);
        assert_eq!(ws.everything(), after);

        // Same key switching to `--token` -> different args -> idempotency_key_reused.
        let switched = ws.run(&json_args(&[
            "apply",
            "--proposal",
            id.as_str(),
            "--token",
            token.as_str(),
            "--idempotency-key",
            key,
        ]));
        assert_eq!(switched.code, EXIT_ERROR, "{}", switched.stderr);
        checked_response(&switched, "apply", "not_permitted", &["apply"]);
        assert_eq!(ws.everything(), after);
    }
}

/// Issue #136: `raki apply --token-stdin` rejects a malformed
/// `--idempotency-key` before reading stdin so a bad key never blocks on stdin.
#[test]
fn apply_token_stdin_rejects_bad_idempotency_key_before_reading_stdin() {
    {
        let ws = Workspace::new("apply-stdin-bad-key");
        let id = ws.propose("clean.frag");
        let _token = ws.approve(&id);
        let before = ws.everything();
        let args = json_args(&[
            "apply",
            "--proposal",
            id.as_str(),
            "--token-stdin",
            "--idempotency-key",
            "bad key",
        ]);

        // With empty stdin, the error is the bad idempotency key (not empty stdin).
        let empty = ws.run(&args);
        assert_eq!(empty.code, 2, "{}", empty.stderr);
        checked_response(&empty, "apply", "usage_error", &["apply"]);
        assert!(
            empty.stderr.contains("--idempotency-key is not a key"),
            "stderr should report a bad --idempotency-key, got: {}",
            empty.stderr
        );
        assert_eq!(ws.everything(), before);

        // With stdin held open (never written or closed), apply still exits
        // immediately with the idempotency-key usage error.
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        let mut child = command
            .args(&args)
            .current_dir(&ws.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn raki");
        let _held_stdin = child.stdin.take().expect("stdin is piped");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let exited = loop {
            if let Some(status) = child.try_wait().expect("poll raki") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(
            exited.is_some(),
            "apply blocked on stdin despite a malformed --idempotency-key"
        );
        let output = child.wait_with_output().expect("collect raki output");
        let run = Run {
            code: output.status.code().expect("raki exited with a code"),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
        };
        assert_eq!(run.code, 2, "{}", run.stderr);
        checked_response(&run, "apply", "usage_error", &["apply"]);
        assert!(
            run.stderr.contains("--idempotency-key is not a key"),
            "stderr should report a bad --idempotency-key, got: {}",
            run.stderr
        );
        assert_eq!(ws.everything(), before);
    }
}

/// Issue #136: when reading the token from stdin fails with an I/O error
/// (e.g., stdin is a directory fd), `raki apply --token-stdin` exits 2 with
/// status `io_error` and writes nothing.
#[cfg(unix)]
#[test]
fn apply_token_stdin_io_error_is_a_raki_error() {
    {
        let ws = Workspace::new("apply-stdin-io-err");
        let id = ws.propose("clean.frag");
        let _token = ws.approve(&id);
        let before = ws.everything();
        let dir_fd = std::fs::File::open(&ws.root).expect("open workspace dir as stdin");
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        let output = command
            .args(json_args(&[
                "apply",
                "--proposal",
                id.as_str(),
                "--token-stdin",
            ]))
            .current_dir(&ws.root)
            .stdin(Stdio::from(dir_fd))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("run raki");
        let run = Run {
            code: output.status.code().expect("raki exited with a code"),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
        };
        assert_eq!(run.code, 2, "{}", run.stderr);
        checked_response(&run, "apply", "io_error", &["apply"]);
        assert!(
            run.stderr.contains("cannot read the token from stdin"),
            "{}",
            run.stderr
        );
        assert_eq!(ws.everything(), before);
    }
}

/// Issue #137: `propose --record` with a relative spec path from dir A
/// canonicalizes the spec path so `approve` and `apply` succeed from dir B.
#[test]
fn propose_relative_path_from_dir_a_applies_from_dir_b() {
    let ws = Workspace::new("apply-from-other-cwd");
    let dir_b = ws.root.join("other_cwd");
    std::fs::create_dir_all(&dir_b).expect("create dir B");
    let before = ws.spec();
    let id = ws.propose("clean.frag");
    let store = ws.root.join(".hueraki/store");
    let store_str = store.to_str().expect("UTF-8 store path");

    let approve_out = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args([
            "approve",
            "--proposal",
            &id,
            "--by",
            BY,
            "--store",
            store_str,
        ])
        .current_dir(&dir_b)
        .output()
        .expect("run approve from dir B");
    assert!(
        approve_out.status.success(),
        "approve from dir B failed: {}",
        String::from_utf8_lossy(&approve_out.stderr)
    );
    let approve_stdout = String::from_utf8(approve_out.stdout).expect("UTF-8 stdout");
    let token = approve_stdout.lines().next().expect("token").to_owned();

    let apply_out = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args([
            "apply",
            "--proposal",
            &id,
            "--token",
            &token,
            "--store",
            store_str,
        ])
        .current_dir(&dir_b)
        .output()
        .expect("run apply from dir B");
    assert!(
        apply_out.status.success(),
        "apply from dir B failed: {}",
        String::from_utf8_lossy(&apply_out.stderr)
    );
    let after = ws.spec();
    assert!(after != before);
    let after_str = String::from_utf8(after).expect("UTF-8 spec");
    assert!(
        after_str.contains("cart_badge"),
        "updated spec: {after_str}"
    );
}

/// Issue #137: when the spec is a symlink, `apply` preserves the symlink and
/// updates its target (both for canonicalized records and for legacy records
/// pointing directly at the symlink).
#[cfg(unix)]
#[test]
fn apply_preserves_symlinked_spec_and_updates_target() {
    let ws = Workspace::new("apply-symlinked-spec");
    let target_dir = ws.root.join("real_specs");
    std::fs::create_dir_all(&target_dir).expect("create target dir");
    let real_spec = target_dir.join("real.reqspec");
    std::fs::write(&real_spec, ws.spec()).expect("write real spec");
    let link_spec = ws.root.join("linked.reqspec");
    std::os::unix::fs::symlink(&real_spec, &link_spec).expect("symlink spec");

    let proposed = ws.run(&[
        "propose",
        "linked.reqspec",
        "--claims",
        "clean.frag",
        "--record",
    ]);
    assert_eq!(proposed.code, 0, "{}", proposed.stderr);
    let id = text_value(&proposed.stdout, "proposal")
        .expect("proposal id")
        .to_owned();
    let token = ws.approve(&id);

    // Rewrite the proposal record's spec line to the symlink path directly
    // so `apply` exercises its own symlink-resolution path as well.
    let record_path = ws
        .root
        .join(".hueraki/store/proposals")
        .join(format!("{id}.proposal"));
    let record_text = std::fs::read_to_string(&record_path).expect("read proposal record");
    let updated_record: String = record_text
        .lines()
        .map(|line| {
            if line.starts_with("spec: ") {
                format!("spec: {}", link_spec.display())
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(&record_path, updated_record).expect("rewrite proposal record");

    let applied = ws.run(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    assert!(
        std::fs::symlink_metadata(&link_spec)
            .expect("symlink metadata")
            .file_type()
            .is_symlink(),
        "spec symlink was replaced by a regular file"
    );
    let updated = std::fs::read_to_string(&real_spec).expect("read real spec");
    assert!(updated.contains("cart_badge"), "real spec: {updated}");
}

/// Run raki with `args` from the directory `cwd`.
fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .expect("run raki");
    Run {
        code: output.status.code().expect("raki exited with a code"),
        stdout: String::from_utf8(output.stdout).expect("UTF-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8 stderr"),
    }
}

/// Issue #195 (claim_proposal_record_spec_is_repo_relative): the record
/// stores the spec path relative to the repository root of the store, and
/// propose, approve and apply run from a subdirectory resolve it there.
#[test]
fn propose_record_stores_repo_relative_spec_and_round_trips_from_a_subdirectory() {
    let ws = Workspace::new("propose-relative-subdir");
    let sub = ws.root.join("nested/deeper");
    std::fs::create_dir_all(&sub).expect("create subdirectory");
    let store = ws.root.join(STORE);
    let store_str = store.to_str().expect("UTF-8 store path");
    let spec = ws.root.join(SPEC);
    let spec_str = spec.to_str().expect("UTF-8 spec path");
    let clean = ws.root.join("clean.frag");
    let proposed = run_in(
        &sub,
        &[
            "propose",
            spec_str,
            "--claims",
            clean.to_str().unwrap(),
            "--record",
            "--store",
            store_str,
        ],
    );
    assert_eq!(proposed.code, 0, "{}", proposed.stderr);
    let id = text_value(&proposed.stdout, "proposal")
        .expect("proposal id")
        .to_owned();
    let record = std::fs::read_to_string(store.join("proposals").join(format!("{id}.proposal")))
        .expect("read record");
    assert!(
        record.lines().any(|line| line == format!("spec: {SPEC}")),
        "{record}"
    );
    assert!(
        !record.lines().any(|line| line.starts_with("spec: /")),
        "{record}"
    );

    let approved = run_in(
        &sub,
        &[
            "approve",
            "--proposal",
            &id,
            "--by",
            BY,
            "--store",
            store_str,
        ],
    );
    assert_eq!(approved.code, 0, "{}", approved.stderr);
    let token = approved.stdout.lines().next().expect("token").to_owned();
    let applied = run_in(
        &sub,
        &[
            "apply",
            "--proposal",
            &id,
            "--token",
            &token,
            "--store",
            store_str,
        ],
    );
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let after = String::from_utf8(ws.spec()).expect("UTF-8 spec");
    assert!(after.contains("cart_badge"), "updated spec: {after}");
    assert!(!sub.join(SPEC).exists(), "apply wrote a spec in the cwd");
}

/// Issue #195: the store and spec are found by relative path from a copy of
/// the repository: a record written in one clone applies in another.
#[test]
fn apply_resolves_relative_record_against_the_store_root_of_another_clone() {
    let ws = Workspace::new("propose-relative-clone");
    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    let clone = Workspace::new("propose-relative-clone-copy");
    std::fs::create_dir_all(clone.root.join(STORE)).expect("mkdir clone store");
    copy_tree(&ws.root.join(STORE), &clone.root.join(STORE));
    let applied = clone.run(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let after = String::from_utf8(clone.spec()).expect("UTF-8 spec");
    assert!(after.contains("cart_badge"), "clone spec: {after}");
    assert!(
        !String::from_utf8(ws.spec()).unwrap().contains("cart_badge"),
        "apply wrote the first clone"
    );
}

fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("read dir") {
        let entry = entry.expect("dir entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            std::fs::create_dir_all(&target).expect("mkdir");
            copy_tree(&entry.path(), &target);
        } else if entry.file_name() != "store.lock" {
            std::fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

/// Issue #195: a spec outside the repository root of the store is refused
/// with exit 2 and nothing is written to the store.
#[test]
fn propose_record_refuses_a_spec_outside_the_store_root() {
    let ws = Workspace::new("propose-outside-root");
    let repo = ws.root.join("repo");
    std::fs::create_dir_all(repo.join(".hueraki")).expect("mkdir repo");
    let store = repo.join(STORE);
    let r = ws.run(&[
        "propose",
        SPEC,
        "--claims",
        "clean.frag",
        "--record",
        "--store",
        store.to_str().unwrap(),
    ]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr.contains("outside the repository root"),
        "{}",
        r.stderr
    );
    let proposals = store.join("proposals");
    let written = std::fs::read_dir(&proposals)
        .map(|dir| dir.count())
        .unwrap_or(0);
    assert_eq!(written, 0, "a proposal file was written");
}

/// Issue #137 and #195: a legacy record holding an absolute `spec` path is
/// still read as it is, from any working directory.
#[test]
fn apply_legacy_proposal_with_absolute_spec_path_reads_it_as_is() {
    let ws = Workspace::new("apply-legacy-absolute");
    let other_cwd = ws.root.join("other_cwd");
    std::fs::create_dir_all(&other_cwd).expect("create other cwd");
    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    let canonical = std::fs::canonicalize(ws.root.join(SPEC)).expect("canonicalize spec");
    let record_path = ws
        .root
        .join(".hueraki/store/proposals")
        .join(format!("{id}.proposal"));
    let record_text = std::fs::read_to_string(&record_path).expect("read proposal record");
    let legacy_record: String = record_text
        .lines()
        .map(|line| {
            if line.starts_with("spec: ") {
                format!("spec: {}", canonical.display())
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(&record_path, legacy_record).expect("write legacy proposal record");
    let store = ws.root.join(STORE);
    let applied = run_in(
        &other_cwd,
        &json_args(&[
            "apply",
            "--proposal",
            &id,
            "--token",
            &token,
            "--store",
            store.to_str().unwrap(),
        ]),
    );
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let after = String::from_utf8(ws.spec()).expect("UTF-8 spec");
    assert!(after.contains("cart_badge"), "updated spec: {after}");
}

/// Issue #137: when the spec path is a dangling symlink, `apply` refuses with
/// exit 2 (`io_error`) and leaves the symlink and proposal state untouched.
#[cfg(unix)]
#[test]
fn apply_refuses_dangling_spec_symlink_with_io_error() {
    {
        let ws = Workspace::new("apply-dangling-symlink");
        let id = ws.propose("clean.frag");
        let token = ws.approve(&id);
        let spec_path = ws.root.join(SPEC);
        std::fs::remove_file(&spec_path).expect("remove regular spec");
        std::os::unix::fs::symlink(ws.root.join("missing.reqspec"), &spec_path)
            .expect("create dangling spec symlink");

        let run = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
        assert_eq!(run.code, 2, "{}", run.stderr);
        checked_response(&run, "apply", "io_error", &["apply"]);
        assert!(run.stderr.contains("cannot resolve"), "{}", run.stderr);
        assert!(std::fs::symlink_metadata(&spec_path)
            .expect("symlink metadata")
            .file_type()
            .is_symlink());
        assert!(!ws
            .root
            .join(".hueraki/store/proposals")
            .join(format!("{id}.applied"))
            .exists());
    }
}

/// Issue #137: `apply` refuses to follow a spec symlink whose target escapes
/// the directory of the recorded spec path.
#[cfg(unix)]
#[test]
fn apply_refuses_spec_symlink_escaping_recorded_directory() {
    let ws = Workspace::new("apply-symlink-escape");
    let outside = Workspace::new("apply-symlink-escape-outside");
    let victim = outside.root.join("victim.reqspec");
    let original_bytes = ws.spec();
    std::fs::write(&victim, &original_bytes).expect("write victim with matching bytes");

    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    let spec_path = ws.root.join(SPEC);
    std::fs::remove_file(&spec_path).expect("remove regular spec");
    std::os::unix::fs::symlink(&victim, &spec_path).expect("create escaping symlink");

    let run = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
    assert_eq!(run.code, 2, "{}", run.stderr);
    checked_response(&run, "apply", "io_error", &["apply"]);
    assert_eq!(
        std::fs::read(&victim).expect("read victim"),
        original_bytes,
        "outside target must remain untouched"
    );
    assert!(!ws
        .root
        .join(".hueraki/store/proposals")
        .join(format!("{id}.applied"))
        .exists());
}

/// Issue #137: `propose --record` refuses when the canonicalized spec path is
/// not valid UTF-8 or cannot be stored on one `spec: <value>` record line,
/// leaving no proposal files behind.
#[cfg(unix)]
#[test]
fn propose_record_refuses_unrecordable_canonical_spec_path() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let cases: &[(&str, &[u8])] = &[
        ("trailing-space", b"target.reqspec "),
        ("tab", b"target\tname.reqspec"),
        ("non-utf8", b"target\xff.reqspec"),
    ];
    for (label, target_name) in cases {
        let ws = Workspace::new(&format!("propose-bad-canon-{label}"));
        let target = ws.root.join(OsStr::from_bytes(target_name));
        std::fs::write(&target, BASE_SPEC).expect("write target spec");
        let link = ws.root.join("link.reqspec");
        std::os::unix::fs::symlink(&target, &link).expect("symlink to unrecordable target");

        let run = ws.run(&json_args(&[
            "propose",
            "link.reqspec",
            "--claims",
            "clean.frag",
            "--record",
        ]));
        assert_eq!(run.code, 2, "{label}: {}", run.stderr);
        checked_response(&run, "propose", "io_error", &["propose"]);
        let proposals_dir = ws.root.join(".hueraki/store/proposals");
        assert!(
            !proposals_dir.exists()
                || std::fs::read_dir(&proposals_dir)
                    .expect("read proposals dir")
                    .next()
                    .is_none(),
            "{label}: proposal files should not be written"
        );
    }

    // Issue #195: a newline in a parent directory above the repository root
    // no longer reaches the record, which holds the repo-relative path only.
    let ws = Workspace::new("propose-bad-canon-newline");
    let nl_dir = ws.root.join("dir\nline");
    std::fs::create_dir_all(&nl_dir).expect("create newline dir");
    std::fs::write(nl_dir.join("s.reqspec"), BASE_SPEC).expect("write spec");
    std::fs::write(nl_dir.join("clean.frag"), CLEAN_FRAGMENT).expect("write frag");
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(json_args(&[
            "propose",
            "s.reqspec",
            "--claims",
            "clean.frag",
            "--record",
        ]))
        .current_dir(&nl_dir)
        .output()
        .expect("run propose in newline dir");
    let run = Run {
        code: output.status.code().expect("raki exited with a code"),
        stdout: String::from_utf8(output.stdout).expect("UTF-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8 stderr"),
    };
    assert_eq!(run.code, 0, "newline: {}", run.stderr);
    let json = checked_response(&run, "propose", "ok", &["approve"]);
    assert_eq!(json.get("spec").str(), "s.reqspec");
}

/// Issue #137: a legacy proposal record holding a bare-filename `spec:` path
/// (whose `Path::parent()` is `Some("")`) resolves its parent directory to `.`
/// when checking symlink confinement, so an in-directory symlink succeeds and
/// an escaping symlink is refused with `cannot follow symlink`.
#[cfg(unix)]
#[test]
fn apply_legacy_bare_filename_symlink_spec_uses_cwd_parent() {
    // In-directory target: bare filename symlink must succeed and keep the link.
    let ws = Workspace::new("apply-legacy-bare-symlink-ok");
    let target_dir = ws.root.join("real_specs");
    std::fs::create_dir_all(&target_dir).expect("create target dir");
    let real_spec = target_dir.join("real.reqspec");
    std::fs::write(&real_spec, ws.spec()).expect("write real spec");
    let link_name = "linked.reqspec";
    let link_spec = ws.root.join(link_name);
    std::os::unix::fs::symlink(&real_spec, &link_spec).expect("symlink spec");

    let proposed = ws.run(&["propose", link_name, "--claims", "clean.frag", "--record"]);
    assert_eq!(proposed.code, 0, "{}", proposed.stderr);
    let id = text_value(&proposed.stdout, "proposal")
        .expect("proposal id")
        .to_owned();
    let token = ws.approve(&id);

    let record_path = ws
        .root
        .join(".hueraki/store/proposals")
        .join(format!("{id}.proposal"));
    let record_text = std::fs::read_to_string(&record_path).expect("read proposal record");
    let bare_record: String = record_text
        .lines()
        .map(|line| {
            if line.starts_with("spec: ") {
                format!("spec: {link_name}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(&record_path, bare_record).expect("rewrite proposal record");

    let applied = ws.run(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    assert!(
        std::fs::symlink_metadata(&link_spec)
            .expect("symlink metadata")
            .file_type()
            .is_symlink(),
        "bare-filename spec symlink was replaced by a regular file"
    );
    let updated = std::fs::read_to_string(&real_spec).expect("read real spec");
    assert!(updated.contains("cart_badge"), "real spec: {updated}");

    // Escaping target: bare filename symlink pointing outside cwd is refused.
    let ws_esc = Workspace::new("apply-legacy-bare-symlink-escape");
    let outside = Workspace::new("apply-legacy-bare-symlink-outside");
    let victim = outside.root.join("victim.reqspec");
    let victim_bytes = b"outside target bytes\n";
    std::fs::write(&victim, victim_bytes).expect("write victim");
    let esc_id = ws_esc.propose("clean.frag");
    let esc_token = ws_esc.approve(&esc_id);
    let esc_spec = ws_esc.root.join(SPEC);
    std::fs::remove_file(&esc_spec).expect("remove regular spec");
    std::os::unix::fs::symlink(&victim, &esc_spec).expect("create escaping symlink");

    let esc_record_path = ws_esc
        .root
        .join(".hueraki/store/proposals")
        .join(format!("{esc_id}.proposal"));
    let esc_record_text = std::fs::read_to_string(&esc_record_path).expect("read proposal record");
    let esc_bare_record: String = esc_record_text
        .lines()
        .map(|line| {
            if line.starts_with("spec: ") {
                format!("spec: {SPEC}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(&esc_record_path, esc_bare_record).expect("rewrite proposal record");

    let refused = ws_esc.run(&json_args(&[
        "apply",
        "--proposal",
        &esc_id,
        "--token",
        &esc_token,
    ]));
    assert_eq!(refused.code, 2, "{}", refused.stderr);
    checked_response(&refused, "apply", "io_error", &["apply"]);
    assert!(
        refused.stderr.contains("cannot follow symlink"),
        "expected confinement refusal, got: {}",
        refused.stderr
    );
    assert_eq!(
        std::fs::read(&victim).expect("read victim"),
        victim_bytes,
        "outside target must remain untouched"
    );
}

/// Issue #137: `apply` enforces symlink confinement before reading or hashing
/// the target, so an escaping symlink pointing to a non-matching outside file
/// exits 2 (`io_error`) rather than reading it and reporting `hash_mismatch`.
#[cfg(unix)]
#[test]
fn apply_refuses_escaping_spec_symlink_before_reading_non_matching_target() {
    {
        let ws = Workspace::new("apply-symlink-escape-nonmatch");
        let outside = Workspace::new("apply-symlink-escape-nonmatch-outside");
        let victim = outside.root.join("victim.reqspec");
        let victim_bytes = b"outside content that differs from the proposed spec\n";
        std::fs::write(&victim, victim_bytes).expect("write non-matching victim");

        let id = ws.propose("clean.frag");
        let token = ws.approve(&id);
        let spec_path = ws.root.join(SPEC);
        std::fs::remove_file(&spec_path).expect("remove regular spec");
        std::os::unix::fs::symlink(&victim, &spec_path).expect("create escaping symlink");

        let run = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
        assert_eq!(run.code, 2, "{}", run.stderr);
        checked_response(&run, "apply", "io_error", &["apply"]);
        assert!(
            run.stderr.contains("cannot follow symlink"),
            "{}",
            run.stderr
        );
        assert!(
            !run.stderr.contains("changed since the proposal"),
            "outside target should not be read before confinement check: {}",
            run.stderr
        );
        assert_eq!(
            std::fs::read(&victim).expect("read victim"),
            victim_bytes,
            "outside target must remain untouched"
        );
        assert!(!ws
            .root
            .join(".hueraki/store/proposals")
            .join(format!("{id}.applied"))
            .exists());
    }
}

/// Guard that kills and reaps a spawned child if a test panics before waiting
/// on it, so a held-open stdin failure never leaves an orphan process behind.
struct ChildGuard(Option<std::process::Child>);

impl ChildGuard {
    fn take(&mut self) -> std::process::Child {
        self.0.take().expect("child already taken")
    }

    fn as_mut(&mut self) -> &mut std::process::Child {
        self.0.as_mut().expect("child already taken")
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Flip the first hex digit of a 2-character lowercase hex digest, keeping a
/// valid digest shape so `ProposalRecord::parse` still accepts the record.
fn flip_hex_digest(digest: &str) -> String {
    assert!(
        is_lower_hex(digest, 64),
        "expected 2 lowercase hex digits, got {digest:?}"
    );
    let replacement = if digest.starts_with('0') { '1' } else { '0' };
    format!("{replacement}{}", &digest[1..])
}

/// Read the value of a `key: value` line from a proposal record.
fn record_field(text: &str, key: &str) -> String {
    let prefix = format!("{key}: ");
    text.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing `{key}` in proposal record:\n{text}"))
        .to_owned()
}

/// Replace the value of a single `key: value` line in a proposal record file.
fn rewrite_record_field(path: &Path, key: &str, new_value: &str) {
    let text = std::fs::read_to_string(path).expect("read proposal record");
    let prefix = format!("{key}: ");
    let mut replaced = false;
    let updated: String = text
        .lines()
        .map(|line| {
            if line.starts_with(&prefix) {
                replaced = true;
                format!("{prefix}{new_value}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert!(replaced, "missing `{key}` in {}", path.display());
    std::fs::write(path, updated).expect("write proposal record");
}

/// `claim_store_lock_never_waits_on_input` (ADR-0015 §4, issue #138):
/// `propose --record --claims -` reads and buffers stdin before taking
/// `store.lock`, even without `--idempotency-key`. While stdin stays open,
/// `store.lock` is not held and a concurrent store writer (`raki invariant add`)
/// exits 0 rather than 2; once stdin closes, `propose` records the proposal
/// and leaves no lock file behind.
#[test]
fn claim_store_lock_never_waits_on_input() {
    {
        let ws = Workspace::new("propose-stdin-no-lock");
        let setup = ws.raki(&[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_cta_brand_green",
            "--title",
            "seed store for concurrent store write",
            "--spec",
            SPEC,
            "--store",
            STORE,
        ]);
        assert_eq!(setup.code, 0, "seed store: {}", setup.stderr);
        assert!(!ws.store_dir().join("store.lock").exists());

        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        command
            .args([
                "propose", SPEC, "--claims", "-", "--record", "--store", STORE, "--format", "json",
            ])
            .current_dir(&ws.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = ChildGuard(Some(command.spawn().expect("spawn raki propose")));
        let mut stdin = child.as_mut().stdin.take().expect("stdin is piped");

        // Exceed the OS pipe buffer (2 KiB on Linux/macOS, 256 KiB on 16 KiB
        // pages) while keeping stdin open: `write_all` can only return once
        // `raki propose` has entered `read_fragment("-")` and begun draining
        // stdin, synchronizing deterministically without sleeps.
        let mut sync_padding = vec![b' '; 512 * 1024];
        sync_padding.push(b'\n');
        stdin
            .write_all(&sync_padding)
            .expect("write sync padding to propose stdin");
        stdin.flush().expect("flush sync padding");

        assert!(
            child
                .as_mut()
                .try_wait()
                .expect("poll propose child")
                .is_none(),
            "propose exited before stdin closed"
        );
        assert!(
            !ws.store_dir().join("store.lock").exists(),
            "store.lock must not be held while reading stdin"
        );

        let concurrent = ws.run(&[
            "invariant",
            "add",
            "--id",
            "REQ-INV-002",
            "--claim",
            "claim_cta_brand_green",
            "--title",
            "concurrent store write",
            "--spec",
            SPEC,
            "--store",
            STORE,
        ]);
        assert_eq!(
            concurrent.code, 0,
            "concurrent store write should exit 0 (not `busy`): {}",
            concurrent.stderr
        );
        assert!(
            !ws.store_dir().join("store.lock").exists(),
            "store.lock left behind after concurrent store write"
        );
        assert!(
            child
                .as_mut()
                .try_wait()
                .expect("poll propose child after the concurrent write")
                .is_none(),
            "propose exited while stdin was still open"
        );

        stdin
            .write_all(CLEAN_FRAGMENT.as_bytes())
            .expect("write fragment to propose stdin");
        stdin.flush().expect("flush fragment");
        drop(stdin);

        let output = child
            .take()
            .wait_with_output()
            .expect("wait for propose child");
        let run = Run {
            code: output.status.code().expect("propose exit code"),
            stdout: String::from_utf8(output.stdout).expect("stdout UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr UTF-8"),
        };
        assert_eq!(run.code, 0, "{}", run.stderr);
        let doc = checked_response(&run, "propose", "ok", &["approve"]);
        let id = doc.get("proposal").str();
        assert!(is_proposal_id(id), "bad proposal id {id:?}");
        assert_eq!(
            ws.proposal_files(id),
            vec!["fragment", "proposal"],
            "proposal files"
        );
        assert!(
            !ws.store_dir().join("store.lock").exists(),
            "store.lock left behind after propose finished"
        );
    }
}

/// Issue #138: `apply`'s fragment digest check is covered on its own.
/// Mismatching only `fragment-sha256` against the stored fragment bytes while
/// keeping `spec`, `spec-version`, `spec-sha256`, and `candidate-sha256`
/// consistent with the candidate text `apply` computes causes `apply` to exit
/// 2 (`malformed_proposal`) with spec and proposal files unchanged. Removing
/// the `fragment_sha256` check alone lets `apply` succeed and fails this test.
#[test]
fn apply_refuses_fragment_digest_mismatch_alone() {
    {
        // Case 1: flip only `fragment-sha256` in `.proposal` while `.fragment`
        // and `candidate-sha256` stay untouched and mutually consistent.
        let ws = Workspace::new("tamper-fragment-digest-record");
        let id = ws.propose("clean.frag");
        let token = ws.approve(&id);
        let record_path = ws
            .store_dir()
            .join("proposals")
            .join(format!("{id}.proposal"));
        let original = std::fs::read_to_string(&record_path).expect("read proposal record");
        let flipped = flip_hex_digest(&record_field(&original, "fragment-sha256"));
        rewrite_record_field(&record_path, "fragment-sha256", &flipped);

        let before = ws.everything();
        let run = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
        assert_eq!(run.code, 2, "case 1: {}", run.stderr);
        checked_response(&run, "apply", "malformed_input", &["propose"]);
        assert!(
            run.stderr.contains(".fragment does not have the digest"),
            "case 1: expected fragment digest error, got: {}",
            run.stderr
        );
        assert_eq!(ws.everything(), before, "case 1: files mutated");
        assert_eq!(ws.spec(), BASE_SPEC.as_bytes(), "case 1: spec mutated");
        assert!(!ws.store_dir().join("store.lock").exists());

        // Case 2: tamper the stored `.fragment` bytes and update `candidate-sha256`
        // to match the candidate text `apply` computes for those changed bytes,
        // leaving only `fragment-sha256` in disagreement.
        let ws2 = Workspace::new("tamper-fragment-bytes-consistent-candidate");
        let id1 = ws2.propose("clean.frag");
        let token1 = ws2.approve(&id1);
        let id2 = ws2.propose("tying.frag");
        let record2_path = ws2
            .store_dir()
            .join("proposals")
            .join(format!("{id2}.proposal"));
        let record2 = std::fs::read_to_string(&record2_path).expect("read second proposal");
        let tying_candidate_sha = record_field(&record2, "candidate-sha256");

        let fragment1_path = ws2
            .store_dir()
            .join("proposals")
            .join(format!("{id1}.fragment"));
        let record1_path = ws2
            .store_dir()
            .join("proposals")
            .join(format!("{id1}.proposal"));
        std::fs::write(&fragment1_path, TYING_FRAGMENT).expect("tamper stored fragment");
        rewrite_record_field(&record1_path, "candidate-sha256", &tying_candidate_sha);

        let before2 = ws2.everything();
        let run2 = ws2.run(&json_args(&[
            "apply",
            "--proposal",
            &id1,
            "--token",
            &token1,
        ]));
        assert_eq!(run2.code, 2, "case 2: {}", run2.stderr);
        checked_response(&run2, "apply", "malformed_input", &["propose"]);
        assert!(
            run2.stderr.contains(".fragment does not have the digest"),
            "case 2: expected fragment digest error, got: {}",
            run2.stderr
        );
        assert_eq!(ws2.everything(), before2, "case 2: files mutated");
        assert_eq!(ws2.spec(), BASE_SPEC.as_bytes(), "case 2: spec mutated");
        assert!(!ws2.store_dir().join("store.lock").exists());
    }
}

/// Issue #138: `apply`'s candidate digest check is covered on its own.
/// Altering only `candidate-sha256` in `.proposal` (still 64 lowercase hex
/// digits while `spec`, `spec-version`, `spec-sha256`, `.fragment`, and
/// `fragment-sha256` all remain valid and matching) causes `apply` to exit 2
/// (`malformed_proposal`) with spec and proposal files unchanged. Removing the
/// `candidate_sha256` check alone lets `apply` succeed and fails this test.
#[test]
fn apply_refuses_candidate_digest_mismatch_alone() {
    {
        let ws = Workspace::new("tamper-candidate-digest");
        let id = ws.propose("clean.frag");
        let token = ws.approve(&id);
        let record_path = ws
            .store_dir()
            .join("proposals")
            .join(format!("{id}.proposal"));
        let original = std::fs::read_to_string(&record_path).expect("read proposal record");
        let flipped = flip_hex_digest(&record_field(&original, "candidate-sha256"));
        rewrite_record_field(&record_path, "candidate-sha256", &flipped);

        let before = ws.everything();
        let run = ws.run(&json_args(&["apply", "--proposal", &id, "--token", &token]));
        assert_eq!(run.code, 2, "{}", run.stderr);
        checked_response(&run, "apply", "malformed_input", &["propose"]);
        assert!(
            run.stderr
                .contains("candidate text does not have the digest"),
            "expected candidate digest error, got: {}",
            run.stderr
        );
        assert_eq!(ws.everything(), before, "files mutated");
        assert_eq!(ws.spec(), BASE_SPEC.as_bytes(), "spec mutated");
        assert!(!ws.store_dir().join("store.lock").exists());
    }
}

/// Issue #138: when `--claims` cannot be read, `propose --record` skips
/// `replay_or_refuse` even if `--idempotency-key` is already recorded for
/// another call, returning status `missing_input` rather than
/// `not_permitted` (both exit 2) and leaving the store unchanged.
#[test]
fn propose_unreadable_fragment_skips_idempotency_replay_or_refuse() {
    {
        let ws = Workspace::new("propose-unreadable-frag-idem");
        let key = "propose-unreadable-key-1";
        let recorded = ws.run(&json_args(&[
            "propose",
            SPEC,
            "--claims",
            "clean.frag",
            "--record",
            "--idempotency-key",
            key,
        ]));
        assert_eq!(recorded.code, 0, "{}", recorded.stderr);
        let first_doc = checked_response(&recorded, "propose", "ok", &["approve"]);
        let first_id = first_doc.get("proposal").str().to_owned();
        let before = ws.everything();

        let unreadable = ws.run(&json_args(&[
            "propose",
            SPEC,
            "--claims",
            "missing.frag",
            "--record",
            "--idempotency-key",
            key,
        ]));
        assert_eq!(
            unreadable.code, 2,
            "unreadable fragment must exit 2 (`missing_input`, not `not_permitted`): {}",
            unreadable.stderr
        );
        checked_response(&unreadable, "propose", "missing_input", &["propose"]);
        assert!(
            unreadable
                .stderr
                .contains("failed to read claims file missing.frag"),
            "expected unreadable fragment stderr, got: {}",
            unreadable.stderr
        );
        assert_eq!(ws.everything(), before, "store mutated");
        assert!(!ws.store_dir().join("store.lock").exists());

        // The original key record still replays cleanly.
        let replayed = ws.run(&json_args(&[
            "propose",
            SPEC,
            "--claims",
            "clean.frag",
            "--record",
            "--idempotency-key",
            key,
        ]));
        assert_eq!(replayed.code, 0, "{}", replayed.stderr);
        assert_eq!(replayed.stdout, marked_replayed(&recorded.stdout));
        let replay_doc = parse_json(&replayed.stdout).expect("a replay is JSON");
        assert_eq!(replay_doc.get("proposal").str(), first_id);
        assert_eq!(ws.everything(), before);
    }
}

/// Issue #138: `propose --record` validates `--idempotency-key` before reading
/// `--claims` (or `<spec>`), so a malformed key exits 2 immediately without
/// blocking on stdin or opening arbitrary fragment paths.
#[test]
fn propose_rejects_bad_idempotency_key_before_reading_fragment() {
    {
        let ws = Workspace::new("propose-bad-key-before-input");
        let before = ws.everything();

        // Missing fragment file: usage error on the bad key (64), not unreadable (66).
        let missing = ws.run(&json_args(&[
            "propose",
            SPEC,
            "--claims",
            "missing.frag",
            "--record",
            "--idempotency-key",
            "bad key",
        ]));
        assert_eq!(missing.code, 2, "{}", missing.stderr);
        checked_response(&missing, "propose", "usage_error", &["propose"]);
        assert!(
            missing.stderr.contains("--idempotency-key is not a key"),
            "expected bad key error, got: {}",
            missing.stderr
        );
        assert_eq!(ws.everything(), before);

        // Held-open stdin with `--claims -`: must fail immediately, never block.
        let args = json_args(&[
            "propose",
            SPEC,
            "--claims",
            "-",
            "--record",
            "--idempotency-key",
            "bad key",
        ]);
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        let mut child = ChildGuard(Some(
            command
                .args(&args)
                .current_dir(&ws.root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn raki propose"),
        ));
        let _held_stdin = child.as_mut().stdin.take().expect("stdin is piped");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let exited = loop {
            if let Some(status) = child.as_mut().try_wait().expect("poll raki") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(
            exited.is_some(),
            "propose blocked on stdin despite a malformed --idempotency-key"
        );
        let output = child
            .take()
            .wait_with_output()
            .expect("collect raki output");
        let run = Run {
            code: output.status.code().expect("raki exit code"),
            stdout: String::from_utf8(output.stdout).expect("stdout UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr UTF-8"),
        };
        assert_eq!(run.code, 2, "{}", run.stderr);
        checked_response(&run, "propose", "usage_error", &["propose"]);
        assert!(
            run.stderr.contains("--idempotency-key is not a key"),
            "expected bad key error, got: {}",
            run.stderr
        );
        assert_eq!(ws.everything(), before);
        assert!(!ws.store_dir().join("store.lock").exists());
    }
}

/// The cap on the claims text of `raki propose`, in bytes.
const CLAIMS_CAP: usize = 8_388_608;

/// What a refused input file is called in a message.
const NOT_REGULAR: &str = "not a regular file";

/// An overlay spec of the base spec with nothing but its header.
#[cfg(unix)]
const OVERLAY: &str = "overlay.reqspec";

/// Run raki with a deadline: a call that blocks is killed and fails the
/// test. `stdin` is written from a thread, because raki may stop reading.
/// Text over the claims cap is not followed by an end of input: raki must
/// return without one, which proves that its read is bounded.
fn run_with_deadline(ws: &Workspace, args: &[&str], stdin: Option<Vec<u8>>) -> Run {
    let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
    command
        .args(args)
        .current_dir(&ws.root)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = ChildGuard(Some(command.spawn().expect("spawn raki")));
    let writer = stdin.map(|bytes| {
        let mut pipe = child.as_mut().stdin.take().expect("stdin is piped");
        // An early exit of raki closes the pipe: not an error here.
        std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
            // Held open until the thread is joined, after raki exited.
            (bytes.len() > CLAIMS_CAP).then_some(pipe)
        })
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while child.as_mut().try_wait().expect("poll raki").is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "raki {args:?} did not return before the deadline"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = child.take().wait_with_output().expect("wait for raki");
    if let Some(writer) = writer {
        writer.join().expect("stdin writer thread");
    }
    Run {
        code: output.status.code().expect("raki exited with a code"),
        stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    }
}

/// Put a FIFO with no writer at `path`, in place of a file that is there.
#[cfg(unix)]
fn replace_with_fifo(path: &Path) {
    if path.exists() {
        std::fs::remove_file(path).expect("remove the file the FIFO replaces");
    }
    let mkfifo = Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("run mkfifo");
    assert!(mkfifo.success(), "mkfifo {}", path.display());
}

/// Exit 2 with `status` in the JSON envelope and `message` on stderr, and
/// no lock file left.
fn assert_input_refused(ws: &Workspace, run: &Run, status: &str, message: &str) {
    assert_eq!(run.code, EXIT_ERROR, "{run:?}");
    let doc = parse_json(&run.stdout).expect("a refusal is JSON");
    assert_eq!(doc.get("status").str(), status, "{run:?}");
    assert!(run.stderr.contains(message), "{run:?}");
    assert!(
        !ws.store_dir().join("store.lock").exists(),
        "store.lock left behind: {run:?}"
    );
}

/// `propose` of `spec` and `claims` is refused with and without `--record`
/// as `missing_input` with `message`, and no proposal is stored.
fn assert_propose_refused(
    ws: &Workspace,
    spec: &str,
    claims: &str,
    extra: &[&str],
    stdin: Option<&[u8]>,
    message: &str,
) {
    for record in [&[][..], &["--record", "--store", STORE][..]] {
        let mut args = vec!["propose", spec, "--claims", claims, "--format", "json"];
        args.extend_from_slice(extra);
        args.extend_from_slice(record);
        let run = run_with_deadline(ws, &args, stdin.map(<[u8]>::to_vec));
        assert_input_refused(ws, &run, "missing_input", message);
        assert!(
            !ws.store_dir().join("proposals").exists(),
            "a refused propose stored something: {args:?}"
        );
    }
}

/// A claims file that is a FIFO, a device, a directory or a symlink to a
/// FIFO is refused before it is read; a symlink to a regular file is read.
#[cfg(unix)]
#[test]
fn propose_refuses_claims_that_are_not_a_regular_file() {
    let ws = Workspace::new("claims-not-regular");
    replace_with_fifo(&ws.root.join("claims.fifo"));
    std::fs::create_dir(ws.root.join("claims.dir")).expect("make a directory");
    std::os::unix::fs::symlink("claims.fifo", ws.root.join("fifo.link")).expect("symlink");
    std::os::unix::fs::symlink("clean.frag", ws.root.join("clean.link")).expect("symlink");
    for claims in ["claims.fifo", "/dev/null", "claims.dir", "fifo.link"] {
        assert_propose_refused(&ws, SPEC, claims, &[], None, NOT_REGULAR);
    }
    let linked = run_with_deadline(&ws, &["propose", SPEC, "--claims", "clean.link"], None);
    assert_eq!(linked.code, 0, "{linked:?}");
}

/// Claims text over the cap is refused with the cap in the message, from a
/// file and from stdin. The text is made of two-byte characters, so that
/// the capped read ends inside one: the size is reported, not the encoding.
/// Stdin gets cap + 1 bytes and stays open: raki reads no further. A text of exactly the cap is accepted.
#[test]
fn propose_caps_the_claims_text() {
    let ws = Workspace::new("claims-cap");
    let over = "\u{e9}".repeat(CLAIMS_CAP / 2 + 1);
    let cap = CLAIMS_CAP.to_string();
    ws.write("over.frag", &over);
    assert_propose_refused(&ws, SPEC, "over.frag", &[], None, &cap);
    let one_over = &over.as_bytes()[..CLAIMS_CAP + 1];
    assert_propose_refused(&ws, SPEC, "-", &[], Some(one_over), &cap);

    let mut exact = CLEAN_FRAGMENT.to_owned();
    exact.push_str(&" ".repeat(CLAIMS_CAP - exact.len()));
    ws.write("exact.frag", &exact);
    let from_file = run_with_deadline(&ws, &["propose", SPEC, "--claims", "exact.frag"], None);
    assert_eq!(from_file.code, 0, "{from_file:?}");
    let from_stdin = run_with_deadline(
        &ws,
        &["propose", SPEC, "--claims", "-"],
        Some(exact.into_bytes()),
    );
    assert_eq!(from_stdin.code, 0, "{from_stdin:?}");
}

/// A FIFO as the spec or as the overlay spec is refused by `propose`, with
/// and without `--record`, and nothing is recorded.
#[cfg(unix)]
#[test]
fn propose_record_refuses_a_fifo_spec() {
    let ws = Workspace::new("propose-fifo-spec");
    replace_with_fifo(&ws.root.join("spec.fifo"));
    assert_propose_refused(&ws, "spec.fifo", "clean.frag", &[], None, NOT_REGULAR);
    let overlay = ["--overlay-spec", "spec.fifo"];
    assert_propose_refused(&ws, SPEC, "clean.frag", &overlay, None, NOT_REGULAR);
}

/// `propose --cite-successors` reads its spec files under the same rule.
#[cfg(unix)]
#[test]
fn propose_cite_successors_refuses_a_fifo_spec() {
    let ws = Workspace::new("cite-fifo-spec");
    replace_with_fifo(&ws.root.join("spec.fifo"));
    for files in [
        &["spec.fifo"][..],
        &[SPEC, "--overlay-spec", "spec.fifo"][..],
    ] {
        let mut args = vec!["propose"];
        args.extend_from_slice(files);
        args.push("--cite-successors");
        let run = run_with_deadline(&ws, &args, None);
        assert_eq!(run.code, EXIT_ERROR, "{run:?}");
        assert!(run.stderr.contains(NOT_REGULAR), "{run:?}");
    }
}

/// A workspace with one pending proposal, for the public spec or routed to
/// the overlay spec, and the id of the proposal.
#[cfg(unix)]
fn pending_proposal(tag: &str, overlay: bool) -> (Workspace, String) {
    let ws = Workspace::new(tag);
    let mut args = vec!["propose", SPEC, "--claims", "clean.frag", "--record"];
    if overlay {
        let module = BASE_SPEC
            .lines()
            .find_map(|line| line.strip_prefix("module "))
            .expect("the base spec has a module line");
        ws.write(OVERLAY, &format!("extends \"{module}\"\n"));
        args.extend_from_slice(&["--overlay-spec", OVERLAY, "--into", "overlay"]);
    }
    let run = ws.run(&args);
    assert_eq!(run.code, 0, "{run:?}");
    let id = text_value(&run.stdout, "proposal")
        .expect("a proposal id")
        .to_owned();
    (ws, id)
}

/// [`pending_proposal`], approved; the approval token is the last value.
#[cfg(unix)]
fn approved_proposal(tag: &str, overlay: bool) -> (Workspace, String, String) {
    let (ws, id) = pending_proposal(tag, overlay);
    let run = ws.run(&["approve", "--proposal", &id, "--by", BY]);
    assert_eq!(run.code, 0, "{run:?}");
    let token = run.stdout.lines().next().expect("a token line").to_owned();
    assert!(is_approval_token(&token), "{run:?}");
    (ws, id, token)
}

/// `approve` of a proposal whose spec or overlay spec became a FIFO returns
/// with a refusal instead of waiting with `store.lock` held; a later writer
/// of the same store is not `busy`.
#[cfg(unix)]
#[test]
fn approve_refuses_a_fifo_spec_and_frees_the_store_lock() {
    for (replaced, overlay) in [(SPEC, false), (SPEC, true), (OVERLAY, true)] {
        let (ws, id) = pending_proposal("approve-fifo-spec", overlay);
        ws.write("other.reqspec", BASE_SPEC);
        replace_with_fifo(&ws.root.join(replaced));
        let before = ws.store();
        let args = ["approve", "--proposal", &id, "--by", BY, "--format", "json"];
        let run = run_with_deadline(&ws, &args, None);
        assert_input_refused(&ws, &run, "missing_input", NOT_REGULAR);
        assert!(!run.stdout.contains("appr-"), "a token was printed");
        assert_eq!(ws.store(), before, "approve wrote to the store");

        let later = run_with_deadline(
            &ws,
            &[
                "propose",
                "other.reqspec",
                "--claims",
                "clean.frag",
                "--record",
            ],
            None,
        );
        assert_eq!(later.code, 0, "{later:?}");
    }
}

/// `apply` of an approved proposal whose spec or overlay spec became a FIFO
/// returns with a refusal, and the proposal is not consumed.
#[cfg(unix)]
#[test]
fn apply_refuses_a_fifo_spec_and_keeps_the_proposal() {
    for (replaced, overlay) in [(SPEC, false), (SPEC, true), (OVERLAY, true)] {
        let (ws, id, token) = approved_proposal("apply-fifo-spec", overlay);
        let path = ws.root.join(replaced);
        let text = std::fs::read_to_string(&path).expect("read the file to replace");
        replace_with_fifo(&path);
        let before = ws.store();
        let args = [
            "apply",
            "--proposal",
            &id,
            "--token",
            &token,
            "--format",
            "json",
        ];
        let run = run_with_deadline(&ws, &args, None);
        assert_input_refused(&ws, &run, "missing_input", NOT_REGULAR);
        assert_eq!(ws.store(), before, "apply changed the store");

        // With the file back, the same proposal and token still apply.
        std::fs::remove_file(&path).expect("remove the FIFO");
        ws.write(replaced, &text);
        let applied = run_with_deadline(&ws, &args, None);
        assert_eq!(applied.code, 0, "{applied:?}");
    }
}

/// A FIFO in place of a proposal file that `approve` or `apply` reads with
/// `store.lock` held gives the status of an unreadable file there.
#[cfg(unix)]
#[test]
fn approve_and_apply_refuse_a_fifo_proposal_file() {
    let file = |ws: &Workspace, id: &str, kind: &str| {
        ws.store_dir()
            .join("proposals")
            .join(format!("{id}.{kind}"))
    };
    let (ws, id) = pending_proposal("approve-fifo-record", false);
    replace_with_fifo(&file(&ws, &id, "proposal"));
    let args = ["approve", "--proposal", &id, "--by", BY, "--format", "json"];
    let run = run_with_deadline(&ws, &args, None);
    assert_input_refused(&ws, &run, "io_error", NOT_REGULAR);

    for (kind, status) in [
        ("proposal", "io_error"),
        ("approval", "io_error"),
        ("fragment", "malformed_input"),
    ] {
        let (ws, id, token) = approved_proposal("apply-fifo-file", false);
        replace_with_fifo(&file(&ws, &id, kind));
        let spec = ws.spec();
        let args = [
            "apply",
            "--proposal",
            &id,
            "--token",
            &token,
            "--format",
            "json",
        ];
        let run = run_with_deadline(&ws, &args, None);
        assert_input_refused(&ws, &run, status, NOT_REGULAR);
        assert_eq!(ws.spec(), spec, "apply changed the spec");
    }
}

/// A FIFO in place of the key record, which is read with `store.lock` held,
/// is refused like a record that cannot be used.
#[cfg(unix)]
#[test]
fn a_fifo_key_record_is_refused() {
    let (ws, id) = pending_proposal("fifo-key-record", false);
    let key = ["--idempotency-key", "fifo-key-1", "--format", "json"];
    let propose = ["propose", SPEC, "--claims", "clean.frag", "--record"];
    let approve = ["approve", "--proposal", &id, "--by", BY];
    let first = ws.run(&[&propose[..], &key[..]].concat());
    assert_eq!(first.code, 0, "{first:?}");
    let records: Vec<PathBuf> = std::fs::read_dir(ws.store_dir().join("idempotency"))
        .expect("the directory of key records")
        .map(|entry| entry.expect("a directory entry").path())
        .collect();
    assert_eq!(records.len(), 1, "{records:?}");
    replace_with_fifo(&records[0]);
    let proposals = ws.store_dir().join("proposals");
    let before = snapshot(&proposals);
    for call in [&propose[..], &approve[..]] {
        let run = run_with_deadline(&ws, &[call, &key[..]].concat(), None);
        assert_input_refused(&ws, &run, "malformed_input", NOT_REGULAR);
        assert_eq!(snapshot(&proposals), before, "{call:?} wrote a proposal");
    }
}

/// A FIFO in place of an overlay file that `propose --record` reads with
/// `store.lock` held refuses the claims: a text cannot be checked, and a
/// snapshot record only names the text whose words were found.
#[cfg(unix)]
#[test]
fn propose_record_refuses_a_fifo_overlay_file() {
    for (fifo, held, message) in [
        ("snap/a.txt", "", "cannot read"),
        ("refetch/a.txt", "", "cannot read"),
        ("snap/a.meta", CLEAN_FRAGMENT, "snapshot a"),
    ] {
        let ws = Workspace::new("fifo-overlay-file");
        let overlay = ws.root.join(".raki/overlay");
        ws.write(".raki/overlay/snap/a.txt", held);
        ws.write(".raki/overlay/refetch/b.txt", "");
        replace_with_fifo(&overlay.join(fifo));
        let args = [
            "propose",
            SPEC,
            "--claims",
            "clean.frag",
            "--record",
            "--format",
            "json",
        ];
        let run = run_with_deadline(&ws, &args, None);
        assert_input_refused(&ws, &run, "refused", message);
        assert!(!ws.store_dir().join("proposals").exists(), "{run:?}");
    }
}

/// Issue #138: reading `<spec>` before `store.lock` must not break idempotency
/// replay when `<spec>` is later removed or unreadable.
#[test]
fn propose_idempotency_replay_succeeds_when_spec_is_removed() {
    {
        let ws = Workspace::new("propose-replay-missing-spec");
        let key = "propose-replay-missing-spec-key-1";
        let first = ws.run(&[
            "propose",
            SPEC,
            "--claims",
            "clean.frag",
            "--record",
            "--idempotency-key",
            key,
            "--store",
            STORE,
            "--format",
            "json",
        ]);
        assert_eq!(first.code, 0, "first propose: {}", first.stderr);
        let first_json = checked_response(&first, "propose", "ok", &["approve"]);
        let first_id = first_json.get("proposal").str().to_owned();

        std::fs::remove_file(ws.root.join(SPEC)).expect("remove spec before replay");

        let replay = ws.run(&[
            "propose",
            SPEC,
            "--claims",
            "clean.frag",
            "--record",
            "--idempotency-key",
            key,
            "--store",
            STORE,
            "--format",
            "json",
        ]);
        assert_eq!(
            replay.code, 0,
            "replay with removed spec should exit 0, not 2: {}",
            replay.stderr
        );
        assert_eq!(replay.stdout, marked_replayed(&first.stdout));
        let replay_json = parse_json(&replay.stdout).expect("a replay is JSON");
        let replay_id = replay_json.get("proposal").str();
        assert_eq!(
            replay_id, first_id,
            "replay must return the original proposal"
        );
    }
}
