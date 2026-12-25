//! Process tests for `raki propose <spec> --claims <file|->` (issue #52):
//! the agent "try before write".
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! and checks the text output or the `raki.spec-report.v1` envelope
//! documented in `docs/reference/cli.md`. Same style as `format_json.rs`
//! (whose dependency-free JSON parser is repeated here): no external test
//! crates, inputs located via `env!("CARGO_MANIFEST_DIR")`.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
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

/// The statuses `raki propose` can report, with their exit codes.
const STATUSES: [(&str, i32); 5] = [
    ("ok", 0),
    ("conflicts", 1),
    ("parse_error", 1),
    ("missing_input", 2),
    ("usage_error", 2),
];

/// The seven envelope keys, in the documented order.
const ENVELOPE_KEYS: [&str; 6] = [
    "schema",
    "command",
    "status",
    "summary",
    "items",
    "diagnostics",
];

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>`, optionally in `cwd` and with `stdin` piped in.
fn run_in(cwd: Option<&Path>, args: &[&str], stdin: Option<&str>) -> Run {
    let mut command = raki_env::command();
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().expect("spawn raki");
    if let Some(text) = stdin {
        // Dropping the handle closes the pipe so `raki` sees end-of-input.
        // A write error means `raki` exited before reading (an early error
        // path); the exit code asserted by the caller covers that.
        let mut pipe = child.stdin.take().expect("stdin is piped");
        let _ = pipe.write_all(text.as_bytes());
    }
    let output = child.wait_with_output().expect("wait for raki");
    Run {
        code: output.status.code().expect("raki exited with a code"),
        stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    }
}

fn run(args: &[&str]) -> Run {
    run_in(None, args, None)
}

fn checkout() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("examples")
        .join("checkout.reqspec")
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

fn temp_path(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("raki-propose-{tag}-{pid}-{nanos}-{seq}"))
}

/// RAII guard for one temp input file, removed on drop.
struct TempFile(PathBuf);

impl TempFile {
    fn new(tag: &str, contents: &str) -> Self {
        let path = temp_path(tag);
        std::fs::write(&path, contents).expect("write temp file");
        TempFile(path)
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

/// RAII guard for one temp directory, removed (recursively) on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = temp_path(tag);
        std::fs::create_dir_all(&path).expect("create temp dir");
        TempDir(path)
    }

    /// Sorted names of the directory's entries.
    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .expect("read temp dir")
            .map(|entry| {
                entry
                    .expect("dir entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Check everything every `propose` envelope must satisfy and return it
/// parsed: stdout is exactly one newline-terminated line holding one JSON
/// object with the six keys in the documented order, `command` is
/// `propose`, the status is one `propose` can report, and the process exit
/// code is the code that status maps to.
fn checked_envelope(out: &Run) -> Json {
    assert!(
        out.stdout.ends_with('\n') && out.stdout.trim_end_matches('\n').lines().count() == 1,
        "stdout must be exactly one line, got: {:?}",
        out.stdout
    );
    let json = parse_json(&out.stdout)
        .unwrap_or_else(|err| panic!("stdout is not valid JSON ({err}): {}", out.stdout));
    let Json::Obj(fields) = &json else {
        panic!("envelope must be an object");
    };
    let keys: Vec<&str> = fields.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(keys, ENVELOPE_KEYS, "envelope key order");
    assert_eq!(json.get("schema").str(), SCHEMA);
    assert_eq!(json.get("command").str(), "propose");
    let status = json.get("status").str();
    let expected_code = STATUSES
        .iter()
        .find(|(name, _)| *name == status)
        .map(|(_, code)| *code)
        .unwrap_or_else(|| panic!("status `{status}` is not a propose status"));
    assert_eq!(
        out.code, expected_code,
        "exit code must match status `{status}`; stderr: {}",
        out.stderr
    );
    assert!(matches!(json.get("summary"), Json::Obj(_)));
    json.get("items").arr();
    json.get("diagnostics").messages();
    json
}

/// `raki propose <spec> --claims <fragment> --format json`, checked.
fn propose_json(spec: &str, fragment: &str) -> (Run, Json) {
    let out = run(&["propose", spec, "--claims", fragment, "--format", "json"]);
    let json = checked_envelope(&out);
    (out, json)
}

// ---------------------------------------------------------------------------
// Fragments. None has a `module` line; all use aliases the spec declares.
// ---------------------------------------------------------------------------

/// Against `checkout.reqspec`: contradicts nothing.
const CLEAN_FRAGMENT: &str = "\
# a candidate claim
requirement checkout_cart_badge
  owner alice
  priority P2
  source product_note
{
  subject checkout.cart_badge
  must design_ui.radius == design_ui.Radius.small
}
";

/// Against `checkout.reqspec`: a third CTA colour, contradicting both
/// `brand_primary_cta_color` (bruna, P0) and `checkout_red_center_cta`
/// (alice, P1).
const CONFLICTING_FRAGMENT: &str = "\
requirement checkout_blue_cta
  owner alice
  priority P2
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.blue_500
}
";

/// Against `conflict-priority-winner.reqspec`: loses to the P0 claim and ties
/// (P1 vs P1) with `cta_red_center`.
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

/// Against `checkout.reqspec`: two claims that contradict each other on a
/// subject no spec claim touches (P1 beats P2).
const SELF_CONFLICTING_FRAGMENT: &str = "\
requirement badge_small
  owner alice
  priority P1
  source product_note
{
  subject checkout.cart_badge
  must design_ui.radius == design_ui.Radius.small
}
requirement badge_large
  owner alice
  priority P2
  source product_note
{
  subject checkout.cart_badge
  must design_ui.radius == design_ui.Radius.large
}
";

/// A spec that parses (and has no conflict) although its last claim block,
/// 12 lines in, has no closing `}`.
const OPEN_BLOCK_SPEC: &str = "\
module m
person al {
  email = \"al@example.com\"
}
priority P0 = 0
requirement a
  owner al
  priority P0
  status proposed
{
  subject s.t
  must x.y == 1
";

/// A spec that parses although it ends in a claim header, 9 lines in, before
/// the `{` that opens the claim body.
const OPEN_HEADER_SPEC: &str = "\
module m
person al {
  email = \"al@example.com\"
}
priority P0 = 0
requirement a
  owner al
  priority P0
  status proposed
";

/// Against `OPEN_HEADER_SPEC`: would be taken as the body of its `claim_a`.
const BODY_FRAGMENT: &str = "\
{
  subject s.t
  must x.y == 1
}
";

/// Against `OPEN_BLOCK_SPEC` once closed: contradicts `claim_a`.
const CLOSED_CLAIM_FRAGMENT: &str = "\
requirement b
  owner al
  priority P0
  status proposed
{
  subject s.t
  must x.y == 2
}
";

/// Syntax error on fragment line 8 (a comment and a blank line come first so
/// the line number is not trivially 1), unknown owner on the header, line 3.
const BROKEN_FRAGMENT: &str = "\
# broken on purpose

requirement broken_one
  owner nobody
  priority P2
{
  subject checkout.thing
  this is not a statement
}
";

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn clean_fragment_is_ok_and_ignores_conflicts_the_spec_already_has() {
    let spec = checkout();
    // The spec has a conflict of its own, without any fragment.
    assert_eq!(run(&["conflicts", &spec]).code, 1);

    let fragment = TempFile::new("clean", CLEAN_FRAGMENT);
    let (out, json) = propose_json(&spec, &fragment.arg());
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(json.get("status").str(), "ok");
    let summary = json.get("summary");
    assert_eq!(summary.get("module").str(), "checkout");
    assert_eq!(
        summary.get("proposed_claims").strings(),
        ["claim_checkout_cart_badge"]
    );
    assert_eq!(summary.get("conflicts").num(), 0.0);
    assert_eq!(summary.get("resolved").num(), 0.0);
    assert_eq!(summary.get("escalated").num(), 0.0);
    assert_eq!(summary.get("existing_conflicts").num(), 1.0);
    assert!(json.get("items").arr().is_empty());
    // Issue #150 / ADR-0027: the fragment is about a subject and an
    // attribute the spec does not have yet, which the name check reports.
    // The status and the exit code stay.
    assert_eq!(
        json.get("diagnostics").messages(),
        [
            "name warning: claim=claim_checkout_cart_badge kind=unknown_entity \
             name=checkout.cart_badge: subject `checkout.cart_badge` is the subject of no \
             claim of the spec",
            "name warning: claim=claim_checkout_cart_badge kind=unknown_attribute \
             name=design_ui.radius: attribute `design_ui.radius` is used by no claim of the \
             spec",
        ]
    );

    // Text is the default and carries the same facts.
    let text = run(&["propose", &spec, "--claims", &fragment.arg()]);
    assert_eq!(text.code, 0, "stderr: {}", text.stderr);
    assert_eq!(
        text.stdout,
        "proposed: module=checkout claims=claim_checkout_cart_badge\n\
         ok: introduced=0 resolved=0 escalated=0 existing=1\n"
    );
    let explicit = run(&[
        "propose",
        &spec,
        "--claims",
        &fragment.arg(),
        "--format",
        "text",
    ]);
    assert_eq!(explicit.stdout, text.stdout);
    assert_eq!(explicit.code, text.code);
}

#[test]
fn fragment_option_may_precede_the_spec_path() {
    let spec = checkout();
    let fragment = TempFile::new("order", CLEAN_FRAGMENT);
    let after = run(&["propose", &spec, "--claims", &fragment.arg()]);
    let before = run(&["propose", "--claims", &fragment.arg(), &spec]);
    assert_eq!(before.code, 0, "stderr: {}", before.stderr);
    assert_eq!(before.stdout, after.stdout);
    let json_first = run(&[
        "propose",
        "--format",
        "json",
        "--claims",
        &fragment.arg(),
        &spec,
    ]);
    assert_eq!(checked_envelope(&json_first).get("status").str(), "ok");
}

#[test]
fn fragment_parse_error_reports_fragment_relative_lines() {
    let spec = checkout();
    let fragment = TempFile::new("broken", BROKEN_FRAGMENT);
    let (out, json) = propose_json(&spec, &fragment.arg());
    assert_eq!(out.code, 1);
    assert_eq!(json.get("status").str(), "parse_error");
    assert!(matches!(json.get("summary"), Json::Obj(fields) if fields.is_empty()));
    assert!(json.get("items").arr().is_empty());
    let diagnostics = json.get("diagnostics").messages();
    assert_eq!(
        diagnostics,
        [
            "line 8: unexpected claim body statement: this is not a statement",
            "line 3: unknown owner alias \"nobody\"",
        ]
    );
    // Every line is a line of the fragment (9 lines), never of the spec or of
    // the spec+fragment concatenation (the spec alone has 79 lines).
    for diagnostic in &diagnostics {
        let number: usize = diagnostic
            .strip_prefix("line ")
            .and_then(|rest| rest.split_once(": "))
            .map(|(number, _)| number.parse().expect("line number"))
            .unwrap_or_else(|| panic!("not in `line N: message` form: {diagnostic}"));
        assert!((1..=BROKEN_FRAGMENT.lines().count()).contains(&number));
    }
    // The same lines are on stderr, in JSON mode and in text mode.
    for diagnostic in &diagnostics {
        assert!(
            out.stderr.lines().any(|line| line == *diagnostic),
            "stderr must carry `{diagnostic}`: {}",
            out.stderr
        );
    }
    let text = run(&["propose", &spec, "--claims", &fragment.arg()]);
    assert_eq!(text.code, 1);
    assert_eq!(text.stdout, "");
    assert_eq!(text.stderr, out.stderr);
    assert!(text.stderr.starts_with("invalid ReqSpec claims file: "));
}

#[test]
fn fragment_with_its_own_module_line_or_a_taken_claim_id_is_a_parse_error() {
    let spec = checkout();
    let with_module = TempFile::new("module", &format!("module checkout\n{CLEAN_FRAGMENT}"));
    let (_, json) = propose_json(&spec, &with_module.arg());
    assert_eq!(json.get("status").str(), "parse_error");
    assert_eq!(
        json.get("diagnostics").messages(),
        ["line 1: duplicate module declaration"]
    );

    // `checkout_red_center_cta` is a claim of the spec; the header is on
    // fragment line 2.
    let taken = TempFile::new(
        "taken",
        "\nrequirement checkout_red_center_cta\n  owner alice\n  priority P3\n  \
         source product_note\n{\n  subject checkout.other\n  \
         must design_ui.radius == design_ui.Radius.small\n}\n",
    );
    let (out, json) = propose_json(&spec, &taken.arg());
    assert_eq!(out.code, 1);
    assert_eq!(json.get("status").str(), "parse_error");
    assert_eq!(
        json.get("diagnostics").messages(),
        ["line 2: claim id `claim_checkout_red_center_cta` is already declared in the spec"]
    );
}

#[test]
fn conflicting_fragment_names_the_other_claims_and_their_owners() {
    let spec = checkout();
    let fragment = TempFile::new("conflict", CONFLICTING_FRAGMENT);
    let (out, json) = propose_json(&spec, &fragment.arg());
    assert_eq!(out.code, 1);
    assert_eq!(json.get("status").str(), "conflicts");
    let summary = json.get("summary");
    assert_eq!(
        summary.get("proposed_claims").strings(),
        ["claim_checkout_blue_cta"]
    );
    assert_eq!(summary.get("conflicts").num(), 2.0);
    assert_eq!(summary.get("resolved").num(), 2.0);
    assert_eq!(summary.get("escalated").num(), 0.0);
    // The spec's own brand-vs-red conflict is counted, not listed.
    assert_eq!(summary.get("existing_conflicts").num(), 1.0);

    let items = json.get("items").arr();
    assert_eq!(items.len(), 2);
    let mut others: Vec<(String, String)> = Vec::new();
    for item in items {
        assert!(item.get("id").str().starts_with("conflict_"));
        assert_eq!(item.get("kind").str(), "hard_contradiction");
        assert_eq!(
            item.get("proposed_claims").strings(),
            ["claim_checkout_blue_cta"]
        );
        let other_claims = item.get("other_claims").arr();
        assert_eq!(other_claims.len(), 1);
        let other = other_claims[0].get("id").str();
        others.push((
            other.to_owned(),
            other_claims[0].get("owner").str().to_owned(),
        ));
        // Resolve outcome: the P2 fragment claim loses to P0 and to P1.
        assert_eq!(item.get("outcome").str(), "resolved");
        assert_eq!(item.get("winner").str(), other);
        assert_eq!(item.get("losers").strings(), ["claim_checkout_blue_cta"]);
        assert_eq!(item.get("basis").str(), "higher_priority");
        assert_eq!(item.get("sides").arr().len(), 2);
        assert!(!item.get("explanation").str().is_empty());
        assert_eq!(item.get("assertions").arr().len(), 2);
    }
    others.sort();
    assert_eq!(
        others,
        [
            (
                "claim_brand_primary_cta_color".to_owned(),
                "bruna@example.com".to_owned()
            ),
            (
                "claim_checkout_red_center_cta".to_owned(),
                "alice@example.com".to_owned()
            ),
        ]
    );

    // Text mode: same exit code, one line per introduced conflict.
    let text = run(&["propose", &spec, "--claims", &fragment.arg()]);
    assert_eq!(text.code, 1);
    let lines: Vec<&str> = text.stdout.lines().collect();
    assert_eq!(lines.len(), 4, "stdout: {}", text.stdout);
    assert_eq!(
        lines[0],
        "proposed: module=checkout claims=claim_checkout_blue_cta"
    );
    assert!(lines[1..3].iter().any(|line| {
        line.starts_with("conflict conflict_")
            && line.contains(" [hard_contradiction] proposed=claim_checkout_blue_cta ")
            && line.contains("others=claim_brand_primary_cta_color(owner=bruna@example.com) ")
            && line.ends_with(
                "RESOLVED winner=claim_brand_primary_cta_color \
                 losers=claim_checkout_blue_cta basis=higher_priority",
            )
    }));
    assert!(lines[1..3].iter().any(|line| {
        line.contains("others=claim_checkout_red_center_cta(owner=alice@example.com) ")
    }));
    assert_eq!(
        lines[3],
        "conflicts: introduced=2 resolved=2 escalated=0 existing=1"
    );
}

#[test]
fn fragment_that_contradicts_itself_has_no_other_claims() {
    // Two fragment claims contradict each other on a subject the spec says
    // nothing about: the conflict has no spec claim in it.
    let spec = checkout();
    let fragment = TempFile::new("self-conflict", SELF_CONFLICTING_FRAGMENT);
    let (out, json) = propose_json(&spec, &fragment.arg());
    assert_eq!(out.code, 1, "stderr: {}", out.stderr);
    assert_eq!(json.get("status").str(), "conflicts");
    let summary = json.get("summary");
    assert_eq!(
        summary.get("proposed_claims").strings(),
        ["claim_badge_small", "claim_badge_large"]
    );
    assert_eq!(summary.get("conflicts").num(), 1.0);
    assert_eq!(summary.get("resolved").num(), 1.0);
    assert_eq!(summary.get("escalated").num(), 0.0);
    assert_eq!(summary.get("existing_conflicts").num(), 1.0);

    let items = json.get("items").arr();
    assert_eq!(items.len(), 1);
    let item = &items[0];
    let mut proposed_claims = item.get("proposed_claims").strings();
    proposed_claims.sort_unstable();
    assert_eq!(proposed_claims, ["claim_badge_large", "claim_badge_small"]);
    assert!(item.get("other_claims").arr().is_empty());
    assert!(
        out.stdout.contains("\"other_claims\":[],"),
        "stdout: {}",
        out.stdout
    );
    assert_eq!(item.get("outcome").str(), "resolved");
    assert_eq!(item.get("winner").str(), "claim_badge_small");
    assert_eq!(item.get("losers").strings(), ["claim_badge_large"]);
    assert_eq!(item.get("basis").str(), "higher_priority");

    // Text mode: `others=-` stands for "no other claim".
    let text = run(&["propose", &spec, "--claims", &fragment.arg()]);
    assert_eq!(text.code, 1);
    let lines: Vec<&str> = text.stdout.lines().collect();
    assert_eq!(lines.len(), 3, "stdout: {}", text.stdout);
    assert_eq!(
        lines[0],
        "proposed: module=checkout claims=claim_badge_small,claim_badge_large"
    );
    assert!(lines[1].starts_with("conflict conflict_"), "{}", lines[1]);
    assert!(
        lines[1].contains(" [hard_contradiction] proposed=claim_badge_")
            && lines[1].ends_with(
                " others=- RESOLVED winner=claim_badge_small \
                 losers=claim_badge_large basis=higher_priority"
            ),
        "{}",
        lines[1]
    );
    assert_eq!(
        lines[2],
        "conflicts: introduced=1 resolved=1 escalated=0 existing=1"
    );
}

#[test]
fn spec_ending_inside_an_unclosed_block_is_rejected_not_merged_with_the_fragment() {
    // The parser accepts a last claim block with no closing `}`, so the spec
    // passes `raki conflicts`. Appended text would continue that block: the
    // fragment line below would become an assertion of the spec's own claim
    // and its contradiction would pass for a conflict the spec already has.
    let spec = TempFile::new("openspec", OPEN_BLOCK_SPEC);
    let before = std::fs::read(&spec.0).expect("read spec");
    let conflicts = run(&["conflicts", &spec.arg()]);
    assert_eq!(conflicts.code, 0, "stderr: {}", conflicts.stderr);

    for fragment_text in ["must x.y == 2\n", CLOSED_CLAIM_FRAGMENT, ""] {
        let fragment = TempFile::new("openspec-frag", fragment_text);
        let (out, json) = propose_json(&spec.arg(), &fragment.arg());
        assert_eq!(out.code, 1, "fragment {fragment_text:?}");
        assert_eq!(json.get("status").str(), "parse_error");
        // Line 12 is the last line of the spec: a spec-relative line.
        assert_eq!(
            json.get("diagnostics").messages(),
            [
                "line 12: the spec ends inside a block that has no closing `}`; \
              a fragment would be absorbed into that block"
            ]
        );
        assert!(out.stderr.starts_with("invalid ReqSpec: "));

        let text = run(&["propose", &spec.arg(), "--claims", &fragment.arg()]);
        assert_eq!(text.code, 1);
        assert_eq!(text.stdout, "");
        assert!(text
            .stderr
            .contains("line 12: the spec ends inside a block"));
    }
    assert_eq!(std::fs::read(&spec.0).expect("read spec"), before);

    // The same spec with its block closed takes a fragment as usual.
    let closed = TempFile::new("closedspec", &format!("{OPEN_BLOCK_SPEC}}}\n"));
    let fragment = TempFile::new("closedspec-frag", CLOSED_CLAIM_FRAGMENT);
    let (out, json) = propose_json(&closed.arg(), &fragment.arg());
    assert_eq!(out.code, 1);
    assert_eq!(json.get("status").str(), "conflicts");
    // The numeric contradiction is reported as an equality and a numeric
    // conflict; each names the fragment claim and the spec claim.
    let items = json.get("items").arr();
    assert!(!items.is_empty());
    for item in items {
        assert_eq!(item.get("proposed_claims").strings(), ["claim_b"]);
        let other_claims = item.get("other_claims").arr();
        assert_eq!(other_claims.len(), 1);
        assert_eq!(other_claims[0].get("id").str(), "claim_a");
        assert_eq!(other_claims[0].get("owner").str(), "al@example.com");
    }
}

#[test]
fn spec_ending_in_a_claim_header_is_rejected_not_completed_by_the_fragment() {
    // The parser accepts a last claim that stops after its header, before any
    // `{`. Appended text would continue that claim: a fragment starting with
    // `{` would become the body of the spec's own claim.
    let spec = TempFile::new("openheader", OPEN_HEADER_SPEC);
    let before = std::fs::read(&spec.0).expect("read spec");
    let conflicts = run(&["conflicts", &spec.arg()]);
    assert_eq!(conflicts.code, 0, "stderr: {}", conflicts.stderr);

    for fragment_text in [BODY_FRAGMENT, CLOSED_CLAIM_FRAGMENT, ""] {
        let fragment = TempFile::new("openheader-frag", fragment_text);
        let (out, json) = propose_json(&spec.arg(), &fragment.arg());
        assert_eq!(out.code, 1, "fragment {fragment_text:?}");
        assert_eq!(json.get("status").str(), "parse_error");
        // Line 9 is the last line of the spec: a spec-relative line.
        assert_eq!(
            json.get("diagnostics").messages(),
            [
                "line 9: the spec ends inside a block that has no closing `}`; \
              a fragment would be absorbed into that block"
            ],
            "fragment {fragment_text:?}"
        );
        assert!(out.stderr.starts_with("invalid ReqSpec: "));

        let text = run(&["propose", &spec.arg(), "--claims", &fragment.arg()]);
        assert_eq!(text.code, 1);
        assert_eq!(text.stdout, "");
        assert!(text.stderr.contains("line 9: the spec ends inside a block"));
    }
    assert_eq!(std::fs::read(&spec.0).expect("read spec"), before);
}

#[test]
fn resolve_outcome_names_the_winner_and_the_escalation() {
    let spec = fixture("conflict-priority-winner.reqspec");
    let fragment = TempFile::new("tie", TYING_FRAGMENT);
    let (out, json) = propose_json(&spec, &fragment.arg());
    assert_eq!(out.code, 1);
    assert_eq!(json.get("status").str(), "conflicts");
    let summary = json.get("summary");
    assert_eq!(summary.get("conflicts").num(), 2.0);
    assert_eq!(summary.get("resolved").num(), 1.0);
    assert_eq!(summary.get("escalated").num(), 1.0);
    assert_eq!(summary.get("existing_conflicts").num(), 1.0);

    for item in json.get("items").arr() {
        let other = item.get("other_claims").arr()[0].get("id").str();
        match other {
            "claim_cta_brand_green" => {
                assert_eq!(item.get("outcome").str(), "resolved");
                assert_eq!(item.get("winner").str(), "claim_cta_brand_green");
                assert_eq!(item.get("losers").strings(), ["claim_cta_blue"]);
                assert_eq!(item.get("basis").str(), "higher_priority");
            }
            "claim_cta_red_center" => {
                assert_eq!(item.get("outcome").str(), "escalate");
                assert_eq!(*item.get("winner"), Json::Null);
                assert!(item.get("losers").arr().is_empty());
                assert_eq!(*item.get("basis"), Json::Null);
                assert!(item
                    .get("sides")
                    .arr()
                    .iter()
                    .any(|side| side.get("owner").str() == "alice@example.com"));
            }
            other => panic!("unexpected other claim {other}"),
        }
        assert_eq!(
            item.get("other_claims").arr()[0].get("owner").str(),
            "alice@example.com"
        );
    }

    let text = run(&["propose", &spec, "--claims", &fragment.arg()]);
    assert_eq!(text.code, 1);
    assert!(text.stdout.lines().any(|line| {
        line.contains("others=claim_cta_red_center(owner=alice@example.com) ")
            && line.ends_with("ESCALATE owners=alice@example.com")
    }));
    assert!(text
        .stdout
        .ends_with("conflicts: introduced=2 resolved=1 escalated=1 existing=1\n"));
}

#[test]
fn fragment_from_stdin_matches_fragment_from_a_file() {
    let spec = checkout();
    for (tag, fragment_text) in [
        ("clean", CLEAN_FRAGMENT),
        ("conflict", CONFLICTING_FRAGMENT),
        ("broken", BROKEN_FRAGMENT),
    ] {
        let file = TempFile::new(tag, fragment_text);
        for format in ["json", "text"] {
            let from_file = run(&[
                "propose",
                &spec,
                "--claims",
                &file.arg(),
                "--format",
                format,
            ]);
            let from_stdin = run_in(
                None,
                &["propose", &spec, "--claims", "-", "--format", format],
                Some(fragment_text),
            );
            assert_eq!(from_stdin.stdout, from_file.stdout, "{tag}/{format}");
            assert_eq!(from_stdin.code, from_file.code, "{tag}/{format}");
        }
    }
    // The option may come first with stdin too.
    let first = run_in(
        None,
        &["propose", "--claims", "-", &spec, "--format", "json"],
        Some(CONFLICTING_FRAGMENT),
    );
    assert_eq!(checked_envelope(&first).get("status").str(), "conflicts");
}

#[test]
fn propose_writes_nothing() {
    // The spec and the fragments live in two otherwise empty directories; the
    // command runs with a third, empty one as its working directory.
    let spec_dir = TempDir::new("specdir");
    let fragment_dir = TempDir::new("fragdir");
    let cwd = TempDir::new("cwd");
    let spec_path = spec_dir.0.join("checkout.reqspec");
    std::fs::copy(checkout(), &spec_path).expect("copy spec");
    let before = std::fs::read(&spec_path).expect("read spec");
    let spec = spec_path.to_string_lossy().into_owned();

    let fragments = [
        ("clean.frag", CLEAN_FRAGMENT, 0),
        ("broken.frag", BROKEN_FRAGMENT, 1),
        ("conflict.frag", CONFLICTING_FRAGMENT, 1),
    ];
    for (name, text, _) in fragments {
        std::fs::write(fragment_dir.0.join(name), text).expect("write fragment");
    }
    let fragment_entries = fragment_dir.entries();

    for (name, text, code) in fragments {
        let path = fragment_dir.0.join(name).to_string_lossy().into_owned();
        for format in ["text", "json"] {
            let from_file = run_in(
                Some(&cwd.0),
                &["propose", &spec, "--claims", &path, "--format", format],
                None,
            );
            assert_eq!(from_file.code, code, "{name}: {}", from_file.stderr);
            let from_stdin = run_in(
                Some(&cwd.0),
                &["propose", &spec, "--claims", "-", "--format", format],
                Some(text),
            );
            assert_eq!(from_stdin.code, code, "{name}: {}", from_stdin.stderr);
        }
        assert_eq!(
            std::fs::read(&spec_path).expect("read spec"),
            before,
            "spec bytes changed after {name}"
        );
        assert_eq!(
            std::fs::read_to_string(fragment_dir.0.join(name)).expect("read fragment"),
            text
        );
    }

    assert_eq!(spec_dir.entries(), ["checkout.reqspec"]);
    assert_eq!(fragment_dir.entries(), fragment_entries);
    assert!(
        cwd.entries().is_empty(),
        "propose created files in its working directory: {:?}",
        cwd.entries()
    );
}

#[test]
fn usage_errors_exit_2() {
    let spec = checkout();
    let fragment = TempFile::new("usage", CLEAN_FRAGMENT);
    let cases: [&[&str]; 5] = [
        &["propose"],
        &["propose", "--claims", &fragment.0.to_string_lossy()],
        &["propose", &spec],
        &["propose", &spec, "--claims"],
        &["propose", &spec, "--claims", "-", "--bogus"],
    ];
    for args in cases {
        let text = run(args);
        assert_eq!(text.code, 2, "{args:?}: {}", text.stderr);
        assert_eq!(text.stdout, "", "{args:?}");
        assert!(text.stderr.starts_with("raki propose: "), "{args:?}");

        let mut with_json: Vec<&str> = args.to_vec();
        // `--format json` goes first so it never becomes the `--claims` value.
        with_json.splice(1..1, ["--format", "json"]);
        let json_run = run(&with_json);
        let json = checked_envelope(&json_run);
        assert_eq!(json.get("status").str(), "usage_error", "{args:?}");
        assert_eq!(json_run.code, 2);
        assert_eq!(json.get("diagnostics").arr().len(), 1);
    }
}

/// Issue #63: a second `--claims` is a usage error, it does not win. No
/// fragment is read: the first one does not exist, and the status is `usage_error`, not `missing_input`.
#[test]
fn fragment_given_twice_is_a_usage_error_and_reads_no_fragment() {
    let spec = checkout();
    let fragment = TempFile::new("twice", CLEAN_FRAGMENT);
    let path = fragment.arg();
    let missing = temp_path("twice-missing").to_string_lossy().into_owned();
    let cases: [&[&str]; 4] = [
        &["propose", &spec, "--claims", &missing, "--claims", &path],
        &["propose", &spec, "--claims", &path, "--claims", &missing],
        &["propose", "--claims", &path, &spec, "--claims", &path],
        &["propose", "--claims", &missing, "--claims", "-", &spec],
    ];
    for args in cases {
        let text = run(args);
        assert_eq!(text.code, 2, "{args:?}: {}", text.stderr);
        assert_eq!(text.stdout, "", "{args:?}");
        let mut lines = text.stderr.lines();
        assert_eq!(
            lines.next(),
            Some("raki propose: --claims given more than once"),
            "{args:?}"
        );
        assert!(
            lines
                .next()
                .is_some_and(|line| line.starts_with("usage: raki propose ")),
            "{args:?}: {}",
            text.stderr
        );

        let mut with_json: Vec<&str> = args.to_vec();
        with_json.splice(1..1, ["--format", "json"]);
        let json_run = run(&with_json);
        let json = checked_envelope(&json_run);
        assert_eq!(json_run.code, 2, "{args:?}");
        assert_eq!(json.get("status").str(), "usage_error", "{args:?}");
        assert_eq!(
            json.get("diagnostics").messages(),
            ["--claims given more than once"],
            "{args:?}"
        );
    }
}

#[test]
fn invalid_format_exits_64_with_empty_stdout() {
    let spec = checkout();
    let fragment = TempFile::new("format", CLEAN_FRAGMENT);
    let path = fragment.arg();
    let cases: [&[&str]; 3] = [
        &["propose", &spec, "--claims", &path, "--format", "yaml"],
        &["propose", &spec, "--claims", &path, "--format=json"],
        &["propose", &spec, "--claims", &path, "--format"],
    ];
    for args in cases {
        let out = run(args);
        assert_eq!(out.code, 2, "{args:?}: {}", out.stderr);
        assert_eq!(out.stdout, "", "{args:?}");
        assert!(out.stderr.starts_with("raki propose: "), "{args:?}");
    }
}

#[test]
fn unreadable_spec_or_fragment_exits_66() {
    let spec = checkout();
    let fragment = TempFile::new("missing_input", CLEAN_FRAGMENT);
    let missing = temp_path("missing").to_string_lossy().into_owned();

    let (out, json) = propose_json(&missing, &fragment.arg());
    assert_eq!(out.code, 2);
    assert_eq!(json.get("status").str(), "missing_input");
    assert!(json.get("diagnostics").messages()[0].starts_with("failed to read "));

    let (out, json) = propose_json(&spec, &missing);
    assert_eq!(out.code, 2);
    assert_eq!(json.get("status").str(), "missing_input");
    assert!(json.get("diagnostics").messages()[0].starts_with("failed to read claims file "));
    assert!(out
        .stderr
        .starts_with("raki propose: failed to read claims file "));

    let text = run(&["propose", &spec, "--claims", &missing]);
    assert_eq!(text.code, 2);
    assert_eq!(text.stdout, "");
}

#[test]
fn spec_that_fails_to_parse_is_a_parse_error_of_the_spec() {
    // No `module` line: the spec itself is invalid, whatever the fragment.
    let spec = TempFile::new("badspec", "priority P0 = 0\n");
    let fragment = TempFile::new("badspec-frag", CLEAN_FRAGMENT);
    let (out, json) = propose_json(&spec.arg(), &fragment.arg());
    assert_eq!(out.code, 1);
    assert_eq!(json.get("status").str(), "parse_error");
    assert_eq!(
        json.get("diagnostics").messages(),
        ["line 1: missing `module <name>` declaration"]
    );
    assert!(out.stderr.starts_with("invalid ReqSpec: "));
}

/// Issue #180: a fragment may not redeclare a person, priority or source id
/// of the spec. The diagnostic is on the fragment line of the redeclaration
/// and names the line of the first declaration in the SPEC file; nothing is
/// written. A fragment that declares only new ids is accepted as before.
#[test]
fn fragment_that_redeclares_a_person_priority_or_source_of_the_spec_is_a_parse_error() {
    let original = std::fs::read_to_string(checkout()).expect("checkout.reqspec");
    let spec = TempFile::new("redeclare-spec", &original);
    // `checkout.reqspec` declares `person alice` on line 3, `priority P2` on
    // line 17 and `source product_note` on line 21.
    let cases = [
        (
            "person",
            "# redeclares a person of the spec\nperson alice {\n  email = \"mallory@example.com\"\n}\n",
            "line 2: duplicate person \"alice\" (first at line 3)",
        ),
        (
            "priority",
            "priority P2 = 2\n",
            "line 1: duplicate priority \"P2\" (first at line 17)",
        ),
        (
            "source",
            "\n\nsource product_note = markdown(\"docs/other.md\") lines 1..2\n",
            "line 3: duplicate source \"product_note\" (first at line 21)",
        ),
    ];
    for (kind, redeclaration, diagnostic) in cases {
        let fragment = TempFile::new(
            &format!("redeclare-{kind}"),
            &format!("{redeclaration}{CLEAN_FRAGMENT}"),
        );
        let (out, json) = propose_json(&spec.arg(), &fragment.arg());
        assert_eq!(out.code, 1, "{kind}");
        assert_eq!(json.get("status").str(), "parse_error", "{kind}");
        assert_eq!(json.get("diagnostics").messages(), [diagnostic], "{kind}");
        assert!(json.get("items").arr().is_empty(), "{kind}");
        assert!(
            out.stderr.starts_with("invalid ReqSpec claims file: ")
                && out.stderr.lines().any(|line| line == diagnostic),
            "{kind}: {}",
            out.stderr
        );
        assert_eq!(
            std::fs::read_to_string(spec.arg()).expect("spec"),
            original,
            "{kind}: propose leaves the spec unchanged"
        );
    }

    // New ids only: a person, a source and a claim that uses both.
    let fresh = TempFile::new(
        "redeclare-fresh",
        "person carol {\n  email = \"carol@example.com\"\n}\n\
         source cart_note = markdown(\"docs/cart.md\") lines 1..2\n\
         requirement checkout_cart_badge\n  owner carol\n  priority P2\n  source cart_note\n{\n  \
         subject checkout.cart_badge\n  must design_ui.radius == design_ui.Radius.small\n}\n",
    );
    let (out, json) = propose_json(&spec.arg(), &fresh.arg());
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(json.get("status").str(), "ok");
    assert_eq!(
        json.get("summary").get("proposed_claims").strings(),
        ["claim_checkout_cart_badge"]
    );
    assert_eq!(std::fs::read_to_string(spec.arg()).expect("spec"), original);
}

#[test]
fn help_lists_propose() {
    let out = run(&["help", "propose"]);
    assert_eq!(out.code, 0);
    assert!(out
        .stdout
        .contains("propose <path> --claims <file|-> [--max-priority <label>]"));
}
