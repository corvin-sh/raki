// Validation harness (NOT shipped, zero-dep) — DEC-RAKI-008 RISK-2/RISK-7 corpus.
// Runs the first-cut classify_disposition over a repo's candidate list and emits
// `id<TAB>disposition<TAB>confidence<TAB>upstream_ref` for a precision/recall join
// against the human/LLM-judged labels.
//
// usage: cargo run --release --example classify_corpus -- <cands.txt> <repo-root>
// where cands.txt lines are: `INV-CAND-<id>  <seam>  <kind>  <detection>  <conf>  <file>:<line>`

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cands_path = &args[1];
    let repo_root = &args[2];
    let raw = std::fs::read_to_string(cands_path).expect("read cands.txt");
    for line in raw.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 {
            continue;
        }
        let id = fields[0];
        let uref = fields[5];
        let (rel, ln) = match uref.rsplit_once(':') {
            Some((f, l)) => (f, l.parse::<usize>().unwrap_or(1)),
            None => (uref, 1usize),
        };
        let full = format!("{}/{}", repo_root, rel);
        let content = std::fs::read_to_string(&full).unwrap_or_default();
        let (disp, conf) = hueraki_extract::classify_disposition(Path::new(rel), &content, ln);
        println!("{}\t{}\t{:.3}\t{}", id, disp.as_str(), conf, uref);
    }
}
