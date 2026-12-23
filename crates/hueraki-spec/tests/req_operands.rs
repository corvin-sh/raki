use hueraki_core::Value;
use hueraki_spec::parse_reqspec;

const HEADER: &str = "module accounts\nperson sam {\n  email = \"sam@example.com\"\n}\npriority P0 = 0\nsource note = markdown(\"docs/n.md\") lines 1..1\n";

fn claim(body: &str) -> String {
    format!(
        "{HEADER}policy stock\n  owner sam\n  priority P0\n  source note\n{{\n  forall i : accounts.ResetLink\n  {body}\n}}\n"
    )
}

fn assert_unsupported(body: &str, expression: &str) {
    let diagnostics =
        parse_reqspec(&claim(body)).expect_err("unsupported operand must refuse the spec");
    assert_eq!(diagnostics.len(), 1, "{body}: {diagnostics:?}");
    assert_eq!(diagnostics[0].line, 13, "{body}");
    assert_eq!(
        diagnostics[0].message,
        format!("unsupported assertion expression: {expression}"),
        "{body}"
    );
}

#[test]
fn refuses_forall_arithmetic_property_spaced_and_adjacent() {
    for (body, expression) in [
        (
            "must i.stock + i.reserved == i.total",
            "i.stock + i.reserved",
        ),
        ("must i.stock+i.reserved == i.total", "i.stock+i.reserved"),
        (
            "must i.stock + i.reserved + i.other == i.total",
            "i.stock + i.reserved + i.other",
        ),
        ("must i.stock-i.reserved == 5", "i.stock-i.reserved"),
    ] {
        assert_unsupported(body, expression);
    }
}

#[test]
fn refuses_forall_attribute_value_and_numeric_arithmetic() {
    for (body, expression) in [
        ("must i.stock == i.total", "i.total"),
        ("must i.stock == 5 + 1", "5 + 1"),
        ("must i.stock == 5+1", "5+1"),
        ("must i.stock == 5+1+2", "5+1+2"),
        ("must i.stock == 5 - 1", "5 - 1"),
        ("must i.stock == 5*1", "5*1"),
        ("must i.stock == i.total + 1", "i.total + 1"),
    ] {
        assert_unsupported(body, expression);
    }
}

#[test]
fn checks_operands_even_when_forall_follows_assertion() {
    let input = format!(
        "{HEADER}policy stock\n  owner sam\n  priority P0\n  source note\n{{\n  must i.stock == i.total\n  forall i : accounts.ResetLink\n}}\n"
    );
    let diagnostics = parse_reqspec(&input).expect_err("the later binder applies to the assertion");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].line, 12);
    assert_eq!(
        diagnostics[0].message,
        "unsupported assertion expression: i.total"
    );
}

#[test]
fn preserves_literals_enums_versions_and_free_text() {
    let document = parse_reqspec(&claim(
        "must i.stock == \"5 + 1\"\n  must i.stock == \"i.total\"\n  must i.stock == -5\n  must i.stock == accounts.State.ready\n  must i.stock == v1.2.3\n  must i.stock == 1.2.3\n  must i.stock == in-progress\n  must i.stock == quarter + demand",
    ))
    .expect("non-expressions remain valid");
    let assertions = &document.claims[0].assertions;
    assert_eq!(assertions.len(), 8);
    assert_eq!(assertions[0].value, Value::String("5 + 1".into()));
    assert_eq!(assertions[1].value, Value::String("i.total".into()));
    assert_eq!(assertions[2].value, Value::Integer(-5));
    assert_eq!(
        assertions[3].value,
        Value::String("accounts.State.ready".into())
    );
    assert_eq!(assertions[4].value, Value::String("v1.2.3".into()));
    assert_eq!(assertions[5].value, Value::String("1.2.3".into()));
    let untyped =
        claim("must i.stock == quarter + demand").replace("  forall i : accounts.ResetLink\n", "");
    assert_eq!(
        parse_reqspec(&untyped).unwrap().claims[0].assertions.len(),
        1
    );
    let untyped_arithmetic =
        claim("must stock == 5 + 1").replace("  forall i : accounts.ResetLink\n", "");
    assert_eq!(
        parse_reqspec(&untyped_arithmetic).unwrap().claims[0]
            .assertions
            .len(),
        1
    );
}
