//! Process tests for `raki mcp` (issue #125, ADR-0016): a stateless MCP
//! server over stdio, and the idempotency keys of the write commands.
//!
//! Each test spawns the compiled `raki mcp` (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own and speaks JSON-RPC 2.0 over its stdin and
//! stdout pipes. One test per claim, named after the claim:
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_mcp_tool_result_carries_envelope_and_next` | [`claim_mcp_tool_result_carries_envelope_and_next`] |
//! | `claim_mcp_error_outcome_is_tool_error` | [`claim_mcp_error_outcome_is_tool_error`] |
//! | `claim_mcp_server_keeps_no_call_state` | [`claim_mcp_server_keeps_no_call_state`] |
//! | `claim_mcp_write_replay_writes_once` | [`claim_mcp_write_replay_writes_once`] |
//! | `claim_mcp_stdout_is_jsonrpc_only` | [`claim_mcp_stdout_is_jsonrpc_only`] |
//! | `claim_plugin_registers_raki_mcp` | [`claim_plugin_registers_raki_mcp`] |
//! | `claim_plugin_hook_refuses_raw_spec_edits` | [`claim_plugin_hook_refuses_raw_spec_edits`] |
//! | `claim_plugin_hook_fails_closed` | [`claim_plugin_hook_fails_closed`] |
//! | `claim_mcp_approve_description_says_unattested` | [`claim_mcp_approve_description_says_unattested`] |
//! | `claim_mcp_show_result_is_bounded` | [`claim_mcp_show_result_is_bounded`] |
//! | `claim_show_names_lists_spec_vocabulary` | [`claim_show_names_lists_spec_vocabulary`] |
//! | `claim_mcp_propose_strict_names_records_nothing` | [`claim_mcp_propose_strict_names_records_nothing`] |
//!
//! plus the tool table, the protocol errors, the gates (apply before
//! approve, replayed key, wrong `expect_hash`, held lock, malformed
//! request) and the argument checks. Same style as the sibling process
//! tests: no external test crates, a small JSON parser of its own.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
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

const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

/// Contradicts nothing.
const CLEAN_FRAGMENT: &str =
    "requirement c\n  owner al\n  priority P1\n  source pol\n{\n  subject s.v\n  must x.w == 1\n}\n";

/// Another clean fragment.
const OTHER_FRAGMENT: &str =
    "requirement e\n  owner al\n  priority P1\n  source pol\n{\n  subject s.w\n  must x.v == 1\n}\n";

/// Contradicts `claim_a` at the same priority: one open conflict.
const TYING_FRAGMENT: &str =
    "requirement d\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 2\n}\n";

/// Contradicts `claim_b` at the same priority, P1, which is the priority cap
/// of `SPEC`: one open conflict that the `approve` tool can resolve. A P0
/// fragment claim is above the cap, and the tool has no argument that lifts
/// it (issue #170, ADR-0015 §9).
const TYING_AT_CAP_FRAGMENT: &str =
    "requirement d\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 2\n}\n";

/// One claim whose only assertion uses `always`, an operator the built-in
/// solver does not decide: the solver status is `unknown`.
const UNDECIDED_SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
temporal requirement routed\n  owner al\n  priority P0\n  source pol\n{\n  subject conflict.lifecycle\n  always open_conflict implies inbox_contains(decision_required_from)\n}\n";

const CODE: &str = "pub fn alpha() -> u32 {\n    1\n}\n\npub fn beta() -> u32 {\n    2\n}\n";
const SPEC_FILE: &str = "s.reqspec";
const CODE_FILE: &str = "src/lib.rs";
const BY: &str = "dev@example.com";
const STORE: &str = ".hueraki/store";
const UNKNOWN_PROPOSAL: &str = "prop-0123456789abcdef0123456789abcdef";

/// The twelve tools of ADR-0034 section 1: those of ADR-0016 §4 (the task
/// tools were cut by issue #309, the quote tool by issue #310), `show`
/// (ADR-0033 §1), `invariant_add` and `lineage_attach`.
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

/// The tools that write: they require `idempotency_key`.
const WRITE_TOOLS: [&str; 5] = [
    "propose",
    "approve",
    "apply",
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

/// A scratch project: `s.reqspec` with `claim_a` and `claim_b`, and
/// `src/lib.rs` with the functions `alpha` and `beta`. Every process runs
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
        let root = std::env::temp_dir().join(format!("raki-mcp-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(root.join("src")).expect("create temp dir");
        let ws = Workspace { root };
        ws.write(SPEC_FILE, SPEC);
        ws.write(CODE_FILE, CODE);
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

    /// Run `raki <args>` with the environment variables `env` and with
    /// `stdin` on its standard input (nothing when `None`).
    fn raki_with(&self, args: &[&str], env: &[(&str, &str)], stdin: Option<&str>) -> Run {
        let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .envs(env.iter().copied())
            .current_dir(&self.root)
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
            let mut pipe = child.stdin.take().expect("stdin is piped");
            pipe.write_all(text.as_bytes()).expect("write stdin");
        }
        let output = child.wait_with_output().expect("raki ended");
        Run {
            code: output.status.code().expect("raki exited with a code"),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
        }
    }

    /// Give `claim` an implemented invariant `id` with a span on `symbol`.
    fn link(&self, id: &str, claim: &str, symbol: &str) {
        let add = self.raki(&[
            "invariant",
            "add",
            "--id",
            id,
            "--claim",
            claim,
            "--title",
            "linked",
            "--spec",
            SPEC_FILE,
        ]);
        assert_eq!(add.code, 0, "invariant add: {}", add.stderr);
        let attach = self.raki(&[
            "lineage",
            "attach",
            "--invariant",
            id,
            "--file",
            CODE_FILE,
            "--symbol",
            symbol,
            "--by",
            BY,
            "--claim",
            claim,
            "--spec",
            SPEC_FILE,
        ]);
        assert_eq!(attach.code, 0, "lineage attach: {}", attach.stderr);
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
        Server::spawn(&self.root, &[])
    }

    /// One tool call to a server process of its own, which then ends.
    fn call_once(&self, tool: &str, arguments: &str) -> ToolResult {
        let mut server = self.server();
        let result = server.call(tool, arguments);
        server.finish();
        result
    }

    /// Send `input` to a new `raki mcp`, close its stdin and collect what
    /// it wrote.
    fn session(&self, input: &[u8]) -> Run {
        let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
            .arg("mcp")
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn raki mcp");
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let input = input.to_vec();
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let output = child.wait_with_output().expect("wait for raki mcp");
        writer.join().expect("writer thread");
        Run {
            code: output.status.code().expect("raki mcp exited with a code"),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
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

    fn next(&self) -> Vec<&str> {
        self.text.get("next").strings()
    }

    /// The envelope the command printed.
    fn envelope(&self) -> &Json {
        self.text.get("result")
    }

    /// A string field of the envelope.
    fn field(&self, key: &str) -> &str {
        self.envelope().get(key).str()
    }
}

impl Server {
    fn spawn(dir: &Path, args: &[&str]) -> Self {
        Self::spawn_with(dir, args, &[])
    }

    /// [`Server::spawn`] with the environment variables `env`, which the
    /// children of the server inherit.
    fn spawn_with(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
            .arg("mcp")
            .args(args)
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

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Write raw bytes and a line feed.
    fn send(&mut self, line: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        stdin.write_all(line).expect("write a request");
        stdin.write_all(b"\n").expect("write a line feed");
        stdin.flush().expect("flush");
    }

    /// Read one response line and parse it: it must be one JSON object with
    /// `jsonrpc` "2.0" and an `id`.
    fn receive(&mut self) -> Json {
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).expect("read a response");
        assert!(read > 0, "the server ended instead of answering");
        assert!(line.ends_with('\n'), "a response is one line: {line:?}");
        let value = parse_json(&line).unwrap_or_else(|err| panic!("not JSON ({err}): {line}"));
        assert_eq!(value.get("jsonrpc").str(), "2.0", "{line}");
        assert!(value.find("id").is_some(), "no id: {line}");
        value
    }

    /// Send one request line and read its response.
    fn exchange(&mut self, line: &str) -> Json {
        self.send(line.as_bytes());
        self.receive()
    }

    /// A request for `method` with `params` (JSON text): its response.
    fn request(&mut self, method: &str, params: &str) -> Json {
        let id = self.next_id;
        self.next_id += 1;
        let response = self.exchange(&format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":{},\"params\":{params}}}",
            quote(method)
        ));
        assert_eq!(response.get("id").num(), id as f64, "{response:?}");
        response
    }

    /// `tools/call` of `tool` with `arguments` (JSON text of an object):
    /// the raw response.
    fn call_raw(&mut self, tool: &str, arguments: &str) -> Json {
        self.request(
            "tools/call",
            &format!("{{\"name\":{},\"arguments\":{arguments}}}", quote(tool)),
        )
    }

    /// `tools/call` that must give a tool result.
    fn call(&mut self, tool: &str, arguments: &str) -> ToolResult {
        let response = self.call_raw(tool, arguments);
        let result = response
            .find("result")
            .unwrap_or_else(|| panic!("`{tool}` {arguments}: no result in {response:?}"));
        let content = result.get("content").arr();
        assert_eq!(content.len(), 1, "one content item: {response:?}");
        assert_eq!(content[0].get("type").str(), "text");
        let raw = content[0].get("text").str().to_owned();
        assert!(!raw.contains('\n'), "the text is one line: {raw}");
        let text = parse_json(&raw).unwrap_or_else(|err| panic!("text is not JSON ({err}): {raw}"));
        assert_eq!(text.get("schema").str(), "raki.mcp-result.v1", "{raw}");
        assert_eq!(text.get("tool").str(), tool, "{raw}");
        ToolResult {
            is_error: result.get("isError").bool(),
            raw,
            text,
        }
    }

    /// `tools/call` that must be refused with -32602: its message.
    fn refused(&mut self, tool: &str, arguments: &str) -> String {
        let response = self.call_raw(tool, arguments);
        let error = response
            .find("error")
            .unwrap_or_else(|| panic!("`{tool}` {arguments} was not refused: {response:?}"));
        assert_eq!(error.get("code").num(), -32602.0, "{response:?}");
        error.get("message").str().to_owned()
    }

    fn ping(&mut self) {
        let response = self.request("ping", "{}");
        assert_eq!(response.get("result"), &Json::Obj(Vec::new()));
    }

    /// Close stdin and wait: the exit code and whatever stdout still held.
    fn finish(mut self) -> (i32, String) {
        drop(self.stdin.take());
        let mut rest = String::new();
        self.stdout
            .read_to_string(&mut rest)
            .expect("read the rest of stdout");
        let status = self.child.wait().expect("wait for raki mcp");
        (status.code().expect("raki mcp exited with a code"), rest)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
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

/// The version of ADR-0012 §3, computed here and not by the code under test.
fn version_of(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// What every tool result must be (ADR-0016 §5, §6): top-level `schema`,
/// `status` and a `next` array of tool names, no `exit_code`, and `result`
/// an object or `null`.
fn assert_result_shape(result: &ToolResult, what: &str) {
    let keys = result.text.keys();
    assert_eq!(
        keys,
        ["schema", "tool", "status", "next", "result"],
        "{what}: {}",
        result.raw
    );
    assert!(!result.status().is_empty(), "{what}");
    for name in result.next() {
        assert!(
            TOOLS.contains(&name),
            "{what}: `next` names `{name}`, which is no tool: {}",
            result.raw
        );
    }
    assert!(
        !result.raw.contains("exit_code"),
        "{what}: an `exit_code` key: {}",
        result.raw
    );
    assert!(
        matches!(result.envelope(), Json::Obj(_) | Json::Null),
        "{what}: {}",
        result.raw
    );
}

/// The envelope of `result` is, byte for byte, what `raki <args>
/// --format json` prints.
fn assert_holds_cli_envelope(ws: &Workspace, result: &ToolResult, args: &[&str]) {
    let mut argv = args.to_vec();
    argv.extend_from_slice(&["--format", "json"]);
    let cli = ws.raki(&argv);
    let printed = cli.stdout.trim_end_matches('\n');
    assert!(!printed.is_empty(), "`{}` printed nothing", args.join(" "));
    assert!(
        result.raw.ends_with(&format!(",\"result\":{printed}}}")),
        "`{}`: the result does not hold the envelope unchanged\nresult: {}\ncli:    {printed}",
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

/// The result text of a replay of the call that answered `first`
/// (ADR-0016 §7): the same five keys, and as `result` the stored envelope
/// with `"replayed":true` added as its last key and nothing else changed.
fn marked_replayed(first: &str) -> String {
    let head = first
        .strip_suffix("}}")
        .expect("a result text ends with the envelope");
    format!("{head},\"replayed\":true}}}}")
}

/// `{"spec":"s.reqspec","fragment":...,"idempotency_key":...}`.
fn propose_args(fragment: &str, key: &str) -> String {
    format!(
        "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"idempotency_key\":\"{key}\"}}",
        quote(fragment)
    )
}

fn approve_args(proposal: &str, key: &str) -> String {
    format!("{{\"proposal\":\"{proposal}\",\"by\":\"{BY}\",\"idempotency_key\":\"{key}\"}}")
}

fn apply_args(proposal: &str, token: &str, key: &str) -> String {
    format!(
        "{{\"proposal\":\"{proposal}\",\"token\":{},\"idempotency_key\":\"{key}\"}}",
        quote(token)
    )
}

/// What one step of a flow gave, without the values that differ from run to
/// run (ids, tokens, dates are inside `result`, which is not compared).
type Step = (String, bool, String, Vec<String>);

fn step_of(result: &ToolResult) -> Step {
    (
        result.text.get("tool").str().to_owned(),
        result.is_error,
        result.status().to_owned(),
        result
            .next()
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
    )
}

/// The whole flow of ADR-0015 through the tools, every call made by
/// `call`: propose, approve, apply. Returns each step.
fn run_flow(mut call: impl FnMut(&str, &str) -> ToolResult) -> Vec<Step> {
    let mut steps = Vec::new();
    let proposed = call("propose", &propose_args(CLEAN_FRAGMENT, "flow-propose-1"));
    steps.push(step_of(&proposed));
    let proposal = proposed.field("proposal").to_owned();
    let approved = call("approve", &approve_args(&proposal, "flow-approve-1"));
    steps.push(step_of(&approved));
    let token = approved.field("token").to_owned();
    let applied = call("apply", &apply_args(&proposal, &token, "flow-apply-1"));
    steps.push(step_of(&applied));
    steps
}

// ---------------------------------------------------------------------------
// claim_mcp_stdout_is_jsonrpc_only
// ---------------------------------------------------------------------------

/// `claim_mcp_stdout_is_jsonrpc_only`: every line `raki mcp` writes to
/// stdout is one JSON object with `jsonrpc` "2.0" and the `id` of the
/// request it answers; a request gets exactly one line and a notification
/// none; the stderr of a command reaches the stderr of the server and never
/// its stdout; end of input ends the process with exit 0.
#[test]
fn claim_mcp_stdout_is_jsonrpc_only() {
    let ws = Workspace::new("stdout");
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","method":"no/such/notification","params":{}}"#,
        "",
        r#"{"jsonrpc":"2.0","id":"two","method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
        // A command that writes to its stderr and fails.
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"check","arguments":{"spec":"no-such.reqspec"}}}"#,
        // A command that succeeds.
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"check","arguments":{"spec":"s.reqspec"}}}"#,
        "this is not json",
        r#"{"jsonrpc":"2.0","id":6,"method":"no/such/method"}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"approve","arguments":{"proposal":"prop-0123456789abcdef0123456789abcdef","by":"dev@example.com","idempotency_key":"key-00000001"}}}"#,
        // A response to a request the server never sent.
        r#"{"jsonrpc":"2.0","id":99,"result":{}}"#,
        // The last line has no line feed.
        r#"{"jsonrpc":"2.0","id":8,"method":"ping"}"#,
    ]
    .join("\n");
    let run = ws.session(input.as_bytes());
    assert_eq!(run.code, 0, "end of input is exit 0: {}", run.stderr);
    assert!(run.stdout.ends_with('\n'), "{:?}", run.stdout);

    let lines: Vec<&str> = run.stdout.lines().collect();
    let mut ids = Vec::new();
    for line in &lines {
        let value = parse_json(line).unwrap_or_else(|err| panic!("not JSON ({err}): {line}"));
        assert!(matches!(value, Json::Obj(_)), "{line}");
        assert_eq!(value.get("jsonrpc").str(), "2.0", "{line}");
        // Exactly one of `result` and `error`.
        assert!(
            value.find("result").is_some() != value.find("error").is_some(),
            "{line}"
        );
        ids.push(match value.get("id") {
            Json::Num(n) => format!("{n}"),
            Json::Str(s) => s.clone(),
            Json::Null => "null".to_owned(),
            other => panic!("id {other:?} in {line}"),
        });
    }
    // One line per request, in order; none for the two notifications, the
    // blank line and the stray response.
    assert_eq!(
        ids,
        ["1", "two", "3", "4", "5", "null", "6", "7", "8"],
        "{}",
        run.stdout
    );
    // The stderr of the commands went to the stderr of the server.
    assert!(
        run.stderr
            .contains("raki check: failed to read no-such.reqspec"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("raki approve:"), "{}", run.stderr);
    // No stdout line is a stderr line of a command.
    for line in &lines {
        assert!(line.starts_with("{\"jsonrpc\":\"2.0\",\"id\":"), "{line}");
    }

    // `raki mcp` takes no argument: a usage error, nothing on stdout, and
    // nothing read.
    {
        let output = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(["mcp", "--stdio"])
            .current_dir(&ws.root)
            .stdin(Stdio::null())
            .output()
            .expect("spawn raki");
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("usage: raki mcp"));
    }
}

// ---------------------------------------------------------------------------
// claim_mcp_tool_result_carries_envelope_and_next
// ---------------------------------------------------------------------------

/// `claim_mcp_tool_result_carries_envelope_and_next`: the text of every
/// `tools/call` result, for each of the twelve tools, is one JSON object
/// on one line with top-level `schema`, `status` and a `next` array of tool
/// names, without `exit_code`, that holds unchanged the envelope the same
/// command prints under `--format json`. `next` follows the
/// flow: after a stored propose it names approve, after approve apply,
/// and after an applied apply neither.
#[test]
fn claim_mcp_tool_result_carries_envelope_and_next() {
    let ws = Workspace::new("result");
    ws.write("conflict.reqspec", &format!("{SPEC}{TYING_FRAGMENT}"));
    ws.write("undecided.reqspec", UNDECIDED_SPEC);
    let mut server = ws.server();
    let mut called: BTreeSet<&str> = BTreeSet::new();
    let mut call = |server: &mut Server, tool: &'static str, arguments: &str| {
        let result = server.call(tool, arguments);
        assert_result_shape(&result, tool);
        called.insert(tool);
        result
    };

    // The read tools: the envelope is the one the command line prints.
    let spec_arg = format!("{{\"spec\":\"{SPEC_FILE}\"}}");
    let check = call(&mut server, "check", &spec_arg);
    assert_holds_cli_envelope(&ws, &check, &["check", SPEC_FILE]);
    assert_eq!(check.status(), "ok");
    assert_eq!(check.next(), ["conflicts"]);
    assert_eq!(check.field("schema"), "raki.spec-report.v1");

    let sat = call(&mut server, "conflicts", &spec_arg);
    assert_holds_cli_envelope(&ws, &sat, &["conflicts", SPEC_FILE]);
    assert_eq!(sat.status(), "ok");
    assert!(sat.next().is_empty());

    let conflicts = call(&mut server, "conflicts", "{\"spec\":\"conflict.reqspec\"}");
    assert_holds_cli_envelope(&ws, &conflicts, &["conflicts", "conflict.reqspec"]);
    assert_eq!(conflicts.status(), "conflicts");
    assert_eq!(conflicts.next(), ["propose"]);
    assert!(!conflicts.is_error);

    let rank = call(&mut server, "rank", &spec_arg);
    assert_holds_cli_envelope(&ws, &rank, &["rank", SPEC_FILE]);

    let inbox = call(
        &mut server,
        "inbox",
        &format!("{{\"spec\":\"{SPEC_FILE}\",\"email\":\"al@example.com\"}}"),
    );
    assert_holds_cli_envelope(&ws, &inbox, &["inbox", SPEC_FILE, "al@example.com"]);
    assert_eq!(inbox.status(), "ok");

    let lineage = call(
        &mut server,
        "lineage",
        &format!("{{\"spec\":\"{SPEC_FILE}\",\"node\":\"claim:claim_a\"}}"),
    );
    assert_holds_cli_envelope(&ws, &lineage, &["lineage", SPEC_FILE, "claim:claim_a"]);
    assert_eq!(lineage.status(), "ok");

    let show = call(&mut server, "show", &spec_arg);
    assert_holds_cli_envelope(&ws, &show, &["show", SPEC_FILE, "--limit", "50"]);
    assert_eq!(show.status(), "ok");
    assert!(show.next().is_empty());

    // `backlog` prints a report without `status`: it is derived.
    ws.write("reqs/README.md", "nothing here\n");
    let backlog = call(&mut server, "backlog", "{\"root\":\"reqs\"}");
    assert_holds_cli_envelope(&ws, &backlog, &["backlog", "--root", "reqs"]);
    assert_eq!(backlog.status(), "ok");
    assert!(
        backlog.envelope().find("backlog").is_some(),
        "{}",
        backlog.raw
    );

    // The flow in the order of the issue: propose, approve, apply.
    let proposed = call(
        &mut server,
        "propose",
        &propose_args(CLEAN_FRAGMENT, "result-propose-1"),
    );
    assert_eq!(proposed.status(), "ok");
    assert_eq!(proposed.next(), ["approve"]);
    assert_eq!(proposed.field("schema"), "raki.proposal.v1");
    let proposal = proposed.field("proposal").to_owned();
    assert!(is_proposal_id(&proposal), "{proposal}");
    // The fragment went in as text: the stored one has its bytes.
    assert_eq!(
        ws.read(&format!("{STORE}/proposals/{proposal}.fragment")),
        CLEAN_FRAGMENT
    );

    let approved = call(
        &mut server,
        "approve",
        &approve_args(&proposal, "result-approve-1"),
    );
    assert_eq!(approved.status(), "approved");
    assert_eq!(approved.next(), ["apply"]);
    let token = approved.field("token").to_owned();
    assert!(is_approval_token(&token), "{token}");

    let applied = call(
        &mut server,
        "apply",
        &apply_args(&proposal, &token, "result-apply-1"),
    );
    assert_eq!(applied.status(), "applied");
    assert!(!applied.is_error);
    assert!(applied.next().is_empty(), "{}", applied.raw);
    assert_eq!(ws.read(SPEC_FILE), format!("{SPEC}{CLEAN_FRAGMENT}"));

    // A result with `isError` true has the same shape.
    let unknown = call(
        &mut server,
        "approve",
        &approve_args(UNKNOWN_PROPOSAL, "result-approve-2"),
    );
    assert!(unknown.is_error);
    assert_eq!(unknown.status(), "missing_input");
    assert_eq!(unknown.next(), ["propose"]);

    // A command whose successful JSON is not the envelope still prints the
    // error envelope on exit 2 (ADR-0031 section 3): the status is the one
    // of the envelope, not one derived from the exit code.
    let bad_root = call(
        &mut server,
        "backlog",
        "{\"root\":\"reqs\",\"severity\":\"loud\"}",
    );
    assert!(bad_root.is_error);
    assert_eq!(bad_root.status(), "usage_error");
    let envelope = bad_root.envelope();
    assert_eq!(envelope.get("schema").str(), "raki.spec-report.v1");
    assert_eq!(envelope.get("command").str(), "backlog");
    assert_eq!(envelope.get("status").str(), "usage_error");
    assert!(envelope.get("items").arr().is_empty(), "{}", bad_root.raw);
    assert!(!envelope.get("diagnostics").messages().is_empty());
    assert_eq!(
        envelope.get("diagnostics").arr()[0].get("kind").str(),
        "usage"
    );
    assert!(!bad_root.raw.contains("exit_code"), "{}", bad_root.raw);

    // The two tools that link code (ADR-0034): the envelope of a store
    // command.
    let added = call(
        &mut server,
        "invariant_add",
        &format!(
            "{{\"id\":\"INV-R1\",\"claim\":\"claim_a\",\"title\":\"t\",\"spec\":\"{SPEC_FILE}\",\"idempotency_key\":\"result-add-0001\"}}"
        ),
    );
    assert_eq!(added.status(), "ok", "{}", added.raw);
    assert_eq!(added.field("command"), "invariant-add");
    assert!(added.next().is_empty());
    let attached = call(
        &mut server,
        "lineage_attach",
        &format!(
            "{{\"invariant\":\"INV-R1\",\"file\":\"{CODE_FILE}\",\"by\":\"{BY}\",\"symbol\":\"alpha\",\"idempotency_key\":\"result-attach-0001\"}}"
        ),
    );
    assert_eq!(attached.status(), "ok", "{}", attached.raw);
    assert_eq!(attached.field("command"), "lineage-attach");
    assert!(attached.next().is_empty());

    let all: BTreeSet<&str> = TOOLS.into_iter().collect();
    assert_eq!(called, all, "every tool was called");
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// claim_mcp_error_outcome_is_tool_error
// ---------------------------------------------------------------------------

/// `claim_mcp_error_outcome_is_tool_error`: `isError` is true exactly when
/// the command ended outside the presence band, and the result then still
/// carries the status of the command and `next`. A finding (an unknown
/// conflicts run, conflicts) is not an error, and its status is never
/// `ok`. Asserted for conflicts and apply, and for
/// the other gates.
#[test]
fn claim_mcp_error_outcome_is_tool_error() {
    let ws = Workspace::new("error");
    ws.write("undecided.reqspec", UNDECIDED_SPEC);
    ws.write("broken.reqspec", "module m\nthis is not a spec\n");
    let mut server = ws.server();

    // conflicts: ok, a finding, an error.
    let sat = server.call("conflicts", &format!("{{\"spec\":\"{SPEC_FILE}\"}}"));
    assert_eq!((sat.is_error, sat.status()), (false, "ok"));
    let unknown = server.call("conflicts", "{\"spec\":\"undecided.reqspec\"}");
    assert!(
        !unknown.is_error,
        "a finding is not an error: {}",
        unknown.raw
    );
    assert_eq!(unknown.status(), "unknown");
    assert_ne!(unknown.status(), "ok");
    assert_eq!(unknown.next(), ["propose"]);
    assert_holds_cli_envelope(&ws, &unknown, &["conflicts", "undecided.reqspec"]);
    let unreadable = server.call("conflicts", "{\"spec\":\"no-such.reqspec\"}");
    assert!(unreadable.is_error);
    assert_eq!(unreadable.status(), "missing_input");
    assert!(unreadable.next().is_empty());
    assert_holds_cli_envelope(&ws, &unreadable, &["conflicts", "no-such.reqspec"]);
    // A spec that does not parse is exit 1: a finding, and not `ok`.
    let broken = server.call("check", "{\"spec\":\"broken.reqspec\"}");
    assert!(!broken.is_error, "{}", broken.raw);
    assert_eq!(broken.status(), "parse_error");

    // apply: refused before approve, with a wrong token, for an unknown
    // proposal; then applied.
    let proposed = server.call("propose", &propose_args(CLEAN_FRAGMENT, "error-propose-1"));
    assert!(!proposed.is_error);
    let proposal = proposed.field("proposal").to_owned();
    let wrong_token = format!("appr-{}", "0".repeat(64));
    let before = ws.everything();
    let early = server.call(
        "apply",
        &apply_args(&proposal, &wrong_token, "error-apply-1"),
    );
    assert!(early.is_error, "apply before approve: {}", early.raw);
    assert_eq!(early.status(), "not_permitted");
    assert_eq!(early.next(), ["approve"]);
    assert_eq!(early.field("proposal"), proposal);
    let nowhere = server.call(
        "apply",
        &apply_args(UNKNOWN_PROPOSAL, &wrong_token, "error-apply-2"),
    );
    assert!(nowhere.is_error);
    assert_eq!(nowhere.status(), "missing_input");
    assert_eq!(nowhere.next(), ["propose"]);
    assert_eq!(ws.everything(), before, "a refused apply wrote something");

    let approved = server.call("approve", &approve_args(&proposal, "error-approve-1"));
    assert!(!approved.is_error);
    let token = approved.field("token").to_owned();
    let before = ws.everything();
    let wrong = server.call(
        "apply",
        &apply_args(&proposal, &wrong_token, "error-apply-3"),
    );
    assert!(wrong.is_error);
    assert_eq!(wrong.status(), "not_permitted");
    assert_eq!(wrong.next(), ["apply"]);
    let twice = server.call("approve", &approve_args(&proposal, "error-approve-2"));
    assert!(twice.is_error);
    assert_eq!(twice.status(), "not_permitted");
    assert_eq!(ws.everything(), before, "a refusal wrote something");

    let applied = server.call("apply", &apply_args(&proposal, &token, "error-apply-4"));
    assert!(!applied.is_error, "{}", applied.raw);
    assert_eq!(applied.status(), "applied");
    let again = server.call("apply", &apply_args(&proposal, &token, "error-apply-5"));
    assert!(again.is_error);
    assert_eq!(again.status(), "not_permitted");
    assert!(again.next().is_empty());

    // A stored proposal with an open conflict is a finding; approving it
    // without a resolution is refused.
    let tying = server.call("propose", &propose_args(TYING_FRAGMENT, "error-propose-2"));
    assert!(!tying.is_error, "{}", tying.raw);
    assert_eq!(tying.status(), "conflicts");
    assert_eq!(tying.next(), ["approve", "propose"]);
    let open = server.call(
        "approve",
        &approve_args(tying.field("proposal"), "error-approve-3"),
    );
    assert!(open.is_error);
    assert_eq!(open.status(), "not_permitted");
    assert_eq!(open.next(), ["approve", "propose"]);

    // After every failed call the server still answers.
    server.ping();
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// claim_mcp_server_keeps_no_call_state
// ---------------------------------------------------------------------------

/// `claim_mcp_server_keeps_no_call_state`: the spec path, the store
/// directory, the proposal id and the token
/// are arguments of each call and are never remembered; the server holds
/// neither `store.lock` nor an open file of the workspace between two
/// requests; a flow whose calls each go to a separate `raki mcp` process
/// gives what one process gives.
#[test]
fn claim_mcp_server_keeps_no_call_state() {
    // One process for the whole flow.
    let one = Workspace::new("state-one");
    let mut server = one.server();
    let pid = server.pid();
    let one_root = one.root.clone();
    let one_lock = one.lock_file();
    let together = run_flow(|tool, arguments| {
        let result = server.call(tool, arguments);
        // Between two requests: no lock, and no open file of the workspace.
        assert!(!one_lock.exists(), "store.lock after `{tool}`");
        let fds = PathBuf::from(format!("/proc/{pid}/fd"));
        if let Ok(entries) = std::fs::read_dir(&fds) {
            for entry in entries.flatten() {
                if let Ok(target) = std::fs::read_link(entry.path()) {
                    assert!(
                        !target.starts_with(&one_root),
                        "the server holds {} open after `{tool}`",
                        target.display()
                    );
                }
            }
        }
        result
    });
    assert_eq!(server.finish().0, 0);

    // A process per call.
    let many = Workspace::new("state-many");
    let apart = run_flow(|tool, arguments| many.call_once(tool, arguments));
    assert_eq!(apart, together);
    let expected: Vec<Step> = [
        ("propose", "ok", vec!["approve"]),
        ("approve", "approved", vec!["apply"]),
        ("apply", "applied", vec![]),
    ]
    .into_iter()
    .map(|(tool, status, next)| {
        (
            tool.to_owned(),
            false,
            status.to_owned(),
            next.into_iter().map(str::to_owned).collect(),
        )
    })
    .collect();
    assert_eq!(together, expected);
    // Both ways left the same spec and the same kinds of files.
    assert_eq!(one.read(SPEC_FILE), many.read(SPEC_FILE));
    let kinds = |ws: &Workspace| -> Vec<String> {
        let mut kinds: Vec<String> = ws
            .store()
            .keys()
            .map(|name| {
                let dir = name.split('/').next().unwrap_or_default();
                let suffix = name.split_once('.').map_or("", |(_, suffix)| suffix);
                format!("{dir}:{suffix}")
            })
            .collect();
        kinds.sort();
        kinds
    };
    assert_eq!(kinds(&one), kinds(&many));

    // Nothing is remembered: a store named in one call is not the store of
    // the next call, and a proposal of one call is not a default.
    let ws = Workspace::new("state-args");
    let mut server = ws.server();
    let proposed = server.call(
        "propose",
        &format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"store\":\"alt-store\",\"idempotency_key\":\"state-propose-1\"}}",
            quote(CLEAN_FRAGMENT)
        ),
    );
    assert_eq!(proposed.status(), "ok", "{}", proposed.raw);
    let proposal = proposed.field("proposal").to_owned();
    assert!(ws.root.join("alt-store/proposals").is_dir());
    assert!(!ws.store_dir().exists(), "the default store was touched");
    // Without `store` the next call reads the default store, which has no
    // such proposal.
    let elsewhere = server.call("approve", &approve_args(&proposal, "state-approve-0"));
    assert!(elsewhere.is_error);
    assert_eq!(elsewhere.status(), "missing_input");
    // With it, the proposal is found.
    let found = server.call(
        "approve",
        &format!(
            "{{\"proposal\":\"{proposal}\",\"by\":\"{BY}\",\"store\":\"alt-store\",\"idempotency_key\":\"state-approve-2\"}}"
        ),
    );
    assert_eq!(found.status(), "approved", "{}", found.raw);
    // The handles are required arguments: none is filled in.
    for (tool, arguments) in [
        (
            "propose",
            "{\"fragment\":\"x\",\"idempotency_key\":\"state-propose-2\"}".to_owned(),
        ),
        (
            "approve",
            format!("{{\"by\":\"{BY}\",\"idempotency_key\":\"state-approve-1\"}}"),
        ),
        (
            "apply",
            format!(
                "{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"idempotency_key\":\"state-apply-1\"}}"
            ),
        ),
        ("check", "{}".to_owned()),
    ] {
        let message = server.refused(tool, &arguments);
        assert!(
            message.contains("requires the argument"),
            "{tool}: {message}"
        );
    }
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// claim_mcp_write_replay_writes_once
// ---------------------------------------------------------------------------

/// `claim_mcp_write_replay_writes_once`: a second write call with the same
/// `idempotency_key`, tool and arguments, from the same or another server
/// process, writes nothing more (the store directory and the spec are
/// byte-identical) and names the proposal id of the first call.
/// The same key with another tool or other arguments is refused with
/// `isError` true and nothing written. Covered for propose, approve and
/// apply.
#[test]
fn claim_mcp_write_replay_writes_once() {
    let ws = Workspace::new("replay");
    ws.link("REQ-INV-001", "claim_a", "alpha");
    let store_txt = ws.read(&format!("{STORE}/store.txt"));
    let mut server = ws.server();

    /// The same call again, on this server and on a new one: the same
    /// result text with the stored envelope marked as replayed, and not
    /// one byte of the workspace changed.
    fn replayed(
        ws: &Workspace,
        server: &mut Server,
        tool: &str,
        arguments: &str,
        first: &ToolResult,
    ) {
        let before = ws.everything();
        let again = server.call(tool, arguments);
        assert!(
            !first.raw.contains("\"replayed\""),
            "a first answer has no marker: {}",
            first.raw
        );
        let marked = marked_replayed(&first.raw);
        assert_eq!(again.raw, marked, "`{tool}` replayed on the same server");
        assert_result_shape(&again, tool);
        assert_eq!(again.is_error, first.is_error);
        assert_eq!(
            ws.everything(),
            before,
            "a replayed `{tool}` wrote something"
        );
        let other = ws.call_once(tool, arguments);
        assert_eq!(other.raw, marked, "`{tool}` replayed on another server");
        assert_eq!(
            ws.everything(),
            before,
            "a replayed `{tool}` wrote something"
        );
    }

    /// The same key with another call: refused, nothing written.
    fn reused(ws: &Workspace, server: &mut Server, tool: &str, arguments: &str) {
        let before = ws.everything();
        let refused = server.call(tool, arguments);
        assert!(refused.is_error, "`{tool}` {arguments}: {}", refused.raw);
        assert_eq!(refused.status(), "not_permitted", "{}", refused.raw);
        assert_eq!(
            ws.everything(),
            before,
            "a refused `{tool}` wrote something"
        );
    }

    let count = |dir: &str, suffix: &str| {
        ws.store()
            .keys()
            .filter(|name| name.starts_with(dir) && name.ends_with(suffix))
            .count()
    };

    // propose: the fragment is part of the call.
    let propose = propose_args(CLEAN_FRAGMENT, "replay-propose-1");
    let proposed = server.call("propose", &propose);
    assert_eq!(proposed.status(), "ok");
    let proposal = proposed.field("proposal").to_owned();
    replayed(&ws, &mut server, "propose", &propose, &proposed);
    assert_eq!(count("proposals/", ".proposal"), 1, "no second proposal");
    reused(
        &ws,
        &mut server,
        "propose",
        &propose_args(OTHER_FRAGMENT, "replay-propose-1"),
    );
    // Another tool with that key.
    reused(
        &ws,
        &mut server,
        "approve",
        &approve_args(&proposal, "replay-propose-1"),
    );
    assert_eq!(count("proposals/", ".proposal"), 1);

    // approve: the replay has no token, and no token is in the store.
    let approve = approve_args(&proposal, "replay-approve-1");
    let approved = server.call("approve", &approve);
    assert_eq!(approved.status(), "approved");
    let token = approved.field("token").to_owned();
    assert!(is_approval_token(&token));
    let before = ws.everything();
    for again in [
        server.call("approve", &approve),
        ws.call_once("approve", &approve),
    ] {
        assert!(!again.is_error, "{}", again.raw);
        assert_eq!(again.status(), "approved");
        assert_eq!(again.field("proposal"), proposal);
        assert_eq!(again.envelope().get("token"), &Json::Null, "{}", again.raw);
        assert_eq!(again.next(), ["apply"]);
        assert!(
            !again.raw.contains("appr-"),
            "a second token: {}",
            again.raw
        );
    }
    assert_eq!(
        ws.everything(),
        before,
        "a replayed approve wrote something"
    );
    assert_eq!(count("proposals/", ".approval"), 1);
    for (name, bytes) in ws.store() {
        assert!(
            !String::from_utf8_lossy(&bytes).contains(&token),
            "{name} holds the approval token"
        );
        assert!(
            !String::from_utf8_lossy(&bytes).contains("appr-"),
            "{name} holds a token"
        );
    }

    // apply: the spec is written once.
    let apply = apply_args(&proposal, &token, "replay-apply-1");
    let applied = server.call("apply", &apply);
    assert_eq!(applied.status(), "applied");
    let spec_after = ws.read(SPEC_FILE);
    assert_eq!(spec_after, format!("{SPEC}{CLEAN_FRAGMENT}"));
    replayed(&ws, &mut server, "apply", &apply, &applied);
    assert_eq!(ws.read(SPEC_FILE), spec_after, "no second spec write");
    assert_eq!(count("proposals/", ".applied"), 1);
    // Without the key the second apply is the refusal of ADR-0015.
    let plain = server.call("apply", &apply_args(&proposal, &token, "replay-apply-2"));
    assert_eq!(plain.status(), "not_permitted");
    // The key of the apply with another token is another call.
    reused(
        &ws,
        &mut server,
        "apply",
        &apply_args(
            &proposal,
            &format!("appr-{}", "0".repeat(64)),
            "replay-apply-1",
        ),
    );

    // The records are files of their own, named by a digest, and
    // `store.txt` was never written.
    assert_eq!(ws.read(&format!("{STORE}/store.txt")), store_txt);
    let records: Vec<String> = ws
        .store()
        .keys()
        .filter(|name| name.starts_with("idempotency/"))
        .cloned()
        .collect();
    // propose-1, approve-1, apply-1.
    assert_eq!(records.len(), 3, "{records:?}");
    for name in &records {
        let stem = name
            .strip_prefix("idempotency/")
            .and_then(|rest| rest.strip_suffix(".key"))
            .unwrap_or_else(|| panic!("{name}"));
        assert!(is_lower_hex(stem, 64), "{name} is not named by a digest");
        assert!(!name.contains("replay-"), "{name} holds the key");
    }
    assert!(!ws.lock_file().exists());
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// The tool table
// ---------------------------------------------------------------------------

/// `tools/list` returns exactly the twelve tools, each with a description
/// of at most 120 characters and an `inputSchema` of type object that lists
/// its required arguments and sets `additionalProperties` false; the write
/// tools, and only they, require a string `idempotency_key`.
#[test]
fn tools_list_names_the_twelve_tools_with_closed_schemas() {
    let ws = Workspace::new("list");
    let mut server = ws.server();
    // No `initialize` was sent.
    let response = server.request("tools/list", "{}");
    let tools = response.get("result").get("tools").arr();
    let names: Vec<&str> = tools.iter().map(|tool| tool.get("name").str()).collect();
    assert_eq!(names, TOOLS);

    let required_of: BTreeMap<&str, Vec<&str>> = [
        ("check", vec!["spec"]),
        ("conflicts", vec!["spec"]),
        ("rank", vec!["spec"]),
        ("backlog", vec!["root"]),
        ("inbox", vec!["spec", "email"]),
        ("lineage", vec!["spec", "node"]),
        ("propose", vec!["spec", "fragment", "idempotency_key"]),
        ("approve", vec!["proposal", "by", "idempotency_key"]),
        ("apply", vec!["proposal", "token", "idempotency_key"]),
        ("show", vec!["spec"]),
        (
            "invariant_add",
            vec!["id", "claim", "title", "spec", "idempotency_key"],
        ),
        ("lineage_attach", vec!["by", "idempotency_key"]),
    ]
    .into_iter()
    .collect();
    for tool in tools {
        let name = tool.get("name").str();
        let description = tool.get("description").str();
        assert!(!description.is_empty(), "{name}");
        assert!(
            description.chars().count() <= 120,
            "{name}: the description has {} characters",
            description.chars().count()
        );
        let schema = tool.get("inputSchema");
        assert_eq!(schema.get("type").str(), "object", "{name}");
        assert_eq!(
            schema.get("additionalProperties"),
            &Json::Bool(false),
            "{name}"
        );
        assert_eq!(
            schema.get("required").strings(),
            required_of[name],
            "{name}"
        );
        let properties = schema.get("properties");
        for required in schema.get("required").strings() {
            assert!(properties.find(required).is_some(), "{name}.{required}");
        }
        for key in properties.keys() {
            let kind = properties.get(key).get("type").str();
            let expected = match key {
                "claims" | "resolve" | "retire" | "supersede" => "array",
                "names" | "strict_names" | "coverage" | "strict" | "require_test"
                | "require_discharge" => "boolean",
                "limit" | "after" => "integer",
                _ => "string",
            };
            assert_eq!(kind, expected, "{name}.{key}");
        }
        let has_key = properties.find("idempotency_key").is_some();
        assert_eq!(has_key, WRITE_TOOLS.contains(&name), "{name}");
    }
    // `apply` takes `expect_hash`, and so do the two tools that write the
    // store (ADR-0034): their commands accept `--expect-hash`.
    let with_version: Vec<&str> = tools
        .iter()
        .filter(|tool| {
            tool.get("inputSchema")
                .get("properties")
                .find("expect_hash")
                .is_some()
        })
        .map(|tool| tool.get("name").str())
        .collect();
    assert_eq!(with_version, ["apply", "invariant_add", "lineage_attach"]);
    let schema_of = |name: &str| {
        tools
            .iter()
            .find(|tool| tool.get("name").str() == name)
            .unwrap_or_else(|| panic!("no tool `{name}`"))
            .get("inputSchema")
    };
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
    assert_eq!(
        schema_of("lineage_attach")
            .get("properties")
            .get("kind")
            .get("enum")
            .strings(),
        ["impl", "test"]
    );
    let show = schema_of("show");
    assert_eq!(
        show.get("properties").keys(),
        ["spec", "claim", "subject", "names", "limit", "after"]
    );
    let limit = show.get("properties").get("limit");
    assert_eq!(limit.get("minimum").num(), 1.0);
    assert_eq!(limit.get("maximum").num(), 200.0);
    let after = show.get("properties").get("after");
    assert_eq!(after.get("minimum").num(), 0.0);
    assert_eq!(after.find("maximum"), None);
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// Protocol: methods and error codes
// ---------------------------------------------------------------------------

fn error_code(response: &Json) -> f64 {
    response
        .find("error")
        .unwrap_or_else(|| panic!("no error in {response:?}"))
        .get("code")
        .num()
}

/// `initialize`, `ping`, `tools/list` and `tools/call` are answered, the
/// last two with or without `initialize`; an unknown method is -32601, a
/// line that is not JSON -32700 with `id` null, a value that is not a
/// request object -32600, and an unknown tool or arguments that do not fit
/// the schema -32602 with no command run.
#[test]
fn methods_are_answered_and_errors_have_their_codes() {
    let ws = Workspace::new("methods");
    let mut server = ws.server();

    // Before any `initialize`.
    let check = server.call("check", &format!("{{\"spec\":\"{SPEC_FILE}\"}}"));
    assert_eq!(check.status(), "ok");

    let init = server.request(
        "initialize",
        "{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{},\"clientInfo\":{\"name\":\"t\",\"version\":\"0\"}}",
    );
    let result = init.get("result");
    assert_eq!(result.get("protocolVersion").str(), "2025-03-26");
    assert!(result.get("capabilities").find("tools").is_some());
    assert_eq!(result.get("serverInfo").get("name").str(), "raki");
    assert_eq!(
        result.get("serverInfo").get("version").str(),
        env!("CARGO_PKG_VERSION")
    );
    // A version the server does not know is answered with one it does.
    let init = server.request("initialize", "{\"protocolVersion\":\"1999-01-01\"}");
    assert_eq!(
        init.get("result").get("protocolVersion").str(),
        "2025-11-25"
    );
    let init = server.request("initialize", "{}");
    assert_eq!(
        init.get("result").get("protocolVersion").str(),
        "2025-11-25"
    );
    server.ping();
    // A string id comes back as that string.
    let response = server.exchange(r#"{"jsonrpc":"2.0","id":"a \"b\"","method":"ping"}"#);
    assert_eq!(response.get("id").str(), "a \"b\"");

    // -32601.
    let response = server.request("resources/list", "{}");
    assert_eq!(error_code(&response), -32601.0);
    let response = server.request("tools/unknown", "{}");
    assert_eq!(error_code(&response), -32601.0);

    // -32700, with `id` null.
    for line in [
        "{",
        "nope",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"} x",
        "[1,2",
        "'a'",
    ] {
        let response = server.exchange(line);
        assert_eq!(error_code(&response), -32700.0, "{line}");
        assert_eq!(response.get("id"), &Json::Null, "{line}");
    }

    // -32600.
    for line in [
        "[]",
        "[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]",
        "7",
        "\"ping\"",
        "null",
        "{}",
        "{\"id\":1,\"method\":\"ping\"}",
        "{\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"ping\"}",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":7}",
        "{\"jsonrpc\":\"2.0\",\"id\":1}",
        "{\"jsonrpc\":\"2.0\",\"id\":true,\"method\":\"ping\"}",
        "{\"jsonrpc\":\"2.0\",\"id\":1.5,\"method\":\"ping\"}",
        "{\"jsonrpc\":\"2.0\",\"id\":[1],\"method\":\"ping\"}",
    ] {
        let response = server.exchange(line);
        assert_eq!(error_code(&response), -32600.0, "{line}");
        assert_eq!(response.get("id"), &Json::Null, "{line}");
    }

    // -32602: nothing runs, so nothing is written.
    let before = ws.everything();
    assert!(server
        .refused("no_such_tool", "{}")
        .contains("unknown tool"));
    assert!(server.refused("task start", "{}").contains("unknown tool"));
    for params in [
        "[]",
        "\"check\"",
        "{}",
        "{\"name\":7}",
        "{\"arguments\":{}}",
    ] {
        let response = server.request("tools/call", params);
        assert_eq!(error_code(&response), -32602.0, "{params}");
    }
    let response = server.exchange(r#"{"jsonrpc":"2.0","id":5,"method":"tools/call"}"#);
    assert_eq!(error_code(&response), -32602.0);
    for (tool, arguments) in [
        ("check", "{}"),
        ("check", "[]"),
        ("check", "\"s.reqspec\""),
        ("check", "{\"spec\":7}"),
        ("check", "{\"spec\":null}"),
        ("check", "{\"spec\":[\"s.reqspec\"]}"),
        ("check", "{\"spec\":\"\"}"),
        ("check", "{\"spec\":\"s.reqspec\",\"closure\":\"yes\"}"),
        ("check", "{\"spec\":\"s.reqspec\",\"store\":\".hueraki/store\"}"),
        ("check", "{\"spec\":\"s.reqspec\",\"idempotency_key\":\"key-00000001\"}"),
        ("propose", "{\"spec\":\"s.reqspec\",\"fragment\":7,\"idempotency_key\":\"key-00000001\"}"),
        ("propose", "{\"spec\":\"s.reqspec\",\"fragment\":\"x\",\"record\":\"no\",\"idempotency_key\":\"key-00000001\"}"),
        ("lineage", "{\"spec\":\"attach\",\"node\":\"claim:claim_a\"}"),
    ] {
        server.refused(tool, arguments);
    }
    assert_eq!(ws.everything(), before, "a refused call wrote something");
    assert!(!ws.store_dir().exists());
    server.ping();
    assert_eq!(server.finish().0, 0);
}

/// No input ends or hangs the server: after a malformed line, invalid
/// UTF-8, an unpaired surrogate escape, a duplicate key, a number out of
/// range, nesting deeper than 32 levels, a line longer than the limit and a
/// failed tool call, the next `ping` on the same pipe is answered.
#[test]
fn no_malformed_input_ends_the_server() {
    let ws = Workspace::new("malformed_input");
    let mut server = ws.server();
    let ping = r#","method":"ping"}"#;
    let nested = |depth: usize| {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":{{\"x\":{}{}}}}}",
            "[".repeat(depth),
            "]".repeat(depth)
        )
    };
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("malformed line", b"{\"jsonrpc\":\"2.0\",\"id\":1,".to_vec()),
        ("bare word", b"hello".to_vec()),
        (
            "trailing comma",
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",}".to_vec(),
        ),
        (
            "invalid UTF-8",
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"pi\xff\xfeng\"}".to_vec(),
        ),
        (
            "truncated UTF-8",
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"\xe2\x82\"}".to_vec(),
        ),
        (
            "unpaired high surrogate",
            format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"x\":\"\\ud83d\"{ping}").into_bytes(),
        ),
        (
            "unpaired low surrogate",
            format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"x\":\"\\ude00\"{ping}").into_bytes(),
        ),
        (
            "high surrogate and no low one",
            format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"x\":\"\\ud83d\\u0041\"{ping}").into_bytes(),
        ),
        (
            "truncated escape",
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"\\u12".to_vec(),
        ),
        (
            "duplicate key",
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"id\":2,\"method\":\"ping\"}".to_vec(),
        ),
        (
            "duplicate nested key",
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":{\"a\":1,\"a\":2}}"
                .to_vec(),
        ),
        (
            "number out of range",
            b"{\"jsonrpc\":\"2.0\",\"id\":1e999,\"method\":\"ping\"}".to_vec(),
        ),
        (
            "number out of range in params",
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":{\"n\":-1e400}}"
                .to_vec(),
        ),
        (
            "leading zero",
            b"{\"jsonrpc\":\"2.0\",\"id\":01,\"method\":\"ping\"}".to_vec(),
        ),
        (
            "bare minus",
            b"{\"jsonrpc\":\"2.0\",\"id\":-,\"method\":\"ping\"}".to_vec(),
        ),
        (
            "raw control character",
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"pi\x01ng\"}".to_vec(),
        ),
        ("a NUL byte", b"{\"jsonrpc\":\"2.0\",\x00\"id\":1}".to_vec()),
        // One level too deep: the object, `params`, and 31 arrays are 33.
        ("nesting of 33", nested(31).into_bytes()),
        ("nesting of 100000", "[".repeat(100_000).into_bytes()),
        (
            "nesting of 100000 objects",
            "{\"a\":".repeat(100_000).into_bytes(),
        ),
        ("a line over the limit", vec![b' '; 1_048_577]),
        (
            "a string over the limit",
            format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"{}\"}}",
                "p".repeat(1_100_000)
            )
            .into_bytes(),
        ),
    ];
    // A line of exactly the bound is read.
    let mut at_limit = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}".to_vec();
    at_limit.resize(1_048_576, b' ');
    for (what, line) in cases.drain(..) {
        server.send(&line);
        let response = server.receive();
        assert_eq!(error_code(&response), -32700.0, "{what}");
        assert_eq!(response.get("id"), &Json::Null, "{what}");
        server.ping();
    }
    server.send(&at_limit);
    assert_eq!(server.receive().get("result"), &Json::Obj(Vec::new()));
    // 32 levels are within the bound: the object, `params` and 30 arrays.
    let response = server.exchange(&nested(30));
    assert_eq!(response.get("result"), &Json::Obj(Vec::new()));
    // A paired surrogate escape is a character.
    let response =
        server.exchange("{\"jsonrpc\":\"2.0\",\"id\":\"\\ud83d\\ude00\",\"method\":\"ping\"}");
    assert_eq!(response.get("id").str(), "\u{1f600}");

    // A failed tool call, and a tool call the server refuses.
    let failed = server.call("check", "{\"spec\":\"no-such.reqspec\"}");
    assert!(failed.is_error);
    server.ping();
    let failed = server.call(
        "apply",
        &apply_args(UNKNOWN_PROPOSAL, "appr-0", "malformed-apply-1"),
    );
    assert!(failed.is_error);
    server.ping();
    server.refused("check", "{\"spec\":\"--coverage\"}");
    server.ping();

    let (code, rest) = server.finish();
    assert_eq!(code, 0);
    assert!(rest.is_empty(), "{rest}");
}

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

/// Tool arguments reach the command as separate argv items and never as
/// flags: a path, id, email, node, token or version that begins with `-` is
/// refused as -32602 before any command runs, the fragment of `propose` is
/// text and not a path, and a value with spaces or shell characters stays
/// one argument.
#[test]
fn an_argument_is_never_read_as_a_flag_or_by_a_shell() {
    let ws = Workspace::new("argv");
    ws.write("clean.frag", CLEAN_FRAGMENT);
    let mut server = ws.server();
    let key = "\"idempotency_key\":\"argv-key-0001\"";
    let before = ws.everything();
    let cases: Vec<(&str, String)> = vec![
        ("check", "{\"spec\":\"--coverage\"}".to_owned()),
        ("check", "{\"spec\":\"-\"}".to_owned()),
        ("conflicts", "{\"spec\":\"--format\"}".to_owned()),
        ("rank", "{\"spec\":\"--fixture\"}".to_owned()),
        ("backlog", "{\"root\":\"--root\"}".to_owned()),
        ("backlog", "{\"root\":\".\",\"severity\":\"--format\"}".to_owned()),
        ("inbox", "{\"spec\":\"s.reqspec\",\"email\":\"--store\"}".to_owned()),
        ("lineage", "{\"spec\":\"s.reqspec\",\"node\":\"--store\"}".to_owned()),
        ("lineage", "{\"spec\":\"s.reqspec\",\"node\":\"claim:claim_a\",\"store\":\"--invariant\"}".to_owned()),
        ("propose", format!("{{\"spec\":\"--record\",\"fragment\":\"x\",{key}}}")),
        ("propose", format!("{{\"spec\":\"s.reqspec\",\"fragment\":\"x\",\"store\":\"--record\",{key}}}")),
        ("approve", format!("{{\"proposal\":\"--by\",\"by\":\"{BY}\",{key}}}")),
        ("approve", format!("{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"by\":\"--store\",{key}}}")),
        ("approve", format!("{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"by\":\"{BY}\",\"resolve\":[\"--store\"],{key}}}")),
        ("apply", format!("{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"token\":\"--expect-hash\",{key}}}")),
        ("apply", format!("{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"token\":\"appr-0\",\"expect_hash\":\"--store\",{key}}}")),
        // A NUL cannot be part of an argv item.
        ("check", "{\"spec\":\"s.reqspec\\u0000--coverage\"}".to_owned()),
    ];
    for (tool, arguments) in &cases {
        let message = server.refused(tool, arguments);
        assert!(
            message.contains("begins with `-`"),
            "{tool} {arguments}: {message}"
        );
    }
    assert_eq!(ws.everything(), before, "a refused call ran a command");
    assert!(!ws.store_dir().exists());

    // The fragment is text. A path as `fragment` is not read as a file: it
    // is parsed as a fragment, and that fails.
    let as_path = server.call("propose", &propose_args("clean.frag", "argv-propose-1"));
    assert_eq!(as_path.status(), "parse_error", "{}", as_path.raw);
    assert!(!ws.store_dir().join("proposals").exists());
    // A fragment may begin with `-`: it is not an argument.
    let dashed = server.call("propose", &propose_args("--record\n", "argv-propose-2"));
    assert_eq!(dashed.status(), "parse_error", "{}", dashed.raw);
    // An empty fragment is a fragment too.
    let empty = server.call("propose", &propose_args("", "argv-propose-3"));
    assert!(
        !empty.is_error || empty.status() != "usage_error",
        "{}",
        empty.raw
    );

    // A value with spaces and shell characters is one argument: the command
    // looks for a file of exactly that name.
    let odd = "a b; touch pwned $(touch pwned2) `touch pwned3` | x";
    let result = server.call("check", &format!("{{\"spec\":{}}}", quote(odd)));
    assert!(result.is_error);
    assert_eq!(result.status(), "missing_input");
    let diagnostics = result.envelope().get("diagnostics").messages().join("\n");
    assert!(diagnostics.contains(odd), "{diagnostics}");
    for planted in ["pwned", "pwned2", "pwned3", "x"] {
        assert!(!ws.root.join(planted).exists(), "{planted} was created");
    }
    // The same for a proposal id with a space: one `--proposal` value.
    let result = server.call(
        "approve",
        &format!("{{\"proposal\":\"prop-0 --store elsewhere\",\"by\":\"{BY}\",{key}}}"),
    );
    assert_eq!(result.status(), "usage_error", "{}", result.raw);
    assert!(!ws.root.join("elsewhere").exists());
    assert_eq!(server.finish().0, 0);
}

/// The write tools require `idempotency_key`; a call without it, or with a
/// key outside the format of ADR-0016 §7, is refused with nothing written,
/// and a key never names a file as given.
#[test]
fn a_write_needs_a_well_formed_key_and_a_key_is_never_a_path() {
    let ws = Workspace::new("key");
    let mut server = ws.server();
    let with_key = |tool: &str, key: Option<&str>| -> String {
        let key = key.map_or(String::new(), |key| {
            format!(",\"idempotency_key\":{}", quote(key))
        });
        match tool {
            "propose" => format!(
                "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{}{key}}}",
                quote(CLEAN_FRAGMENT)
            ),
            "approve" => format!("{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"by\":\"{BY}\"{key}}}"),
            "invariant_add" => format!(
                "{{\"id\":\"INV-K1\",\"claim\":\"claim_a\",\"title\":\"t\",\"spec\":\"{SPEC_FILE}\"{key}}}"
            ),
            "lineage_attach" => format!(
                "{{\"invariant\":\"INV-K1\",\"file\":\"{CODE_FILE}\",\"by\":\"{BY}\",\"lines\":\"1-3\"{key}}}"
            ),
            _ => format!("{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"token\":\"appr-0\"{key}}}"),
        }
    };
    let long = "k".repeat(129);
    let bad_keys = [
        "",
        "short",
        "../../../../etc/passwd",
        "..",
        "key/with/slash",
        "key\\with\\backslash",
        "key with space",
        "key\u{0}0000001",
        "-key-0000001",
        "_key-0000001",
        "key.0000.0001",
        "ключ-0000001",
        long.as_str(),
    ];
    let before = ws.everything();
    for tool in WRITE_TOOLS {
        let message = server.refused(tool, &with_key(tool, None));
        assert!(
            message.contains("requires the argument `idempotency_key`"),
            "{tool}: {message}"
        );
        for key in bad_keys {
            let message = server.refused(tool, &with_key(tool, Some(key)));
            assert!(
                message.contains("is not a key"),
                "{tool} {key:?}: {message}"
            );
        }
        let mut numeric_key = with_key(tool, None);
        numeric_key.pop();
        numeric_key.push_str(",\"idempotency_key\":7}");
        let response = server.call_raw(tool, &numeric_key);
        assert_eq!(error_code(&response), -32602.0, "{tool}");
    }
    assert_eq!(ws.everything(), before, "a refused write wrote something");
    assert!(!ws.store_dir().exists());

    // The command line refuses the same keys, as a usage error, and writes
    // nothing.
    for key in ["short", "../../x/y/z", "key with space"] {
        let r = ws.raki(&[
            "propose",
            SPEC_FILE,
            "--claims",
            "-",
            "--record",
            "--idempotency-key",
            key,
            "--format",
            "json",
        ]);
        assert_eq!(r.code, 2, "{key}: {}", r.stderr);
        assert!(
            r.stdout.contains("\"status\":\"usage_error\""),
            "{}",
            r.stdout
        );
    }
    assert_eq!(ws.everything(), before);

    // The longest and the shortest key are accepted, and the file of a key
    // is named by a digest.
    for key in [
        "k".repeat(128),
        "k2345678".to_owned(),
        "A-b_C-d_9".to_owned(),
    ] {
        let result = server.call("propose", &with_key("propose", Some(&key)));
        assert_eq!(result.status(), "ok", "{key}");
    }
    let files: Vec<String> = ws.store().keys().cloned().collect();
    let records: Vec<&String> = files
        .iter()
        .filter(|name| name.starts_with("idempotency/"))
        .collect();
    assert_eq!(records.len(), 3, "{files:?}");
    for name in &files {
        assert!(
            name.starts_with("idempotency/") || name.starts_with("proposals/"),
            "{name}"
        );
        assert!(
            !name.contains("k2345678") && !name.contains("A-b_C"),
            "{name}"
        );
    }

    // In text mode a replay says so and names the handle of the first call.
    ws.write("text.frag", OTHER_FRAGMENT);
    let args = [
        "propose",
        SPEC_FILE,
        "--claims",
        "text.frag",
        "--record",
        "--idempotency-key",
        "text-key-0001",
    ];
    let proposals_before = ws
        .store()
        .keys()
        .filter(|name| name.ends_with(".proposal"))
        .count();
    let first = ws.raki(&args);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let proposal = ws
        .store()
        .keys()
        .filter(|name| name.ends_with(".proposal"))
        .map(|name| {
            name.trim_start_matches("proposals/")
                .trim_end_matches(".proposal")
                .to_owned()
        })
        .find(|id| first.stdout.contains(id.as_str()))
        .expect("the new proposal id is printed");
    assert!(is_proposal_id(&proposal), "{}", first.stdout);
    let before = ws.everything();
    let again = ws.raki(&args);
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert_eq!(
        again.stdout,
        format!("replayed=true status=ok handle={proposal}\nnext=approve\n")
    );
    assert_eq!(ws.everything(), before);
    // Without the flag the command is the one of ADR-0015: a new proposal.
    let plain = ws.raki(&["propose", SPEC_FILE, "--claims", "text.frag", "--record"]);
    assert_eq!(plain.code, 0);
    let proposals_after = ws
        .store()
        .keys()
        .filter(|name| name.ends_with(".proposal"))
        .count();
    assert_eq!(proposals_after, proposals_before + 2);
    // A record that is not a record is not replayed.
    let record = ws
        .store()
        .keys()
        .find(|name| name.starts_with("idempotency/"))
        .cloned()
        .expect("a record");
    for (name, _) in ws
        .store()
        .iter()
        .filter(|(name, _)| name.starts_with("idempotency/"))
    {
        ws.write(&format!("{STORE}/{name}"), "schema: something else\n");
    }
    assert!(!record.is_empty());
    let broken = ws.raki(&args);
    assert_eq!(broken.code, 2, "{}", broken.stderr);
    assert!(
        broken.stderr.contains("is not an idempotency record"),
        "{}",
        broken.stderr
    );
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// Gates through the server: version and lock
// ---------------------------------------------------------------------------

/// `apply` passes `expect_hash` on as `--expect-hash`: a value that
/// is not the current version gives `hash_mismatch` with `isError` true,
/// the spec and the store unchanged and the proposal not consumed; the
/// current version applies.
#[test]
fn a_wrong_expect_hash_refuses_the_apply_and_consumes_nothing() {
    let ws = Workspace::new("version");
    let mut server = ws.server();
    let proposal = server
        .call(
            "propose",
            &propose_args(CLEAN_FRAGMENT, "version-propose-1"),
        )
        .field("proposal")
        .to_owned();
    let token = server
        .call("approve", &approve_args(&proposal, "version-approve-1"))
        .field("token")
        .to_owned();
    let current = version_of(SPEC.as_bytes());
    let apply = |version: &str, key: &str| {
        format!(
            "{{\"proposal\":\"{proposal}\",\"token\":\"{token}\",\"expect_hash\":\"{version}\",\"idempotency_key\":\"{key}\"}}"
        )
    };
    let before = ws.everything();
    for stale in ["0000000000000000", "not-a-version", "ffffffffffffffff"] {
        let refused = server.call("apply", &apply(stale, "version-apply-1"));
        assert!(refused.is_error, "{stale}: {}", refused.raw);
        assert_eq!(refused.status(), "hash_mismatch", "{stale}");
        assert_eq!(refused.next(), ["apply"], "{stale}");
        assert_eq!(ws.everything(), before, "{stale}: something was written");
    }
    assert_eq!(ws.read(SPEC_FILE), SPEC);
    // Not consumed, and the refusal recorded no key: the same key applies.
    let applied = server.call("apply", &apply(&current, "version-apply-1"));
    assert!(!applied.is_error, "{}", applied.raw);
    assert_eq!(applied.status(), "applied");
    assert_eq!(applied.field("old_spec_hash"), current);
    assert_eq!(ws.read(SPEC_FILE), format!("{SPEC}{CLEAN_FRAGMENT}"));

    // A spec edited by hand after propose is a version mismatch too.
    let proposal = server
        .call(
            "propose",
            &propose_args(OTHER_FRAGMENT, "version-propose-2"),
        )
        .field("proposal")
        .to_owned();
    let token = server
        .call("approve", &approve_args(&proposal, "version-approve-2"))
        .field("token")
        .to_owned();
    ws.write(SPEC_FILE, &format!("{}\n# edited\n", ws.read(SPEC_FILE)));
    let before = ws.everything();
    let dead = server.call("apply", &apply_args(&proposal, &token, "version-apply-2"));
    assert!(dead.is_error);
    assert_eq!(dead.status(), "hash_mismatch");
    assert_eq!(dead.next(), ["propose"]);
    assert_eq!(ws.everything(), before);
    assert_eq!(server.finish().0, 0);
}

/// A write tool called while a live process holds `store.lock` gives the
/// status `busy` with `isError` true and nothing written, a replay
/// included; once the lock is gone the calls run and none leaves a lock
/// file behind.
#[test]
fn a_held_store_lock_refuses_every_write_tool_and_nothing_is_written() {
    let ws = Workspace::new("busy");
    let mut server = ws.server();
    let pending = server
        .call("propose", &propose_args(CLEAN_FRAGMENT, "locked-propose-1"))
        .field("proposal")
        .to_owned();
    let approved = server
        .call("propose", &propose_args(CLEAN_FRAGMENT, "locked-propose-2"))
        .field("proposal")
        .to_owned();
    let token = server
        .call("approve", &approve_args(&approved, "locked-approve-1"))
        .field("token")
        .to_owned();
    let replay = propose_args(CLEAN_FRAGMENT, "locked-propose-1");

    ws.hold_lock();
    let lock = std::fs::read(ws.lock_file()).expect("the lock file");
    let before = ws.everything();
    let calls: Vec<(&str, String, &str)> = vec![
        // A replay takes the lock as any write.
        ("propose", replay.clone(), "propose"),
        (
            "propose",
            propose_args(CLEAN_FRAGMENT, "locked-propose-3"),
            "propose",
        ),
        (
            "approve",
            approve_args(&pending, "locked-approve-2"),
            "approve",
        ),
        (
            "apply",
            apply_args(&approved, &token, "locked-apply-1"),
            "apply",
        ),
    ];
    for (tool, arguments, next) in &calls {
        let refused = server.call(tool, arguments);
        assert!(refused.is_error, "{tool}: {}", refused.raw);
        assert_eq!(refused.status(), "busy", "{tool}: {}", refused.raw);
        assert_eq!(refused.next(), [*next], "{tool}");
        assert_eq!(ws.everything(), before, "{tool}: something was written");
        assert_eq!(std::fs::read(ws.lock_file()).expect("the lock file"), lock);
    }
    // A read tool takes no lock.
    assert_eq!(
        server
            .call("check", &format!("{{\"spec\":\"{SPEC_FILE}\"}}"))
            .status(),
        "ok"
    );

    // Released: the same calls run, the locked ones recorded no key, and no
    // call leaves the lock file.
    std::fs::remove_file(ws.lock_file()).expect("release");
    for (tool, arguments, _) in &calls {
        let result = server.call(tool, arguments);
        assert!(
            !result.is_error,
            "`{tool}` after the lock was released: {}",
            result.raw
        );
        assert!(!ws.lock_file().exists(), "`{tool}` left store.lock");
    }
    assert_eq!(ws.read(SPEC_FILE), format!("{SPEC}{CLEAN_FRAGMENT}"));
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// approve through MCP
// ---------------------------------------------------------------------------

/// An approve made through the tool records a channel that is not `tty`
/// and the `by` identity it was given, which is a required argument; a
/// proposal id is still checked by the command before a path is built.
#[test]
fn approve_through_the_tool_records_who_and_a_channel_that_is_not_tty() {
    let ws = Workspace::new("approve");
    let mut server = ws.server();
    let proposal = server
        .call(
            "propose",
            &propose_args(CLEAN_FRAGMENT, "approve-propose-1"),
        )
        .field("proposal")
        .to_owned();

    // `by` is required, and it is an email address or a person alias
    // (issue #188): a value that is neither is a usage error.
    let message = server.refused(
        "approve",
        &format!("{{\"proposal\":\"{proposal}\",\"idempotency_key\":\"approve-key-0001\"}}"),
    );
    assert!(message.contains("requires the argument `by`"), "{message}");
    let before = ws.everything();
    let no_email = server.call(
        "approve",
        &format!(
            "{{\"proposal\":\"{proposal}\",\"by\":\"some one\",\"idempotency_key\":\"approve-key-0002\"}}"
        ),
    );
    assert!(no_email.is_error);
    assert_eq!(no_email.status(), "usage_error");
    assert_eq!(ws.everything(), before);

    // Ids are checked by the commands: no file is opened for these.
    for bad in [
        "../../etc/passwd",
        "prop-XYZ",
        "prop-0123",
        "task-0123456789abcdef",
    ] {
        let refused = server.call("approve", &approve_args(bad, "approve-key-0003"));
        assert!(refused.is_error, "{bad}");
        assert_eq!(refused.status(), "usage_error", "{bad}: {}", refused.raw);
        assert_eq!(refused.envelope().get("proposal"), &Json::Null, "{bad}");
        let refused = server.call("apply", &apply_args(bad, "appr-0", "approve-key-0004"));
        assert_eq!(refused.status(), "usage_error", "{bad}: {}", refused.raw);
    }
    assert_eq!(ws.everything(), before);

    let approved = server.call("approve", &approve_args(&proposal, "approve-key-0006"));
    assert_eq!(approved.status(), "approved");
    assert_eq!(approved.field("via"), "pipe");
    assert_ne!(approved.field("via"), "tty");
    assert_eq!(approved.field("approved_by"), BY);
    let record = ws.read(&format!("{STORE}/proposals/{proposal}.approval"));
    assert!(record.contains("\nvia: pipe\n"), "{record}");
    assert!(
        record.contains(&format!("\napproved-by: {BY}\n")),
        "{record}"
    );
    assert!(!record.contains("tty"), "{record}");
    assert!(!record.contains(approved.field("token")), "{record}");

    // A conflict is resolved by the `resolve` argument, one item per
    // `--resolve`.
    let tying = server.call(
        "propose",
        &propose_args(TYING_AT_CAP_FRAGMENT, "approve-propose-2"),
    );
    assert_eq!(tying.status(), "conflicts");
    let tying_id = tying.field("proposal").to_owned();
    let conflict = tying.envelope().get("items").arr()[0]
        .get("id")
        .str()
        .to_owned();
    let resolved = server.call(
        "approve",
        &format!(
            "{{\"proposal\":\"{tying_id}\",\"by\":\"{BY}\",\"resolve\":[\"{conflict}=claim_b\"],\"idempotency_key\":\"approve-key-0007\"}}"
        ),
    );
    assert_eq!(resolved.status(), "approved", "{}", resolved.raw);
    let resolutions = resolved.envelope().get("resolutions").arr();
    assert_eq!(resolutions.len(), 1);
    assert_eq!(resolutions[0].get("winner").str(), "claim_b");
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// Help and reference
// ---------------------------------------------------------------------------

/// `raki help` and `docs/reference/cli.md` describe `raki mcp`: its tools,
/// the result shape, the error codes and a client configuration.
#[test]
fn help_and_the_reference_describe_the_server() {
    let ws = Workspace::new("help");
    let help = ws.raki(&["help", "mcp"]);
    assert_eq!(help.code, 0);
    let top = ws.raki(&["help"]);
    let reference = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/cli.md"),
    )
    .expect("read docs/reference/cli.md");
    for (name, text) in [("help", &help.stdout), ("cli.md", &reference)] {
        for tool in TOOLS {
            assert!(text.contains(tool), "{name} does not name `{tool}`");
        }
        for needle in [
            "raki.mcp-result.v1",
            "isError",
            "idempotency_key",
            "--idempotency-key",
            "-32700",
            "-32600",
            "-32601",
            "-32602",
            "expect_hash",
            "tools/call",
            "--token-stdin",
        ] {
            assert!(text.contains(needle), "{name} does not say `{needle}`");
        }
    }
    assert!(
        top.stdout.lines().any(|l| l.starts_with("  mcp ")),
        "{}",
        top.stdout
    );
    assert!(reference.contains("## MCP server"));
    assert!(reference.contains(r#"{"mcpServers":{"raki":{"command":"raki","args":["mcp"]}}}"#));
    for next in ["propose", "approve", "apply"] {
        assert!(reference.contains(&format!("`{next}`")), "{next}");
    }
}

/// A corrupt idempotency record is refused: a write tool called again with
/// the key of that record gets `malformed_idempotency_record` with
/// `isError` true and nothing written, and the command exits 2.
#[test]
fn a_malformed_idempotency_record_is_refused_with_exit_65() {
    let ws = Workspace::new("malformed-record");
    let mut server = ws.server();
    ws.write("corrupt.frag", CLEAN_FRAGMENT);
    let arguments = propose_args(CLEAN_FRAGMENT, "corrupt-key-0001");
    let first = server.call("propose", &arguments);
    assert_eq!(first.status(), "ok", "{}", first.raw);
    let records: Vec<String> = ws
        .store()
        .keys()
        .filter(|name| name.starts_with("idempotency/"))
        .cloned()
        .collect();
    assert_eq!(records.len(), 1, "{records:?}");
    ws.write(&format!("{STORE}/{}", records[0]), "not a record\x00\n");
    let before = ws.everything();

    // Through the server: a tool error that names the status.
    let again = server.call("propose", &arguments);
    assert!(again.is_error, "{}", again.raw);
    assert_eq!(again.status(), "malformed_input", "{}", again.raw);
    assert_result_shape(&again, "propose on a malformed record");
    assert_eq!(ws.everything(), before);

    // The command itself exits 2 with the same status.
    let cli = ws.raki(&[
        "propose",
        SPEC_FILE,
        "--claims",
        "corrupt.frag",
        "--record",
        "--idempotency-key",
        "corrupt-key-0001",
        "--format",
        "json",
    ]);
    assert_eq!(cli.code, 2, "{}", cli.stderr);
    assert!(
        cli.stdout.contains("\"malformed_input\""),
        "{}\n{}",
        cli.stdout,
        cli.stderr
    );
    assert_eq!(ws.everything(), before);
    assert_eq!(server.finish().0, 0);
}

/// Issue #136 / ADR-0016 §5: `apply` through `raki mcp` delivers the approval
/// token on child stdin (`--token-stdin`), never argv, and binds idempotency
/// replay to the token bytes without storing the plaintext token.
#[test]
fn mcp_apply_delivers_token_on_stdin_and_replays_by_token() {
    let ws = Workspace::new("apply-token-stdin");
    let mut server = ws.server();

    let proposed = server.call("propose", &propose_args(CLEAN_FRAGMENT, "stdin-propose-1"));
    assert!(!proposed.is_error, "{}", proposed.raw);
    assert_eq!(proposed.status(), "ok");
    let proposal = proposed.field("proposal").to_owned();

    let approved = server.call("approve", &approve_args(&proposal, "stdin-approve-1"));
    assert!(!approved.is_error, "{}", approved.raw);
    assert_eq!(approved.status(), "approved");
    let token = approved.field("token").to_owned();
    assert!(is_approval_token(&token));

    // Stdin-enforced usage errors (whitespace-only, multi-line, over-cap) are
    // caught by `--token-stdin` before touching the spec or consuming anything.
    let before_bad = ws.everything();
    let over_cap = "a".repeat(4097);
    for (what, bad_token) in [
        ("whitespace-only", "   \t "),
        ("multi-line", "appr-one\nappr-two"),
        ("over-cap", over_cap.as_str()),
    ] {
        let bad = server.call(
            "apply",
            &apply_args(&proposal, bad_token, "stdin-apply-bad-1"),
        );
        assert!(bad.is_error, "{what}: {}", bad.raw);
        assert_eq!(bad.status(), "usage_error", "{what}: {}", bad.raw);
        assert_eq!(ws.everything(), before_bad, "{what}: wrote something");
    }

    // Valid propose -> approve -> apply succeeds via the stdin token path.
    let apply = apply_args(&proposal, &token, "stdin-apply-1");
    let applied = server.call("apply", &apply);
    assert!(!applied.is_error, "{}", applied.raw);
    assert_eq!(applied.status(), "applied", "{}", applied.raw);
    assert_eq!(applied.next(), Vec::<&str>::new());
    assert_eq!(ws.read(SPEC_FILE), format!("{SPEC}{CLEAN_FRAGMENT}"));

    // No file in the store holds the plaintext approval token.
    for (name, bytes) in ws.store() {
        let content = String::from_utf8_lossy(&bytes);
        assert!(!content.contains(&token), "{name} holds the approval token");
        assert!(!content.contains("appr-"), "{name} holds a token");
    }

    // Replay with the same key and same token returns the stored response
    // without rewriting the spec or store (both same server and a fresh one).
    let after_apply = ws.everything();
    for again in [server.call("apply", &apply), ws.call_once("apply", &apply)] {
        assert_eq!(again.raw, marked_replayed(&applied.raw));
        assert!(!again.is_error);
        assert_eq!(ws.everything(), after_apply);
    }

    // Same key with a different token is refused as key reuse, nothing written.
    let other_token = format!("appr-{}", "0".repeat(64));
    assert_ne!(other_token, token);
    let reused = server.call(
        "apply",
        &apply_args(&proposal, &other_token, "stdin-apply-1"),
    );
    assert!(reused.is_error, "{}", reused.raw);
    assert_eq!(reused.status(), "not_permitted", "{}", reused.raw);
    assert_eq!(ws.everything(), after_apply);

    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// The Claude Code plugin (issue #126): MCP registration and the hook that
// refuses direct edits of a spec.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Issue #140 / ADR-0016 §7: a write with a key creates one record.
// ---------------------------------------------------------------------------

/// The fault seam of the key-record step that follows a write. Only a debug
/// build of `raki` reads it.
const KEY_RECORD_FAULT: (&str, &str) = ("RAKI_FAULT_KEY_RECORD", "1");

const FRAGMENT_FILE: &str = "clean.frag";
const TYING_FILE: &str = "tying.frag";

/// `raki propose s.reqspec --claims <file> --record --idempotency-key
/// <key> --format <format>`.
fn propose_cli<'a>(file: &'a str, key: &'a str, format: &'a str) -> Vec<&'a str> {
    vec![
        "propose",
        SPEC_FILE,
        "--claims",
        file,
        "--record",
        "--idempotency-key",
        key,
        "--format",
        format,
    ]
}

/// The names of the store files under `dir` that end with `suffix`.
fn store_files(ws: &Workspace, dir: &str, suffix: &str) -> Vec<String> {
    ws.store()
        .keys()
        .filter(|name| name.starts_with(dir) && name.ends_with(suffix))
        .cloned()
        .collect()
}

/// The text of the one key record of the store.
fn the_key_record(ws: &Workspace) -> String {
    let records = store_files(ws, "idempotency/", ".key");
    assert_eq!(records.len(), 1, "{records:?}");
    ws.read(&format!("{STORE}/{}", records[0]))
}

/// The one JSON object a command printed.
fn printed_json(run: &Run) -> Json {
    assert_eq!(run.stdout.trim_end().lines().count(), 1, "{}", run.stdout);
    parse_json(run.stdout.trim_end())
        .unwrap_or_else(|err| panic!("stdout is not JSON ({err}): {}", run.stdout))
}

/// The call that made its write and then could not record its key: exit 2,
/// `io_error`, and a message that says the write was made.
fn assert_key_record_failed(run: &Run, what: &str) {
    assert_eq!(run.code, 2, "{what}: {}", run.stderr);
    assert_eq!(
        printed_json(run).get("status").str(),
        "io_error",
        "{what}: {}",
        run.stdout
    );
    assert!(
        run.stderr
            .contains("was written, but the idempotency record"),
        "{what}: {}",
        run.stderr
    );
}

/// claim_write_with_key_creates_one_record: the key-record step that
/// follows the write fails (the debug-only fault seam); the first call exits
/// 2, the same call again with the same key answers with the code of the
/// stored response and the id the first call wrote, and exactly one
/// proposal exists. For `propose --record`, on the command line and through
/// the tool.
#[test]
fn a_retry_after_a_failed_key_record_writes_once() {
    if !cfg!(debug_assertions) {
        // A release build has no fault seam.
        return;
    }
    let ws = Workspace::new("retry-once");
    ws.write(FRAGMENT_FILE, CLEAN_FRAGMENT);

    // propose --record.
    let propose = propose_cli(FRAGMENT_FILE, "retry-propose-0001", "json");
    let failed = ws.raki_with(&propose, &[KEY_RECORD_FAULT], None);
    assert_key_record_failed(&failed, "propose");
    let proposals = store_files(&ws, "proposals/", ".proposal");
    assert_eq!(proposals.len(), 1, "the proposal was stored: {proposals:?}");
    let proposal = proposals[0]
        .trim_start_matches("proposals/")
        .trim_end_matches(".proposal")
        .to_owned();
    assert!(is_proposal_id(&proposal), "{proposal}");
    assert_eq!(printed_json(&failed).get("proposal").str(), proposal);
    // The key was recorded before the write, as a pending record.
    let pending = the_key_record(&ws);
    assert!(pending.ends_with("\nstate: pending\n"), "{pending}");
    assert!(
        pending.contains(&format!("\nhandle: {proposal}\n")),
        "{pending}"
    );

    let before = ws.everything();
    let retry = ws.raki(&propose);
    assert_eq!(retry.code, 0, "{}", retry.stderr);
    let answer = printed_json(&retry);
    assert_eq!(answer.get("status").str(), "ok");
    assert_eq!(answer.get("proposal").str(), proposal);
    assert_eq!(answer.get("verdict").str(), "ok");
    assert_eq!(answer.get("next").strings(), ["approve"]);
    assert!(answer.get("replayed").bool(), "{}", retry.stdout);
    assert_eq!(answer.keys().last(), Some(&"replayed"));
    assert_eq!(ws.everything(), before, "the retry wrote something");
    assert_eq!(store_files(&ws, "proposals/", ".proposal").len(), 1);
    assert_eq!(store_files(&ws, "proposals/", ".fragment").len(), 1);

    let text = ws.raki(&propose_cli(FRAGMENT_FILE, "retry-propose-0001", "text"));
    assert_eq!(text.code, 0, "{}", text.stderr);
    assert_eq!(
        text.stdout,
        format!("replayed=true status=ok handle={proposal}\nnext=approve\n")
    );
    assert_eq!(ws.everything(), before);

    // Through the tools: the child of a server that has the fault set
    // fails its key record; the same call to another server is a replay.
    {
        let (tool, dir, suffix, status) = ("propose", "proposals/", ".proposal", "ok");
        let arguments = propose_args(OTHER_FRAGMENT, "retry-propose-0002");
        let had = store_files(&ws, dir, suffix);
        let mut faulty = Server::spawn_with(&ws.root, &[], &[KEY_RECORD_FAULT]);
        let failed = faulty.call(tool, &arguments);
        faulty.finish();
        assert!(failed.is_error, "{tool}: {}", failed.raw);
        assert_eq!(failed.status(), "io_error", "{tool}: {}", failed.raw);
        let has = store_files(&ws, dir, suffix);
        assert_eq!(has.len(), had.len() + 1, "{tool}: the write was made");
        let written = has
            .iter()
            .find(|name| !had.contains(name))
            .expect("one new record")
            .trim_start_matches(dir)
            .trim_end_matches(suffix)
            .to_owned();

        let before = ws.everything();
        let retry = ws.call_once(tool, &arguments);
        assert!(!retry.is_error, "{tool}: {}", retry.raw);
        assert_eq!(retry.status(), status, "{tool}: {}", retry.raw);
        assert_result_shape(&retry, tool);
        assert_eq!(retry.field("proposal"), written, "{tool}: {}", retry.raw);
        assert!(retry.envelope().get("replayed").bool(), "{}", retry.raw);
        assert_eq!(ws.everything(), before, "{tool}: the retry wrote something");
        assert_eq!(store_files(&ws, dir, suffix).len(), had.len() + 1);
    }
}

/// A proposal stored with findings (exit 1) whose key record failed: the
/// retry is answered from the pending record alone. It exits 1 with the
/// stored verdict after the spec was edited, and after it was removed: the
/// spec is not read and the checker does not run.
#[test]
fn a_retried_propose_with_findings_replays_exit_1_without_the_spec() {
    if !cfg!(debug_assertions) {
        return;
    }
    let ws = Workspace::new("retry-findings");
    ws.write(TYING_FILE, TYING_AT_CAP_FRAGMENT);
    let propose = propose_cli(TYING_FILE, "retry-findings-0001", "json");
    let failed = ws.raki_with(&propose, &[KEY_RECORD_FAULT], None);
    assert_key_record_failed(&failed, "propose");
    let proposals = store_files(&ws, "proposals/", ".proposal");
    assert_eq!(proposals.len(), 1, "{proposals:?}");
    let proposal = proposals[0]
        .trim_start_matches("proposals/")
        .trim_end_matches(".proposal")
        .to_owned();
    let pending = the_key_record(&ws);
    assert!(
        pending.contains("\nstatus: conflicts\nexit: 1\n"),
        "{pending}"
    );
    assert!(pending.ends_with("\nstate: pending\n"), "{pending}");

    // The spec changes: a first call would now find no conflict.
    ws.write(SPEC_FILE, "module m\n");
    let before = ws.everything();
    let edited = ws.raki(&propose);
    assert_eq!(edited.code, 1, "{}", edited.stderr);
    let answer = printed_json(&edited);
    assert_eq!(answer.get("status").str(), "conflicts");
    assert_eq!(answer.get("verdict").str(), "conflicts");
    assert_eq!(answer.get("proposal").str(), proposal);
    assert_eq!(answer.get("next").strings(), ["approve", "propose"]);
    assert!(answer.get("replayed").bool());
    assert_eq!(ws.everything(), before);

    // The spec is gone.
    std::fs::remove_file(ws.root.join(SPEC_FILE)).expect("remove the spec");
    let before = ws.everything();
    let removed = ws.raki(&propose);
    assert_eq!(removed.code, 1, "{}", removed.stderr);
    assert_eq!(removed.stdout, edited.stdout);
    assert_eq!(ws.everything(), before);
    assert_eq!(store_files(&ws, "proposals/", ".proposal").len(), 1);
}

/// When the pending record cannot be written, `propose --record` exits 2
/// and creates no proposal or fragment file. Here `idempotency` of the store
/// directory is a file, so no record can be created under it.
#[test]
fn an_unwritable_pending_record_stops_the_write_before_any_file() {
    let ws = Workspace::new("pending-unwritable");
    ws.write(FRAGMENT_FILE, CLEAN_FRAGMENT);
    ws.write(&format!("{STORE}/idempotency"), "not a directory\n");
    let before = ws.everything();
    {
        let (what, args) = (
            "propose",
            propose_cli(FRAGMENT_FILE, "unwritable-0002", "json"),
        );
        let run = ws.raki(&args);
        assert_eq!(run.code, 2, "{what}: {}", run.stderr);
        assert_eq!(printed_json(&run).get("status").str(), "io_error");
        assert!(
            run.stderr.contains("nothing was written"),
            "{what}: {}",
            run.stderr
        );
        assert!(
            !run.stderr.contains("was written, but"),
            "{what}: {}",
            run.stderr
        );
        assert_eq!(ws.everything(), before, "{what}: a file was created");
    }
    // The same calls without a key are not affected.
    let plain = ws.raki(&["propose", SPEC_FILE, "--claims", FRAGMENT_FILE, "--record"]);
    assert_eq!(plain.code, 0, "{}", plain.stderr);
}

/// A pending record whose handle has no proposal record stands for a write
/// that was never made: it counts as absent, whatever its digest. The same
/// key then runs as a first call that ends with exactly one proposal, and a
/// later call with that key is a replay, not a refusal.
#[test]
fn a_pending_record_without_its_write_counts_as_absent() {
    if !cfg!(debug_assertions) {
        return;
    }
    // Leave a pending record whose proposal is then removed: the state of a
    // call that ended between the key record and the proposal write.
    let stale = |ws: &Workspace, key: &str| {
        let failed = ws.raki_with(
            &propose_cli(FRAGMENT_FILE, key, "json"),
            &[KEY_RECORD_FAULT],
            None,
        );
        assert_key_record_failed(&failed, "propose");
        let proposals = ws.store_dir().join("proposals");
        std::fs::remove_dir_all(&proposals).expect("remove the proposal files");
        assert!(the_key_record(ws).ends_with("\nstate: pending\n"));
    };

    // The same call: it runs as a first call.
    let ws = Workspace::new("pending-stale-same");
    ws.write(FRAGMENT_FILE, CLEAN_FRAGMENT);
    ws.write("other.frag", OTHER_FRAGMENT);
    let key = "stale-pending-0001";
    stale(&ws, key);
    let propose = propose_cli(FRAGMENT_FILE, key, "json");
    let first = ws.raki(&propose);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let answer = printed_json(&first);
    assert_eq!(answer.get("status").str(), "ok");
    assert!(answer.find("replayed").is_none(), "{}", first.stdout);
    let proposal = answer.get("proposal").str().to_owned();
    assert_eq!(
        store_files(&ws, "proposals/", ".proposal"),
        [format!("proposals/{proposal}.proposal")],
        "exactly one proposal"
    );
    let record = the_key_record(&ws);
    assert!(!record.contains("state:"), "finalised: {record}");
    assert!(
        record.contains(&format!("\nhandle: {proposal}\n")),
        "{record}"
    );
    // Another call with that key is a replay of the new proposal.
    let before = ws.everything();
    let again = ws.raki(&propose);
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert_eq!(again.stdout, marked_line(&first.stdout));
    assert_eq!(ws.everything(), before);

    // Another call, with another digest: not refused as reused either.
    let ws = Workspace::new("pending-stale-other");
    ws.write(FRAGMENT_FILE, CLEAN_FRAGMENT);
    ws.write("other.frag", OTHER_FRAGMENT);
    stale(&ws, key);
    let other = propose_cli("other.frag", key, "json");
    let first = ws.raki(&other);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(printed_json(&first).get("status").str(), "ok");
    assert_eq!(store_files(&ws, "proposals/", ".proposal").len(), 1);
    let again = ws.raki(&other);
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert_eq!(again.stdout, marked_line(&first.stdout));
    assert_eq!(store_files(&ws, "proposals/", ".proposal").len(), 1);
    // The key now stands for that call: the first one is refused.
    let refused = ws.raki(&propose_cli(FRAGMENT_FILE, key, "json"));
    assert_eq!(refused.code, 2, "{}", refused.stderr);
    assert_eq!(printed_json(&refused).get("status").str(), "not_permitted");
}

/// A refusal, a verdict that stores no proposal and a failed write leave
/// nothing that makes a later call with that key replay or be refused.
#[test]
fn a_call_that_writes_nothing_leaves_its_key_free() {
    let ws = Workspace::new("key-left-free");
    ws.write("broken.frag", "requirement {\n");
    let key = "left-free-0001";

    ws.write(FRAGMENT_FILE, CLEAN_FRAGMENT);

    // A refusal of `approve`: an unknown proposal.
    let before = ws.everything();
    let unknown = ws.raki(&[
        "approve",
        "--proposal",
        UNKNOWN_PROPOSAL,
        "--by",
        BY,
        "--idempotency-key",
        key,
        "--format",
        "json",
    ]);
    assert!(unknown.code != 0 && unknown.code != 1, "{}", unknown.stderr);
    assert_eq!(ws.everything(), before);

    // A fragment the checker does not store.
    let broken = ws.raki(&propose_cli("broken.frag", key, "json"));
    assert!(broken.code == 1, "{}", broken.stderr);
    assert!(printed_json(&broken).get("proposal").find("x").is_none());
    assert_eq!(ws.everything(), before, "nothing was stored");
    assert!(store_files(&ws, "idempotency/", ".key").is_empty());

    // A proposal write that fails: `proposals` of the store directory is a
    // file.
    ws.write(&format!("{STORE}/proposals"), "not a directory\n");
    let before = ws.everything();
    let failed = ws.raki(&propose_cli(FRAGMENT_FILE, key, "json"));
    assert_eq!(failed.code, 2, "{}", failed.stderr);
    assert_eq!(ws.everything(), before, "no file is left");
    std::fs::remove_file(ws.store_dir().join("proposals")).expect("remove the file");

    // The key is free: the call runs as a first call, then replays.
    let propose = propose_cli(FRAGMENT_FILE, key, "json");
    let first = ws.raki(&propose);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert!(printed_json(&first).find("replayed").is_none());
    let again = ws.raki(&propose);
    assert_eq!(again.stdout, marked_line(&first.stdout));
    assert_eq!(store_files(&ws, "proposals/", ".proposal").len(), 1);
}

/// `approve` and `apply` keep their order: the key is recorded after the
/// write. Through the same fault seam, the call after a failed key record
/// is refused as out of order: it creates no second approval or applied
/// record and changes no byte of the spec or the store.
#[test]
fn the_other_keyed_writes_are_refused_after_a_failed_key_record() {
    if !cfg!(debug_assertions) {
        return;
    }
    let ws = Workspace::new("other-three");
    ws.write(FRAGMENT_FILE, CLEAN_FRAGMENT);
    ws.write("other.frag", OTHER_FRAGMENT);
    let json_field = |run: &Run, key: &str| printed_json(run).get(key).str().to_owned();

    // approve.
    let stored = ws.raki(&[
        "propose",
        SPEC_FILE,
        "--claims",
        FRAGMENT_FILE,
        "--record",
        "--format",
        "json",
    ]);
    assert_eq!(stored.code, 0, "{}", stored.stderr);
    let proposal = json_field(&stored, "proposal");
    let approve = [
        "approve",
        "--proposal",
        proposal.as_str(),
        "--by",
        BY,
        "--idempotency-key",
        "three-approve-0001",
        "--format",
        "json",
    ];
    let failed = ws.raki_with(&approve, &[KEY_RECORD_FAULT], None);
    assert_key_record_failed(&failed, "approve");
    assert_eq!(store_files(&ws, "proposals/", ".approval").len(), 1);
    let before = ws.everything();
    let again = ws.raki(&approve);
    assert!(again.code != 0 && again.code != 1, "{}", again.stdout);
    assert_eq!(json_field(&again, "status"), "not_permitted");
    assert_eq!(ws.everything(), before, "a refused approve wrote something");
    assert_eq!(store_files(&ws, "proposals/", ".approval").len(), 1);

    // apply, of a second proposal whose approval handed out its token.
    let stored = ws.raki(&[
        "propose",
        SPEC_FILE,
        "--claims",
        "other.frag",
        "--record",
        "--format",
        "json",
    ]);
    assert_eq!(stored.code, 0, "{}", stored.stderr);
    let proposal = json_field(&stored, "proposal");
    let approved = ws.raki(&[
        "approve",
        "--proposal",
        proposal.as_str(),
        "--by",
        BY,
        "--format",
        "json",
    ]);
    assert_eq!(approved.code, 0, "{}", approved.stderr);
    let token = json_field(&approved, "token");
    let apply = [
        "apply",
        "--proposal",
        proposal.as_str(),
        "--token-stdin",
        "--idempotency-key",
        "three-apply-0001",
        "--format",
        "json",
    ];
    let failed = ws.raki_with(&apply, &[KEY_RECORD_FAULT], Some(&token));
    assert_key_record_failed(&failed, "apply");
    assert_eq!(ws.read(SPEC_FILE), format!("{SPEC}{OTHER_FRAGMENT}"));
    assert_eq!(store_files(&ws, "proposals/", ".applied").len(), 1);
    let before = ws.everything();
    let again = ws.raki_with(&apply, &[], Some(&token));
    assert!(again.code != 0 && again.code != 1, "{}", again.stdout);
    assert_eq!(json_field(&again, "status"), "not_permitted");
    assert_eq!(ws.everything(), before, "a refused apply wrote something");
    assert_eq!(store_files(&ws, "proposals/", ".applied").len(), 1);
    // Neither recorded a key.
    assert!(store_files(&ws, "idempotency/", ".key").is_empty());
}

/// The line a replay prints in JSON mode for the first answer `first`
/// (ADR-0016 §7): the stored response with `"replayed":true` added as its
/// last key and nothing else changed.
fn marked_line(first: &str) -> String {
    let line = first
        .trim_end_matches('\n')
        .strip_suffix('}')
        .expect("a response is one JSON object");
    format!("{line},\"replayed\":true}}\n")
}

/// A replayed `propose` is the stored response, marked: the proposal was
/// approved and applied since, so the recorded `next` (`approve`) is stale.
/// The replay changes no file and prints the first response byte for byte
/// apart from the added `"replayed":true` key; status, exit code, proposal
/// id and `next` are those of the first call.
#[test]
fn a_replayed_propose_is_the_stored_response_marked_replayed() {
    let ws = Workspace::new("replayed-propose");
    ws.write(FRAGMENT_FILE, CLEAN_FRAGMENT);
    let propose = propose_cli(FRAGMENT_FILE, "stale-next-0001", "json");
    let first = ws.raki(&propose);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let stored = printed_json(&first);
    assert!(stored.find("replayed").is_none(), "{}", first.stdout);
    assert_eq!(stored.get("next").strings(), ["approve"]);
    let proposal = stored.get("proposal").str().to_owned();
    let record = the_key_record(&ws);

    // Approve and apply: `approve` is no longer what comes next.
    let approved = ws.raki(&[
        "approve",
        "--proposal",
        proposal.as_str(),
        "--by",
        BY,
        "--format",
        "json",
    ]);
    assert_eq!(approved.code, 0, "{}", approved.stderr);
    let token = printed_json(&approved).get("token").str().to_owned();
    let applied = ws.raki(&[
        "apply",
        "--proposal",
        proposal.as_str(),
        "--token",
        token.as_str(),
        "--format",
        "json",
    ]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    assert_eq!(ws.read(SPEC_FILE), format!("{SPEC}{CLEAN_FRAGMENT}"));

    let before = ws.everything();
    let replay = ws.raki(&propose);
    assert_eq!(ws.everything(), before, "a replay changes no file");
    assert_eq!(replay.code, first.code, "{}", replay.stderr);
    assert_eq!(replay.stdout, marked_line(&first.stdout));
    let answer = printed_json(&replay);
    assert_eq!(answer.get("status").str(), stored.get("status").str());
    assert_eq!(answer.get("proposal").str(), proposal);
    assert_eq!(answer.get("next").strings(), ["approve"], "the stored next");
    assert!(answer.get("replayed").bool());
    assert_eq!(answer.keys().last(), Some(&"replayed"));
    // The record is not rewritten, and it holds no marker.
    assert_eq!(the_key_record(&ws), record);
    assert!(!record.contains("\"replayed\""), "{record}");
    assert_eq!(store_files(&ws, "proposals/", ".proposal").len(), 1);

    // Through the tool the result keeps its five keys; `result` is the
    // marked response and `next` the stored one.
    let args = format!(
        "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"idempotency_key\":\"stale-next-0002\"}}",
        quote(OTHER_FRAGMENT)
    );
    let first = ws.call_once("propose", &args);
    assert_eq!(first.status(), "ok", "{}", first.raw);
    let again = ws.call_once("propose", &args);
    assert_result_shape(&again, "a replayed propose");
    assert_eq!(again.raw, marked_replayed(&first.raw));
    assert_eq!(again.next(), ["approve"]);
    assert!(!again.is_error);
}

/// A key record in the nine-line form, the only form before the pending
/// record existed and the form of every finished record, is read as
/// recorded: the same call replays it.
#[test]
fn a_nine_line_key_record_is_read_as_recorded_and_replayed() {
    let ws = Workspace::new("nine-lines");
    ws.write(FRAGMENT_FILE, CLEAN_FRAGMENT);
    let start = propose_cli(FRAGMENT_FILE, "nine-lines-0001", "json");
    let first = ws.raki(&start);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let record = the_key_record(&ws);
    let names: Vec<&str> = record
        .lines()
        .map(|line| line.split(':').next().unwrap_or_default())
        .collect();
    assert_eq!(
        names,
        [
            "schema",
            "key-sha256",
            "command",
            "request-sha256",
            "handle",
            "status",
            "exit",
            "next",
            "response"
        ],
        "{record}"
    );
    assert_eq!(
        record.lines().last(),
        Some(format!("response: {}", first.stdout.trim_end()).as_str())
    );
    let before = ws.everything();
    let replay = ws.raki(&start);
    assert_eq!(replay.code, 0, "{}", replay.stderr);
    assert_eq!(replay.stdout, marked_line(&first.stdout));
    assert_eq!(ws.everything(), before);
}

fn plugin_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin")
}

fn plugin_json(relative: &str) -> Json {
    let path = plugin_dir().join(relative);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    parse_json(&text).unwrap_or_else(|e| panic!("{} is not JSON: {e}", path.display()))
}

#[test]
fn claim_plugin_registers_raki_mcp() {
    let config = plugin_json(".mcp.json");
    let servers = config.get("mcpServers");
    let names = servers.keys();
    assert_eq!(names, vec!["raki"], "exactly one server, named raki");
    let server = servers.get("raki");
    let transport = server.find("type").map(Json::str).unwrap_or("stdio");
    assert_eq!(transport, "stdio");
    assert_eq!(server.get("command").str(), "raki");
    assert_eq!(server.get("args").strings(), vec!["mcp"]);
}

/// Runs the hook with a `file_path` tool input.
fn run_hook(tool: &str, path: &str) -> (i32, String) {
    run_hook_input(tool, &format!("{{\"file_path\":{}}}", quote(path)))
}

/// Runs the hook with `tool_input` as the JSON text of the tool input object.
fn run_hook_input(tool: &str, tool_input: &str) -> (i32, String) {
    let script = plugin_dir().join("hooks/refuse-raw-spec-edit.sh");
    let mut child = Command::new("sh")
        .arg(&script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn sh");
    let input = format!(
        "{{\"hook_event_name\":\"PreToolUse\",\"tool_name\":{},\"tool_input\":{tool_input}}}\n",
        quote(tool)
    );
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
    let out = child.wait_with_output().expect("wait for hook");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn claim_plugin_hook_refuses_raw_spec_edits() {
    let hooks = plugin_json("hooks/hooks.json");
    let entries = hooks.get("hooks").get("PreToolUse").arr();
    let matcher = entries
        .iter()
        .find(|e| format!("{e:?}").contains("refuse-raw-spec-edit.sh"))
        .expect("PreToolUse entry for the hook")
        .get("matcher")
        .str();
    for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
        assert!(matcher.split('|').any(|m| m == tool), "{tool} in {matcher}");
    }
    let dir = temp_dir_for_hook();
    let spec = dir.join("raki.reqspec");
    std::fs::write(&spec, "module raki\n").expect("write spec");
    for (tool, path) in [
        ("Edit", spec.display().to_string()),
        (
            "Write",
            dir.join(".hueraki/store/store.txt").display().to_string(),
        ),
        ("MultiEdit", "docs/examples/checkout.reqspec".to_string()),
        // Case-insensitive, and `\` is matched as `/`.
        ("Write", "x.REQSPEC".to_string()),
        ("Write", "/repo/.HueRaki/store/store.txt".to_string()),
        ("Write", "C:\\a\\.hueraki\\x".to_string()),
        // Windows aliases: a `:` stream suffix, trailing dots and spaces.
        ("Write", ".hueraki::$INDEX_ALLOCATION/store.txt".to_string()),
        ("Write", "x.reqspec::$DATA ".to_string()),
    ] {
        let (code, message) = run_hook(tool, &path);
        assert_eq!(code, 2, "{tool} {path} is blocked");
        for word in ["propose", "approve", "apply"] {
            assert!(message.contains(word), "message names {word}: {message}");
        }
    }
    // NotebookEdit names its target in `notebook_path`.
    let (code, message) = run_hook_input("NotebookEdit", "{\"notebook_path\":\"a.reqspec\"}");
    assert_eq!(code, 2, "NotebookEdit of a.reqspec is blocked: {message}");
    for word in ["propose", "approve", "apply"] {
        assert!(message.contains(word), "message names {word}: {message}");
    }
    assert_eq!(
        run_hook_input("NotebookEdit", "{\"notebook_path\":\"notes/a.ipynb\"}").0,
        0,
        "an ordinary notebook is allowed"
    );
    assert_eq!(std::fs::read(&spec).expect("read spec"), b"module raki\n");
    for path in [
        "/repo/crates/hueraki-cli/src/main.rs",
        "notes/a.reqspec.md",
        "C:\\src\\main.rs",
    ] {
        assert_eq!(run_hook("Edit", path).0, 0, "{path} is allowed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A write-type tool call whose path the hook cannot resolve is refused
/// (exit 2): no path key, an empty path, or an escape the hook does not
/// decode.
#[test]
fn claim_plugin_hook_fails_closed() {
    for (tool, tool_input) in [
        ("Write", "{\"content\":\"x\"}"),
        ("Edit", "{\"file_path\":\"\",\"old_string\":\"a\"}"),
        ("MultiEdit", "{}"),
        ("NotebookEdit", "{\"new_source\":\"x\"}"),
        ("NotebookEdit", "{\"notebook_path\":\"\"}"),
        ("Write", "{\"file_path\":\"/r/a\\u002ers\"}"),
    ] {
        let (code, message) = run_hook_input(tool, tool_input);
        assert_eq!(code, 2, "{tool} {tool_input} is refused: {message}");
        assert!(
            message.contains("could not be resolved"),
            "message says the path could not be resolved: {message}"
        );
    }
    // A path that resolves and is no spec is still allowed.
    assert_eq!(run_hook("Write", "src/main.rs").0, 0);
}

/// `plugin/tests/hooks-and-mcp.sh`, the smoke script of the hook, passes. It
/// needs `sh` and `python3` and no raki binary, so `make test` runs it here.
#[test]
fn plugin_hook_smoke_script_passes() {
    let script = plugin_dir().join("tests/hooks-and-mcp.sh");
    let out = Command::new("sh")
        .arg(&script)
        .stdin(Stdio::null())
        .output()
        .expect("spawn sh");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{} failed:\n{}{}",
        script.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn temp_dir_for_hook() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("raki-plugin-hook-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

// ---------------------------------------------------------------------------
// approve (ADR-0025 §2)
// ---------------------------------------------------------------------------

/// `claim_mcp_approve_description_says_unattested`: the description of the
/// `approve` tool, read from `tools/list`, contains the word `unattested`
/// and says in one plain sentence that an approval given through MCP is
/// unattested, in at most 120 characters.
#[test]
fn claim_mcp_approve_description_says_unattested() {
    let ws = Workspace::new("approve-description");
    let mut server = ws.server();
    let response = server.request("tools/list", "{}");
    let tools = response.get("result").get("tools").arr();
    let approve = tools
        .iter()
        .find(|tool| tool.get("name").str() == "approve")
        .expect("tools/list has `approve`");
    let description = approve.get("description").str();
    assert!(description.contains("unattested"), "{description}");
    assert!(
        description.contains("An approval given through MCP is unattested."),
        "{description}"
    );
    assert!(
        description.chars().count() <= 120,
        "{} characters: {description}",
        description.chars().count()
    );
    // No other tool claims or disclaims attestation.
    for tool in tools {
        if tool.get("name").str() != "approve" {
            assert!(
                !tool.get("description").str().contains("verified"),
                "{tool:?}"
            );
        }
    }
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// ADR-0033: the `show` tool
// ---------------------------------------------------------------------------

/// `count` claims named `c1`, `c2`, ...: the odd ones on subject `shop.odd`,
/// the even ones on `shop.even`. The last claim has the name of the first
/// under another kind, so two claims share an id.
fn many_claims(count: usize) -> String {
    let mut text = SPEC
        .split_once("requirement a")
        .expect("SPEC has claim_a")
        .0
        .to_owned();
    for number in 1..=count {
        let (header, subject) = match (number == count, number % 2) {
            (true, _) => ("api requirement c1".to_owned(), "shop.last"),
            (false, 1) => (format!("requirement c{number}"), "shop.odd"),
            (false, _) => (format!("requirement c{number}"), "shop.even"),
        };
        text.push_str(&format!(
            "{header}\n  owner al\n  priority P1\n  source pol\n{{\n  subject {subject}\n  must x.v{number} == {number}\n}}\n"
        ));
    }
    text
}

/// `{"spec":"s.reqspec"<more>}`.
fn show_args(more: &str) -> String {
    format!("{{\"spec\":\"{SPEC_FILE}\"{more}}}")
}

/// The items of every part of a `show` call, following `next_after` until
/// it is `null`, and the number of calls. No part has more than `bound`
/// items and each states the same total.
fn all_parts(server: &mut Server, more: &str, bound: usize) -> (Vec<Json>, usize) {
    let mut items: Vec<Json> = Vec::new();
    let mut after = String::new();
    let mut matched = None;
    for calls in 1..1000 {
        let part = server.call("show", &show_args(&format!("{more}{after}")));
        assert_eq!(part.status(), "ok", "{}", part.raw);
        let summary = part.envelope().get("summary");
        let got = part.envelope().get("items").arr();
        assert!(got.len() <= bound, "{} items: {}", got.len(), part.raw);
        items.extend(got.iter().cloned());
        let total = summary.get("matched").num();
        assert_eq!(*matched.get_or_insert(total), total, "{}", part.raw);
        if summary.get("truncated").bool() {
            assert_eq!(got.len(), bound, "a part that is cut off is full");
            after = format!(",\"after\":{}", summary.get("next_after").num());
        } else {
            assert_eq!(summary.get("next_after"), &Json::Null);
            assert_eq!(items.len() as f64, total);
            return (items, calls);
        }
    }
    panic!("`next_after` never became null");
}

/// The text of each item.
fn texts(items: &[Json]) -> Vec<&str> {
    items
        .iter()
        .map(|item| item.get("span").get("text").str())
        .collect()
}

/// The claims of a text of [`many_claims`], in document order.
fn blocks(spec: &str) -> Vec<&str> {
    let at = spec.find("requirement c1\n").expect("the first claim");
    spec[at..]
        .split_inclusive("\n}\n")
        .map(str::trim_end)
        .collect()
}

/// One claim by id: its fields and text and no other claim. An unknown id
/// is a tool error that names the id.
#[test]
fn show_returns_one_claim_and_names_an_unknown_id() {
    let ws = Workspace::new("show-one");
    let mut server = ws.server();
    let one = server.call("show", &show_args(",\"claim\":\"claim_a\""));
    assert_eq!((one.status(), one.is_error), ("ok", false), "{}", one.raw);
    assert_holds_cli_envelope(
        &ws,
        &one,
        &["show", SPEC_FILE, "--limit", "50", "--claim", "claim_a"],
    );
    let items = one.envelope().get("items").arr();
    assert_eq!(items.len(), 1, "{}", one.raw);
    let item = &items[0];
    assert_eq!(
        item.keys(),
        [
            "id",
            "kind",
            "status",
            "owner",
            "priority",
            "sources",
            "assertions",
            "span"
        ]
    );
    assert_eq!(item.get("id").str(), "claim_a");
    assert_eq!(item.get("kind").str(), "requirement");
    assert!(!item.get("status").str().is_empty());
    assert_eq!(item.get("owner").str(), "al@example.com");
    assert_eq!(item.get("priority").str(), "P0");
    assert_eq!(item.get("sources").arr()[0].get("alias").str(), "pol");
    assert_eq!(item.get("assertions").arr()[0].get("subject").str(), "x.y");
    assert_eq!(
        item.get("span").get("text").str(),
        "requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}"
    );
    assert!(!one.raw.contains("claim_b") && !one.raw.contains("requirement b"));

    let unknown = server.call("show", &show_args(",\"claim\":\"claim_nope\""));
    assert!(unknown.is_error, "{}", unknown.raw);
    assert_eq!(unknown.status(), "missing_input");
    let diagnostic = &unknown.envelope().get("diagnostics").arr()[0];
    assert_eq!(diagnostic.get("kind").str(), "not_found");
    assert!(diagnostic.get("message").str().contains("`claim_nope`"));
    assert_eq!(server.finish().0, 0);
}

/// The subject filter returns every claim on the subject and no other, also
/// in parts; a subject of no claim is an empty answer, and equality is
/// exact.
#[test]
fn show_filters_by_exact_subject() {
    let ws = Workspace::new("show-subject");
    let spec = many_claims(8);
    ws.write(SPEC_FILE, &spec);
    let mut server = ws.server();
    for subject in ["shop.odd", "shop.even", "shop.last"] {
        let line = format!("\n  subject {subject}\n");
        let expected: Vec<&str> = blocks(&spec)
            .into_iter()
            .filter(|block| block.contains(&line))
            .collect();
        assert!(!expected.is_empty());
        for (limit, bound) in [("", 50), (",\"limit\":1", 1), (",\"limit\":2", 2)] {
            let more = format!(",\"subject\":\"{subject}\"{limit}");
            let (items, _) = all_parts(&mut server, &more, bound);
            assert_eq!(texts(&items), expected, "{more}");
        }
    }
    for subject in ["shop", "shop.od", "shop.Odd", "x.v1"] {
        let more = format!(",\"subject\":\"{subject}\"");
        let (items, calls) = all_parts(&mut server, &more, 50);
        assert_eq!((items.len(), calls), (0, 1), "{subject}");
    }
    assert_eq!(server.finish().0, 0);
}

/// `claim_mcp_show_result_is_bounded`: a call without `limit` returns at
/// most 50 items, no call returns more than its `limit`, a cut-off result
/// says so with the total and the next `after`, and following it gives every
/// claim once in document order, two claims with one id included. A `limit`
/// outside 1 to 200 or that is no integer is a -32602.
#[test]
fn claim_mcp_show_result_is_bounded() {
    let ws = Workspace::new("show-bound");
    let spec = many_claims(203);
    ws.write(SPEC_FILE, &spec);
    let expected = blocks(&spec);
    assert_eq!(expected.len(), 203);
    let mut server = ws.server();

    let first = server.call("show", &show_args(""));
    let summary = first.envelope().get("summary");
    assert_eq!(first.envelope().get("items").arr().len(), 50);
    assert_eq!(summary.get("claims").num(), 50.0);
    assert_eq!(summary.get("matched").num(), 203.0);
    assert_eq!(summary.get("truncated"), &Json::Bool(true));
    assert_eq!(summary.get("next_after").num(), 50.0);

    for (more, bound, calls) in [
        ("", 50, 5),
        (",\"limit\":7", 7, 29),
        (",\"limit\":200", 200, 2),
    ] {
        let (items, called) = all_parts(&mut server, more, bound);
        assert_eq!(texts(&items), expected, "{more}");
        assert_eq!(called, calls, "{more}");
    }
    // The shared id: both claims, one per part, and `after` past the end.
    let (both, calls) = all_parts(&mut server, ",\"claim\":\"claim_c1\",\"limit\":1", 1);
    assert_eq!(texts(&both), [expected[0], expected[202]]);
    assert_eq!(calls, 2);
    let past = server.call("show", &show_args(",\"after\":203"));
    assert_eq!(past.status(), "ok");
    assert!(past.envelope().get("items").arr().is_empty());
    assert_eq!(
        past.envelope().get("summary").get("truncated"),
        &Json::Bool(false)
    );

    for bad in [
        "\"limit\":0",
        "\"limit\":201",
        "\"limit\":-1",
        "\"limit\":1.5",
        "\"limit\":1e1",
        "\"limit\":99999999999999999999999",
        "\"limit\":\"5\"",
        "\"limit\":null",
        "\"after\":-1",
        "\"after\":\"x\"",
        "\"names\":\"true\"",
        "\"names\":1",
        "\"claim\":\"--names\"",
        "\"subject\":\"\"",
        "\"store\":\"s\"",
    ] {
        server.refused("show", &show_args(&format!(",{bad}")));
    }
    let mixed = server.call("show", &show_args(",\"names\":true,\"claim\":\"claim_c1\""));
    assert!(mixed.is_error);
    assert_eq!(mixed.status(), "usage_error");
    assert_eq!(server.finish().0, 0);
}

/// A spec with every way to use a name: a claim with a subject, one with a
/// `forall`, one with both, one with neither.
fn names_spec() -> String {
    let head = SPEC.split_once("requirement a").expect("claim_a").0;
    let claim = |name: &str, body: &str| {
        format!("requirement {name}\n  owner al\n  priority P1\n  source pol\n{{\n{body}}}\n")
    };
    [
        head.to_owned(),
        claim("a", "  subject shop.cart\n  must shop.max_items <= 50\n"),
        claim(
            "b",
            "  subject shop.badge\n  must shop.max_items <= 9\n  must shop.color == red\n",
        ),
        claim("c", "  forall o : shop.Order\n  must o.state == open\n"),
        claim(
            "d",
            "  subject shop.desk\n  forall o : shop.Order\n  must o.owner == al\n",
        ),
        claim("e", "  must shop.currency == eur\n"),
    ]
    .concat()
}

/// `claim_show_names_lists_spec_vocabulary`: the list has the subjects, the
/// `forall` types and the attributes the claims use, no more and no less,
/// whole or in parts; a fragment in listed names has no unknown-name warning
/// from `propose`, and a name outside the list has one.
#[test]
fn claim_show_names_lists_spec_vocabulary() {
    let ws = Workspace::new("show-names");
    ws.write(SPEC_FILE, &names_spec());
    let mut server = ws.server();
    let line = |item: &Json| -> String {
        let (kind, name) = (item.get("kind").str(), item.get("name").str());
        if kind != "attribute" {
            assert_eq!(item.keys(), ["kind", "name"]);
            return format!("{kind} {name}");
        }
        assert_eq!(item.keys(), ["kind", "name", "alias", "subjects"]);
        let alias = match item.get("alias") {
            Json::Null => "-",
            alias => alias.str(),
        };
        let subjects = item.get("subjects").strings().join(",");
        format!("{kind} {name} {alias} [{subjects}]")
    };
    let expected = [
        "subject shop.badge",
        "subject shop.cart",
        "subject shop.desk",
        "forall shop.Order",
        "attribute shop.Order.owner shop.owner [shop.desk]",
        "attribute shop.Order.state shop.state []",
        "attribute shop.color - [shop.badge]",
        "attribute shop.currency - []",
        "attribute shop.max_items - [shop.badge,shop.cart]",
    ];
    for (more, bound) in [(",\"names\":true", 50), (",\"names\":true,\"limit\":2", 2)] {
        let (items, _) = all_parts(&mut server, more, bound);
        assert_eq!(items.iter().map(line).collect::<Vec<_>>(), expected);
    }
    let names = server.call("show", &show_args(",\"names\":true"));
    assert_holds_cli_envelope(
        &ws,
        &names,
        &["show", SPEC_FILE, "--limit", "50", "--names"],
    );
    assert_eq!(names.envelope().get("summary").get("names").num(), 9.0);
    // `false` is the same as no argument.
    let claims = server.call("show", &show_args(",\"names\":false"));
    assert_eq!(claims.raw, server.call("show", &show_args("")).raw);

    let mut warned = |body: &str| -> Vec<String> {
        let fragment =
            format!("requirement z\n  owner al\n  priority P1\n  source pol\n{{\n{body}}}\n");
        let result = server.call("propose", &strict_args(&fragment, "names-key-0001"));
        match result.envelope().get("summary").find("name_warnings") {
            None => Vec::new(),
            Some(warnings) => warnings
                .arr()
                .iter()
                .map(|w| format!("{} {}", w.get("kind").str(), w.get("name").str()))
                .collect(),
        }
    };
    for known in [
        "  subject shop.cart\n  must shop.max_items <= 40\n",
        "  subject shop.badge\n  must shop.color == red\n",
        "  forall o : shop.Order\n  must o.state == open\n",
        "  subject shop.desk\n  forall o : shop.Order\n  must o.owner == al\n",
        "  subject shop.cart\n  must shop.state == open\n",
        "  must shop.currency == eur\n",
    ] {
        assert_eq!(warned(known), Vec::<String>::new(), "{known}");
    }
    for (unknown, expected) in [
        (
            "  subject shop.till\n  must shop.currency == eur\n",
            "unknown_entity shop.till",
        ),
        (
            "  forall o : shop.Refund\n  must shop.currency == eur\n",
            "unknown_entity shop.Refund",
        ),
        (
            "  subject shop.cart\n  must shop.min_items >= 1\n",
            "unknown_attribute shop.min_items",
        ),
    ] {
        assert_eq!(warned(unknown), [expected], "{unknown}");
    }
    assert_eq!(server.finish().0, 0);
}

// ---------------------------------------------------------------------------
// ADR-0033: `strict_names` of `propose`
// ---------------------------------------------------------------------------

/// [`propose_args`] with `"strict_names":true`.
fn strict_args(fragment: &str, key: &str) -> String {
    let mut args = propose_args(fragment, key);
    args.pop();
    args.push_str(",\"strict_names\":true}");
    args
}

/// `claim_mcp_propose_strict_names_records_nothing`: with `strict_names` a
/// name warning is the status `name_warnings`, which lists the name and is
/// no tool error, and the store is untouched, for a clean fragment too. The
/// key stays free: the same call without `strict_names` records a proposal
/// and is not a replay, with the status it had before.
#[test]
fn claim_mcp_propose_strict_names_records_nothing() {
    let known = "requirement k\n  owner al\n  priority P1\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n";
    for (fragment, status) in [(CLEAN_FRAGMENT, "name_warnings"), (known, "ok")] {
        let ws = Workspace::new("strict-names");
        ws.link("REQ-INV-001", "claim_a", "alpha");
        let before = ws.everything();
        assert!(before.contains_key(&format!("{STORE}/store.txt")));
        let mut server = ws.server();
        let key = "strict-key-0001";
        let mut with_store = strict_args(fragment, key);
        with_store.pop();
        with_store.push_str(&format!(",\"store\":\"{STORE}\"}}"));
        for arguments in [strict_args(fragment, key), with_store] {
            let strict = server.call("propose", &arguments);
            assert_eq!(
                (strict.status(), strict.is_error),
                (status, false),
                "{}",
                strict.raw
            );
            assert_result_shape(&strict, "strict_names");
            assert_eq!(strict.field("schema"), "raki.spec-report.v1");
            assert_eq!(ws.everything(), before, "a strict_names call wrote");
            let warnings = strict.envelope().get("summary").find("name_warnings");
            let diagnostics = strict.envelope().get("diagnostics").messages().join("\n");
            if status == "ok" {
                assert!(warnings.is_none(), "{}", strict.raw);
                continue;
            }
            let names: Vec<&str> = warnings
                .expect("name_warnings")
                .arr()
                .iter()
                .map(|warning| warning.get("name").str())
                .collect();
            assert_eq!(names, ["s.v", "x.w"]);
            assert!(diagnostics.contains("name=s.v:") && diagnostics.contains("name=x.w:"));
        }

        // Without the argument, or with `false`: recorded, as before.
        let mut plain = strict_args(fragment, key);
        if status == "ok" {
            plain = plain.replace("\"strict_names\":true", "\"strict_names\":false");
        } else {
            plain = plain.replace(",\"strict_names\":true", "");
        }
        let recorded = server.call("propose", &plain);
        assert_eq!(recorded.status(), "ok", "{}", recorded.raw);
        assert!(recorded.envelope().find("replayed").is_none());
        let proposal = recorded.field("proposal");
        assert!(is_proposal_id(proposal));
        assert_eq!(
            ws.read(&format!("{STORE}/proposals/{proposal}.fragment")),
            fragment
        );
        let diagnostics = recorded.envelope().get("diagnostics").messages().join("\n");
        assert_eq!(diagnostics.contains("name=s.v:"), status != "ok");
        assert_eq!(server.finish().0, 0);
    }
}

/// `claim_propose_name_check_reads_declarations` through the server: with
/// `strict_names` an attribute that a declared term does not have is the
/// status `name_warnings`, the warning names the term and lists its
/// declared attributes, and the store has no proposal. A claim on a declared
/// attribute that no claim uses yet is `ok`.
#[test]
fn strict_names_reports_the_declared_attributes_of_a_term_and_stores_nothing() {
    let ws = Workspace::new("declared-names");
    ws.write(
        SPEC_FILE,
        &format!(
            "{SPEC}term Link owner al \"A link sent by email.\"\n  \
             attr valid_minutes : Integer\n  attr audience : String\n"
        ),
    );
    ws.link("REQ-INV-001", "claim_a", "alpha");
    let before = ws.everything();
    let fragment = |attribute: &str| {
        format!(
            "requirement c\n  owner al\n  priority P1\n  source pol\n{{\n  \
             forall l : m.Link\n  must l.{attribute} == 24\n}}\n"
        )
    };
    let mut server = ws.server();

    let strict = server.call(
        "propose",
        &strict_args(&fragment("valid_hours"), "declared-key-0001"),
    );
    assert_eq!(
        (strict.status(), strict.is_error),
        ("name_warnings", false),
        "{}",
        strict.raw
    );
    let line = "name warning: claim=claim_c kind=unknown_attribute name=m.Link.valid_hours: \
                attribute \"valid_hours\" is not declared on term \"Link\"; declared: \
                valid_minutes, audience";
    assert_eq!(strict.envelope().get("diagnostics").messages(), [line]);
    let warnings = strict
        .envelope()
        .get("summary")
        .find("name_warnings")
        .expect("name_warnings")
        .arr();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].get("kind").str(), "unknown_attribute");
    assert_eq!(warnings[0].get("name").str(), "m.Link.valid_hours");
    assert_eq!(warnings[0].get("term").str(), "Link");
    let declared: Vec<&str> = warnings[0]
        .get("declared_attributes")
        .arr()
        .iter()
        .map(|name| name.str())
        .collect();
    assert_eq!(declared, ["valid_minutes", "audience"]);
    assert_eq!(ws.everything(), before, "a strict_names call wrote");
    assert!(!ws.store_dir().join("proposals").exists());

    let known = server.call(
        "propose",
        &strict_args(&fragment("valid_minutes"), "declared-key-0002"),
    );
    assert_eq!(known.status(), "ok", "{}", known.raw);
    assert!(known
        .envelope()
        .get("summary")
        .find("name_warnings")
        .is_none());
    assert_eq!(ws.everything(), before, "a strict_names call wrote");
    assert_eq!(server.finish().0, 0);
}

/// A conflict and a claim above the priority cap are reported before a name
/// warning; a value that is not a boolean, and a call without the required
/// key, are refused before any command runs.
#[test]
fn strict_names_keeps_the_order_of_findings_and_checks_its_value() {
    let ws = Workspace::new("strict-order");
    let mut server = ws.server();
    let before = ws.everything();
    let unknown_name = "  must x.unknown == 1\n}\n";
    let conflicting = TYING_AT_CAP_FRAGMENT.replace("}\n", unknown_name);
    let above_cap = CLEAN_FRAGMENT.replace("priority P1", "priority P0");
    for (fragment, status) in [
        (&conflicting, "conflicts"),
        (&above_cap, "priority_above_cap"),
    ] {
        let result = server.call("propose", &strict_args(fragment, "order-key-0001"));
        assert_eq!(result.status(), status, "{}", result.raw);
        assert!(!result.is_error);
        assert!(result
            .envelope()
            .get("summary")
            .find("name_warnings")
            .is_some());
    }
    let good = strict_args(CLEAN_FRAGMENT, "order-key-0001");
    for bad in ["\"true\"", "1", "null", "[true]", "\"\""] {
        let arguments = good.replace("\"strict_names\":true", &format!("\"strict_names\":{bad}"));
        let message = server.refused("propose", &arguments);
        assert!(message.contains("`strict_names`"), "{message}");
    }
    let no_key = good.replace(",\"idempotency_key\":\"order-key-0001\"", "");
    assert!(server
        .refused("propose", &no_key)
        .contains("idempotency_key"));
    assert_eq!(ws.everything(), before);
    assert_eq!(server.finish().0, 0);
}

/// The description of `propose` says that a `strict_names` call stores
/// nothing.
#[test]
fn propose_description_says_strict_names_stores_no_proposal() {
    let ws = Workspace::new("propose-description");
    let mut server = ws.server();
    let response = server.request("tools/list", "{}");
    let description = response
        .get("result")
        .get("tools")
        .arr()
        .iter()
        .find(|tool| tool.get("name").str() == "propose")
        .expect("tools/list has `propose`")
        .get("description")
        .str();
    assert!(
        description.contains("With strict_names: only checks, stores no proposal."),
        "{description}"
    );
    assert!(description.chars().count() <= 120);
    assert_eq!(server.finish().0, 0);
}
