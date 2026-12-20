#!/bin/sh
# Wave 16 sample: produce two snapshots of an example corpus, run
# `raki drift --from A --to B --gate` on them. Mirrors the workflow the
# GitHub Action template uses (snapshot → snapshot → gate), minus the
# git checkout dance.
#
# Usage:
#   make build && ./examples/drift_gate_pair.sh
#
# Exits 0 on the baseline (identical) pair. To see exit 1 in action,
# hand-edit the head.json copy to inject a new error finding (or
# remove an `approved`-status doc) and re-run the gate against
# the edited pair.
set -e
TMPDIR=$(mktemp -d)
trap 'rm -rf "$TMPDIR"' EXIT
target/release/raki ingest --root docs/examples --format json > "$TMPDIR/base.json"
cp "$TMPDIR/base.json" "$TMPDIR/head.json"
target/release/raki drift --from "$TMPDIR/base.json" --to "$TMPDIR/head.json" --gate
echo "no drift detected (baseline pair)"
