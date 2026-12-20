#!/usr/bin/env python3
"""List the code of raki that no lineage record of the store claims.

Self-reversal step 4 (issue #230). Measuring only: reads files of the working
tree, writes no file, uses the python3 standard library only. Run from the
repository root:

    python3 tools/unclaimed-code.py

What is listed
  * every top-level command of raki: the string arms of the
    `match args.next().as_deref()` in `fn run()` of
    crates/hueraki-cli/src/main.rs. Arms whose string starts with `-`
    (`--help`, `-h`, `--version`, `-V`) are flags, not commands.
  * for each crate under crates/: every plain `pub` item (fn, struct, enum,
    trait, const, static, type, mod) of src/lib.rs or src/main.rs that lies
    outside `#[cfg(test)]` code. `pub(crate)`, `pub(super)`, `pub use` and
    struct fields are not items. A `pub fn` inside an `impl` block is named
    `Type::name`.

The rule (claimed or unclaimed)
  An item or a command counts as claimed only when a `type: lineage` record
  of .hueraki/store/store.txt names the same file and either
    (a) its line-start..line-end range contains the item's declaration line
        (for a command: a line of its match arm, or the declaration line of
        a handler the arm calls), or
    (b) its symbol equals the item's name (for a command: the name of a
        handler the arm calls).
  A handler of a command is a function declared in main.rs outside test
  code that the arm calls by name (`name(...)`, `module::name(...)` or
  `Type::name(...)`) and that the arm of no other command calls. A function
  that the arms of several commands call (print_help, usage_exit,
  take_spec_format, spec_fail, ...) is shared plumbing: a span on it says
  nothing about one command, so it is not a handler.
  Everything else is unclaimed. Each matching record is printed as
  `<invariant>(<span-kind>,<basis>)`, basis `line`, `symbol` or
  `line+symbol`. Nothing is judged beyond the rule: this script does not say
  whether a claim is built. Note on basis `line`: the store keeps the range
  a symbol-anchored record had when it was attached, so a `line`-only match
  can come from a range that has since moved off its symbol.

Output is a pure function of the tree: same tree, same bytes. Exit 0 when
the measurement ran, 2 when a file it needs is missing or cannot be parsed.
"""

import os
import re
import sys

STORE = ".hueraki/store/store.txt"
CRATES_DIR = "crates"
CLI_MAIN = "crates/hueraki-cli/src/main.rs"
HANDLER_MAX_ARMS = 1

ITEM_FN = re.compile(
    r"^\s*pub\s+(?:(?:const|async|unsafe)\s+)*(?:extern\s+)?fn\s+([A-Za-z_]\w*)"
)
ITEM_OTHER = re.compile(
    r"^\s*pub\s+(?:unsafe\s+)?(struct|enum|trait|const|static|type|mod)\s+"
    r"(?:mut\s+)?([A-Za-z_]\w*)"
)
ANY_FN = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:const|async|unsafe)\s+)*(?:extern\s+)?"
    r"fn\s+([A-Za-z_]\w*)"
)
CFG_TEST = re.compile(r"#\[cfg\((?:all\(\s*)?test\b")
CALL = re.compile(r"(?<![\w.!])([A-Za-z_]\w*(?:::[A-Za-z_]\w*)*)\s*\(")
ARM_STRING = re.compile(r'Some\("([^"]*)"\)')


def fail(message):
    sys.stderr.write("unclaimed-code: " + message + "\n")
    sys.exit(2)


def read_text(path):
    try:
        with open(path, "r", encoding="utf-8") as handle:
            return handle.read()
    except OSError as error:
        fail("cannot read %s: %s" % (path, error))


def mask_rust(text):
    """Blank comments, string and char literals; keep every newline.

    The result has the same length and the same line structure as `text`, so
    braces and keywords found in it are code, never text.
    """
    out = list(text)
    n = len(text)
    i = 0

    def blank(start, end):
        for k in range(start, min(end, n)):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        c = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if c == "/" and nxt == "/":
            j = text.find("\n", i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
        elif c == "/" and nxt == "*":
            depth = 1
            j = i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                elif text.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            blank(i + 1, j)
            i = j + 1
        elif c == "r" and (nxt == '"' or nxt == "#") and not (
            i and (text[i - 1].isalnum() or text[i - 1] == "_")
        ):
            j = i + 1
            while j < n and text[j] == "#":
                j += 1
            if j < n and text[j] == '"':
                closing = '"' + "#" * (j - i - 1)
                end = text.find(closing, j + 1)
                end = n if end < 0 else end
                blank(j + 1, end)
                i = end + len(closing)
            else:
                i += 1
        elif c == "'":
            # A char literal ('x', '\n', '\u{1F}') or a lifetime ('a).
            if nxt == "\\":
                j = text.find("'", i + 3)
                j = n if j < 0 else j
                blank(i + 1, j)
                i = j + 1
            elif i + 2 < n and text[i + 2] == "'":
                blank(i + 1, i + 2)
                i += 3
            else:
                i += 1
        else:
            i += 1
    return "".join(out)


def impl_type(header):
    """`impl<T> Trait for path::Type<T> where ...` -> `Type`."""
    rest = header.strip()
    rest = re.sub(r"^(?:unsafe\s+)?impl\b", "", rest).strip()
    if rest.startswith("<"):
        depth = 0
        for k, ch in enumerate(rest):
            if ch == "<":
                depth += 1
            elif ch == ">" and rest[k - 1] != "-":
                depth -= 1
                if depth == 0:
                    rest = rest[k + 1:]
                    break
    depth = 0
    k = 0
    while k < len(rest):
        ch = rest[k]
        if ch == "<":
            depth += 1
        elif ch == ">" and rest[k - 1] != "-":
            depth -= 1
        elif depth == 0 and re.match(r"\sfor\s", rest[k:k + 5]):
            rest = rest[k + 5:]
            k = 0
            continue
        k += 1
    rest = re.split(r"\bwhere\b", rest)[0].strip()
    rest = re.sub(r"^(?:&\s*)?(?:mut\s+)?(?:dyn\s+)?", "", rest)
    match = re.match(r"((?:[A-Za-z_]\w*::)*)([A-Za-z_]\w*)", rest)
    return match.group(2) if match else "?"


def scan_rust(path):
    """Return (pub items, all fns, raw lines, masked lines) of one file.

    pub items: dicts with line, kind, name; outside `#[cfg(test)]` code.
    all fns:   dicts with line, name (qualified by impl type or module).
    """
    text = read_text(path)
    masked = mask_rust(text)
    raw_lines = text.split("\n")
    masked_lines = masked.split("\n")

    items = []
    fns = []
    # Each open brace pushes (kind, name, in_test).
    stack = []
    header = ""
    pending_test = False

    def in_test():
        return pending_test or any(frame[2] for frame in stack)

    def scope():
        """(impl type or None, module path) of the innermost item scope."""
        mods = [frame[1] for frame in stack if frame[0] == "mod"]
        for frame in reversed(stack):
            if frame[0] == "impl":
                return frame[1], mods
            if frame[0] in ("fn", "mod", "trait"):
                break
        return None, mods

    for number, line in enumerate(masked_lines, start=1):
        if not in_test() and not CFG_TEST.search(line):
            owner, mods = scope()
            inside_fn = any(frame[0] == "fn" for frame in stack)
            found_fn = ANY_FN.match(line)
            if found_fn and not inside_fn:
                bare = found_fn.group(1)
                if owner:
                    qualified = owner + "::" + bare
                elif mods:
                    qualified = "::".join(mods) + "::" + bare
                else:
                    qualified = bare
                fns.append({"line": number, "name": qualified})
            pub_fn = ITEM_FN.match(line)
            pub_other = ITEM_OTHER.match(line)
            if pub_fn and not inside_fn:
                name = pub_fn.group(1)
                items.append({
                    "line": number,
                    "kind": "fn",
                    "name": owner + "::" + name if owner else name,
                })
            elif pub_other and not inside_fn:
                items.append({
                    "line": number,
                    "kind": pub_other.group(1),
                    "name": pub_other.group(2),
                })
        for ch in line:
            if ch == "{":
                head = re.sub(r"#!?\[[^\]]*\]", " ", header).strip()
                test = pending_test or bool(CFG_TEST.search(header))
                if re.match(r"(?:unsafe\s+)?impl\b", head):
                    frame = ("impl", impl_type(head), test)
                elif re.search(r"\bfn\s+[A-Za-z_]\w*", head):
                    frame = ("fn", "", test)
                elif re.match(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*$", head):
                    frame = ("mod", head.split()[-1], test)
                elif re.search(r"\btrait\s+[A-Za-z_]\w*", head):
                    frame = ("trait", "", test)
                else:
                    frame = ("block", "", test)
                stack.append(frame)
                header = ""
                pending_test = False
            elif ch == "}":
                if stack:
                    stack.pop()
                header = ""
            elif ch == ";":
                header = ""
                pending_test = False
            else:
                header += ch
        header += " "
        if CFG_TEST.search(header):
            pending_test = True
    if stack:
        fail("%s: unbalanced braces after masking" % path)
    return items, fns, raw_lines, masked_lines


def read_lineage(path):
    """All `type: lineage` records of the store, in file order."""
    records = []
    for block in read_text(path).split("\n\n"):
        fields = {}
        for line in block.split("\n"):
            if ": " in line:
                key, value = line.split(": ", 1)
                fields.setdefault(key, value)
        if fields.get("type") != "lineage":
            continue
        try:
            start = int(fields["line-start"])
            end = int(fields["line-end"])
        except (KeyError, ValueError):
            fail("%s: lineage record without a line range" % path)
        records.append({
            "file": fields.get("file", ""),
            "start": start,
            "end": end,
            "symbol": fields.get("symbol", ""),
            "invariant": fields.get("invariant-id", "?"),
            "kind": fields.get("span-kind", "unset"),
        })
    return records


def claims_of(records, path, lines, names):
    """Records of `path` that contain one of `lines` or carry one of `names`."""
    hits = []
    for record in records:
        if record["file"] != path:
            continue
        by_line = any(record["start"] <= line <= record["end"] for line in lines)
        by_symbol = bool(record["symbol"]) and record["symbol"] in names
        if by_line or by_symbol:
            basis = "+".join(
                word for word, yes in (("line", by_line), ("symbol", by_symbol))
                if yes
            )
            hits.append((record["invariant"], record["kind"], basis))
    return hits


def describe(hits):
    """`REQ-INV-001(impl,symbol) REQ-INV-007(test,line)`: sorted, no repeats."""
    return " ".join("%s(%s,%s)" % hit for hit in sorted(set(hits)))


def find_commands(raw_lines, masked_lines, fns):
    """The command arms of `fn run()`: (name, first line, last line, calls)."""
    start = None
    for index, line in enumerate(masked_lines):
        if re.match(r"fn run\(\)", line):
            start = index
            break
    if start is None:
        fail("%s: `fn run()` not found" % CLI_MAIN)
    match_line = None
    for index in range(start, len(masked_lines)):
        if "match args.next().as_deref()" in masked_lines[index]:
            match_line = index
            break
        if index > start and masked_lines[index].startswith("}"):
            break
    if match_line is None:
        fail("%s: the command match of `fn run()` not found" % CLI_MAIN)
    arm_indent = len(masked_lines[match_line]) - len(masked_lines[match_line].lstrip()) + 4
    pad = " " * arm_indent

    def indent(line):
        return len(line) - len(line.lstrip())

    # The match ends at the first later line that is less indented than an arm.
    end = match_line + 1
    while end < len(masked_lines):
        line = masked_lines[end]
        if line.strip() and indent(line) < arm_indent:
            break
        end += 1

    arm_starts = [
        index for index in range(match_line + 1, end)
        if masked_lines[index].startswith(pad)
        and indent(masked_lines[index]) == arm_indent
        and "=>" in masked_lines[index]
    ]
    known = {}
    for fn in fns:
        known.setdefault(fn["name"], fn["line"])

    commands = []
    for position, first in enumerate(arm_starts):
        limit = arm_starts[position + 1] if position + 1 < len(arm_starts) else end
        last = first
        for index in range(first + 1, limit):
            line = masked_lines[index]
            if not line.strip():
                continue
            if indent(line) > arm_indent:
                last = index
            elif line.strip() in ("}", "},"):
                last = index
                break
            else:
                break
        names = [name for name in ARM_STRING.findall(raw_lines[first])
                 if not name.startswith("-")]
        if not names:
            continue
        calls = []
        body = "\n".join(masked_lines[first:last + 1])
        for call in CALL.findall(body):
            if call in known and call not in calls:
                calls.append(call)
        for name in names:
            commands.append({
                "name": name,
                "first": first + 1,
                "last": last + 1,
                "calls": calls,
            })
    return commands, known


def main():
    if not os.path.isfile(STORE) or not os.path.isdir(CRATES_DIR):
        fail("run from the repository root (%s or %s is missing)" % (STORE, CRATES_DIR))
    records = read_lineage(STORE)
    out = []

    crates = sorted(
        name for name in os.listdir(CRATES_DIR)
        if os.path.isdir(os.path.join(CRATES_DIR, name))
    )
    scans = {}
    for crate in crates:
        for source in ("src/lib.rs", "src/main.rs"):
            path = "/".join((CRATES_DIR, crate, source))
            if os.path.isfile(path):
                scans[path] = (crate, scan_rust(path))
    if CLI_MAIN not in scans:
        fail("%s is missing" % CLI_MAIN)

    out.append("# unclaimed-code: code of raki with no lineage record in " + STORE)
    out.append("# rule: claimed = a `type: lineage` record names the same file and")
    out.append("#   (a) its line-start..line-end contains the declaration line (command:")
    out.append("#       a line of its match arm or the declaration line of a handler), or")
    out.append("#   (b) its symbol equals the item's name (command: a handler's name).")
    out.append("# handler = function of main.rs that the arm calls and the arm of no")
    out.append("#   other command calls.")
    out.append("# by: <invariant>(<span-kind>,<basis>), basis = line, symbol or line+symbol")
    out.append("# lineage records read: %d" % len(records))
    out.append("")

    # ---- commands ----
    _, cli_fns, cli_raw, cli_masked = scans[CLI_MAIN][1]
    commands, known = find_commands(cli_raw, cli_masked, cli_fns)
    callers = {}
    for command in commands:
        for call in command["calls"]:
            callers.setdefault(call, set()).add(command["name"])
    out.append("## commands (%s, fn run)" % CLI_MAIN)
    claimed_commands = 0
    for command in commands:
        handlers = [call for call in command["calls"]
                    if len(callers[call]) <= HANDLER_MAX_ARMS]
        lines = list(range(command["first"], command["last"] + 1))
        lines += [known[handler] for handler in handlers]
        hits = claims_of(records, CLI_MAIN, lines, set(handlers))
        state = "claimed" if hits else "unclaimed"
        claimed_commands += 1 if hits else 0
        row = "command %-9s %-16s arm %d..%d handlers: %s" % (
            state, command["name"], command["first"], command["last"],
            ", ".join("%s@%d" % (handler, known[handler]) for handler in handlers)
            or "-",
        )
        if hits:
            row += " by: " + describe(hits)
        out.append(row)
    out.append("")

    # ---- pub items ----
    counts = []
    for path in sorted(scans):
        crate, (items, _, _, _) = scans[path]
        file_records = sum(1 for record in records if record["file"] == path)
        out.append("## %s (%s, lineage records for this file: %d)"
                   % (crate, path, file_records))
        claimed = 0
        for item in items:
            hits = claims_of(records, path, [item["line"]], {item["name"]})
            state = "claimed" if hits else "unclaimed"
            claimed += 1 if hits else 0
            row = "item %-9s %s:%d %s %s" % (
                state, path, item["line"], item["kind"], item["name"])
            if hits:
                row += " by: " + describe(hits)
            out.append(row)
        if not items:
            out.append("(no plain pub item)")
        counts.append((crate, len(items), claimed))
        out.append("")

    # ---- counts ----
    out.append("## counts")
    for crate, total, claimed in counts:
        out.append("count %-16s pub items total=%d claimed=%d unclaimed=%d"
                   % (crate, total, claimed, total - claimed))
    total_items = sum(total for _, total, _ in counts)
    total_claimed = sum(claimed for _, _, claimed in counts)
    out.append("count %-16s pub items total=%d claimed=%d unclaimed=%d"
               % ("all-crates", total_items, total_claimed,
                  total_items - total_claimed))
    out.append("count %-16s total=%d claimed=%d unclaimed=%d"
               % ("commands", len(commands), claimed_commands,
                  len(commands) - claimed_commands))

    sys.stdout.write("\n".join(out) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
