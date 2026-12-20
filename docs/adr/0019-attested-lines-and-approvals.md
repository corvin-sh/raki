---
id: "0019"
title: "raki check --require-approved --trust-rev: git signatures behind spec lines and approvals"
status: proposed
created: 2026-12-11
updated: 2026-12-11
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0019: raki check --require-approved --trust-rev: git signatures behind spec lines and approvals

## Context

`raki check` says whether the quoted words of a `url(...)` source are still
the cited ones (ADR-0018). A hash proves that the quote did not change. It
does not prove who vouched for the claim. The approval record of ADR-0015
has the same gap: `raki approve --by WHO` takes any `WHO`, and a git commit
takes any author name. An agent with a shell can write a source line or an
approval and commit it under the name of the owner.

ADR-0018 section 7 left the signer of a state line to issue #185. This ADR
supplies it. It extends ADR-0018 and replaces one sentence of it: "`check`
verifies no signature yet and passes no signer" holds only without
`--require-attested`. The sentence of section 5 that `overlay-tracked` is
the only place where `check` starts a program holds only without
`--require-attested` as well.

## Decision

### 1. Two flags, always together

`raki check SPEC --require-attested --trust-rev REV`. Both belong to the
spec form of `check` and stand before or after the path, with `--format` and
the flags of ADR-0018. Either flag twice, `--trust-rev` without a value, and
one of the two without the other are usage errors, exit 64. There is no
default for `REV`: a default such as `HEAD` or `origin/main` would be a
trust root that the operator never chose.

Without `--require-attested` the output of `check` is byte for byte what it
was, and no `git` process is started for attestation.

### 2. Key custody stays with the operator

raki holds no key, creates none and signs nothing. It spawns `git` (no new
dependency, as `build_git_blame_fn` does), which runs `ssh-keygen`. raki can
only check a signature and say so. Only ssh signatures count: git accepts an
OpenPGP or X.509 signature from the keyring of the user, which is not the
signers file, so raki turns those verifiers off for its own calls.

### 3. The trust root is the signers file at `REV`

The spec names the file with `signers "PATH"`, relative to the directory of
the spec file that holds the line. raki resolves `REV` to a commit and reads
`git show REV:PATH` in the repository of that file. That content is written
to a private temporary file and given to git as
`gpg.ssh.allowedSignersFile`. The working-tree copy is never read as the
trust root.

`REV` must be a revision the agent cannot push to: a protected branch, a
signed tag, a commit id written down by a person. raki cannot check this. A
`REV` the agent can move is no protection, and the documentation says so.

No `signers` line, a `REV` that is no commit, and a path absent at `REV` are
each one `error: attestation: ...` line and exit 1. No line reads
`attested=yes` then.

### 4. `signers-tampered`

When the signers file in the working tree or at `HEAD` differs from its
content at `REV`, or is missing, `check` prints `error: signers-tampered:
...` and exits 1. This holds even when every commit is signed by a key the
changed file lists: an agent that adds its own key to the file has changed
the file, and the change is what is reported. The lines are still judged by
the signers at `REV`, so the agent's commits read `signer not in allowed
signers` as well.

A legitimate change of the signers file is made by moving `REV` to a
revision that holds it, which only the operator can do.

### 5. A source line

A `url(...)` source line is attested when:

1. `git blame -L n,n` in the directory of the file names a commit for the
   line (not the all-zero id of an uncommitted line);
2. that commit has a good ssh signature under the signers at `REV` (`%G?` is
   `G`);
3. the principal of the signature (`%GS`) is the email of a `person` of the
   spec.

The state line then ends with `commit=SHORT signer=PRINCIPAL attested=yes`.
Otherwise it ends with `attested=no (REASON)` and stderr has `error:
unattested: ALIAS (REASON)`. The reasons are `unsigned commit SHORT`,
`signer not in allowed signers, commit SHORT`, `bad signature, commit
SHORT`, `principal P is not a declared person, commit SHORT`, `line is not
committed`, `no commit for the line` and `no trusted signers`. A `git` that
cannot be started or that fails gives `attested=no`, never `attested=yes`.

The author name and email of a commit are not read. They prove nothing.

For these calls raki removes `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`
and the variables that lend git another object store, closes stdin, sets
`GIT_NO_REPLACE_OBJECTS`, clears `blame.ignoreRevsFile` and sets the signers
file and the verifier programs itself, so the configuration of the
repository cannot choose another signers file, another verifier, or a
commit that stands in for the one blamed.

A line that comes from the `--overlay-spec` file, or from a spec that starts
with `extends`, is blamed and checked by running git in the directory of
that file. Two repositories are each judged by their own commits, against
the one set of signers.

### 6. `stated_by`

The function of ADR-0018 section 7 receives the principal of an attested
line as its signer: `(self, attested)` for a declared person,
`(forge handle; vouched by PRINCIPAL)` for any other handle. A line that is
not attested, and every line without `--require-attested`, prints the two
forms without a signer as before.

### 7. An approval

Under `--require-attested` every `*.approval` file in `proposals/` of the
store (`.hueraki/store` under the working directory) is checked:

- attested when the commit that added the file has a good signature under
  the signers at `REV` and the principal equals `approved-by` of the record;
- `error: unattested: PROPOSAL-ID (REASON)` otherwise, also for a file that
  is not committed and for a signature by an allowed signer who is not the
  approver;
- `error: tampered: PROPOSAL-ID (...)` when a later commit modified the
  file, whoever signed it, or when the file differs from its committed
  content. An approval record is written once (ADR-0015).

So a propose, approve, apply flow that an agent runs and commits without the
key of the approver is `unattested`, whatever `--by` it passed.

### 8. Status and exit code

Every error above is exit 1. They join the errors of the three flags of
ADR-0018: the JSON status is `source_error` when no source is flagged and
`drift` when one is, the lines are in `diagnostics`, and the `ok:` line is
not printed. JSON items gain `attested` with `attested_commit` and
`attested_by`, or `attested_detail`; `summary` gains `attested`, `approvals`
and `approvals_attested`. The fields exist only under `--require-attested`.

## Alternatives considered

### Trust the signers file of the working tree

It is the file the agent can edit. Scenario (c) of the issue is exactly
that: add a key, commit, pass.

### Pin the signers file by a hash in the spec

The spec is in the working tree too, so the agent can change the pin with
the file. A revision outside the reach of the agent is the only root that
holds.

### Read the commit author

Anyone sets it with `git commit --author`.

### A separate `intent-check` command

Rejected in ADR-0018 for the same reason: one command, one gate.

## Consequences

- `raki check --require-attested` needs `git` and `ssh-keygen` on the path
  and a spec inside a git repository. Without them every line is
  `attested=no`.
- `check` writes one private temporary file under this flag and removes it.
- A project must sign the commits that touch source lines and that add
  approvals, and must keep `REV` out of reach of its agents.
- `raki.reqspec` gains two claims:
  `claim_require_attested_refuses_unattested` and
  `claim_trust_rev_reads_signers_at_revision`.
- Not covered: a compromised `git` or `ssh-keygen` binary, a `REV` the agent
  controls, and signatures other than ssh.

## Related

- ADR-0015 (propose, approve, apply), ADR-0017 (the overlay), ADR-0018
  (intent states in `raki check`).
- Issues #181, #184, #185.
