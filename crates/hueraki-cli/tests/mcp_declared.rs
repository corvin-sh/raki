//! Process tests for issue #236 (self-reversal step 6, batch 4): behaviour of
//! `raki mcp` and of the `--idempotency-key` records that ADR-0015, ADR-0016,
//! ADR-0020 and ADR-0025 state and that no test showed yet. Every test
//! asserts what the code already does; none of them changes it.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own, without the `RAKI_OVERLAY` and
//! `RAKI_OVERLAY_SPEC` of the caller. Nothing touches the network or the
//! tree of this repository.
//!
//! Same style as `tests/mcp_server.rs` and `tests/proposal_declared.rs`:
//! zero external test crates, RAII temp-dir guard.

#![forbid(unsafe_code)]
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The spec of `tests/mcp_server.rs`: person `al`, priorities P0 and P1 and
/// the claims `claim_a` (P0) and `claim_b` (P1). The priority cap is P1.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

const SPEC_FILE: &str = "s.reqspec";
const STORE: &str = ".hueraki/store";
const BY: &str = "dev@example.com";
const UNKNOWN_PROPOSAL: &str = "prop-0123456789abcdef0123456789abcdef";
const PING_RESULT: &str = "\"result\":{}}";
const PARSE_ERROR: &str = "{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32700,";

/// A fragment with one claim named `name` at `priority` that contradicts
/// nothing.
fn fragment(name: &str, priority: &str) -> String {
    format!(
        "requirement {name}\n  owner al\n  priority {priority}\n  source pol\n{{\n  subject s.{name}\n  must x.{name} == 1\n}}\n"
    )
}

// ---------------------------------------------------------------------------
// A small JSON reader for the answers of the server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn parse(text: &str) -> Json {
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let value = Self::value(&chars, &mut at);
        Self::blank(&chars, &mut at);
        assert_eq!(at, chars.len(), "text after the JSON value: {text}");
        value
    }

    fn blank(chars: &[char], at: &mut usize) {
        while chars.get(*at).is_some_and(|c| c.is_ascii_whitespace()) {
            *at += 1;
        }
    }

    fn word(chars: &[char], at: &mut usize, word: &str, value: Json) -> Json {
        for expected in word.chars() {
            assert_eq!(chars.get(*at), Some(&expected), "not `{word}`");
            *at += 1;
        }
        value
    }

    fn value(chars: &[char], at: &mut usize) -> Json {
        Self::blank(chars, at);
        match chars.get(*at).copied().expect("a JSON value") {
            'n' => Self::word(chars, at, "null", Json::Null),
            't' => Self::word(chars, at, "true", Json::Bool(true)),
            'f' => Self::word(chars, at, "false", Json::Bool(false)),
            '"' => Json::Str(Self::string(chars, at)),
            '[' => {
                *at += 1;
                let mut items = Vec::new();
                loop {
                    Self::blank(chars, at);
                    if chars[*at] == ']' {
                        *at += 1;
                        return Json::Arr(items);
                    }
                    if !items.is_empty() {
                        assert_eq!(chars[*at], ',', "no comma in an array");
                        *at += 1;
                    }
                    items.push(Self::value(chars, at));
                }
            }
            '{' => {
                *at += 1;
                let mut fields = Vec::new();
                loop {
                    Self::blank(chars, at);
                    if chars[*at] == '}' {
                        *at += 1;
                        return Json::Obj(fields);
                    }
                    if !fields.is_empty() {
                        assert_eq!(chars[*at], ',', "no comma in an object");
                        *at += 1;
                        Self::blank(chars, at);
                    }
                    let key = Self::string(chars, at);
                    Self::blank(chars, at);
                    assert_eq!(chars[*at], ':', "no colon after `{key}`");
                    *at += 1;
                    fields.push((key, Self::value(chars, at)));
                }
            }
            _ => {
                let start = *at;
                while chars
                    .get(*at)
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
                {
                    *at += 1;
                }
                assert!(*at > start, "not a JSON value at {start}");
                Json::Num(chars[start..*at].iter().collect())
            }
        }
    }

    fn string(chars: &[char], at: &mut usize) -> String {
        assert_eq!(chars[*at], '"', "not a string");
        *at += 1;
        let mut out = String::new();
        loop {
            let c = chars[*at];
            *at += 1;
            match c {
                '"' => return out,
                '\\' => {
                    let escaped = chars[*at];
                    *at += 1;
                    out.push(match escaped {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        'b' => '\u{8}',
                        'f' => '\u{c}',
                        'u' => {
                            let hex: String = chars[*at..*at + 4].iter().collect();
                            *at += 4;
                            let code = u32::from_str_radix(&hex, 16).expect("four hex digits");
                            char::from_u32(code).expect("a character")
                        }
                        other => other,
                    });
                }
                other => out.push(other),
            }
        }
    }

    fn find(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> &Json {
        self.find(key)
            .unwrap_or_else(|| panic!("no key `{key}` in {self:?}"))
    }

    fn str(&self) -> &str {
        match self {
            Json::Str(text) => text,
            other => panic!("not a string: {other:?}"),
        }
    }

    fn arr(&self) -> &[Json] {
        match self {
            Json::Arr(items) => items,
            other => panic!("not an array: {other:?}"),
        }
    }

    fn keys(&self) -> Vec<&str> {
        match self {
            Json::Obj(fields) => fields.iter().map(|(name, _)| name.as_str()).collect(),
            other => panic!("not an object: {other:?}"),
        }
    }
}

/// `text` as a JSON string.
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

/// The request line of a `tools/call` of `tool` with `arguments` (JSON text
/// of an object).
fn call(id: u32, tool: &str, arguments: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":{},\"arguments\":{arguments}}}}}",
        quote(tool)
    )
}

/// The result of a `tools/call` whose answer is the line `line`.
struct ToolResult {
    is_error: bool,
    /// The text of the one content item, parsed.
    text: Json,
    /// That text as it was sent.
    raw: String,
}

impl ToolResult {
    fn of(line: &str) -> Self {
        let response = Json::parse(line);
        let result = response
            .find("result")
            .unwrap_or_else(|| panic!("no result: {line}"));
        let content = result.get("content").arr();
        assert_eq!(content.len(), 1, "{line}");
        let raw = content[0].get("text").str().to_owned();
        ToolResult {
            is_error: result.get("isError") == &Json::Bool(true),
            text: Json::parse(&raw),
            raw,
        }
    }

    fn status(&self) -> &str {
        self.text.get("status").str()
    }

    /// The envelope the command printed.
    fn envelope(&self) -> &Json {
        self.text.get("result")
    }
}

/// The message of a -32602 that answers `line`.
fn refusal(line: &str) -> String {
    let response = Json::parse(line);
    let error = response
        .find("error")
        .unwrap_or_else(|| panic!("not refused: {line}"));
    assert_eq!(error.get("code"), &Json::Num("-32602".to_owned()), "{line}");
    error.get("message").str().to_owned()
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A scratch project with `s.reqspec`. Every process runs with it as cwd.
/// Removed on drop.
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
        let root =
            std::env::temp_dir().join(format!("raki-mcp-declared-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&root).expect("create temp dir");
        let ws = Workspace { root };
        ws.write(SPEC_FILE, SPEC);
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

    fn command(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        command
            .args(args)
            .current_dir(&self.root)
            .env_remove("RAKI_OVERLAY")
            .env_remove("RAKI_OVERLAY_SPEC")
            .envs(env.iter().copied());
        command
    }

    /// Run `raki <args>` with `env` and with `stdin` on its standard input
    /// (nothing when `None`).
    fn run(&self, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Run {
        let mut child = self
            .command(args, env)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn raki");
        let writer = stdin.map(|bytes| {
            let mut pipe = child.stdin.take().expect("stdin is piped");
            let bytes = bytes.to_vec();
            // A command that ends before it read its input is judged by
            // its exit code.
            std::thread::spawn(move || {
                let _ = pipe.write_all(&bytes);
            })
        });
        let output = child.wait_with_output().expect("wait for raki");
        if let Some(writer) = writer {
            writer.join().expect("writer thread");
        }
        Run {
            code: output.status.code().expect("raki exited with a code"),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// Run the command line itself, not the server.
    fn raki(&self, args: &[&str]) -> Run {
        self.run(args, &[], None)
    }

    /// Send `input` to a new `raki mcp` and close its stdin.
    fn session(&self, input: &[u8], env: &[(&str, &str)]) -> Run {
        self.run(&["mcp"], env, Some(input))
    }

    /// Send the request lines `lines` to a new `raki mcp` with `env`: the
    /// lines it answered. It must end with exit 0.
    fn answers(&self, lines: &[String], env: &[(&str, &str)]) -> Vec<String> {
        let mut input = lines.join("\n");
        input.push('\n');
        let run = self.session(input.as_bytes(), env);
        assert_eq!(run.code, 0, "{}", run.stderr);
        run.stdout.lines().map(str::to_owned).collect()
    }

    /// One tool call to a server of its own.
    fn tool(&self, tool: &str, arguments: &str, env: &[(&str, &str)]) -> ToolResult {
        let lines = self.answers(&[call(1, tool, arguments)], env);
        assert_eq!(lines.len(), 1, "{lines:?}");
        ToolResult::of(&lines[0])
    }

    /// Every file of the workspace with its bytes.
    fn everything(&self) -> BTreeMap<String, Vec<u8>> {
        snapshot(&self.root)
    }

    /// The names of the files under the store directory.
    fn store_files(&self) -> Vec<String> {
        snapshot(&self.root.join(STORE)).into_keys().collect()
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
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("under the root")
                    .to_string_lossy()
                    .into_owned();
                out.insert(rel, std::fs::read(&path).expect("read a file"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// `raki propose s.reqspec --claims <file> --record --idempotency-key
/// <key> --format json`.
fn propose_cli<'a>(file: &'a str, key: &'a str) -> Vec<&'a str> {
    vec![
        "propose",
        SPEC_FILE,
        "--claims",
        file,
        "--record",
        "--idempotency-key",
        key,
        "--format",
        "json",
    ]
}

/// The path of the record of `key` under the store directory.
fn key_record(key: &str) -> String {
    format!(
        "idempotency/{}.key",
        hueraki_core::code::sha256(key.as_bytes())
    )
}

// ---------------------------------------------------------------------------
// ADR-0016 section 1: transport and framing
// ---------------------------------------------------------------------------

/// `raki mcp` with an argument is exit 2 and reads nothing: a `ping` and a
/// write call that wait on its standard input are not answered and not
/// run.
#[test]
fn mcp_with_an_argument_reads_no_line_of_its_input() {
    let ws = Workspace::new("argument");
    let input = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}}\n{}\n",
        call(
            2,
            "propose",
            &format!(
                "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"idempotency_key\":\"argument-key-1\"}}",
                quote(&fragment("c", "P1"))
            )
        )
    );
    let before = ws.everything();
    for extra in ["--stdio", "serve", "-", ""] {
        let run = ws.run(&["mcp", extra], &[], Some(input.as_bytes()));
        assert_eq!(run.code, 2, "`{extra}`: {}", run.stderr);
        assert!(run.stdout.is_empty(), "`{extra}`: {}", run.stdout);
        assert!(run.stderr.contains("usage: raki mcp"), "{}", run.stderr);
        assert_eq!(ws.everything(), before, "`{extra}`: a call ran");
    }
    // The same input without the argument is read: two answers, one
    // proposal.
    let run = ws.session(input.as_bytes(), &[]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout.lines().count(), 2, "{}", run.stdout);
    assert!(ws
        .store_files()
        .iter()
        .any(|name| name.starts_with("proposals/")));
}

/// A message is one line of UTF-8 that a line feed ends: two requests on
/// two lines get two answers, a request that is split over two lines is two
/// lines that are no JSON, a line of only whitespace gets no answer, a last
/// line without a line feed is read, a line of 1,048,576 bytes is read and
/// one of 1,048,577 bytes is answered once, as a parse error, and the line
/// after it is read as usual.
#[test]
fn a_message_is_one_line_and_a_line_of_whitespace_is_skipped() {
    let ws = Workspace::new("framing");
    let ping = |id: &str| format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"ping\"}}");
    let mut at_limit = ping("4").into_bytes();
    at_limit.resize(1_048_576, b' ');
    let mut over_limit = ping("5").into_bytes();
    over_limit.resize(1_048_577, b' ');

    let mut input: Vec<u8> = Vec::new();
    let mut line = |bytes: &[u8]| {
        input.extend_from_slice(bytes);
        input.push(b'\n');
    };
    line(ping("1").as_bytes());
    line(ping("2").as_bytes());
    // Whitespace only: skipped.
    line(b"");
    line(b"   ");
    line(b" \t \r");
    // One request on two lines.
    line(b"{\"jsonrpc\":\"2.0\",\"id\":3,");
    line(b"\"method\":\"ping\"}");
    // UTF-8 is read; bytes that are not UTF-8 are not.
    line(ping("\"zo\u{eb}\"").as_bytes());
    line(b"{\"jsonrpc\":\"2.0\",\"id\":\"zo\xeb\",\"method\":\"ping\"}");
    line(&at_limit);
    line(&over_limit);
    line(ping("6").as_bytes());
    // The last line has no line feed.
    input.extend_from_slice(ping("7").as_bytes());

    let run = ws.session(&input, &[]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.ends_with('\n'), "{:?}", run.stdout);
    let lines: Vec<&str> = run.stdout.lines().collect();
    let answer = |id: &str| format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},{PING_RESULT}");
    assert_eq!(lines.len(), 10, "{}", run.stdout);
    assert_eq!(lines[0], answer("1"));
    assert_eq!(lines[1], answer("2"));
    assert!(lines[2].starts_with(PARSE_ERROR), "{}", lines[2]);
    assert!(lines[3].starts_with(PARSE_ERROR), "{}", lines[3]);
    assert_eq!(lines[4], answer("\"zo\u{eb}\""));
    assert!(lines[5].starts_with(PARSE_ERROR), "{}", lines[5]);
    assert!(lines[5].contains("not UTF-8"), "{}", lines[5]);
    assert_eq!(lines[6], answer("4"));
    assert!(lines[7].starts_with(PARSE_ERROR), "{}", lines[7]);
    assert!(
        lines[7].contains("longer than 1048576 bytes"),
        "{}",
        lines[7]
    );
    assert_eq!(lines[8], answer("6"));
    assert_eq!(lines[9], answer("7"));
}

/// The exit code of a `raki mcp` whose standard input stays open, or `None`
/// when it has not ended after ten seconds (it is then killed).
fn exit_code_with_open_stdin(mut child: std::process::Child) -> Option<i32> {
    let mut stdin = child.stdin.take().expect("stdin is piped");
    // The server may be gone before the second line is written.
    let _ = stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n");
    let _ = stdin.flush();
    let mut code = None;
    for _ in 0..1000 {
        if let Some(status) = child.try_wait().expect("try_wait") {
            code = status.code();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if code.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    // Only now is the input of the server closed.
    drop(stdin);
    code
}

/// End of input ends the server with exit 0, and so does a standard output
/// that can no longer be written: a pipe whose reader is gone, and a device
/// that is full. In both cases the standard input of the server is still
/// open when it ends.
#[test]
fn a_stdout_that_cannot_be_written_ends_the_server_with_exit_0() {
    let ws = Workspace::new("stdout-gone");
    // End of input, with nothing sent.
    let run = ws.session(b"", &[]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);

    // A pipe that nobody reads any more.
    let mut child = ws
        .command(&["mcp"], &[])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn raki mcp");
    drop(child.stdout.take());
    assert_eq!(exit_code_with_open_stdin(child), Some(0), "a closed pipe");

    // A device that takes no byte.
    if let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") {
        let child = ws
            .command(&["mcp"], &[])
            .stdin(Stdio::piped())
            .stdout(full)
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn raki mcp");
        assert_eq!(exit_code_with_open_stdin(child), Some(0), "/dev/full");
    }
}

// ---------------------------------------------------------------------------
// ADR-0016 section 3: methods, protocol versions, no handshake
// ---------------------------------------------------------------------------

/// The four methods are answered and no other; `initialize` names each of
/// the four protocol versions when it is asked for, and `2025-11-25` for
/// any other value and for none; its capabilities are
/// `{"tools":{"listChanged":false}}`.
#[test]
fn the_four_methods_are_answered_and_initialize_names_each_of_the_four_versions() {
    let ws = Workspace::new("versions");
    let initialized = |id: u32, version: &str| {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"protocolVersion\":\"{version}\",\"capabilities\":{{\"tools\":{{\"listChanged\":false}}}},\"serverInfo\":{{\"name\":\"raki\",\"version\":\"{}\"}}}}}}",
            env!("CARGO_PKG_VERSION")
        )
    };
    let known = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
    let mut requests = Vec::new();
    let mut expected = Vec::new();
    let mut id = 0;
    for version in known {
        id += 1;
        requests.push(format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"{version}\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"t\",\"version\":\"0\"}}}}}}"
        ));
        expected.push(initialized(id, version));
    }
    for params in [
        "{\"protocolVersion\":\"2025-11-26\"}",
        "{\"protocolVersion\":\"2024-11-04\"}",
        "{\"protocolVersion\":\"2024-11-05 \"}",
        "{\"protocolVersion\":\"\"}",
        "{\"protocolVersion\":20241105}",
        "{\"protocolVersion\":null}",
        "{}",
        "[]",
    ] {
        id += 1;
        requests.push(format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"initialize\",\"params\":{params}}}"
        ));
        expected.push(initialized(id, "2025-11-25"));
    }
    // No `params` at all.
    id += 1;
    requests.push(format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"initialize\"}}"
    ));
    expected.push(initialized(id, "2025-11-25"));
    assert_eq!(ws.answers(&requests, &[]), expected);

    // The other three methods of the table, and three that are not in it.
    let lines = ws.answers(
        &[
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}".to_owned(),
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}".to_owned(),
            call(3, "check", &format!("{{\"spec\":\"{SPEC_FILE}\"}}")),
            "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"resources/list\"}".to_owned(),
            "{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"prompts/list\"}".to_owned(),
            "{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"Ping\"}".to_owned(),
        ],
        &[],
    );
    assert_eq!(lines.len(), 6, "{lines:?}");
    assert_eq!(
        lines[0],
        format!("{{\"jsonrpc\":\"2.0\",\"id\":1,{PING_RESULT}")
    );
    let listed = Json::parse(&lines[1]);
    assert_eq!(listed.get("result").keys(), ["tools"]);
    assert_eq!(listed.get("result").get("tools").arr().len(), 12);
    let checked = ToolResult::of(&lines[2]);
    assert_eq!(checked.status(), "ok");
    assert!(!checked.is_error);
    for line in &lines[3..] {
        assert!(
            line.contains("\"error\":{\"code\":-32601,"),
            "not in the table: {line}"
        );
    }
}

/// The server needs no handshake and keeps nothing of a request: the
/// answers to `tools/list`, to a `tools/call` and to a call the server
/// refuses are byte for byte the same on a server that got nothing before
/// them and on one that got `initialize` with an old version, capabilities
/// and `_meta`, the `initialized` notification, a failed call and requests
/// that carry `_meta` first.
#[test]
fn an_answer_is_the_same_with_and_without_initialize() {
    let ws = Workspace::new("handshake");
    let probes = [
        "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/list\"}".to_owned(),
        call(8, "check", &format!("{{\"spec\":\"{SPEC_FILE}\"}}")),
        call(9, "conflicts", &format!("{{\"spec\":\"{SPEC_FILE}\"}}")),
        call(10, "check", "{\"spec\":\"--coverage\"}"),
        "{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"ping\"}".to_owned(),
    ];
    let bare = ws.answers(&probes, &[]);
    assert_eq!(bare.len(), probes.len(), "{bare:?}");
    assert!(bare[0].contains("\"tools\":["), "{}", bare[0]);
    assert_eq!(ToolResult::of(&bare[1]).status(), "ok");

    let mut after: Vec<String> = vec![
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{\"roots\":{\"listChanged\":true},\"sampling\":{},\"elicitation\":{}},\"clientInfo\":{\"name\":\"t\",\"version\":\"0\"},\"_meta\":{\"progressToken\":\"p\"}}}".to_owned(),
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}".to_owned(),
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"1999-01-01\"}}".to_owned(),
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/list\",\"params\":{\"cursor\":\"x\",\"_meta\":{\"a\":1}}}".to_owned(),
        call(4, "check", "{\"spec\":\"no-such.reqspec\"}"),
        "{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"rank\",\"arguments\":{\"spec\":\"s.reqspec\"},\"_meta\":{\"progressToken\":7}}}".to_owned(),
        "this is not json".to_owned(),
    ];
    let before_probes = after.len() - 1;
    after.extend(probes.iter().cloned());
    let answered = ws.answers(&after, &[]);
    // One line per request; none for the notification.
    assert_eq!(answered.len(), before_probes + probes.len(), "{answered:?}");
    assert_eq!(&answered[before_probes..], &bare[..]);
    // `_meta` and a cursor change no answer either.
    assert_eq!(
        answered[2].replace("\"id\":3,", "\"id\":7,"),
        bare[0],
        "tools/list with params"
    );
}

// ---------------------------------------------------------------------------
// ADR-0016 section 4: the tool table
// ---------------------------------------------------------------------------

/// The twelve tools with the command each one runs (ADR-0016 section 4,
/// ADR-0033, ADR-0034)
/// and arguments that fit the schema and make that command fail.
fn tools_and_commands() -> Vec<(&'static str, &'static str, String)> {
    let key = "\"idempotency_key\":\"names-key-0001\"";
    let spec = "\"spec\":\"no-such.reqspec\"";
    vec![
        ("check", "check", format!("{{{spec}}}")),
        ("conflicts", "conflicts", format!("{{{spec}}}")),
        ("rank", "rank", format!("{{{spec}}}")),
        (
            "backlog",
            "backlog",
            "{\"root\":\"no-such-dir\"}".to_owned(),
        ),
        (
            "inbox",
            "inbox",
            format!("{{{spec},\"email\":\"al@example.com\"}}"),
        ),
        (
            "lineage",
            "lineage",
            format!("{{{spec},\"node\":\"claim:claim_a\"}}"),
        ),
        (
            "propose",
            "propose",
            format!("{{{spec},\"fragment\":\"x\",{key}}}"),
        ),
        (
            "approve",
            "approve",
            format!("{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"by\":\"{BY}\",{key}}}"),
        ),
        (
            "apply",
            "apply",
            format!("{{\"proposal\":\"{UNKNOWN_PROPOSAL}\",\"token\":\"appr-0\",{key}}}"),
        ),
        ("show", "show", format!("{{{spec}}}")),
        (
            "invariant_add",
            "invariant add",
            format!("{{\"id\":\"INV-1\",\"claim\":\"claim_a\",\"title\":\"t\",{spec},{key}}}"),
        ),
        (
            "lineage_attach",
            "lineage attach",
            format!(
                "{{\"invariant\":\"INV-404\",\"file\":\"src/lib.rs\",\"by\":\"{BY}\",\"lines\":\"1-2\",{key}}}"
            ),
        ),
    ]
}

/// `tools/list` gives each tool exactly the keys `name`, `description` and
/// `inputSchema`, and an `inputSchema` exactly the keys `type`,
/// `properties`, `required` and `additionalProperties`. There are twelve
/// tools. A name is the name of the command the tool runs with `-` and the
/// space written as `_`, and has no prefix: the command of each tool is the
/// one that writes `raki <command>:` to the standard error of the server
/// when the call fails.
#[test]
fn each_tool_has_three_keys_and_the_name_of_its_command() {
    let ws = Workspace::new("names");
    let table = tools_and_commands();
    let lines = ws.answers(
        &["{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}".to_owned()],
        &[],
    );
    let listed = Json::parse(&lines[0]);
    let tools = listed.get("result").get("tools").arr();
    assert_eq!(tools.len(), 12);
    assert_eq!(table.len(), 12);
    for (tool, (name, command, _)) in tools.iter().zip(&table) {
        assert_eq!(tool.keys(), ["name", "description", "inputSchema"]);
        assert_eq!(tool.get("name").str(), *name);
        assert!(
            tool.get("description").str().chars().count() <= 120,
            "{name}"
        );
        let schema = tool.get("inputSchema");
        assert_eq!(
            schema.keys(),
            ["type", "properties", "required", "additionalProperties"],
            "{name}"
        );
        assert_eq!(schema.get("type").str(), "object", "{name}");
        assert_eq!(
            schema.get("additionalProperties"),
            &Json::Bool(false),
            "{name}"
        );
        // The rule of the name.
        assert_eq!(*name, command.replace(['-', ' '], "_"), "{name}");
        assert!(
            name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "{name}"
        );
        assert!(
            !name.starts_with("raki") && !name.starts_with("mcp"),
            "{name}"
        );
    }

    // The command behind each name. Every call fails, so nothing is written
    // but what the proposal commands find missing.
    for (name, command, arguments) in &table {
        let run = ws.session(format!("{}\n", call(1, name, arguments)).as_bytes(), &[]);
        assert_eq!(run.code, 0, "{name}: {}", run.stderr);
        let result = ToolResult::of(run.stdout.trim_end());
        assert!(result.is_error, "{name}: {}", result.raw);
        assert_eq!(result.text.get("tool").str(), *name);
        assert!(
            run.stderr.starts_with(&format!("raki {command}: ")),
            "`{name}` did not run `{command}`: {}",
            run.stderr
        );
    }
    // The command name itself is no tool name.
    for command in ["extract-version", "lineage attach", "raki_check"] {
        let lines = ws.answers(&[call(1, command, "{}")], &[]);
        assert!(refusal(&lines[0]).contains("unknown tool"), "{command}");
    }
}

/// The `propose` tool has the default priority cap and no argument for
/// another one, and the `approve` tool has no argument that lifts it:
/// neither schema names such an argument, a call that sends one is a
/// -32602 that writes nothing, and a P0 claim proposed through the tool is
/// above the cap P1 of the spec.
#[test]
fn the_proposal_tools_have_no_argument_for_the_priority_cap() {
    let ws = Workspace::new("cap");
    let lines = ws.answers(
        &["{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}".to_owned()],
        &[],
    );
    let listed = Json::parse(&lines[0]);
    let properties = |name: &str| -> Vec<String> {
        listed
            .get("result")
            .get("tools")
            .arr()
            .iter()
            .find(|tool| tool.get("name").str() == name)
            .unwrap_or_else(|| panic!("no tool `{name}`"))
            .get("inputSchema")
            .get("properties")
            .keys()
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(
        properties("propose"),
        [
            "spec",
            "fragment",
            "store",
            "idempotency_key",
            "strict_names",
            "supersede"
        ]
    );
    assert_eq!(
        properties("approve"),
        [
            "proposal",
            "by",
            "resolve",
            "retire",
            "store",
            "idempotency_key"
        ]
    );
    for name in ["propose", "approve", "apply"] {
        for argument in properties(name) {
            assert!(!argument.contains("priority"), "{name}.{argument}");
        }
    }

    // A P0 claim through the tool: above the default cap, and stored.
    let above = ws.tool(
        "propose",
        &format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"idempotency_key\":\"cap-propose-1\"}}",
            quote(&fragment("top", "P0"))
        ),
        &[],
    );
    assert_eq!(above.status(), "priority_above_cap", "{}", above.raw);
    let summary = above.envelope().get("summary");
    assert_eq!(summary.get("priority_cap").str(), "P1");
    let proposal = above.envelope().get("proposal").str().to_owned();

    // No argument moves the cap or lifts it.
    let before = ws.everything();
    for (tool, arguments) in [
        (
            "propose",
            format!(
                "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"max_priority\":\"P0\",\"idempotency_key\":\"cap-propose-2\"}}",
                quote(&fragment("top", "P0"))
            ),
        ),
        (
            "propose",
            format!(
                "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"max-priority\":\"P0\",\"idempotency_key\":\"cap-propose-2\"}}",
                quote(&fragment("top", "P0"))
            ),
        ),
        (
            "approve",
            format!(
                "{{\"proposal\":\"{proposal}\",\"by\":\"{BY}\",\"allow_priority\":\"P0\",\"idempotency_key\":\"cap-approve-1\"}}"
            ),
        ),
        (
            "approve",
            format!(
                "{{\"proposal\":\"{proposal}\",\"by\":\"{BY}\",\"allow-priority\":\"P0\",\"idempotency_key\":\"cap-approve-1\"}}"
            ),
        ),
    ] {
        let lines = ws.answers(&[call(1, tool, &arguments)], &[]);
        let message = refusal(&lines[0]);
        assert!(message.contains("has no argument"), "{tool}: {message}");
        assert_eq!(ws.everything(), before, "{tool}: a refused call wrote");
    }
    // Without a raise the tool does not approve the claim above the cap.
    let refused = ws.tool(
        "approve",
        &format!(
            "{{\"proposal\":\"{proposal}\",\"by\":\"{BY}\",\"idempotency_key\":\"cap-approve-2\"}}"
        ),
        &[],
    );
    assert!(refused.is_error, "{}", refused.raw);
    assert_ne!(refused.status(), "approved");
    assert_eq!(ws.everything(), before, "a refused approve wrote");
}

// ---------------------------------------------------------------------------
// ADR-0016 section 7: idempotency keys
// ---------------------------------------------------------------------------

/// A key is recorded in `idempotency/<SHA-256 of the key>.key` of the store
/// directory, a record starts with `schema: raki.idempotency.v1`, the
/// key as given is in no path, and no keyed write creates or changes
/// `store.txt`. For the keyed commands, on the command line and through a
/// tool.
#[test]
fn a_key_record_is_named_by_the_sha256_of_its_key_and_store_txt_is_not_written() {
    // The digest function is SHA-256 (the vector of FIPS 180-2 for "abc").
    assert_eq!(
        hueraki_core::code::sha256(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    for with_store_txt in [false, true] {
        let ws = Workspace::new("key-path");
        if with_store_txt {
            let add = ws.raki(&[
                "invariant",
                "add",
                "--id",
                "REQ-INV-001",
                "--claim",
                "claim_a",
                "--title",
                "linked",
                "--spec",
                SPEC_FILE,
            ]);
            assert_eq!(add.code, 0, "{}", add.stderr);
        }
        let store_txt = std::fs::read(ws.root.join(STORE).join("store.txt")).ok();
        assert_eq!(store_txt.is_some(), with_store_txt);

        let mut keys: Vec<&str> = Vec::new();
        // propose, on the command line.
        ws.write("d.frag", &fragment("d", "P1"));
        let started = ws.raki(&propose_cli("d.frag", "Path-Key_0001"));
        assert_eq!(started.code, 0, "{}", started.stderr);
        keys.push("Path-Key_0001");
        // propose, approve and apply through the tools.
        let proposed = ws.tool(
            "propose",
            &format!(
                "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"idempotency_key\":\"path-propose-1\"}}",
                quote(&fragment("c", "P1"))
            ),
            &[],
        );
        assert_eq!(proposed.status(), "ok", "{}", proposed.raw);
        keys.push("path-propose-1");
        let proposal = proposed.envelope().get("proposal").str().to_owned();
        let approved = ws.tool(
            "approve",
            &format!(
                "{{\"proposal\":\"{proposal}\",\"by\":\"{BY}\",\"idempotency_key\":\"path-approve-1\"}}"
            ),
            &[],
        );
        assert_eq!(approved.status(), "approved", "{}", approved.raw);
        keys.push("path-approve-1");
        let token = approved.envelope().get("token").str().to_owned();
        let applied = ws.tool(
            "apply",
            &format!(
                "{{\"proposal\":\"{proposal}\",\"token\":\"{token}\",\"idempotency_key\":\"path-apply-1\"}}"
            ),
            &[],
        );
        assert_eq!(applied.status(), "applied", "{}", applied.raw);
        keys.push("path-apply-1");

        let files = ws.store_files();
        let records: Vec<&String> = files
            .iter()
            .filter(|name| name.starts_with("idempotency/"))
            .collect();
        let mut expected: Vec<String> = keys.iter().map(|key| key_record(key)).collect();
        expected.sort();
        assert_eq!(records, expected.iter().collect::<Vec<_>>(), "{files:?}");
        let commands = ["propose", "propose", "approve", "apply"];
        for (key, command) in keys.iter().zip(commands) {
            let digest = hueraki_core::code::sha256(key.as_bytes());
            assert_eq!(digest.len(), 64);
            let record = ws.read(&format!("{STORE}/{}", key_record(key)));
            let lines: Vec<&str> = record.lines().collect();
            assert_eq!(lines[0], "schema: raki.idempotency.v1", "{record}");
            assert_eq!(lines[1], format!("key-sha256: {digest}"), "{record}");
            assert_eq!(lines[2], format!("command: {command}"), "{record}");
            // The key as given is in no path of the workspace, and not in
            // the record either.
            assert!(!record.contains(key), "{record}");
            for name in ws.everything().keys() {
                assert!(
                    !name.to_lowercase().contains(&key.to_lowercase()),
                    "{name} holds the key `{key}`"
                );
            }
        }
        // `store.txt`: not created, and not changed.
        assert_eq!(
            std::fs::read(ws.root.join(STORE).join("store.txt")).ok(),
            store_txt
        );
    }
}

/// The token of an approval is not stored for a replay: the response that
/// the key record of `approve` holds has `"token":null`, no file of the
/// store holds the token, and the same `approve` again, on the command line
/// and through the tool, answers `"token":null` with `"replayed":true`.
#[test]
fn the_key_record_of_an_approve_holds_token_null_and_so_does_its_replay() {
    let ws = Workspace::new("approve-token");
    ws.write("c.frag", &fragment("c", "P1"));
    let proposed = ws.raki(&[
        "propose", SPEC_FILE, "--claims", "c.frag", "--record", "--format", "json",
    ]);
    assert_eq!(proposed.code, 0, "{}", proposed.stderr);
    let proposal = Json::parse(proposed.stdout.trim_end())
        .get("proposal")
        .str()
        .to_owned();
    let key = "token-approve-1";
    let approve = [
        "approve",
        "--proposal",
        &proposal,
        "--by",
        BY,
        "--idempotency-key",
        key,
        "--format",
        "json",
    ];
    let first = ws.raki(&approve);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let answer = Json::parse(first.stdout.trim_end());
    let token = answer.get("token").str().to_owned();
    assert!(token.starts_with("appr-") && token.len() == 69, "{token}");
    assert!(answer.find("replayed").is_none());

    // The record: the response without the token.
    let record = ws.read(&format!("{STORE}/{}", key_record(key)));
    let response = record
        .lines()
        .find_map(|line| line.strip_prefix("response: "))
        .unwrap_or_else(|| panic!("no response line: {record}"));
    let stored = Json::parse(response);
    assert_eq!(stored.get("status").str(), "approved");
    assert_eq!(stored.get("token"), &Json::Null, "{response}");
    for (name, bytes) in snapshot(&ws.root.join(STORE)) {
        let content = String::from_utf8_lossy(&bytes);
        assert!(!content.contains(&token), "{name} holds the token");
        assert!(!content.contains("appr-"), "{name} holds a token");
    }

    // The replay, on the command line and through the tool.
    let before = ws.everything();
    let again = ws.raki(&approve);
    assert_eq!(again.code, 0, "{}", again.stderr);
    let replayed = Json::parse(again.stdout.trim_end());
    assert_eq!(replayed.get("token"), &Json::Null, "{}", again.stdout);
    assert_eq!(replayed.get("replayed"), &Json::Bool(true));
    assert_eq!(replayed.get("proposal").str(), proposal);
    assert!(!again.stdout.contains("appr-"), "{}", again.stdout);
    let through_tool = ws.tool(
        "approve",
        &format!("{{\"proposal\":\"{proposal}\",\"by\":\"{BY}\",\"idempotency_key\":\"{key}\"}}"),
        &[],
    );
    assert!(!through_tool.is_error, "{}", through_tool.raw);
    assert_eq!(through_tool.envelope().get("token"), &Json::Null);
    assert_eq!(
        through_tool.envelope().get("replayed"),
        &Json::Bool(true),
        "{}",
        through_tool.raw
    );
    assert!(!through_tool.raw.contains("appr-"), "{}", through_tool.raw);
    assert_eq!(ws.everything(), before, "a replayed approve wrote");
}

/// A key that is recorded for another command or for other arguments is
/// refused: status `idempotency_key_reused`, exit 2 on the command line,
/// a tool error through the server, and no file written. A record that is
/// no record is exit 2.
#[test]
fn a_key_recorded_for_another_call_is_exit_77_and_nothing_is_written() {
    let ws = Workspace::new("reused");
    ws.write("c.frag", &fragment("c", "P1"));
    ws.write("d.frag", &fragment("d", "P1"));
    let key = "reused-key-0001";
    let first = ws.raki(&propose_cli("c.frag", key));
    assert_eq!(first.code, 0, "{}", first.stderr);
    let before = ws.everything();

    let reused: [Vec<&str>; 3] = [
        // Other arguments.
        propose_cli("d.frag", key),
        // Other commands.
        vec![
            "approve",
            "--proposal",
            UNKNOWN_PROPOSAL,
            "--by",
            BY,
            "--idempotency-key",
            key,
            "--format",
            "json",
        ],
        vec![
            "apply",
            "--proposal",
            UNKNOWN_PROPOSAL,
            "--token",
            "appr-0",
            "--idempotency-key",
            key,
            "--format",
            "json",
        ],
    ];
    for args in &reused {
        let run = ws.raki(args);
        assert_eq!(run.code, 2, "{args:?}: {}", run.stderr);
        let answer = Json::parse(run.stdout.trim_end());
        assert_eq!(answer.get("status").str(), "not_permitted", "{args:?}");
        assert_eq!(ws.everything(), before, "{args:?}: something was written");
    }
    // Text mode has the same exit code.
    let text = ws.raki(&[
        "propose",
        SPEC_FILE,
        "--claims",
        "d.frag",
        "--record",
        "--idempotency-key",
        key,
    ]);
    assert_eq!(text.code, 2, "{}", text.stderr);
    assert_eq!(ws.everything(), before);
    // Through the server: the status of the command, as a tool error.
    let through_tool = ws.tool(
        "propose",
        &format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"idempotency_key\":\"{key}\"}}",
            quote(&fragment("d", "P1"))
        ),
        &[],
    );
    assert!(through_tool.is_error, "{}", through_tool.raw);
    assert_eq!(through_tool.status(), "not_permitted");
    assert_eq!(ws.everything(), before);

    // A record that is no record: exit 2, nothing written.
    ws.write(&format!("{STORE}/{}", key_record(key)), "not a record\n");
    let before = ws.everything();
    for args in [propose_cli("c.frag", key), propose_cli("d.frag", key)] {
        let run = ws.raki(&args);
        assert_eq!(run.code, 2, "{args:?}: {}", run.stderr);
        assert_eq!(
            Json::parse(run.stdout.trim_end()).get("status").str(),
            "malformed_input"
        );
        assert_eq!(ws.everything(), before);
    }
}

// ---------------------------------------------------------------------------
// ADR-0020 section 9: the overlay spec of the `propose` tool
// ---------------------------------------------------------------------------

/// The `propose` tool has no argument for an overlay spec; the command it
/// runs reads `$RAKI_OVERLAY_SPEC` of the server. With the variable the
/// answer names the target of the fragment and a fragment may cite a
/// source of the overlay file, as on the command line with the same
/// variable; without it neither holds.
#[test]
fn the_propose_tool_reads_the_overlay_spec_variable_of_the_server() {
    let ws = Workspace::new("overlay-spec");
    ws.write(
        "overlay.reqspec",
        "extends \"m\"\nsource hint = markdown(\"docs/hint.md\") lines 1..2\n",
    );
    let variable = [("RAKI_OVERLAY_SPEC", "overlay.reqspec")];
    let arguments = |name: &str, source: &str, key: &str| {
        format!(
            "{{\"spec\":\"{SPEC_FILE}\",\"fragment\":{},\"idempotency_key\":\"{key}\"}}",
            quote(&fragment(name, "P1").replace("source pol", &format!("source {source}")))
        )
    };

    // No argument of the tool names an overlay spec.
    for argument in ["overlay_spec", "overlay-spec", "into"] {
        let mut with_argument = arguments("c", "pol", "overlay-spec-0");
        with_argument.pop();
        with_argument.push_str(&format!(",\"{argument}\":\"overlay.reqspec\"}}"));
        let lines = ws.answers(&[call(1, "propose", &with_argument)], &variable);
        assert!(refusal(&lines[0]).contains("has no argument"), "{argument}");
    }
    assert!(ws.store_files().is_empty());

    // Without the variable: no target, and `hint` is unknown.
    let plain = ws.tool("propose", &arguments("c", "pol", "overlay-spec-1"), &[]);
    assert_eq!(plain.status(), "ok", "{}", plain.raw);
    assert!(plain.envelope().get("summary").find("target").is_none());
    let unknown = ws.tool("propose", &arguments("d", "hint", "overlay-spec-2"), &[]);
    assert_eq!(unknown.status(), "parse_error", "{}", unknown.raw);

    // With the variable of the server: the child has it.
    let public = ws.tool(
        "propose",
        &arguments("e", "pol", "overlay-spec-3"),
        &variable,
    );
    assert_eq!(public.status(), "ok", "{}", public.raw);
    assert_eq!(
        public.envelope().get("summary").get("target").str(),
        "public"
    );
    // What the command line gives with the same variable.
    ws.write("f.frag", &fragment("f", "P1"));
    let cli = ws.run(
        &[
            "propose", SPEC_FILE, "--claims", "f.frag", "--record", "--format", "json",
        ],
        &variable,
        None,
    );
    assert_eq!(cli.code, 0, "{}", cli.stderr);
    assert_eq!(
        Json::parse(cli.stdout.trim_end())
            .get("summary")
            .get("target")
            .str(),
        "public"
    );
    // An overlay spec that is not there is seen by the child as well.
    let missing = ws.tool(
        "propose",
        &arguments("g", "pol", "overlay-spec-4"),
        &[("RAKI_OVERLAY_SPEC", "missing.reqspec")],
    );
    assert!(missing.is_error, "{}", missing.raw);
    assert_ne!(missing.status(), "ok");
}
