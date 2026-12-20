//! Huemul-style anchor storage for HueRaki.
//!
//! The store is intentionally implemented as an anchor model, not as a table
//! per Rust struct. Stable anchors identify business objects; append-only
//! attributes and ties carry temporal facts. Materialized maps provide current
//! product views without becoming the source of truth.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

use hueraki_core::{
    Assertion, Claim, ClaimId, ClaimStatus, Conflict, ConflictId, OwnerRef, Person, PersonId,
    Resolution, SourceArtifact, SourceLocator, SourceOriginKind, SourceSegment, SourceSpan,
    ValidationError, Value,
};

/// Append-only claim store boundary.
pub trait ClaimStore {
    type Error;

    fn append_claim(&mut self, claim: Claim) -> Result<(), Self::Error>;
    fn get_claim(&self, id: &ClaimId) -> Result<Option<Claim>, Self::Error>;
}

/// Append-only source store boundary.
pub trait SourceStore {
    type Error;

    fn append_artifact(&mut self, artifact: SourceArtifact) -> Result<(), Self::Error>;
    fn append_segment(&mut self, segment: SourceSegment) -> Result<(), Self::Error>;
}

/// Person/contact directory boundary.
pub trait PersonStore {
    type Error;

    fn upsert_person(&mut self, person: Person) -> Result<(), Self::Error>;
    fn get_person(&self, id: &PersonId) -> Result<Option<Person>, Self::Error>;
}

/// Conflict storage boundary.
pub trait ConflictStore {
    type Error;

    fn append_conflict(&mut self, conflict: Conflict) -> Result<(), Self::Error>;
    fn get_conflict(&self, id: &ConflictId) -> Result<Option<Conflict>, Self::Error>;
}

/// Anchor namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AnchorKind {
    Person,
    SourceArtifact,
    SourceSegment,
    Claim,
    Assertion,
    Conflict,
    Waiver,
    Oracle,
    DriftEvent,
}

impl fmt::Display for AnchorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AnchorKind::Person => "person",
            AnchorKind::SourceArtifact => "source_artifact",
            AnchorKind::SourceSegment => "source_segment",
            AnchorKind::Claim => "claim",
            AnchorKind::Assertion => "assertion",
            AnchorKind::Conflict => "conflict",
            AnchorKind::Waiver => "waiver",
            AnchorKind::Oracle => "oracle",
            AnchorKind::DriftEvent => "drift_event",
        })
    }
}

/// Stable anchor. Anchors are never updated in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub id: String,
    pub kind: AnchorKind,
    pub created_at: u64,
}

/// Append-only attribute fact for an anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeRecord {
    pub anchor_id: String,
    pub name: String,
    pub value: String,
    pub valid_from: u64,
    pub asserted_at: u64,
    pub source_anchor: Option<String>,
}

/// Relationship kind between anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TieKind {
    Owns,
    ContainsAssertion,
    ClaimSourceArtifact,
    ClaimSourceSegment,
    AssertionSourceArtifact,
    AssertionSourceSegment,
    SegmentOfArtifact,
    Supersedes,
    ConflictInvolvesClaim,
    ConflictRequiresOwner,
    DerivesFrom,
    /// A defeasible defeat: the winning claim defeats a losing claim.
    Defeats,
    /// A conflict was resolved by (defeated in favor of) the winning claim.
    ConflictResolvedBy,
}

impl fmt::Display for TieKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TieKind::Owns => "owns",
            TieKind::ContainsAssertion => "contains_assertion",
            TieKind::ClaimSourceArtifact => "claim_source_artifact",
            TieKind::ClaimSourceSegment => "claim_source_segment",
            TieKind::AssertionSourceArtifact => "assertion_source_artifact",
            TieKind::AssertionSourceSegment => "assertion_source_segment",
            TieKind::SegmentOfArtifact => "segment_of_artifact",
            TieKind::Supersedes => "supersedes",
            TieKind::ConflictInvolvesClaim => "conflict_involves_claim",
            TieKind::ConflictRequiresOwner => "conflict_requires_owner",
            TieKind::DerivesFrom => "derives_from",
            TieKind::Defeats => "defeats",
            TieKind::ConflictResolvedBy => "conflict_resolved_by",
        })
    }
}

/// Append-only tie fact between two anchors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TieRecord {
    pub from_anchor: String,
    pub to_anchor: String,
    pub kind: TieKind,
    pub valid_from: u64,
    pub asserted_at: u64,
    pub source_anchor: Option<String>,
}

/// Product-facing owner work queue projection.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnerInbox {
    pub owner_email: String,
    pub claims: Vec<Claim>,
    pub conflicts: Vec<Conflict>,
}

/// Storage failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    AnchorKindMismatch {
        anchor_id: String,
        expected: AnchorKind,
        actual: AnchorKind,
    },
    MissingAnchor {
        anchor_id: String,
        expected: AnchorKind,
    },
    Validation(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::AnchorKindMismatch {
                anchor_id,
                expected,
                actual,
            } => write!(
                f,
                "anchor {anchor_id:?} has kind {actual}, expected {expected}"
            ),
            StoreError::MissingAnchor {
                anchor_id,
                expected,
            } => write!(f, "missing {expected} anchor {anchor_id:?}"),
            StoreError::Validation(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<ValidationError> for StoreError {
    fn from(value: ValidationError) -> Self {
        StoreError::Validation(value.to_string())
    }
}

/// In-process Huemul-style anchor store.
///
/// This is the executable storage model for tests and local CLI workflows. A
/// database adapter can persist the same anchors, attributes and ties without
/// changing callers.
#[derive(Debug, Clone, Default)]
pub struct HuemulStore {
    clock: u64,
    anchors: BTreeMap<String, Anchor>,
    attributes: Vec<AttributeRecord>,
    ties: Vec<TieRecord>,
    people: BTreeMap<PersonId, Person>,
    people_by_email: BTreeMap<String, PersonId>,
    artifacts: BTreeMap<String, SourceArtifact>,
    segments: BTreeMap<String, SourceSegment>,
    claims: BTreeMap<ClaimId, Claim>,
    conflicts: BTreeMap<ConflictId, Conflict>,
}

impl HuemulStore {
    /// Create an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current anchors.
    pub fn anchors(&self) -> impl Iterator<Item = &Anchor> {
        self.anchors.values()
    }

    /// Append-only attribute facts.
    pub fn attributes(&self) -> &[AttributeRecord] {
        &self.attributes
    }

    /// Append-only tie facts.
    pub fn ties(&self) -> &[TieRecord] {
        &self.ties
    }

    /// Materialized current claims ordered by priority then id.
    pub fn current_claims(&self) -> Vec<Claim> {
        let mut claims: Vec<_> = self.claims.values().cloned().collect();
        claims.sort_by_key(|claim| (claim.priority.rank(), claim.id.to_string()));
        claims
    }

    /// Materialized open conflicts ordered by id.
    pub fn open_conflicts(&self) -> Vec<Conflict> {
        self.conflicts.values().cloned().collect()
    }

    /// Product-facing owner inbox.
    pub fn inbox(&self, email: &str) -> OwnerInbox {
        let mut claims: Vec<_> = self
            .claims
            .values()
            .filter(|claim| claim.owner.email == email)
            .cloned()
            .collect();
        claims.sort_by_key(|claim| (claim.priority.rank(), claim.id.to_string()));

        let mut conflicts: Vec<_> = self
            .conflicts
            .values()
            .filter(|conflict| {
                conflict
                    .decision_required_from
                    .iter()
                    .any(|owner| owner.email == email)
            })
            .cloned()
            .collect();
        conflicts.sort_by_key(|conflict| conflict.id.to_string());

        OwnerInbox {
            owner_email: email.to_owned(),
            claims,
            conflicts,
        }
    }

    /// All ties touching an anchor. This is the low-level lineage primitive.
    pub fn lineage_for_anchor(&self, anchor_id: &str) -> Vec<TieRecord> {
        self.ties
            .iter()
            .filter(|tie| tie.from_anchor == anchor_id || tie.to_anchor == anchor_id)
            .cloned()
            .collect()
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn ensure_anchor(&mut self, id: String, kind: AnchorKind) -> Result<(), StoreError> {
        if let Some(anchor) = self.anchors.get(&id) {
            if anchor.kind == kind {
                return Ok(());
            }
            return Err(StoreError::AnchorKindMismatch {
                anchor_id: id,
                expected: kind,
                actual: anchor.kind,
            });
        }
        let created_at = self.tick();
        self.anchors.insert(
            id.clone(),
            Anchor {
                id,
                kind,
                created_at,
            },
        );
        Ok(())
    }

    fn require_anchor(&self, id: &str, kind: AnchorKind) -> Result<(), StoreError> {
        match self.anchors.get(id) {
            Some(anchor) if anchor.kind == kind => Ok(()),
            Some(anchor) => Err(StoreError::AnchorKindMismatch {
                anchor_id: id.to_owned(),
                expected: kind,
                actual: anchor.kind,
            }),
            None => Err(StoreError::MissingAnchor {
                anchor_id: id.to_owned(),
                expected: kind,
            }),
        }
    }

    fn attr(
        &mut self,
        anchor_id: &str,
        name: impl Into<String>,
        value: impl Into<String>,
        source_anchor: Option<String>,
    ) {
        let now = self.tick();
        self.attributes.push(AttributeRecord {
            anchor_id: anchor_id.to_owned(),
            name: name.into(),
            value: value.into(),
            valid_from: now,
            asserted_at: now,
            source_anchor,
        });
    }

    fn tie(
        &mut self,
        from_anchor: impl Into<String>,
        to_anchor: impl Into<String>,
        kind: TieKind,
        source_anchor: Option<String>,
    ) {
        let now = self.tick();
        self.ties.push(TieRecord {
            from_anchor: from_anchor.into(),
            to_anchor: to_anchor.into(),
            kind,
            valid_from: now,
            asserted_at: now,
            source_anchor,
        });
    }

    fn append_owner_tie(&mut self, claim_id: &str, owner: &OwnerRef) -> Result<(), StoreError> {
        let owner_anchor = if let Some(person_id) = &owner.person_id {
            person_id.to_string()
        } else if let Some(person_id) = self.people_by_email.get(&owner.email) {
            person_id.to_string()
        } else {
            let synthetic_id = format!("person_email_{}", sanitize_anchor_fragment(&owner.email));
            self.ensure_anchor(synthetic_id.clone(), AnchorKind::Person)?;
            self.attr(&synthetic_id, "email", owner.email.clone(), None);
            synthetic_id
        };
        self.tie(claim_id, owner_anchor, TieKind::Owns, None);
        Ok(())
    }

    fn append_source_span_ties(
        &mut self,
        from_anchor: &str,
        span: &SourceSpan,
        artifact_kind: TieKind,
        segment_kind: TieKind,
    ) -> Result<(), StoreError> {
        let artifact_id = span.artifact_id.to_string();
        let segment_id = span.segment_id.to_string();
        self.require_anchor(&artifact_id, AnchorKind::SourceArtifact)?;
        self.require_anchor(&segment_id, AnchorKind::SourceSegment)?;
        self.tie(from_anchor, artifact_id, artifact_kind, None);
        self.tie(from_anchor, segment_id, segment_kind, None);
        Ok(())
    }

    fn append_assertion(
        &mut self,
        claim_id: &str,
        assertion: &Assertion,
    ) -> Result<String, StoreError> {
        let assertion_anchor = assertion_anchor_id(claim_id, &assertion.id.to_string());
        self.ensure_anchor(assertion_anchor.clone(), AnchorKind::Assertion)?;
        self.attr(
            &assertion_anchor,
            "assertion_id",
            assertion.id.to_string(),
            None,
        );
        self.attr(
            &assertion_anchor,
            "profile",
            assertion.profile.stable_name().to_string(),
            None,
        );
        self.attr(
            &assertion_anchor,
            "operator",
            assertion.operator.stable_name().to_string(),
            None,
        );
        self.attr(
            &assertion_anchor,
            "property",
            assertion.property.clone(),
            None,
        );
        self.attr(
            &assertion_anchor,
            "value",
            value_to_string(&assertion.value),
            None,
        );
        if let Some(condition) = &assertion.condition {
            self.attr(&assertion_anchor, "condition", condition.clone(), None);
        }
        for span in &assertion.source_spans {
            self.append_source_span_ties(
                &assertion_anchor,
                span,
                TieKind::AssertionSourceArtifact,
                TieKind::AssertionSourceSegment,
            )?;
        }
        self.tie(
            claim_id,
            assertion_anchor.clone(),
            TieKind::ContainsAssertion,
            None,
        );
        Ok(assertion_anchor)
    }
}

/// Summary of what an [`HuemulStore::apply_resolution`] call durably recorded.
///
/// Returned instead of erroring on a missing winner/loser anchor: a claim id
/// that is not present as an anchor is silently skipped, and the counts let the
/// caller see exactly how much was applied. All counts are zero for an
/// [`Resolution::Escalate`] except `escalated_owners`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResolutionOutcome {
    /// Loser claims whose status was moved to `Superseded` (anchor present).
    pub superseded: usize,
    /// Winner -> loser defeat ties recorded (one per applied loser).
    pub defeat_ties: usize,
    /// Loser claim ids skipped because no matching anchor exists.
    pub skipped_losers: usize,
    /// Decision-required owners recorded for an escalation.
    pub escalated_owners: usize,
}

impl HuemulStore {
    /// Durably apply a conflict [`Resolution`].
    ///
    /// On [`Resolution::Resolved`]: for EACH claim id in `defeat.losers` (the
    /// full defeated set, not just `defeat.loser`) that is present as a claim
    /// anchor, append a new `status = Superseded` attribute (preserving history)
    /// AND move the materialized claim's status to [`ClaimStatus::Superseded`]
    /// so [`HuemulStore::current_claims`] reflects it; record a
    /// [`TieKind::Defeats`] tie winner -> loser with the defeat `basis` (via
    /// the core `DefeatBasis::stable_name`) recorded as an attribute on the
    /// loser claim
    /// anchor; and record one [`TieKind::ConflictResolvedBy`] tie conflict ->
    /// winner linking the resolution to the conflict anchor. A loser/winner id
    /// with no matching anchor is skipped (counted in the returned
    /// [`ResolutionOutcome`]) without panicking.
    ///
    /// TELEO-19: the core `Defeat` carries a per-loser basis vector
    /// (`defeat.loser_bases`, index-aligned with `defeat.losers`) because losers
    /// may be eliminated on different grounds within one narrowing tournament.
    /// Each loser tie records ITS OWN elimination basis. A hand-built `Defeat`
    /// whose `loser_bases` is shorter than `losers` falls back to the single
    /// deciding `basis` for the unfilled positions.
    ///
    /// On [`Resolution::Escalate`]: record each decision-required owner as a
    /// [`TieKind::ConflictRequiresOwner`] tie from the conflict anchor to the
    /// owner anchor and tag the conflict anchor with a
    /// `decision_required = <email>` attribute. Claim statuses are left
    /// unchanged.
    pub fn apply_resolution(
        &mut self,
        conflict_id: &ConflictId,
        resolution: &Resolution,
    ) -> ResolutionOutcome {
        let conflict_anchor = conflict_id.to_string();
        let mut outcome = ResolutionOutcome::default();
        match resolution {
            Resolution::Resolved(defeat) => {
                let winner_id = defeat.winner.to_string();
                let winner_present = matches!(
                    self.anchors.get(&winner_id),
                    Some(anchor) if anchor.kind == AnchorKind::Claim
                );
                for (loser_idx, loser) in defeat.losers.iter().enumerate() {
                    let loser_id = loser.to_string();
                    let loser_present = matches!(
                        self.anchors.get(&loser_id),
                        Some(anchor) if anchor.kind == AnchorKind::Claim
                    );
                    if !loser_present {
                        outcome.skipped_losers += 1;
                        continue;
                    }
                    // Append-only: new status fact preserves history.
                    self.attr(
                        &loser_id,
                        "status",
                        ClaimStatus::Superseded.stable_name().to_string(),
                        Some(conflict_anchor.clone()),
                    );
                    // Materialized view: current_claims() reads self.claims.
                    if let Some(claim) = self.claims.get_mut(loser) {
                        claim.status = ClaimStatus::Superseded;
                    }
                    outcome.superseded += 1;
                    if winner_present {
                        // TELEO-19: record the basis on which THIS loser was
                        // eliminated (the narrowing tier that defeated it), not
                        // merely the winner's deciding basis. Falls back to the
                        // single `basis` if a hand-built `Defeat` left
                        // `loser_bases` short of `losers`.
                        let loser_basis = defeat
                            .loser_bases
                            .get(loser_idx)
                            .copied()
                            .unwrap_or(defeat.basis);
                        self.attr(
                            &loser_id,
                            "defeat_basis",
                            loser_basis.stable_name().to_string(),
                            Some(conflict_anchor.clone()),
                        );
                        self.tie(
                            winner_id.clone(),
                            loser_id,
                            TieKind::Defeats,
                            Some(conflict_anchor.clone()),
                        );
                        outcome.defeat_ties += 1;
                    }
                }
                if winner_present {
                    self.tie(
                        conflict_anchor,
                        winner_id,
                        TieKind::ConflictResolvedBy,
                        None,
                    );
                }
            }
            Resolution::Escalate(owners) => {
                for owner in owners {
                    let owner_anchor = self.owner_anchor_id(owner);
                    self.attr(
                        &conflict_anchor,
                        "decision_required",
                        owner.email.clone(),
                        None,
                    );
                    self.tie(
                        conflict_anchor.clone(),
                        owner_anchor,
                        TieKind::ConflictRequiresOwner,
                        None,
                    );
                    outcome.escalated_owners += 1;
                }
            }
        }
        outcome
    }

    /// Resolve (or synthesize) the anchor id for an owner, mirroring the logic
    /// in `append_owner_tie` / `append_conflict`.
    fn owner_anchor_id(&mut self, owner: &OwnerRef) -> String {
        if let Some(person_id) = &owner.person_id {
            person_id.to_string()
        } else if let Some(person_id) = self.people_by_email.get(&owner.email) {
            person_id.to_string()
        } else {
            let synthetic_id = format!("person_email_{}", sanitize_anchor_fragment(&owner.email));
            let _ = self.ensure_anchor(synthetic_id.clone(), AnchorKind::Person);
            self.attr(&synthetic_id, "email", owner.email.clone(), None);
            synthetic_id
        }
    }
}

impl ClaimStore for HuemulStore {
    type Error = StoreError;

    fn append_claim(&mut self, claim: Claim) -> Result<(), Self::Error> {
        claim.validate()?;
        let claim_id = claim.id.to_string();
        self.ensure_anchor(claim_id.clone(), AnchorKind::Claim)?;
        self.attr(&claim_id, "title", claim.title.clone(), None);
        self.attr(
            &claim_id,
            "kind",
            claim.kind.stable_name().to_string(),
            None,
        );
        self.attr(
            &claim_id,
            "status",
            claim.status.stable_name().to_string(),
            None,
        );
        self.attr(
            &claim_id,
            "modality",
            claim.modality.stable_name().to_string(),
            None,
        );
        self.attr(
            &claim_id,
            "hardness",
            claim.hardness.stable_name().to_string(),
            None,
        );
        self.attr(
            &claim_id,
            "priority",
            claim.priority.rank().to_string(),
            None,
        );
        self.attr(&claim_id, "priority_label", claim.priority.label(), None);
        self.attr(&claim_id, "owner_email", claim.owner.email.clone(), None);
        if let Some(rationale) = &claim.rationale {
            self.attr(&claim_id, "rationale", rationale.clone(), None);
        }
        for (key, value) in claim.scope.iter() {
            self.attr(&claim_id, format!("scope.{key}"), value.clone(), None);
        }
        for span in &claim.source_spans {
            self.append_source_span_ties(
                &claim_id,
                span,
                TieKind::ClaimSourceArtifact,
                TieKind::ClaimSourceSegment,
            )?;
        }
        self.append_owner_tie(&claim_id, &claim.owner)?;
        for superseded in &claim.supersedes {
            let target = superseded.to_string();
            self.require_anchor(&target, AnchorKind::Claim)?;
            self.tie(&claim_id, target, TieKind::Supersedes, None);
        }
        for assertion in &claim.assertions {
            self.append_assertion(&claim_id, assertion)?;
        }
        self.claims.insert(claim.id.clone(), claim);
        Ok(())
    }

    fn get_claim(&self, id: &ClaimId) -> Result<Option<Claim>, Self::Error> {
        Ok(self.claims.get(id).cloned())
    }
}

impl SourceStore for HuemulStore {
    type Error = StoreError;

    fn append_artifact(&mut self, artifact: SourceArtifact) -> Result<(), Self::Error> {
        let artifact_id = artifact.id.to_string();
        self.ensure_anchor(artifact_id.clone(), AnchorKind::SourceArtifact)?;
        self.attr(
            &artifact_id,
            "origin_kind",
            artifact.origin_kind.stable_name().to_string(),
            None,
        );
        // Fidelity: `Other(String)` carries a payload the tag-only stable_name
        // does not encode. Persist it as a companion attribute so the full detail
        // survives in the audit record without requiring round-trip read-back.
        if let SourceOriginKind::Other(label) = &artifact.origin_kind {
            self.attr(&artifact_id, "origin_kind_other", label.clone(), None);
        }
        self.attr(&artifact_id, "uri", artifact.uri.clone(), None);
        self.attr(
            &artifact_id,
            "content_hash",
            artifact.content_hash.clone(),
            None,
        );
        self.attr(&artifact_id, "version", artifact.version.to_string(), None);
        if let Some(mime_type) = &artifact.mime_type {
            self.attr(&artifact_id, "mime_type", mime_type.clone(), None);
        }
        if let Some(previous_version) = &artifact.previous_version {
            self.attr(
                &artifact_id,
                "previous_version",
                previous_version.to_string(),
                None,
            );
        }
        self.artifacts.insert(artifact_id, artifact);
        Ok(())
    }

    fn append_segment(&mut self, segment: SourceSegment) -> Result<(), Self::Error> {
        let artifact_id = segment.artifact_id.to_string();
        self.require_anchor(&artifact_id, AnchorKind::SourceArtifact)?;
        let segment_id = segment.id.to_string();
        self.ensure_anchor(segment_id.clone(), AnchorKind::SourceSegment)?;
        // DEFER-STORE-W5-1: persist the SourceLocator as a `locator` tag carrying
        // the frozen `stable_name` wire contract, plus one companion attribute per
        // payload field — replacing the opaque, compiler-coupled `{:?}` Debug
        // spelling. Each numeric/text field round-trips verbatim; `heading_path` is
        // written as one delimiter-free `locator_heading` attribute per element in
        // order (DEFER-TELEO-17 style), so a heading containing any separator
        // survives. `WholeArtifact` has no payload.
        self.attr(
            &segment_id,
            "locator",
            segment.locator.stable_name().to_string(),
            None,
        );
        match &segment.locator {
            SourceLocator::Markdown {
                heading_path,
                line_start,
                line_end,
            } => {
                for heading in heading_path {
                    self.attr(&segment_id, "locator_heading", heading.clone(), None);
                }
                self.attr(
                    &segment_id,
                    "locator_line_start",
                    line_start.to_string(),
                    None,
                );
                self.attr(&segment_id, "locator_line_end", line_end.to_string(), None);
            }
            SourceLocator::Pdf { page, block } => {
                self.attr(&segment_id, "locator_page", page.to_string(), None);
                if let Some(block) = block {
                    self.attr(&segment_id, "locator_block", block.clone(), None);
                }
            }
            SourceLocator::ImageRegion {
                x,
                y,
                width,
                height,
            } => {
                self.attr(&segment_id, "locator_x", x.to_string(), None);
                self.attr(&segment_id, "locator_y", y.to_string(), None);
                self.attr(&segment_id, "locator_width", width.to_string(), None);
                self.attr(&segment_id, "locator_height", height.to_string(), None);
            }
            SourceLocator::AudioRange {
                start_ms,
                end_ms,
                speaker,
            } => {
                self.attr(&segment_id, "locator_start_ms", start_ms.to_string(), None);
                self.attr(&segment_id, "locator_end_ms", end_ms.to_string(), None);
                if let Some(speaker) = speaker {
                    self.attr(&segment_id, "locator_speaker", speaker.clone(), None);
                }
            }
            SourceLocator::CodeRange {
                path,
                symbol,
                line_start,
                line_end,
            } => {
                self.attr(&segment_id, "locator_path", path.clone(), None);
                if let Some(symbol) = symbol {
                    self.attr(&segment_id, "locator_symbol", symbol.clone(), None);
                }
                self.attr(
                    &segment_id,
                    "locator_line_start",
                    line_start.to_string(),
                    None,
                );
                self.attr(&segment_id, "locator_line_end", line_end.to_string(), None);
            }
            SourceLocator::WholeArtifact => {}
            SourceLocator::Other(detail) => {
                self.attr(&segment_id, "locator_detail", detail.clone(), None);
            }
        }
        if let Some(text) = &segment.normalized_text {
            self.attr(&segment_id, "normalized_text", text.clone(), None);
        }
        self.tie(
            segment_id.clone(),
            artifact_id,
            TieKind::SegmentOfArtifact,
            None,
        );
        self.segments.insert(segment_id, segment);
        Ok(())
    }
}

impl PersonStore for HuemulStore {
    type Error = StoreError;

    fn upsert_person(&mut self, person: Person) -> Result<(), Self::Error> {
        let person_id = person.id.to_string();
        self.ensure_anchor(person_id.clone(), AnchorKind::Person)?;
        self.attr(&person_id, "email", person.email.clone(), None);
        self.attr(&person_id, "active", person.active.to_string(), None);
        if let Some(display_name) = &person.display_name {
            self.attr(&person_id, "display_name", display_name.clone(), None);
        }
        if let Some(team) = &person.team {
            self.attr(&person_id, "team", team.clone(), None);
        }
        self.people_by_email
            .insert(person.email.clone(), person.id.clone());
        self.people.insert(person.id.clone(), person);
        Ok(())
    }

    fn get_person(&self, id: &PersonId) -> Result<Option<Person>, Self::Error> {
        Ok(self.people.get(id).cloned())
    }
}

impl ConflictStore for HuemulStore {
    type Error = StoreError;

    fn append_conflict(&mut self, conflict: Conflict) -> Result<(), Self::Error> {
        let conflict_id = conflict.id.to_string();
        self.ensure_anchor(conflict_id.clone(), AnchorKind::Conflict)?;
        self.attr(
            &conflict_id,
            "kind",
            conflict.kind.stable_name().to_string(),
            None,
        );
        self.attr(
            &conflict_id,
            "explanation",
            conflict.explanation.clone(),
            None,
        );
        for claim_id in &conflict.claims {
            let claim_anchor = claim_id.to_string();
            self.require_anchor(&claim_anchor, AnchorKind::Claim)?;
            self.tie(
                conflict_id.clone(),
                claim_anchor,
                TieKind::ConflictInvolvesClaim,
                None,
            );
        }
        for owner in &conflict.decision_required_from {
            let owner_anchor = if let Some(person_id) = &owner.person_id {
                person_id.to_string()
            } else if let Some(person_id) = self.people_by_email.get(&owner.email) {
                person_id.to_string()
            } else {
                let synthetic_id =
                    format!("person_email_{}", sanitize_anchor_fragment(&owner.email));
                self.ensure_anchor(synthetic_id.clone(), AnchorKind::Person)?;
                self.attr(&synthetic_id, "email", owner.email.clone(), None);
                synthetic_id
            };
            self.tie(
                conflict_id.clone(),
                owner_anchor,
                TieKind::ConflictRequiresOwner,
                None,
            );
        }
        for label in &conflict.assertion_labels {
            self.attr(&conflict_id, "assertion_label", label.clone(), None);
        }
        self.conflicts.insert(conflict.id.clone(), conflict);
        Ok(())
    }

    fn get_conflict(&self, id: &ConflictId) -> Result<Option<Conflict>, Self::Error> {
        Ok(self.conflicts.get(id).cloned())
    }
}

fn assertion_anchor_id(claim_id: &str, assertion_id: &str) -> String {
    format!("{claim_id}::{assertion_id}")
}

fn sanitize_anchor_fragment(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' => ch,
            _ => '_',
        })
        .collect()
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::Float(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::List(values) => {
            let values: Vec<_> = values.iter().map(value_to_string).collect();
            format!("[{}]", values.join(","))
        }
        Value::Map(values) => {
            let values: Vec<_> = values
                .iter()
                .map(|(key, value)| format!("{key}:{}", value_to_string(value)))
                .collect();
            format!("{{{}}}", values.join(","))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hueraki_core::{
        ArtifactId, Assertion, AssertionId, AssertionOperator, ClaimId, ClaimKind, ClaimStatus,
        ConflictKind, Defeat, DefeatBasis, Hardness, Modality, PriorityRank, Profile, Resolution,
        Scope, SegmentId, SourceLocator, SourceOriginKind, Subject,
    };

    fn person(alias: &str, email: &str) -> Person {
        Person::new(PersonId::new(format!("person_{alias}")).unwrap(), email).unwrap()
    }

    fn artifact(alias: &str) -> SourceArtifact {
        SourceArtifact::new(
            ArtifactId::new(format!("artifact_{alias}")).unwrap(),
            SourceOriginKind::Markdown,
            format!("{alias}.md"),
            "sha256:test",
        )
        .unwrap()
    }

    fn segment(alias: &str) -> SourceSegment {
        SourceSegment::new(
            SegmentId::new(format!("segment_{alias}")).unwrap(),
            ArtifactId::new(format!("artifact_{alias}")).unwrap(),
            SourceLocator::Markdown {
                heading_path: Vec::new(),
                line_start: 1,
                line_end: 4,
            },
        )
        .unwrap()
    }

    fn claim(owner: &Person) -> Claim {
        let mut claim = Claim::new(
            ClaimId::new("claim_cta").unwrap(),
            "CTA color",
            PriorityRank::P1,
            OwnerRef::new(owner.email.clone())
                .unwrap()
                .with_person_id(owner.id.clone()),
        )
        .unwrap();
        claim.kind = ClaimKind::Requirement;
        claim.status = ClaimStatus::Accepted;
        claim.subject = Some(Subject::new("checkout.primary_cta").unwrap());
        claim.scope.insert("source", "product_note").expect("scope");
        claim.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_product_note").unwrap(),
            SegmentId::new("segment_product_note").unwrap(),
        ));
        let mut assertion = Assertion::new(
            AssertionId::new("assertion_color").unwrap(),
            Profile::DesignUi,
            "design_ui.color",
            AssertionOperator::Equals,
            Value::String("design_ui.Color.red_600".to_owned()),
        )
        .unwrap();
        assertion.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_product_note").unwrap(),
            SegmentId::new("segment_product_note").unwrap(),
        ));
        claim.add_assertion(assertion);
        claim
    }

    #[test]
    fn stores_claim_as_anchors_attributes_and_ties() {
        let mut store = HuemulStore::new();
        let owner = person("alice", "alice@example.com");
        store.upsert_person(owner.clone()).unwrap();
        store.append_artifact(artifact("product_note")).unwrap();
        store.append_segment(segment("product_note")).unwrap();
        store.append_claim(claim(&owner)).unwrap();

        assert_eq!(store.current_claims().len(), 1);
        assert!(store
            .anchors()
            .any(|anchor| anchor.kind == AnchorKind::Assertion));
        assert!(store
            .attributes()
            .iter()
            .any(|attr| attr.name == "owner_email" && attr.value == "alice@example.com"));
        assert!(store
            .ties()
            .iter()
            .any(|tie| tie.kind == TieKind::ContainsAssertion));
    }

    #[test]
    fn append_is_temporal_and_materializes_latest_claim() {
        let mut store = HuemulStore::new();
        let owner = person("alice", "alice@example.com");
        store.upsert_person(owner.clone()).unwrap();
        store.append_artifact(artifact("product_note")).unwrap();
        store.append_segment(segment("product_note")).unwrap();

        let mut first = claim(&owner);
        first.priority = PriorityRank::P3;
        store.append_claim(first).unwrap();
        let before = store.attributes().len();

        let mut second = claim(&owner);
        second.priority = PriorityRank::P0;
        store.append_claim(second).unwrap();

        assert!(store.attributes().len() > before);
        assert_eq!(store.current_claims()[0].priority, PriorityRank::P0);
    }

    #[test]
    fn segment_locator_persists_as_stable_companion_attributes() {
        // DEFER-STORE-W5-1: a Markdown locator with a multi-element heading_path
        // must persist as a `markdown` tag plus delimiter-free companion
        // attributes — never the `{:?}` Debug spelling.
        let mut store = HuemulStore::new();
        store.append_artifact(artifact("product_note")).unwrap();
        let seg = SourceSegment::new(
            SegmentId::new("segment_product_note").unwrap(),
            ArtifactId::new("artifact_product_note").unwrap(),
            SourceLocator::Markdown {
                heading_path: vec!["Checkout".to_owned(), "CTA = primary".to_owned()],
                line_start: 42,
                line_end: 49,
            },
        )
        .unwrap();
        store.append_segment(seg).unwrap();

        let attrs: Vec<(&str, &str)> = store
            .attributes()
            .iter()
            .filter(|a| a.anchor_id == "segment_product_note")
            .map(|a| (a.name.as_str(), a.value.as_str()))
            .collect();

        // Tag uses the frozen stable_name, not Debug.
        assert!(attrs.contains(&("locator", "markdown")));
        assert!(
            !attrs.iter().any(|(_, v)| v.contains("Markdown {")),
            "no Debug-spelled locator value may appear: {attrs:?}"
        );
        // Headings preserved one-per-element, in order, verbatim (the `=` and the
        // space survive — no delimiter packing).
        let headings: Vec<&str> = attrs
            .iter()
            .filter(|(n, _)| *n == "locator_heading")
            .map(|(_, v)| *v)
            .collect();
        assert_eq!(headings, vec!["Checkout", "CTA = primary"]);
        assert!(attrs.contains(&("locator_line_start", "42")));
        assert!(attrs.contains(&("locator_line_end", "49")));
    }

    #[test]
    fn rejects_claim_when_source_anchor_is_missing() {
        let mut store = HuemulStore::new();
        let owner = person("alice", "alice@example.com");
        store.upsert_person(owner.clone()).unwrap();
        let err = store.append_claim(claim(&owner)).unwrap_err();
        assert!(matches!(err, StoreError::MissingAnchor { .. }));
    }

    #[test]
    fn inbox_includes_claims_and_conflicts() {
        let mut store = HuemulStore::new();
        let owner = person("alice", "alice@example.com");
        store.upsert_person(owner.clone()).unwrap();
        store.append_artifact(artifact("product_note")).unwrap();
        store.append_segment(segment("product_note")).unwrap();
        store.append_claim(claim(&owner)).unwrap();
        let conflict = Conflict {
            id: ConflictId::new("conflict_cta_color").unwrap(),
            kind: ConflictKind::HardContradiction,
            claims: vec![ClaimId::new("claim_cta").unwrap()],
            assertion_labels: vec!["claim_cta::assertion_color".to_owned()],
            decision_required_from: vec![OwnerRef::new(owner.email.clone())
                .unwrap()
                .with_person_id(owner.id.clone())],
            explanation: "button color has incompatible values".to_owned(),
        };
        store.append_conflict(conflict).unwrap();

        let inbox = store.inbox("alice@example.com");
        assert_eq!(inbox.claims.len(), 1);
        assert_eq!(inbox.conflicts.len(), 1);
    }

    #[test]
    fn source_segment_requires_artifact_anchor() {
        let mut store = HuemulStore::new();
        let err = store.append_segment(segment("product_note")).unwrap_err();
        assert!(matches!(err, StoreError::MissingAnchor { .. }));
    }

    #[test]
    fn value_rendering_is_stable_for_maps() {
        let mut map = BTreeMap::new();
        map.insert("b".to_owned(), Value::Integer(2));
        map.insert("a".to_owned(), Value::Bool(true));
        assert_eq!(value_to_string(&Value::Map(map)), "{a:true,b:2}");
    }

    #[test]
    fn scope_import_is_preserved_as_attributes() {
        let mut scope = Scope::new();
        scope.insert("surface", "web").unwrap();
        assert_eq!(
            scope.iter().next().unwrap(),
            (&"surface".to_owned(), &"web".to_owned())
        );
    }

    #[test]
    fn modality_is_not_lost_in_imported_core_claim() {
        let mut store = HuemulStore::new();
        let owner = person("alice", "alice@example.com");
        store.upsert_person(owner.clone()).unwrap();
        store.append_artifact(artifact("product_note")).unwrap();
        store.append_segment(segment("product_note")).unwrap();
        let mut imported = claim(&owner);
        imported.modality = Modality::Should;
        store.append_claim(imported).unwrap();
        assert!(
            store
                .attributes()
                .iter()
                .any(|attr| attr.name == "modality" && attr.value == "should"),
            "modality must persist as stable_name 'should', not Debug 'Should'"
        );
    }

    // -----------------------------------------------------------------------
    // Claim status persistence + apply_resolution
    // -----------------------------------------------------------------------

    /// Build a distinct claim with the given id/title, sharing the same source
    /// span fixture as `claim`. Used to seed multi-claim conflicts.
    fn named_claim(id: &str, owner: &Person) -> Claim {
        let mut claim = Claim::new(
            ClaimId::new(id).unwrap(),
            id,
            PriorityRank::P1,
            OwnerRef::new(owner.email.clone())
                .unwrap()
                .with_person_id(owner.id.clone()),
        )
        .unwrap();
        claim.kind = ClaimKind::Requirement;
        claim.status = ClaimStatus::Accepted;
        claim.scope.insert("source", "product_note").expect("scope");
        claim.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_product_note").unwrap(),
            SegmentId::new("segment_product_note").unwrap(),
        ));
        let mut assertion = Assertion::new(
            AssertionId::new(format!("{id}_a")).unwrap(),
            Profile::DesignUi,
            "design_ui.color",
            AssertionOperator::Equals,
            Value::String("design_ui.Color.red_600".to_owned()),
        )
        .unwrap();
        assertion.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_product_note").unwrap(),
            SegmentId::new("segment_product_note").unwrap(),
        ));
        claim.add_assertion(assertion);
        claim
    }

    fn store_with_source() -> (HuemulStore, Person) {
        let mut store = HuemulStore::new();
        let owner = person("alice", "alice@example.com");
        store.upsert_person(owner.clone()).unwrap();
        store.append_artifact(artifact("product_note")).unwrap();
        store.append_segment(segment("product_note")).unwrap();
        (store, owner)
    }

    /// DEFER-TELEO-18 (store part): claim status persists via
    /// [`ClaimStatus::stable_name`], not the `Debug` spelling. The durable
    /// attribute fact must read "superseded" (lowercase), and the materialized
    /// claim must round-trip back to [`ClaimStatus::Superseded`].
    #[test]
    fn claim_status_persists_as_stable_name() {
        let (mut store, owner) = store_with_source();
        // append_claim writes the initial status fact; named_claim is Accepted.
        store
            .append_claim(named_claim("claim_winner", &owner))
            .unwrap();
        store
            .append_claim(named_claim("claim_loser", &owner))
            .unwrap();

        // The append-time status fact is the stable_name, not "Accepted".
        let initial = store
            .attributes()
            .iter()
            .rev()
            .find(|a| a.anchor_id == "claim_loser" && a.name == "status")
            .map(|a| a.value.clone());
        assert_eq!(initial, Some("accepted".to_owned()));
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.name == "status" && a.value == "Accepted"),
            "no Debug-spelled status fact may remain"
        );

        let conflict = Conflict {
            id: ConflictId::new("conflict_x").unwrap(),
            kind: ConflictKind::HardContradiction,
            claims: vec![
                ClaimId::new("claim_winner").unwrap(),
                ClaimId::new("claim_loser").unwrap(),
            ],
            assertion_labels: Vec::new(),
            decision_required_from: Vec::new(),
            explanation: "x".to_owned(),
        };
        store.append_conflict(conflict).unwrap();
        store.apply_resolution(
            &ConflictId::new("conflict_x").unwrap(),
            &Resolution::Resolved(Defeat {
                winner: ClaimId::new("claim_winner").unwrap(),
                losers: vec![ClaimId::new("claim_loser").unwrap()],
                loser_bases: vec![DefeatBasis::HarderClaim],
                basis: DefeatBasis::HarderClaim,
            }),
        );

        // The supersede status fact is the stable_name "superseded", lowercase.
        let latest = store
            .attributes()
            .iter()
            .rev()
            .find(|a| a.anchor_id == "claim_loser" && a.name == "status")
            .map(|a| a.value.clone());
        assert_eq!(latest, Some("superseded".to_owned()));
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.name == "status" && a.value == "Superseded"),
            "no Debug-spelled status fact may remain"
        );

        // Round-trip: the materialized claim is back to the enum variant.
        let statuses: BTreeMap<String, ClaimStatus> = store
            .current_claims()
            .into_iter()
            .map(|c| (c.id.to_string(), c.status))
            .collect();
        assert_eq!(statuses["claim_loser"], ClaimStatus::Superseded);
    }

    /// Wave-4 store audit: `Profile` and `AssertionOperator` are persisted via
    /// their frozen `stable_name()` wire contract (lowercase snake_case), NOT
    /// via `{:?}` (PascalCase Debug spelling). Any drift here would corrupt the
    /// persisted attribute record for downstream readers.
    #[test]
    fn assertion_profile_and_operator_persist_as_stable_name() {
        let (mut store, owner) = store_with_source();
        // named_claim uses Profile::DesignUi + AssertionOperator::Equals.
        store
            .append_claim(named_claim("claim_chk", &owner))
            .unwrap();

        // Positive: stable_name spellings are present.
        assert!(
            store
                .attributes()
                .iter()
                .any(|a| a.name == "profile" && a.value == "design_ui"),
            "profile must persist as stable_name 'design_ui', not Debug 'DesignUi'"
        );
        assert!(
            store
                .attributes()
                .iter()
                .any(|a| a.name == "operator" && a.value == "equals"),
            "operator must persist as stable_name 'equals', not Debug 'Equals'"
        );

        // Negative: Debug-spelled variants must not appear in any attribute fact.
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.name == "profile" && a.value == "DesignUi"),
            "no Debug-spelled 'DesignUi' profile fact may appear in the store"
        );
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.name == "operator" && a.value == "Equals"),
            "no Debug-spelled 'Equals' operator fact may appear in the store"
        );
    }

    /// Wave-5 store audit (step B): `ClaimKind` is persisted via its frozen
    /// `stable_name()` wire contract (lowercase snake_case), NOT via `{:?}`
    /// (PascalCase Debug spelling). Pins the wire spelling for the variant used
    /// by `named_claim` (`Requirement` → `"requirement"`).
    #[test]
    fn claim_kind_persists_as_stable_name() {
        let (mut store, owner) = store_with_source();
        // named_claim sets kind = ClaimKind::Requirement.
        store
            .append_claim(named_claim("claim_kind_chk", &owner))
            .unwrap();

        assert!(
            store
                .attributes()
                .iter()
                .any(|a| a.anchor_id == "claim_kind_chk"
                    && a.name == "kind"
                    && a.value == "requirement"),
            "kind must persist as stable_name 'requirement', not Debug 'Requirement'"
        );
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.name == "kind" && a.value == "Requirement"),
            "no Debug-spelled 'Requirement' kind fact may appear in the store"
        );
    }

    /// Wave-5 store audit (step B): `Modality` and `Hardness` are persisted via
    /// their frozen `stable_name()` wire contracts. Tests a non-default variant
    /// for each (`MustNot` → `"must_not"`, `Soft` → `"soft"`) so that any
    /// accidental passthrough of the Debug spelling is caught.
    #[test]
    fn claim_modality_and_hardness_persist_as_stable_name() {
        let (mut store, owner) = store_with_source();
        let mut c = named_claim("claim_mh_chk", &owner);
        c.modality = Modality::MustNot;
        c.hardness = Hardness::Soft;
        store.append_claim(c).unwrap();

        assert!(
            store
                .attributes()
                .iter()
                .any(|a| a.anchor_id == "claim_mh_chk"
                    && a.name == "modality"
                    && a.value == "must_not"),
            "modality must persist as stable_name 'must_not', not Debug 'MustNot'"
        );
        assert!(
            store
                .attributes()
                .iter()
                .any(|a| a.anchor_id == "claim_mh_chk"
                    && a.name == "hardness"
                    && a.value == "soft"),
            "hardness must persist as stable_name 'soft', not Debug 'Soft'"
        );
        // Negative: no Debug-spelled variants may appear.
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.name == "modality" && a.value == "MustNot"),
            "no Debug-spelled 'MustNot' modality fact may appear in the store"
        );
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.name == "hardness" && a.value == "Soft"),
            "no Debug-spelled 'Soft' hardness fact may appear in the store"
        );
    }

    /// Wave-5 store audit (step B): `SourceOriginKind` is persisted via
    /// `stable_name()` for named variants. For `Other(String)`, the tag
    /// `"other"` is written to `origin_kind` AND the inner string is written to
    /// a companion `origin_kind_other` attribute — preserving full fidelity
    /// without requiring round-trip read-back.
    #[test]
    fn artifact_origin_kind_persists_as_stable_name() {
        let mut store = HuemulStore::new();

        // Named variant: tag only, no companion attribute.
        let md = SourceArtifact::new(
            ArtifactId::new("artifact_ok_md").unwrap(),
            SourceOriginKind::Markdown,
            "doc.md",
            "sha256:md",
        )
        .unwrap();
        store.append_artifact(md).unwrap();

        assert!(
            store
                .attributes()
                .iter()
                .any(|a| a.anchor_id == "artifact_ok_md"
                    && a.name == "origin_kind"
                    && a.value == "markdown"),
            "Markdown origin_kind must persist as stable_name 'markdown'"
        );
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.anchor_id == "artifact_ok_md" && a.name == "origin_kind_other"),
            "named variant must not emit origin_kind_other companion"
        );
        assert!(
            !store
                .attributes()
                .iter()
                .any(|a| a.anchor_id == "artifact_ok_md"
                    && a.name == "origin_kind"
                    && a.value == "Markdown"),
            "no Debug-spelled 'Markdown' origin_kind fact may appear"
        );

        // Other variant: tag "other" + companion with the payload string.
        let other = SourceArtifact::new(
            ArtifactId::new("artifact_ok_other").unwrap(),
            SourceOriginKind::Other("custom_wiki".to_owned()),
            "wiki.html",
            "sha256:wiki",
        )
        .unwrap();
        store.append_artifact(other).unwrap();

        assert!(
            store
                .attributes()
                .iter()
                .any(|a| a.anchor_id == "artifact_ok_other"
                    && a.name == "origin_kind"
                    && a.value == "other"),
            "Other origin_kind tag must persist as 'other'"
        );
        assert!(
            store
                .attributes()
                .iter()
                .any(|a| a.anchor_id == "artifact_ok_other"
                    && a.name == "origin_kind_other"
                    && a.value == "custom_wiki"),
            "Other payload must persist in origin_kind_other companion attribute"
        );
    }

    #[test]
    fn apply_resolution_supersedes_all_losers() {
        let (mut store, owner) = store_with_source();
        store
            .append_claim(named_claim("claim_winner", &owner))
            .unwrap();
        store
            .append_claim(named_claim("claim_loser_a", &owner))
            .unwrap();
        store
            .append_claim(named_claim("claim_loser_b", &owner))
            .unwrap();

        let conflict = Conflict {
            id: ConflictId::new("conflict_tri").unwrap(),
            kind: ConflictKind::HardContradiction,
            claims: vec![
                ClaimId::new("claim_winner").unwrap(),
                ClaimId::new("claim_loser_a").unwrap(),
                ClaimId::new("claim_loser_b").unwrap(),
            ],
            assertion_labels: Vec::new(),
            decision_required_from: Vec::new(),
            explanation: "three-way".to_owned(),
        };
        store.append_conflict(conflict).unwrap();

        let defeat = Defeat {
            winner: ClaimId::new("claim_winner").unwrap(),
            losers: vec![
                ClaimId::new("claim_loser_a").unwrap(),
                ClaimId::new("claim_loser_b").unwrap(),
            ],
            // TELEO-19: distinct losers eliminated on distinct grounds — loser_a
            // fell at the harder-claim tier, loser_b at the regulatory tier.
            loser_bases: vec![DefeatBasis::HarderClaim, DefeatBasis::Regulatory],
            basis: DefeatBasis::HarderClaim,
        };
        let outcome = store.apply_resolution(
            &ConflictId::new("conflict_tri").unwrap(),
            &Resolution::Resolved(defeat),
        );
        assert_eq!(outcome.superseded, 2);
        assert_eq!(outcome.defeat_ties, 2);
        assert_eq!(outcome.skipped_losers, 0);

        // Materialized current_claims reflects both losers Superseded, winner not.
        let statuses: BTreeMap<String, ClaimStatus> = store
            .current_claims()
            .into_iter()
            .map(|c| (c.id.to_string(), c.status))
            .collect();
        assert_eq!(statuses["claim_loser_a"], ClaimStatus::Superseded);
        assert_eq!(statuses["claim_loser_b"], ClaimStatus::Superseded);
        assert_eq!(statuses["claim_winner"], ClaimStatus::Accepted);

        // Two winner -> loser defeat ties with the basis attribute recorded.
        let defeat_ties = store
            .ties()
            .iter()
            .filter(|t| t.kind == TieKind::Defeats && t.from_anchor == "claim_winner")
            .count();
        assert_eq!(defeat_ties, 2);
        // TELEO-19: each loser records ITS OWN elimination basis, so the two
        // defeat_basis attributes are distinct (harder_claim + regulatory), not
        // two copies of the winner's single basis.
        let harder_attrs = store
            .attributes()
            .iter()
            .filter(|a| {
                a.name == "defeat_basis"
                    && a.value == "harder_claim"
                    && a.anchor_id == "claim_loser_a"
            })
            .count();
        let regulatory_attrs = store
            .attributes()
            .iter()
            .filter(|a| {
                a.name == "defeat_basis"
                    && a.value == "regulatory"
                    && a.anchor_id == "claim_loser_b"
            })
            .count();
        assert_eq!(harder_attrs, 1);
        assert_eq!(regulatory_attrs, 1);
        // History preserved: each loser has both Accepted and Superseded status facts.
        let loser_a_status_facts = store
            .attributes()
            .iter()
            .filter(|a| a.anchor_id == "claim_loser_a" && a.name == "status")
            .count();
        assert!(loser_a_status_facts >= 2);
    }

    #[test]
    fn apply_resolution_escalate_leaves_statuses_unchanged() {
        let (mut store, owner) = store_with_source();
        store
            .append_claim(named_claim("claim_one", &owner))
            .unwrap();
        store
            .append_claim(named_claim("claim_two", &owner))
            .unwrap();
        let conflict = Conflict {
            id: ConflictId::new("conflict_open").unwrap(),
            kind: ConflictKind::Ambiguity,
            claims: vec![
                ClaimId::new("claim_one").unwrap(),
                ClaimId::new("claim_two").unwrap(),
            ],
            assertion_labels: Vec::new(),
            decision_required_from: Vec::new(),
            explanation: "needs a human".to_owned(),
        };
        store.append_conflict(conflict).unwrap();

        let outcome = store.apply_resolution(
            &ConflictId::new("conflict_open").unwrap(),
            &Resolution::Escalate(vec![OwnerRef::new(owner.email.clone())
                .unwrap()
                .with_person_id(owner.id.clone())]),
        );
        assert_eq!(outcome.escalated_owners, 1);
        assert_eq!(outcome.superseded, 0);

        // No claim status changed.
        for claim in store.current_claims() {
            assert_eq!(claim.status, ClaimStatus::Accepted);
        }
        // Owner recorded against the conflict anchor.
        assert!(store
            .attributes()
            .iter()
            .any(|a| a.anchor_id == "conflict_open"
                && a.name == "decision_required"
                && a.value == owner.email));
    }

    #[test]
    fn apply_resolution_skips_missing_loser_anchor_without_panic() {
        let (mut store, owner) = store_with_source();
        store
            .append_claim(named_claim("claim_winner", &owner))
            .unwrap();
        store
            .append_claim(named_claim("claim_present", &owner))
            .unwrap();
        let conflict = Conflict {
            id: ConflictId::new("conflict_partial").unwrap(),
            kind: ConflictKind::HardContradiction,
            claims: vec![
                ClaimId::new("claim_winner").unwrap(),
                ClaimId::new("claim_present").unwrap(),
            ],
            assertion_labels: Vec::new(),
            decision_required_from: Vec::new(),
            explanation: "partial".to_owned(),
        };
        store.append_conflict(conflict).unwrap();

        let defeat = Defeat {
            winner: ClaimId::new("claim_winner").unwrap(),
            // claim_ghost has no anchor — must be skipped, not panic.
            losers: vec![
                ClaimId::new("claim_present").unwrap(),
                ClaimId::new("claim_ghost").unwrap(),
            ],
            loser_bases: vec![DefeatBasis::Regulatory, DefeatBasis::Regulatory],
            basis: DefeatBasis::Regulatory,
        };
        let outcome = store.apply_resolution(
            &ConflictId::new("conflict_partial").unwrap(),
            &Resolution::Resolved(defeat),
        );
        assert_eq!(outcome.superseded, 1);
        assert_eq!(outcome.skipped_losers, 1);
    }

    // -----------------------------------------------------------------------
    // Issue #257 (self-reversal step 7, batch 6): evidence for the store
    // claims. Each test pins the behaviour the code has today.
    // -----------------------------------------------------------------------

    fn owner_ref(owner: &Person) -> OwnerRef {
        OwnerRef::new(owner.email.clone())
            .unwrap()
            .with_person_id(owner.id.clone())
    }

    fn conflict_of(id: &str, claims: &[&str], owners: Vec<OwnerRef>) -> Conflict {
        Conflict {
            id: ConflictId::new(id).unwrap(),
            kind: ConflictKind::HardContradiction,
            claims: claims.iter().map(|c| ClaimId::new(*c).unwrap()).collect(),
            assertion_labels: Vec::new(),
            decision_required_from: owners,
            explanation: format!("{id} explanation"),
        }
    }

    fn tie_triples(ties: &[TieRecord]) -> Vec<(String, String, TieKind)> {
        ties.iter()
            .map(|t| (t.from_anchor.clone(), t.to_anchor.clone(), t.kind))
            .collect()
    }

    #[test]
    fn each_append_creates_one_typed_anchor_with_attribute_and_tie_facts() {
        let (mut store, owner) = store_with_source();
        store.append_claim(claim(&owner)).unwrap();
        store
            .append_conflict(conflict_of(
                "conflict_one",
                &["claim_cta"],
                vec![owner_ref(&owner)],
            ))
            .unwrap();

        let kinds: BTreeMap<String, AnchorKind> =
            store.anchors().map(|a| (a.id.clone(), a.kind)).collect();
        let expected: BTreeMap<String, AnchorKind> = [
            ("artifact_product_note", AnchorKind::SourceArtifact),
            ("claim_cta", AnchorKind::Claim),
            ("claim_cta::assertion_color", AnchorKind::Assertion),
            ("conflict_one", AnchorKind::Conflict),
            ("person_alice", AnchorKind::Person),
            ("segment_product_note", AnchorKind::SourceSegment),
        ]
        .into_iter()
        .map(|(id, kind)| (id.to_owned(), kind))
        .collect();
        assert_eq!(kinds, expected);
        // Every anchor carries attribute facts.
        for id in kinds.keys() {
            assert!(
                store.attributes().iter().any(|a| &a.anchor_id == id),
                "no attribute fact for {id}"
            );
        }
        // The ties, in append order.
        let s = |v: &str| v.to_owned();
        assert_eq!(
            tie_triples(store.ties()),
            vec![
                (
                    s("segment_product_note"),
                    s("artifact_product_note"),
                    TieKind::SegmentOfArtifact
                ),
                (
                    s("claim_cta"),
                    s("artifact_product_note"),
                    TieKind::ClaimSourceArtifact
                ),
                (
                    s("claim_cta"),
                    s("segment_product_note"),
                    TieKind::ClaimSourceSegment
                ),
                (s("claim_cta"), s("person_alice"), TieKind::Owns),
                (
                    s("claim_cta::assertion_color"),
                    s("artifact_product_note"),
                    TieKind::AssertionSourceArtifact
                ),
                (
                    s("claim_cta::assertion_color"),
                    s("segment_product_note"),
                    TieKind::AssertionSourceSegment
                ),
                (
                    s("claim_cta"),
                    s("claim_cta::assertion_color"),
                    TieKind::ContainsAssertion
                ),
                (
                    s("conflict_one"),
                    s("claim_cta"),
                    TieKind::ConflictInvolvesClaim
                ),
                (
                    s("conflict_one"),
                    s("person_alice"),
                    TieKind::ConflictRequiresOwner
                ),
            ]
        );
        // Enums are stored by stable_name.
        let value_of = |anchor: &str, name: &str| {
            store
                .attributes()
                .iter()
                .rev()
                .find(|a| a.anchor_id == anchor && a.name == name)
                .map(|a| a.value.clone())
        };
        assert_eq!(
            value_of("claim_cta", "kind").as_deref(),
            Some("requirement")
        );
        assert_eq!(value_of("claim_cta", "status").as_deref(), Some("accepted"));
        assert_eq!(value_of("claim_cta", "modality").as_deref(), Some("must"));
        assert_eq!(value_of("claim_cta", "hardness").as_deref(), Some("hard"));
        assert_eq!(value_of("claim_cta", "priority").as_deref(), Some("1"));
        assert_eq!(
            value_of("claim_cta", "priority_label").as_deref(),
            Some("P1")
        );
        assert_eq!(
            value_of("artifact_product_note", "origin_kind").as_deref(),
            Some("markdown")
        );
        assert_eq!(
            value_of("segment_product_note", "locator").as_deref(),
            Some("markdown")
        );
        assert_eq!(
            value_of("conflict_one", "kind").as_deref(),
            Some("hard_contradiction")
        );
        assert_eq!(
            value_of("claim_cta::assertion_color", "profile").as_deref(),
            Some("design_ui")
        );
    }

    #[test]
    fn repeat_append_reuses_the_anchor_adds_facts_and_replaces_the_view() {
        let (mut store, owner) = store_with_source();
        store.append_claim(claim(&owner)).unwrap();
        store
            .append_conflict(conflict_of("conflict_one", &["claim_cta"], Vec::new()))
            .unwrap();
        let anchors_before: Vec<Anchor> = store.anchors().cloned().collect();
        let attributes_before = store.attributes().len();
        let ties_before = store.ties().len();

        store.upsert_person(owner.clone()).unwrap();
        store.append_artifact(artifact("product_note")).unwrap();
        store.append_segment(segment("product_note")).unwrap();
        let mut again = claim(&owner);
        again.title = "CTA colour, second wording".to_owned();
        store.append_claim(again).unwrap();
        let mut conflict = conflict_of("conflict_one", &["claim_cta"], Vec::new());
        conflict.explanation = "second explanation".to_owned();
        store.append_conflict(conflict).unwrap();

        // Same anchors, same created_at: anchors are never updated in place.
        let anchors_after: Vec<Anchor> = store.anchors().cloned().collect();
        assert_eq!(anchors_after, anchors_before);
        // New facts were appended, old ones kept.
        assert!(store.attributes().len() > attributes_before);
        assert!(store.ties().len() > ties_before);
        assert_eq!(
            store
                .attributes()
                .iter()
                .filter(|a| a.anchor_id == "claim_cta" && a.name == "title")
                .count(),
            2
        );
        // The materialized views hold the latest value only.
        let claims = store.current_claims();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].title, "CTA colour, second wording");
        let conflicts = store.open_conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].explanation, "second explanation");
    }

    #[test]
    fn created_at_and_valid_from_come_from_one_increasing_clock() {
        let (mut store, owner) = store_with_source();
        store.append_claim(claim(&owner)).unwrap();
        store
            .append_conflict(conflict_of(
                "conflict_one",
                &["claim_cta"],
                vec![owner_ref(&owner)],
            ))
            .unwrap();
        store.append_claim(claim(&owner)).unwrap();

        // Facts are appended in clock order, and valid_from == asserted_at.
        for pair in store.attributes().windows(2) {
            assert!(pair[0].valid_from < pair[1].valid_from);
        }
        for pair in store.ties().windows(2) {
            assert!(pair[0].valid_from < pair[1].valid_from);
        }
        assert!(store
            .attributes()
            .iter()
            .all(|a| a.valid_from == a.asserted_at));
        assert!(store.ties().iter().all(|t| t.valid_from == t.asserted_at));

        // One clock: every anchor creation, attribute and tie takes the next
        // tick, so together they are exactly 1..=n with no repeat.
        let mut ticks: Vec<u64> = store.anchors().map(|a| a.created_at).collect();
        ticks.extend(store.attributes().iter().map(|a| a.valid_from));
        ticks.extend(store.ties().iter().map(|t| t.valid_from));
        ticks.sort_unstable();
        let n = ticks.len() as u64;
        assert_eq!(ticks, (1..=n).collect::<Vec<u64>>());
    }

    #[test]
    fn each_refusal_names_its_store_error() {
        // MissingAnchor: absent artifact (segment), absent segment (claim span),
        // absent claim (conflict), absent supersedes target.
        let mut store = HuemulStore::new();
        assert_eq!(
            store.append_segment(segment("product_note")).unwrap_err(),
            StoreError::MissingAnchor {
                anchor_id: "artifact_product_note".to_owned(),
                expected: AnchorKind::SourceArtifact,
            }
        );
        store.append_artifact(artifact("product_note")).unwrap();
        let owner = person("alice", "alice@example.com");
        store.upsert_person(owner.clone()).unwrap();
        assert_eq!(
            store.append_claim(claim(&owner)).unwrap_err(),
            StoreError::MissingAnchor {
                anchor_id: "segment_product_note".to_owned(),
                expected: AnchorKind::SourceSegment,
            }
        );
        // A refused claim is not materialized.
        assert!(store.current_claims().is_empty());
        assert_eq!(
            store
                .get_claim(&ClaimId::new("claim_cta").unwrap())
                .unwrap(),
            None
        );
        store.append_segment(segment("product_note")).unwrap();
        assert_eq!(
            store
                .append_conflict(conflict_of("conflict_x", &["claim_absent"], Vec::new()))
                .unwrap_err(),
            StoreError::MissingAnchor {
                anchor_id: "claim_absent".to_owned(),
                expected: AnchorKind::Claim,
            }
        );
        let mut superseding = named_claim("claim_new", &owner);
        superseding
            .supersedes
            .push(ClaimId::new("claim_old").unwrap());
        assert_eq!(
            store.append_claim(superseding).unwrap_err(),
            StoreError::MissingAnchor {
                anchor_id: "claim_old".to_owned(),
                expected: AnchorKind::Claim,
            }
        );

        // AnchorKindMismatch: an id that already names an anchor of another kind.
        let clash = Person::new(
            PersonId::new("artifact_product_note").unwrap(),
            "x@example.com",
        )
        .unwrap();
        let err = store.upsert_person(clash).unwrap_err();
        assert_eq!(
            err,
            StoreError::AnchorKindMismatch {
                anchor_id: "artifact_product_note".to_owned(),
                expected: AnchorKind::Person,
                actual: AnchorKind::SourceArtifact,
            }
        );
        assert_eq!(
            err.to_string(),
            "anchor \"artifact_product_note\" has kind source_artifact, expected person"
        );
        let mut pointing_at_artifact = named_claim("claim_points", &owner);
        pointing_at_artifact
            .supersedes
            .push(ClaimId::new("artifact_product_note").unwrap());
        assert!(matches!(
            store.append_claim(pointing_at_artifact).unwrap_err(),
            StoreError::AnchorKindMismatch {
                expected: AnchorKind::Claim,
                actual: AnchorKind::SourceArtifact,
                ..
            }
        ));

        // Validation: an invalid claim is refused before any fact is written.
        let facts_before = (
            store.anchors().count(),
            store.attributes().len(),
            store.ties().len(),
        );
        let mut invalid = named_claim("claim_invalid", &owner);
        invalid.source_spans.clear();
        invalid.assertions[0].source_spans.clear();
        let err = store.append_claim(invalid).unwrap_err();
        assert!(matches!(err, StoreError::Validation(_)), "{err:?}");
        assert_eq!(
            (
                store.anchors().count(),
                store.attributes().len(),
                store.ties().len()
            ),
            facts_before
        );
    }

    // ---- views ----

    #[test]
    fn current_claims_returns_every_status_sorted_by_priority_then_id() {
        let (mut store, owner) = store_with_source();
        let mut b = named_claim("claim_b", &owner);
        b.priority = PriorityRank::P2;
        b.status = ClaimStatus::Rejected;
        let mut z = named_claim("claim_z", &owner);
        z.priority = PriorityRank::P0;
        z.status = ClaimStatus::Waived;
        let mut a = named_claim("claim_a", &owner);
        a.priority = PriorityRank::P2;
        a.status = ClaimStatus::Superseded;
        let mut m = named_claim("claim_m", &owner);
        m.priority = PriorityRank::P1;
        m.status = ClaimStatus::Proposed;
        for c in [b, z, a, m] {
            store.append_claim(c).unwrap();
        }
        let got: Vec<(String, ClaimStatus)> = store
            .current_claims()
            .into_iter()
            .map(|c| (c.id.to_string(), c.status))
            .collect();
        assert_eq!(
            got,
            vec![
                ("claim_z".to_owned(), ClaimStatus::Waived),
                ("claim_m".to_owned(), ClaimStatus::Proposed),
                ("claim_a".to_owned(), ClaimStatus::Superseded),
                ("claim_b".to_owned(), ClaimStatus::Rejected),
            ]
        );
    }

    #[test]
    fn views_after_a_resolution_keep_every_claim_and_every_conflict() {
        let (mut store, owner) = store_with_source();
        store
            .append_claim(named_claim("claim_winner", &owner))
            .unwrap();
        store
            .append_claim(named_claim("claim_loser", &owner))
            .unwrap();
        store
            .append_conflict(conflict_of(
                "conflict_b",
                &["claim_winner", "claim_loser"],
                Vec::new(),
            ))
            .unwrap();
        store
            .append_conflict(conflict_of("conflict_a", &["claim_winner"], Vec::new()))
            .unwrap();
        store.apply_resolution(
            &ConflictId::new("conflict_b").unwrap(),
            &Resolution::Resolved(Defeat {
                winner: ClaimId::new("claim_winner").unwrap(),
                losers: vec![ClaimId::new("claim_loser").unwrap()],
                loser_bases: vec![DefeatBasis::HarderClaim],
                basis: DefeatBasis::HarderClaim,
            }),
        );

        // open_conflicts: every appended conflict, by id, the resolved one too.
        let conflicts: Vec<String> = store
            .open_conflicts()
            .into_iter()
            .map(|c| c.id.to_string())
            .collect();
        assert_eq!(conflicts, vec!["conflict_a", "conflict_b"]);
        // current_claims: the superseded loser stays in the view.
        let claims: Vec<(String, ClaimStatus)> = store
            .current_claims()
            .into_iter()
            .map(|c| (c.id.to_string(), c.status))
            .collect();
        assert_eq!(
            claims,
            vec![
                ("claim_loser".to_owned(), ClaimStatus::Superseded),
                ("claim_winner".to_owned(), ClaimStatus::Accepted),
            ]
        );
        // The materialized conflict itself is not changed by the resolution.
        assert_eq!(
            store
                .get_conflict(&ConflictId::new("conflict_b").unwrap())
                .unwrap()
                .unwrap()
                .claims
                .len(),
            2
        );
    }

    #[test]
    fn inbox_holds_the_owners_claims_and_the_conflicts_needing_them() {
        let (mut store, alice) = store_with_source();
        let bob = person("bob", "bob@example.com");
        store.upsert_person(bob.clone()).unwrap();
        let mut late = named_claim("claim_late", &alice);
        late.priority = PriorityRank::P3;
        let mut urgent = named_claim("claim_urgent", &alice);
        urgent.priority = PriorityRank::P0;
        let mut early = named_claim("claim_early", &alice);
        early.priority = PriorityRank::P3;
        for c in [late, urgent, early, named_claim("claim_bobs", &bob)] {
            store.append_claim(c).unwrap();
        }
        store
            .append_conflict(conflict_of(
                "conflict_z",
                &["claim_late"],
                vec![owner_ref(&alice)],
            ))
            .unwrap();
        store
            .append_conflict(conflict_of(
                "conflict_bob_only",
                &["claim_bobs"],
                vec![owner_ref(&bob)],
            ))
            .unwrap();
        store
            .append_conflict(conflict_of(
                "conflict_a",
                &["claim_urgent", "claim_bobs"],
                vec![owner_ref(&bob), owner_ref(&alice)],
            ))
            .unwrap();

        let inbox = store.inbox("alice@example.com");
        assert_eq!(inbox.owner_email, "alice@example.com");
        let claims: Vec<String> = inbox.claims.iter().map(|c| c.id.to_string()).collect();
        assert_eq!(claims, vec!["claim_urgent", "claim_early", "claim_late"]);
        let conflicts: Vec<String> = inbox.conflicts.iter().map(|c| c.id.to_string()).collect();
        assert_eq!(conflicts, vec!["conflict_a", "conflict_z"]);

        let nobody = store.inbox("nobody@example.com");
        assert!(nobody.claims.is_empty() && nobody.conflicts.is_empty());
    }

    #[test]
    fn lineage_for_anchor_returns_every_touching_tie_in_append_order() {
        let (mut store, owner) = store_with_source();
        store.append_claim(claim(&owner)).unwrap();
        store
            .append_conflict(conflict_of(
                "conflict_one",
                &["claim_cta"],
                vec![owner_ref(&owner)],
            ))
            .unwrap();

        let lineage = store.lineage_for_anchor("claim_cta");
        let expected: Vec<TieRecord> = store
            .ties()
            .iter()
            .filter(|t| t.from_anchor == "claim_cta" || t.to_anchor == "claim_cta")
            .cloned()
            .collect();
        assert_eq!(lineage, expected);
        let kinds: Vec<TieKind> = lineage.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TieKind::ClaimSourceArtifact,
                TieKind::ClaimSourceSegment,
                TieKind::Owns,
                TieKind::ContainsAssertion,
                TieKind::ConflictInvolvesClaim,
            ]
        );
        // As the `to` side only: the owner anchor.
        let owner_ties: Vec<TieKind> = store
            .lineage_for_anchor("person_alice")
            .iter()
            .map(|t| t.kind)
            .collect();
        assert_eq!(
            owner_ties,
            vec![TieKind::Owns, TieKind::ConflictRequiresOwner]
        );
        assert!(store.lineage_for_anchor("no_such_anchor").is_empty());
    }

    #[test]
    fn anchor_and_tie_kind_display_names_are_snake_case() {
        let anchors: Vec<String> = [
            AnchorKind::Person,
            AnchorKind::SourceArtifact,
            AnchorKind::SourceSegment,
            AnchorKind::Claim,
            AnchorKind::Assertion,
            AnchorKind::Conflict,
            AnchorKind::Waiver,
            AnchorKind::Oracle,
            AnchorKind::DriftEvent,
        ]
        .iter()
        .map(|k| k.to_string())
        .collect();
        assert_eq!(
            anchors,
            vec![
                "person",
                "source_artifact",
                "source_segment",
                "claim",
                "assertion",
                "conflict",
                "waiver",
                "oracle",
                "drift_event",
            ]
        );
        let ties: Vec<String> = [
            TieKind::Owns,
            TieKind::ContainsAssertion,
            TieKind::ClaimSourceArtifact,
            TieKind::ClaimSourceSegment,
            TieKind::AssertionSourceArtifact,
            TieKind::AssertionSourceSegment,
            TieKind::SegmentOfArtifact,
            TieKind::Supersedes,
            TieKind::ConflictInvolvesClaim,
            TieKind::ConflictRequiresOwner,
            TieKind::DerivesFrom,
            TieKind::Defeats,
            TieKind::ConflictResolvedBy,
        ]
        .iter()
        .map(|k| k.to_string())
        .collect();
        assert_eq!(
            ties,
            vec![
                "owns",
                "contains_assertion",
                "claim_source_artifact",
                "claim_source_segment",
                "assertion_source_artifact",
                "assertion_source_segment",
                "segment_of_artifact",
                "supersedes",
                "conflict_involves_claim",
                "conflict_requires_owner",
                "derives_from",
                "defeats",
                "conflict_resolved_by",
            ]
        );
    }

    #[test]
    fn apply_resolution_records_one_resolved_by_tie_and_falls_back_to_basis() {
        let (mut store, owner) = store_with_source();
        for id in ["claim_winner", "claim_l1", "claim_l2"] {
            store.append_claim(named_claim(id, &owner)).unwrap();
        }
        store
            .append_conflict(conflict_of(
                "conflict_r",
                &["claim_winner", "claim_l1", "claim_l2"],
                Vec::new(),
            ))
            .unwrap();
        // loser_bases is shorter than losers: the second loser gets `basis`.
        let outcome = store.apply_resolution(
            &ConflictId::new("conflict_r").unwrap(),
            &Resolution::Resolved(Defeat {
                winner: ClaimId::new("claim_winner").unwrap(),
                losers: vec![
                    ClaimId::new("claim_l1").unwrap(),
                    ClaimId::new("claim_l2").unwrap(),
                    ClaimId::new("claim_ghost").unwrap(),
                ],
                loser_bases: vec![DefeatBasis::Regulatory],
                basis: DefeatBasis::HarderClaim,
            }),
        );
        assert_eq!(
            outcome,
            ResolutionOutcome {
                superseded: 2,
                defeat_ties: 2,
                skipped_losers: 1,
                escalated_owners: 0,
            }
        );
        let basis_of = |id: &str| {
            store
                .attributes()
                .iter()
                .filter(|a| a.anchor_id == id && a.name == "defeat_basis")
                .map(|a| (a.value.clone(), a.source_anchor.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            basis_of("claim_l1"),
            vec![("regulatory".to_owned(), Some("conflict_r".to_owned()))]
        );
        assert_eq!(
            basis_of("claim_l2"),
            vec![("harder_claim".to_owned(), Some("conflict_r".to_owned()))]
        );
        let resolved_by: Vec<(String, String, TieKind)> = tie_triples(store.ties())
            .into_iter()
            .filter(|t| t.2 == TieKind::ConflictResolvedBy)
            .collect();
        assert_eq!(
            resolved_by,
            vec![(
                "conflict_r".to_owned(),
                "claim_winner".to_owned(),
                TieKind::ConflictResolvedBy
            )]
        );
    }

    #[test]
    fn apply_resolution_without_a_winner_anchor_supersedes_but_records_no_defeat() {
        let (mut store, owner) = store_with_source();
        store
            .append_claim(named_claim("claim_loser", &owner))
            .unwrap();
        let ties_before = store.ties().len();
        let outcome = store.apply_resolution(
            &ConflictId::new("conflict_none").unwrap(),
            &Resolution::Resolved(Defeat {
                winner: ClaimId::new("claim_absent_winner").unwrap(),
                losers: vec![ClaimId::new("claim_loser").unwrap()],
                loser_bases: vec![DefeatBasis::HarderClaim],
                basis: DefeatBasis::HarderClaim,
            }),
        );
        assert_eq!(outcome.superseded, 1);
        assert_eq!(outcome.defeat_ties, 0);
        assert_eq!(store.ties().len(), ties_before);
        assert!(!store.attributes().iter().any(|a| a.name == "defeat_basis"));
        assert_eq!(store.current_claims()[0].status, ClaimStatus::Superseded);
    }

    #[test]
    fn apply_resolution_escalate_adds_one_attribute_and_one_tie_per_owner() {
        let (mut store, alice) = store_with_source();
        store
            .append_claim(named_claim("claim_one", &alice))
            .unwrap();
        store
            .append_conflict(conflict_of("conflict_open", &["claim_one"], Vec::new()))
            .unwrap();
        let ties_before = store.ties().len();
        let outcome = store.apply_resolution(
            &ConflictId::new("conflict_open").unwrap(),
            &Resolution::Escalate(vec![
                owner_ref(&alice),
                OwnerRef::new("carol@example.com").unwrap(),
            ]),
        );
        assert_eq!(
            outcome,
            ResolutionOutcome {
                escalated_owners: 2,
                ..ResolutionOutcome::default()
            }
        );
        let required: Vec<&str> = store
            .attributes()
            .iter()
            .filter(|a| a.anchor_id == "conflict_open" && a.name == "decision_required")
            .map(|a| a.value.as_str())
            .collect();
        assert_eq!(required, vec!["alice@example.com", "carol@example.com"]);
        assert_eq!(
            tie_triples(&store.ties()[ties_before..]),
            vec![
                (
                    "conflict_open".to_owned(),
                    "person_alice".to_owned(),
                    TieKind::ConflictRequiresOwner
                ),
                (
                    "conflict_open".to_owned(),
                    "person_email_carol_example_com".to_owned(),
                    TieKind::ConflictRequiresOwner
                ),
            ]
        );
        assert_eq!(store.current_claims()[0].status, ClaimStatus::Accepted);
    }
}
