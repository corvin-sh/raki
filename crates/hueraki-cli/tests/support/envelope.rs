//! Shared assertion for the error envelope of ADR-0031 section 3, used by
//! the integration tests that pin an exit 2 under `--format json`.

/// `stdout` of a run that ended with exit 2 under a valid `--format json`:
/// exactly one line, the `raki.spec-report.v1` envelope of `command` with
/// the error `status`, `summary` `{}`, `items` `[]`, and a first diagnostic
/// that is an object of `kind` (the kind ADR-0031 section 3 pairs with the
/// status) with the five keys in order. Returns the line.
pub fn assert_error_envelope<'a>(
    stdout: &'a str,
    command: &str,
    status: &str,
    kind: &str,
) -> &'a str {
    assert_eq!(stdout.lines().count(), 1, "not one line: {stdout:?}");
    assert!(stdout.ends_with('\n'), "{stdout:?}");
    let head = format!(
        "{{\"schema\":\"raki.spec-report.v1\",\"command\":\"{command}\",\
         \"status\":\"{status}\",\"summary\":{{}},\"items\":[],\
         \"diagnostics\":[{{\"kind\":\"{kind}\",\"file\":"
    );
    assert!(
        stdout.starts_with(&head),
        "no `{status}` envelope of `{command}`: {stdout}"
    );
    let line = stdout.trim_end_matches('\n');
    let (_, first) = line.split_at(head.len());
    let after_file = first
        .strip_prefix("null")
        .or_else(|| {
            first
                .strip_prefix('"')
                .and_then(|rest| rest.split_once('"').map(|(_, r)| r))
        })
        .unwrap_or_else(|| panic!("`file` is neither null nor a string: {line}"));
    assert!(after_file.starts_with(",\"line\":"), "{line}");
    assert!(
        after_file.contains(",\"severity\":\"error\",\"message\":\""),
        "{line}"
    );
    assert!(!line.contains("\"exit_code\""), "{line}");
    line
}
