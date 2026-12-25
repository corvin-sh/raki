//! Process tests for issue #217, ADR-0029: `term`, `attr` and `enum`
//! declarations in ReqSpec, and the enum value check.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`):
//!
//! - `check` prints the counts of terms and enums and lists them in JSON;
//! - a spec with no declaration prints what it printed before;
//! - a value outside the enum of an attribute is a parse error with a
//!   did-you-mean hint, for `check`, `conflicts` and `check --coverage --spec`;
//! - a declaration error names its line, and a repeated `term` or `enum`
//!   name is the `duplicate` diagnostic of the other declared ids;
//! - `conflicts` (with and without `--explain`) prints the same with and
//!   without declarations.
//!
//! Same style as `tests/duplicate_declaration_ids.rs`: zero external test
//! crates, RAII temp-dir guard.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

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
        let path = std::env::temp_dir().join(format!("raki-term-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    /// Write `text` as `name` in the directory.
    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).expect("write spec");
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>` with `cwd` as the working directory. The overlay spec
/// variable is removed, so the run reads the named file only.
fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(cwd)
        .env_remove("RAKI_OVERLAY_SPEC")
        .args(args)
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

/// A spec with no declaration: two claims that conflict on `o.state`, so
/// `conflicts` prints more than one line. 27 lines: a line
/// appended to it is line 28.
const CLAIMS: &str = "module shop
person omar {
  email = \"omar@example.com\"
}
person pia {
  email = \"pia@example.com\"
}
priority P0 = 0
priority P1 = 1
source note = markdown(\"docs/shop.md\") lines 1..3
requirement new_orders_are_placed
  owner omar
  priority P0
  source note
{
  forall o : shop.Order
  must o.state == placed
  must o.total_cents >= 0
}
requirement new_orders_are_paid
  owner pia
  priority P1
  source note
{
  forall o : shop.Order
  must o.state == paid
}
";

/// Declarations that the values of [`CLAIMS`] satisfy: lines 28 to 33.
const GLOSSARY: &str = "enum OrderState = placed, paid, shipped, delivered, cancelled
term Order owner omar \"A customer's request to buy the items of one cart.\"
  attr state : OrderState
  attr total_cents : Integer
  attr currency : String in \"EUR\", \"USD\"
term Cart owner pia \"The items a customer has chosen and not yet ordered.\"
";

#[test]
fn check_prints_the_counts_of_terms_and_enums_after_claims() {
    let tmp = TempDirGuard::new("counts");
    tmp.write("shop.reqspec", &format!("{CLAIMS}{GLOSSARY}"));
    let r = run_in(tmp.path(), &["check", "shop.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        "ok: module=shop people=2 sources=1 segments=1 claims=2 terms=2 enums=1\n"
    );
    assert_eq!(r.stderr, "");

    // One enum and no term: both counts are printed.
    tmp.write("enum.reqspec", &format!("{CLAIMS}enum Size = s, m, l\n"));
    let r = run_in(tmp.path(), &["check", "enum.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        "ok: module=shop people=2 sources=1 segments=1 claims=2 terms=0 enums=1\n"
    );
}

#[test]
fn check_json_lists_every_term_and_enum_in_the_summary() {
    let tmp = TempDirGuard::new("json");
    tmp.write("shop.reqspec", &format!("{CLAIMS}{GLOSSARY}"));
    let r = run_in(tmp.path(), &["check", "shop.reqspec", "--format", "json"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let prefix = concat!(
        r#"{"schema":"raki.spec-report.v1","command":"check","status":"ok","#,
        r#""summary":{"module":"shop","people":2,"sources":1,"segments":1,"claims":2,"#,
        r#""terms":2,"enums":1,"#,
        r#""term_declarations":[{"name":"Order","owner":"omar","#,
        r#""definition":"A customer's request to buy the items of one cart.","#,
        r#""attributes":[{"name":"state","type":"OrderState","allowed":[]},"#,
        r#"{"name":"total_cents","type":"Integer","allowed":[]},"#,
        r#"{"name":"currency","type":"String","allowed":["EUR","USD"]}]},"#,
        r#"{"name":"Cart","owner":"pia","#,
        r#""definition":"The items a customer has chosen and not yet ordered.","#,
        r#""attributes":[]}],"#,
        r#""enum_declarations":[{"name":"OrderState","#,
        r#""values":["placed","paid","shipped","delivered","cancelled"]}],"#,
        r#""spec_hash":""#,
    );
    assert!(r.stdout.starts_with(prefix), "{}", r.stdout);
    assert!(
        r.stdout.ends_with("\"},\"items\":[],\"diagnostics\":[]}\n"),
        "{}",
        r.stdout
    );
    assert!(!r.stdout.contains("exit_code"), "{}", r.stdout);

    // Allowed values of the other kinds are JSON values of that kind.
    tmp.write(
        "kinds.reqspec",
        &format!(
            "{CLAIMS}term Box owner omar \"A thing that holds items.\"\n  attr sides : Integer in 4, 6\n  attr fill : Float in 0.5, 1\n  attr open : Bool in true, false\n"
        ),
    );
    let r = run_in(tmp.path(), &["check", "kinds.reqspec", "--format", "json"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    for expected in [
        r#""terms":1,"enums":0,"#,
        r#"{"name":"sides","type":"Integer","allowed":[4,6]}"#,
        r#"{"name":"fill","type":"Float","allowed":[0.5,1]}"#,
        r#"{"name":"open","type":"Bool","allowed":[true,false]}"#,
        r#""enum_declarations":[],"#,
    ] {
        assert!(r.stdout.contains(expected), "{expected}: {}", r.stdout);
    }
}

#[test]
fn check_output_of_a_spec_with_no_declaration_is_unchanged() {
    let root = repo_root();
    let r = run_in(&root, &["check", "docs/examples/checkout.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        "ok: module=checkout people=2 sources=4 segments=4 claims=6\n"
    );
    assert_eq!(r.stderr, "");

    let r = run_in(
        &root,
        &[
            "check",
            "docs/examples/checkout.reqspec",
            "--format",
            "json",
        ],
    );
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        concat!(
            r#"{"schema":"raki.spec-report.v1","command":"check","status":"ok","#,
            r#""summary":{"module":"checkout","people":2,"sources":4,"segments":4,"claims":6,"subjects_unbound":5,"#,
            r#""spec_hash":"8212e4133fea8c36"},"items":[],"diagnostics":[]}"#,
            "\n"
        )
    );

    let tmp = TempDirGuard::new("plain");
    tmp.write("plain.reqspec", CLAIMS);
    let r = run_in(tmp.path(), &["check", "plain.reqspec"]);
    assert_eq!(
        r.stdout,
        "ok: module=shop people=2 sources=1 segments=1 claims=2\n"
    );
    let r = run_in(tmp.path(), &["check", "plain.reqspec", "--format", "json"]);
    for absent in ["terms", "enums", "term_declarations", "enum_declarations"] {
        assert!(!r.stdout.contains(absent), "{absent}: {}", r.stdout);
    }
}

#[test]
fn value_outside_the_enum_is_a_parse_error_with_did_you_mean() {
    let tmp = TempDirGuard::new("value");
    // Line 17 `must o.state == placed` becomes a typo, line 26 a value far
    // from every enum value.
    let spec = format!("{CLAIMS}{GLOSSARY}")
        .replace("must o.state == placed", "must o.state == plaecd")
        .replace("must o.state == paid", "must_not o.state == refunded");
    tmp.write("bad.reqspec", &spec);
    let typo = "line 17: value \"plaecd\" of attribute \"Order.state\" is not in enum \"OrderState\"; did you mean \"placed\"?";
    let far = "line 26: value \"refunded\" of attribute \"Order.state\" is not in enum \"OrderState\" (allowed: placed, paid, shipped, delivered, cancelled)";
    let stderr = format!("invalid ReqSpec: bad.reqspec\n{typo}\n{far}\n");

    let r = run_in(tmp.path(), &["check", "bad.reqspec"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stdout, "");
    assert_eq!(r.stderr, stderr);

    let r = run_in(tmp.path(), &["check", "bad.reqspec", "--format", "json"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        format!(
            "{{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\
             \"status\":\"parse_error\",\"summary\":{{}},\"items\":[],\
             \"diagnostics\":[{{\"kind\":\"parse\",\"file\":null,\"line\":17,\
             \"severity\":\"error\",\"message\":\"{}\"}},\
             {{\"kind\":\"parse\",\"file\":null,\"line\":26,\
             \"severity\":\"error\",\"message\":\"{}\"}}]}}\n",
            typo.replace('"', "\\\""),
            far.replace('"', "\\\"")
        )
    );

    // The solver commands report the parse error and no solver result.
    {
        let command = "conflicts";
        let r = run_in(tmp.path(), &[command, "bad.reqspec"]);
        assert_eq!(r.code, 1, "{command}: {} {}", r.stdout, r.stderr);
        assert_eq!(r.stdout, "", "{command}");
        assert_eq!(r.stderr, stderr, "{command}");
        let r = run_in(tmp.path(), &[command, "bad.reqspec", "--format", "json"]);
        assert_eq!(r.code, 1, "{command}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stdout
                .contains("\"status\":\"parse_error\",\"summary\":{}"),
            "{command}: {}",
            r.stdout
        );
        assert!(!r.stdout.contains("solver_status"), "{command}");
    }

    // The same lines with values of the enum parse.
    tmp.write("good.reqspec", &format!("{CLAIMS}{GLOSSARY}"));
    let r = run_in(tmp.path(), &["check", "good.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
}

/// A store in `store/` of `ws` that is not empty: one invariant, linked to
/// a claim of `spec`.
fn store_with_one_invariant(ws: &Path, spec: &str) {
    let r = run_in(
        ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_new_orders_are_placed",
            "--title",
            "guard",
            "--spec",
            spec,
            "--store",
            "store",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
}

/// Assert that [`CLAIMS`] followed by `appended` is refused with the one
/// diagnostic `line <line>: <message>`: `check` exits 1 with the status
/// `parse_error`, and `check --coverage --spec` exits 2.
fn assert_refused(tag: &str, appended: &str, line: usize, message: &str) {
    let tmp = TempDirGuard::new(tag);
    let ws = tmp.path();
    tmp.write("good.reqspec", CLAIMS);
    tmp.write("bad.reqspec", &format!("{CLAIMS}{appended}"));
    store_with_one_invariant(ws, "good.reqspec");
    let diagnostic = format!("line {line}: {message}");
    let stderr = format!("invalid ReqSpec: bad.reqspec\n{diagnostic}\n");

    let r = run_in(ws, &["check", "bad.reqspec"]);
    assert_eq!(r.code, 1, "{tag}: {} {}", r.stdout, r.stderr);
    assert_eq!(r.stderr, stderr, "{tag}");
    assert_eq!(r.stdout, "", "{tag}");

    let r = run_in(ws, &["check", "bad.reqspec", "--format", "json"]);
    assert_eq!(r.code, 1, "{tag}: {} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        format!(
            "{{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\
             \"status\":\"parse_error\",\"summary\":{{}},\"items\":[],\
             \"diagnostics\":[{{\"kind\":\"parse\",\"file\":null,\"line\":{line},\
             \"severity\":\"error\",\"message\":\"{}\"}}]}}\n",
            diagnostic.replace('"', "\\\"")
        ),
        "{tag}"
    );

    let args = [
        "check",
        "--coverage",
        "--store",
        "store",
        "--spec",
        "bad.reqspec",
    ];
    let r = run_in(ws, &args);
    assert_eq!(r.code, 2, "{tag}: {} {}", r.stdout, r.stderr);
    assert_eq!(r.stderr, stderr, "{tag}");
    assert_eq!(r.stdout, "", "{tag}: an error prints no report");
}

#[test]
fn term_whose_owner_is_no_declared_person_is_refused_on_the_term_line() {
    assert_refused(
        "owner",
        "\nterm Cart owner nobody \"The items a customer has chosen.\"\n  attr size : Integer\n",
        29,
        "unknown owner alias \"nobody\" of term \"Cart\"",
    );
    // A source alias is not a person alias.
    assert_refused(
        "owner-source",
        "term Cart owner note \"The items a customer has chosen.\"\n",
        28,
        "unknown owner alias \"note\" of term \"Cart\"",
    );
}

#[test]
fn term_owner_declared_after_the_term_is_accepted() {
    let tmp = TempDirGuard::new("owner-later");
    tmp.write(
        "later.reqspec",
        &format!(
            "{CLAIMS}term Cart owner late \"The items a customer has chosen.\"\nperson late {{\n  email = \"late@example.com\"\n}}\n"
        ),
    );
    let r = run_in(tmp.path(), &["check", "later.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        "ok: module=shop people=3 sources=1 segments=1 claims=2 terms=1 enums=0\n"
    );
}

#[test]
fn duplicate_term_name_is_refused_exit_65_under_closure_and_parse_error_under_check() {
    assert_refused(
        "dup-term",
        "term Cart owner omar \"First.\"\n  attr size : Integer\n\nterm Cart owner pia \"Second.\"\n  attr other : Integer\n",
        31,
        "duplicate term \"Cart\" (first at line 28)",
    );
}

#[test]
fn duplicate_enum_name_is_refused_exit_65_under_closure_and_parse_error_under_check() {
    assert_refused(
        "dup-enum",
        "enum Size = s, m\n# a comment\nenum Size = l\n",
        30,
        "duplicate enum \"Size\" (first at line 28)",
    );
}

#[test]
fn enum_and_attr_errors_name_their_line() {
    assert_refused(
        "empty-enum",
        "\nenum Size =\n",
        29,
        "enum \"Size\" has no value",
    );
    assert_refused(
        "empty-value",
        "enum Size = s,, l\n",
        28,
        "empty value in enum \"Size\"",
    );
    assert_refused(
        "dup-value",
        "enum Size = s, m, s\n",
        28,
        "duplicate value \"s\" in enum \"Size\"",
    );
    assert_refused(
        "type",
        "term Cart owner omar \"Chosen items.\"\n  attr size : Sise\nenum Size = s, m\n",
        29,
        "unknown type \"Sise\" of attr \"size\" in term \"Cart\" (expected Bool, Integer, Float, String, List, Map or a declared enum)",
    );
    assert_refused(
        "dup-attr",
        "term Cart owner omar \"Chosen items.\"\n  attr size : Integer\n  attr size : String\n",
        30,
        "duplicate attr \"size\" in term \"Cart\" (first at line 29)",
    );
    assert_refused(
        "definition",
        "term Cart owner omar\n",
        28,
        "term \"Cart\" has no quoted definition",
    );
}

#[test]
fn conflicts_prints_the_same_with_and_without_declarations() {
    let tmp = TempDirGuard::new("conflicts");
    tmp.write("plain.reqspec", CLAIMS);
    // The declarations stand after the claims, so no assertion line moves.
    tmp.write("declared.reqspec", &format!("{CLAIMS}{GLOSSARY}"));
    for args in [
        &["conflicts"][..],
        &["conflicts", "--explain"][..],
        &["conflicts", "--format", "json"][..],
    ] {
        let run = |spec: &str| {
            let mut full = vec![args[0], spec];
            full.extend_from_slice(&args[1..]);
            run_in(tmp.path(), &full)
        };
        let (plain, declared) = (run("plain.reqspec"), run("declared.reqspec"));
        assert_eq!(plain.code, declared.code, "{args:?}");
        assert_eq!(plain.stderr, declared.stderr, "{args:?}");
        // `spec_hash` is a hash of the file text, which differs.
        let cut = |text: &str| match text.split_once("\"spec_hash\":\"") {
            Some((head, tail)) => {
                let tail = tail.split_once('"').map_or("", |(_, rest)| rest);
                format!("{head}{tail}")
            }
            None => text.to_owned(),
        };
        assert_eq!(cut(&plain.stdout), cut(&declared.stdout), "{args:?}");
        assert!(!plain.stdout.is_empty(), "{args:?}");
    }
    let r = run_in(tmp.path(), &["conflicts", "declared.reqspec", "--explain"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .starts_with("status=Unsat constraints=3 conflicts=1\n"),
        "{}",
        r.stdout
    );
}
