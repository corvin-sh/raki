//! Process tests for `raki show <spec> [--claim <id>] [--format json|text]`
//! (ADR-0032): the fields and the source text of the claims of a spec.
//!
//! The expected JSON is written out as text, so the key order, the types and
//! the escaping are compared too.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "support/envelope.rs"]
mod envelope;
use envelope::assert_error_envelope;

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

/// A directory of its own per test, removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-show-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("create test dir");
        Self(dir)
    }

    fn with_spec(text: &str) -> Self {
        let dir = Self::new();
        std::fs::write(dir.0.join("s.reqspec"), text).expect("write spec");
        dir
    }

    fn raki(&self, args: &[&str]) -> Run {
        run_in(&self.0, args)
    }

    /// The `items` of a `show --format json` run that must exit 0, one
    /// string per item, after checking the rest of the envelope.
    fn items(&self, args: &[&str]) -> Vec<String> {
        let mut argv = vec!["show", "s.reqspec", "--format", "json"];
        argv.extend_from_slice(args);
        let run = self.raki(&argv);
        assert_eq!(run.code, 0, "{argv:?}: {}", run.stderr);
        assert_eq!(run.stderr, "", "{argv:?}");
        let line = run.stdout.strip_suffix('\n').expect("a final newline");
        assert!(!line.contains('\n'), "one line: {line}");
        let rest = line
            .strip_prefix(
                r#"{"schema":"raki.spec-report.v1","command":"show","status":"ok","summary":{"claims":"#,
            )
            .unwrap_or_else(|| panic!("not the envelope: {line}"));
        let (count, rest) = rest.split_once(r#","spec_hash":""#).expect("spec_hash");
        let (hash, rest) = rest.split_once(r#""},"items":["#).expect("items");
        assert_eq!(hash.len(), 16, "{hash}");
        let items = rest
            .strip_suffix(r#"],"diagnostics":[]}"#)
            .unwrap_or_else(|| panic!("no empty diagnostics at the end: {line}"));
        let items = if items.is_empty() {
            Vec::new()
        } else {
            items
                .split(r#",{"id":"#)
                .enumerate()
                .map(|(index, item)| match index {
                    0 => item.to_owned(),
                    _ => format!(r#"{{"id":{item}"#),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(count, items.len().to_string(), "summary.claims");
        items
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_in(dir: &Path, args: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run raki");
    Run {
        code: out.status.code().expect("an exit code"),
        stdout: String::from_utf8(out.stdout).expect("utf8 stdout"),
        stderr: String::from_utf8(out.stderr).expect("utf8 stderr"),
    }
}

/// An ASCII text as a JSON string: for the characters used here the Rust
/// escapes are the JSON escapes.
fn json(text: &str) -> String {
    format!("{text:?}")
}

/// The `span` object, which ends every item.
fn span(line_start: usize, line_end: usize, text: &str) -> String {
    format!(
        r#""span":{{"file":"s.reqspec","line_start":{line_start},"line_end":{line_end},"text":{}}}}}"#,
        json(text)
    )
}

/// Lines 1 to 9 of every spec below.
const HEAD: &str = "module shop\n\
person al {\n  email = \"al@example.com\"\n}\n\
person bo {\n  email = \"bo@example.com\"\n}\n\
priority P0 = 0\n\
priority P3 = 3\n";

/// The claim headers of the grammar, with the `kind` each one gives.
const HEADERS: [(&str, &str); 8] = [
    ("requirement a", "requirement"),
    ("policy b", "policy"),
    ("regulatory c", "regulatory"),
    ("api requirement d", "api-contract"),
    ("lineage requirement e", "data-lineage"),
    ("code_contract requirement f", "code-contract"),
    ("temporal requirement g", "temporal-workflow"),
    ("soft api requirement h", "api-contract"),
];

fn plain_claim(header: &str) -> String {
    format!("{header}\n  owner al\n  priority P0\n  status proposed\n{{\n  must x.y == 1\n}}")
}

/// `claim_show_json_lists_claim_fields`: every field of an item, for a claim
/// that cites a source and one that cites none.
#[test]
fn claim_show_json_lists_claim_fields_holds_for_every_field() {
    let first = "policy refund\n  owner al\n  priority P0\n  source memo\n  status proposed\n{\n  subject shop.refund\n  must refund.days == 14\n}";
    let second =
        "requirement plain\n  owner bo\n  priority P3\n  status proposed\n{\n  must x.y == 1\n}";
    let dir = Dir::with_spec(&format!(
        "{HEAD}source memo = markdown(\"docs/memo.md\") lines 3..7\n{first}\n\n{second}\n"
    ));
    let expected = [
        format!(
            r#"{{"id":"claim_refund","kind":"policy","status":"proposed","owner":"al@example.com","priority":"P0","sources":[{{"alias":"memo","path":"docs/memo.md","line_start":3,"line_end":7}}],"assertions":[{{"modality":"must","subject":"refund.days","operator":"equals","value":14,"condition":null}}],{}"#,
            span(11, 19, first)
        ),
        format!(
            r#"{{"id":"claim_plain","kind":"requirement","status":"proposed","owner":"bo@example.com","priority":"P3","sources":[],"assertions":[{{"modality":"must","subject":"x.y","operator":"equals","value":1,"condition":null}}],{}"#,
            span(21, 27, second)
        ),
    ];
    assert_eq!(dir.items(&[]), expected);
    // `--claim` keeps the claims with exactly that id.
    assert_eq!(dir.items(&["--claim", "claim_plain"]), expected[1..]);
}

#[test]
fn inactive_claims_are_listed_in_document_order() {
    let mut text = format!("{HEAD}source memo = pdf(\"a.pdf\") page 1\n");
    let statuses = ["waived", "accepted", "superseded", "proposed", "rejected"];
    for (index, status) in statuses.iter().enumerate() {
        text.push_str(&format!(
            "requirement z{}\n  owner al\n  priority P0\n  source memo\n  status {status}\n{{\n  must x.y == 1\n}}\n",
            9 - index
        ));
    }
    let items = Dir::with_spec(&text).items(&[]);
    assert_eq!(items.len(), statuses.len());
    for (index, (item, status)) in items.iter().zip(statuses).enumerate() {
        let head = format!(
            r#"{{"id":"claim_z{}","kind":"requirement","status":"{status}","#,
            9 - index
        );
        assert!(item.starts_with(&head), "{item}");
    }
}

/// A source without a line range has `null` lines; its path or URI is the
/// declared one.
#[test]
fn a_source_without_lines_has_null_lines() {
    let quote = "0123456789abcdef";
    for (declaration, path) in [
        ("pdf(\"docs/a.pdf\") page 4".to_owned(), "docs/a.pdf"),
        ("openapi(\"api/shop.yaml\")".to_owned(), "api/shop.yaml"),
        (
            "url(\"https://example.com/post/1\")".to_owned(),
            "https://example.com/post/1",
        ),
        (
            format!("code(\"src/lib.rs\") hash \"{quote}\""),
            "src/lib.rs",
        ),
    ] {
        let dir = Dir::with_spec(&format!(
            "{HEAD}source src = {declaration}\nrequirement a\n  owner al\n  priority P0\n  source src\n{{\n  must x.y == 1\n}}\n"
        ));
        let item = &dir.items(&[])[0];
        let sources = format!(
            r#""sources":[{{"alias":"src","path":"{path}","line_start":null,"line_end":null}}],"#
        );
        assert!(item.contains(&sources), "{declaration}: {item}");
    }
}

/// Every modality, the `post`, `pre` and `always` forms, every operator and
/// the value types, without and with the conditions of a block. The prefix
/// the parser stores for a modality is in no field.
#[test]
fn assertions_have_modality_operator_typed_value_and_condition() {
    let lines = [
        ("must a.b == 14", "must", "a.b", "equals", "14"),
        (
            "must_not a.b != true",
            "must_not",
            "a.b",
            "not_equals",
            "true",
        ),
        (
            "should a.b >= 0.5",
            "should",
            "a.b",
            "greater_than_or_equal",
            "0.5",
        ),
        (
            "may a.b contains \"x \\ y\"",
            "may",
            "a.b",
            "contains",
            r#""x \\ y""#,
        ),
        ("must a.b <= -3", "must", "a.b", "less_than_or_equal", "-3"),
        ("must a.b > 1", "must", "a.b", "greater_than", "1"),
        ("must a.b < 2", "must", "a.b", "less_than", "2"),
        ("must a.b == \"14\"", "must", "a.b", "equals", r#""14""#),
        ("must a.b == false", "must", "a.b", "equals", "false"),
        ("must a.b == nan", "must", "a.b", "equals", r#""NaN""#),
        ("must a.b == inf", "must", "a.b", "equals", r#""inf""#),
        (
            "must a.b derives_from c.d",
            "must",
            "a.b",
            "derives_from",
            r#""c.d""#,
        ),
        ("post a.b == blue", "must", "a.b", "equals", r#""blue""#),
        (
            "pre cart is open",
            "must",
            "pre",
            "matches",
            r#""cart is open""#,
        ),
        (
            "always open implies seen",
            "must",
            "always",
            "always",
            r#""open implies seen""#,
        ),
    ];
    for (block, condition) in [
        ("", "null"),
        ("  forall b : shop.Button\n", r#""forall b : shop.Button""#),
        (
            "  forall b : shop.Button\n  where b.role == primary\n",
            r#""forall b : shop.Button && where b.role == primary""#,
        ),
    ] {
        let body: String = lines.iter().map(|line| format!("  {}\n", line.0)).collect();
        let dir = Dir::with_spec(&format!(
            "{HEAD}requirement a\n  owner al\n  priority P0\n  status proposed\n{{\n{block}{body}}}\n"
        ));
        let expected: Vec<String> = lines
            .iter()
            .map(|(_, modality, subject, operator, value)| {
                format!(
                    r#"{{"modality":"{modality}","subject":"{subject}","operator":"{operator}","value":{value},"condition":{condition}}}"#
                )
            })
            .collect();
        let items = dir.items(&[]);
        assert_eq!(items.len(), 1);
        let assertions = format!(r#""assertions":[{}],"span""#, expected.join(","));
        assert!(items[0].contains(&assertions), "{assertions}\n{}", items[0]);
        assert!(!items[0].contains("modality="), "{}", items[0]);
    }
}

/// The two failures of a scan of the spec text: every header form has its
/// text, and no other declaration is ever part of one.
#[test]
fn every_header_form_has_its_own_text_and_no_other_block() {
    let mut text = HEAD.to_owned();
    let mut starts = Vec::new();
    for (index, (header, _)) in HEADERS.iter().enumerate() {
        // Other blocks between the claims: names equal to claim names too.
        text.push_str(&format!(
            "# comment before {header}\nsource s{index} = pdf(\"a.pdf\") page 1\nperson {} {{\n  email = \"p{index}@example.com\"\n}}\n# last comment\n",
            header.rsplit(' ').next().expect("a name")
        ));
        starts.push(text.lines().count() + 1);
        text.push_str(&plain_claim(header));
        text.push('\n');
    }
    let dir = Dir::with_spec(&text);
    let items = dir.items(&[]);
    assert_eq!(items.len(), HEADERS.len());
    for ((item, (header, kind)), start) in items.iter().zip(HEADERS).zip(&starts) {
        assert!(item.contains(&format!(r#","kind":"{kind}","#)), "{item}");
        let expected = span(*start, start + 6, &plain_claim(header));
        assert!(item.ends_with(&expected), "{expected}\n{item}");
    }
    // A module or a person name is no claim id, bare or with the prefix.
    for id in ["shop", "al", "claim_shop", "claim_al"] {
        let run = dir.raki(&["show", "s.reqspec", "--claim", id]);
        assert_eq!(run.code, 2, "{id}");
        assert_eq!(run.stdout, "", "{id}");
    }
}

#[test]
fn two_claims_with_one_id_keep_their_own_fields_and_text() {
    let first =
        "requirement x\n  owner al\n  priority P0\n  status proposed\n{\n  must a.b == 1\n}";
    let second =
        "api requirement x\n  owner bo\n  priority P3\n  status proposed\n{\n  should c.d == 2\n}";
    let dir = Dir::with_spec(&format!("{HEAD}{first}\n{second}\n"));
    let expected = [
        format!(
            r#"{{"id":"claim_x","kind":"requirement","status":"proposed","owner":"al@example.com","priority":"P0","sources":[],"assertions":[{{"modality":"must","subject":"a.b","operator":"equals","value":1,"condition":null}}],{}"#,
            span(10, 16, first)
        ),
        format!(
            r#"{{"id":"claim_x","kind":"api-contract","status":"proposed","owner":"bo@example.com","priority":"P3","sources":[],"assertions":[{{"modality":"should","subject":"c.d","operator":"equals","value":2,"condition":null}}],{}"#,
            span(17, 23, second)
        ),
    ];
    assert_eq!(dir.items(&[]), expected);
    assert_eq!(dir.items(&["--claim", "claim_x"]), expected);
}

/// The text is the bytes of the file: comments, blank lines, indentation and
/// CRLF line ends inside the claim stay. A format marker counts as a line.
#[test]
fn span_text_is_the_exact_source() {
    let exact = "  requirement a\r\n\towner al\r\n  priority P0\r\n  status proposed\r\n{\r\n\r\n  # why\r\n  must x.y == 1  \r\n  }";
    let dir = Dir::with_spec(&format!("reqspec 1\n{HEAD}# before\n{exact}\r\n# after\n"));
    let items = dir.items(&[]);
    assert!(items[0].ends_with(&span(12, 20, exact)), "{}", items[0]);
}

#[test]
fn text_mode_prints_the_id_the_place_and_the_text() {
    let (a, b) = (plain_claim("requirement a"), plain_claim("policy b"));
    let dir = Dir::with_spec(&format!("{HEAD}{a}\n# note\n{b}\n"));
    let all = format!("claim_a s.reqspec:10-16\n{a}\n\nclaim_b s.reqspec:18-24\n{b}\n");
    for args in [
        &["show", "s.reqspec"][..],
        &["show", "s.reqspec", "--format", "text"],
    ] {
        let run = dir.raki(args);
        assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
        assert_eq!(run.stdout, all, "{args:?}");
    }
    let one = dir.raki(&["show", "--claim", "claim_b", "s.reqspec"]);
    assert_eq!(one.code, 0);
    assert_eq!(one.stdout, format!("claim_b s.reqspec:18-24\n{b}\n"));

    let empty = Dir::with_spec(HEAD);
    assert_eq!(empty.raki(&["show", "s.reqspec"]).stdout, "(none)\n");
    assert!(empty.items(&[]).is_empty());
}

/// `claim_show_unknown_claim_is_missing_input`: in both formats, for the id
/// of no claim and for a name without the `claim_` prefix.
#[test]
fn claim_show_unknown_claim_is_missing_input_holds_in_text_and_json() {
    let dir = Dir::with_spec(&format!("{HEAD}{}\n", plain_claim("requirement a")));
    for id in ["claim_nope", "a", "claim_A"] {
        let args = ["show", "s.reqspec", "--claim", id];
        let text = dir.raki(&args);
        assert_eq!(text.code, 2, "{id}");
        assert_eq!(text.stdout, "", "{id}");
        assert!(text.stderr.contains(&format!("`{id}`")), "{}", text.stderr);

        let run = dir.raki(&[&args[..], &["--format", "json"]].concat());
        assert_eq!(run.code, 2, "{id}");
        assert_eq!(run.stderr, text.stderr, "{id}");
        let line = assert_error_envelope(&run.stdout, "show", "missing_input", "not_found");
        assert!(line.contains(&format!("`{id}`")), "{line}");
    }
}

#[test]
fn wrong_arguments_and_unusable_specs_are_errors() {
    let dir = Dir::with_spec(&format!("{HEAD}{}\n", plain_claim("requirement a")));
    std::fs::write(dir.0.join("bad.reqspec"), "nonsense\n").expect("write");
    let usage: [&[&str]; 10] = [
        &["show"],
        &["show", "--claim", "claim_a"],
        &["show", "s.reqspec", "extra"],
        &["show", "s.reqspec", "--bogus"],
        &["show", "s.reqspec", "--overlay-spec", "s.reqspec"],
        &["show", "s.reqspec", "--claim=claim_a"],
        &["show", "s.reqspec", "--claim"],
        &["show", "s.reqspec", "--claim", ""],
        &["show", "s.reqspec", "--claim", "--bogus"],
        &[
            "show",
            "s.reqspec",
            "--claim",
            "claim_a",
            "--claim",
            "claim_a",
        ],
    ];
    let missing: &[&str] = &["show", "missing.reqspec"];
    for (args, status, kind) in usage
        .iter()
        .map(|args| (*args, "usage_error", "usage"))
        .chain([(missing, "missing_input", "not_found")])
    {
        let text = dir.raki(args);
        assert_eq!(text.code, 2, "{args:?}");
        assert_eq!(text.stdout, "", "{args:?}");
        assert!(text.stderr.starts_with("raki show: "), "{}", text.stderr);
        let run = dir.raki(&[args, &["--format", "json"][..]].concat());
        assert_eq!(run.code, 2, "{args:?}");
        assert_error_envelope(&run.stdout, "show", status, kind);
    }

    let text = dir.raki(&["show", "bad.reqspec"]);
    assert_eq!((text.code, text.stdout.as_str()), (1, ""));
    let run = dir.raki(&["show", "bad.reqspec", "--format", "json"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout.starts_with(
            r#"{"schema":"raki.spec-report.v1","command":"show","status":"parse_error","summary":{},"items":[],"diagnostics":[{"kind":"parse","#
        ),
        "{}",
        run.stdout
    );

    for bad in [
        &["--format"][..],
        &["--format", "yaml"],
        &["--format=json"],
        &["--format", "json", "--format", "json"],
    ] {
        let run = dir.raki(&[&["show", "s.reqspec"][..], bad].concat());
        assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{bad:?}");
    }
}

#[test]
fn a_parse_advisory_is_carried_in_diagnostics() {
    // A duplicate objective id parses with a non-fatal advisory.
    let dir = Dir::with_spec(
        "module advisory_demo\n\nobjective revenue maximize\nobjective revenue maximize\n",
    );
    let run = dir.raki(&["show", "s.reqspec", "--format", "json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.contains("raki: advisory"), "{}", run.stderr);
    assert!(
        run.stdout.ends_with(concat!(
            r#""items":[],"diagnostics":[{"kind":"parse","file":null,"line":4,"severity":"warning","#,
            r#""message":"line 4: duplicate objective id \"revenue\" (keeping the first declaration)"}]}"#,
            "\n"
        )),
        "{}",
        run.stdout
    );
}

/// The options of ADR-0033 on the command line: `summary` tells where a
/// part stands, text mode says so on stderr, and without a bound nothing is
/// cut off.
#[test]
fn a_bounded_run_says_what_is_left() {
    let (a, b) = (plain_claim("requirement a"), plain_claim("policy b"));
    let on = plain_claim("requirement c").replace("{\n", "{\n  subject shop.cart\n");
    let dir = Dir::with_spec(&format!("{HEAD}{a}\n{b}\n{on}\n"));
    let summary = |args: &[&str]| {
        let run = dir.raki(&[&["show", "s.reqspec", "--format", "json"], args].concat());
        assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
        let (_, rest) = run.stdout.split_once(r#""summary":{"#).expect("summary");
        rest.split_once(r#","spec_hash""#)
            .expect("spec_hash")
            .0
            .to_owned()
    };
    for (args, expected) in [
        (&[][..], r#""claims":3"#),
        (&["--claim", "claim_a"], r#""claims":1"#),
        (
            &["--limit", "2"],
            r#""claims":2,"matched":3,"truncated":true,"next_after":2"#,
        ),
        (
            &["--limit", "2", "--after", "2"],
            r#""claims":1,"matched":3,"truncated":false,"next_after":null"#,
        ),
        (
            &["--after", "0"],
            r#""claims":3,"matched":3,"truncated":false,"next_after":null"#,
        ),
        (
            &["--subject", "shop.cart"],
            r#""claims":1,"matched":1,"truncated":false,"next_after":null"#,
        ),
        (
            &["--subject", "shop.cart", "--claim", "claim_a"],
            r#""claims":0,"matched":0,"truncated":false,"next_after":null"#,
        ),
        (
            &["--names"],
            r#""names":2,"matched":2,"truncated":false,"next_after":null"#,
        ),
    ] {
        assert_eq!(summary(args), expected, "{args:?}");
    }

    let cut = dir.raki(&["show", "s.reqspec", "--limit", "1"]);
    assert_eq!(cut.code, 0);
    assert_eq!(cut.stdout, format!("claim_a s.reqspec:10-16\n{a}\n"));
    assert_eq!(
        cut.stderr,
        "raki show: cut off: 1 of 3 matching items printed; continue with --after 1\n"
    );
    let names = dir.raki(&["show", "s.reqspec", "--names"]);
    assert_eq!(
        (names.stdout.as_str(), names.stderr.as_str()),
        ("subject shop.cart\nattribute x.y subjects=shop.cart\n", "")
    );

    for bad in [
        &["--limit"][..],
        &["--limit", "0"],
        &["--limit", "201"],
        &["--limit", "+5"],
        &["--limit", "x"],
        &["--limit", "1", "--limit", "1"],
        &["--after", "-1"],
        &["--after", "x"],
        &["--subject"],
        &["--names", "--names"],
        &["--names", "--claim", "claim_a"],
        &["--names", "--subject", "shop.cart"],
    ] {
        let run = dir.raki(&[&["show", "s.reqspec"], bad].concat());
        assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{bad:?}");
        assert!(run.stderr.starts_with("raki show: "), "{}", run.stderr);
    }
}

/// `claim_show_names_lists_spec_vocabulary`: a declared term is on the
/// names list also when no claim uses it, as the `forall` type
/// `<module>.<Term>` with one attribute `<module>.<Term>.<attr>` per `attr`
/// line. The names that claims use are listed as before, every name once,
/// in the order subjects, `forall` types, attributes, each group sorted.
#[test]
fn declared_term_and_its_attributes_are_on_the_names_list() {
    let head = "module m\nperson al {\n  email = \"al@example.com\"\n}\npriority P1 = 1\n\
                source pol = markdown(\"docs/policy.md\") lines 2..3\n";
    let glossary = "term Button owner al \"A thing to press.\"\n  attr color : Color\n  \
                    attr label : String\nenum Color = red, blue\n";
    let dir = Dir::with_spec(&format!("{head}{glossary}"));
    let text = dir.raki(&["show", "s.reqspec", "--names"]);
    assert_eq!(
        (text.code, text.stdout.as_str(), text.stderr.as_str()),
        (
            0,
            "forall m.Button\n\
             attribute m.Button.color alias=m.color\n\
             attribute m.Button.label alias=m.label\n",
            ""
        )
    );
    let json = dir.raki(&["show", "s.reqspec", "--names", "--format", "json"]);
    assert_eq!(json.code, 0, "{}", json.stderr);
    assert!(
        json.stdout.contains(
            r#""status":"ok","summary":{"names":3,"matched":3,"truncated":false,"next_after":null,"#
        ),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.contains(
            r#""items":[{"kind":"forall","name":"m.Button"},{"kind":"attribute","name":"m.Button.color","alias":"m.color","subjects":[]},{"kind":"attribute","name":"m.Button.label","alias":"m.label","subjects":[]}]"#
        ),
        "{}",
        json.stdout
    );

    // With claims: a name that a claim and a declaration both have is
    // listed once, next to the names only one of them has.
    let claim = |name: &str, body: &str| {
        format!("requirement {name}\n  owner al\n  priority P1\n  source pol\n{{\n{body}}}\n")
    };
    let dir = Dir::with_spec(&format!(
        "{head}{glossary}{}{}",
        claim("a", "  forall b : m.Button\n  must b.color == red\n"),
        claim(
            "c",
            "  subject m.cart\n  forall z : m.Zone\n  must z.width <= 3\n"
        )
    ));
    let text = dir.raki(&["show", "s.reqspec", "--names"]);
    assert_eq!(
        (text.code, text.stdout.as_str(), text.stderr.as_str()),
        (
            0,
            "subject m.cart\n\
             forall m.Button\n\
             forall m.Zone\n\
             attribute m.Button.color alias=m.color\n\
             attribute m.Button.label alias=m.label\n\
             attribute m.Zone.width alias=m.width subjects=m.cart\n",
            ""
        )
    );

    // An attribute that only a guard reads is listed under a declared term,
    // where `propose` knows it, and not under another type. A guard adds no
    // subject: not to that attribute, and not to one that claims assert.
    let dir = Dir::with_spec(&format!(
        "{head}{glossary}{}{}{}",
        claim(
            "a",
            "  subject m.cart\n  forall b : m.Button\n  where b.shade == dark\n  must b.color == red\n"
        ),
        claim(
            "c",
            "  forall z : m.Zone\n  where z.kind == wide\n  must z.width <= 3\n"
        ),
        claim(
            "d",
            "  subject m.shop\n  forall b : m.Button\n  where b.color == blue\n  must b.label == buy\n"
        )
    ));
    let text = dir.raki(&["show", "s.reqspec", "--names"]);
    assert_eq!(
        text.stdout,
        "subject m.cart\n\
         subject m.shop\n\
         forall m.Button\n\
         forall m.Zone\n\
         attribute m.Button.color alias=m.color subjects=m.cart\n\
         attribute m.Button.label alias=m.label subjects=m.shop\n\
         attribute m.Button.shade alias=m.shade\n\
         attribute m.Zone.width alias=m.width\n"
    );

    // A term that claims in force use only under another full type is not
    // listed as `<module>.<Term>`: `propose` warns about that type.
    let dir = Dir::with_spec(&format!(
        "{head}{glossary}{}",
        claim("a", "  forall b : other.Button\n  must b.color == red\n")
    ));
    let text = dir.raki(&["show", "s.reqspec", "--names"]);
    assert_eq!(
        text.stdout,
        "forall other.Button\n\
         attribute m.Button.color alias=m.color\n\
         attribute m.Button.label alias=m.label\n\
         attribute other.Button.color alias=other.color\n"
    );
    // Nor when a claim that is not in force uses it under that type.
    let dir = Dir::with_spec(&format!(
        "{head}{glossary}{}{}",
        claim("a", "  forall b : other.Button\n  must b.color == red\n"),
        claim("z", "  forall b : m.Button\n  must b.color == red\n")
            .replace("  source pol\n", "  source pol\n  status rejected\n")
    ));
    assert_eq!(
        dir.raki(&["show", "s.reqspec", "--names"]).stdout,
        text.stdout
    );

    // Without a declaration the list is the names of the claims alone.
    let dir = Dir::with_spec(&format!(
        "{head}{}",
        claim("a", "  forall b : m.Button\n  must b.color == red\n")
    ));
    let text = dir.raki(&["show", "s.reqspec", "--names"]);
    assert_eq!(
        text.stdout,
        "forall m.Button\nattribute m.Button.color alias=m.color\n"
    );
    assert_eq!(
        Dir::with_spec(head)
            .raki(&["show", "s.reqspec", "--names"])
            .stdout,
        "(none)\n"
    );
}
