//! Process tests for the MCP tools that link code and tests to a claim
//! (ADR-0034): `invariant_add`, `lineage_attach` and the coverage form of
//! `check`, with the idempotency keys of `raki invariant add` and `raki
//! lineage attach`.
//!
//! Each test spawns the compiled `raki mcp` (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own and speaks JSON-RPC 2.0 over its stdin and
//! stdout pipes. One test per claim, named after the claim:
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_mcp_tool_names` | [`claim_mcp_tool_names`] |
//! | `claim_mcp_link_tools_run_invariant_add_and_lineage_attach` | [`claim_mcp_link_tools_run_invariant_add_and_lineage_attach`] |
//! | `claim_mcp_check_coverage_runs_the_coverage_gate` | [`claim_mcp_check_coverage_runs_the_coverage_gate`] |
//! | `claim_store_write_key_replay_writes_nothing` | [`claim_store_write_key_replay_writes_nothing`] |
//! | `claim_attach_unknown_invariant_names_invariant_add` | [`claim_attach_unknown_invariant_names_invariant_add`] |
//!
//! plus the gates of a store write (a stale `expect_hash`, a held lock, a
//! key of another call, a key record that cannot be written) and the whole
//! path from `show` to a covered claim through one server. Same style as
//! `tests/mcp_server.rs`: no external test crates, a small JSON parser of
//! its own.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// Minimal JSON parser (RFC 8259), strict: rejects trailing input, unescaped
// control characters and bad escapes. It is the reader of the test, not the
// one under test.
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
    fn find(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> &Json {
        self.find(key)
            .unwrap_or_else(|| panic!("missing key `{key}` in {self:?}"))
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

    fn bool(&self) -> bool {
        match self {
            Json::Bool(b) => *b,
            other => panic!("expected a boolean, got {other:?}"),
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

    fn keys(&self) -> Vec<&str> {
        match self {
            Json::Obj(fields) => fields.iter().map(|(k, _)| k.as_str()).collect(),
            other => panic!("expected an object, got {other:?}"),
        }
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
            Some('{') => {
                self.chars.next();
                let mut fields = Vec::new();
                self.skip_ws();
                if self.chars.peek() == Some(&'}') {
                    self.chars.next();
                    return Ok(Json::Obj(fields));
                }
                loop {
                    self.skip_ws();
                    let key = self.string()?;
                    self.skip_ws();
                    self.expect(':')?;
                    self.skip_ws();
                    fields.push((key, self.value()?));
                    self.skip_ws();
                    match self.chars.next() {
                        Some(',') => {}
                        Some('}') => return Ok(Json::Obj(fields)),
                        other => return Err(format!("expected `,` or `}}`, got {other:?}")),
                    }
                }
            }
            Some('[') => {
                self.chars.next();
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
            Some('"') => self.string().map(Json::Str),
            Some('t') => self.literal("true", Json::Bool(true)),
            Some('f') => self.literal("false", Json::Bool(false)),
            Some('n') => self.literal("null", Json::Null),
            Some(c) if c == '-' || c.is_ascii_digit() => {
                let mut text = String::new();
                while let Some(c) = self.chars.peek().copied() {
                    if c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E') {
                        text.push(c);
                        self.chars.next();
                    } else {
                        break;
                    }
                }
                text.parse::<f64>()
                    .map(Json::Num)
                    .map_err(|err| format!("bad number `{text}`: {err}"))
            }
            other => Err(format!("unexpected token start {other:?}")),
        }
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
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('u') => {
                        let mut code = 0_u32;
                        for _ in 0..4 {
                            let digit = self
                                .chars
                                .next()
                                .and_then(|c| c.to_digit(16))
                                .ok_or("bad \\u escape")?;
                            code = code * 16 + digit;
                        }
                        out.push(char::from_u32(code).ok_or("\\u escape is no character")?);
                    }
                    other => return Err(format!("bad escape {other:?}")),
                },
                Some(c) if (c as u32) < 0x20 => {
                    return Err(format!("raw control character {:?} in a string", c))
                }
                Some(c) => out.push(c),
            }
        }
    }
}

/// A JSON string literal for `text`.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// Two claims, `claim_a` (P0) and `claim_b` (P1).
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

/// A new claim, `claim_c`, that contradicts nothing.
const NEW_CLAIM: &str =
    "requirement c\n  owner al\n  priority P1\n  source pol\n{\n  subject s.v\n  must x.w == 1\n}\n";

/// `alpha` is lines 1 to 3, `beta` lines 5 to 7.
const CODE: &str = "pub fn alpha() -> u32 {\n    1\n}\n\npub fn beta() -> u32 {\n    2\n}\n";
/// `alpha_is_one` is lines 1 to 3, `beta_is_two` lines 5 to 7.
const TEST_CODE: &str =
    "fn alpha_is_one() {\n    assert_eq!(alpha(), 1);\n}\n\nfn beta_is_two() {\n    assert_eq!(beta(), 2);\n}\n";
const SPEC_FILE: &str = "s.reqspec";
const CODE_FILE: &str = "src/lib.rs";
const TEST_FILE: &str = "tests/lib_test.rs";
const BY: &str = "dev@example.com";
const STORE: &str = ".hueraki/store";
const STORE_TXT: &str = ".hueraki/store/store.txt";

/// The twelve tools of ADR-0034 section 1, in the order of `tools/list`.
const TOOLS: [&str; 12] = [
    "check",
    "conflicts",
    "rank",
    "backlog",
    "inbox",
    "lineage",
    "propose",
    "approve",
    "apply",
    "show",
    "invariant_add",
    "lineage_attach",
];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A scratch project: `s.reqspec` with `claim_a` and `claim_b`,
/// `src/lib.rs` with the functions `alpha` and `beta`, and
/// `tests/lib_test.rs` with a test function for each. Every process runs
/// with it as cwd. Removed on drop.
struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("raki-mcp-link-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&root).expect("create temp dir");
        let ws = Workspace { root };
        ws.write(SPEC_FILE, SPEC);
        ws.write(CODE_FILE, CODE);
        ws.write(TEST_FILE, TEST_CODE);
        ws
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(path, content).expect("write file");
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel))
            .unwrap_or_else(|err| panic!("read {rel}: {err}"))
    }

    /// Run the `raki` command line itself, not the server.
    fn raki(&self, args: &[&str]) -> Run {
        let output = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .expect("spawn raki");
        Run {
            code: output.status.code().expect("raki exited with a code"),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
        }
    }

    fn store_dir(&self) -> PathBuf {
        self.root.join(STORE)
    }

    /// Every file under the store directory with its bytes.
    fn store(&self) -> BTreeMap<String, Vec<u8>> {
        snapshot(&self.store_dir())
    }

    /// Every file of the workspace with its bytes.
    fn everything(&self) -> BTreeMap<String, Vec<u8>> {
        snapshot(&self.root)
    }

    /// The version of `store.txt` as it is now (ADR-0012 §3).
    fn store_version(&self) -> String {
        version_of(&std::fs::read(self.root.join(STORE_TXT)).expect("read store.txt"))
    }

    /// The names of the key records of the store.
    fn key_records(&self) -> Vec<String> {
        self.store()
            .into_keys()
            .filter(|name| name.starts_with("idempotency/"))
            .collect()
    }

    fn lock_file(&self) -> PathBuf {
        self.store_dir().join("store.lock")
    }

    /// Put a lock file in the store directory that a running process holds:
    /// this test process, which is not the `raki` under test.
    fn hold_lock(&self) {
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        std::fs::create_dir_all(self.store_dir()).expect("mkdir store");
        std::fs::write(
            self.lock_file(),
            format!(
                "pid: {}\nstarted: {started}\nholder: raki other-session\n",
                std::process::id()
            ),
        )
        .expect("write lock");
    }

    /// Start a `raki mcp` for this workspace.
    fn server(&self) -> Server {
        Server::spawn_with(&self.root, &[])
    }

    /// The invariants of the store: `(id, status, spans, claim)`, read with
    /// `raki invariant list --format json`.
    fn invariants(&self) -> Vec<(String, String, usize, String)> {
        let listed = self.raki(&["invariant", "list", "--format", "json"]);
        assert_eq!(listed.code, 0, "invariant list: {}", listed.stderr);
        let envelope = parse_json(listed.stdout.trim_end()).expect("invariant list prints JSON");
        envelope
            .get("items")
            .arr()
            .iter()
            .map(|item| {
                (
                    item.get("id").str().to_owned(),
                    item.get("status").str().to_owned(),
                    item.get("lineage").num() as usize,
                    item.find("claim")
                        .and_then(|claim| match claim {
                            Json::Str(claim) => Some(claim.clone()),
                            _ => None,
                        })
                        .unwrap_or_default(),
                )
            })
            .collect()
    }

    /// The spans of `invariant` in the store: `(file, first line, last
    /// line, anchor, kind)`, read with `raki lineage --invariant`.
    fn spans(&self, invariant: &str) -> Vec<(String, u32, u32, String, String)> {
        let listed = self.raki(&["lineage", "--invariant", invariant, "--format", "json"]);
        assert_eq!(listed.code, 0, "lineage --invariant: {}", listed.stderr);
        let envelope = parse_json(listed.stdout.trim_end()).expect("lineage prints JSON");
        envelope
            .get("items")
            .arr()
            .iter()
            .map(|item| {
                (
                    item.get("file").str().to_owned(),
                    item.get("line_start").num() as u32,
                    item.get("line_end").num() as u32,
                    item.get("anchor").str().to_owned(),
                    item.get("kind").str().to_owned(),
                )
            })
            .collect()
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

/// The version of ADR-0012 §3, computed here and not by the code under test.
fn version_of(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// A running `raki mcp` with its pipes.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

/// The result of one `tools/call`.
#[derive(Debug, Clone)]
struct ToolResult {
    is_error: bool,
    /// The text of the one content item, as it was sent.
    raw: String,
    /// That text, parsed.
    text: Json,
}

impl ToolResult {
    fn status(&self) -> &str {
        self.text.get("status").str()
    }

    /// What the command printed.
    fn envelope(&self) -> &Json {
        self.text.get("result")
    }

    /// A string field of the envelope.
    fn field(&self, key: &str) -> &str {
        self.envelope().get(key).str()
    }

    /// A field of `summary` of the envelope.
    fn summary(&self, key: &str) -> &Json {
        self.envelope().get("summary").get(key)
    }

    /// The first diagnostic message of the envelope.
    fn message(&self) -> &str {
        self.envelope().get("diagnostics").arr()[0]
            .get("message")
            .str()
    }
}

impl Server {
    /// Start `raki mcp` in `dir` with the environment variables `env`,
    /// which the children of the server inherit.
    fn spawn_with(dir: &Path, env: &[(&str, &str)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
            .arg("mcp")
            .envs(env.iter().copied())
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn raki mcp");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
        Server {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    /// A request for `method` with `params` (JSON text): its response.
    fn request(&mut self, method: &str, params: &str) -> Json {
        let id = self.next_id;
        self.next_id += 1;
        let stdin = self.stdin.as_mut().expect("stdin is open");
        writeln!(
            stdin,
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":{},\"params\":{params}}}",
            quote(method)
        )
        .expect("write a request");
        stdin.flush().expect("flush");
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).expect("read a response");
        assert!(read > 0, "the server ended instead of answering");
        let response = parse_json(&line).unwrap_or_else(|err| panic!("not JSON ({err}): {line}"));
        assert_eq!(response.get("jsonrpc").str(), "2.0", "{line}");
        assert_eq!(response.get("id").num(), id as f64, "{line}");
        response
    }

    /// `tools/call` that must give a tool result.
    fn call(&mut self, tool: &str, arguments: &str) -> ToolResult {
        let response = self.request(
            "tools/call",
            &format!("{{\"name\":{},\"arguments\":{arguments}}}", quote(tool)),
        );
        let result = response
            .find("result")
            .unwrap_or_else(|| panic!("`{tool}` {arguments}: no result in {response:?}"));
        let content = result.get("content").arr();
        assert_eq!(content.len(), 1, "one content item: {response:?}");
        let raw = content[0].get("text").str().to_owned();
        assert!(!raw.contains('\n'), "the text is one line: {raw}");
        let text = parse_json(&raw).unwrap_or_else(|err| panic!("text is not JSON ({err}): {raw}"));
        assert_eq!(text.get("schema").str(), "raki.mcp-result.v1", "{raw}");
        assert_eq!(text.get("tool").str(), tool, "{raw}");
        assert_eq!(
            text.keys(),
            ["schema", "tool", "status", "next", "result"],
            "{raw}"
        );
        ToolResult {
            is_error: result.get("isError").bool(),
            raw,
            text,
        }
    }

    /// `tools/call` that must be refused with -32602: its message.
    fn refused(&mut self, tool: &str, arguments: &str) -> String {
        let response = self.request(
            "tools/call",
            &format!("{{\"name\":{},\"arguments\":{arguments}}}", quote(tool)),
        );
        let error = response
            .find("error")
            .unwrap_or_else(|| panic!("`{tool}` {arguments} was not refused: {response:?}"));
        assert_eq!(error.get("code").num(), -32602.0, "{response:?}");
        error.get("message").str().to_owned()
    }

    /// Close stdin and wait: the exit code.
    fn finish(mut self) -> i32 {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for raki mcp");
        status.code().expect("raki mcp exited with a code")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The result text of a replay of the call that answered `first`
/// (ADR-0034 section 5): the same five keys, and as `result` the stored
/// envelope with `"replayed":true` added as its last key and nothing else
/// changed.
fn marked_replayed(first: &str) -> String {
    let head = first
        .strip_suffix("}}")
        .expect("a result text ends with the envelope");
    format!("{head},\"replayed\":true}}}}")
}

/// The arguments of an `invariant_add` call: `more` is JSON text of further
/// members, each with a leading comma.
fn add_args(id: &str, claim: &str, key: &str, more: &str) -> String {
    format!(
        "{{\"id\":{},\"claim\":{},\"title\":\"Guard holds\",\"spec\":\"{SPEC_FILE}\",\
         \"idempotency_key\":\"{key}\"{more}}}",
        quote(id),
        quote(claim)
    )
}

/// The arguments of a `lineage_attach` call: `span` is JSON text of the
/// members that name the span (`lines`, `symbol`, `kind`), `more` of
/// further members with a leading comma.
fn attach_args(id: &str, file: &str, span: &str, key: &str, more: &str) -> String {
    format!(
        "{{\"invariant\":{},\"file\":\"{file}\",\"by\":\"{BY}\",{span},\
         \"idempotency_key\":\"{key}\"{more}}}",
        quote(id)
    )
}

/// The arguments of the coverage form of `check` for one claim, with
/// `strict` and `require_test`.
fn coverage_args(claim: &str) -> String {
    format!(
        "{{\"spec\":\"{SPEC_FILE}\",\"coverage\":true,\"strict\":true,\"require_test\":true,\
         \"claim\":\"{claim}\"}}"
    )
}

const IMPORT_RECEIPT: &str = "comment.ral.check-47279-1798145731091665000";
const IMPORT_SPEC: &str = include_str!("fixtures/import.reqspec");
const LINK: &str = "// satisfies accounts.claim_link_dies_fast by ResetLink.valid_minutes";
const IMPORT: &[&str] = &[
    "lineage",
    "attach",
    "--ral-receipts",
    "rc",
    "--spec",
    SPEC_FILE,
    "--by",
    BY,
];

fn import_workspace() -> Workspace {
    let ws = Workspace::new("ral-import");
    ws.write(SPEC_FILE, IMPORT_SPEC);
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ral")
        .join(IMPORT_RECEIPT);
    for (name, data) in snapshot(&src) {
        let file = ws.root.join("rc").join(IMPORT_RECEIPT).join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, data).unwrap();
    }
    ws.write(
        "comment.ral",
        &ws.read(&format!("rc/{IMPORT_RECEIPT}/source.ral")),
    );
    ws
}

#[test]
fn ral_import_is_stable_and_never_deletes_a_gone_link() {
    let ws = import_workspace();
    let first = ws.raki(IMPORT);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert!(first.stdout.contains("imported: INV-d5c3f2b37d95"));
    let stored = ws.read(STORE_TXT);
    for field in [
        "title: comment.ral ResetLink.valid_minutes",
        "claim: claim_link_dies_fast",
        "status: implemented",
        "anchor: obligation",
        "obligation: ResetLink.valid_minutes",
    ] {
        assert!(stored.contains(field), "{stored}");
    }
    let modified = || {
        std::fs::metadata(ws.root.join(STORE_TXT))
            .unwrap()
            .modified()
            .unwrap()
    };
    let before = modified();
    assert_eq!(ws.raki(IMPORT).stdout, first.stdout);
    assert_eq!(modified(), before);
    let removed = ws.read("comment.ral").replace(LINK, "// historical link");
    ws.write(&format!("rc/{IMPORT_RECEIPT}/source.ral"), &removed);
    let gone = ws.raki(IMPORT);
    assert_eq!(gone.code, 0, "{}", gone.stderr);
    assert!(gone.stdout.contains("gone: INV-d5c3f2b37d95"));
    assert_eq!(ws.read(STORE_TXT), stored);
    ws.write(
        "rc/comment.ral.check-1-1798145731091665001/source.ral",
        &ws.read("comment.ral"),
    );
    let skipped = ws.raki(IMPORT);
    assert!(skipped.stdout.contains("skipped:") && skipped.stdout.contains("gone:"));
    assert_eq!(modified(), before);
}

#[test]
fn ral_import_refuses_the_whole_batch_at_the_bad_link() {
    let ws = import_workspace();
    let frozen = format!("rc/{IMPORT_RECEIPT}/source.ral");
    let source = ws.read("comment.ral");
    for (bad, reason) in [
        (
            "// satisfies accounts.claim_link_dies_fast ResetLink.valid_minutes",
            "malformed",
        ),
        (
            "// satisfies accounts.claim_link_dies_fast near ResetLink.valid_minutes",
            "malformed",
        ),
        (
            "// satisfies accounts.claim_link_dies_fast by ResetLink.valid_minutes,",
            "malformed",
        ),
        (
            "// satisfies accounts.claim_missing by ResetLink.valid_minutes",
            "claim_missing",
        ),
        (
            "// satisfies other.claim_link_dies_fast by ResetLink.valid_minutes",
            "other.claim_link_dies_fast",
        ),
        (
            "// satisfies accounts.claim_link_dies_fast by Other.valid_minutes",
            "Other.valid_minutes",
        ),
        (LINK, "duplicate"),
    ] {
        ws.write(
            &frozen,
            &format!("{LINK}\n{bad}\n{}", &source[LINK.len()..]),
        );
        let refused = ws.raki(IMPORT);
        assert_eq!(refused.code, 1, "{bad}: {}", refused.stderr);
        assert!(
            refused.stderr.contains("comment.ral:2") && refused.stderr.contains(reason),
            "{}",
            refused.stderr
        );
        assert!(ws.store().is_empty());
    }
    ws.write(
        &frozen,
        &source.replace("valid_minutes:", "valid_for_secs:"),
    );
    let refused = ws.raki(IMPORT);
    assert_eq!(refused.code, 1);
    assert!(
        refused.stderr.contains("valid_minutes") && refused.stderr.contains("valid_for_secs"),
        "{}",
        refused.stderr
    );
    ws.write(&frozen, &source);
    ws.write(
        SPEC_FILE,
        &IMPORT_SPEC.replace("forall l : accounts.ResetLink", "subject l"),
    );
    let refused = ws.raki(IMPORT);
    assert!(
        refused.code != 0 && refused.stderr.contains("subject"),
        "{}",
        refused.stderr
    );
    assert!(ws.store().is_empty());
}

#[test]
fn mcp_import_validates_before_writing_and_replays_before_reading() {
    let ws = import_workspace();
    let mut server = ws.server();
    let args = |id: &str| {
        format!(
            r#"{{"spec":"{SPEC_FILE}","by":"{BY}","ral_receipts":"rc","claims":["{id}"],"idempotency_key":"import-key-001"}}"#
        )
    };
    let bad = server.call("lineage_attach", &args("claim_missing"));
    assert!(
        bad.raw.contains("claim_missing") && ws.store().is_empty(),
        "{}",
        bad.raw
    );
    let ok = args("accounts.claim_link_dies_fast");
    let result = server.call("lineage_attach", &ok);
    assert_eq!(result.status(), "ok", "{}", result.raw);
    assert_eq!(result.summary("imported").strings(), ["INV-d5c3f2b37d95"]);
    let checked = server.call(
        "check",
        &format!(r#"{{"spec":"{SPEC_FILE}","coverage":true,"ral_receipts":"rc"}}"#),
    );
    assert!(checked.raw.contains("discharges"), "{}", checked.raw);
    ws.write(SPEC_FILE, "invalid");
    let replayed = server.call("lineage_attach", &ok);
    assert_eq!(replayed.status(), "ok", "{}", replayed.raw);
    assert_eq!(replayed.summary("imported"), result.summary("imported"));
}

/// `result` holds, byte for byte, what `raki <args> --format json` prints,
/// and `isError` follows the exit code of that command.
fn assert_holds_cli_output(ws: &Workspace, result: &ToolResult, args: &[&str]) {
    let mut argv = args.to_vec();
    argv.extend_from_slice(&["--format", "json"]);
    let cli = ws.raki(&argv);
    let printed = cli.stdout.trim_end_matches('\n');
    assert!(!printed.is_empty(), "`{}` printed nothing", args.join(" "));
    assert!(
        result.raw.ends_with(&format!(",\"result\":{printed}}}")),
        "`{}`: the result does not hold the output unchanged\nresult: {}\ncli:    {printed}",
        args.join(" "),
        result.raw
    );
    assert_eq!(
        result.is_error,
        cli.code != 0 && cli.code != 1,
        "`{}` exited {}",
        args.join(" "),
        cli.code
    );
}

// ---------------------------------------------------------------------------
// claim_mcp_tool_names
// ---------------------------------------------------------------------------

/// `claim_mcp_tool_names`: `tools/list` returns twelve tools, the ten of
/// ADR-0033 in their order and then `invariant_add` and `lineage_attach`.
/// A name is the name of the command with `-` and the space written as `_`
/// and has no prefix; a description is at most 120 characters; a schema
/// allows no other argument; both new tools require `idempotency_key`.
#[test]
fn claim_mcp_tool_names() {
    let ws = Workspace::new("names");
    let mut server = ws.server();
    let response = server.request("tools/list", "{}");
    let tools = response.get("result").get("tools").arr();
    let names: Vec<&str> = tools.iter().map(|tool| tool.get("name").str()).collect();
    assert_eq!(names, TOOLS);
    assert_eq!(names.len(), 12);
    for tool in tools {
        let name = tool.get("name").str();
        assert!(
            name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "{name}"
        );
        assert!(
            !name.starts_with("raki") && !name.starts_with("mcp"),
            "{name}"
        );
        assert!(
            tool.get("description").str().chars().count() <= 120,
            "{name}"
        );
        assert_eq!(
            tool.get("inputSchema").get("additionalProperties"),
            &Json::Bool(false),
            "{name}"
        );
    }
    let schema_of = |name: &str| {
        tools
            .iter()
            .find(|tool| tool.get("name").str() == name)
            .unwrap_or_else(|| panic!("no tool `{name}`"))
            .get("inputSchema")
    };
    for (name, command) in [
        ("invariant_add", "invariant add"),
        ("lineage_attach", "lineage attach"),
    ] {
        assert_eq!(name, command.replace(['-', ' '], "_"));
        assert!(
            schema_of(name)
                .get("required")
                .strings()
                .contains(&"idempotency_key"),
            "{name}"
        );
    }
    assert_eq!(
        schema_of("invariant_add").get("required").strings(),
        ["id", "claim", "title", "spec", "idempotency_key"]
    );
    assert_eq!(
        schema_of("invariant_add").get("properties").keys(),
        [
            "id",
            "claim",
            "title",
            "spec",
            "store",
            "expect_hash",
            "idempotency_key"
        ]
    );
    assert_eq!(
        schema_of("lineage_attach").get("required").strings(),
        ["by", "idempotency_key"]
    );
    assert_eq!(
        schema_of("lineage_attach").get("properties").keys(),
        [
            "invariant",
            "file",
            "by",
            "lines",
            "symbol",
            "kind",
            "obligation",
            "ral_receipts",
            "spec",
            "claims",
            "claim",
            "store",
            "expect_hash",
            "idempotency_key"
        ]
    );
    // `check` reads only: the coverage arguments, and no key.
    assert_eq!(
        schema_of("check").get("properties").keys(),
        [
            "spec",
            "coverage",
            "strict",
            "require_test",
            "require_discharge",
            "claim",
            "store",
            "ral_receipts"
        ]
    );
    assert_eq!(schema_of("check").get("required").strings(), ["spec"]);
    assert_eq!(server.finish(), 0);
}

// ---------------------------------------------------------------------------
// claim_mcp_link_tools_run_invariant_add_and_lineage_attach
// ---------------------------------------------------------------------------

/// `claim_mcp_link_tools_run_invariant_add_and_lineage_attach`:
/// `invariant_add` for a claim of the spec stores a `proposed` invariant
/// with the claim link; an unknown claim and an id that is in the store are
/// tool errors that write nothing and record no key. `lineage_attach`
/// stores a span of kind `impl` or `test`, by line range or by symbol, and
/// its result names the kind and the anchor; an invariant that is not in
/// the store is `not_found` and nothing is written. The read-only
/// `lineage` tool still refuses `attach`.
#[test]
fn claim_mcp_link_tools_run_invariant_add_and_lineage_attach() {
    let ws = Workspace::new("link");
    let mut server = ws.server();

    // A title with spaces and shell characters stays one argument.
    let title = "Guard holds; $(touch pwned) `id` > out";
    let added = server.call(
        "invariant_add",
        &format!(
            "{{\"id\":\"INV-1\",\"claim\":\"claim_a\",\"title\":{},\"spec\":\"{SPEC_FILE}\",\
             \"idempotency_key\":\"link-add-0001\"}}",
            quote(title)
        ),
    );
    assert!(!added.is_error, "{}", added.raw);
    assert_eq!(added.status(), "ok");
    assert_eq!(added.field("schema"), "raki.spec-report.v1");
    assert_eq!(added.field("command"), "invariant-add");
    assert_eq!(added.summary("invariant").str(), "INV-1");
    assert_eq!(added.summary("invariant_status").str(), "proposed");
    assert_eq!(added.summary("claim").str(), "claim_a");
    assert_eq!(added.summary("store").str(), STORE);
    assert_eq!(added.summary("store_hash").str(), ws.store_version());
    assert_eq!(
        ws.invariants(),
        [(
            "INV-1".to_owned(),
            "proposed".to_owned(),
            0,
            "claim_a".to_owned()
        )]
    );
    let store_txt = ws.read(STORE_TXT);
    assert!(
        store_txt.contains(&format!("title: {title}\n")),
        "{store_txt}"
    );
    assert!(store_txt.contains("claim: claim_a\n"), "{store_txt}");
    assert!(!ws.root.join("pwned").exists() && !ws.root.join("out").exists());
    assert_eq!(ws.key_records().len(), 1);

    // A claim the spec does not declare, and an id that is in the store.
    let before = ws.everything();
    let unknown_claim = server.call(
        "invariant_add",
        &add_args("INV-2", "claim_nope", "link-add-0002", ""),
    );
    assert!(unknown_claim.is_error, "{}", unknown_claim.raw);
    assert_eq!(unknown_claim.status(), "invalid_input");
    assert!(
        unknown_claim
            .message()
            .contains("unknown claim `claim_nope`"),
        "{}",
        unknown_claim.raw
    );
    assert_eq!(ws.everything(), before, "an unknown claim wrote something");
    let taken = server.call(
        "invariant_add",
        &add_args("INV-1", "claim_b", "link-add-0003", ""),
    );
    assert!(taken.is_error, "{}", taken.raw);
    assert_eq!(taken.status(), "refused");
    assert!(taken.message().contains("already exists"), "{}", taken.raw);
    assert_eq!(ws.everything(), before, "a taken id wrote something");

    // Four spans: each kind by line range and by symbol.
    let cases = [
        ("impl", "lines", CODE_FILE, "\"lines\":\"1-3\"", (1, 3)),
        ("impl", "symbol", CODE_FILE, "\"symbol\":\"beta\"", (5, 7)),
        ("test", "lines", TEST_FILE, "\"lines\":\"1-3\"", (1, 3)),
        (
            "test",
            "symbol",
            TEST_FILE,
            "\"symbol\":\"beta_is_two\"",
            (5, 7),
        ),
    ];
    for (at, (kind, anchor, file, span, lines)) in cases.iter().enumerate() {
        let attached = server.call(
            "lineage_attach",
            &attach_args(
                "INV-1",
                file,
                &format!("{span},\"kind\":\"{kind}\""),
                &format!("link-attach-000{at}"),
                "",
            ),
        );
        let what = format!("{kind} by {anchor}: {}", attached.raw);
        assert!(!attached.is_error, "{what}");
        assert_eq!(attached.status(), "ok", "{what}");
        assert_eq!(attached.field("command"), "lineage-attach", "{what}");
        assert_eq!(attached.summary("invariant").str(), "INV-1", "{what}");
        assert_eq!(attached.summary("file").str(), *file, "{what}");
        assert_eq!(attached.summary("kind").str(), *kind, "{what}");
        assert_eq!(attached.summary("anchor").str(), *anchor, "{what}");
        assert_eq!(attached.summary("line_start").num(), f64::from(lines.0));
        assert_eq!(attached.summary("line_end").num(), f64::from(lines.1));
        assert_eq!(attached.summary("action").str(), "appended", "{what}");
        assert_eq!(attached.summary("store_hash").str(), ws.store_version());
        let stored = (
            (*file).to_owned(),
            lines.0,
            lines.1,
            (*anchor).to_owned(),
            (*kind).to_owned(),
        );
        assert!(
            ws.spans("INV-1").contains(&stored),
            "{what}\nspans: {:?}",
            ws.spans("INV-1")
        );
    }
    assert_eq!(ws.spans("INV-1").len(), 4);
    // The first span moved the invariant to `implemented`.
    assert_eq!(
        ws.invariants(),
        [(
            "INV-1".to_owned(),
            "implemented".to_owned(),
            4,
            "claim_a".to_owned()
        )]
    );
    // Without `kind` the span has the default kind of the command.
    let plain = server.call(
        "lineage_attach",
        &attach_args(
            "INV-1",
            CODE_FILE,
            "\"symbol\":\"alpha\"",
            "link-attach-0009",
            "",
        ),
    );
    assert_eq!(plain.status(), "ok", "{}", plain.raw);
    assert_eq!(plain.summary("kind").str(), "impl");

    // An invariant that is not in the store.
    let before = ws.everything();
    let missing = server.call(
        "lineage_attach",
        &attach_args(
            "INV-404",
            CODE_FILE,
            "\"lines\":\"1-3\",\"kind\":\"impl\"",
            "link-attach-0404",
            "",
        ),
    );
    assert!(missing.is_error, "{}", missing.raw);
    assert_eq!(missing.status(), "not_found");
    assert!(
        missing.message().contains("unknown invariant `INV-404`"),
        "{}",
        missing.raw
    );
    assert_eq!(
        ws.everything(),
        before,
        "an unknown invariant wrote something"
    );
    // A symbol with no definition in the file.
    let no_symbol = server.call(
        "lineage_attach",
        &attach_args(
            "INV-1",
            CODE_FILE,
            "\"symbol\":\"gamma\"",
            "link-attach-0405",
            "",
        ),
    );
    assert!(no_symbol.is_error, "{}", no_symbol.raw);
    assert_eq!(no_symbol.status(), "not_found");
    assert_eq!(ws.everything(), before, "an unknown symbol wrote something");

    // Refused before any command runs: no span named, a kind that is
    // neither `impl` nor `test`, an argument the tool does not have, and
    // `attach` through the read-only `lineage` tool.
    let key = "\"idempotency_key\":\"link-refused-1\"";
    let head = format!("\"invariant\":\"INV-1\",\"file\":\"{CODE_FILE}\",\"by\":\"{BY}\"");
    let message = server.refused("lineage_attach", &format!("{{{head},{key}}}"));
    assert!(message.contains("needs `lines` or `symbol`"), "{message}");
    for kind in ["both", "IMPL", ""] {
        let message = server.refused(
            "lineage_attach",
            &format!("{{{head},\"symbol\":\"alpha\",\"kind\":\"{kind}\",{key}}}"),
        );
        assert!(
            message.contains("`kind` is not one of: impl, test"),
            "{message}"
        );
    }
    for off_schema in [
        "replace", "remove", "title", "evidence", "date", "claim", "spec",
    ] {
        let message = server.refused(
            "lineage_attach",
            &format!("{{{head},\"lines\":\"1-3\",\"{off_schema}\":\"x\",{key}}}"),
        );
        assert!(
            message.contains("has no argument"),
            "{off_schema}: {message}"
        );
    }
    for off_schema in ["seam", "kind"] {
        let message = server.refused(
            "invariant_add",
            &add_args(
                "INV-3",
                "claim_b",
                "link-refused-2",
                &format!(",\"{off_schema}\":\"x\""),
            ),
        );
        assert!(
            message.contains("has no argument"),
            "{off_schema}: {message}"
        );
    }
    let message = server.refused(
        "lineage",
        &format!("{{\"spec\":\"attach\",\"node\":\"--invariant\",\"store\":\"{STORE}\"}}"),
    );
    assert!(!message.is_empty());
    let message = server.refused("lineage", "{\"spec\":\"attach\",\"node\":\"INV-1\"}");
    assert!(message.contains("subcommand"), "{message}");
    // A value that begins with `-` is never an argument of a command.
    let message = server.refused(
        "lineage_attach",
        &format!("{{{head},\"lines\":\"--replace\",{key}}}"),
    );
    assert!(message.contains("begins with `-`"), "{message}");
    assert_eq!(ws.everything(), before, "a refused call wrote something");
    assert_eq!(server.finish(), 0);
}

/// The `store` argument of `invariant_add`, `lineage_attach` and `check`
/// reaches the command: both writes go to the named store, the coverage
/// form reads it, and no default store is created.
#[test]
fn the_store_argument_names_the_store_of_the_link_tools_and_check() {
    let ws = Workspace::new("store");
    let mut server = ws.server();
    let store = ",\"store\":\".hueraki/other\"";
    let added = server.call(
        "invariant_add",
        &add_args("INV-1", "claim_a", "store-add-0001", store),
    );
    assert_eq!(added.status(), "ok", "{}", added.raw);
    let attached = server.call(
        "lineage_attach",
        &attach_args(
            "INV-1",
            CODE_FILE,
            "\"symbol\":\"alpha\"",
            "store-attach-01",
            store,
        ),
    );
    assert_eq!(attached.status(), "ok", "{}", attached.raw);
    let written = ws.read(".hueraki/other/store.txt");
    assert!(written.contains("\nid: INV-1\n"), "{written}");
    assert!(written.contains("\ninvariant-id: INV-1\n"), "{written}");
    let checked = server.call(
        "check",
        &format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"coverage\":true,\"strict\":true,\
             \"claim\":\"claim_a\"{store}}}"
        ),
    );
    assert_eq!(checked.status(), "ok", "{}", checked.raw);
    assert!(!ws.store_dir().exists(), "the default store was created");
    assert_eq!(server.finish(), 0);
}

// ---------------------------------------------------------------------------
// The gates of a store write: expect_hash and the lock
// ---------------------------------------------------------------------------

/// A call whose `expect_hash` is not the version of the store is a tool
/// error with the status `hash_mismatch` and changes no file of the store
/// directory; with the version the store has, the call writes.
#[test]
fn a_stale_expect_hash_refuses_both_tools_and_leaves_the_store_unchanged() {
    let ws = Workspace::new("hash");
    let mut server = ws.server();
    let first = server.call(
        "invariant_add",
        &add_args("INV-1", "claim_a", "hash-add-0001", ""),
    );
    assert_eq!(first.status(), "ok", "{}", first.raw);
    let current = ws.store_version();
    let stale = "0123456789abcdef";
    assert_ne!(current, stale);

    let before = ws.store();
    let add = server.call(
        "invariant_add",
        &add_args(
            "INV-2",
            "claim_b",
            "hash-add-0002",
            &format!(",\"expect_hash\":\"{stale}\""),
        ),
    );
    assert!(add.is_error, "{}", add.raw);
    assert_eq!(add.status(), "hash_mismatch");
    assert_eq!(ws.store(), before, "a stale invariant_add wrote something");
    let attach = server.call(
        "lineage_attach",
        &attach_args(
            "INV-1",
            CODE_FILE,
            "\"symbol\":\"alpha\"",
            "hash-attach-0001",
            &format!(",\"expect_hash\":\"{stale}\""),
        ),
    );
    assert!(attach.is_error, "{}", attach.raw);
    assert_eq!(attach.status(), "hash_mismatch");
    assert_eq!(ws.store(), before, "a stale lineage_attach wrote something");
    assert!(!ws.lock_file().exists(), "a refused call left store.lock");

    // The refused calls recorded no key: the same keys, with the version
    // the store has, write.
    let add = server.call(
        "invariant_add",
        &add_args(
            "INV-2",
            "claim_b",
            "hash-add-0002",
            &format!(",\"expect_hash\":\"{current}\""),
        ),
    );
    assert_eq!(add.status(), "ok", "{}", add.raw);
    let current = ws.store_version();
    assert_eq!(add.summary("store_hash").str(), current);
    let attach = server.call(
        "lineage_attach",
        &attach_args(
            "INV-1",
            CODE_FILE,
            "\"symbol\":\"alpha\"",
            "hash-attach-0001",
            &format!(",\"expect_hash\":\"{current}\""),
        ),
    );
    assert_eq!(attach.status(), "ok", "{}", attach.raw);
    assert_eq!(ws.invariants().len(), 2);
    assert_eq!(ws.spans("INV-1").len(), 1);
    assert_eq!(server.finish(), 0);
}

/// While another live process holds `store.lock`, both tools answer `busy`
/// and write nothing; once it is released the same calls run. The server
/// holds no lock between calls: no call leaves the lock file.
#[test]
fn a_held_store_lock_refuses_both_tools_and_nothing_is_written() {
    let ws = Workspace::new("busy");
    let mut server = ws.server();
    let first = server.call(
        "invariant_add",
        &add_args("INV-1", "claim_a", "busy-add-0001", ""),
    );
    assert_eq!(first.status(), "ok", "{}", first.raw);
    assert!(!ws.lock_file().exists(), "invariant_add left store.lock");

    ws.hold_lock();
    let lock = std::fs::read(ws.lock_file()).expect("the lock file");
    let before = ws.everything();
    let calls = [
        // A replay takes the lock as any write.
        (
            "invariant_add",
            add_args("INV-1", "claim_a", "busy-add-0001", ""),
        ),
        (
            "invariant_add",
            add_args("INV-2", "claim_b", "busy-add-0002", ""),
        ),
        (
            "lineage_attach",
            attach_args(
                "INV-1",
                CODE_FILE,
                "\"lines\":\"1-3\"",
                "busy-attach-0001",
                "",
            ),
        ),
    ];
    for (tool, arguments) in &calls {
        let refused = server.call(tool, arguments);
        assert!(refused.is_error, "{tool}: {}", refused.raw);
        assert_eq!(refused.status(), "busy", "{tool}: {}", refused.raw);
        assert_eq!(ws.everything(), before, "{tool}: something was written");
        assert_eq!(std::fs::read(ws.lock_file()).expect("the lock file"), lock);
    }
    // A read tool takes no lock.
    assert_eq!(
        server.call("check", &coverage_args("claim_a")).status(),
        "findings"
    );

    std::fs::remove_file(ws.lock_file()).expect("release");
    for (tool, arguments) in &calls {
        let result = server.call(tool, arguments);
        assert!(
            !result.is_error,
            "`{tool}` after the lock was released: {}",
            result.raw
        );
        assert!(!ws.lock_file().exists(), "`{tool}` left store.lock");
    }
    assert_eq!(ws.invariants().len(), 2);
    assert_eq!(ws.spans("INV-1").len(), 1);
    assert_eq!(server.finish(), 0);
}

// ---------------------------------------------------------------------------
// claim_store_write_key_replay_writes_nothing
// ---------------------------------------------------------------------------

/// The key record of `key` in the store, as text.
fn key_record(ws: &Workspace, key: &str) -> String {
    let digest = hueraki_core::code::sha256(key.as_bytes());
    ws.read(&format!("{STORE}/idempotency/{digest}.key"))
}

/// `claim_store_write_key_replay_writes_nothing`: for both tools a second
/// call with the same key and the same arguments, also with the
/// `expect_hash` the first call made stale, is no tool error, returns the
/// first response marked `replayed`, and changes no file of the store
/// directory. The key record is `idempotency/<sha256 of the key>.key` with
/// the schema `raki.idempotency.v1` and the response of the call. The same
/// key with another command or other arguments is `not_permitted`; a call
/// that was refused records no key; a key outside the format is -32602.
#[test]
fn claim_store_write_key_replay_writes_nothing() {
    let ws = Workspace::new("replay");
    let mut server = ws.server();
    // A first write, so that there is a version to expect.
    let seed = server.call(
        "invariant_add",
        &add_args("INV-0", "claim_b", "replay-seed-01", ""),
    );
    assert_eq!(seed.status(), "ok", "{}", seed.raw);

    // invariant_add: the first call, then the same call again.
    let expected = format!(",\"expect_hash\":\"{}\"", ws.store_version());
    let add = add_args("INV-1", "claim_a", "replay-add-0001", &expected);
    let first = server.call("invariant_add", &add);
    assert_eq!(first.status(), "ok", "{}", first.raw);
    assert!(!first.raw.contains("replayed"), "{}", first.raw);
    let record = key_record(&ws, "replay-add-0001");
    let lines: Vec<&str> = record.lines().collect();
    assert_eq!(lines.len(), 9, "{record}");
    assert_eq!(lines[0], "schema: raki.idempotency.v1");
    assert_eq!(
        lines[1],
        format!(
            "key-sha256: {}",
            hueraki_core::code::sha256(b"replay-add-0001")
        )
    );
    assert_eq!(lines[2], "command: invariant-add");
    assert_eq!(lines[4], "handle: INV-1");
    assert_eq!(lines[5], "status: ok");
    assert_eq!(lines[6], "exit: 0");
    assert!(
        first.raw.ends_with(&format!(
            ",\"result\":{}}}",
            &lines[8]["response: ".len()..]
        )),
        "the record holds the response of the call\nrecord: {record}\nresult: {}",
        first.raw
    );
    // The key as given is in no file name and in no file.
    for (name, bytes) in ws.store() {
        assert!(!name.contains("replay-add-0001"), "{name}");
        assert!(
            !String::from_utf8_lossy(&bytes).contains("replay-add-0001"),
            "{name}"
        );
    }

    let before = ws.store();
    // The spec may go: a replay does not read it.
    std::fs::remove_file(ws.root.join(SPEC_FILE)).expect("remove the spec");
    for _ in 0..2 {
        // The `expect_hash` of the call is stale by now.
        let again = server.call("invariant_add", &add);
        assert!(!again.is_error, "{}", again.raw);
        assert_eq!(again.status(), "ok");
        assert_eq!(again.raw, marked_replayed(&first.raw));
        assert_eq!(again.envelope().get("replayed"), &Json::Bool(true));
        assert_eq!(
            ws.store(),
            before,
            "a replayed invariant_add wrote something"
        );
    }
    ws.write(SPEC_FILE, SPEC);
    assert_eq!(ws.invariants().len(), 2, "one invariant per key");

    // lineage_attach: the same.
    let expected = format!(",\"expect_hash\":\"{}\"", ws.store_version());
    let attach = attach_args(
        "INV-1",
        CODE_FILE,
        "\"lines\":\"1-3\",\"kind\":\"impl\"",
        "replay-attach-01",
        &expected,
    );
    let first = server.call("lineage_attach", &attach);
    assert_eq!(first.status(), "ok", "{}", first.raw);
    assert_eq!(first.summary("action").str(), "appended");
    let record = key_record(&ws, "replay-attach-01");
    assert!(
        record.starts_with("schema: raki.idempotency.v1\n"),
        "{record}"
    );
    assert!(record.contains("\ncommand: lineage-attach\n"), "{record}");
    assert!(record.contains("\nhandle: INV-1\n"), "{record}");
    let before = ws.store();
    // The file of the span may change: a replay does not read it.
    ws.write(CODE_FILE, "// moved\n");
    for _ in 0..2 {
        let again = server.call("lineage_attach", &attach);
        assert!(!again.is_error, "{}", again.raw);
        assert_eq!(again.raw, marked_replayed(&first.raw));
        assert_eq!(
            ws.store(),
            before,
            "a replayed lineage_attach wrote something"
        );
    }
    ws.write(CODE_FILE, CODE);
    assert_eq!(ws.spans("INV-1").len(), 1, "one span per key");

    // The same key with other arguments, and with another command. The key
    // is refused before the inputs are read: an unknown claim, a missing
    // spec and a symbol that is not in the file change nothing.
    let reused = [
        (
            "invariant_add",
            add_args("INV-9", "claim_b", "replay-add-0001", ""),
        ),
        (
            "invariant_add",
            add_args("INV-1", "claim_a", "replay-add-0001", ""),
        ),
        (
            "lineage_attach",
            attach_args(
                "INV-1",
                CODE_FILE,
                "\"lines\":\"5-7\",\"kind\":\"impl\"",
                "replay-attach-01",
                "",
            ),
        ),
        (
            "lineage_attach",
            attach_args(
                "INV-1",
                CODE_FILE,
                "\"lines\":\"5-7\"",
                "replay-add-0001",
                "",
            ),
        ),
        (
            "invariant_add",
            add_args("INV-9", "claim_b", "replay-attach-01", ""),
        ),
        (
            "invariant_add",
            add_args("INV-9", "claim_nope", "replay-add-0001", ""),
        ),
        (
            "invariant_add",
            add_args("INV-9", "claim_b", "replay-add-0001", "")
                .replace(SPEC_FILE, "missing.reqspec"),
        ),
        (
            "lineage_attach",
            attach_args(
                "INV-1",
                CODE_FILE,
                "\"symbol\":\"nope\"",
                "replay-attach-01",
                "",
            ),
        ),
    ];
    for (tool, arguments) in &reused {
        let refused = server.call(tool, arguments);
        assert!(refused.is_error, "{tool}: {}", refused.raw);
        assert_eq!(refused.status(), "not_permitted", "{tool}: {}", refused.raw);
        assert_eq!(ws.store(), before, "{tool}: a reused key wrote something");
    }

    // A refused call records no key: the key runs again with arguments the
    // command accepts.
    let keys = ws.key_records().len();
    let refused = server.call(
        "invariant_add",
        &add_args("INV-2", "claim_nope", "replay-free-001", ""),
    );
    assert!(refused.is_error, "{}", refused.raw);
    let refused = server.call(
        "lineage_attach",
        &attach_args(
            "INV-404",
            CODE_FILE,
            "\"lines\":\"1-3\"",
            "replay-free-002",
            "",
        ),
    );
    assert!(refused.is_error, "{}", refused.raw);
    assert_eq!(
        ws.key_records().len(),
        keys,
        "a refused call recorded a key"
    );
    assert_eq!(ws.store(), before);
    let ran = server.call(
        "invariant_add",
        &add_args("INV-2", "claim_b", "replay-free-001", ""),
    );
    assert_eq!(ran.status(), "ok", "{}", ran.raw);
    assert!(!ran.raw.contains("replayed"), "{}", ran.raw);
    let ran = server.call(
        "lineage_attach",
        &attach_args(
            "INV-2",
            CODE_FILE,
            "\"lines\":\"1-3\"",
            "replay-free-002",
            "",
        ),
    );
    assert_eq!(ran.status(), "ok", "{}", ran.raw);
    assert!(!ran.raw.contains("replayed"), "{}", ran.raw);
    assert_eq!(ws.key_records().len(), keys + 2);

    // A key outside the format, and no key: refused before any command.
    let before = ws.everything();
    for bad in [
        "short",
        "../../../etc/passwd",
        "key with space",
        "-key-0000001",
    ] {
        let message = server.refused("invariant_add", &add_args("INV-3", "claim_a", bad, ""));
        assert!(message.contains("is not a key"), "{bad}: {message}");
        let message = server.refused(
            "lineage_attach",
            &attach_args("INV-1", CODE_FILE, "\"lines\":\"1-3\"", bad, ""),
        );
        assert!(message.contains("is not a key"), "{bad}: {message}");
    }
    let message = server.refused(
        "invariant_add",
        &format!(
            "{{\"id\":\"INV-3\",\"claim\":\"claim_a\",\"title\":\"t\",\"spec\":\"{SPEC_FILE}\"}}"
        ),
    );
    assert!(
        message.contains("requires the argument `idempotency_key`"),
        "{message}"
    );
    let message = server.refused(
        "lineage_attach",
        &format!(
            "{{\"invariant\":\"INV-1\",\"file\":\"{CODE_FILE}\",\"by\":\"{BY}\",\"lines\":\"1-3\"}}"
        ),
    );
    assert!(
        message.contains("requires the argument `idempotency_key`"),
        "{message}"
    );
    assert_eq!(ws.everything(), before);
    assert_eq!(server.finish(), 0);
}

/// The command line: `raki invariant add` and `raki lineage attach` accept
/// `--idempotency-key`. A replay in text mode prints `replayed=true`, a
/// key outside the format is a usage error, and without the flag (and
/// without `--format`) each command prints what it printed before and
/// writes no key record.
#[test]
fn the_commands_accept_a_key_and_are_unchanged_without_it() {
    let ws = Workspace::new("cli");
    let add = [
        "invariant",
        "add",
        "--id",
        "INV-1",
        "--claim",
        "claim_a",
        "--title",
        "Guard holds",
        "--spec",
        SPEC_FILE,
    ];
    let attach = [
        "lineage",
        "attach",
        "--invariant",
        "INV-1",
        "--file",
        CODE_FILE,
        "--lines",
        "1-3",
        "--by",
        BY,
    ];
    // Without the flags: the text of before, and no key record.
    let added = ws.raki(&add);
    assert_eq!(added.code, 0, "{}", added.stderr);
    assert_eq!(
        added.stdout,
        format!(
            "raki invariant add: added INV-1 (status: proposed, claim: claim_a) in {STORE}; \
             attach the code with `raki lineage attach --invariant INV-1 …`\n"
        )
    );
    assert_eq!(added.stderr, "");
    let attached = ws.raki(&attach);
    assert_eq!(attached.code, 0, "{}", attached.stderr);
    assert_eq!(
        attached.stdout,
        format!(
            "raki lineage attach: INV-1 — appended span {CODE_FILE}:1-3\n\
             raki lineage attach: INV-1: proposed → implemented\n"
        )
    );
    assert!(ws.key_records().is_empty(), "{:?}", ws.key_records());
    // The same `invariant add` again, without a key, is still refused.
    let again = ws.raki(&add);
    assert_eq!(again.code, 2, "{}", again.stderr);
    assert!(again.stderr.contains("already exists"), "{}", again.stderr);

    // With a key, in text mode.
    let with = |args: &[&'static str], more: &[&'static str]| -> Vec<&'static str> {
        let mut all = args.to_vec();
        all.extend_from_slice(more);
        all
    };
    let mut add_b = add;
    add_b[3] = "INV-2";
    add_b[5] = "claim_b";
    let keyed = with(&add_b, &["--idempotency-key", "cli-add-0001"]);
    let first = ws.raki(&keyed);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert!(
        first.stdout.starts_with("raki invariant add: added INV-2 "),
        "{}",
        first.stdout
    );
    let before = ws.store();
    let replay = ws.raki(&keyed);
    assert_eq!(replay.code, 0, "{}", replay.stderr);
    assert_eq!(
        replay.stdout,
        "replayed=true status=ok handle=INV-2\nnext=\n"
    );
    assert!(
        replay.stderr.contains("nothing was written"),
        "{}",
        replay.stderr
    );
    assert_eq!(ws.store(), before);
    // In JSON mode the replay is the envelope of the first call, marked.
    let json = ws.raki(&with(&keyed, &["--format", "json"]));
    assert_eq!(json.code, 0, "{}", json.stderr);
    let envelope = parse_json(json.stdout.trim_end()).expect("a replay prints JSON");
    assert_eq!(envelope.get("command").str(), "invariant-add");
    assert_eq!(envelope.get("summary").get("invariant").str(), "INV-2");
    assert_eq!(envelope.get("replayed"), &Json::Bool(true));
    assert_eq!(envelope.keys().last(), Some(&"replayed"));
    assert_eq!(ws.store(), before);

    let mut attach_b = attach;
    attach_b[3] = "INV-2";
    let keyed = with(
        &attach_b,
        &["--idempotency-key", "cli-attach-01", "--format", "json"],
    );
    let first = ws.raki(&keyed);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let before = ws.store();
    let replay = ws.raki(&keyed);
    assert_eq!(replay.code, 0, "{}", replay.stderr);
    assert_eq!(
        replay.stdout.trim_end(),
        format!(
            "{},\"replayed\":true}}",
            first
                .stdout
                .trim_end()
                .strip_suffix('}')
                .expect("an object")
        )
    );
    assert_eq!(ws.store(), before);
    // The key of another call: exit 2, `not_permitted`.
    let mut other = keyed.clone();
    other[7] = "5-7";
    let reused = ws.raki(&other);
    assert_eq!(reused.code, 2, "{}", reused.stderr);
    assert!(
        reused.stdout.contains("\"status\":\"not_permitted\""),
        "{}",
        reused.stdout
    );
    assert_eq!(ws.store(), before);

    // A key outside the format, a key without a value, a key given twice.
    for bad in [
        vec!["--idempotency-key", "short"],
        vec!["--idempotency-key"],
        vec![
            "--idempotency-key",
            "cli-twice-001",
            "--idempotency-key",
            "cli-twice-002",
        ],
    ] {
        for command in [&add_b[..], &attach_b[..]] {
            let run = ws.raki(&with(command, &bad));
            assert_eq!(run.code, 2, "{bad:?}: {}", run.stderr);
            assert_eq!(run.stdout, "", "{bad:?}");
            assert!(run.stderr.contains("--idempotency-key"), "{}", run.stderr);
        }
    }
    // `lineage attach --remove` has no key.
    let remove = ws.raki(&with(
        &attach,
        &["--remove", "--idempotency-key", "cli-remove-01"],
    ));
    assert_eq!(remove.code, 2, "{}", remove.stderr);
    assert!(remove.stderr.contains("unknown flag"), "{}", remove.stderr);
    assert_eq!(ws.store(), before);
}

/// When the store was saved and the key record cannot be written, the tool
/// answers `io_error` and says that the store was written. The write is
/// not undone and no key is recorded: the same `invariant_add` is then
/// refused because the id exists, and the same `lineage_attach` refreshes
/// the one span in place.
#[cfg(debug_assertions)]
#[test]
fn a_key_record_that_cannot_be_written_is_an_io_error_after_the_write() {
    let ws = Workspace::new("fault");
    let add = add_args("INV-1", "claim_a", "fault-add-0001", "");
    let attach = attach_args(
        "INV-1",
        CODE_FILE,
        "\"lines\":\"1-3\"",
        "fault-attach-01",
        "",
    );
    let mut faulty = Server::spawn_with(&ws.root, &[("RAKI_FAULT_KEY_RECORD", "1")]);
    let added = faulty.call("invariant_add", &add);
    assert!(added.is_error, "{}", added.raw);
    assert_eq!(added.status(), "io_error");
    assert!(
        added.message().contains("was written, but"),
        "{}",
        added.raw
    );
    assert_eq!(ws.invariants().len(), 1, "the write is not undone");
    let attached = faulty.call("lineage_attach", &attach);
    assert!(attached.is_error, "{}", attached.raw);
    assert_eq!(attached.status(), "io_error");
    assert_eq!(ws.spans("INV-1").len(), 1, "the write is not undone");
    assert!(ws.key_records().is_empty(), "{:?}", ws.key_records());
    assert!(!ws.lock_file().exists(), "a failed call left store.lock");
    assert_eq!(faulty.finish(), 0);

    let mut server = ws.server();
    let again = server.call("invariant_add", &add);
    assert!(again.is_error, "{}", again.raw);
    assert_eq!(again.status(), "refused");
    let again = server.call("lineage_attach", &attach);
    assert_eq!(again.status(), "ok", "{}", again.raw);
    assert_eq!(again.summary("action").str(), "refreshed");
    assert_eq!(ws.spans("INV-1").len(), 1, "one span");
    assert_eq!(ws.key_records().len(), 1);
    assert_eq!(server.finish(), 0);
}

// ---------------------------------------------------------------------------
// claim_mcp_check_coverage_runs_the_coverage_gate
// ---------------------------------------------------------------------------

/// `claim_mcp_check_coverage_runs_the_coverage_gate`: `check` with
/// `coverage`, `strict`, `require_test` and a claim gives `findings`, and
/// no tool error, while the invariant of the claim has only an `impl`
/// span, and `ok` once a `test` span is attached. `result` is the object
/// `raki check --coverage ... --format json` prints, unchanged. An option
/// of the coverage form without `coverage` true is -32602, `check` has no
/// key, and without `coverage` the tool runs `raki check SPEC`.
#[test]
fn claim_mcp_check_coverage_runs_the_coverage_gate() {
    let ws = Workspace::new("coverage");
    let mut server = ws.server();
    let cli = [
        "check",
        "--coverage",
        "--spec",
        SPEC_FILE,
        "--claim",
        "claim_a",
        "--strict",
        "--require-test",
    ];
    let added = server.call(
        "invariant_add",
        &add_args("INV-1", "claim_a", "cov-add-0001", ""),
    );
    assert_eq!(added.status(), "ok", "{}", added.raw);

    // No span yet: the claim is not covered.
    let bare = server.call("check", &coverage_args("claim_a"));
    assert!(!bare.is_error, "{}", bare.raw);
    assert_eq!(bare.status(), "findings");
    assert_holds_cli_output(&ws, &bare, &cli);

    // Only an `impl` span: `require_test` fails the claim.
    let attached = server.call(
        "lineage_attach",
        &attach_args(
            "INV-1",
            CODE_FILE,
            "\"symbol\":\"alpha\",\"kind\":\"impl\"",
            "cov-attach-0001",
            "",
        ),
    );
    assert_eq!(attached.status(), "ok", "{}", attached.raw);
    let before = ws.everything();
    let untested = server.call("check", &coverage_args("claim_a"));
    assert!(!untested.is_error, "{}", untested.raw);
    assert_eq!(untested.status(), "findings");
    assert_ne!(untested.status(), "ok");
    assert_holds_cli_output(&ws, &untested, &cli);
    assert_eq!(
        untested.envelope().get("claims_without_test").strings(),
        ["claim_a"]
    );
    assert_eq!(untested.envelope().get("strict"), &Json::Bool(true));
    // The object of the command has no `status` of its own.
    assert_eq!(untested.envelope().find("status"), None);
    // Without `require_test` the same store passes.
    let lenient = server.call(
        "check",
        &format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"coverage\":true,\"strict\":true,\"require_test\":false,\
             \"claim\":\"claim_a\"}}"
        ),
    );
    assert_eq!(lenient.status(), "ok", "{}", lenient.raw);
    assert_holds_cli_output(&ws, &lenient, &cli[..7]);
    assert_eq!(ws.everything(), before, "check wrote something");

    // A `test` span: the same call passes.
    let attached = server.call(
        "lineage_attach",
        &attach_args(
            "INV-1",
            TEST_FILE,
            "\"symbol\":\"alpha_is_one\",\"kind\":\"test\"",
            "cov-attach-0002",
            "",
        ),
    );
    assert_eq!(attached.status(), "ok", "{}", attached.raw);
    let covered = server.call("check", &coverage_args("claim_a"));
    assert!(!covered.is_error, "{}", covered.raw);
    assert_eq!(covered.status(), "ok");
    assert_holds_cli_output(&ws, &covered, &cli);
    assert!(covered
        .envelope()
        .get("claims_without_test")
        .arr()
        .is_empty());
    assert_eq!(covered.envelope().get("claim_failures").num(), 0.0);

    // `strict` fails a span whose code changed since it was attached.
    ws.write(CODE_FILE, &CODE.replace("    1\n", "    3\n"));
    let changed = server.call("check", &coverage_args("claim_a"));
    assert!(!changed.is_error, "{}", changed.raw);
    assert_eq!(changed.status(), "findings");
    assert_holds_cli_output(&ws, &changed, &cli);
    ws.write(CODE_FILE, CODE);

    // `store` names the store the coverage form reads.
    let elsewhere = server.call(
        "check",
        &format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"coverage\":true,\"claim\":\"claim_a\",\
             \"store\":\"{STORE}\"}}"
        ),
    );
    assert_eq!(elsewhere.status(), "ok", "{}", elsewhere.raw);
    assert_holds_cli_output(
        &ws,
        &elsewhere,
        &[
            "check",
            "--coverage",
            "--spec",
            SPEC_FILE,
            "--claim",
            "claim_a",
            "--store",
            STORE,
        ],
    );
    // An unknown claim is an error of the command, not a finding.
    let unknown = server.call("check", &coverage_args("claim_nope"));
    assert!(unknown.is_error, "{}", unknown.raw);
    assert_eq!(unknown.status(), "missing_input");

    // An option of the coverage form needs `coverage` true.
    let before = ws.everything();
    for option in [
        "\"strict\":true",
        "\"require_test\":true",
        "\"require_discharge\":true",
        "\"claim\":\"claim_a\"",
        "\"store\":\".hueraki/store\"",
    ] {
        for coverage in ["", ",\"coverage\":false"] {
            let message = server.refused(
                "check",
                &format!("{{\"spec\":\"{SPEC_FILE}\",{option}{coverage}}}"),
            );
            assert!(
                message.contains("needs `coverage` true"),
                "{option}: {message}"
            );
        }
    }
    let message = server.refused(
        "check",
        &format!("{{\"spec\":\"{SPEC_FILE}\",\"coverage\":\"yes\"}}"),
    );
    assert!(
        message.contains("`coverage` is not true or false"),
        "{message}"
    );
    let message = server.refused(
        "check",
        &format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"coverage\":true,\"idempotency_key\":\"cov-key-0001\"}}"
        ),
    );
    assert!(
        message.contains("has no argument `idempotency_key`"),
        "{message}"
    );

    // Without `coverage`, and with `coverage` false: `raki check SPEC`.
    for arguments in [
        format!("{{\"spec\":\"{SPEC_FILE}\"}}"),
        format!("{{\"spec\":\"{SPEC_FILE}\",\"coverage\":false,\"strict\":false}}"),
    ] {
        let plain = server.call("check", &arguments);
        assert_eq!(plain.status(), "ok", "{}", plain.raw);
        assert_eq!(plain.field("schema"), "raki.spec-report.v1");
        assert_eq!(plain.field("command"), "check");
        assert_holds_cli_output(&ws, &plain, &["check", SPEC_FILE]);
    }
    assert_eq!(ws.everything(), before, "check wrote something");
    assert_eq!(server.finish(), 0);
}

// ---------------------------------------------------------------------------
// The whole path through one server
// ---------------------------------------------------------------------------

/// One `raki mcp` server takes an agent from reading a claim to a covered
/// new claim: `show` a claim, `propose` a new one, `approve`, `apply`,
/// `invariant_add` for the new claim, `lineage_attach` of an `impl` span
/// and of a `test` span, then `check` with `coverage`, `strict` and
/// `require_test` answers `ok`. The spec and the store are read and
/// written through tool calls only; the test itself writes the sample
/// source files and nothing else.
#[test]
fn the_whole_path_from_show_to_a_covered_claim_runs_through_one_server() {
    let ws = Workspace::new("path");
    let mut server = ws.server();
    let pid = server.child.id();

    // Read a claim.
    let shown = server.call(
        "show",
        &format!("{{\"spec\":\"{SPEC_FILE}\",\"claim\":\"claim_a\"}}"),
    );
    assert_eq!(shown.status(), "ok", "{}", shown.raw);
    let items = shown.envelope().get("items").arr();
    assert_eq!(items.len(), 1, "{}", shown.raw);
    assert_eq!(items[0].get("id").str(), "claim_a");

    // Propose, approve, apply.
    let proposed = server.call(
        "propose",
        &format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"idempotency_key\":\"path-propose-1\"}}",
            quote(NEW_CLAIM)
        ),
    );
    assert_eq!(proposed.status(), "ok", "{}", proposed.raw);
    let proposal = proposed.field("proposal").to_owned();
    let approved = server.call(
        "approve",
        &format!(
            "{{\"proposal\":\"{proposal}\",\"by\":\"{BY}\",\"idempotency_key\":\"path-approve-1\"}}"
        ),
    );
    assert_eq!(approved.status(), "approved", "{}", approved.raw);
    let token = approved.field("token").to_owned();
    let applied = server.call(
        "apply",
        &format!(
            "{{\"proposal\":\"{proposal}\",\"token\":\"{token}\",\"idempotency_key\":\"path-apply-1\"}}"
        ),
    );
    assert_eq!(applied.status(), "applied", "{}", applied.raw);
    let shown = server.call(
        "show",
        &format!("{{\"spec\":\"{SPEC_FILE}\",\"claim\":\"claim_c\"}}"),
    );
    assert_eq!(shown.status(), "ok", "{}", shown.raw);
    assert_eq!(shown.envelope().get("items").arr().len(), 1);

    // An invariant for the claim, then its code and its test.
    let added = server.call(
        "invariant_add",
        &add_args("INV-C", "claim_c", "path-add-0001", ""),
    );
    assert_eq!(added.status(), "ok", "{}", added.raw);
    assert_eq!(added.summary("claim").str(), "claim_c");
    // Declared, with an invariant, and not covered yet.
    let uncovered = server.call("check", &coverage_args("claim_c"));
    assert!(!uncovered.is_error, "{}", uncovered.raw);
    assert_eq!(uncovered.status(), "findings");
    let code = server.call(
        "lineage_attach",
        &attach_args(
            "INV-C",
            CODE_FILE,
            "\"symbol\":\"alpha\",\"kind\":\"impl\"",
            "path-attach-001",
            &format!(",\"expect_hash\":\"{}\"", added.summary("store_hash").str()),
        ),
    );
    assert_eq!(code.status(), "ok", "{}", code.raw);
    let half = server.call("check", &coverage_args("claim_c"));
    assert_eq!(half.status(), "findings", "{}", half.raw);
    assert_eq!(
        half.envelope().get("claims_without_test").strings(),
        ["claim_c"]
    );
    let test = server.call(
        "lineage_attach",
        &attach_args(
            "INV-C",
            TEST_FILE,
            "\"lines\":\"1-3\",\"kind\":\"test\"",
            "path-attach-002",
            &format!(",\"expect_hash\":\"{}\"", code.summary("store_hash").str()),
        ),
    );
    assert_eq!(test.status(), "ok", "{}", test.raw);

    // Covered.
    let covered = server.call("check", &coverage_args("claim_c"));
    assert!(!covered.is_error, "{}", covered.raw);
    assert_eq!(covered.status(), "ok", "{}", covered.raw);
    assert_eq!(covered.envelope().get("claim_failures").num(), 0.0);
    assert!(covered
        .envelope()
        .get("claims_without_test")
        .arr()
        .is_empty());
    let claim = covered
        .envelope()
        .get("claims")
        .arr()
        .iter()
        .find(|claim| claim.get("id").str() == "claim_c")
        .expect("claim_c is in the report");
    assert_eq!(claim.get("coverage").str(), "implemented");
    assert_eq!(claim.get("invariants").strings(), ["INV-C"]);

    // It was one server all along, and it ends with exit 0.
    assert_eq!(server.child.id(), pid);
    assert_eq!(server.finish(), 0);
    assert!(ws.read(SPEC_FILE).ends_with(NEW_CLAIM));
}

// ---------------------------------------------------------------------------
// claim_attach_unknown_invariant_names_invariant_add
// ---------------------------------------------------------------------------

/// `claim_attach_unknown_invariant_names_invariant_add`: for an invariant
/// that is not in the store, `raki lineage attach` names `raki invariant
/// add`, and `raki invariant promote` only for a port candidate, in text
/// and in the JSON diagnostic; the status is `not_found`. The usage text of
/// the command and its help page say the same, and none of them tells the
/// user to run `invariant promote` first.
#[test]
fn claim_attach_unknown_invariant_names_invariant_add() {
    let ws = Workspace::new("wording");
    // A store with one invariant, so that it can be opened.
    let seeded = ws.raki(&[
        "invariant",
        "add",
        "--id",
        "INV-1",
        "--claim",
        "claim_a",
        "--title",
        "Guard holds",
        "--spec",
        SPEC_FILE,
    ]);
    assert_eq!(seeded.code, 0, "{}", seeded.stderr);
    let before = ws.store();
    let attach = [
        "lineage",
        "attach",
        "--invariant",
        "INV-404",
        "--file",
        CODE_FILE,
        "--lines",
        "1-3",
        "--by",
        BY,
    ];
    let wanted = "raki lineage attach: unknown invariant `INV-404`; add it with \
                  `raki invariant add` first (or with `raki invariant promote` for a port candidate)";
    let text = ws.raki(&attach);
    assert_eq!(text.code, 1, "{}", text.stderr);
    assert_eq!(text.stdout, "");
    assert_eq!(text.stderr.trim_end(), wanted);

    let mut with_json = attach.to_vec();
    with_json.extend_from_slice(&["--format", "json"]);
    let json = ws.raki(&with_json);
    assert_eq!(json.code, 1, "{}", json.stderr);
    let envelope = parse_json(json.stdout.trim_end()).expect("lineage attach prints JSON");
    assert_eq!(envelope.get("command").str(), "lineage-attach");
    assert_eq!(envelope.get("status").str(), "not_found");
    let diagnostics = envelope.get("diagnostics").arr();
    assert_eq!(diagnostics.len(), 1, "{}", json.stdout);
    assert_eq!(diagnostics[0].get("kind").str(), "not_found");
    assert_eq!(diagnostics[0].get("message").str(), wanted);
    assert_eq!(ws.store(), before, "an unknown invariant wrote something");

    // The usage text (printed with a usage error) and the help pages.
    let usage = ws.raki(&["lineage", "attach"]);
    assert_eq!(usage.code, 2, "{}", usage.stderr);
    let help = ws.raki(&["help", "lineage"]);
    assert_eq!(help.code, 0, "{}", help.stderr);
    for (name, shown) in [
        ("the message", &text.stderr),
        ("the JSON message", &json.stdout),
        ("the usage text", &usage.stderr),
        ("help lineage", &help.stdout),
    ] {
        let flat = shown.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains("`raki invariant add`"),
            "{name} does not name `raki invariant add`: {shown}"
        );
        assert!(
            flat.contains("`raki invariant promote` for a port candidate"),
            "{name} does not limit `invariant promote` to a port candidate: {shown}"
        );
        assert!(
            !flat.contains("promote` first") && !flat.contains("promote first"),
            "{name} says to run `invariant promote` first: {shown}"
        );
        assert!(
            flat.find("invariant add") < flat.find("invariant promote"),
            "{name} names `invariant promote` before `invariant add`: {shown}"
        );
    }
}
