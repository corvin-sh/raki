---
id: "0022"
title: "Approval records hold the person alias; approve prints its approval state"
status: proposed
created: 2026-12-11
updated: 2026-12-11
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0022: Approval records hold the person alias; approve prints its approval state

## Context

ADR-0015 made `raki approve` the human step of a spec write. Its `--by`
took an email address and the approval record stored it as `approved-by`.
ADR-0019 then judged a record under `raki check --require-attested`: the
record is attested when the commit that added it is signed by an allowed
signer whose principal equals `approved-by`.

Two things are wrong with that (issue #188):

- An approval record is a file under `.hueraki/store/proposals/`, and that
  tree is committed and meant to become public. Every record carries the
  email address of the approver.
- `approve` prints a token and `next=apply` and says nothing about whether
  anyone vouches for the approval. A reader takes the output for more than
  it is: any process with a shell can run `approve` with any `--by`.

This ADR extends ADR-0015 section 5 and ADR-0019 section 7. The texts of
both stay as they are; where they say that `--by` is an email address and
that the principal equals `approved-by`, this ADR is what holds.

## Decision

### 1. `--by` is a person alias or an email address

`approve --by WHO` accepts the alias of a `person` (an identifier:
letters, digits and `_`) or an email address. Any other value is a usage
error, exit 64, nothing written, as before.

The people are those of the spec the proposal was checked against. For a
proposal routed to an overlay spec (ADR-0020 section 8) the people of the
public file and of the overlay file both count.

### 2. The record holds the alias

When `WHO` is the alias or the email of a declared person, `approved-by`
of the new record is the alias. So are `approved_by` of the JSON response,
`approved_by=` of the text line and `allowed_by=` of a `priority_raised:`
line. The record of a declared person holds no email address.

### 3. An undeclared `--by` is a warning, not a refusal

When `WHO` names nobody the spec declares, the approval is recorded with
the value as given and exit 0, and one line goes to stderr (and to
`diagnostics` in JSON mode):

```text
warning: --by `WHO` is not a declared person of SPEC; the approval record holds it as given and cannot be attested
```

This is a guard against a typo. It is not identity proof, and it is not a
refusal: a store may be used with a spec that declares no approver yet. An
undeclared email address is therefore still written to the record. Only a
declared person is guaranteed a record without an email.

### 4. `approve` prints the attestation state

A record that was just written is in no commit. A successful `approve`
prints, between the `approved_by=` line (with its `priority_raised:` lines)
and `next=apply`:

```text
attested: no -- sign the commit that applies this proposal (allowed signer required)
```

The JSON response gains `"attested":false` and `"attested_detail"` with
the sentence after `--`, before `token`. The response recorded for an
`--idempotency-key` carries both. `approve` checks no signature; the line
is `no` for every record it writes. The attested form of an approval is
the `approval PROPOSAL-ID: commit=SHORT signer=PRINCIPAL attested=yes` line
of `raki check --require-attested` (ADR-0019 section 7), after the commit.

### 5. Attestation reads the alias

Under `--require-attested`, `approved-by` is read as a person alias. The
record is attested when the commit that added the file has a good
signature under the signers at `REV` and the principal equals the email of
the declared person with that alias. The people are those of the checked
spec, with `--overlay-spec` those of both files.

- An alias of no declared person: `attested=no (approved-by WHO is not a
  declared person)`.
- A principal that is not that email: `attested=no (signed by PRINCIPAL,
  not by approved-by WHO, commit SHORT)`.

### 6. A record that holds an email is `unattested (legacy)`

A record whose `approved-by` contains `@` was written under ADR-0015 as it
was. It prints

```text
approval PROPOSAL-ID: unattested (legacy)
```

with `error: unattested: PROPOSAL-ID (legacy: approved-by is an email
address, not a person alias)` on stderr, and exit 1. It never reads
`attested=yes`, also when the commit that added it is signed by an allowed
signer with that email as principal. In JSON it is not counted in
`approvals_attested`.

No command rewrites an existing record. An approval record is written
once (ADR-0019 section 7 reports a changed one as `tampered`), so a
migration would turn every legacy record into a tampered one. `apply`
reads `approved-by` of a record as a value on one line and accepts an
email as before.

## Alternatives considered

- **Refuse an undeclared `--by`.** Rejected: the issue asks for a typo
  guard. A refusal would break a store whose spec declares no approver,
  and it would still prove nothing about who ran the command.
- **Hash the email into the record.** Rejected: an email address has too
  little entropy for a hash to hide it, and the alias is already the name
  the spec uses for the person.
- **Rewrite the legacy records to aliases.** Rejected: see section 6.
- **Keep counting a signed legacy record as attested.** Rejected: the
  record would then be the one place where an email is worth more than an
  alias, and nobody would have a reason to stop writing emails.
- **Let `approve` verify a signature.** Rejected: there is no commit yet,
  and raki holds no key (ADR-0019 section 2).

## Consequences

- New approval records of declared people hold no email address.
- The existing records of this repository stay as they are and read
  `unattested (legacy)` under `--require-attested`.
- A caller that passes an email of a declared person gets the alias back
  in `approved_by`. A caller that compared the response with its input
  must compare with the alias.
- An MCP host that passes a `by` value that is not a declared person gets
  one more line in `diagnostics`.

## Related

- ADR-0015: propose, approve, apply.
- ADR-0019: attested lines and approvals.
- ADR-0020: overlay spec layering.
- Issue #188.
