//! Process tests for the CLI contract (issues #80 and #143, ADR-0011).
//!
//! There is one contract and no flag that selects another: every command
//! here runs as `raki COMMAND ...`. `--contract` is an unknown flag (exit 2).
//!
//! Same style as the sibling process tests: the compiled `raki` binary
//! (`env!("CARGO_BIN_EXE_raki")`), an RAII temp-dir guard, a hand-written
//! JSON parser, no external crates.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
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

const SCHEMA_V2: &str = "raki.spec-report.v1";

/// Top-level keys of the v2 envelope, in order.
const V2_KEYS: [&str; 6] = [
    "schema",
    "command",
    "status",
    "summary",
    "items",
    "diagnostics",
];

/// The closed `status` set of the eight store commands (ADR-0011 §5, and
/// `busy` and `hash_mismatch` of ADR-0012 §6).
const STORE_STATUSES: [&str; 10] = [
    "ok",
    "not_found",
    "invalid_input",
    "refused",
    "usage_error",
    "malformed_input",
    "missing_input",
    "io_error",
    "busy",
    "hash_mismatch",
];

/// True for a version of ADR-0012 §3: 16 lowercase hex digits.
fn is_version(value: &Json) -> bool {
    matches!(value, Json::Str(s) if s.len() == 16
        && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// The `summary` of a v2 spec report without the version fields ADR-0012 §4
/// adds as its last keys, after checking that they are there: `spec_hash`
/// in every command, and `previous_spec_hash` before it in
/// `drift --from A --to B`. What is left is the command's own `summary`.
fn summary_without_spec_hash(command: &str, summary: &Json) -> Json {
    let Json::Obj(fields) = summary else {
        panic!("`{command}`: summary is not an object: {summary:?}");
    };
    let versions: &[&str] = if command == "drift" {
        &["previous_spec_hash", "spec_hash"]
    } else {
        &["spec_hash"]
    };
    let own = fields
        .len()
        .checked_sub(versions.len())
        .unwrap_or_else(|| panic!("`{command}`: no version in {summary:?}"));
    for (field, version) in fields[own..].iter().zip(versions) {
        assert_eq!(field.0, *version, "`{command}`: last keys of {summary:?}");
        assert!(is_version(&field.1), "`{command}`: {summary:?}");
    }
    Json::Obj(fields[..own].to_vec())
}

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
        let path = std::env::temp_dir().join(format!("raki-v2-{tag}-{pid}-{nanos}-{seq}"));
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

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir for write_file");
    }
    std::fs::write(&path, content).expect("write_file");
}

#[derive(Debug, Clone, PartialEq)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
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

const FILE: &str = "src/lib.rs";
const BY: &str = "dev@example.com";

/// A ported workspace: `upstream/` and `target/` hold the same source file,
/// `raki port` ran, and the first candidate is promoted as `REQ-INV-001`
/// (`proposed`, no lineage). Commands run with `target/` as cwd, so the
/// default store and port directories resolve inside it.
struct Workspace {
    _tmp: TempDirGuard,
    upstream: PathBuf,
    target: PathBuf,
    candidate: String,
}

impl Workspace {
    /// Ported, nothing promoted.
    fn ported(tag: &str) -> Self {
        let tmp = TempDirGuard::new(tag);
        let upstream = tmp.path().join("upstream");
        let target = tmp.path().join("target");
        let body = "//! REQ-AUTH-001 — tokens must be validated before use\n\
                    pub fn validate_token(_t: &str) -> bool { true }\n\
                    pub fn publish_pending_version() {}\n\
                    pub fn other() {}\n";
        write_file(&upstream, FILE, body);
        write_file(&target, FILE, body);
        let mut ws = Workspace {
            _tmp: tmp,
            upstream,
            target,
            candidate: String::new(),
        };
        let r = ws.run(&ws.port_args());
        assert_eq!(r.code, 0, "port failed: {}", r.stderr);
        let listed = ws.run(&["invariant", "list", "--candidates"]);
        assert_eq!(listed.code, 0, "candidates list: {}", listed.stderr);
        ws.candidate = listed
            .stdout
            .lines()
            .next()
            .and_then(|row| row.split_whitespace().next())
            .expect("at least one candidate")
            .to_owned();
        ws
    }

    /// Ported, with `REQ-INV-001` promoted.
    fn promoted(tag: &str) -> Self {
        let ws = Workspace::ported(tag);
        let r = ws.run(&[
            "invariant",
            "promote",
            "--candidate",
            &ws.candidate,
            "--id",
            "REQ-INV-001",
        ]);
        assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
        ws
    }

    /// Promoted, with the span `src/lib.rs:2-2` attached (`implemented`).
    fn attached(tag: &str) -> Self {
        let ws = Workspace::promoted(tag);
        let r = ws.run(&ATTACH);
        assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
        ws
    }

    fn port_args(&self) -> [&str; 5] {
        [
            "port",
            "--upstream",
            self.upstream.to_str().expect("utf8 path"),
            "--target",
            self.target.to_str().expect("utf8 path"),
        ]
    }

    fn run(&self, args: &[&str]) -> Run {
        run_in(&self.target, args)
    }

    fn store(&self) -> BTreeMap<String, Vec<u8>> {
        snapshot(&self.target.join(".hueraki/store"))
    }
}

const ATTACH: [&str; 10] = [
    "lineage",
    "attach",
    "--invariant",
    "REQ-INV-001",
    "--file",
    FILE,
    "--lines",
    "2-2",
    "--by",
    BY,
];

/// Parse the one stdout line of a v2 JSON run and check what holds for every
/// v2 envelope: one line, the six keys in order, the schema, no `exit_code`.
fn v2_envelope(run: &Run, command: &str) -> Json {
    assert!(
        run.stdout.ends_with('\n') && run.stdout.trim_end().lines().count() == 1,
        "`{command}`: stdout must be exactly one line, got {:?}",
        run.stdout
    );
    let json = parse_json(run.stdout.trim_end())
        .unwrap_or_else(|e| panic!("`{command}`: stdout is not JSON ({e}): {}", run.stdout));
    let Json::Obj(fields) = &json else {
        panic!("`{command}`: envelope is not an object");
    };
    let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, V2_KEYS, "`{command}`: top-level keys and their order");
    assert_eq!(json.get("schema").str(), SCHEMA_V2, "`{command}`");
    assert_eq!(json.get("command").str(), command);
    assert!(matches!(json.get("summary"), Json::Obj(_)), "`{command}`");
    json.get("items").arr();
    json.get("diagnostics").messages();
    json
}

/// The keys of a JSON object, in order.
fn keys(value: &Json) -> Vec<&str> {
    match value {
        Json::Obj(fields) => fields.iter().map(|(k, _)| k.as_str()).collect(),
        other => panic!("expected an object, got {other:?}"),
    }
}

fn with_format<'a>(args: &[&'a str], format: &'a str) -> Vec<&'a str> {
    let mut out = args.to_vec();
    out.extend(["--format", format]);
    out
}

// ---------------------------------------------------------------------------
// §1 — one contract; `--contract` is not a flag
// ---------------------------------------------------------------------------

/// `claim_contract_flag_is_refused`: `--contract`, with any value and in any
/// form, is an unknown flag: exit 2, a message on stderr, nothing on stdout.
#[test]
fn claim_contract_flag_is_refused_holds_for_every_form_of_the_flag() {
    let root = repo_root();
    let spec = "docs/examples/checkout.reqspec";
    for args in [
        &["--contract", "v1", "check", spec][..],
        &["--contract", "v2", "check", spec],
        &["--contract", "v2", "check", spec, "--format", "json"],
        &["--contract"],
        &["--contract", "v3", "check", spec],
        &["--contract=v2", "check", spec],
        &["--contract", "v2", "--version"],
        &["--contract", "v2"],
    ] {
        let r = run_in(&root, args);
        assert_eq!(r.code, 2, "`raki {}`: {}", args.join(" "), r.stderr);
        assert!(r.stdout.is_empty(), "`raki {}`: stdout", args.join(" "));
        assert!(
            r.stderr.contains("unknown flag `--contract"),
            "stderr: {}",
            r.stderr
        );
    }

    // After the command it is an unknown flag of the command.
    let after = run_in(&root, &["check", "--coverage", "--contract", "v2"]);
    assert_eq!(after.code, 2, "{}", after.stderr);
    assert!(after.stdout.is_empty(), "{}", after.stdout);
    assert!(after.stderr.contains("unknown flag `--contract`"));

    // `raki help` does not offer it.
    let help = run_in(&root, &["help"]);
    assert_eq!(help.code, 0);
    assert!(!help.stdout.contains("--contract"), "help: {}", help.stdout);
}

/// Without any flag the envelope is `raki.spec-report.v1`, with no
/// top-level `exit_code` key, and a usage error exits 2.
#[test]
fn the_one_contract_needs_no_flag() {
    let root = repo_root();
    let spec = "docs/examples/checkout.reqspec";
    let check = run_in(&root, &["check", spec, "--format", "json"]);
    assert_eq!(check.code, 0, "{}", check.stderr);
    let json = v2_envelope(&check, "check");
    assert_eq!(json.get("status").str(), "ok");
    assert!(!check.stdout.contains("exit_code"), "{}", check.stdout);
    assert_eq!(run_in(&root, &["check", "--coverage", "--bogus"]).code, 2);
    assert_eq!(run_in(&root, &["bogus"]).code, 2);
}

/// The exit-code table of ADR-0011: 0 and 1 for a report, 2 for a gate
/// refusal, 2 usage, 2 malformed input, 2 unreadable or missing input,
/// 2 store IO error.
#[test]
fn exit_codes_match_the_contract_table() {
    let root = repo_root();
    let spec = root.join("docs/examples/checkout.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    // 0 and 1: a report.
    assert_eq!(run_in(&root, &["check", spec]).code, 0);
    assert_eq!(run_in(&root, &["conflicts", spec]).code, 1);
    let ws = Workspace::attached("codes");
    assert_eq!(ws.run(&["check", "--coverage"]).code, 0);
    let ws = Workspace::promoted("codes-open");
    assert_eq!(ws.run(&["check", "--coverage"]).code, 1);

    // 2: a gate refusal. An empty store, with and without the flag.
    let empty = TempDirGuard::new("codes-empty");
    std::fs::create_dir_all(empty.path().join(".hueraki/store")).expect("mkdir store");
    for args in [
        &["check", "--coverage"][..],
        &["check", "--coverage", "--require-nonempty"],
        &["check", "--coverage", "--strict", "--require-nonempty"],
    ] {
        let r = run_in(empty.path(), args);
        assert_eq!(r.code, 2, "`{}`: {}", args.join(" "), r.stderr);
        assert!(r.stdout.is_empty(), "`{}`: {}", args.join(" "), r.stdout);
        assert!(r.stderr.contains("holds no invariants"), "{}", r.stderr);
    }
    // 2: `--all-claims` over a spec without claims, and an unknown `--claim`.
    let ws = Workspace::attached("codes-claims");
    write_file(
        &ws.target,
        "none.reqspec",
        "module none\n\npriority P0 = 0\n",
    );
    let none = ws.run(&[
        "check",
        "--coverage",
        "--spec",
        "none.reqspec",
        "--all-claims",
    ]);
    assert_eq!(none.code, 2, "{}", none.stderr);
    let unknown = ws.run(&[
        "check",
        "--coverage",
        "--spec",
        spec,
        "--claim",
        "claim_nope",
    ]);
    assert_eq!(unknown.code, 2, "{}", unknown.stderr);
    // `--require-nonempty` stays an accepted flag on a store that has
    // invariants.
    assert_eq!(
        ws.run(&["check", "--coverage", "--require-nonempty"]).code,
        0
    );

    // 2: usage.
    assert_eq!(ws.run(&["check", "--coverage", "--bogus"]).code, 2);
    // 2: malformed input (a store that does not parse; a spec that does not
    // parse under `--spec`).
    write_file(&ws.target, "bad/store.txt", "type: invariant\nid: X\n");
    assert_eq!(ws.run(&["check", "--coverage", "--store", "bad"]).code, 2);
    write_file(&ws.target, "bad.reqspec", "this is not a spec\n");
    let bad_spec = ws.run(&[
        "check",
        "--coverage",
        "--spec",
        "bad.reqspec",
        "--all-claims",
    ]);
    assert_eq!(bad_spec.code, 2, "{}", bad_spec.stderr);
    // 2: unreadable or missing input, a `--store` that is a regular file
    // included.
    write_file(&ws.target, "plain-file", "x\n");
    let file_store = ws.run(&["check", "--coverage", "--store", "plain-file"]);
    assert_eq!(file_store.code, 2, "{}", file_store.stderr);
    assert!(file_store.stdout.is_empty(), "{}", file_store.stdout);
    assert_eq!(ws.run(&["check", "--coverage", "--store", "nope"]).code, 2);
    assert_eq!(ws.run(&["check", "no-such.reqspec"]).code, 2);
    // 2: a store IO error.
    let io = ws.run(&[
        "invariant",
        "promote",
        "--candidate",
        &ws.candidate,
        "--id",
        "REQ-INV-009",
        "--store",
        "plain-file/store",
    ]);
    assert_eq!(io.code, 2, "{}", io.stderr);
}

// ---------------------------------------------------------------------------
// §2 — usage errors exit 2
// ---------------------------------------------------------------------------

/// `claim_contract_usage_error_is_a_raki_error`: an argument error decided before
/// a file or the store is read exits 2, with a message on stderr and
/// nothing on stdout.
#[test]
fn claim_contract_usage_error_is_a_raki_error_holds_for_the_listed_argument_lists() {
    let tmp = TempDirGuard::new("usage");
    let lists: [&[&str]; 28] = [
        &["bogus"],
        &["check", "--coverage", "--bogus"],
        &["check", "--format=json", "SPEC"],
        &["lineage", "--invariant", "X", "--bogus"],
        &["lineage", "attach", "--bogus"],
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "X",
            "--file",
            "F",
            "--lines",
            "1-2",
            "--symbol",
        ],
        &["port", "--bogus"],
        &["invariant", "promote", "--bogus"],
        &["candidates", "bogus"],
        &["invariant", "list", "--candidates", "--bogus"],
        &["invariant", "list", "--bogus"],
        &["invariant", "bogus"],
        &["invariant", "add", "--bogus"],
        &["drift", "--bogus"],
        &["ingest", "--bogus"],
        &["backlog", "--bogus"],
        &["drift", "--from", "a.json"],
        &["inbox", "dump"],
        // Beyond the list of the contract: one of each kind of argument error.
        &["lineage", "--format=json", "--invariant", "X"],
        &["lineage", "--invariant", "X", "--file", "F"],
        &["lineage", "attach", "--remove", "--invariant", "X"],
        &[
            "lineage",
            "attach",
            "--invariant",
            "X",
            "--file",
            "F",
            "--lines",
            "9-1",
            "--by",
            BY,
        ],
        &["invariant", "list", "--status", "nope"],
        &["invariant", "defer", "--bogus"],
        &["invariant", "remove"],
        &["invariant", "rename", "--from", "A"],
        &[
            "drift", "--from", "a.json", "--to", "b.json", "--gate", "--bogus",
        ],
        &["supersede", "--bogus"],
    ];
    for args in lists {
        let shown = args.join(" ");
        let v2 = run_in(tmp.path(), args);
        assert_eq!(v2.code, 2, "`raki {shown}`: {}", v2.stderr);
        assert!(v2.stdout.is_empty(), "`{shown}`: stdout: {}", v2.stdout);
        assert!(!v2.stderr.trim().is_empty(), "`{shown}`: stderr is empty");
    }
    assert!(
        snapshot(tmp.path()).is_empty(),
        "a usage error wrote a file"
    );
}

/// `claim_contract_usage_error_is_a_raki_error`: a flag that is the last argument,
/// without its value, is a usage error and never reads as a flag that was
/// not given: a trailing `--store` or `--from` must not fall back to the
/// default directory.
#[test]
fn claim_contract_usage_error_is_a_raki_error_holds_for_a_flag_without_its_value() {
    let tmp = TempDirGuard::new("valueless");
    // Every flag that takes one value, in every command that reads it with
    // `flag_value`, as the last argument. The arguments before it are valid,
    // so the missing value is the only thing wrong with the list.
    let lists: [&[&str]; 39] = [
        &["invariant", "list", "--store"],
        &["invariant", "list", "--candidates", "--from"],
        &["lineage", "--invariant", "REQ-INV-001", "--store"],
        &["lineage", "--invariant"],
        &["lineage", "--file"],
        &["port", "--upstream"],
        &["port", "--upstream", "U", "--target"],
        &["invariant", "promote", "--candidate"],
        &[
            "invariant",
            "promote",
            "--candidate",
            "INV-CAND-001",
            "--from",
        ],
        &[
            "invariant",
            "promote",
            "--candidate",
            "INV-CAND-001",
            "--store",
        ],
        &[
            "invariant",
            "promote",
            "--candidate",
            "INV-CAND-001",
            "--id",
        ],
        &[
            "invariant",
            "promote",
            "--candidate",
            "INV-CAND-001",
            "--claim",
        ],
        &[
            "invariant",
            "promote",
            "--candidate",
            "INV-CAND-001",
            "--spec",
        ],
        &["invariant", "remove", "--id"],
        &["invariant", "remove", "--id", "REQ-INV-001", "--store"],
        &["invariant", "rename", "--from"],
        &["invariant", "rename", "--from", "A", "--to"],
        &["invariant", "rename", "--from", "A", "--to", "B", "--store"],
        &["lineage", "attach", "--invariant"],
        &["lineage", "attach", "--invariant", "X", "--file"],
        &["lineage", "attach", "--invariant", "X", "--lines"],
        &["lineage", "attach", "--invariant", "X", "--symbol"],
        &["lineage", "attach", "--invariant", "X", "--by"],
        &["lineage", "attach", "--invariant", "X", "--claim"],
        &["lineage", "attach", "--invariant", "X", "--spec"],
        &["lineage", "attach", "--invariant", "X", "--store"],
        &["lineage", "attach", "--invariant", "X", "--evidence"],
        &["lineage", "attach", "--invariant", "X", "--date"],
        &["lineage", "attach", "--remove", "--invariant"],
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "X",
            "--file",
        ],
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "X",
            "--store",
        ],
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "X",
            "--lines",
        ],
        &["drift", "--upstream"],
        &["drift", "--upstream", "U", "--target"],
        &["drift", "--upstream", "U", "--target", "T", "--store"],
        &["ingest", "--root"],
        &["check", "--coverage", "--store"],
        &["check", "--coverage", "--spec"],
        &["check", "--coverage", "--claim"],
    ];
    for args in lists {
        let shown = args.join(" ");
        let flag = args[args.len() - 1];
        let v2 = run_in(tmp.path(), args);
        assert_eq!(v2.code, 2, "`raki {shown}`: {}", v2.stderr);
        assert!(v2.stdout.is_empty(), "`{shown}`: stdout: {}", v2.stdout);
        // The message is the one of the missing value, not that of a later
        // check (a required flag that reads as absent also exits 2 and also
        // names the flag). `raki check --coverage` words it per flag.
        let wanted = if args[0] == "check" {
            format!("{flag} requires a ")
        } else {
            format!("{flag} requires a value")
        };
        assert!(
            v2.stderr.contains(&wanted),
            "`{shown}`: stderr does not say `{wanted}`: {}",
            v2.stderr
        );
    }
    // In JSON mode the usage error is the one envelope line.
    let json = run_in(
        tmp.path(),
        &["invariant", "list", "--format", "json", "--store"],
    );
    assert_eq!(json.code, 2, "{}", json.stderr);
    let envelope = v2_envelope(&json, "invariants-list");
    assert_eq!(envelope.get("status").str(), "usage_error");
    assert!(
        envelope
            .get("diagnostics")
            .messages()
            .join("\n")
            .contains("--store"),
        "diagnostics do not name --store"
    );
    assert!(
        snapshot(tmp.path()).is_empty(),
        "a usage error wrote a file"
    );
}

/// Exit 2 is a refusal: the command understood its arguments and declined.
#[test]
fn refusals_exit_2() {
    let tmp = TempDirGuard::new("refusal");
    // An empty store that is there: a store directory that is missing is
    // exit 2 instead (ADR-0013 §1).
    std::fs::create_dir_all(tmp.path().join(".hueraki/store")).expect("mkdir store");
    let spec = repo_root().join("docs/examples/checkout.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    let missing = tmp.path().join("no-such-upstream");
    let missing = missing.to_str().expect("utf8 path");
    let lists: [&[&str]; 4] = [
        &["check", "--coverage"],
        &["check", "--coverage", "--require-nonempty"],
        &[
            "check",
            "--coverage",
            "--spec",
            spec,
            "--claim",
            "claim_nope",
        ],
        &["port", "--upstream", missing, "--target", "."],
    ];
    for args in lists {
        let r = run_in(tmp.path(), args);
        assert_eq!(r.code, 2, "`raki {}`: {}", args.join(" "), r.stderr);
    }
}

/// A spec command that was given a valid `--format json` reports its usage
/// error as the envelope; the exit code is 64.
#[test]
fn spec_command_usage_error_is_an_envelope() {
    let root = repo_root();
    for (command, args) in [
        ("check", &["check", "--format", "json"][..]),
        (
            "lineage",
            &[
                "lineage",
                "docs/examples/checkout.reqspec",
                "--format",
                "json",
            ],
        ),
        ("rank", &["rank", "--format", "json"]),
        ("show", &["show", "--format", "json"]),
    ] {
        let v2 = run_in(&root, args);
        assert_eq!(v2.code, 2, "{command}: {}", v2.stderr);
        let json = v2_envelope(&v2, command);
        assert_eq!(json.get("status").str(), "usage_error");
        assert_eq!(json.get("diagnostics").messages().len(), 1);
        assert!(!v2.stdout.contains("exit_code"), "{}", v2.stdout);
    }
}

// ---------------------------------------------------------------------------
// §2 — a single-value flag given twice (N-14)
// ---------------------------------------------------------------------------

#[test]
fn repeated_store_and_format_of_check_closure_are_usage_errors() {
    let tmp = TempDirGuard::new("repeat-closure");
    let lists: [(&[&str], &str); 2] = [
        (
            &["check", "--coverage", "--store", "A", "--store", "B"],
            "--store",
        ),
        (
            &[
                "check",
                "--coverage",
                "--format",
                "json",
                "--format",
                "table",
            ],
            "--format",
        ),
    ];
    for (args, flag) in lists {
        let shown = args.join(" ");
        let v2 = run_in(tmp.path(), args);
        assert_eq!(v2.code, 2, "`{shown}`: {}", v2.stderr);
        assert!(v2.stdout.is_empty(), "`{shown}`: stdout {}", v2.stdout);
        assert!(
            v2.stderr.contains(&format!("{flag} given more than once")),
            "`{shown}`: stderr {}",
            v2.stderr
        );
    }
    assert!(snapshot(tmp.path()).is_empty());
}

#[test]
fn repeated_single_value_flags_are_usage_errors_and_write_nothing() {
    let ws = Workspace::promoted("repeat");
    let before = ws.store();
    let cand = ws.candidate.as_str();
    let lists: [(&[&str], &str); 16] = [
        (
            &["check", "--coverage", "--upstream", ".", "--upstream", "."],
            "--upstream",
        ),
        (
            &["lineage", "--invariant", "REQ-INV-001", "--invariant", "X"],
            "--invariant",
        ),
        (
            &["lineage", "--file", FILE, "--store", "a", "--store", "b"],
            "--store",
        ),
        (
            &[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-001",
                "--file",
                FILE,
                "--lines",
                "2-2",
                "--by",
                BY,
                "--by",
                "other@example.com",
            ],
            "--by",
        ),
        (
            &[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-001",
                "--file",
                FILE,
                "--lines",
                "2-2",
                "--lines",
                "3-3",
            ],
            "--lines",
        ),
        (
            &[
                "port",
                "--upstream",
                "a",
                "--upstream",
                "b",
                "--target",
                ".",
            ],
            "--upstream",
        ),
        (
            &[
                "invariant",
                "promote",
                "--candidate",
                cand,
                "--id",
                "REQ-INV-002",
                "--id",
                "REQ-INV-003",
            ],
            "--id",
        ),
        (
            &[
                "invariant",
                "list",
                "--candidates",
                "--from",
                ".hueraki/port",
                "--from",
                "x",
            ],
            "--from",
        ),
        (
            &[
                "invariant",
                "list",
                "--status",
                "proposed",
                "--status",
                "invalid",
            ],
            "--status",
        ),
        (
            &[
                "invariant",
                "add",
                "--id",
                "A",
                "--id",
                "B",
                "--claim",
                "c",
                "--title",
                "t",
            ],
            "--id",
        ),
        (
            &[
                "invariant",
                "defer",
                "--id",
                "REQ-INV-001",
                "--trigger",
                "a",
                "--trigger",
                "b",
                "--by",
                BY,
            ],
            "--trigger",
        ),
        (
            &[
                "invariant",
                "remove",
                "--id",
                "REQ-INV-001",
                "--id",
                "REQ-INV-001",
            ],
            "--id",
        ),
        (
            &[
                "invariant",
                "rename",
                "--from",
                "REQ-INV-001",
                "--to",
                "A",
                "--to",
                "B",
            ],
            "--to",
        ),
        (
            &["drift", "--upstream", ".", "--target", ".", "--target", "."],
            "--target",
        ),
        (
            &["invariant", "list", "--format", "json", "--format", "json"],
            "--format",
        ),
        (
            &[
                "check",
                "docs/x.reqspec",
                "--format",
                "json",
                "--format",
                "text",
            ],
            "--format",
        ),
    ];
    for (args, flag) in lists {
        let shown = args.join(" ");
        let v2 = ws.run(args);
        assert_eq!(v2.code, 2, "`{shown}`: {}", v2.stderr);
        assert!(v2.stdout.is_empty(), "`{shown}`: stdout {}", v2.stdout);
        assert!(
            v2.stderr.contains(&format!("{flag} given more than once")),
            "`{shown}`: stderr {}",
            v2.stderr
        );
        assert_eq!(ws.store(), before, "`{shown}` wrote the store");
    }
}

#[test]
fn claim_and_callers_of_check_closure_stay_repeatable() {
    let ws = Workspace::promoted("repeatable");
    let spec = repo_root().join("docs/examples/checkout.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    let args = [
        "check",
        "--coverage",
        "--spec",
        spec,
        "--claim",
        "claim_checkout_red_center_cta",
        "--claim",
        "claim_brand_primary_cta_color",
        "--callers",
        "src",
        "--callers",
        "src",
    ];
    let v2 = ws.run(&args);
    assert_eq!(
        v2.code, 1,
        "two named claims without coverage: {}",
        v2.stderr
    );
    assert!(!v2.stderr.contains("more than once"), "{}", v2.stderr);
}

// ---------------------------------------------------------------------------
// §4 — a store that cannot be used
// ---------------------------------------------------------------------------

/// `claim_contract_store_error_is_operational`: a store
/// the command could not use never ends in the presence band (0 or 1). An
/// explicit `--store` that is not a directory is 2, a store that cannot be
/// written is 2, a store that does not parse is 65.
#[test]
fn claim_contract_store_error_is_operational_holds_for_missing_unwritable_and_malformed_stores() {
    // --- explicit store that is not there: 2 -----------------------------
    let ws = Workspace::attached("store-missing");
    let spec = repo_root().join("docs/examples/checkout.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    let missing = ws.target.join("no-such-dir");
    let missing = missing.to_str().expect("utf8 path");
    let reads: [&[&str]; 8] = [
        &["check", "--coverage", "--store", missing],
        &["invariant", "list", "--store", missing],
        &["lineage", "--invariant", "REQ-INV-001", "--store", missing],
        &["lineage", "--file", FILE, "--store", missing],
        &["invariant", "list", "--candidates", "--from", missing],
        &[
            "lineage",
            spec,
            "claim:claim_checkout_red_center_cta",
            "--store",
            missing,
        ],
        &[
            "lineage",
            spec,
            "owner:alice@example.com",
            "--store",
            missing,
        ],
        &[
            "lineage",
            spec,
            "source_artifact:artifact_brandbook",
            "--store",
            missing,
        ],
    ];
    for args in reads {
        let shown = args.join(" ");
        let v2 = ws.run(args);
        assert_eq!(v2.code, 2, "`{shown}`: {}", v2.stderr);
        assert!(v2.stdout.is_empty(), "`{shown}`: stdout {}", v2.stdout);
        assert!(
            v2.stderr.contains(missing),
            "`{shown}`: stderr {}",
            v2.stderr
        );
        assert!(!Path::new(missing).exists(), "`{shown}` created the store");
    }
    // The same commands with a store that exists succeed.
    for args in [
        &["check", "--coverage", "--store", ".hueraki/store"][..],
        &["invariant", "list", "--store", ".hueraki/store"],
        &[
            "lineage",
            "--invariant",
            "REQ-INV-001",
            "--store",
            ".hueraki/store",
        ],
        &[
            "invariant",
            "list",
            "--candidates",
            "--from",
            ".hueraki/port",
        ],
        &[
            "lineage",
            spec,
            "owner:alice@example.com",
            "--store",
            ".hueraki/store",
        ],
    ] {
        let r = ws.run(args);
        assert_eq!(r.code, 0, "`{}`: {}", args.join(" "), r.stderr);
    }
    // Without the flag a missing default store still reads as empty, except
    // for the closure gate (ADR-0013 §1): there it is 2 like an explicit one.
    let empty = TempDirGuard::new("store-default");
    let gate = run_in(empty.path(), &["check", "--coverage"]);
    assert_eq!(gate.code, 2, "{}", gate.stderr);
    assert!(gate.stdout.is_empty(), "stdout {}", gate.stdout);
    assert!(gate.stderr.contains(".hueraki/store"), "{}", gate.stderr);
    for args in [
        &["invariant", "list"][..],
        &["lineage", "--invariant", "REQ-INV-001"],
        &["invariant", "list", "--candidates"],
    ] {
        let r = run_in(empty.path(), args);
        assert_eq!(r.code, 0, "`{}`: {}", args.join(" "), r.stderr);
    }
    // And a command that writes the store may still create it.
    let created = empty.path().join("new-store");
    let r = run_in(
        empty.path(),
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_checkout_red_center_cta",
            "--title",
            "t",
            "--spec",
            spec,
            "--store",
            created.to_str().expect("utf8 path"),
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(created.join("store.txt").is_file());

    // --- store below a regular file: IO error, 2 -------------------------
    let ws = Workspace::ported("store-io");
    write_file(&ws.target, "blocker", "a regular file\n");
    let promote = [
        "invariant",
        "promote",
        "--candidate",
        &ws.candidate,
        "--store",
        "blocker/store",
    ];
    {
        let before = snapshot(&ws.target);
        let r = ws.run(&promote);
        assert_eq!(r.code, 2, "promote: {}", r.stderr);
        assert!(r.stdout.is_empty(), "promote: {}", r.stdout);
        assert!(
            r.stderr.contains("failed to save store at blocker/store"),
            "{}",
            r.stderr
        );
        assert_eq!(snapshot(&ws.target), before, "promote wrote a file");
        assert_eq!(
            std::fs::read(ws.target.join("blocker")).expect("blocker"),
            b"a regular file\n"
        );
    }

    // --- store that does not parse: 2 ------------------------------------
    let ws = Workspace::promoted("store-malformed");
    write_file(
        &ws.target,
        "bad/store.txt",
        "type: invariant\nid: REQ-INV-001\n",
    );
    let cand = ws.candidate.as_str();
    let users: [&[&str]; 10] = [
        &["invariant", "list", "--store", "bad"],
        &["lineage", "--invariant", "REQ-INV-001", "--store", "bad"],
        &["lineage", "--file", FILE, "--store", "bad"],
        &[
            "invariant",
            "promote",
            "--candidate",
            cand,
            "--store",
            "bad",
        ],
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-009",
            "--claim",
            "claim_checkout_red_center_cta",
            "--title",
            "t",
            "--spec",
            spec,
            "--store",
            "bad",
        ],
        &[
            "invariant",
            "defer",
            "--id",
            "REQ-INV-001",
            "--trigger",
            "t",
            "--by",
            BY,
            "--store",
            "bad",
        ],
        &[
            "invariant",
            "remove",
            "--id",
            "REQ-INV-001",
            "--store",
            "bad",
        ],
        &[
            "invariant",
            "rename",
            "--from",
            "REQ-INV-001",
            "--to",
            "REQ-INV-002",
            "--store",
            "bad",
        ],
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            FILE,
            "--lines",
            "2-2",
            "--by",
            BY,
            "--store",
            "bad",
        ],
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "REQ-INV-001",
            "--file",
            FILE,
            "--lines",
            "2-2",
            "--store",
            "bad",
        ],
    ];
    let before = snapshot(&ws.target);
    for args in users {
        let shown = args.join(" ");
        let v2 = ws.run(args);
        assert_eq!(v2.code, 2, "`{shown}`: {}", v2.stderr);
        assert!(v2.stdout.is_empty(), "`{shown}`: stdout {}", v2.stdout);
        assert!(!v2.stderr.trim().is_empty(), "`{shown}`: no message");
    }
    assert_eq!(
        snapshot(&ws.target),
        before,
        "a malformed store was written"
    );

    // `port` keeps the store of its target: malformed is 65.
    let ws = Workspace::ported("store-port");
    write_file(
        &ws.target,
        ".hueraki/store/store.txt",
        "type: invariant\nid: X\n",
    );
    assert_eq!(ws.run(&ws.port_args()).code, 2);
}

// ---------------------------------------------------------------------------
// §2 — `--by` is an email address
// ---------------------------------------------------------------------------

#[test]
fn by_must_be_an_email_address_in_attach_and_defer() {
    for not_email in ["someone", "a@b", "a@.b.c", "two@@x.y", "@x.y"] {
        let attach = [
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            FILE,
            "--lines",
            "2-2",
            "--by",
            not_email,
        ];
        let defer = [
            "invariant",
            "defer",
            "--id",
            "REQ-INV-001",
            "--trigger",
            "issue #1",
            "--by",
            not_email,
        ];
        for args in [&attach[..], &defer[..]] {
            let shown = args.join(" ");
            let ws = Workspace::promoted("by");
            let before = snapshot(&ws.target.join(".hueraki"));
            let v2 = ws.run(args);
            assert_eq!(v2.code, 2, "`{shown}`: {}", v2.stderr);
            assert!(v2.stdout.is_empty(), "`{shown}`: stdout {}", v2.stdout);
            assert!(
                v2.stderr.contains("--by must be an email address"),
                "`{shown}`: stderr {}",
                v2.stderr
            );
            assert_eq!(
                snapshot(&ws.target.join(".hueraki")),
                before,
                "`{shown}` wrote a file"
            );
        }
    }
    // An email address is accepted.
    let ws = Workspace::promoted("by-ok");
    assert_eq!(ws.run(&ATTACH).code, 0);
}

// ---------------------------------------------------------------------------
// §3 — the envelope of the eight spec commands
// ---------------------------------------------------------------------------

/// Every string value under the keys `keys_named`, anywhere inside `value`.
fn values_of<'a>(value: &'a Json, keys_named: &[&str], out: &mut Vec<&'a str>) {
    match value {
        Json::Obj(fields) => {
            for (k, v) in fields {
                match v {
                    Json::Str(s) if keys_named.contains(&k.as_str()) => out.push(s),
                    other => values_of(other, keys_named, out),
                }
            }
        }
        Json::Arr(items) => {
            for item in items {
                values_of(item, keys_named, out);
            }
        }
        _ => {}
    }
}

/// `claim_contract_report_names_are_stable`: each of the eight spec commands
/// prints the `raki.spec-report.v1` envelope (six keys, no `exit_code`),
/// with snake_case names and never a Rust `{:?}` name.
#[test]
fn claim_contract_report_names_are_stable_holds_for_the_ten_spec_commands() {
    let root = repo_root();
    let spec = "docs/examples/checkout.reqspec";
    let next = "docs/examples/checkout-next.reqspec";
    let fragment = TempDirGuard::new("fragment");
    write_file(
        fragment.path(),
        "f.reqspec",
        "policy cta_label\n  owner alice\n  priority P1\n  source product_note\n{\n  \
         forall b : checkout.Button\n  must b.label == \"Pay\"\n}\n",
    );
    let fragment_path = fragment.path().join("f.reqspec");
    let fragment_path = fragment_path.to_str().expect("utf8 path");
    // (command, arguments, status, exit code)
    let cases: [(&str, Vec<&str>, &str, i32); 9] = [
        ("check", vec!["check", spec], "ok", 0),
        ("conflicts", vec!["conflicts", spec], "conflicts", 1),
        (
            "propose",
            vec!["propose", spec, "--claims", fragment_path],
            "ok",
            0,
        ),
        ("inbox", vec!["inbox", spec, "alice@example.com"], "ok", 0),
        (
            "lineage",
            vec!["lineage", spec, "claim:claim_checkout_red_center_cta"],
            "ok",
            0,
        ),
        (
            "lineage",
            vec!["lineage", spec, "claim:claim_nope"],
            "not_found",
            1,
        ),
        (
            "drift",
            vec!["drift", "--from", spec, "--to", next],
            "drift",
            1,
        ),
        ("rank", vec!["rank", spec], "ok", 0),
        ("show", vec!["show", spec], "ok", 0),
    ];
    // The Debug names of the four enums whose values the envelope carries.
    let debug_names = [
        "SourceArtifact",
        "SourceSegment",
        "Claim",
        "Assertion",
        "Owner",
        "Conflict",
        "Oracle",
        "Contains",
        "Provenance",
        "Owns",
        "DerivesFrom",
        "DependsOn",
        "ConflictsWith",
        "RequiresDecision",
        "SourceContentChanged",
        "ClaimAssertionsChanged",
        "ClaimRemoved",
        "ClaimAdded",
        "OracleCoverageLost",
    ];
    let is_snake = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };

    let mut named_values = 0;
    for (command, args, status, code) in &cases {
        let args = with_format(args, "json");
        let run = run_in(&root, &args);
        let shown = args.join(" ");
        assert_eq!(run.code, *code, "`{shown}`: {}", run.stderr);
        let json = v2_envelope(&run, command);
        assert_eq!(json.get("status").str(), *status, "`{shown}`");
        assert!(!has_key(&json, "exit_code"), "`{shown}`: {}", run.stdout);
        for debug_name in debug_names {
            assert!(
                !run.stdout.contains(&format!("\"{debug_name}\"")),
                "`{shown}`: prints the Debug name `{debug_name}`"
            );
        }
        // `kind` (node, event, impact, conflict) and `relation` are
        // snake_case names.
        // (`rank` and `show` print the kebab-case claim kinds of the ReqSpec grammar.)
        let mut names = Vec::new();
        if matches!(*command, "lineage" | "drift") {
            values_of(&json, &["kind", "relation"], &mut names);
        }
        for name in &names {
            assert!(is_snake(name), "`{shown}`: `{name}` is not snake_case");
        }
        named_values += names.len();
        // ADR-0012 §4: the summary ends with the spec version, except for an
        // error status, whose summary stays empty.
        let error_status = matches!(
            *status,
            "not_found" | "parse_error" | "missing_input" | "malformed_input" | "usage_error"
        );
        if error_status {
            assert!(keys(json.get("summary")).is_empty(), "`{shown}`");
        } else {
            summary_without_spec_hash(command, json.get("summary"));
        }
    }
    assert!(named_values >= 5, "{named_values} named values checked");

    // The documented names, spelled out.
    let lineage = run_in(
        &root,
        &[
            "lineage",
            spec,
            "claim:claim_checkout_red_center_cta",
            "--format",
            "json",
        ],
    );
    let json = v2_envelope(&lineage, "lineage");
    assert_eq!(json.get("summary").get("node").get("kind").str(), "claim");
    let relations: Vec<&str> = json
        .get("items")
        .arr()
        .iter()
        .map(|item| item.get("relation").str())
        .collect();
    for relation in ["owns", "provenance", "conflicts_with"] {
        assert!(relations.contains(&relation), "{relations:?}");
    }
    let drift = run_in(
        &root,
        &["drift", "--from", spec, "--to", next, "--format", "json"],
    );
    let json = v2_envelope(&drift, "drift");
    assert_eq!(json.get("status").str(), "drift");
    let kinds: Vec<&str> = json
        .get("items")
        .arr()
        .iter()
        .map(|item| item.get("kind").str())
        .collect();
    assert!(kinds.contains(&"claim_assertions_changed"), "{kinds:?}");
    let impact_kinds: Vec<&str> = json
        .get("items")
        .arr()
        .iter()
        .flat_map(|item| item.get("impacts").arr())
        .map(|impact| impact.get("kind").str())
        .collect();
    assert!(impact_kinds.contains(&"claim"), "{impact_kinds:?}");
    assert!(impact_kinds.contains(&"assertion"), "{impact_kinds:?}");

    // Text output is not the envelope and has no `sides`.
    let text_args = ["lineage", spec, "claim:claim_checkout_red_center_cta"];
    let text = run_in(&root, &text_args);
    assert_eq!(text.code, 0, "{}", text.stderr);
    assert!(!text.stdout.contains("spec-report"), "{}", text.stdout);
}

// ---------------------------------------------------------------------------
// §3 — `sides`: a claim next to its owner (issue #120)
// ---------------------------------------------------------------------------

/// A spec with one claim, owned by zoe. Claim ids and owner emails sort in
/// opposite orders once [`SIDES_FRAGMENT`] is appended: `claim_cta_alpha` <
/// `claim_cta_beta`, but `adam@example.com` < `zoe@example.com`.
const SIDES_BASE: &str = "module shop\n\n\
person zoe {\n  email = \"zoe@example.com\"\n  display_name = \"Zoe Brand\"\n  team = \"brand\"\n}\n\n\
person adam {\n  email = \"adam@example.com\"\n  display_name = \"Adam Product\"\n  team = \"product\"\n}\n\n\
priority P1 = 1\n\n\
source note = markdown(\"docs/shop.md\") lines 1..2\n\n\
requirement cta_alpha\n  owner zoe\n  priority P1\n  source note\n{\n  \
subject shop.primary_cta\n  must design_ui.color == design_ui.Color.green_600\n}\n";

/// A claim of adam with the priority of `cta_alpha` that contradicts it: a
/// tie, so the precedence rules escalate it.
const SIDES_FRAGMENT: &str =
    "\nrequirement cta_beta\n  owner adam\n  priority P1\n  source note\n{\n  \
subject shop.primary_cta\n  must design_ui.color == design_ui.Color.red_600\n}\n";

/// The `(claim, owner)` pairs of an item's `sides`, in the printed order.
/// Panics unless every element is an object with exactly the keys `claim`
/// and `owner`, in that order.
fn sides_of(item: &Json) -> Vec<(&str, &str)> {
    item.get("sides")
        .arr()
        .iter()
        .map(|side| {
            assert_eq!(keys(side), ["claim", "owner"], "{side:?}");
            (side.get("claim").str(), side.get("owner").str())
        })
        .collect()
}

/// True if `key` is a key of `value` or of anything inside it.
fn has_key(value: &Json, key: &str) -> bool {
    match value {
        Json::Obj(fields) => fields.iter().any(|(k, v)| k == key || has_key(v, key)),
        Json::Arr(items) => items.iter().any(|item| has_key(item, key)),
        _ => false,
    }
}

/// Run `args --format json` and return the envelope after the checks that
/// hold for every command with `sides`: no item has an `owners` or `claims`
/// key, and text output has no `sides`.
fn sides_run(cwd: &Path, command: &str, args: &[&str]) -> Json {
    let shown = args.join(" ");
    let run = run_in(cwd, &with_format(args, "json"));
    let json = v2_envelope(&run, command);
    assert!(
        !has_key(json.get("items"), "owners"),
        "`{shown}`: an item has an `owners` key: {}",
        run.stdout
    );
    let text = run_in(cwd, args);
    assert_eq!(text.code, run.code, "`{shown}`: text and JSON exit codes");
    assert!(!text.stdout.contains("sides"), "`{shown}`: {}", text.stdout);
    json
}

/// `claim_contract_conflict_sides_pair_claim_with_owner`: every item that
/// relates claims to owners carries them as `sides`, an array of
/// `{claim, owner}` objects sorted by claim id, and no item has an `owners`
/// key. Both specs used here are ones in which sorting the claims by id and
/// the owners by email gives opposite orders, which two separate arrays
/// would mis-pair.
#[test]
fn claim_contract_conflict_sides_pair_claim_with_owner_holds_for_the_six_commands() {
    let root = repo_root();
    let checkout = "docs/examples/checkout.reqspec";
    let next = "docs/examples/checkout-next.reqspec";
    let checkout_sides = [
        ("claim_brand_primary_cta_color", "bruna@example.com"),
        ("claim_checkout_red_center_cta", "alice@example.com"),
    ];
    let checkout_bytes = r#""sides":[{"claim":"claim_brand_primary_cta_color","owner":"bruna@example.com"},{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}]"#;

    let dir = TempDirGuard::new("sides");
    write_file(dir.path(), "base.reqspec", SIDES_BASE);
    write_file(dir.path(), "frag.reqspec", SIDES_FRAGMENT);
    write_file(
        dir.path(),
        "tie.reqspec",
        &format!("{SIDES_BASE}{SIDES_FRAGMENT}"),
    );
    let tie_sides = [
        ("claim_cta_alpha", "zoe@example.com"),
        ("claim_cta_beta", "adam@example.com"),
    ];

    // conflicts: `sides` in place of `claims` and `owners`.
    for (cwd, spec, expected) in [
        (root.as_path(), checkout, checkout_sides),
        (dir.path(), "tie.reqspec", tie_sides),
    ] {
        let j2 = sides_run(cwd, "conflicts", &["conflicts", spec]);
        let items2 = j2.get("items").arr();
        assert_eq!(items2.len(), 1, "conflicts {spec}");
        assert_eq!(
            keys(&items2[0]),
            ["id", "kind", "sides", "assertions", "explanation"],
            "conflicts {spec}"
        );
        assert_eq!(sides_of(&items2[0]), expected, "conflicts {spec}");
    }
    let conflicts = run_in(&root, &["conflicts", checkout, "--format", "json"]);
    assert!(
        conflicts.stdout.contains(checkout_bytes),
        "{}",
        conflicts.stdout
    );
    assert!(
        !conflicts.stdout.contains(r#""claims":["#),
        "{}",
        conflicts.stdout
    );

    // propose: the fragment claim is a side too, for both outcomes.
    write_file(
        dir.path(),
        "blue.reqspec",
        "requirement checkout_blue_cta\n  owner alice\n  priority P2\n  source product_note\n{\n  \
         subject checkout.primary_cta\n  must design_ui.color == design_ui.Color.blue_500\n}\n",
    );
    let blue = dir.path().join("blue.reqspec");
    let blue = blue.to_str().expect("utf8 path");
    let j2 = sides_run(&root, "propose", &["propose", checkout, "--claims", blue]);
    let items2 = j2.get("items").arr();
    assert_eq!(items2.len(), 2);
    let mut seen = Vec::new();
    for item2 in items2 {
        assert_eq!(item2.get("outcome").str(), "resolved");
        assert_eq!(*keys(item2).last().expect("keys"), "sides");
        let sides = sides_of(item2);
        assert_eq!(sides.len(), 2);
        assert!(sides.contains(&("claim_checkout_blue_cta", "alice@example.com")));
        assert!(
            sides.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "{sides:?}"
        );
        seen.extend(sides);
    }
    assert!(seen.contains(&checkout_sides[0]), "{seen:?}");
    assert!(seen.contains(&checkout_sides[1]), "{seen:?}");
    let j2 = sides_run(
        dir.path(),
        "propose",
        &["propose", "base.reqspec", "--claims", "frag.reqspec"],
    );
    let item2 = &j2.get("items").arr()[0];
    assert_eq!(item2.get("outcome").str(), "escalate");
    assert_eq!(item2.get("winner"), &Json::Null);
    assert_eq!(item2.get("basis"), &Json::Null);
    assert_eq!(sides_of(item2), tie_sides);

    // inbox: the conflict items say which claim of which owner.
    for (cwd, spec, email, expected) in [
        (
            root.as_path(),
            checkout,
            "alice@example.com",
            checkout_sides,
        ),
        (
            root.as_path(),
            checkout,
            "bruna@example.com",
            checkout_sides,
        ),
        (dir.path(), "tie.reqspec", "adam@example.com", tie_sides),
    ] {
        let j2 = sides_run(cwd, "inbox", &["inbox", spec, email]);
        assert_eq!(
            keys(&summary_without_spec_hash("inbox", j2.get("summary")))[..3],
            ["owner", "claims", "conflicts"],
            "{spec} {email}"
        );
        let mut conflicts = 0;
        for item2 in j2.get("items").arr() {
            if item2.get("type").str() == "conflict" {
                conflicts += 1;
                assert_eq!(
                    keys(item2),
                    ["type", "id", "kind", "sides", "assertions"],
                    "{spec} {email}"
                );
                assert_eq!(sides_of(item2), expected, "{spec} {email}");
                assert!(sides_of(item2).iter().any(|(_, owner)| *owner == email));
            } else {
                assert_eq!(
                    keys(item2),
                    ["type", "id", "priority", "title"],
                    "{spec} {email}: claim item"
                );
            }
        }
        assert_eq!(conflicts, 1, "{spec} {email}");
    }

    // drift --from A --to B: `sides`. A removed claim has its
    // owner from the previous snapshot.
    for (cwd, previous, current, expected) in [
        (
            root.as_path(),
            checkout,
            next,
            ("claim_checkout_red_center_cta", "alice@example.com"),
        ),
        (
            dir.path(),
            "tie.reqspec",
            "base.reqspec",
            ("claim_cta_beta", "adam@example.com"),
        ),
        (
            dir.path(),
            "base.reqspec",
            "tie.reqspec",
            ("claim_cta_beta", "adam@example.com"),
        ),
    ] {
        let j2 = sides_run(
            cwd,
            "drift",
            &["drift", "--from", previous, "--to", current],
        );
        let items2 = j2.get("items").arr();
        assert_eq!(items2.len(), 1, "{previous} -> {current}");
        for item2 in items2 {
            assert_eq!(
                keys(item2),
                ["id", "kind", "sides", "impacts", "explanation"]
            );
            assert_eq!(sides_of(item2), [expected], "{previous} -> {current}");
        }
    }

    // No item of any of the eight spec commands has an `owners` key, and
    // the schema is the one schema.
    let spec_commands: [(&str, Vec<&str>); 8] = [
        ("check", vec!["check", checkout]),
        ("conflicts", vec!["conflicts", checkout]),
        ("propose", vec!["propose", checkout, "--claims", blue]),
        ("inbox", vec!["inbox", checkout, "alice@example.com"]),
        (
            "lineage",
            vec!["lineage", checkout, "claim:claim_checkout_red_center_cta"],
        ),
        ("drift", vec!["drift", "--from", checkout, "--to", next]),
        ("rank", vec!["rank", checkout]),
        ("show", vec!["show", checkout]),
    ];
    for (command, args) in &spec_commands {
        let run = run_in(&root, &with_format(args, "json"));
        let json = v2_envelope(&run, command);
        assert!(
            !has_key(json.get("items"), "owners"),
            "`{command}`: {}",
            run.stdout
        );
        assert!(!run.stdout.contains("spec-report.v3"), "{}", run.stdout);
    }
}

/// `claim_contract_conflict_sides_pair_claim_with_owner`: a conflict of
/// three claims has three sides, sorted by claim id, each with the owner the
/// spec declares for it; an owner of two claims is in two sides.
#[test]
fn claim_contract_conflict_sides_pair_claim_with_owner_holds_when_one_owner_has_two_claims() {
    let dir = TempDirGuard::new("sides-shared");
    // cta_gamma is zoe's second claim and contradicts adam's cta_beta.
    let spec = format!(
        "{SIDES_BASE}{SIDES_FRAGMENT}{}",
        "\nrequirement cta_gamma\n  owner zoe\n  priority P1\n  source note\n{\n  \
         subject shop.primary_cta\n  must design_ui.color == design_ui.Color.blue_500\n}\n"
    );
    write_file(dir.path(), "three.reqspec", &spec);
    let j2 = sides_run(dir.path(), "conflicts", &["conflicts", "three.reqspec"]);
    let owner_of = |claim: &str| {
        if claim == "claim_cta_beta" {
            "adam@example.com"
        } else {
            "zoe@example.com"
        }
    };
    let items2 = j2.get("items").arr();
    assert!(!items2.is_empty());
    let mut all_claims = std::collections::BTreeSet::new();
    for item2 in items2 {
        let sides = sides_of(item2);
        // One side per claim of the conflict, in claim id order.
        let claims: Vec<&str> = sides.iter().map(|(claim, _)| *claim).collect();
        assert!(claims.len() >= 2, "{claims:?}");
        assert!(
            claims.windows(2).all(|pair| pair[0] < pair[1]),
            "{claims:?}"
        );
        for (claim, owner) in &sides {
            assert_eq!(*owner, owner_of(claim), "{claim}");
            all_claims.insert(*claim);
        }
    }
    assert_eq!(
        all_claims.into_iter().collect::<Vec<_>>(),
        ["claim_cta_alpha", "claim_cta_beta", "claim_cta_gamma"]
    );
}

/// `claim_contract_conflict_sides_pair_claim_with_owner`: a claim that
/// both snapshots of `drift --from A --to B` declare, with different owners, is
/// paired with the owner of the current snapshot, the one the event is
/// routed to; the previous snapshot is only asked for a removed claim.
#[test]
fn claim_contract_conflict_sides_pair_claim_with_owner_holds_for_the_current_owner_of_drift() {
    let dir = TempDirGuard::new("sides-drift-owner");
    // The same claim with changed assertions: zoe owns it in the previous
    // snapshot, adam in the current one.
    let claim = |owner: &str, color: &str| {
        format!(
            "\nrequirement cta_moved\n  owner {owner}\n  priority P1\n  source note\n{{\n  \
             subject shop.secondary_cta\n  must design_ui.color == design_ui.Color.{color}\n}}\n"
        )
    };
    write_file(
        dir.path(),
        "previous.reqspec",
        &format!("{SIDES_BASE}{}", claim("zoe", "red_600")),
    );
    write_file(
        dir.path(),
        "current.reqspec",
        &format!("{SIDES_BASE}{}", claim("adam", "blue_500")),
    );
    for (previous, current, owner) in [
        ("previous.reqspec", "current.reqspec", "adam@example.com"),
        ("current.reqspec", "previous.reqspec", "zoe@example.com"),
    ] {
        let j2 = sides_run(
            dir.path(),
            "drift",
            &["drift", "--from", previous, "--to", current],
        );
        let items2 = j2.get("items").arr();
        assert!(!items2.is_empty(), "{previous} -> {current}");
        let mut paired = 0;
        for item2 in items2 {
            for (side_claim, side_owner) in &sides_of(item2) {
                if *side_claim == "claim_cta_moved" {
                    paired += 1;
                    assert_eq!(*side_owner, owner, "{previous} -> {current}");
                }
            }
        }
        assert!(
            paired >= 1,
            "{previous} -> {current}: no side for the claim"
        );
    }
}

/// `claim_contract_conflict_sides_pair_claim_with_owner`: a spec may
/// declare one claim name twice with different owners (`raki check` accepts
/// it). The claim id then has one side per owner, sorted by email, so every
/// owner the conflict escalates to is the owner of a side.
#[test]
fn claim_contract_conflict_sides_pair_claim_with_owner_holds_for_a_claim_name_declared_twice() {
    let root = repo_root();
    let checkout = std::fs::read_to_string(root.join("docs/examples/checkout.reqspec"))
        .expect("checkout.reqspec");
    let twice = checkout.replace(
        "\nrequirement checkout_red_center_cta\n",
        "\nrequirement brand_primary_cta_color\n",
    );
    assert_ne!(twice, checkout);
    let dir = TempDirGuard::new("sides-twice");
    write_file(dir.path(), "twice.reqspec", &twice);
    let expected = [
        ("claim_brand_primary_cta_color", "alice@example.com"),
        ("claim_brand_primary_cta_color", "bruna@example.com"),
    ];
    {
        let command = "conflicts";
        let j2 = sides_run(dir.path(), command, &[command, "twice.reqspec"]);
        let items2 = j2.get("items").arr();
        assert_eq!(items2.len(), 1, "{command}");
        assert_eq!(sides_of(&items2[0]), expected, "{command}");
    }
    for email in ["alice@example.com", "bruna@example.com"] {
        let j2 = sides_run(dir.path(), "inbox", &["inbox", "twice.reqspec", email]);
        let conflicts: Vec<&Json> = j2
            .get("items")
            .arr()
            .iter()
            .filter(|item| item.get("type").str() == "conflict")
            .collect();
        assert_eq!(conflicts.len(), 1, "{email}");
        assert_eq!(sides_of(conflicts[0]), expected, "{email}");
    }
}

// ---------------------------------------------------------------------------
// §5 — `--format json` of the eight store commands
// ---------------------------------------------------------------------------

/// One JSON case of a store command: the workspace it runs in is built twice
/// by `setup`, once for the JSON run and once for the text run, because most
/// of these commands change the store.
struct StoreCase {
    command: &'static str,
    setup: fn(&str) -> Workspace,
    args: fn(&Workspace) -> Vec<String>,
    status: &'static str,
    code: i32,
    summary_keys: &'static [&'static str],
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

fn run_store_case(case: &StoreCase) -> (Workspace, Json, Run) {
    let json_ws = (case.setup)("json");
    let text_ws = (case.setup)("text");
    let json_args = (case.args)(&json_ws);
    let text_args = (case.args)(&text_ws);
    let shown = json_args.join(" ");

    // Text mode, for the same arguments: `--format text` and no `--format`
    // print the same text.
    let refs: Vec<&str> = text_args.iter().map(String::as_str).collect();
    let plain_ws = (case.setup)("plain");
    let plain_args = (case.args)(&plain_ws);
    let plain_refs: Vec<&str> = plain_args.iter().map(String::as_str).collect();
    let plain = plain_ws.run(&plain_refs);
    let text = text_ws.run(&with_format(&refs, "text"));
    assert_eq!(text.code, case.code, "`{shown}` text: {}", text.stderr);
    let mask = |ws: &Workspace, out: &str| {
        out.replace(ws._tmp.path().to_str().expect("utf8 path"), "<TMP>")
            .replace(&ws.candidate, "<CANDIDATE>")
    };
    assert_eq!(plain.code, text.code, "`{shown}`: text exit codes");
    assert_eq!(
        mask(&text_ws, &text.stdout),
        mask(&plain_ws, &plain.stdout),
        "`{shown}`: `--format text` is the default"
    );

    let refs: Vec<&str> = json_args.iter().map(String::as_str).collect();
    let run = json_ws.run(&with_format(&refs, "json"));
    assert_eq!(run.code, text.code, "`{shown}`: JSON and text exit codes");
    let json = v2_envelope(&run, case.command);
    let status = json.get("status").str();
    assert!(
        STORE_STATUSES.contains(&status),
        "`{shown}`: status {status}"
    );
    assert_eq!(status, case.status, "`{shown}`: {}", run.stdout);
    // ADR-0012 §4: an `ok` report of a command that reads or writes the
    // store ends its summary with the store version. `candidates list`
    // reads port drafts, and an error status has an empty summary.
    let mut summary_keys = case.summary_keys.to_vec();
    if status == "ok" && case.command != "candidates-list" {
        summary_keys.push("store_hash");
        assert!(
            is_version(json.get("summary").get("store_hash")),
            "`{shown}`: {}",
            run.stdout
        );
    }
    assert_eq!(keys(json.get("summary")), summary_keys, "`{shown}`");
    // Every stderr line of the run is a diagnostic, in order.
    let stderr_lines: Vec<&str> = run.stderr.lines().collect();
    let diagnostics = json.get("diagnostics").messages().join("\n");
    let diagnostic_lines: Vec<&str> = diagnostics.lines().collect();
    assert_eq!(diagnostic_lines, stderr_lines, "`{shown}`: diagnostics");
    if status != "ok" {
        assert!(json.get("items").arr().is_empty(), "`{shown}`");
        assert!(
            !stderr_lines.is_empty(),
            "`{shown}`: an error has a message"
        );
    }
    (json_ws, json, run)
}

#[test]
fn port_reports_json() {
    let (_ws, json, _) = run_store_case(&StoreCase {
        command: "port",
        setup: Workspace::ported,
        args: |ws| strings(&ws.port_args()),
        status: "ok",
        code: 0,
        summary_keys: &["candidates", "files_scanned", "upstream", "port_dir"],
    });
    let summary = json.get("summary");
    assert_eq!(summary.get("files_scanned").num(), 1.0);
    let items = json.get("items").arr();
    assert_eq!(summary.get("candidates").num() as usize, items.len());
    assert!(!items.is_empty());
    assert_eq!(
        keys(&items[0]),
        [
            "id",
            "seam",
            "kind",
            "detection",
            "confidence",
            "upstream_ref"
        ]
    );
    assert!(items[0].get("id").str().starts_with("INV-CAND-"));
    items[0].get("confidence").num();

    // Error: an upstream that does not exist is a missing input, exit 2.
    run_store_case(&StoreCase {
        command: "port",
        setup: Workspace::ported,
        args: |_| strings(&["port", "--upstream", "no-such-dir", "--target", "."]),
        status: "missing_input",
        code: 2,
        summary_keys: &[],
    });
}

#[test]
fn promote_reports_json() {
    let (ws, json, _) = run_store_case(&StoreCase {
        command: "promote",
        setup: Workspace::ported,
        args: |ws| {
            strings(&[
                "invariant",
                "promote",
                "--candidate",
                &ws.candidate,
                "--id",
                "REQ-INV-001",
            ])
        },
        status: "ok",
        code: 0,
        summary_keys: &[
            "candidate",
            "invariant",
            "outcome",
            "invariant_status",
            "claim",
            "store",
            "source_graph_hash",
        ],
    });
    let summary = json.get("summary");
    assert_eq!(summary.get("candidate").str(), ws.candidate);
    assert_eq!(summary.get("invariant").str(), "REQ-INV-001");
    assert_eq!(summary.get("outcome").str(), "inserted");
    assert_eq!(summary.get("invariant_status").str(), "proposed");
    assert_eq!(summary.get("claim"), &Json::Null);
    assert_eq!(summary.get("store").str(), ".hueraki/store");
    assert_eq!(summary.get("source_graph_hash").str().len(), 16);
    // A second promote of the same candidate is the no-op, also as data.
    let again = ws.run(&[
        "invariant",
        "promote",
        "--candidate",
        &ws.candidate,
        "--id",
        "REQ-INV-001",
        "--format",
        "json",
    ]);
    assert_eq!(again.code, 0);
    let json = v2_envelope(&again, "promote");
    assert_eq!(json.get("summary").get("outcome").str(), "noop");

    // Error: a candidate id with no draft, exit 2.
    run_store_case(&StoreCase {
        command: "promote",
        setup: Workspace::ported,
        args: |_| {
            strings(&[
                "invariant",
                "promote",
                "--candidate",
                "INV-CAND-00000000deadbeef",
            ])
        },
        status: "missing_input",
        code: 2,
        summary_keys: &[],
    });
}

#[test]
fn candidates_list_reports_json() {
    let (ws, json, _) = run_store_case(&StoreCase {
        command: "candidates-list",
        setup: Workspace::ported,
        args: |_| strings(&["invariant", "list", "--candidates"]),
        status: "ok",
        code: 0,
        summary_keys: &["from", "candidates"],
    });
    let text = ws.run(&["invariant", "list", "--candidates"]);
    let rows: Vec<&str> = text.stdout.lines().collect();
    let items = json.get("items").arr();
    assert_eq!(json.get("summary").get("from").str(), ".hueraki/port");
    assert_eq!(
        json.get("summary").get("candidates").num() as usize,
        rows.len()
    );
    assert_eq!(items.len(), rows.len());
    // Each item holds the six columns of its text row, typed.
    for (item, row) in items.iter().zip(&rows) {
        assert_eq!(
            keys(item),
            [
                "id",
                "seam",
                "kind",
                "detection",
                "confidence",
                "upstream_ref"
            ]
        );
        let rebuilt = format!(
            "{}  {}  {}  {}  {}  {}",
            item.get("id").str(),
            item.get("seam").str(),
            item.get("kind").str(),
            item.get("detection").str(),
            item.get("confidence").num(),
            item.get("upstream_ref").str()
        );
        assert_eq!(&rebuilt, row);
    }

    // Error: an explicit `--from` that is not a directory, exit 2.
    run_store_case(&StoreCase {
        command: "candidates-list",
        setup: Workspace::ported,
        args: |_| strings(&["invariant", "list", "--candidates", "--from", "no-such-dir"]),
        status: "missing_input",
        code: 2,
        summary_keys: &[],
    });
}

#[test]
fn invariants_list_reports_json() {
    let (_ws, json, _) = run_store_case(&StoreCase {
        command: "invariants-list",
        setup: Workspace::attached,
        args: |_| strings(&["invariant", "list"]),
        status: "ok",
        code: 0,
        summary_keys: &["store", "status_filter", "invariants"],
    });
    let summary = json.get("summary");
    assert_eq!(summary.get("store").str(), ".hueraki/store");
    assert_eq!(summary.get("status_filter"), &Json::Null);
    assert_eq!(summary.get("invariants").num(), 1.0);
    let items = json.get("items").arr();
    assert_eq!(items.len(), 1);
    assert_eq!(keys(&items[0]), ["id", "status", "lineage", "claim"]);
    assert_eq!(items[0].get("id").str(), "REQ-INV-001");
    assert_eq!(items[0].get("status").str(), "implemented");
    assert_eq!(items[0].get("lineage").num(), 1.0);
    assert_eq!(items[0].get("claim"), &Json::Null);

    // A filter that matches nothing is `ok` with the text mode's stderr line.
    let (_ws, json, run) = run_store_case(&StoreCase {
        command: "invariants-list",
        setup: Workspace::attached,
        args: |_| strings(&["invariant", "list", "--status", "deferred"]),
        status: "ok",
        code: 0,
        summary_keys: &["store", "status_filter", "invariants"],
    });
    assert_eq!(json.get("summary").get("status_filter").str(), "deferred");
    assert!(json.get("items").arr().is_empty());
    assert!(
        run.stderr.contains("no `deferred` invariants"),
        "{}",
        run.stderr
    );

    // Error: a store that does not parse, exit 2.
    run_store_case(&StoreCase {
        command: "invariants-list",
        setup: |tag| {
            let ws = Workspace::promoted(tag);
            write_file(&ws.target, "bad/store.txt", "type: invariant\nid: X\n");
            ws
        },
        args: |_| strings(&["invariant", "list", "--store", "bad"]),
        status: "malformed_input",
        code: 2,
        summary_keys: &[],
    });
}

#[test]
fn lineage_invariant_and_file_report_json() {
    const ENTRY_KEYS: [&str; 9] = [
        "invariant",
        "file",
        "line_start",
        "line_end",
        "symbol",
        "evidence",
        "anchor",
        "stale",
        "kind",
    ];
    let (ws, json, _) = run_store_case(&StoreCase {
        command: "lineage-invariant",
        setup: Workspace::attached,
        args: |_| strings(&["lineage", "--invariant", "REQ-INV-001"]),
        status: "ok",
        code: 0,
        summary_keys: &["invariant", "store", "matches"],
    });
    let summary = json.get("summary");
    assert_eq!(summary.get("invariant").str(), "REQ-INV-001");
    assert_eq!(summary.get("store").str(), ".hueraki/store");
    assert_eq!(summary.get("matches").num(), 1.0);
    let items = json.get("items").arr();
    assert_eq!(items.len(), 1);
    assert_eq!(keys(&items[0]), ENTRY_KEYS);
    assert_eq!(items[0].get("invariant").str(), "REQ-INV-001");
    assert_eq!(items[0].get("file").str(), FILE);
    assert_eq!(items[0].get("line_start").num(), 2.0);
    assert_eq!(items[0].get("line_end").num(), 2.0);
    // Text prints `symbol=- evidence=-`: JSON has `null`, not "-".
    assert_eq!(items[0].get("symbol"), &Json::Null);
    assert_eq!(items[0].get("evidence"), &Json::Null);
    assert_eq!(items[0].get("anchor").str(), "lines");
    assert_eq!(items[0].get("stale"), &Json::Bool(false));
    let text = ws.run(&["lineage", "--invariant", "REQ-INV-001"]);
    assert_eq!(
        text.stdout,
        "invariant=REQ-INV-001 matches=1\n  REQ-INV-001 src/lib.rs:2-2 symbol=- evidence=-\n"
    );

    // A span whose file is gone is `stale`, as `(stale: broken target)`.
    std::fs::remove_file(ws.target.join(FILE)).expect("remove file");
    let stale = ws.run(&["lineage", "--invariant", "REQ-INV-001", "--format", "json"]);
    let json = v2_envelope(&stale, "lineage-invariant");
    assert_eq!(json.get("items").arr()[0].get("stale"), &Json::Bool(true));

    // The reverse query has its own command value and key.
    let (_ws, json, _) = run_store_case(&StoreCase {
        command: "lineage-file",
        setup: Workspace::attached,
        args: |_| strings(&["lineage", "--file", FILE]),
        status: "ok",
        code: 0,
        summary_keys: &["file", "store", "matches"],
    });
    assert_eq!(json.get("summary").get("file").str(), FILE);
    assert_eq!(json.get("summary").get("matches").num(), 1.0);
    assert_eq!(keys(&json.get("items").arr()[0]), ENTRY_KEYS);

    // Errors: a store that does not parse, exit 2, for both queries.
    for (command, query) in [
        (
            "lineage-invariant",
            ["lineage", "--invariant", "REQ-INV-001"],
        ),
        ("lineage-file", ["lineage", "--file", FILE]),
    ] {
        let ws = Workspace::promoted("lineage-bad");
        write_file(&ws.target, "bad/store.txt", "type: invariant\nid: X\n");
        let mut args = query.to_vec();
        args.extend(["--store", "bad"]);
        let text = ws.run(&args);
        let run = ws.run(&with_format(&args, "json"));
        assert_eq!(run.code, 2, "{}", run.stderr);
        assert_eq!(run.code, text.code);
        let json = v2_envelope(&run, command);
        assert_eq!(json.get("status").str(), "malformed_input");
        assert!(keys(json.get("summary")).is_empty());
        assert_eq!(
            json.get("diagnostics").messages().join("\n"),
            run.stderr.trim_end()
        );
    }
}

#[test]
fn lineage_attach_reports_json() {
    const KEYS: [&str; 11] = [
        "invariant",
        "file",
        "line_start",
        "line_end",
        "anchor",
        "symbol",
        "kind",
        "action",
        "replaced",
        "status_change",
        "store",
    ];
    let (ws, json, _) = run_store_case(&StoreCase {
        command: "lineage-attach",
        setup: Workspace::promoted,
        args: |_| strings(&ATTACH),
        status: "ok",
        code: 0,
        summary_keys: &KEYS,
    });
    let summary = json.get("summary");
    assert_eq!(summary.get("invariant").str(), "REQ-INV-001");
    assert_eq!(summary.get("file").str(), FILE);
    assert_eq!(summary.get("line_start").num(), 2.0);
    assert_eq!(summary.get("line_end").num(), 2.0);
    assert_eq!(summary.get("anchor").str(), "lines");
    assert_eq!(summary.get("symbol"), &Json::Null);
    assert_eq!(summary.get("action").str(), "appended");
    assert_eq!(summary.get("replaced"), &Json::Null);
    assert_eq!(keys(summary.get("status_change")), ["from", "to"]);
    assert_eq!(summary.get("status_change").get("from").str(), "proposed");
    assert_eq!(summary.get("status_change").get("to").str(), "implemented");
    assert_eq!(summary.get("store").str(), ".hueraki/store");

    // `--replace` moves the span: the old range is data, the status stays.
    let replace = ws.run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        FILE,
        "--lines",
        "3-3",
        "--replace",
        "--by",
        BY,
        "--format",
        "json",
    ]);
    assert_eq!(replace.code, 0, "{}", replace.stderr);
    let summary_json = v2_envelope(&replace, "lineage-attach");
    let summary = summary_json.get("summary");
    assert_eq!(summary.get("action").str(), "replaced");
    assert_eq!(summary.get("replaced").get("line_start").num(), 2.0);
    assert_eq!(summary.get("replaced").get("line_end").num(), 2.0);
    assert_eq!(summary.get("status_change"), &Json::Null);

    // A symbol-anchored span.
    let anchored = ws.run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        FILE,
        "--symbol",
        "validate_token",
        "--by",
        BY,
        "--format",
        "json",
    ]);
    assert_eq!(anchored.code, 0, "{}", anchored.stderr);
    let anchored_json = v2_envelope(&anchored, "lineage-attach");
    let summary = anchored_json.get("summary");
    assert_eq!(summary.get("anchor").str(), "symbol");
    assert_eq!(summary.get("symbol").str(), "validate_token");
    assert_eq!(summary.get("line_start").num(), 2.0);

    // Error: an invariant id that is not in the store, exit 1.
    let (ws, json, _) = run_store_case(&StoreCase {
        command: "lineage-attach",
        setup: Workspace::promoted,
        args: |_| {
            strings(&[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-404",
                "--file",
                FILE,
                "--lines",
                "2-2",
                "--by",
                BY,
            ])
        },
        status: "not_found",
        code: 1,
        summary_keys: &[],
    });
    assert!(json.get("diagnostics").messages()[0].contains("unknown invariant `REQ-INV-404`"));
    assert!(!String::from_utf8(ws.store()["store.txt"].clone())
        .expect("utf8 store")
        .contains("type: lineage"));

    // A usage error is reported as data once `--format json` was read.
    let usage = ws.run(&["lineage", "attach", "--format", "json", "--bogus"]);
    assert_eq!(usage.code, 2);
    let json = v2_envelope(&usage, "lineage-attach");
    assert_eq!(json.get("status").str(), "usage_error");
    // A bad `--format` value is not: nothing on stdout.
    let bad = ws.run(&["lineage", "attach", "--format", "yaml"]);
    assert_eq!(bad.code, 2);
    assert!(bad.stdout.is_empty(), "{}", bad.stdout);
    assert!(
        bad.stderr.contains("unknown --format value `yaml`"),
        "{}",
        bad.stderr
    );
}

#[test]
fn lineage_attach_remove_reports_json() {
    const KEYS: [&str; 8] = [
        "invariant",
        "file",
        "line_start",
        "line_end",
        "anchor",
        "symbol",
        "status_change",
        "store",
    ];
    let (_ws, json, _) = run_store_case(&StoreCase {
        command: "lineage-detach",
        setup: Workspace::attached,
        args: |_| {
            strings(&[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-001",
                "--file",
                FILE,
                "--lines",
                "2-2",
            ])
        },
        status: "ok",
        code: 0,
        summary_keys: &KEYS,
    });
    let summary = json.get("summary");
    assert_eq!(summary.get("invariant").str(), "REQ-INV-001");
    assert_eq!(summary.get("file").str(), FILE);
    assert_eq!(summary.get("line_start").num(), 2.0);
    assert_eq!(summary.get("line_end").num(), 2.0);
    assert_eq!(summary.get("anchor").str(), "lines");
    assert_eq!(summary.get("symbol"), &Json::Null);
    assert_eq!(
        summary.get("status_change").get("from").str(),
        "implemented"
    );
    assert_eq!(summary.get("status_change").get("to").str(), "proposed");

    // A symbol-anchored span is removed by its symbol and has no range.
    let (_ws, json, _) = run_store_case(&StoreCase {
        command: "lineage-detach",
        setup: |tag| {
            let ws = Workspace::promoted(tag);
            let r = ws.run(&[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-001",
                "--file",
                FILE,
                "--symbol",
                "validate_token",
                "--by",
                BY,
            ]);
            assert_eq!(r.code, 0, "{}", r.stderr);
            ws
        },
        args: |_| {
            strings(&[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-001",
                "--file",
                FILE,
                "--symbol",
                "validate_token",
            ])
        },
        status: "ok",
        code: 0,
        summary_keys: &KEYS,
    });
    let summary = json.get("summary");
    assert_eq!(summary.get("anchor").str(), "symbol");
    assert_eq!(summary.get("symbol").str(), "validate_token");
    assert_eq!(summary.get("line_start"), &Json::Null);
    assert_eq!(summary.get("line_end"), &Json::Null);

    // Error: an invariant id that is not in the store, exit 1.
    let (_ws, json, _) = run_store_case(&StoreCase {
        command: "lineage-detach",
        setup: Workspace::attached,
        args: |_| {
            strings(&[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-404",
                "--file",
                FILE,
                "--lines",
                "2-2",
            ])
        },
        status: "not_found",
        code: 1,
        summary_keys: &[],
    });
    assert_eq!(
        json.get("diagnostics").messages(),
        ["raki lineage attach --remove: unknown invariant `REQ-INV-404`"]
    );
}

/// The eight `command` values are distinct, and none is a spec command's.
#[test]
fn store_command_values_are_distinct() {
    let ws = Workspace::attached("commands");
    let port = ws.port_args();
    let cand = ws.candidate.as_str();
    let calls: [(&str, Vec<&str>); 8] = [
        ("port", port.to_vec()),
        (
            "promote",
            vec![
                "invariant",
                "promote",
                "--candidate",
                cand,
                "--id",
                "REQ-INV-002",
            ],
        ),
        ("candidates-list", vec!["invariant", "list", "--candidates"]),
        ("invariants-list", vec!["invariant", "list"]),
        (
            "lineage-invariant",
            vec!["lineage", "--invariant", "REQ-INV-001"],
        ),
        ("lineage-file", vec!["lineage", "--file", FILE]),
        (
            "lineage-attach",
            vec![
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-002",
                "--file",
                FILE,
                "--lines",
                "3-3",
                "--by",
                BY,
            ],
        ),
        (
            "lineage-detach",
            vec![
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-002",
                "--file",
                FILE,
                "--lines",
                "3-3",
            ],
        ),
    ];
    let mut seen: Vec<String> = Vec::new();
    for (command, args) in &calls {
        let run = ws.run(&with_format(args, "json"));
        assert_eq!(run.code, 0, "`{}`: {}", args.join(" "), run.stderr);
        let json = v2_envelope(&run, command);
        assert_eq!(json.get("status").str(), "ok");
        seen.push(json.get("command").str().to_owned());
    }
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 8, "{seen:?}");
    for spec_command in [
        "check",
        "conflicts",
        "propose",
        "inbox",
        "lineage",
        "drift",
        "rank",
        "show",
    ] {
        assert!(!seen.iter().any(|c| c == spec_command), "{seen:?}");
    }
}

// ---------------------------------------------------------------------------
// §6 — JSON shapes outside the envelope
// ---------------------------------------------------------------------------

#[test]
fn check_closure_json_is_not_the_envelope() {
    let ws = Workspace::attached("closure-json");
    for args in [
        &["check", "--coverage", "--format", "json"][..],
        &["check", "--coverage", "--strict", "--format", "json"],
        &["check", "--coverage", "--verbose"],
        &[
            "drift",
            "--upstream",
            "../upstream",
            "--target",
            ".",
            "--format",
            "json",
        ],
    ] {
        let r = ws.run(args);
        assert_eq!(r.code, 0, "`{}`: {}", args.join(" "), r.stderr);
        assert!(!r.stdout.contains("hueraki.spec-report"), "{}", r.stdout);
    }
    let closure = ws.run(&["check", "--coverage", "--format", "json"]);
    assert!(
        closure
            .stdout
            .starts_with(r#"{"total":1,"failures":0,"entries":["#),
        "{}",
        closure.stdout
    );
    assert!(
        !closure.stdout.contains("hueraki.spec-report"),
        "{}",
        closure.stdout
    );
}

// ---------------------------------------------------------------------------
// Issue #76 — `--help` and trailing arguments
// ---------------------------------------------------------------------------

/// `claim_help_flag_prints_help`: `raki --help` is `raki help`.
#[test]
fn claim_help_flag_prints_help_holds_for_long_help() {
    let root = repo_root();
    let help = run_in(&root, &["help"]);
    assert_eq!(help.code, 0, "{}", help.stderr);
    assert!(help.stdout.contains("raki"), "{}", help.stdout);
    let long = run_in(&root, &["--help"]);
    assert_eq!(long.code, 0, "{}", long.stderr);
    assert_eq!(long.stdout, help.stdout);
    assert!(long.stderr.is_empty(), "{}", long.stderr);
}

/// `claim_help_flag_prints_help`: `raki -h` is `raki help`.
#[test]
fn claim_help_flag_prints_help_holds_for_short_help() {
    let root = repo_root();
    let help = run_in(&root, &["help"]);
    let short = run_in(&root, &["-h"]);
    assert_eq!(short.code, 0, "{}", short.stderr);
    assert_eq!(short.stdout, help.stdout);
    assert!(short.stderr.is_empty(), "{}", short.stderr);
}

/// `claim_help_flag_prints_help`: `raki init --help` prints help and creates
/// no file or directory, where it once created a directory named `--help`.
#[test]
fn claim_help_flag_prints_help_holds_for_init_and_creates_nothing() {
    let help = run_in(&repo_root(), &["help"]);
    for flag in ["--help", "-h"] {
        let dir = TempDirGuard::new("init-help");
        let r = run_in(dir.path(), &["init", flag]);
        assert_eq!(r.code, 0, "init {flag}: {}", r.stderr);
        assert_eq!(r.stdout, help.stdout, "init {flag}");
        assert!(
            snapshot(dir.path()).is_empty() && std::fs::read_dir(dir.path()).unwrap().count() == 0,
            "init {flag} created something"
        );
    }
    // Any other flag of `init` is a usage error and creates nothing either.
    let dir = TempDirGuard::new("init-flag");
    let r = run_in(dir.path(), &["init", "--bogus"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// One trailing argument `b` after the arguments `args` of a spec command:
/// exit 2, the message on stderr, nothing on stdout in text mode, the
/// `usage_error` envelope under `--format json` (as `raki propose` does).
fn assert_trailing_argument_is_refused(command: &str, args: &[&str]) {
    let root = repo_root();
    let mut text: Vec<&str> = vec![command];
    text.extend_from_slice(args);
    text.push("b");
    let r = run_in(&root, &text);
    assert_eq!(r.code, 2, "`raki {}`: {}", text.join(" "), r.stderr);
    assert!(
        r.stdout.is_empty(),
        "`raki {}`: {}",
        text.join(" "),
        r.stdout
    );
    assert!(
        r.stderr
            .contains(&format!("raki {command}: unexpected argument `b`")),
        "stderr: {}",
        r.stderr
    );

    let json = with_format(&text, "json");
    let r = run_in(&root, &json);
    assert_eq!(r.code, 2, "`raki {}`: {}", json.join(" "), r.stderr);
    let envelope = v2_envelope(&r, command);
    assert_eq!(envelope.get("status").str(), "usage_error");
    assert_eq!(
        envelope.get("diagnostics").messages(),
        ["unexpected argument `b`"]
    );

    // Without the trailing argument the same call is not a usage error.
    let mut plain: Vec<&str> = vec![command];
    plain.extend_from_slice(args);
    let r = run_in(&root, &plain);
    assert_ne!(r.code, 2, "`raki {}`: {}", plain.join(" "), r.stderr);
}

const TRAILING_SPEC: &str = "docs/examples/checkout.reqspec";

/// `claim_spec_command_refuses_trailing_argument`, for `check`.
#[test]
fn claim_spec_command_refuses_trailing_argument_holds_for_check() {
    assert_trailing_argument_is_refused("check", &[TRAILING_SPEC]);
}

/// `claim_spec_command_refuses_trailing_argument`, for `conflicts`.
#[test]
fn claim_spec_command_refuses_trailing_argument_holds_for_conflicts() {
    assert_trailing_argument_is_refused("conflicts", &[TRAILING_SPEC]);
}

/// `claim_spec_command_refuses_trailing_argument`, for `inbox`.
#[test]
fn claim_spec_command_refuses_trailing_argument_holds_for_inbox() {
    assert_trailing_argument_is_refused("inbox", &[TRAILING_SPEC, "alice@example.com"]);
}

/// `claim_spec_command_refuses_trailing_argument`, for `lineage PATH NODE`.
#[test]
fn claim_spec_command_refuses_trailing_argument_holds_for_lineage() {
    assert_trailing_argument_is_refused(
        "lineage",
        &[TRAILING_SPEC, "claim:claim_checkout_red_center_cta"],
    );
}

// ---------------------------------------------------------------------------
// Issue #238 — tests of current behaviour for the declared claims of ADR-0011
// ---------------------------------------------------------------------------

/// A directory that holds a directory named `store.txt`: every read and
/// every save of it is an IO error, not a parse error.
fn store_with_a_directory_for_its_file(root: &Path, name: &str) {
    std::fs::create_dir_all(root.join(name).join("store.txt")).expect("mkdir store.txt");
}

/// An unknown command, and an unknown `inbox` subcommand: exit 2, nothing
/// on stdout (no help text), and a stderr that points to `raki help`.
#[test]
fn unknown_command_points_to_raki_help_on_stderr_and_prints_nothing_on_stdout() {
    let tmp = TempDirGuard::new("unknown-command");
    let help = run_in(tmp.path(), &["help"]);
    assert_eq!(help.code, 0, "{}", help.stderr);
    assert!(!help.stdout.is_empty());

    let unknown = run_in(tmp.path(), &["bogus"]);
    assert_eq!(unknown.code, 2, "{}", unknown.stderr);
    assert_eq!(unknown.stdout, "");
    assert_eq!(
        unknown.stderr,
        "raki bogus: unknown command\nrun `raki help` for the list of commands\n"
    );

    let inbox = run_in(tmp.path(), &["inbox", "dump"]);
    assert_eq!(inbox.code, 2, "{}", inbox.stderr);
    assert_eq!(inbox.stdout, "");
    assert!(inbox.stderr.contains("raki help"), "{}", inbox.stderr);
    assert!(snapshot(tmp.path()).is_empty());
}

/// Issue #305: `solve` is cut from the public surface (`conflicts` and
/// `conflicts --explain` replace it). It is an unknown command like any
/// other: `raki solve: unknown command` on stderr, nothing on stdout, the usage
/// exit code, whatever follows it, and nothing is read or written.
#[test]
fn removed_solve_command_is_an_unknown_command() {
    let tmp = TempDirGuard::new("removed-solve");
    let spec = repo_root().join("docs/examples/checkout.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    for args in [
        &["solve", "x"][..],
        &["solve"][..],
        &["solve", spec][..],
        &["solve", spec, "--format", "json"][..],
        &["solve", "--help"][..],
    ] {
        let run = run_in(tmp.path(), args);
        assert_eq!(run.code, 2, "{args:?}: {}", run.stderr);
        assert_eq!(run.stdout, "", "{args:?}");
        assert_eq!(
            run.stderr, "raki solve: unknown command\nrun `raki help` for the list of commands\n",
            "{args:?}"
        );
    }
    assert!(snapshot(tmp.path()).is_empty());
    // The help text no longer lists it.
    let help = run_in(tmp.path(), &["help"]);
    assert_eq!(help.code, 0, "{}", help.stderr);
    assert!(
        !help
            .stdout
            .lines()
            .any(|line| line.trim_start().starts_with("solve ")),
        "{}",
        help.stdout
    );
}

/// A store that cannot be read because of an IO error is exit 2 in every
/// command of ADR-0011 §4, with nothing on stdout and no file written.
#[test]
fn store_io_error_is_a_raki_error_in_every_listed_command_and_writes_nothing() {
    let ws = Workspace::promoted("store-io-all");
    store_with_a_directory_for_its_file(&ws.target, "dstore");
    let spec = repo_root().join("docs/examples/checkout.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    let cand = ws.candidate.as_str();
    let users: [&[&str]; 11] = [
        &["invariant", "list", "--store", "dstore"],
        &["lineage", "--invariant", "REQ-INV-001", "--store", "dstore"],
        &["lineage", "--file", FILE, "--store", "dstore"],
        &[
            "invariant",
            "promote",
            "--candidate",
            cand,
            "--store",
            "dstore",
        ],
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-009",
            "--claim",
            "claim_checkout_red_center_cta",
            "--title",
            "t",
            "--spec",
            spec,
            "--store",
            "dstore",
        ],
        &[
            "invariant",
            "defer",
            "--id",
            "REQ-INV-001",
            "--trigger",
            "t",
            "--by",
            BY,
            "--store",
            "dstore",
        ],
        &[
            "invariant",
            "remove",
            "--id",
            "REQ-INV-001",
            "--store",
            "dstore",
        ],
        &[
            "invariant",
            "rename",
            "--from",
            "REQ-INV-001",
            "--to",
            "REQ-INV-002",
            "--store",
            "dstore",
        ],
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            FILE,
            "--lines",
            "2-2",
            "--by",
            BY,
            "--store",
            "dstore",
        ],
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "REQ-INV-001",
            "--file",
            FILE,
            "--lines",
            "2-2",
            "--store",
            "dstore",
        ],
        &["check", "--coverage", "--store", "dstore"],
    ];
    let before = snapshot(&ws.target);
    for args in users {
        let shown = args.join(" ");
        let r = ws.run(args);
        assert_eq!(r.code, 2, "`{shown}`: {}", r.stderr);
        assert!(r.stdout.is_empty(), "`{shown}`: stdout {}", r.stdout);
        assert!(
            r.stderr.contains("store io error"),
            "`{shown}`: {}",
            r.stderr
        );
        assert_eq!(snapshot(&ws.target), before, "`{shown}` wrote a file");
        assert!(ws.target.join("dstore/store.txt").is_dir(), "`{shown}`");
    }

    // `port` reads the store of its target.
    let ws = Workspace::ported("store-io-port");
    let _ = std::fs::remove_file(ws.target.join(".hueraki/store/store.txt"));
    store_with_a_directory_for_its_file(&ws.target, ".hueraki/store");
    let before = snapshot(&ws.target);
    let port = ws.run(&ws.port_args());
    assert_eq!(port.code, 2, "{}", port.stderr);
    assert!(port.stdout.is_empty(), "{}", port.stdout);
    assert_eq!(snapshot(&ws.target), before, "port wrote a file");
}

/// The two statuses of the store commands that no other test of this file
/// reaches: `invalid_input` (exit 1) and `io_error` (exit 2). Both have an
/// empty `summary`, no `items` and the stderr lines as `diagnostics`.
#[test]
fn store_command_json_reports_invalid_input_and_io_error() {
    let ws = Workspace::promoted("store-statuses");
    store_with_a_directory_for_its_file(&ws.target, "dstore");
    write_file(&ws.target, "bad.reqspec", "not a spec\n");
    let spec = repo_root().join("docs/examples/checkout.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    let attach_with = |claim_spec: &'static str| -> Vec<&str> {
        let mut args = ATTACH.to_vec();
        args.extend(["--claim", "claim_nope", "--spec"]);
        args.push(if claim_spec.is_empty() {
            spec
        } else {
            claim_spec
        });
        args
    };
    let cases: [(&str, Vec<&str>, &str, i32); 4] = [
        // The spec for `--claim` names no such claim.
        ("lineage-attach", attach_with(""), "invalid_input", 1),
        // The spec for `--claim` does not parse.
        (
            "lineage-attach",
            attach_with("bad.reqspec"),
            "invalid_input",
            1,
        ),
        (
            "invariants-list",
            vec!["invariant", "list", "--store", "dstore"],
            "io_error",
            2,
        ),
        (
            "lineage-invariant",
            vec!["lineage", "--invariant", "REQ-INV-001", "--store", "dstore"],
            "io_error",
            2,
        ),
    ];
    let before = snapshot(&ws.target);
    for (command, args, status, code) in &cases {
        let shown = args.join(" ");
        let text = ws.run(args);
        assert_eq!(text.code, *code, "`{shown}`: {}", text.stderr);
        assert!(text.stdout.is_empty(), "`{shown}`: {}", text.stdout);
        let run = ws.run(&with_format(args, "json"));
        assert_eq!(run.code, *code, "`{shown}`: {}", run.stderr);
        let json = v2_envelope(&run, command);
        assert_eq!(json.get("status").str(), *status, "`{shown}`");
        assert!(STORE_STATUSES.contains(status));
        assert!(keys(json.get("summary")).is_empty(), "`{shown}`");
        assert!(json.get("items").arr().is_empty(), "`{shown}`");
        let stderr_lines: Vec<&str> = run.stderr.lines().collect();
        assert!(!stderr_lines.is_empty(), "`{shown}`");
        assert_eq!(
            json.get("diagnostics").messages().join("\n"),
            stderr_lines.join("\n"),
            "`{shown}`"
        );
        assert_eq!(snapshot(&ws.target), before, "`{shown}` wrote a file");
    }
}

/// A two-document requirements root, enough for `supersede`.
fn write_two_requirements(root: &Path) {
    for n in ["001", "002"] {
        write_file(
            root,
            &format!("foo/requirements/REQ-FOO-{n}-x.md"),
            &format!(
                "---\nid: REQ-FOO-{n}\ntitle: T\nstatus: approved\nscope: foo\n\
                 priority: high\nowner: \"@ad\"\naudience: [x]\noutcome: o\n---\n\n\
                 ## Summary\n\n"
            ),
        );
    }
}

/// The first key of the JSON object in `text`.
fn first_key(text: &str, what: &str) -> String {
    let json =
        parse_json(text.trim_end()).unwrap_or_else(|e| panic!("{what}: not JSON ({e}): {text}"));
    keys(&json)
        .first()
        .unwrap_or_else(|| panic!("{what}: an empty object"))
        .to_string()
}

/// ADR-0011 §6: `check --coverage`, `drift`, `ingest`, `backlog`, `drift --from A --to B`,
/// `drift --gate`, `supersede` and `inbox --root` print a JSON shape of their
/// own for a successful run, never the spec-report envelope (the code command, the
/// ninth, was removed by issue #311). Their usage errors are exit 2 with an
/// empty stdout, and the store errors of `check --coverage` are exit 2.
#[test]
fn the_nine_own_shape_commands_keep_their_json_and_the_usage_and_store_codes() {
    let tmp = TempDirGuard::new("own-shape");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir empty root");
    write_two_requirements(&dir.join("docs"));

    // `ingest`, and two snapshots of it for `drift --from A --to B` and `drift --gate`.
    let ingest = run_in(dir, &["ingest", "--root", "empty", "--format", "json"]);
    assert_eq!(ingest.code, 0, "{}", ingest.stderr);
    assert_eq!(first_key(&ingest.stdout, "ingest"), "fatal");
    write_file(dir, "a.json", &ingest.stdout);
    write_file(dir, "b.json", &ingest.stdout);
    let own: [(&str, &[&str], &str); 4] = [
        (
            "drift",
            &[
                "drift", "--from", "a.json", "--to", "b.json", "--format", "json",
            ],
            "left",
        ),
        (
            "drift --gate",
            &[
                "drift", "--gate", "--from", "a.json", "--to", "b.json", "--format", "json",
            ],
            "left",
        ),
        (
            "backlog",
            &["backlog", "--root", "empty", "--format", "json"],
            "fatal",
        ),
        (
            "supersede",
            &[
                "supersede",
                "REQ-FOO-001",
                "REQ-FOO-002",
                "--root",
                "docs",
                "--dry-run",
                "--format",
                "json",
            ],
            "old",
        ),
    ];
    let mut outputs = vec![ingest.stdout.clone()];
    for (command, args, key) in own {
        let r = run_in(dir, args);
        assert_eq!(r.code, 0, "{command}: {}", r.stderr);
        assert_eq!(first_key(&r.stdout, command), key, "{command}");
        outputs.push(r.stdout);
    }
    // `inbox --root --format json` writes its JSON to the index file.
    let dump = run_in(
        dir,
        &[
            "inbox", "--root", "empty", "--to", "out", "--format", "json",
        ],
    );
    assert_eq!(dump.code, 0, "{}", dump.stderr);
    let index = std::fs::read_to_string(dir.join("out/index.json")).expect("index.json");
    assert_eq!(first_key(&index, "inbox --root"), "generated");
    outputs.push(index);
    // `check --coverage` and `drift`.
    let ws = Workspace::attached("own-shape-store");
    let closure = ws.run(&["check", "--coverage", "--format", "json"]);
    assert_eq!(closure.code, 0, "{}", closure.stderr);
    assert_eq!(first_key(&closure.stdout, "closure"), "total");
    outputs.push(closure.stdout);
    let drift = ws.run(&[
        "drift",
        "--upstream",
        "../upstream",
        "--target",
        ".",
        "--format",
        "json",
    ]);
    assert_eq!(drift.code, 0, "{}", drift.stderr);
    assert!(
        matches!(parse_json(drift.stdout.trim_end()), Ok(Json::Arr(_))),
        "{}",
        drift.stdout
    );
    outputs.push(drift.stdout);
    assert_eq!(outputs.len(), 8);
    for output in &outputs {
        assert!(!output.contains("hueraki.spec-report"), "{output}");
    }

    // Usage errors: exit 2, nothing on stdout.
    let usage: [&[&str]; 8] = [
        &["check", "--coverage", "--bogus"],
        &["drift", "--bogus"],
        &["ingest", "--bogus"],
        &["backlog", "--bogus"],
        &["drift", "--from", "a.json", "--to", "b.json", "--bogus"],
        &[
            "drift", "--from", "a.json", "--to", "b.json", "--gate", "--bogus",
        ],
        &["supersede", "--bogus"],
        &["inbox", "--bogus"],
    ];
    for args in usage {
        let r = run_in(dir, args);
        assert_eq!(r.code, 2, "`{}`: {}", args.join(" "), r.stderr);
        assert!(r.stdout.is_empty(), "`{}`: {}", args.join(" "), r.stdout);
    }

    // Store errors of `check --coverage --format json`: each is exit 2,
    // and stdout is the error envelope, not the closure JSON (ADR-0031
    // section 3): a missing store, a malformed one, an IO error.
    write_file(&ws.target, "bad/store.txt", "type: invariant\nid: X\n");
    store_with_a_directory_for_its_file(&ws.target, "dstore");
    for (store, status, kind) in [
        ("nope", "missing_input", "not_found"),
        ("bad", "malformed_input", "parse"),
        ("dstore", "io_error", "io"),
    ] {
        let r = ws.run(&["check", "--coverage", "--format", "json", "--store", store]);
        assert_eq!(r.code, 2, "--store {store}: {}", r.stderr);
        let json = v2_envelope(&r, "check");
        assert_eq!(json.get("status").str(), status, "--store {store}");
        assert_eq!(
            json.get("summary"),
            &Json::Obj(Vec::new()),
            "--store {store}"
        );
        assert!(json.get("items").arr().is_empty(), "--store {store}");
        assert_eq!(
            json.get("diagnostics").arr()[0].get("kind").str(),
            kind,
            "--store {store}"
        );
        // The same run in table mode prints nothing.
        let t = ws.run(&["check", "--coverage", "--store", store]);
        assert_eq!(t.code, 2, "--store {store}: {}", t.stderr);
        assert!(t.stdout.is_empty(), "--store {store}: {}", t.stdout);
    }
}

/// The refusals of ADR-0011 §2 that no other test of this file runs: `drift`
/// with an `--upstream` that does not exist, and the validation failures of
/// `supersede` after its arguments parsed. Each is exit 2 with nothing
/// written.
#[test]
fn drift_without_its_upstream_and_supersede_validation_failures_exit_2() {
    let tmp = TempDirGuard::new("refusal-more");
    write_two_requirements(&tmp.path().join("docs"));
    let before = snapshot(tmp.path());
    let lists: [&[&str]; 4] = [
        &["drift", "--upstream", "no-such-upstream", "--target", "."],
        // An id that does not resolve.
        &["supersede", "REQ-FOO-001", "REQ-FOO-009", "--root", "docs"],
        &["supersede", "REQ-FOO-009", "REQ-FOO-002", "--root", "docs"],
        // A doc-type mismatch.
        &["supersede", "REQ-FOO-001", "DEC-FOO-002", "--root", "docs"],
    ];
    for args in lists {
        let r = run_in(tmp.path(), args);
        assert_eq!(r.code, 2, "`raki {}`: {}", args.join(" "), r.stderr);
        assert!(r.stdout.is_empty(), "`{}`: {}", args.join(" "), r.stdout);
        assert!(!r.stderr.trim().is_empty(), "`{}`", args.join(" "));
        assert_eq!(snapshot(tmp.path()), before, "`{}`", args.join(" "));
    }
}
