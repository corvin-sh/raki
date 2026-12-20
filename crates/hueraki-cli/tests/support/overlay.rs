//! A test-only writer of the quote overlay that `raki check` reads
//! (ADR-0017, ADR-0018).
//!
//! The snap command that wrote the overlay for users was cut by issue
//! #310 (tag `pre-cut/snap`). `raki check` still reads an overlay written by
//! hand, so the check tests write one here, in the same files and formats:
//! `snap/<id>.txt` and `snap/<id>.meta`, `refetch/<id>.<n>.txt|.meta`,
//! `tombstones/<id>` and `salts/<kid>`. Every hash comes from
//! `hueraki_core::intent`, the code `check` verifies with.
//!
//! Include it with `#[path = "support/overlay.rs"] mod overlay;`.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

const SNAP_SCHEMA: &str = "raki.snap.v1";
const REFETCH_SCHEMA: &str = "raki.snap-refetch.v1";
const TODAY: &str = "2026-12-16";

/// One snapshot of the overlay, as its `.meta` file holds it.
struct Record {
    id: String,
    url: String,
    alias: String,
    hash: String,
    private: bool,
}

/// Write to the overlay of `cwd` what the cut command `snap <args>` wrote
/// and return what it printed. `args` is `add`, `refresh` or `purge` with
/// their flags (`--overlay <dir>` relative to `cwd`, else `.raki/overlay`).
/// Panics on anything the test did not mean.
pub fn snap(cwd: &Path, args: &[&str]) -> String {
    let (subcommand, rest) = args.split_first().expect("a subcommand");
    let mut values: Vec<(&str, &str)> = Vec::new();
    let mut switches: Vec<&str> = Vec::new();
    let mut positional: Vec<&str> = Vec::new();
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        match *arg {
            "--private" | "--deleted" => switches.push(arg),
            flag if flag.starts_with("--") => {
                values.push((flag, iter.next().expect("a flag value")));
            }
            other => positional.push(other),
        }
    }
    let value = |flag: &str| {
        values
            .iter()
            .find(|(name, _)| *name == flag)
            .map(|(_, value)| (*value).to_owned())
    };
    let overlay = cwd.join(value("--overlay").unwrap_or_else(|| ".raki/overlay".to_owned()));
    std::fs::create_dir_all(&overlay).expect("overlay dir");
    std::fs::write(overlay.join(".gitignore"), "*\n").expect("overlay gitignore");
    let quote = || {
        let file = value("--quote-file").expect("--quote-file");
        std::fs::read_to_string(cwd.join(file)).expect("read quote file")
    };
    match *subcommand {
        "add" => add(
            &overlay,
            &value("--url").expect("--url"),
            value("--alias").as_deref(),
            &quote(),
            switches.contains(&"--private"),
            &[
                ("date", value("--date")),
                ("role", value("--role")),
                ("stated-by", value("--stated-by")),
            ],
        ),
        "refresh" => {
            let text = if switches.contains(&"--deleted") {
                None
            } else {
                Some(quote())
            };
            refresh(&overlay, &value("--url").expect("--url"), text.as_deref())
        }
        "purge" => purge(
            &overlay,
            positional.first().expect("a quote hash"),
            &value("--by").expect("--by"),
        ),
        other => panic!("no overlay writer for `{other}`"),
    }
}

/// Store `text` as the snapshot of `url` and return its `source` line.
pub fn add(
    overlay: &Path,
    url: &str,
    alias: Option<&str>,
    text: &str,
    private: bool,
    extra: &[(&str, Option<String>)],
) -> String {
    let salt = private.then(|| salt(overlay));
    let hash = hueraki_core::intent::quote_hash(text, salt.as_deref());
    let alias = alias.map_or_else(
        || {
            let digest = hash.rsplit(':').next().unwrap_or_default();
            format!("snap_{}", &digest[..8])
        },
        str::to_owned,
    );
    let visibility = if private { "private" } else { "public" };
    let id = records(overlay)
        .into_iter()
        .find(|known| known.url == url && known.hash == hash)
        .map_or_else(|| random_hex(16), |known| known.id);
    let mut meta = format!(
        "schema: {SNAP_SCHEMA}\nurl: {url}\nalias: {alias}\nquote-hash: {hash}\nvisibility: {visibility}\n"
    );
    let mut line = format!("source {alias} = url(\"{url}\") quote_hash \"{hash}\"");
    let get = |key: &str| {
        extra
            .iter()
            .find(|(name, _)| *name == key)
            .and_then(|(_, value)| value.clone())
    };
    for key in ["date", "role", "stated-by"] {
        if let Some(value) = get(key) {
            meta.push_str(&format!("{key}: {value}\n"));
        }
    }
    meta.push_str(&format!("snapped-on: {TODAY}\n"));
    if let Some(date) = get("date") {
        line.push_str(&format!(" date {date}"));
    }
    if let Some(role) = get("role") {
        line.push_str(&format!(" role {role}"));
    }
    line.push_str(&format!(" visibility {visibility}"));
    if let Some(stated_by) = get("stated-by") {
        line.push_str(&format!(" stated_by {stated_by}"));
    }
    let dir = overlay.join("snap");
    std::fs::create_dir_all(&dir).expect("snap dir");
    std::fs::write(dir.join(format!("{id}.txt")), text).expect("snapshot text");
    std::fs::write(dir.join(format!("{id}.meta")), meta).expect("snapshot record");
    format!("{line}\n")
}

/// Record a re-fetch of every snapshot of `url`: its text, or with `None`
/// that the statement is gone.
pub fn refresh(overlay: &Path, url: &str, text: Option<&str>) -> String {
    let dir = overlay.join("refetch");
    std::fs::create_dir_all(&dir).expect("refetch dir");
    let mut printed = String::new();
    let matching: Vec<Record> = records(overlay)
        .into_iter()
        .filter(|record| record.url == url)
        .collect();
    assert!(!matching.is_empty(), "no snapshot of {url}");
    for record in matching {
        let prefix = format!("{}.", record.id);
        let count = names(&dir)
            .iter()
            .filter_map(|name| name.strip_prefix(&prefix)?.strip_suffix(".meta"))
            .filter_map(|count| count.parse::<u64>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        if let Some(text) = text {
            std::fs::write(dir.join(format!("{prefix}{count}.txt")), text).expect("refetch text");
        }
        let state = if text.is_some() { "fetched" } else { "deleted" };
        std::fs::write(
            dir.join(format!("{prefix}{count}.meta")),
            format!("schema: {REFETCH_SCHEMA}\nurl: {url}\nfetched-on: {TODAY}\nstate: {state}\n"),
        )
        .expect("refetch record");
        printed.push_str(&format!("refetch {} {TODAY} {state}\n", record.hash));
    }
    printed
}

/// Delete every snapshot with `hash` and its re-fetches, and leave a
/// tombstone `purged <date> by <signer>` that names the URL and the alias.
pub fn purge(overlay: &Path, hash: &str, signer: &str) -> String {
    let line = format!("purged {TODAY} by {signer}");
    let matching: Vec<Record> = records(overlay)
        .into_iter()
        .filter(|record| record.hash == hash)
        .collect();
    assert!(!matching.is_empty(), "no snapshot with the hash {hash}");
    let tombstones = overlay.join("tombstones");
    std::fs::create_dir_all(&tombstones).expect("tombstones dir");
    let mut printed = String::new();
    for record in matching {
        let visibility = if record.private { "private" } else { "public" };
        std::fs::write(
            tombstones.join(&record.id),
            format!(
                "{line}\nurl: {}\nalias: {}\nvisibility: {visibility}\n",
                record.url, record.alias
            ),
        )
        .expect("tombstone");
        let prefix = format!("{}.", record.id);
        let refetch = overlay.join("refetch");
        for name in names(&refetch) {
            if name.starts_with(&prefix) {
                std::fs::remove_file(refetch.join(name)).expect("remove refetch");
            }
        }
        for suffix in ["txt", "meta"] {
            let path = overlay.join("snap").join(format!("{}.{suffix}", record.id));
            std::fs::remove_file(path).expect("remove snapshot");
        }
        printed.push_str(&format!("{line}\n"));
    }
    printed
}

/// The salt of the overlay, made (mode 0600) when it has none.
fn salt(overlay: &Path) -> Vec<u8> {
    let dir = overlay.join("salts");
    if let Some(kid) = std::fs::read_to_string(dir.join("current"))
        .ok()
        .map(|text| text.trim().to_owned())
    {
        return std::fs::read(dir.join(kid)).expect("current salt");
    }
    let bytes = random_bytes(32);
    let kid = hueraki_core::intent::salt_kid(&bytes);
    std::fs::create_dir_all(&dir).expect("salts dir");
    let path: PathBuf = dir.join(&kid);
    std::fs::write(&path, &bytes).expect("salt file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("salt mode");
    }
    std::fs::write(dir.join("current"), format!("{kid}\n")).expect("current salt");
    bytes
}

fn records(overlay: &Path) -> Vec<Record> {
    let dir = overlay.join("snap");
    let mut records = Vec::new();
    for name in names(&dir) {
        let Some(id) = name.strip_suffix(".meta") else {
            continue;
        };
        let text = std::fs::read_to_string(dir.join(&name)).expect("snapshot record");
        let get = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(&format!("{key}: ")))
                .unwrap_or_default()
                .to_owned()
        };
        records.push(Record {
            id: id.to_owned(),
            url: get("url"),
            alias: get("alias"),
            hash: get("quote-hash"),
            private: get("visibility") == "private",
        });
    }
    records
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn random_bytes(count: usize) -> Vec<u8> {
    use std::io::Read as _;
    let mut bytes = vec![0_u8; count];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .expect("random bytes");
    bytes
}

fn random_hex(count: usize) -> String {
    random_bytes(count)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Store `text` as the snapshot of `url` under `alias` with the recorded
/// `hash` as given (a legacy or hand-made hash), and return its `source`
/// line.
pub fn add_with_hash(
    overlay: &Path,
    url: &str,
    alias: &str,
    text: &str,
    hash: &str,
    private: bool,
) -> String {
    let visibility = if private { "private" } else { "public" };
    let id = random_hex(16);
    let dir = overlay.join("snap");
    std::fs::create_dir_all(&dir).expect("snap dir");
    std::fs::write(dir.join(format!("{id}.txt")), text).expect("snapshot text");
    std::fs::write(
        dir.join(format!("{id}.meta")),
        format!(
            "schema: {SNAP_SCHEMA}\nurl: {url}\nalias: {alias}\nquote-hash: {hash}\nvisibility: {visibility}\nsnapped-on: {TODAY}\n"
        ),
    )
    .expect("snapshot record");
    format!("source {alias} = url(\"{url}\") quote_hash \"{hash}\" visibility {visibility}\n")
}
