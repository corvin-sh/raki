//! Process tests for `raki drift --from A --to B` when one file backs several
//! line-range sources (issue #72).
//!
//! Two `source` declarations on the same file share one uri. Drift detection
//! used to index the current snapshot by uri alone, compare each source with
//! its sibling, and report `SourceContentChanged` for byte-identical specs.
//!
//! Same style as the sibling process tests: the compiled binary is run via
//! `env!("CARGO_BIN_EXE_raki")`, stdout is parsed with a dependency-free JSON
//! parser, no external test crates.

#![forbid(unsafe_code)]

use std::path::PathBuf;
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

fn run_json(args: &[&str]) -> (Run, Json) {
    let mut full: Vec<&str> = args.to_vec();
    full.extend(["--format", "json"]);
    let out = run(&full);
    let json = parse_json(&out.stdout).unwrap_or_else(|err| {
        panic!(
            "stdout is not valid JSON ({err}): {} / stderr: {}",
            out.stdout, out.stderr
        )
    });
    assert_eq!(json.get("schema").str(), "raki.spec-report.v1");
    assert_eq!(json.get("command").str(), "drift");
    (out, json)
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RAII guard for one temp spec file, removed on drop.
struct TempSpec(PathBuf);

impl TempSpec {
    fn new(tag: &str, contents: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path =
            std::env::temp_dir().join(format!("raki-drift-{tag}-{pid}-{nanos}-{seq}.reqspec"));
        std::fs::write(&path, contents).expect("write temp spec");
        TempSpec(path)
    }

    fn arg(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempSpec {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A spec with two markdown sources on the same file, told apart only by
/// their line ranges. `retention_lines` is the range of the second source.
fn spec(retention_lines: &str) -> String {
    format!(
        r#"module finance

person alice {{
  email = "alice@example.com"
  display_name = "Alice Finance"
  team = "finance"
}}

person bruna {{
  email = "bruna@example.com"
  display_name = "Bruna Audit"
  team = "audit"
}}

priority P0 = 0
priority P1 = 1

source finance_policy = markdown("docs/policy/finance.md") lines 4..4
source finance_receipt_retention = markdown("docs/policy/finance.md") lines {retention_lines}

requirement expense_approval_limit
  owner alice
  priority P1
  source finance_policy
{{
  subject finance.expense_approval
  must design_ui.color == design_ui.Color.red_600
}}

requirement receipt_retention_period
  owner bruna
  priority P1
  source finance_receipt_retention
{{
  subject finance.receipt_retention
  must design_ui.position == design_ui.Position.center
}}
"#
    )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn identical_specs_with_two_same_file_sources_report_no_drift() {
    let contents = spec("5..5");
    let previous = TempSpec::new("same-prev", &contents);
    let current = TempSpec::new("same-cur", &contents);
    assert_eq!(
        std::fs::read(&previous.0).unwrap(),
        std::fs::read(&current.0).unwrap(),
        "the two specs must be byte-identical"
    );
    let (prev, cur) = (previous.arg(), current.arg());

    let (out, json) = run_json(&["drift", "--from", &prev, "--to", &cur]);
    assert_eq!(out.code, 0, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert_eq!(json.get("status").str(), "ok");
    assert_eq!(json.get("summary").get("drift_events").num(), 0.0);
    assert!(json.get("items").arr().is_empty(), "{}", out.stdout);

    // Text form: same verdict, same exit code.
    let text = run(&["drift", "--from", &prev, "--to", &cur]);
    assert_eq!(text.code, 0, "stderr: {}", text.stderr);
    assert_eq!(text.code, out.code);
    assert!(
        text.stdout.lines().any(|line| line == "drift_events=0"),
        "{}",
        text.stdout
    );
    assert!(!text.stdout.contains("SourceContentChanged"));

    // A spec against itself (the same path twice) is the same case.
    let (out, json) = run_json(&["drift", "--from", &prev, "--to", &prev]);
    assert_eq!(out.code, 0);
    assert_eq!(json.get("status").str(), "ok");
    assert!(json.get("items").arr().is_empty());
}

#[test]
fn changing_one_same_file_source_reports_exactly_that_source() {
    let previous = TempSpec::new("changed-prev", &spec("5..5"));
    let current = TempSpec::new("changed-cur", &spec("5..6"));
    let (prev, cur) = (previous.arg(), current.arg());

    let (out, json) = run_json(&["drift", "--from", &prev, "--to", &cur]);
    assert_eq!(out.code, 1, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert_eq!(json.get("status").str(), "drift");
    assert_eq!(json.get("summary").get("drift_events").num(), 1.0);
    let items = json.get("items").arr();
    assert_eq!(items.len(), 1, "{}", out.stdout);
    let event = &items[0];
    assert_eq!(event.get("kind").str(), "source_content_changed");
    assert!(event.get("id").str().starts_with("drift_"));

    let impacts = event.get("impacts").arr();
    let artifacts: Vec<&str> = impacts
        .iter()
        .filter(|impact| impact.get("kind").str() == "source_artifact")
        .map(|impact| impact.get("id").str())
        .collect();
    assert_eq!(artifacts, ["artifact_finance_receipt_retention"]);
    assert!(
        impacts
            .iter()
            .all(|impact| impact.get("id").str() != "artifact_finance_policy"),
        "the unchanged sibling must not be impacted: {}",
        out.stdout
    );
    // Routed to the owner of the claim on the changed source only.
    let owners: Vec<&str> = event
        .get("sides")
        .arr()
        .iter()
        .map(|side| side.get("owner").str())
        .collect();
    assert_eq!(owners, ["bruna@example.com"]);

    // Text form agrees on the exit code and the single event.
    let text = run(&["drift", "--from", &prev, "--to", &cur]);
    assert_eq!(text.code, 1);
    assert!(text.stdout.lines().any(|line| line == "drift_events=1"));
    assert_eq!(text.stdout.matches("kind=SourceContentChanged").count(), 1);
}
