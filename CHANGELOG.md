# Changelog

All notable changes to this project are recorded here.

## Unreleased

- New command `raki show SPEC [--claim ID] [--format json|text]`: the id,
  kind, status, owner, priority, sources, assertions and exact source text of
  each claim of a spec, so that a tool does not have to scan the `.reqspec`
  file. An unknown `--claim` is exit 2, status `missing_input`. The exit codes,
  the envelope keys and its `status` values are unchanged.
- `raki propose`, `raki approve` and `raki apply` refuse a spec, overlay spec
  or claims file that is not a regular file (a FIFO, a device, a directory):
  exit 2, status `missing_input`, without reading it. Before, `approve` and
  `apply` could wait on a FIFO while they held `store.lock`, so other writers
  were `busy`. The same holds for idempotency key records and overlay texts,
  with status `malformed_input` and `refused`. A process substitution (`--claims <(...)`) is refused too; use
  `--claims -`.
- The claims text of `raki propose` is capped at 8 MiB (8388608 bytes), from a
  file or from standard input. A longer text is exit 2, status
  `missing_input`.

## 0.4.0

- First public release: the `raki` CLI, the ReqSpec format, the store, the
  solver, lineage and the stable public surface (contract v1).
- Licensed as source-available under `FSL-1.1-ALv2` (see LICENSE).

Earlier versions (0.1 to 0.3) were internal development releases and are not
listed.
