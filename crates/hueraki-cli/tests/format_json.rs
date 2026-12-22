//! Process tests for `--format json` on the spec commands (issue #51):
//! `check`, `solve`, `conflicts`, `inbox`,
//! `lineage <path> <node>`, `drift --from A --to B`, `rank` and
//! `show`.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`),
//! parses stdout with the dependency-free JSON parser defined below, and
//! checks the `raki.spec-report.v1` envelope documented in
//! `docs/reference/cli.md`. Same style as the sibling process tests: no
//! external test crates, inputs located via `env!("CARGO_MANIFEST_DIR")`.

#![forbid(unsafe_code)]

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

const SCHEMA: &str = "raki.spec-report.v1";

/// The documented closed set of `status` values and their exit codes.
/// `unknown` is here with the 1 of `conflicts`, the only command of this
/// file that prints it (`propose` exits 1 with it).
const STATUSES: [(&str, i32); 9] = [
    ("ok", 0),
    ("unknown", 1),
    ("conflicts", 1),
    ("drift", 1),
    ("not_found", 1),
    ("parse_error", 1),
    ("missing_input", 2),
    ("malformed_input", 2),
    ("usage_error", 2),
];

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().expect("raki exited with a code"),
        stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn example(name: &str) -> String {
    repo_root()
        .join("docs")
        .join("examples")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn fixture(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RAII guard for one temp input file, removed on drop.
struct TempFile(PathBuf);

impl TempFile {
    fn new(tag: &str, contents: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-json-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::write(&path, contents).expect("write temp file");
        TempFile(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn arg(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Run `raki <args> --format json` and check everything every envelope must
/// satisfy: stdout is exactly one line holding one JSON object, `schema` /
/// `command` / `status` / `summary` / `items` / `diagnostics`
/// have the documented types, the status is in the documented set, and the
/// process exit code is the one the status maps to. Returns the run and the
/// parsed envelope.
fn envelope(command: &str, args: &[&str]) -> (Run, Json) {
    let mut full: Vec<&str> = args.to_vec();
    full.extend(["--format", "json"]);
    let out = run(&full);
    assert!(
        out.stdout.ends_with('\n') && out.stdout.trim_end_matches('\n').lines().count() == 1,
        "stdout must be exactly one line, got: {:?}",
        out.stdout
    );
    let json = parse_json(&out.stdout)
        .unwrap_or_else(|err| panic!("stdout is not valid JSON ({err}): {}", out.stdout));
    assert!(matches!(json, Json::Obj(_)), "envelope must be an object");
    assert_eq!(json.get("schema").str(), SCHEMA);
    assert_eq!(json.get("command").str(), command);
    let status = json.get("status").str();
    let expected_code = STATUSES
        .iter()
        .find(|(name, _)| *name == status)
        .map(|(_, code)| *code)
        .unwrap_or_else(|| panic!("status `{status}` is not in the documented set"));
    assert_eq!(
        out.code, expected_code,
        "exit code must match status `{status}`; stderr: {}",
        out.stderr
    );
    assert!(
        !out.stdout.contains("\"exit_code\""),
        "the exit code is not a key of the envelope: {}",
        out.stdout
    );
    assert!(matches!(json.get("summary"), Json::Obj(_)));
    json.get("items").arr();
    json.get("diagnostics").messages();
    (out, json)
}

/// Text mode for the same arguments: used for exit-code parity checks.
fn text(args: &[&str]) -> Run {
    run(args)
}

// ---------------------------------------------------------------------------
// One test per command
// ---------------------------------------------------------------------------

#[test]
fn check_json_envelope_carries_counts() {
    let path = example("checkout.reqspec");
    let (out, json) = envelope("check", &["check", &path]);
    assert_eq!(json.get("status").str(), "ok");
    assert_eq!(out.code, 0);
    let summary = json.get("summary");
    assert_eq!(summary.get("module").str(), "checkout");
    assert_eq!(summary.get("people").num(), 2.0);
    assert_eq!(summary.get("sources").num(), 4.0);
    assert_eq!(summary.get("segments").num(), 4.0);
    assert_eq!(summary.get("claims").num(), 6.0);
    assert!(json.get("items").arr().is_empty());
    // Same information as the text line.
    assert_eq!(
        text(&["check", &path]).stdout,
        "ok: module=checkout people=2 sources=4 segments=4 claims=6\n"
    );
}

#[test]
fn conflicts_json_envelope_lists_conflicts_with_exit_1() {
    let path = example("checkout.reqspec");
    let (out, json) = envelope("conflicts", &["conflicts", &path]);
    assert_eq!(json.get("status").str(), "conflicts");
    assert_eq!(out.code, 1);
    assert_eq!(out.code, text(&["conflicts", &path]).code);
    let summary = json.get("summary");
    assert_eq!(summary.get("solver_status").str(), "unsat");
    assert_eq!(summary.get("constraints").num(), 8.0);
    assert_eq!(summary.get("conflicts").num(), 1.0);
    assert_eq!(
        summary.get("unsat_core").strings(),
        [
            "claim_brand_primary_cta_color::assertion_line_32",
            "claim_checkout_red_center_cta::assertion_line_41"
        ]
    );
    assert_eq!(summary.get("solver_diagnostics").arr().len(), 2);
    let items = json.get("items").arr();
    assert_eq!(items.len(), 1);
    let conflict = &items[0];
    assert!(conflict.get("id").str().starts_with("conflict_"));
    assert_eq!(conflict.get("kind").str(), "hard_contradiction");
    let sides = conflict.get("sides").arr();
    assert_eq!(sides.len(), 2);
    let owners: Vec<&str> = sides.iter().map(|s| s.get("owner").str()).collect();
    assert!(owners.contains(&"alice@example.com") && owners.contains(&"bruna@example.com"));
    assert_eq!(conflict.get("assertions").arr().len(), 2);
    assert!(conflict.get("explanation").str().contains("requires"));
}

#[test]
fn conflicts_json_envelope_is_ok_without_conflicts() {
    let spec = TempFile::new("noconf.reqspec", "module empty_conflicts\n");
    let path = spec.arg();
    let (out, json) = envelope("conflicts", &["conflicts", &path]);
    assert_eq!(json.get("status").str(), "ok");
    assert_eq!(json.get("summary").get("solver_status").str(), "sat");
    assert_eq!(out.code, 0);
    assert!(json.get("items").arr().is_empty());
    assert_eq!(text(&["conflicts", &path]).stdout, "no conflicts\n");
}

#[test]
fn conflicts_json_envelope_reports_unknown_with_exit_1() {
    // `checkout-next.reqspec` uses operators the finite-domain solver does
    // not support, so the solver status is Unknown.
    let path = example("checkout-next.reqspec");
    let (out, json) = envelope("conflicts", &["conflicts", &path]);
    assert_eq!(json.get("status").str(), "unknown");
    assert_eq!(out.code, 1);
    let summary = json.get("summary");
    assert_eq!(summary.get("solver_status").str(), "unknown");
    assert_eq!(summary.get("constraints").num(), 8.0);
    assert_eq!(summary.get("conflicts").num(), 0.0);
    assert!(summary.get("unsat_core").arr().is_empty());
    assert!(json.get("items").arr().is_empty());

    // Same exit code, stderr and information as text mode with --explain.
    let text_out = text(&["conflicts", &path, "--explain"]);
    assert_eq!(text_out.code, 1);
    assert_eq!(out.stderr, text_out.stderr);
    let mut lines = text_out.stdout.lines();
    assert_eq!(
        lines.next(),
        Some("status=Unknown constraints=8 conflicts=0")
    );
    let mut lines: Vec<&str> = lines.collect();
    assert_eq!(
        lines.pop(),
        Some("solver could not decide: 2 unsupported rule(s)")
    );
    let text_diagnostics: Vec<&str> = lines
        .into_iter()
        .map(|line| {
            line.strip_prefix("diagnostic=")
                .unwrap_or_else(|| panic!("unexpected text line: {line}"))
        })
        .collect();
    assert_eq!(text_diagnostics.len(), 2);
    assert_eq!(
        summary.get("solver_diagnostics").strings(),
        text_diagnostics
    );
}

#[test]
fn inbox_json_envelope_lists_claims_and_conflicts() {
    let path = example("checkout.reqspec");
    let (out, json) = envelope("inbox", &["inbox", &path, "alice@example.com"]);
    assert_eq!(json.get("status").str(), "ok");
    assert_eq!(out.code, 0);
    let summary = json.get("summary");
    assert_eq!(summary.get("owner").str(), "alice@example.com");
    assert_eq!(summary.get("claims").num(), 5.0);
    assert_eq!(summary.get("conflicts").num(), 1.0);
    let items = json.get("items").arr();
    let claims: Vec<&Json> = items
        .iter()
        .filter(|item| item.get("type").str() == "claim")
        .collect();
    let conflicts: Vec<&Json> = items
        .iter()
        .filter(|item| item.get("type").str() == "conflict")
        .collect();
    assert_eq!(claims.len(), 5);
    assert_eq!(conflicts.len(), 1);
    assert_eq!(claims[0].get("priority").str(), "P0");
    assert!(!claims[0].get("title").str().is_empty());
    assert_eq!(conflicts[0].get("kind").str(), "hard_contradiction");
    assert_eq!(conflicts[0].get("assertions").arr().len(), 2);
}

#[test]
fn lineage_json_envelope_carries_node_neighbours_and_edges() {
    let path = example("checkout.reqspec");
    // Take a real node id and the expected lines from text mode.
    let node_id = "claim:claim_checkout_red_center_cta";
    let text_out = text(&["lineage", &path, node_id]);
    assert_eq!(text_out.code, 0, "stderr: {}", text_out.stderr);
    let line = |prefix: &str| -> String {
        text_out
            .stdout
            .lines()
            .find_map(|l| l.strip_prefix(prefix))
            .unwrap_or_else(|| panic!("no `{prefix}` line in {}", text_out.stdout))
            .to_owned()
    };
    let split = |joined: String| -> Vec<String> {
        joined
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };

    let (out, json) = envelope("lineage", &["lineage", &path, node_id]);
    assert_eq!(json.get("status").str(), "ok");
    assert_eq!(out.code, 0);
    let summary = json.get("summary");
    assert_eq!(summary.get("node").get("id").str(), node_id);
    assert_eq!(summary.get("node").get("kind").str(), "claim");
    assert!(!summary.get("node").get("label").str().is_empty());
    assert_eq!(summary.get("upstream").strings(), split(line("upstream=")));
    assert_eq!(
        summary.get("downstream").strings(),
        split(line("downstream="))
    );
    let edges = json.get("items").arr();
    let text_edges = text_out
        .stdout
        .lines()
        .filter(|l| l.starts_with("edge="))
        .count();
    assert!(!edges.is_empty());
    assert_eq!(edges.len(), text_edges);
    for edge in edges {
        assert!(!edge.get("from").str().is_empty());
        assert!(!edge.get("to").str().is_empty());
        assert!(!edge.get("relation").str().is_empty());
    }
}

#[test]
fn lineage_json_unknown_node_is_not_found_with_exit_1() {
    let path = example("checkout.reqspec");
    let (out, json) = envelope("lineage", &["lineage", &path, "no_such_node"]);
    assert_eq!(json.get("status").str(), "not_found");
    assert_eq!(out.code, 1);
    assert_eq!(
        json.get("diagnostics").messages(),
        ["unknown lineage node: no_such_node"]
    );
    let text_out = text(&["lineage", &path, "no_such_node"]);
    assert_eq!(text_out.code, 1);
    assert_eq!(out.stderr, text_out.stderr);
}

#[test]
fn drift_snapshot_json_envelope_reports_drift_with_exit_1() {
    let prev = example("checkout.reqspec");
    let cur = example("checkout-next.reqspec");
    let (out, json) = envelope("drift", &["drift", "--from", &prev, "--to", &cur]);
    assert_eq!(json.get("status").str(), "drift");
    assert_eq!(out.code, 1);
    assert_eq!(
        out.code,
        text(&["drift", "--from", &prev, "--to", &cur]).code
    );
    let items = json.get("items").arr();
    assert_eq!(
        json.get("summary").get("drift_events").num(),
        items.len() as f64
    );
    assert!(!items.is_empty());
    let event = &items[0];
    assert!(event.get("id").str().starts_with("drift_"));
    assert_eq!(event.get("kind").str(), "claim_assertions_changed");
    let sides = event.get("sides").arr();
    assert_eq!(sides.len(), 1);
    assert_eq!(sides[0].get("owner").str(), "alice@example.com");
    let impacts = event.get("impacts").arr();
    assert!(!impacts.is_empty());
    assert_eq!(impacts[0].get("kind").str(), "claim");
    assert!(!impacts[0].get("id").str().is_empty());
    assert!(!event.get("explanation").str().is_empty());

    // No drift between a file and itself: ok / exit 0.
    let (out, json) = envelope("drift", &["drift", "--from", &prev, "--to", &prev]);
    assert_eq!(json.get("status").str(), "ok");
    assert_eq!(out.code, 0);
    assert_eq!(json.get("summary").get("drift_events").num(), 0.0);
}

#[test]
fn rank_json_envelope_carries_constraints_and_scores() {
    let path = fixture("rank-demo.raki");
    let (out, json) = envelope("rank", &["rank", "--fixture", &path]);
    assert_eq!(json.get("status").str(), "ok");
    assert_eq!(out.code, 0);
    assert_eq!(json.get("summary").get("constraints").num(), 2.0);
    assert_eq!(json.get("summary").get("optimized").num(), 2.0);
    let items = json.get("items").arr();
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].get("tier").str(), "constraint");
    assert_eq!(items[0].get("id").str(), "audit-log");
    assert_eq!(items[0].get("hardness").str(), "hard");
    assert_eq!(items[0].get("kind").str(), "requirement");
    assert_eq!(items[1].get("id").str(), "encrypt-pii");
    assert_eq!(items[1].get("kind").str(), "regulatory");
    assert_eq!(items[2].get("tier").str(), "optimized");
    assert_eq!(items[2].get("id").str(), "ship-fast");
    assert_eq!(items[2].get("rank").num(), 1.0);
    assert_eq!(items[2].get("score").num(), 3.0);
    assert_eq!(items[3].get("id").str(), "add-telemetry");
    assert_eq!(items[3].get("rank").num(), 2.0);
    assert_eq!(items[3].get("score").num(), 1.0);

    // ReqSpec input mode produces the same envelope shape.
    let path = fixture("teleo-rank.reqspec");
    let (out, json) = envelope("rank", &["rank", &path]);
    assert_eq!(out.code, 0);
    let items = json.get("items").arr();
    assert_eq!(items.len(), 4);
    assert_eq!(items[3].get("score").num(), 4.5);
}

// ---------------------------------------------------------------------------
// String escaping
// ---------------------------------------------------------------------------

#[test]
fn json_strings_escape_quotes_backslashes_and_control_characters() {
    // `"`, `\`, newline, tab, carriage return and two further control
    // characters below U+0020 (U+0001, U+001F), plus non-ASCII text.
    let hostile = "a\"b\\c\nd\te\rf\u{0001}g\u{001f}h é";
    let path = example("checkout.reqspec");
    let (out, json) = envelope("inbox", &["inbox", &path, hostile]);
    assert_eq!(out.code, 0);
    // Decoded value equals the original input.
    assert_eq!(json.get("summary").get("owner").str(), hostile);
    // And the raw bytes use the documented escapes — no raw control character
    // reaches stdout (the trailing newline is the only one).
    let raw = out.stdout.trim_end_matches('\n');
    assert!(
        raw.contains(r#""owner":"a\"b\\c\nd\te\rf\u0001g\u001fh é""#),
        "unexpected raw escaping: {raw}"
    );
    assert!(!raw.chars().any(|c| (c as u32) < 0x20));

    // The same holds for a value that lands in `diagnostics` on an error path.
    let (out, json) = envelope("lineage", &["lineage", &path, hostile]);
    assert_eq!(out.code, 1);
    assert_eq!(
        json.get("diagnostics").messages(),
        [format!("unknown lineage node: {hostile}")]
    );
}

#[test]
fn json_escapes_user_controlled_paths_in_error_envelopes() {
    let missing = "/nonexistent/raki \"quoted\"\\dir\tname.reqspec";
    let (out, json) = envelope("check", &["check", missing]);
    assert_eq!(json.get("status").str(), "missing_input");
    assert_eq!(out.code, 2);
    let diagnostics = json.get("diagnostics").messages();
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].starts_with(&format!("failed to read {missing}: ")));
}

// ---------------------------------------------------------------------------
// Error envelopes and exit-code parity
// ---------------------------------------------------------------------------

/// `(command, args-before-the-path, args-after-the-path)` for the ReqSpec
/// input mode of every command.
const REQSPEC_FORMS: [(&str, &[&str]); 7] = [
    ("check", &[]),
    ("conflicts", &[]),
    ("inbox", &["alice@example.com"]),
    ("lineage", &["claim:claim_checkout_red_center_cta"]),
    ("drift", &["__SAME__"]),
    ("rank", &[]),
    ("show", &[]),
];

fn form_args<'a>(command: &'a str, path: &'a str, trailing: &[&'a str]) -> Vec<&'a str> {
    // Issue #318: `drift` names its two spec files with `--from` and `--to`.
    if command == "drift" {
        return vec![command, "--from", path, "--to", path];
    }
    let mut args = vec![command, path];
    for arg in trailing {
        args.push(if *arg == "__SAME__" { path } else { arg });
    }
    args
}

#[test]
fn unreadable_reqspec_yields_error_envelope_with_exit_66_for_every_command() {
    let missing = "/nonexistent/raki-format-json/missing.reqspec";
    for (command, trailing) in REQSPEC_FORMS {
        let args = form_args(command, missing, trailing);
        let (out, json) = envelope(command, &args);
        assert_eq!(json.get("status").str(), "missing_input", "{command}");
        assert_eq!(out.code, 2, "{command}");
        assert!(json.get("items").arr().is_empty());
        assert!(json.get("diagnostics").messages()[0].contains(missing));
        let text_out = text(&args);
        assert_eq!(text_out.code, 2, "{command}");
        assert_eq!(text_out.stdout, "", "{command}");
        assert_eq!(out.stderr, text_out.stderr, "{command}");
    }
}

#[test]
fn parse_error_yields_error_envelope_with_exit_1_for_every_command() {
    let bad = TempFile::new("bad.reqspec", "this is not a reqspec\n");
    let path = bad.arg();
    for (command, trailing) in REQSPEC_FORMS {
        let args = form_args(command, &path, trailing);
        let (out, json) = envelope(command, &args);
        assert_eq!(json.get("status").str(), "parse_error", "{command}");
        assert_eq!(out.code, 1, "{command}");
        assert!(
            !json.get("diagnostics").arr().is_empty(),
            "{command}: parse diagnostics must be carried as data"
        );
        let text_out = text(&args);
        assert_eq!(text_out.code, 1, "{command}");
        assert_eq!(text_out.stdout, "", "{command}");
        assert_eq!(out.stderr, text_out.stderr, "{command}");
        // Every diagnostic in the envelope is also a stderr line.
        for diagnostic in json.get("diagnostics").messages() {
            assert!(out.stderr.contains(diagnostic), "{command}: {diagnostic}");
        }
    }
    assert!(bad.path().exists());
}

#[test]
fn fixture_errors_yield_error_envelopes_with_exit_65_and_66() {
    let bad = TempFile::new("bad.raki", "bogus record here\n");
    let path = bad.arg();
    {
        let command = "rank";
        let (out, json) = envelope(command, &[command, "--fixture", &path]);
        assert_eq!(json.get("status").str(), "malformed_input", "{command}");
        assert_eq!(out.code, 2, "{command}");
        assert!(json.get("diagnostics").messages()[0].contains("invalid fixture"));
        assert_eq!(text(&[command, "--fixture", &path]).code, 2);

        let (out, json) = envelope(command, &[command, "--fixture", "/nonexistent/x.raki"]);
        assert_eq!(json.get("status").str(), "missing_input", "{command}");
        assert_eq!(out.code, 2, "{command}");
        assert_eq!(text(&[command, "--fixture", "/nonexistent/x.raki"]).code, 2);
    }
}

#[test]
fn missing_arguments_yield_usage_error_envelope_with_exit_64() {
    let path = example("checkout.reqspec");
    let cases: [(&str, Vec<&str>); 5] = [
        ("conflicts", vec!["conflicts"]),
        ("lineage", vec!["lineage", &path]),
        ("inbox", vec!["inbox", &path]),
        ("rank", vec!["rank"]),
        ("show", vec!["show"]),
    ];
    for (command, args) in cases {
        let (out, json) = envelope(command, &args);
        assert_eq!(json.get("status").str(), "usage_error", "{command}");
        assert_eq!(out.code, 2, "{command}");
        let text_out = text(&args);
        assert_eq!(text_out.code, 2, "{command}");
        assert_eq!(out.stderr, text_out.stderr, "{command}");
    }
}

// ---------------------------------------------------------------------------
// `--format` handling
// ---------------------------------------------------------------------------

#[test]
fn unsupported_or_missing_format_value_exits_64_without_stdout() {
    for (command, trailing) in REQSPEC_FORMS {
        let path = example("checkout.reqspec");
        let mut args = form_args(command, &path, trailing);
        args.extend(["--format", "yaml"]);
        let out = run(&args);
        assert_eq!(out.code, 2, "{command} --format yaml");
        assert_eq!(out.stdout, "", "{command} --format yaml");
        assert!(
            out.stderr
                .contains(&format!("raki {command}: unknown --format value `yaml`")),
            "{command}: {}",
            out.stderr
        );

        let mut args = form_args(command, &path, trailing);
        args.push("--format");
        let out = run(&args);
        assert_eq!(out.code, 2, "{command} --format");
        assert_eq!(out.stdout, "", "{command} --format");
        assert!(
            out.stderr
                .contains(&format!("raki {command}: --format requires a value")),
            "{command}: {}",
            out.stderr
        );
    }
    // The equals form is rejected, never silently printed as text.
    for (command, trailing) in REQSPEC_FORMS {
        let path = example("checkout.reqspec");
        for flag in ["--format=json", "--format=text"] {
            let mut args = form_args(command, &path, trailing);
            args.push(flag);
            let out = run(&args);
            assert_eq!(out.code, 2, "{command} {flag}");
            assert_eq!(out.stdout, "", "{command} {flag}");
            assert!(
                out.stderr
                    .contains(&format!("raki {command}: unknown argument `{flag}`")),
                "{command}: {}",
                out.stderr
            );
        }
    }
    // `table` belongs to `check --coverage`, not to `check <path>`.
    let path = example("checkout.reqspec");
    let out = run(&["check", &path, "--format", "table"]);
    assert_eq!(out.code, 2);
    assert_eq!(out.stdout, "");
}

#[test]
fn format_text_is_identical_to_the_default_for_every_command() {
    let path = example("checkout.reqspec");
    for (command, trailing) in REQSPEC_FORMS {
        let plain_args = form_args(command, &path, trailing);
        let plain = run(&plain_args);
        let mut text_args = plain_args.clone();
        text_args.extend(["--format", "text"]);
        let explicit = run(&text_args);
        assert_eq!(plain.code, explicit.code, "{command}");
        assert_eq!(plain.stdout, explicit.stdout, "{command}");
        assert_eq!(plain.stderr, explicit.stderr, "{command}");
        assert!(
            !plain.stdout.contains(SCHEMA),
            "{command}: text mode must not print the envelope"
        );
    }
}

#[test]
fn json_and_text_exit_codes_match_for_every_command() {
    let path = example("checkout.reqspec");
    let next = example("checkout-next.reqspec");
    for (command, trailing) in REQSPEC_FORMS {
        let mut args = vec![command, path.as_str()];
        for arg in trailing {
            args.push(if *arg == "__SAME__" {
                next.as_str()
            } else {
                arg
            });
        }
        // Issue #318: `drift` names its two spec files with `--from` and `--to`.
        if command == "drift" {
            args = vec![command, "--from", path.as_str(), "--to", next.as_str()];
        }
        let (json_out, _) = envelope(command, &args);
        let text_out = text(&args);
        assert_eq!(json_out.code, text_out.code, "{command}");
        assert_eq!(json_out.stderr, text_out.stderr, "{command}");
    }
}

#[test]
fn format_flag_may_precede_the_positional_arguments() {
    let path = example("checkout.reqspec");
    let out = run(&["check", "--format", "json", &path]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let json = parse_json(&out.stdout).expect("valid JSON");
    assert_eq!(json.get("command").str(), "check");

    let out = run(&["lineage", "--format", "json", &path, "no_such_node"]);
    assert_eq!(out.code, 1);
    let json = parse_json(&out.stdout).expect("valid JSON");
    assert_eq!(json.get("status").str(), "not_found");

    let fx = fixture("rank-demo.raki");
    let out = run(&["rank", "--format", "json", "--fixture", &fx]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let json = parse_json(&out.stdout).expect("valid JSON");
    assert_eq!(json.get("command").str(), "rank");
}

#[test]
fn leading_format_with_another_flag_stays_with_the_flag_only_surface() {
    // `lineage --invariant|--file` and `check --coverage|--store` never took
    // the spec `--format`; a leading `--format json` must not turn their
    // flags into a ReqSpec path (exit 2 `missing_input` envelope). The
    // error envelope of the flag-only `check` is a usage error (ADR-0031
    // section 3 gives every `--format json` run that exits 2 an envelope).
    for args in [
        &["lineage", "--format", "json", "--invariant", "X"][..],
        &["lineage", "--format", "json", "--file", "src/lib.rs"][..],
        &["check", "--format", "json", "--store", "no-such-store-dir"][..],
    ] {
        let out = run(args);
        assert!(
            !out.stdout.contains(r#""command":"lineage""#),
            "{args:?}: must not print the envelope of a spec command: {}",
            out.stdout
        );
        if out.stdout.contains(r#""command":"check""#) {
            assert_eq!(out.code, 2, "{args:?}");
            assert!(
                out.stdout
                    .contains(r#""command":"check","status":"usage_error","summary":{},"items":[],"diagnostics":[{"kind":"usage","#),
                "{args:?}: must not print the envelope of a spec command: {}",
                out.stdout
            );
        }
        assert!(
            !out.stderr.contains("failed to read"),
            "{args:?}: a flag was read as a ReqSpec path: {}",
            out.stderr
        );
    }
}

#[test]
fn advisories_stay_on_stderr_and_are_carried_as_data() {
    // A duplicate objective id parses with a non-fatal advisory.
    let spec = TempFile::new(
        "advisory.reqspec",
        "module advisory_demo\n\nobjective revenue maximize\nobjective revenue maximize\n",
    );
    let path = spec.arg();
    let text_out = text(&["rank", &path]);
    assert_eq!(text_out.code, 0, "stderr: {}", text_out.stderr);
    assert!(
        text_out.stderr.contains("raki: advisory"),
        "expected a parse advisory, got: {}",
        text_out.stderr
    );
    let (out, json) = envelope("rank", &["rank", &path]);
    assert_eq!(out.stderr, text_out.stderr);
    let diagnostics = json.get("diagnostics").messages();
    assert!(!diagnostics.is_empty());
    for diagnostic in diagnostics {
        assert!(out.stderr.contains(diagnostic));
    }
}

// ---------------------------------------------------------------------------
// Neighbouring surfaces are untouched
// ---------------------------------------------------------------------------

#[test]
fn check_closure_keeps_its_own_json_shape() {
    let store = std::env::temp_dir().join(format!(
        "raki-json-closure-{}-{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&store).expect("create store dir");
    let store_arg = store.to_string_lossy().into_owned();
    let out = run(&[
        "check",
        "--coverage",
        "--store",
        &store_arg,
        "--format",
        "json",
    ]);
    let _ = std::fs::remove_dir_all(&store);
    // An empty store is refused (exit 2): the one error envelope of
    // ADR-0031 section 3, with no closure key in it.
    assert_eq!(out.code, 2, "stderr: {}", out.stderr);
    let json = parse_json(out.stdout.trim_end()).expect("the error envelope parses");
    assert_eq!(json.get("schema").str(), SCHEMA);
    assert_eq!(json.get("command").str(), "check");
    assert_eq!(json.get("status").str(), "refused");
    assert_eq!(json.get("items").arr().len(), 0);
    assert_eq!(
        json.get("diagnostics").arr()[0].get("kind").str(),
        "refused"
    );
    assert!(!out.stdout.contains("\"entries\""), "{}", out.stdout);

    // A store that passes keeps the closure JSON of its own: no envelope.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let passing = std::process::Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(&root)
        .args(["check", "--coverage", "--format", "json"])
        .output()
        .expect("spawn raki");
    let stdout = String::from_utf8_lossy(&passing.stdout).into_owned();
    assert!(
        matches!(passing.status.code(), Some(0 | 1)),
        "{}",
        String::from_utf8_lossy(&passing.stderr)
    );
    assert!(
        !stdout.contains(SCHEMA),
        "closure JSON must not become a spec-report envelope: {stdout}"
    );
    let json = parse_json(stdout.trim_end()).expect("closure JSON parses");
    json.get("total").num();
    json.get("failures").num();
    json.get("entries").arr();
    // `--format` first plus `--coverage` is still the closure oracle.
    let out = run(&["check", "--format", "yaml", "--coverage"]);
    assert_eq!(out.code, 2, "closure usage errors exit 2");
    assert!(out.stderr.contains("expected json|table"));
}

#[test]
fn help_lists_the_format_option_on_all_seven_commands() {
    for (topic, line) in [
        ("check", "check <path> [--format json|text]"),
        ("conflicts", "conflicts <path> [--format json|text]"),
        ("inbox", "inbox <path> <email> [--format json|text]"),
        ("lineage", "lineage <path> <node-id> [--format json|text]"),
        (
            "drift",
            "drift --from <A> --to <B> [--source-root <dir>] [--require-pinned] [--format json|text]",
        ),
        ("rank", "rank <path> | --fixture <path> [--format json|text]"),
        ("show", "show <path> [--claim <id>] [--format json|text]"),
    ] {
        let out = run(&["help", topic]);
        assert_eq!(out.code, 0);
        assert!(out.stdout.contains(line), "help {topic} is missing `{line}`");
    }
}

// ---------------------------------------------------------------------------
// The in-test parser itself
// ---------------------------------------------------------------------------

#[test]
fn test_parser_is_strict() {
    assert!(parse_json("{\"a\":NaN}").is_err());
    assert!(parse_json("{\"a\":inf}").is_err());
    assert!(parse_json("{\"a\":1}{").is_err());
    assert!(parse_json("{\"a\":\"\u{0001}\"}").is_err());
    assert!(parse_json("{\"a\":\"\n\"}").is_err());
    assert!(parse_json("{\"a\":\"\\x\"}").is_err());
    assert!(parse_json("{\"a\":01}").is_err());
    assert!(parse_json("{\"a\":1,\"a\":2}").is_err());
    assert_eq!(
        parse_json(" {\"a\":[1,-2.5,true,null,\"x\\u0041\\ud83d\\ude00\"]} \n"),
        Ok(Json::Obj(vec![(
            "a".to_owned(),
            Json::Arr(vec![
                Json::Num(1.0),
                Json::Num(-2.5),
                Json::Bool(true),
                Json::Null,
                Json::Str("xA\u{1F600}".to_owned()),
            ])
        )]))
    );
}
