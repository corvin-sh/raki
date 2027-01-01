//! Executable oracle and drift-detection interfaces.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use hueraki_core::{
    condition_key, Assertion, Claim, DriftEventId, Modality, OwnerRef, SourceArtifact,
};
pub use hueraki_core::{OracleCoverage, OracleId, OracleKind};

/// Drift class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DriftKind {
    SourceContentChanged,
    ClaimAssertionsChanged,
    ClaimRemoved,
    ClaimAdded,
    OracleCoverageLost,
}

impl DriftKind {
    /// Every variant, in declaration order.
    pub const ALL: [DriftKind; 5] = [
        DriftKind::SourceContentChanged,
        DriftKind::ClaimAssertionsChanged,
        DriftKind::ClaimRemoved,
        DriftKind::ClaimAdded,
        DriftKind::OracleCoverageLost,
    ];

    /// Stable wire name: snake_case of the variant. Unlike the `Debug`
    /// rendering this is a contract (`raki.spec-report.v1`, ADR-0011): a
    /// renamed variant keeps its name here.
    #[must_use]
    pub const fn stable_name(self) -> &'static str {
        match self {
            DriftKind::SourceContentChanged => "source_content_changed",
            DriftKind::ClaimAssertionsChanged => "claim_assertions_changed",
            DriftKind::ClaimRemoved => "claim_removed",
            DriftKind::ClaimAdded => "claim_added",
            DriftKind::OracleCoverageLost => "oracle_coverage_lost",
        }
    }
}

/// Impacted object kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DriftImpactKind {
    SourceArtifact,
    Claim,
    Assertion,
    Oracle,
}

impl DriftImpactKind {
    /// Every variant, in declaration order.
    pub const ALL: [DriftImpactKind; 4] = [
        DriftImpactKind::SourceArtifact,
        DriftImpactKind::Claim,
        DriftImpactKind::Assertion,
        DriftImpactKind::Oracle,
    ];

    /// Stable wire name: snake_case of the variant (ADR-0011). See
    /// [`DriftKind::stable_name`].
    #[must_use]
    pub const fn stable_name(self) -> &'static str {
        match self {
            DriftImpactKind::SourceArtifact => "source_artifact",
            DriftImpactKind::Claim => "claim",
            DriftImpactKind::Assertion => "assertion",
            DriftImpactKind::Oracle => "oracle",
        }
    }
}

/// One impacted object.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DriftImpact {
    pub kind: DriftImpactKind,
    pub id: String,
}

/// Drift event emitted by comparing two requirement/source snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftEvent {
    pub id: DriftEventId,
    pub kind: DriftKind,
    pub owner_routes: Vec<OwnerRef>,
    pub impacts: Vec<DriftImpact>,
    pub explanation: String,
}

/// Snapshot used by drift detection.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DriftSnapshot {
    pub artifacts: Vec<SourceArtifact>,
    pub claims: Vec<Claim>,
    pub oracle_coverage: Vec<OracleCoverage>,
}

impl DriftSnapshot {
    /// Create a snapshot.
    pub fn new(
        artifacts: Vec<SourceArtifact>,
        claims: Vec<Claim>,
        oracle_coverage: Vec<OracleCoverage>,
    ) -> Self {
        Self {
            artifacts,
            claims,
            oracle_coverage,
        }
    }
}

/// Compare two snapshots and emit routeable drift events.
pub fn detect_drift(previous: &DriftSnapshot, current: &DriftSnapshot) -> Vec<DriftEvent> {
    let mut events = Vec::new();
    events.extend(detect_source_content_drift(previous, current));
    events.extend(detect_claim_drift(previous, current));
    events.extend(detect_oracle_coverage_drift(previous, current));
    events.sort_by_key(|event| event.id.to_string());
    events
}

fn detect_source_content_drift(
    previous: &DriftSnapshot,
    current: &DriftSnapshot,
) -> Vec<DriftEvent> {
    // Pair artifacts by identity first. Several artifacts may share one uri
    // (two line-range sources on the same file), so the uri alone cannot say
    // which current artifact a previous one corresponds to.
    let mut current_by_id: BTreeMap<String, usize> = BTreeMap::new();
    for (index, artifact) in current.artifacts.iter().enumerate() {
        current_by_id
            .entry(artifact.id.to_string())
            .or_insert(index);
    }
    let mut claimed = vec![false; current.artifacts.len()];
    let mut pairs: Vec<Option<usize>> = Vec::with_capacity(previous.artifacts.len());
    for old_artifact in &previous.artifacts {
        let matched = current_by_id
            .get(&old_artifact.id.to_string())
            .copied()
            .filter(|index| !claimed[*index]);
        if let Some(index) = matched {
            claimed[index] = true;
        }
        pairs.push(matched);
    }
    // Fallback for a re-identified artifact (new id, same uri): pair it with
    // a current artifact on that uri which no id match has claimed.
    for (old_artifact, pair) in previous.artifacts.iter().zip(pairs.iter_mut()) {
        if pair.is_some() {
            continue;
        }
        let fallback = current
            .artifacts
            .iter()
            .enumerate()
            .find(|(index, artifact)| !claimed[*index] && artifact.uri == old_artifact.uri)
            .map(|(index, _)| index);
        if let Some(index) = fallback {
            claimed[index] = true;
            *pair = Some(index);
        }
    }
    let current_claims_by_artifact = claims_by_artifact(&current.claims);
    let mut events = Vec::new();
    for (old_artifact, pair) in previous.artifacts.iter().zip(pairs) {
        let Some(new_artifact) = pair.map(|index| &current.artifacts[index]) else {
            continue;
        };
        if old_artifact.content_hash == new_artifact.content_hash {
            continue;
        }
        let mut impacts = BTreeSet::new();
        impacts.insert(DriftImpact {
            kind: DriftImpactKind::SourceArtifact,
            id: old_artifact.id.to_string(),
        });
        impacts.insert(DriftImpact {
            kind: DriftImpactKind::SourceArtifact,
            id: new_artifact.id.to_string(),
        });
        let mut owners = BTreeMap::new();
        for claim in current_claims_by_artifact
            .get(&new_artifact.id.to_string())
            .into_iter()
            .flatten()
        {
            owners.insert(claim.owner.email.clone(), claim.owner.clone());
            impacts.insert(DriftImpact {
                kind: DriftImpactKind::Claim,
                id: claim.id.to_string(),
            });
        }
        events.push(DriftEvent {
            id: drift_id(
                DriftKind::SourceContentChanged,
                &format!(
                    "{}:{}:{}",
                    new_artifact.id, old_artifact.uri, new_artifact.content_hash
                ),
            ),
            kind: DriftKind::SourceContentChanged,
            owner_routes: owners.into_values().collect(),
            impacts: impacts.into_iter().collect(),
            explanation: format!(
                "source artifact {} changed hash from {} to {}",
                old_artifact.uri, old_artifact.content_hash, new_artifact.content_hash
            ),
        });
    }
    events
}

/// The claims of a snapshot by id, each id with its declarations in the order
/// of the snapshot: one claim name may be declared more than once.
fn claims_by_id(claims: &[Claim]) -> BTreeMap<String, Vec<&Claim>> {
    let mut out: BTreeMap<String, Vec<&Claim>> = BTreeMap::new();
    for claim in claims {
        out.entry(claim.id.to_string()).or_default().push(claim);
    }
    out
}

fn detect_claim_drift(previous: &DriftSnapshot, current: &DriftSnapshot) -> Vec<DriftEvent> {
    let old_claims = claims_by_id(&previous.claims);
    let new_claims = claims_by_id(&current.claims);
    let mut events = Vec::new();

    for (claim_id, old) in &old_claims {
        let Some(new) = new_claims.get(claim_id) else {
            events.extend(old.last().map(|old_claim| {
                claim_event(
                    DriftKind::ClaimRemoved,
                    old_claim,
                    format!("claim {claim_id} was removed from the current snapshot"),
                )
            }));
            continue;
        };
        let (old_rest, new_rest) =
            without_equal_pairs(old, new, |claim| claim.semantic_fingerprint());
        if old_rest.is_empty() && new_rest.is_empty() {
            continue;
        }
        let mut changed: BTreeSet<RulePart> = old_rest
            .iter()
            .zip(&new_rest)
            .flat_map(|(old_claim, new_claim)| changed_rule_parts(old_claim, new_claim))
            .collect();
        if old_rest.len() != new_rest.len() {
            changed.insert(RulePart::Declarations);
        }
        let names: Vec<&str> = changed.into_iter().map(RulePart::name).collect();
        events.extend(new_rest.last().or(new.last()).map(|new_claim| {
            claim_event(
                DriftKind::ClaimAssertionsChanged,
                new_claim,
                format!(
                    "claim {claim_id} changed without explicit resolution: {}",
                    names.join(", ")
                ),
            )
        }));
    }
    for (claim_id, new) in &new_claims {
        if !old_claims.contains_key(claim_id) {
            events.extend(new.last().map(|new_claim| {
                claim_event(
                    DriftKind::ClaimAdded,
                    new_claim,
                    format!("claim {claim_id} was added to the current snapshot"),
                )
            }));
        }
    }
    events
}

/// What is left of `old` and `new` after each item of `old` is taken out
/// together with one item of `new` of the same key. Both keep their order.
fn without_equal_pairs<'a, T, K: PartialEq>(
    old: &[&'a T],
    new: &[&'a T],
    key: impl Fn(&T) -> K,
) -> (Vec<&'a T>, Vec<&'a T>) {
    let mut new_rest: Vec<(K, &T)> = new.iter().map(|item| (key(item), *item)).collect();
    let mut old_rest = Vec::new();
    for item in old {
        let wanted = key(item);
        match new_rest.iter().position(|(known, _)| *known == wanted) {
            Some(index) => {
                new_rest.remove(index);
            }
            None => old_rest.push(*item),
        }
    }
    (
        old_rest,
        new_rest.into_iter().map(|(_, item)| item).collect(),
    )
}

/// A part of a rule that a drift event names, in the order it names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RulePart {
    Kind,
    Status,
    Hardness,
    Modality,
    Priority,
    Owner,
    Source,
    Subject,
    Condition,
    Assertions,
    /// The claim name is declared another number of times.
    Declarations,
}

impl RulePart {
    const fn name(self) -> &'static str {
        match self {
            RulePart::Kind => "kind",
            RulePart::Status => "status",
            RulePart::Hardness => "hardness",
            RulePart::Modality => "modality",
            RulePart::Priority => "priority",
            RulePart::Owner => "owner",
            RulePart::Source => "source",
            RulePart::Subject => "subject",
            RulePart::Condition => "condition",
            RulePart::Assertions => "assertions",
            RulePart::Declarations => "number of declarations",
        }
    }
}

/// The parts in which two claims with different fingerprints differ. Never
/// empty: it only explains a change that [`Claim::semantic_fingerprint`]
/// found.
fn changed_rule_parts(old: &Claim, new: &Claim) -> Vec<RulePart> {
    let sources = |claim: &Claim| {
        let mut keys: Vec<(String, String)> = claim
            .source_spans
            .iter()
            .map(|span| (span.artifact_id.to_string(), span.segment_id.to_string()))
            .collect();
        keys.sort();
        keys
    };
    let old_lines = assertion_parts(old);
    let new_lines = assertion_parts(new);
    let old_lines: Vec<&AssertionParts> = old_lines.iter().collect();
    let new_lines: Vec<&AssertionParts> = new_lines.iter().collect();
    // The assertion lines that are not the same in both claims.
    let (old_lines, new_lines) = without_equal_pairs(&old_lines, &new_lines, Clone::clone);
    let (old_other, new_other) =
        without_equal_pairs(&old_lines, &new_lines, |line| line.content.clone());
    let mut parts: Vec<RulePart> = [
        (RulePart::Kind, old.kind != new.kind),
        (RulePart::Status, old.status != new.status),
        (RulePart::Hardness, old.hardness != new.hardness),
        (
            RulePart::Modality,
            old.modality != new.modality
                || part_differs(&old_lines, &new_lines, |line| line.modality.to_owned()),
        ),
        (RulePart::Priority, old.priority != new.priority),
        (RulePart::Owner, old.owner.email != new.owner.email),
        (RulePart::Source, sources(old) != sources(new)),
        (RulePart::Subject, old.subject != new.subject),
        (
            RulePart::Condition,
            part_differs(&old_lines, &new_lines, |line| line.condition.clone()),
        ),
        (
            RulePart::Assertions,
            !old_other.is_empty() || !new_other.is_empty(),
        ),
    ]
    .into_iter()
    .filter_map(|(part, differs)| differs.then_some(part))
    .collect();
    if parts.is_empty() {
        parts.push(RulePart::Assertions);
    }
    parts
}

/// One assertion line, taken apart for the explanation of a drift event.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AssertionParts {
    content: String,
    modality: &'static str,
    condition: String,
}

fn assertion_parts(claim: &Claim) -> Vec<AssertionParts> {
    // The parser also writes the type of a bound subject as the first part
    // of the condition. A change of it is a change of the subject.
    let subject_part = hueraki_spec::bound_subject_type(claim)
        .map(|subject_type| format!("subject : {subject_type}"));
    let parts = |assertion: &Assertion| {
        let (modality, scope): (Modality, Option<&str>) =
            hueraki_spec::assertion_modality_and_scope(assertion);
        let scope = scope.unwrap_or_default();
        let scope = subject_part
            .as_deref()
            .and_then(|part| scope.strip_prefix(part))
            .map_or(scope, |rest| rest.strip_prefix(" && ").unwrap_or(rest));
        AssertionParts {
            content: assertion.content_key(),
            modality: modality.stable_name(),
            condition: condition_key(scope),
        }
    };
    claim.assertions.iter().map(parts).collect()
}

/// Whether one part (the modality or the condition) of the changed assertion
/// lines differs. Lines of equal content are compared with each other. Of the
/// other lines nobody can say which became which, so their parts are compared
/// as a whole, and a line that was only added or removed changes no part.
fn part_differs(
    old: &[&AssertionParts],
    new: &[&AssertionParts],
    part: impl Fn(&AssertionParts) -> String,
) -> bool {
    let (old_other, new_other) = without_equal_pairs(old, new, |line| line.content.clone());
    // What is not among the other lines has a line of equal content.
    let paired = |lines: &[&AssertionParts], other: &[&AssertionParts]| {
        let mut keys: Vec<(String, String)> = lines
            .iter()
            .filter(|line| !other.iter().any(|one| one.content == line.content))
            .map(|line| (line.content.clone(), part(line)))
            .collect();
        keys.sort();
        keys
    };
    let whole = |lines: &[&AssertionParts]| {
        let mut keys: Vec<String> = lines.iter().map(|line| part(line)).collect();
        keys.sort();
        if old_other.len() != new_other.len() {
            keys.dedup();
        }
        keys
    };
    let no_other = old_other.is_empty() || new_other.is_empty();
    paired(old, &old_other) != paired(new, &new_other)
        || (!no_other && whole(&old_other) != whole(&new_other))
}

fn detect_oracle_coverage_drift(
    previous: &DriftSnapshot,
    current: &DriftSnapshot,
) -> Vec<DriftEvent> {
    let old_edges: BTreeSet<_> = previous.oracle_coverage.iter().map(coverage_key).collect();
    let new_edges: BTreeSet<_> = current.oracle_coverage.iter().map(coverage_key).collect();
    old_edges
        .difference(&new_edges)
        .map(|key| {
            let mut parts = key.split('|');
            let claim_id = parts.next().unwrap_or("unknown");
            let assertion_id = parts.next().unwrap_or("*");
            let oracle_id = parts.next().unwrap_or("unknown");
            DriftEvent {
                id: drift_id(DriftKind::OracleCoverageLost, key),
                kind: DriftKind::OracleCoverageLost,
                owner_routes: owner_routes_for_claim_id(&current.claims, claim_id),
                impacts: vec![
                    DriftImpact {
                        kind: DriftImpactKind::Claim,
                        id: claim_id.to_owned(),
                    },
                    DriftImpact {
                        kind: DriftImpactKind::Assertion,
                        id: assertion_id.to_owned(),
                    },
                    DriftImpact {
                        kind: DriftImpactKind::Oracle,
                        id: oracle_id.to_owned(),
                    },
                ],
                explanation: format!(
                    "oracle coverage {oracle_id} for {claim_id}/{assertion_id} is no longer present"
                ),
            }
        })
        .collect()
}

fn claims_by_artifact(claims: &[Claim]) -> BTreeMap<String, Vec<&Claim>> {
    let mut out: BTreeMap<String, Vec<&Claim>> = BTreeMap::new();
    for claim in claims {
        for span in &claim.source_spans {
            out.entry(span.artifact_id.to_string())
                .or_default()
                .push(claim);
        }
    }
    out
}

fn claim_event(kind: DriftKind, claim: &Claim, explanation: String) -> DriftEvent {
    let mut impacts = vec![DriftImpact {
        kind: DriftImpactKind::Claim,
        id: claim.id.to_string(),
    }];
    impacts.extend(claim.assertions.iter().map(|assertion| DriftImpact {
        kind: DriftImpactKind::Assertion,
        id: format!("{}::{}", claim.id, assertion.id),
    }));
    DriftEvent {
        id: drift_id(kind, &claim.id.to_string()),
        kind,
        owner_routes: vec![claim.owner.clone()],
        impacts,
        explanation,
    }
}

fn owner_routes_for_claim_id(claims: &[Claim], claim_id: &str) -> Vec<OwnerRef> {
    claims
        .iter()
        .find(|claim| claim.id.to_string() == claim_id)
        .map(|claim| vec![claim.owner.clone()])
        .unwrap_or_default()
}

fn coverage_key(coverage: &OracleCoverage) -> String {
    format!(
        "{}|{}|{}",
        coverage.claim_id,
        coverage
            .assertion_id
            .as_ref()
            .map(|id| id.to_string())
            .unwrap_or_else(|| "*".to_owned()),
        coverage.oracle_id
    )
}

fn drift_id(kind: DriftKind, key: &str) -> DriftEventId {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in format!("{kind:?}:{key}").as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    DriftEventId::new(format!("drift_{hash:016x}")).expect("generated drift id is valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hueraki_core::{
        ArtifactId, Assertion, AssertionId, AssertionOperator, ClaimId, ClaimStatus, OwnerRef,
        PriorityRank, Profile, SegmentId, SourceOriginKind, SourceSpan, Value,
    };

    /// ADR-0011: the v2 wire name of every `DriftKind` variant. The `match`
    /// has no wildcard arm, so a new variant does not compile until it is
    /// listed here and in `DriftKind::ALL`.
    #[test]
    fn drift_kind_stable_name_lists_every_variant() {
        let expected = |kind: DriftKind| match kind {
            DriftKind::SourceContentChanged => "source_content_changed",
            DriftKind::ClaimAssertionsChanged => "claim_assertions_changed",
            DriftKind::ClaimRemoved => "claim_removed",
            DriftKind::ClaimAdded => "claim_added",
            DriftKind::OracleCoverageLost => "oracle_coverage_lost",
        };
        let names: Vec<&str> = DriftKind::ALL.iter().map(|k| k.stable_name()).collect();
        assert_eq!(
            names,
            [
                "source_content_changed",
                "claim_assertions_changed",
                "claim_removed",
                "claim_added",
                "oracle_coverage_lost",
            ]
        );
        for kind in DriftKind::ALL {
            assert_eq!(kind.stable_name(), expected(kind));
            assert_eq!(kind.stable_name(), snake_case(&format!("{kind:?}")));
        }
    }

    /// ADR-0011: the v2 wire name of every `DriftImpactKind` variant.
    #[test]
    fn drift_impact_kind_stable_name_lists_every_variant() {
        let expected = |kind: DriftImpactKind| match kind {
            DriftImpactKind::SourceArtifact => "source_artifact",
            DriftImpactKind::Claim => "claim",
            DriftImpactKind::Assertion => "assertion",
            DriftImpactKind::Oracle => "oracle",
        };
        let names: Vec<&str> = DriftImpactKind::ALL
            .iter()
            .map(|k| k.stable_name())
            .collect();
        assert_eq!(names, ["source_artifact", "claim", "assertion", "oracle"]);
        for kind in DriftImpactKind::ALL {
            assert_eq!(kind.stable_name(), expected(kind));
            assert_eq!(kind.stable_name(), snake_case(&format!("{kind:?}")));
        }
    }

    /// `ClaimAdded` -> `claim_added`.
    fn snake_case(variant: &str) -> String {
        let mut out = String::new();
        for (i, ch) in variant.chars().enumerate() {
            if ch.is_ascii_uppercase() && i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        }
        out
    }

    fn artifact(hash: &str) -> SourceArtifact {
        SourceArtifact::new(
            ArtifactId::new(format!("artifact_{hash}")).unwrap(),
            SourceOriginKind::Markdown,
            "docs/checkout.md",
            hash,
        )
        .unwrap()
    }

    fn claim(value: &str) -> Claim {
        let mut claim = Claim::new(
            ClaimId::new("claim_cta").unwrap(),
            "CTA",
            PriorityRank::P1,
            OwnerRef::new("alice@example.com").unwrap(),
        )
        .unwrap();
        claim.status = ClaimStatus::Accepted;
        claim.scope.insert("source", "checkout").unwrap();
        claim.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_new").unwrap(),
            SegmentId::new("segment_checkout").unwrap(),
        ));
        let mut assertion = Assertion::new(
            AssertionId::new("assertion_color").unwrap(),
            Profile::DesignUi,
            "design_ui.color",
            AssertionOperator::Equals,
            Value::String(value.to_owned()),
        )
        .unwrap();
        assertion.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_new").unwrap(),
            SegmentId::new("segment_checkout").unwrap(),
        ));
        claim.add_assertion(assertion);
        claim
    }

    #[test]
    fn source_hash_change_routes_impacted_claim_owner() {
        let previous = DriftSnapshot::new(vec![artifact("old")], Vec::new(), Vec::new());
        let current = DriftSnapshot::new(vec![artifact("new")], vec![claim("red")], Vec::new());
        let events = detect_drift(&previous, &current);
        assert!(events
            .iter()
            .any(|event| event.kind == DriftKind::SourceContentChanged
                && event.owner_routes[0].email == "alice@example.com"));
    }

    /// One of two line-range sources that share a single file.
    fn same_file_artifact(alias: &str, hash: &str) -> SourceArtifact {
        SourceArtifact::new(
            ArtifactId::new(format!("artifact_{alias}")).unwrap(),
            SourceOriginKind::Markdown,
            "docs/policy/finance.md",
            hash,
        )
        .unwrap()
    }

    fn same_file_claim(id: &str, owner: &str, alias: &str) -> Claim {
        let mut claim = Claim::new(
            ClaimId::new(id).unwrap(),
            id,
            PriorityRank::P1,
            OwnerRef::new(owner).unwrap(),
        )
        .unwrap();
        claim.status = ClaimStatus::Accepted;
        claim.add_source_span(SourceSpan::new(
            ArtifactId::new(format!("artifact_{alias}")).unwrap(),
            SegmentId::new(format!("segment_{alias}")).unwrap(),
        ));
        claim
    }

    fn same_file_snapshot(policy_hash: &str, retention_hash: &str) -> DriftSnapshot {
        DriftSnapshot::new(
            vec![
                same_file_artifact("finance_policy", policy_hash),
                same_file_artifact("finance_receipt_retention", retention_hash),
            ],
            vec![
                same_file_claim("claim_policy", "alice@example.com", "finance_policy"),
                same_file_claim(
                    "claim_retention",
                    "bruna@example.com",
                    "finance_receipt_retention",
                ),
            ],
            Vec::new(),
        )
    }

    fn source_artifact_impacts(event: &DriftEvent) -> Vec<&str> {
        event
            .impacts
            .iter()
            .filter(|impact| impact.kind == DriftImpactKind::SourceArtifact)
            .map(|impact| impact.id.as_str())
            .collect()
    }

    #[test]
    fn same_file_sources_identical_snapshots_emit_no_events() {
        let previous = same_file_snapshot("decl:aaaa", "decl:bbbb");
        let current = same_file_snapshot("decl:aaaa", "decl:bbbb");
        assert_eq!(detect_drift(&previous, &current), Vec::new());

        // Declaration order must not matter either.
        let mut reordered = same_file_snapshot("decl:aaaa", "decl:bbbb");
        reordered.artifacts.reverse();
        assert_eq!(detect_drift(&previous, &reordered), Vec::new());
        assert_eq!(detect_drift(&reordered, &previous), Vec::new());
    }

    #[test]
    fn same_file_sources_one_changed_emits_one_event_for_that_source() {
        let previous = same_file_snapshot("decl:aaaa", "decl:bbbb");
        let current = same_file_snapshot("decl:aaaa", "decl:cccc");
        let events = detect_drift(&previous, &current);
        assert_eq!(events.len(), 1, "{events:?}");
        let event = &events[0];
        assert_eq!(event.kind, DriftKind::SourceContentChanged);
        assert_eq!(
            source_artifact_impacts(event),
            ["artifact_finance_receipt_retention"]
        );
        assert!(event
            .impacts
            .iter()
            .all(|impact| impact.id != "artifact_finance_policy" && impact.id != "claim_policy"));
        assert!(event.impacts.contains(&DriftImpact {
            kind: DriftImpactKind::Claim,
            id: "claim_retention".to_owned(),
        }));
        let owners: Vec<_> = event
            .owner_routes
            .iter()
            .map(|o| o.email.as_str())
            .collect();
        assert_eq!(owners, ["bruna@example.com"]);

        // The other sibling, for symmetry: the first-declared source changes.
        let current = same_file_snapshot("decl:dddd", "decl:bbbb");
        let events = detect_drift(&previous, &current);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(
            source_artifact_impacts(&events[0]),
            ["artifact_finance_policy"]
        );
    }

    #[test]
    fn same_file_sources_both_changed_emit_two_distinct_routed_events() {
        let previous = same_file_snapshot("decl:aaaa", "decl:bbbb");
        // Both sources end on the same new hash: ids must still differ.
        let current = same_file_snapshot("decl:cccc", "decl:cccc");
        let events = detect_drift(&previous, &current);
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(events
            .iter()
            .all(|event| event.kind == DriftKind::SourceContentChanged));
        assert_ne!(events[0].id, events[1].id);
        for (alias, owner) in [
            ("finance_policy", "alice@example.com"),
            ("finance_receipt_retention", "bruna@example.com"),
        ] {
            let id = format!("artifact_{alias}");
            let event = events
                .iter()
                .find(|event| source_artifact_impacts(event) == [id.as_str()])
                .unwrap_or_else(|| panic!("no event for {id}: {events:?}"));
            let owners: Vec<_> = event
                .owner_routes
                .iter()
                .map(|o| o.email.as_str())
                .collect();
            assert_eq!(owners, [owner]);
        }
    }

    #[test]
    fn same_file_sources_uri_fallback_skips_artifacts_claimed_by_id() {
        // `kept` matches by id; the re-identified artifact must fall back to
        // the remaining same-uri artifact, not to `kept`.
        let previous = DriftSnapshot::new(
            vec![
                same_file_artifact("renamed_old", "decl:aaaa"),
                same_file_artifact("kept", "decl:bbbb"),
            ],
            Vec::new(),
            Vec::new(),
        );
        let current = DriftSnapshot::new(
            vec![
                same_file_artifact("kept", "decl:bbbb"),
                same_file_artifact("renamed_new", "decl:cccc"),
            ],
            Vec::new(),
            Vec::new(),
        );
        let events = detect_drift(&previous, &current);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(
            source_artifact_impacts(&events[0]),
            ["artifact_renamed_new", "artifact_renamed_old"]
        );
    }

    #[test]
    fn changed_assertion_emits_claim_drift() {
        let previous = DriftSnapshot::new(Vec::new(), vec![claim("red")], Vec::new());
        let current = DriftSnapshot::new(Vec::new(), vec![claim("green")], Vec::new());
        let events = detect_drift(&previous, &current);
        assert!(events
            .iter()
            .any(|event| event.kind == DriftKind::ClaimAssertionsChanged));
    }

    /// The line-number id of an assertion stays in the impacts of an event
    /// and is no reason for one; the explanation names what changed.
    #[test]
    fn claim_drift_ignores_assertion_ids_and_names_the_changed_parts() {
        let drift = |old: &Claim, new: &Claim| {
            detect_drift(
                &DriftSnapshot::new(Vec::new(), vec![old.clone()], Vec::new()),
                &DriftSnapshot::new(Vec::new(), vec![new.clone()], Vec::new()),
            )
        };
        let old = claim("red");
        let mut moved = old.clone();
        moved.assertions[0].id = AssertionId::new("assertion_line_9").unwrap();
        assert_eq!(drift(&old, &moved), Vec::new());

        let mut new = moved.clone();
        new.priority = PriorityRank::P2;
        new.owner = OwnerRef::new("bruna@example.com").unwrap();
        new.source_spans.clear();
        new.assertions[0].condition = Some("modality=Should && where a.b == c".to_owned());
        let events = drift(&old, &new);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(
            events[0].explanation,
            "claim claim_cta changed without explicit resolution: \
             modality, priority, owner, source, condition"
        );
        assert_eq!(events[0].impacts[1].id, "claim_cta::assertion_line_9");
        assert_eq!(events[0].owner_routes, [new.owner.clone()]);
    }

    #[test]
    fn removed_oracle_coverage_is_drift() {
        let coverage = OracleCoverage {
            claim_id: ClaimId::new("claim_cta").unwrap(),
            assertion_id: Some(AssertionId::new("assertion_color").unwrap()),
            oracle_id: OracleId::new("oracle_visual").unwrap(),
            oracle_kind: OracleKind::Visual,
        };
        let previous = DriftSnapshot::new(Vec::new(), vec![claim("red")], vec![coverage]);
        let current = DriftSnapshot::new(Vec::new(), vec![claim("red")], Vec::new());
        let events = detect_drift(&previous, &current);
        assert!(events
            .iter()
            .any(|event| event.kind == DriftKind::OracleCoverageLost));
    }
}

// ---------------------------------------------------------------------------
// REQ-INV-005 — Closure-check oracle (walking skeleton)
//
// Spec: <requirements>/xprod/invariants/hueraki.md.
//
// Pre-ship deterministic answer: "every invariant is either implemented
// (with lineage) or deferred (with trigger)". Walking skeleton — runs
// off `hueraki_spec::Store` and the invariant fields already in scope.
// Adversarial-coverage *satisfaction* (bitmap) is REQ-INV-012 territory
// and not yet shipped; this skeleton therefore treats
// `AdversarialCoverage::NotApplicable` as auto-pass and any other value
// as "covered" for the implemented path (the strict `Required` bitmap
// check lands with REQ-INV-012). The `AdvCovUnsatisfied` variant is
// still emitted today for Implemented invariants whose
// adversarial_coverage is `Required` with empty lineage — see
// `closure_check` body comments for the precise predicate table.
// ---------------------------------------------------------------------------

/// Per-invariant outcome for the REQ-INV-005 closure-check oracle.
///
/// Values are ordered so that callers can deterministically sort by status
/// in verbose output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClosureStatus {
    /// Invariant satisfies REQ-INV-005 PASS predicate.
    Ok,
    /// `status=Implemented` invariant has no `Store::lineage(id)` rows.
    /// Also covers `status=Proposed` (no implementation path started).
    MissingLineage,
    /// `status=Implemented` invariant *has* lineage rows, but none carry
    /// both a non-empty (trimmed) `attributed_by` and a non-empty
    /// (trimmed) `date`. Per DEC-RAKI-003 D4 the `implemented` contract
    /// requires ≥1 attribution/date-complete `LineageEntry`; entries
    /// missing either field are parse-tolerated but contract-incomplete.
    /// This is a closure FAILURE (counts toward the exit code). Sorted
    /// adjacent to `MissingLineage` — both are lineage-gate failures of
    /// an `Implemented` invariant.
    IncompleteLineage,
    /// `status=Implemented`, lineage present, but
    /// `adversarial_coverage=Required` and no adversarial coverage was
    /// observed. Walking skeleton emits this only as a coarse signal;
    /// REQ-INV-012 will tighten the predicate with a bitmap.
    AdvCovUnsatisfied,
    /// `status=Deferred` without a `defer_trigger` (or with an empty one).
    DeferredNoTrigger,
    /// `status=Invalid` — explicitly removed from scope. Reported so
    /// reviewers see it; downstream policy decides whether to fail the
    /// run on Invalid presence (skeleton: yes, exit code counts these).
    InvalidStatus,
}

impl ClosureStatus {
    /// Stable string token for CLI output.
    pub fn as_str(self) -> &'static str {
        match self {
            ClosureStatus::Ok => "ok",
            ClosureStatus::MissingLineage => "missing-lineage",
            ClosureStatus::IncompleteLineage => "incomplete-lineage",
            ClosureStatus::AdvCovUnsatisfied => "adv-cov-unsatisfied",
            ClosureStatus::DeferredNoTrigger => "deferred-no-trigger",
            ClosureStatus::InvalidStatus => "invalid-status",
        }
    }

    /// `true` when the invariant satisfies REQ-INV-005 closure.
    pub fn is_ok(self) -> bool {
        matches!(self, ClosureStatus::Ok)
    }
}

/// Outcome of one `closure_check` run.
///
/// Carries one entry per invariant in the store (in `Store::all()`
/// order). Convenience helpers wrap the common queries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClosureReport {
    /// `(invariant_id, status)` pairs, one per invariant in the store.
    pub entries: Vec<(String, ClosureStatus)>,
}

impl ClosureReport {
    /// Count of entries whose status is not `Ok`. Suitable for use as a
    /// CLI exit code (capped at 255 by the caller).
    pub fn failure_count(&self) -> usize {
        self.entries.iter().filter(|(_, s)| !s.is_ok()).count()
    }

    /// Iterator over only the failing entries, preserving input order.
    pub fn failures(&self) -> impl Iterator<Item = &(String, ClosureStatus)> {
        self.entries.iter().filter(|(_, s)| !s.is_ok())
    }
}

/// Run the REQ-INV-005 closure-check oracle against a `Store`.
///
/// Predicate, mirroring the spec acceptance bullet:
///
/// | invariant.status | required for PASS                                      |
/// |------------------|--------------------------------------------------------|
/// | Implemented      | ≥1 attribution/date-complete lineage entry AND adv-met |
/// | Deferred         | `defer_trigger` is `Some(non_empty)`                   |
/// | Proposed         | (never closed — emits `MissingLineage`)                |
/// | Invalid          | (explicitly removed — emits `InvalidStatus`)           |
///
/// Lineage completeness gate (DEC-RAKI-003 D4, W-L3): an `Implemented`
/// invariant passes the lineage gate only when `Store::lineage(id)`
/// contains at least one `LineageEntry` whose `attributed_by` AND `date`
/// are both non-empty after trimming. Failure modes, in order:
///
/// * `Store::lineage(id)` empty → `MissingLineage`
/// * lineage present, none complete → `IncompleteLineage`
/// * ≥1 complete entry → proceed to adv-coverage
///
/// The "non-broken target" half of the DEC acceptance is a soft,
/// filesystem-bound check (does `file` exist / is `line_start..line_end`
/// in range) and is intentionally NOT done here: `closure_check` is a
/// pure function over a parsed `Store` and must not stat files. That
/// warning belongs in the cli `raki check` layer (deferred, cli crew).
///
/// Adversarial-coverage handling (walking skeleton, REQ-INV-012 will
/// tighten): `AdversarialCoverage::NotApplicable` always passes. Any
/// other value passes when the lineage gate above is satisfied; an
/// `Implemented` invariant with `Required` coverage and empty lineage
/// emits `MissingLineage` and one with present-but-incomplete lineage
/// emits `IncompleteLineage` (both disqualify before adv-coverage is
/// even consulted — `AdvCovUnsatisfied` is reserved for the future case
/// where lineage is complete but the bitmap reports zero adversarial
/// probes).
pub fn closure_check(store: &hueraki_spec::Store) -> ClosureReport {
    use hueraki_spec::{AdversarialCoverage, InvariantStatus};

    let mut entries: Vec<(String, ClosureStatus)> = Vec::with_capacity(store.all().len());
    for inv in store.all() {
        let status = match inv.status {
            InvariantStatus::Implemented => {
                // DEC-RAKI-003 D4 (W-L3): the `implemented` contract now
                // requires *complete* lineage, not merely non-empty.
                let lineage = store.lineage(&inv.id);
                let has_complete_lineage = lineage
                    .iter()
                    .any(|e| !e.attributed_by.trim().is_empty() && !e.date.trim().is_empty());
                if lineage.is_empty() {
                    ClosureStatus::MissingLineage
                } else if !has_complete_lineage {
                    // Lineage rows exist but none carries both
                    // attributed_by and date — fails the attribution/date
                    // completeness gate (closure FAILURE).
                    ClosureStatus::IncompleteLineage
                } else if inv.adversarial_coverage == AdversarialCoverage::NotApplicable {
                    ClosureStatus::Ok
                } else {
                    // Walking-skeleton stub: full bitmap check lands
                    // with REQ-INV-012. Until then, treat `Required` /
                    // `Optional` with attribution/date-complete lineage
                    // as Ok and let the future bitmap downgrade specific
                    // entries to AdvCovUnsatisfied. The variant is wired
                    // up so callers see it in the type today.
                    ClosureStatus::Ok
                }
            }
            InvariantStatus::Deferred => match inv.defer_trigger.as_deref() {
                Some(t) if !t.trim().is_empty() => ClosureStatus::Ok,
                _ => ClosureStatus::DeferredNoTrigger,
            },
            InvariantStatus::Proposed => ClosureStatus::MissingLineage,
            InvariantStatus::Invalid => ClosureStatus::InvalidStatus,
        };
        entries.push((inv.id.clone(), status));
    }
    ClosureReport { entries }
}

#[cfg(test)]
mod closure_tests {
    use super::*;
    use hueraki_spec::{
        AdversarialCoverage, Enforcement, EnforcementMechanism, Invariant, InvariantDetection,
        InvariantKind, InvariantSeam, InvariantStatus, LineageEntry, Store,
    };

    fn tmp_root(slug: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        let ns = format!(
            "hueraki-oracles-closure-test-{}-{}",
            slug,
            std::process::id()
        );
        p.push(ns);
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    fn inv(id: &str, status: InvariantStatus, adv: AdversarialCoverage) -> Invariant {
        Invariant {
            id: id.to_string(),
            title: format!("{id} fixture"),
            seam: InvariantSeam::Wire,
            kind: InvariantKind::Charset,
            detection: InvariantDetection::Tag,
            confidence: 3,
            upstream_ref: "RES-XPROD-INV-001".to_string(),
            enforcement: Enforcement {
                mechanism: EnforcementMechanism::Validator,
                location: Some("crates/foo/src/lib.rs".to_string()),
            },
            status,
            adversarial_coverage: adv,
            defer_trigger: None,
            defer_by: None,
            // DEC-RAKI-003 W-L1: provenance fields added to Invariant by
            // parser-spec; test fixtures default to None (compile-fix only).
            source_candidate_id: None,
            source_graph_hash: None,
            claim: None,
        }
    }

    fn lin(id: &str) -> LineageEntry {
        LineageEntry {
            invariant_id: id.to_string(),
            file: "crates/foo/src/lib.rs".to_string(),
            line_start: 10,
            line_end: 20,
            symbol: Some("crate::module::enforce".to_string()),
            evidence: Some("validator".to_string()),
            // DEC-RAKI-003 W-L1: attribution fields added to LineageEntry by
            // parser-spec; test fixture seeds non-empty values (compile-fix only).
            attributed_by: "alice@example.com".to_string(),
            date: "2026-05-29".to_string(),
            // DEC-RAKI-004 D3: digest absent in this fixture (compile-fix only).
            ..Default::default()
        }
    }

    /// Lineage entry with caller-controlled attribution/date — used to
    /// exercise the DEC-RAKI-003 W-L3 completeness gate. Pass empty (or
    /// whitespace-only) strings to model contract-incomplete legacy rows.
    fn lin_attr(id: &str, attributed_by: &str, date: &str) -> LineageEntry {
        LineageEntry {
            invariant_id: id.to_string(),
            file: "crates/foo/src/lib.rs".to_string(),
            line_start: 10,
            line_end: 20,
            symbol: Some("crate::module::enforce".to_string()),
            evidence: Some("validator".to_string()),
            attributed_by: attributed_by.to_string(),
            date: date.to_string(),
            // DEC-RAKI-004 D3: digest absent in this fixture (compile-fix only).
            ..Default::default()
        }
    }

    fn write_store(dir: &std::path::Path, invs: &[Invariant], lins: &[LineageEntry]) {
        std::fs::create_dir_all(dir).unwrap();
        let mut inv_buf = String::new();
        for (i, item) in invs.iter().enumerate() {
            if i > 0 {
                inv_buf.push('\n');
            }
            inv_buf.push_str(&item.to_block());
        }
        std::fs::write(dir.join("invariants.txt"), inv_buf).unwrap();

        let mut lin_buf = String::new();
        for (i, item) in lins.iter().enumerate() {
            if i > 0 {
                lin_buf.push('\n');
            }
            lin_buf.push_str(&item.to_block());
        }
        std::fs::write(dir.join("lineage.txt"), lin_buf).unwrap();
    }

    #[test]
    fn implemented_with_lineage_and_not_applicable_passes() {
        let root = tmp_root("ok-impl");
        let a = inv(
            "REQ-INV-101",
            InvariantStatus::Implemented,
            AdversarialCoverage::NotApplicable,
        );
        write_store(&root, &[a], &[lin("REQ-INV-101")]);
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].1, ClosureStatus::Ok);
        assert_eq!(report.failure_count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn implemented_without_lineage_is_missing_lineage() {
        let root = tmp_root("miss-lin");
        let a = inv(
            "REQ-INV-102",
            InvariantStatus::Implemented,
            AdversarialCoverage::Required,
        );
        write_store(&root, &[a], &[]);
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        assert_eq!(report.entries[0].1, ClosureStatus::MissingLineage);
        assert_eq!(report.failure_count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn implemented_with_complete_lineage_passes() {
        // DEC-RAKI-003 W-L3: ≥1 entry with both attributed_by + date.
        let root = tmp_root("complete-lin");
        let a = inv(
            "REQ-INV-110",
            InvariantStatus::Implemented,
            AdversarialCoverage::Required,
        );
        write_store(
            &root,
            &[a],
            &[lin_attr("REQ-INV-110", "bob@example.com", "2026-05-29")],
        );
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        assert_eq!(report.entries[0].1, ClosureStatus::Ok);
        assert_eq!(report.failure_count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn implemented_with_lineage_missing_attribution_is_incomplete() {
        // Lineage present, but attributed_by blank → IncompleteLineage. The
        // line is there with an empty value: a block without the line does
        // not parse at all (issue #174).
        let root = tmp_root("incomplete-attr");
        let a = inv(
            "REQ-INV-111",
            InvariantStatus::Implemented,
            AdversarialCoverage::NotApplicable,
        );
        write_store(&root, &[a], &[lin_attr("REQ-INV-111", " ", "2026-05-29")]);
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        assert_eq!(report.entries[0].1, ClosureStatus::IncompleteLineage);
        assert_eq!(report.failure_count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn implemented_with_lineage_missing_date_is_incomplete() {
        // Lineage present, attributed_by set, but date whitespace-only
        // → IncompleteLineage (trim-then-check, mirrors defer_trigger).
        let root = tmp_root("incomplete-date");
        let a = inv(
            "REQ-INV-112",
            InvariantStatus::Implemented,
            AdversarialCoverage::NotApplicable,
        );
        write_store(
            &root,
            &[a],
            &[lin_attr("REQ-INV-112", "carol@example.com", "   ")],
        );
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        assert_eq!(report.entries[0].1, ClosureStatus::IncompleteLineage);
        assert_eq!(report.failure_count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn implemented_passes_when_any_one_entry_is_complete() {
        // ≥1 (not all) complete entry satisfies the gate: one incomplete
        // legacy row + one complete row → Ok. Pins "any", not "all".
        let root = tmp_root("any-complete");
        let a = inv(
            "REQ-INV-113",
            InvariantStatus::Implemented,
            AdversarialCoverage::NotApplicable,
        );
        write_store(
            &root,
            &[a],
            &[
                lin_attr("REQ-INV-113", " ", " "),
                lin_attr("REQ-INV-113", "dave@example.com", "2026-05-29"),
            ],
        );
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        assert_eq!(report.entries[0].1, ClosureStatus::Ok);
        assert_eq!(report.failure_count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deferred_with_trigger_passes_without_trigger_fails() {
        let root = tmp_root("defer-mix");
        let mut good = inv(
            "REQ-INV-201",
            InvariantStatus::Deferred,
            AdversarialCoverage::NotApplicable,
        );
        good.defer_trigger = Some("upstream-charset-finalized".to_string());

        let mut blank = inv(
            "REQ-INV-202",
            InvariantStatus::Deferred,
            AdversarialCoverage::NotApplicable,
        );
        blank.defer_trigger = Some("   ".to_string());

        let absent = inv(
            "REQ-INV-203",
            InvariantStatus::Deferred,
            AdversarialCoverage::NotApplicable,
        );

        write_store(&root, &[good, blank, absent], &[]);
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        assert_eq!(report.entries.len(), 3);
        assert_eq!(report.entries[0].1, ClosureStatus::Ok);
        assert_eq!(report.entries[1].1, ClosureStatus::DeferredNoTrigger);
        assert_eq!(report.entries[2].1, ClosureStatus::DeferredNoTrigger);
        assert_eq!(report.failure_count(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn proposed_and_invalid_status_are_emitted() {
        let root = tmp_root("prop-inval");
        let prop = inv(
            "REQ-INV-301",
            InvariantStatus::Proposed,
            AdversarialCoverage::NotApplicable,
        );
        let inval = inv(
            "REQ-INV-302",
            InvariantStatus::Invalid,
            AdversarialCoverage::NotApplicable,
        );
        write_store(&root, &[prop, inval], &[]);
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        assert_eq!(report.entries[0].1, ClosureStatus::MissingLineage);
        assert_eq!(report.entries[1].1, ClosureStatus::InvalidStatus);
        assert_eq!(report.failure_count(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failures_iterator_skips_ok_entries() {
        let root = tmp_root("iter");
        let a = inv(
            "REQ-INV-A",
            InvariantStatus::Implemented,
            AdversarialCoverage::NotApplicable,
        );
        let b = inv(
            "REQ-INV-B",
            InvariantStatus::Proposed,
            AdversarialCoverage::NotApplicable,
        );
        write_store(&root, &[a, b], &[lin("REQ-INV-A")]);
        let store = Store::open(&root).unwrap();
        let report = closure_check(&store);
        let only_failures: Vec<&(String, ClosureStatus)> = report.failures().collect();
        assert_eq!(only_failures.len(), 1);
        assert_eq!(only_failures[0].0, "REQ-INV-B");
        assert_eq!(only_failures[0].1, ClosureStatus::MissingLineage);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn closure_status_string_tokens_are_stable() {
        // Locks the as_str() surface so CLI output stays grep-friendly.
        assert_eq!(ClosureStatus::Ok.as_str(), "ok");
        assert_eq!(ClosureStatus::MissingLineage.as_str(), "missing-lineage");
        assert_eq!(
            ClosureStatus::IncompleteLineage.as_str(),
            "incomplete-lineage"
        );
        assert_eq!(
            ClosureStatus::AdvCovUnsatisfied.as_str(),
            "adv-cov-unsatisfied"
        );
        assert_eq!(
            ClosureStatus::DeferredNoTrigger.as_str(),
            "deferred-no-trigger"
        );
        assert_eq!(ClosureStatus::InvalidStatus.as_str(), "invalid-status");
    }

    #[test]
    fn closure_status_has_no_variant_for_a_cli_side_status() {
        // `stale-lineage` (ADR-0004) and `unreferenced-symbol` (ADR-0008) are
        // status strings of the CLI, which reads the span files. The oracle
        // reads no file and has no variant for either. The match has no
        // wildcard arm: a new variant does not compile until it is listed
        // here, and is then held to the same rule.
        let all = [
            ClosureStatus::Ok,
            ClosureStatus::MissingLineage,
            ClosureStatus::IncompleteLineage,
            ClosureStatus::AdvCovUnsatisfied,
            ClosureStatus::DeferredNoTrigger,
            ClosureStatus::InvalidStatus,
        ];
        for status in all {
            match status {
                ClosureStatus::Ok
                | ClosureStatus::MissingLineage
                | ClosureStatus::IncompleteLineage
                | ClosureStatus::AdvCovUnsatisfied
                | ClosureStatus::DeferredNoTrigger
                | ClosureStatus::InvalidStatus => {}
            }
            assert_ne!(status.as_str(), "stale-lineage");
            assert_ne!(status.as_str(), "unreferenced-symbol");
        }
        let tokens: std::collections::BTreeSet<&str> = all.iter().map(|s| s.as_str()).collect();
        assert_eq!(tokens.len(), all.len(), "one token per variant");
    }
}

#[cfg(test)]
mod drift_and_closure_tests {
    #[test]
    fn drift_kinds_order_impacts_and_snapshot_new() {
        use super::{DriftImpact, DriftImpactKind, DriftKind, DriftSnapshot};
        let mut kinds = DriftKind::ALL;
        kinds.sort();
        assert_eq!(kinds, DriftKind::ALL);
        let mut impact_kinds = DriftImpactKind::ALL;
        impact_kinds.sort();
        assert_eq!(impact_kinds, DriftImpactKind::ALL);

        let impact = |kind, id: &str| DriftImpact {
            kind,
            id: id.into(),
        };
        let mut impacts = vec![
            impact(DriftImpactKind::Oracle, "a"),
            impact(DriftImpactKind::Claim, "b"),
            impact(DriftImpactKind::Claim, "a"),
            impact(DriftImpactKind::SourceArtifact, "z"),
        ];
        impacts.sort();
        assert_eq!(
            impacts,
            vec![
                impact(DriftImpactKind::SourceArtifact, "z"),
                impact(DriftImpactKind::Claim, "a"),
                impact(DriftImpactKind::Claim, "b"),
                impact(DriftImpactKind::Oracle, "a"),
            ]
        );

        let empty = DriftSnapshot::new(Vec::new(), Vec::new(), Vec::new());
        assert_eq!(empty, DriftSnapshot::default());
        let coverage = hueraki_core::OracleCoverage {
            claim_id: hueraki_core::ClaimId::new("c").unwrap(),
            assertion_id: None,
            oracle_id: hueraki_core::OracleId::new("o").unwrap(),
            oracle_kind: hueraki_core::OracleKind::Smt,
        };
        let snapshot = DriftSnapshot::new(Vec::new(), Vec::new(), vec![coverage.clone()]);
        assert!(snapshot.artifacts.is_empty());
        assert!(snapshot.claims.is_empty());
        assert_eq!(snapshot.oracle_coverage, vec![coverage]);
    }

    #[test]
    fn closure_report_counts_and_lists_failures_in_input_order() {
        use super::{ClosureReport, ClosureStatus};
        let report = ClosureReport {
            entries: vec![
                ("d".into(), ClosureStatus::InvalidStatus),
                ("a".into(), ClosureStatus::Ok),
                ("c".into(), ClosureStatus::MissingLineage),
                ("b".into(), ClosureStatus::Ok),
                ("e".into(), ClosureStatus::DeferredNoTrigger),
            ],
        };
        assert_eq!(report.failure_count(), 3);
        let failing: Vec<&str> = report.failures().map(|(id, _)| id.as_str()).collect();
        assert_eq!(failing, ["d", "c", "e"]);
        assert_eq!(ClosureReport::default().failure_count(), 0);
        assert_eq!(ClosureReport::default().failures().count(), 0);
        for status in [
            ClosureStatus::MissingLineage,
            ClosureStatus::IncompleteLineage,
            ClosureStatus::AdvCovUnsatisfied,
            ClosureStatus::DeferredNoTrigger,
            ClosureStatus::InvalidStatus,
        ] {
            assert!(!status.is_ok());
        }
        assert!(ClosureStatus::Ok.is_ok());
    }
}
