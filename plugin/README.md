# raki — Claude Code plugin

People chat; the agent reads and changes the ReqSpec through raki. The
plugin has three parts: the `raki mcp` server it registers, four skills that
route asks to its tools, and a hook that refuses direct edits of a spec.

## MCP server

`plugin/.mcp.json` registers one stdio MCP server, `raki`, which runs the
command `raki` with the arguments `["mcp"]`:

```json
{ "mcpServers": { "raki": { "type": "stdio", "command": "raki", "args": ["mcp"] } } }
```

Claude Code loads `.mcp.json` from the plugin root with the plugin, so the
server starts when the plugin is enabled. `raki` must be on `PATH`
(`make install`). Its twelve tools (`check`, `conflicts`, `rank`, `backlog`,
`inbox`, `lineage`, `propose`, `approve`, `apply`, `show`, `invariant_add`, `lineage_attach`) are
described in `docs/adr/0016-raki-mcp-stdio-server.md`,
`docs/adr/0033-mcp-show-tool-and-strict-names.md` and
`docs/adr/0034-mcp-link-tools-and-coverage.md`. `show` reads claims with
their text and the names a spec uses; `propose` with `strict_names` only checks
a candidate against those names and stores nothing. `invariant_add` (arguments
`id`, `claim`, `title`, `spec`, `store`, `expect_hash`, `idempotency_key`) adds
an invariant for a claim, and `lineage_attach` (`invariant`, `file`, `by`,
`lines` or `symbol`, `kind` `impl` or `test`, `store`, `expect_hash`,
`idempotency_key`) links code and tests to it. `check` with `coverage` true
(and `strict`, `require_test`, `claim`, `store`) says whether a claim is
covered by code and by a test. Each result carries the JSON
envelope and a `next` array; a command that fails is a tool error. The gates
live in raki: `apply` writes only an approved proposal, `approve` refuses
open conflicts.

## Edit-blocking hook

`plugin/hooks/hooks.json` registers a `PreToolUse` hook for `Edit`, `Write`,
`MultiEdit` and `NotebookEdit` that runs `plugin/hooks/refuse-raw-spec-edit.sh`
(POSIX sh). When the target path ends in `.reqspec` or lies under a `.hueraki/`
directory, the hook exits 2 and tells the agent to use the raki tools
propose, approve and apply instead; every other path is allowed. A spec
changes through raki only.

The hook fails closed: a call of one of these four tools whose path the hook
cannot resolve is refused with exit 2 and a message on stderr that says the
path could not be resolved. That is a tool input with no `file_path` and no
`notebook_path`, with an empty one, or with a path that holds a JSON escape
other than `\"`, `\\` and `\/` (such as `\uXXXX`).

The path is `file_path`, or `notebook_path` for `NotebookEdit`. The match is
case-insensitive and `\` is treated as `/`, so `x.REQSPEC`, a file under
`.HUERAKI/` and the Windows path `C:\a\.hueraki\store.txt` are refused like
their lower-case, forward-slash forms. A name that differs from a protected
one only by trailing dots or spaces or by a `:` stream suffix is refused too:
`x.reqspec. `, `x.reqspec::$DATA` and `.hueraki::$INDEX_ALLOCATION/store.txt`
are blocked.

### Limits of the hook

The hook is a guardrail only. It does not stop every write:

- **Bash is out of scope.** The hook does not look at Bash commands, so
  `cat > raki.reqspec`, `sed -i`, `tee` and any other shell command can still
  write a spec or the store.
- **Any other tool that is not in the matcher** (an MCP tool that writes
  files, for example) can do the same.
- The hook compares the text of the path only. It does not catch 8.3 short
  names (such as `HUERAK~1`), symlinks, junctions, hard links, `..`
  segments, a relative path whose working directory is inside `.hueraki/`,
  non-ASCII case folding or non-ASCII look-alike characters.

The real gate is raki propose, approve and apply: `apply` writes only an
approved proposal.

## Skills

| Skill | Routes to |
|---|---|
| `spec-chat` | `check`, `conflicts`, `inbox`, `lineage`, `rank`: answers questions about a spec with claim ids. |
| `spec-author` | `propose`, `approve`, `apply`: adds what the person decided to a spec. |
| `spec-plan` | `check`, `conflicts`, `rank`: an ordered plan, one task per claim. |
| `spec-implement` | `raki lineage attach --claim`, `raki check --coverage --strict --claim` and `raki drift --from <snapshot> --to <spec>`: builds one claim. |

Each skill is a routing paragraph and a short tone section; it states no
gate of its own.

## Load the plugin

```sh
make install          # builds raki from this checkout and puts it on PATH for the MCP server
claude --plugin-dir /absolute/path/to/hueraki/plugin
```

## omp setup

omp talks to the same `raki mcp` stdio server. Add it to omp's MCP server
configuration: the user-level file `~/.omp/agent/mcp.json`, or the project
file `.omp/mcp.json`:

```json
{
  "mcpServers": {
    "raki": { "type": "stdio", "command": "raki", "args": ["mcp"] }
  }
}
```

Start omp in the repository that holds the spec; the server reads paths
relative to its working directory. omp has no Claude Code hooks, so the
edit-blocking hook does not apply there; the gates of propose, approve and
apply still do.

Verification status: the snippet was verified on 2026-12-11 against omp's
own documentation, `docs/mcp-config.md` of the oh-my-pi repository
(<https://github.com/can1357/oh-my-pi/blob/main/docs/mcp-config.md>). That
page names the two file paths above and the keys `mcpServers`, `type`
(`"stdio"`), `command` and `args`. An earlier version of this section named
`~/.omp/mcp.json`, which that page does not list. The snippet was checked
against the documentation only; it was not run in omp.

## The `RAKI` variable

The test scripts run the binary as `"$RAKI"`; the default is this
repository's `target/release/raki`, found from the script's location.

## Tests

```sh
make plugin-test
```

`make plugin-test` builds the release binary and runs every
`plugin/tests/*.sh` with `RAKI` set to that binary. Each script runs the raki
calls its skill uses against `docs/examples/checkout.reqspec` (or a copy of
it) and checks the JSON with `python3`. `spec-chat.sh` reads the example in place, and
reads `docs/examples/checkout-next.reqspec` for the case in which `conflicts`
returns `unknown` (exit 1) with 0 conflicts and `solver_status` `unknown`.
`spec-author.sh` works on copies in a temporary directory outside the
repository: it proposes a clean and a conflicting fragment on stdin, checks
that `propose` left the copy unchanged, runs the full write step (both
lines) on a copy that ends with a newline and on one that does not, and runs
`check` and `conflicts` on the result. For the blue-versus-red conflict it
retires the red claim and the brand policy with `propose --supersede`, checks
that `approve` is refused until both are named with `--retire`, runs `apply`,
and checks that only two `status superseded` lines and the new claim were
written. It also proposes and appends a fragment that holds a line `EOF`
followed by a shell command, and checks that the line arrives unchanged and
the command never runs. It also checks the two writing rules of the skill
(the unit in the attribute name, a fixed set of value words as an `enum`):
each rule is in the skill text, and the example of the skill file passes
`raki check` and is refused with a word outside the enum; `SKILL` names
another skill file to check. `spec-plan.sh` reads the example in
place: it runs `check`, `conflicts` and `rank`, derives the plan from
the JSON as the skill describes (the `rank` items minus the claims named by
`conflicts`, in `rank` order) and fails unless the planned and the excluded
claim ids are the expected ones. `spec-implement.sh` works in a temporary
directory outside the repository, which it removes on exit: it copies the
example spec to `.hueraki/snapshots/<task-id>.reqspec` and checks that the
copy is byte-identical, runs the same snapshot step again on a changed spec
and checks that the snapshot was kept, puts an invariant into a store there
(`port`, `invariant list --candidates`, `invariant promote --claim`), checks that `check --coverage` exits 1 before
the attach, runs `lineage attach ... --claim`, then checks that
`check --coverage` exits 0 with `failures` 0 and the invariant `ok`, that
`lineage <spec> claim:<claim-id>` lists the invariant and its span, that
`drift --from <snapshot> --to <spec>` of the snapshot against the unchanged spec is `ok` with 0
drift events, and that against `docs/examples/checkout-next.reqspec` it exits
1 with status `drift`. No script writes into the
repository. A script exits non-zero and names the failed call or step on
stderr if the binary is missing, an exit code is unexpected or the JSON does
not match. `make ci` runs `plugin-test` too.

`hooks-and-mcp.sh` checks that `.mcp.json` registers one stdio server
running `raki mcp` and that `hooks.json` registers the hook for `Edit`,
`Write`, `MultiEdit` and `NotebookEdit`, then feeds the hook JSON tool
inputs: a `*.reqspec` path and a `.hueraki/store/` path are blocked, an
ordinary source path is allowed. It also covers an uppercase extension
(`x.REQSPEC`), a backslash path (`C:\a\.hueraki\x`), a missing path (a
`Write` input without `file_path`) and `NotebookEdit` (a `notebook_path` of
`a.reqspec`); each of the four must exit 2. It also has one case for each
Windows alias the hook answers for (trailing dots and spaces such as
`x.reqspec. `, and `:` suffixes such as `x.reqspec::$DATA` and
`.hueraki::$INDEX_ALLOCATION/store.txt`) and for paths that must stay
allowed (`x.reqspecs`, `my.hueraki/x`, `.hueraki.bak/x`). The script needs no raki binary
and also runs from `make test`: the process test
`plugin_hook_smoke_script_passes` in `crates/hueraki-cli/tests/mcp_server.rs`
runs it with `sh` and expects exit 0.

Add one script per skill: `plugin/tests/<skill>.sh`.
