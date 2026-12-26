//! Keeps the pinned sources of `raki.reqspec` that cite
//! `docs/reference/cli.md` in step with that page.
//!
//! A source line of the form
//!
//! ```text
//! source ALIAS = markdown("docs/reference/cli.md") lines A..B hash "H"
//! ```
//!
//! pins the cited lines: `H` is the FNV-1a 64 digest of lines `A..B` with
//! their line ends, the value `raki source hash docs/reference/cli.md --lines
//! A..B` prints. When the page is edited above a cited passage the lines move
//! and the pin goes stale without any check noticing. This test reads both
//! files from the repository root and fails, naming each alias, when a pin
//! does not match its lines or cites lines past the end of the page.
//!
//! Only sources that cite `docs/reference/cli.md` and carry a `hash` clause
//! are checked. Same style as the sibling tests: no external crates.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::{Path, PathBuf};

const CITED: &str = "docs/reference/cli.md";

/// The fewest pinned sources the spec must hold, so that the test cannot pass
/// by matching no source line. The spec holds 47 of them when this is written.
const MIN_PINNED: usize = 40;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[derive(Debug, PartialEq)]
struct Pin {
    alias: String,
    first: usize,
    last: usize,
    hash: String,
}

/// Parses one spec line. `None`: not a pinned source of the cited page.
/// `Some(Err(..))`: a pinned source of the page that this test cannot read.
///
/// The line is split the way the spec parser splits it (leading blanks
/// dropped, alias and right-hand side trimmed around the first `=`), so a
/// source the parser accepts is not passed over here.
fn parse_pin(line: &str) -> Option<Result<Pin, String>> {
    let rest = line.trim().strip_prefix("source ")?;
    let (alias, rest) = rest.split_once('=')?;
    let rest = rest
        .trim()
        .strip_prefix(&format!("markdown(\"{CITED}\")"))?;
    let words: Vec<&str> = rest.split_whitespace().collect();
    if !words.contains(&"hash") {
        return None;
    }
    let alias = alias.trim().to_string();
    let parsed = (|| {
        let ["lines", range, "hash", hash] = words[..] else {
            return None;
        };
        let (first, last) = range.split_once("..")?;
        let first: usize = first.parse().ok()?;
        let last: usize = last.parse().ok()?;
        let hash = hash.strip_prefix('"')?.strip_suffix('"')?;
        Some((first, last, hash.to_string()))
    })();
    Some(match parsed {
        Some((first, last, hash)) => Ok(Pin {
            alias,
            first,
            last,
            hash,
        }),
        None => Err(format!(
            "{alias}: cannot read the `lines A..B hash \"H\"` clause"
        )),
    })
}

/// Returns the number of pinned sources found and one message per bad pin.
fn check_pins(spec: &str, page: &[u8]) -> (usize, Vec<String>) {
    let lines: Vec<&[u8]> = page.split_inclusive(|b| *b == b'\n').collect();
    let mut found = 0;
    let mut problems = Vec::new();
    for line in spec.lines() {
        let pin = match parse_pin(line) {
            None => continue,
            Some(Err(problem)) => {
                found += 1;
                problems.push(problem);
                continue;
            }
            Some(Ok(pin)) => pin,
        };
        found += 1;
        let Pin {
            alias,
            first,
            last,
            hash,
        } = pin;
        if first == 0 || last < first {
            problems.push(format!("{alias}: lines {first}..{last} is not a range"));
            continue;
        }
        if last > lines.len() {
            problems.push(format!(
                "{alias}: lines {first}..{last} is past the end of {CITED} ({} lines)",
                lines.len()
            ));
            continue;
        }
        let actual = format!("{:016x}", fnv1a64(&lines[first - 1..last].concat()));
        if actual != hash {
            problems.push(format!(
                "{alias}: lines {first}..{last} hash \"{hash}\", but the cited lines hash to \"{actual}\""
            ));
        }
    }
    (found, problems)
}

#[test]
fn pinned_cli_reference_sources_match_their_cited_lines() {
    let root = repo_root();
    let spec = std::fs::read_to_string(root.join("raki.reqspec")).expect("read raki.reqspec");
    let page = std::fs::read(root.join(CITED)).expect("read docs/reference/cli.md");
    let (found, problems) = check_pins(&spec, &page);
    assert!(
        found >= MIN_PINNED,
        "found only {found} pinned sources citing {CITED} in raki.reqspec, expected at least {MIN_PINNED}"
    );
    assert!(
        problems.is_empty(),
        "{} of {found} pinned sources citing {CITED} are stale; point each at the text its claims \
         rely on and renew the hash with `raki source hash {CITED} --lines A..B`:\n  {}",
        problems.len(),
        problems.join("\n  ")
    );
}

#[test]
fn digest_is_the_one_raki_source_hash_prints() {
    assert_eq!(format!("{:016x}", fnv1a64(b"")), "cbf29ce484222325");
    assert_eq!(format!("{:016x}", fnv1a64(b"a")), "af63dc4c8601ec8c");
    // The binary prints the same digest for the first line of the page.
    let root = repo_root();
    let page = std::fs::read(root.join(CITED)).expect("read docs/reference/cli.md");
    let first = page
        .split_inclusive(|b| *b == b'\n')
        .next()
        .expect("line 1");
    let output = raki_env::command()
        .current_dir(&root)
        .args(["source", "hash", CITED, "--lines", "1..1"])
        .output()
        .expect("spawn raki");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("{:016x}", fnv1a64(first))
    );
}

#[test]
fn a_matching_pin_passes_and_other_lines_are_not_counted() {
    let page = b"one\ntwo\nthree\n";
    let hash = format!("{:016x}", fnv1a64(b"two\nthree\n"));
    let spec = format!(
        "source a = markdown(\"{CITED}\") lines 2..3 hash \"{hash}\"\n\
         source b = markdown(\"{CITED}\") lines 1..9\n\
         source c = markdown(\"docs/other.md\") lines 1..9 hash \"0000000000000000\"\n\
         claim x\n"
    );
    assert_eq!(check_pins(&spec, page), (1, Vec::new()));
}

#[test]
fn a_stale_pin_is_reported_however_the_line_is_spaced() {
    let page = b"one\ntwo\nthree\n";
    let spec = format!(
        "source tight=markdown(\"{CITED}\") lines 1..1 hash \"0000000000000000\"\n\
         \x20 source deep  =  markdown(\"{CITED}\")  lines 1..1\thash  \"0000000000000000\"\n"
    );
    let (found, problems) = check_pins(&spec, page);
    assert_eq!(found, 2);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems[0].starts_with("tight: lines 1..1 hash"),
        "{problems:?}"
    );
    assert!(
        problems[1].starts_with("deep: lines 1..1 hash"),
        "{problems:?}"
    );
}

#[test]
fn a_stale_hash_is_reported_with_its_alias() {
    let page = b"one\ntwo\nthree\n";
    let spec =
        format!("source moved = markdown(\"{CITED}\") lines 1..1 hash \"0000000000000000\"\n");
    let (found, problems) = check_pins(&spec, page);
    assert_eq!(found, 1);
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].starts_with("moved: lines 1..1 hash"),
        "{problems:?}"
    );
}

#[test]
fn lines_past_the_end_are_reported_with_their_alias() {
    let page = b"one\ntwo\nthree\n";
    let hash = format!("{:016x}", fnv1a64(b"three\n"));
    let spec = format!(
        "source gone = markdown(\"{CITED}\") lines 3..4 hash \"{hash}\"\n\
         source odd = markdown(\"{CITED}\") lines 3..x hash \"{hash}\"\n"
    );
    let (found, problems) = check_pins(&spec, page);
    assert_eq!(found, 2);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems[0].starts_with("gone: lines 3..4 is past the end"),
        "{problems:?}"
    );
    assert!(problems[1].starts_with("odd: "), "{problems:?}");
}

#[test]
fn a_range_of_several_lines_hashes_as_raki_source_hash_prints() {
    // Lines 2..5 of the page, joined with their line ends, against the binary.
    let root = repo_root();
    let page = std::fs::read(root.join(CITED)).expect("read docs/reference/cli.md");
    let lines: Vec<&[u8]> = page.split_inclusive(|b| *b == b'\n').collect();
    assert!(lines.len() >= 5, "{CITED} has only {} lines", lines.len());
    let cited = lines[1..5].concat();
    assert_ne!(cited, lines[1], "the range must hold more than one line");
    let output = raki_env::command()
        .current_dir(&root)
        .args(["source", "hash", CITED, "--lines", "2..5"])
        .output()
        .expect("spawn raki");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("{:016x}", fnv1a64(&cited))
    );
}

#[test]
fn a_line_range_that_starts_at_zero_is_reported_with_its_alias() {
    let page = b"one\ntwo\nthree\n";
    let hash = format!("{:016x}", fnv1a64(b"one\n"));
    let spec = format!("source zero = markdown(\"{CITED}\") lines 0..1 hash \"{hash}\"\n");
    let (found, problems) = check_pins(&spec, page);
    assert_eq!(found, 1);
    assert_eq!(
        problems,
        vec!["zero: lines 0..1 is not a range".to_string()]
    );
}

#[test]
fn a_reversed_line_range_is_reported_with_its_alias() {
    // Three lines on the page, so the past-the-end guard does not answer
    // first. The hash is the digest of no lines, which is what a reversed
    // range would select if it were let through.
    let page = b"one\ntwo\nthree\n";
    let hash = format!("{:016x}", fnv1a64(b""));
    let spec = format!("source back = markdown(\"{CITED}\") lines 3..2 hash \"{hash}\"\n");
    let (found, problems) = check_pins(&spec, page);
    assert_eq!(found, 1);
    assert_eq!(
        problems,
        vec!["back: lines 3..2 is not a range".to_string()]
    );
}

#[test]
fn words_after_the_hash_are_reported_with_their_alias() {
    // The hash is the right one for line 1, so a parser that let the extra
    // word through would report nothing.
    let page = b"one\ntwo\nthree\n";
    let hash = format!("{:016x}", fnv1a64(b"one\n"));
    let spec = format!("source extra = markdown(\"{CITED}\") lines 1..1 hash \"{hash}\" extra\n");
    let (found, problems) = check_pins(&spec, page);
    assert_eq!(found, 1);
    assert_eq!(
        problems,
        vec!["extra: cannot read the `lines A..B hash \"H\"` clause".to_string()]
    );
}
