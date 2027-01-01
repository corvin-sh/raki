//! Shared requirement model for HueRaki.
//!
//! This crate is intentionally domain-heavy. Parser, storage, solver, lineage,
//! oracle and CLI crates all depend on these invariants:
//!
//! - priority is numeric `0..3`, rendered as `P0..P3`;
//! - an actionable owner resolves to a contactable email;
//! - accepted hard claims carry source provenance;
//! - claims are composed of assertion-level facts, so one claim can partially
//!   conflict while another assertion remains valid;
//! - unknown/unformalized semantics remain explicit.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

// ---------------------------------------------------------------------------
// Stable identifiers
// ---------------------------------------------------------------------------

macro_rules! id_type {
    ($name:ident, $label:literal) => {
        #[doc = concat!("Stable ", $label, " identifier.")]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            #[doc = concat!("Create a ", $label, " identifier.")]
            pub fn new(value: impl Into<String>) -> Result<Self, ValidationError> {
                let value = value.into();
                validate_identifier_value(&value, $label)?;
                Ok(Self(value))
            }

            /// Borrow as a string slice.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

id_type!(ArtifactId, "artifact");
id_type!(SegmentId, "segment");
id_type!(PersonId, "person");
id_type!(ClaimId, "claim");
id_type!(AssertionId, "assertion");
id_type!(OntologyTermId, "ontology term");
id_type!(ConflictId, "conflict");
id_type!(WaiverId, "waiver");
id_type!(OracleId, "oracle");
id_type!(SolverRunId, "solver run");
id_type!(DriftEventId, "drift event");

fn validate_identifier_value(value: &str, label: &'static str) -> Result<(), ValidationError> {
    if value.trim().is_empty() {
        return Err(ValidationError::Empty(label));
    }
    if value.trim() != value {
        return Err(ValidationError::InvalidIdentifier {
            label,
            value: value.to_owned(),
            reason: "must not have leading or trailing whitespace",
        });
    }
    // Reject the fingerprint delimiter set at the constructor boundary. These
    // bytes are escaped before interpolation in `Claim::semantic_fingerprint` /
    // `value_key`, so escaping already prevents collisions — but rejecting them
    // up front means an identifier can never *carry* structural punctuation in
    // the first place, keeping ids legible and the fingerprint defense layered
    // rather than load-bearing. Newline is the dangerous one: `trim` above only
    // strips *edge* whitespace, so an interior `\n` would otherwise pass.
    if value
        .chars()
        .any(|c| matches!(c, '\\' | '\n' | '|' | ',' | ':'))
    {
        return Err(ValidationError::InvalidIdentifier {
            label,
            value: value.to_owned(),
            reason: "must not contain the separator characters \\ newline | , :",
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Priority and people
// ---------------------------------------------------------------------------

/// Numeric priority rank. Lower is more urgent: P0 > P1 > P2 > P3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PriorityRank(u8);

impl PriorityRank {
    /// Highest priority.
    pub const P0: Self = Self(0);
    /// High priority.
    pub const P1: Self = Self(1);
    /// Normal priority.
    pub const P2: Self = Self(2);
    /// Low priority.
    pub const P3: Self = Self(3);

    /// Construct a priority rank from its numeric representation.
    pub const fn new(rank: u8) -> Option<Self> {
        if rank <= 3 {
            Some(Self(rank))
        } else {
            None
        }
    }

    /// Parse `P0`..`P3`.
    pub fn parse_label(label: &str) -> Result<Self, ValidationError> {
        match label {
            "P0" => Ok(Self::P0),
            "P1" => Ok(Self::P1),
            "P2" => Ok(Self::P2),
            "P3" => Ok(Self::P3),
            other => Err(ValidationError::InvalidPriorityLabel(other.to_owned())),
        }
    }

    /// Return the numeric rank.
    pub const fn rank(self) -> u8 {
        self.0
    }

    /// Return the display label.
    pub const fn label(self) -> &'static str {
        match self.0 {
            0 => "P0",
            1 => "P1",
            2 => "P2",
            3 => "P3",
            _ => unreachable!(),
        }
    }
}

impl fmt::Display for PriorityRank {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A contactable person. Every actionable claim/conflict/waiver should resolve
/// to a `Person.email`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Person {
    pub id: PersonId,
    pub email: String,
    pub display_name: Option<String>,
    pub team: Option<String>,
    pub active: bool,
}

impl Person {
    /// Create a contactable person.
    pub fn new(id: PersonId, email: impl Into<String>) -> Result<Self, ValidationError> {
        let email = email.into();
        validate_email(&email)?;
        Ok(Self {
            id,
            email,
            display_name: None,
            team: None,
            active: true,
        })
    }

    /// Attach a display name.
    #[must_use]
    pub fn with_display_name(mut self, display_name: impl Into<String>) -> Self {
        self.display_name = Some(display_name.into());
        self
    }

    /// Attach a team label.
    #[must_use]
    pub fn with_team(mut self, team: impl Into<String>) -> Self {
        self.team = Some(team.into());
        self
    }
}

/// Owner reference stored on a claim. `person_id` is optional while parsing,
/// but `email` is required so the system can communicate before directory
/// resolution is available.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OwnerRef {
    pub person_id: Option<PersonId>,
    pub email: String,
}

impl OwnerRef {
    /// Create an owner reference from email only.
    pub fn new(email: impl Into<String>) -> Result<Self, ValidationError> {
        let email = email.into();
        validate_email(&email)?;
        Ok(Self {
            person_id: None,
            email,
        })
    }

    /// Attach a person id.
    #[must_use]
    pub fn with_person_id(mut self, person_id: PersonId) -> Self {
        self.person_id = Some(person_id);
        self
    }
}

/// Backwards-friendly alias for early callers.
pub type Owner = OwnerRef;

fn validate_email(email: &str) -> Result<(), ValidationError> {
    let trimmed = email.trim();
    let parts: Vec<_> = trimmed.split('@').collect();
    let valid = trimmed == email
        && parts.len() == 2
        && !parts[0].is_empty()
        && parts[1].contains('.')
        && !parts[1].starts_with('.')
        && !parts[1].ends_with('.');
    if valid {
        Ok(())
    } else {
        Err(ValidationError::InvalidEmail(email.to_owned()))
    }
}

// ---------------------------------------------------------------------------
// Source artifacts and segments
// ---------------------------------------------------------------------------

/// Where a source artifact came from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SourceOriginKind {
    Markdown,
    GoogleDoc,
    Pdf,
    Image,
    Audio,
    Figma,
    OpenApi,
    JsonSchema,
    AsyncApi,
    GraphQl,
    Protobuf,
    Code,
    Issue,
    Chat,
    Other(String),
}

impl SourceOriginKind {
    /// Stable lowercase snake-case identifier suitable for serialization,
    /// persistence, and other wire-format uses.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant, since downstream consumers (e.g. the store)
    /// persist these strings as the frozen wire contract.
    ///
    /// Any new variant MUST be added to this match — the exhaustive match is the
    /// compile-time guard against silent serialization drift.
    ///
    /// For the `Other` variant the tag is always `"other"`; the payload string
    /// is not part of the stable name.
    pub fn stable_name(&self) -> &'static str {
        match self {
            SourceOriginKind::Markdown => "markdown",
            SourceOriginKind::GoogleDoc => "google_doc",
            SourceOriginKind::Pdf => "pdf",
            SourceOriginKind::Image => "image",
            SourceOriginKind::Audio => "audio",
            SourceOriginKind::Figma => "figma",
            SourceOriginKind::OpenApi => "open_api",
            SourceOriginKind::JsonSchema => "json_schema",
            SourceOriginKind::AsyncApi => "async_api",
            SourceOriginKind::GraphQl => "graphql",
            SourceOriginKind::Protobuf => "protobuf",
            SourceOriginKind::Code => "code",
            SourceOriginKind::Issue => "issue",
            SourceOriginKind::Chat => "chat",
            SourceOriginKind::Other(_) => "other",
        }
    }
}

/// Immutable imported source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceArtifact {
    pub id: ArtifactId,
    pub origin_kind: SourceOriginKind,
    pub uri: String,
    pub content_hash: String,
    pub mime_type: Option<String>,
    pub version: u64,
    pub previous_version: Option<ArtifactId>,
}

impl SourceArtifact {
    /// Create a source artifact record.
    pub fn new(
        id: ArtifactId,
        origin_kind: SourceOriginKind,
        uri: impl Into<String>,
        content_hash: impl Into<String>,
    ) -> Result<Self, ValidationError> {
        let uri = uri.into();
        let content_hash = content_hash.into();
        if uri.trim().is_empty() {
            return Err(ValidationError::Empty("source artifact uri"));
        }
        if content_hash.trim().is_empty() {
            return Err(ValidationError::Empty("source artifact content hash"));
        }
        Ok(Self {
            id,
            origin_kind,
            uri,
            content_hash,
            mime_type: None,
            version: 1,
            previous_version: None,
        })
    }
}

/// Precise locator inside an artifact.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SourceLocator {
    Markdown {
        heading_path: Vec<String>,
        line_start: u32,
        line_end: u32,
    },
    Pdf {
        page: u32,
        block: Option<String>,
    },
    ImageRegion {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    AudioRange {
        start_ms: u64,
        end_ms: u64,
        speaker: Option<String>,
    },
    CodeRange {
        path: String,
        symbol: Option<String>,
        line_start: u32,
        line_end: u32,
    },
    WholeArtifact,
    Other(String),
}

impl SourceLocator {
    /// Stable lowercase snake-case tag identifying the locator variant.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant, since downstream consumers (e.g. the store)
    /// persist these strings as the frozen wire contract.
    ///
    /// Any new variant MUST be added to this match — the exhaustive match is the
    /// compile-time guard against silent serialization drift.
    ///
    /// The tag names the variant only — payload fields are NOT encoded here.
    /// Storage callers that need the full locator should pair this tag with
    /// separate payload serialization (the storage crew's decision in step B).
    /// The `Other` variant always returns `"other"`; the `Other(String)` payload
    /// is not captured in the tag.
    pub fn stable_name(&self) -> &'static str {
        match self {
            SourceLocator::Markdown { .. } => "markdown",
            SourceLocator::Pdf { .. } => "pdf",
            SourceLocator::ImageRegion { .. } => "image_region",
            SourceLocator::AudioRange { .. } => "audio_range",
            SourceLocator::CodeRange { .. } => "code_range",
            SourceLocator::WholeArtifact => "whole_artifact",
            SourceLocator::Other(_) => "other",
        }
    }

    /// Validate locator consistency.
    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            SourceLocator::Markdown {
                line_start,
                line_end,
                ..
            }
            | SourceLocator::CodeRange {
                line_start,
                line_end,
                ..
            } => {
                if line_start == &0 || line_end < line_start {
                    Err(ValidationError::InvalidRange("source line range"))
                } else {
                    Ok(())
                }
            }
            SourceLocator::Pdf { page, .. } => {
                if *page == 0 {
                    Err(ValidationError::InvalidRange("pdf page"))
                } else {
                    Ok(())
                }
            }
            SourceLocator::ImageRegion { width, height, .. } => {
                if *width == 0 || *height == 0 {
                    Err(ValidationError::InvalidRange("image region"))
                } else {
                    Ok(())
                }
            }
            SourceLocator::AudioRange {
                start_ms, end_ms, ..
            } => {
                if end_ms <= start_ms {
                    Err(ValidationError::InvalidRange("audio range"))
                } else {
                    Ok(())
                }
            }
            SourceLocator::WholeArtifact | SourceLocator::Other(_) => Ok(()),
        }
    }
}

/// Source segment used as provenance for claims/assertions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSegment {
    pub id: SegmentId,
    pub artifact_id: ArtifactId,
    pub locator: SourceLocator,
    pub normalized_text: Option<String>,
}

impl SourceSegment {
    /// Create a source segment.
    pub fn new(
        id: SegmentId,
        artifact_id: ArtifactId,
        locator: SourceLocator,
    ) -> Result<Self, ValidationError> {
        locator.validate()?;
        Ok(Self {
            id,
            artifact_id,
            locator,
            normalized_text: None,
        })
    }
}

/// Link from a normalized object back to an exact source segment.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    pub artifact_id: ArtifactId,
    pub segment_id: SegmentId,
}

impl SourceSpan {
    /// Create a source span.
    pub fn new(artifact_id: ArtifactId, segment_id: SegmentId) -> Self {
        Self {
            artifact_id,
            segment_id,
        }
    }
}

// ---------------------------------------------------------------------------
// Claim and assertion model
// ---------------------------------------------------------------------------

/// Requirement object kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClaimKind {
    Requirement,
    Policy,
    Decision,
    BestPractice,
    DesignRule,
    ApiContract,
    DataLineage,
    CodeContract,
    TemporalWorkflow,
    Regulatory,
}

impl ClaimKind {
    /// Stable lowercase snake-case identifier suitable for serialization,
    /// persistence, and other wire-format uses.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant, since downstream consumers (e.g. the store)
    /// persist these strings as the frozen wire contract.
    ///
    /// Any new variant MUST be added to this match — the exhaustive match is the
    /// compile-time guard against silent serialization drift.
    pub fn stable_name(&self) -> &'static str {
        match self {
            ClaimKind::Requirement => "requirement",
            ClaimKind::Policy => "policy",
            ClaimKind::Decision => "decision",
            ClaimKind::BestPractice => "best_practice",
            ClaimKind::DesignRule => "design_rule",
            ClaimKind::ApiContract => "api_contract",
            ClaimKind::DataLineage => "data_lineage",
            ClaimKind::CodeContract => "code_contract",
            ClaimKind::TemporalWorkflow => "temporal_workflow",
            ClaimKind::Regulatory => "regulatory",
        }
    }
}

/// Claim lifecycle status.
///
/// Any new variant MUST be added to [`ClaimStatus::stable_name`] — the
/// exhaustive match there is the compile-time guard against silent
/// serialization drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClaimStatus {
    Proposed,
    Accepted,
    Rejected,
    Superseded,
    Waived,
}

impl ClaimStatus {
    /// Stable lowercase snake-case identifier suitable for serialization,
    /// persistence, and other wire-format uses.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant, since downstream consumers (e.g. the store)
    /// persist these strings as the frozen wire contract.
    pub fn stable_name(&self) -> &'static str {
        match self {
            ClaimStatus::Proposed => "proposed",
            ClaimStatus::Accepted => "accepted",
            ClaimStatus::Rejected => "rejected",
            ClaimStatus::Superseded => "superseded",
            ClaimStatus::Waived => "waived",
        }
    }
}

/// Requirement modality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modality {
    Must,
    Should,
    May,
    MustNot,
}

impl Modality {
    /// Stable lowercase snake-case identifier suitable for serialization,
    /// persistence, and other wire-format uses.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant, since downstream consumers (e.g. the store)
    /// persist these strings as the frozen wire contract.
    ///
    /// Any new variant MUST be added to this match — the exhaustive match is the
    /// compile-time guard against silent serialization drift.
    pub fn stable_name(&self) -> &'static str {
        match self {
            Modality::Must => "must",
            Modality::Should => "should",
            Modality::May => "may",
            Modality::MustNot => "must_not",
        }
    }
}

/// Whether a claim blocks correctness or contributes optimization pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hardness {
    Hard,
    Soft,
}

impl Hardness {
    /// Stable lowercase snake-case identifier suitable for serialization,
    /// persistence, and other wire-format uses.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant, since downstream consumers (e.g. the store)
    /// persist these strings as the frozen wire contract.
    ///
    /// Any new variant MUST be added to this match — the exhaustive match is the
    /// compile-time guard against silent serialization drift.
    pub fn stable_name(&self) -> &'static str {
        match self {
            Hardness::Hard => "hard",
            Hardness::Soft => "soft",
        }
    }
}

/// Theory/profile namespace used by an assertion.
///
/// Any new variant MUST be added to [`Profile::stable_name`] — the exhaustive
/// match there is the compile-time guard against silent fingerprint drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Profile {
    TextIntent,
    DesignUi,
    ApiContract,
    DataLineage,
    CodeContract,
    BusinessRule,
    TemporalWorkflow,
    SecurityPolicy,
    Accessibility,
    Regulatory,
    TestOracle,
}

impl Profile {
    /// Stable lowercase snake-case identifier suitable for fingerprints,
    /// serialization, and other wire-format uses.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant, since downstream consumers (e.g. drift
    /// detection) hash these strings to detect semantic change.
    pub fn stable_name(&self) -> &'static str {
        match self {
            Profile::TextIntent => "text_intent",
            Profile::DesignUi => "design_ui",
            Profile::ApiContract => "api_contract",
            Profile::DataLineage => "data_lineage",
            Profile::CodeContract => "code_contract",
            Profile::BusinessRule => "business_rule",
            Profile::TemporalWorkflow => "temporal_workflow",
            Profile::SecurityPolicy => "security_policy",
            Profile::Accessibility => "accessibility",
            Profile::Regulatory => "regulatory",
            Profile::TestOracle => "test_oracle",
        }
    }
}

/// Operator in a typed assertion.
///
/// Any new variant MUST be added to [`AssertionOperator::stable_name`] — the
/// exhaustive match there is the compile-time guard against silent fingerprint
/// drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssertionOperator {
    Equals,
    NotEquals,
    In,
    NotIn,
    Contains,
    Range,
    GreaterThan,
    GreaterThanOrEqual,
    LessThan,
    LessThanOrEqual,
    Implies,
    Forbids,
    DerivesFrom,
    Matches,
    Eventually,
    Always,
}

impl AssertionOperator {
    /// Stable lowercase snake-case identifier suitable for fingerprints,
    /// serialization, and other wire-format uses.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant.
    pub fn stable_name(&self) -> &'static str {
        match self {
            AssertionOperator::Equals => "equals",
            AssertionOperator::NotEquals => "not_equals",
            AssertionOperator::In => "in",
            AssertionOperator::NotIn => "not_in",
            AssertionOperator::Contains => "contains",
            AssertionOperator::Range => "range",
            AssertionOperator::GreaterThan => "greater_than",
            AssertionOperator::GreaterThanOrEqual => "greater_than_or_equal",
            AssertionOperator::LessThan => "less_than",
            AssertionOperator::LessThanOrEqual => "less_than_or_equal",
            AssertionOperator::Implies => "implies",
            AssertionOperator::Forbids => "forbids",
            AssertionOperator::DerivesFrom => "derives_from",
            AssertionOperator::Matches => "matches",
            AssertionOperator::Eventually => "eventually",
            AssertionOperator::Always => "always",
        }
    }
}

/// Canonical scalar/list value used by assertions.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

impl Eq for Value {}

impl Value {
    /// Return true when the value has no payload.
    pub fn is_empty(&self) -> bool {
        match self {
            Value::Null => true,
            Value::String(s) => s.is_empty(),
            Value::List(values) => values.is_empty(),
            Value::Map(values) => values.is_empty(),
            Value::Bool(_) | Value::Integer(_) | Value::Float(_) => false,
        }
    }
}

/// Subject selected by a claim or assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub entity_type: String,
    pub selector: BTreeMap<String, String>,
}

impl Subject {
    /// Create a subject for an entity type.
    pub fn new(entity_type: impl Into<String>) -> Result<Self, ValidationError> {
        let entity_type = entity_type.into();
        if entity_type.trim().is_empty() {
            return Err(ValidationError::Empty("subject entity_type"));
        }
        Ok(Self {
            entity_type,
            selector: BTreeMap::new(),
        })
    }

    /// Add a selector key/value.
    pub fn with_selector(
        mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<Self, ValidationError> {
        let key = key.into();
        let value = value.into();
        if key.trim().is_empty() {
            return Err(ValidationError::Empty("subject selector key"));
        }
        if value.trim().is_empty() {
            return Err(ValidationError::Empty("subject selector value"));
        }
        self.selector.insert(key, value);
        Ok(self)
    }
}

/// Scope map for a claim.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scope(BTreeMap<String, String>);

impl Scope {
    /// Create an empty scope.
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Insert a scope dimension.
    pub fn insert(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), ValidationError> {
        let key = key.into();
        let value = value.into();
        if key.trim().is_empty() {
            return Err(ValidationError::Empty("scope key"));
        }
        if value.trim().is_empty() {
            return Err(ValidationError::Empty("scope value"));
        }
        self.0.insert(key, value);
        Ok(())
    }

    /// Return true if the scope has no dimensions.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Iterate dimensions.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0.iter()
    }
}

/// One atomic checkable statement inside a claim.
#[derive(Debug, Clone, PartialEq)]
pub struct Assertion {
    pub id: AssertionId,
    pub profile: Profile,
    pub subject: Option<Subject>,
    pub property: String,
    pub operator: AssertionOperator,
    pub value: Value,
    pub condition: Option<String>,
    pub source_spans: Vec<SourceSpan>,
    pub confidence: Option<Confidence>,
}

impl Assertion {
    /// Create an assertion.
    pub fn new(
        id: AssertionId,
        profile: Profile,
        property: impl Into<String>,
        operator: AssertionOperator,
        value: Value,
    ) -> Result<Self, ValidationError> {
        let property = property.into();
        if property.trim().is_empty() {
            return Err(ValidationError::Empty("assertion property"));
        }
        // `property` is interpolated into the semantic fingerprint (escaped via
        // `escape_fingerprint_field`), so escaping already blocks delimiter
        // collisions. Reject the raw delimiter set at the boundary anyway: a
        // property carrying `\n`/`|`/`,`/`:`/`\` is structurally suspect, and an
        // interior newline in particular is the injection vector the fingerprint
        // layer is defending against — refusing it here keeps that defense
        // layered instead of solely reliant on escaping downstream.
        if property
            .chars()
            .any(|c| matches!(c, '\\' | '\n' | '|' | ',' | ':'))
        {
            return Err(ValidationError::InvalidIdentifier {
                label: "assertion property",
                value: property,
                reason: "must not contain the separator characters \\ newline | , :",
            });
        }
        Ok(Self {
            id,
            profile,
            subject: None,
            property,
            operator,
            value,
            condition: None,
            source_spans: Vec::new(),
            confidence: None,
        })
    }

    /// What the assertion says, without its id, its condition and its spans:
    /// `"{profile}|{subject}|{property}|{operator}|{value kind}:{value_key}"`,
    /// escaped. It is the first part of the line of the assertion in
    /// [`Claim::semantic_fingerprint`].
    #[must_use]
    pub fn content_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.profile.stable_name(),
            subject_key(self.subject.as_ref()),
            escape_fingerprint_field(&self.property),
            self.operator.stable_name(),
            kind_and_value_key(&self.value)
        )
    }

    /// Attach assertion-specific source span.
    pub fn add_source_span(&mut self, span: SourceSpan) {
        self.source_spans.push(span);
    }
}

/// Confidence score in `[0, 1]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Confidence(f64);

impl Confidence {
    /// Create a confidence score.
    pub fn new(value: f64) -> Result<Self, ValidationError> {
        if value.is_finite() && (0.0..=1.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ValidationError::InvalidConfidence(value))
        }
    }

    /// Return the score.
    pub fn get(self) -> f64 {
        self.0
    }
}

/// Complete normalized claim.
#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub id: ClaimId,
    pub kind: ClaimKind,
    pub status: ClaimStatus,
    pub modality: Modality,
    pub hardness: Hardness,
    pub priority: PriorityRank,
    pub owner: OwnerRef,
    pub title: String,
    pub scope: Scope,
    pub subject: Option<Subject>,
    pub assertions: Vec<Assertion>,
    pub source_spans: Vec<SourceSpan>,
    pub rationale: Option<String>,
    pub supersedes: Vec<ClaimId>,
}

impl Claim {
    /// Create a proposed hard requirement shell.
    pub fn new(
        id: ClaimId,
        title: impl Into<String>,
        priority: PriorityRank,
        owner: OwnerRef,
    ) -> Result<Self, ValidationError> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(ValidationError::Empty("claim title"));
        }
        Ok(Self {
            id,
            kind: ClaimKind::Requirement,
            status: ClaimStatus::Proposed,
            modality: Modality::Must,
            hardness: Hardness::Hard,
            priority,
            owner,
            title,
            scope: Scope::new(),
            subject: None,
            assertions: Vec::new(),
            source_spans: Vec::new(),
            rationale: None,
            supersedes: Vec::new(),
        })
    }

    /// Add a source span to the claim.
    pub fn add_source_span(&mut self, span: SourceSpan) {
        self.source_spans.push(span);
    }

    /// Add an assertion.
    pub fn add_assertion(&mut self, assertion: Assertion) {
        self.assertions.push(assertion);
    }

    /// Validate cross-field invariants.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.title.trim().is_empty() {
            return Err(ValidationError::Empty("claim title"));
        }
        validate_email(&self.owner.email)?;
        if self.status == ClaimStatus::Accepted && self.hardness == Hardness::Hard {
            // Provenance is mandatory for EVERY accepted hard claim, including
            // code-origin ones — an accepted contract must point at its source.
            if self.source_spans.is_empty()
                && self.assertions.iter().all(|a| a.source_spans.is_empty())
            {
                return Err(ValidationError::MissingProvenance(self.id.clone()));
            }
            if self.scope.is_empty() {
                return Err(ValidationError::MissingScope(self.id.clone()));
            }
            // Code-as-source (W3-2 / DEFER-RAKI-W3-2): a [`ClaimKind::CodeContract`]
            // claim is specified BY the code it points at — the source span IS the
            // assertion — so explicit assertions are OPTIONAL. Every other claim
            // kind (prose-origin) must still enumerate at least one assertion to
            // be accepted as a hard contract. `ClaimKind::CodeContract` is the
            // existing code-origin marker (set by the `code_contract requirement`
            // grammar in hueraki-spec), so no new field or schema migration is
            // needed to gate this relaxation.
            if self.assertions.is_empty() && self.kind != ClaimKind::CodeContract {
                return Err(ValidationError::MissingAssertions(self.id.clone()));
            }
        }
        let mut ids = BTreeSet::new();
        for assertion in &self.assertions {
            if !ids.insert(assertion.id.clone()) {
                return Err(ValidationError::DuplicateAssertionId(assertion.id.clone()));
            }
        }
        Ok(())
    }

    /// Semantic fingerprint of this claim: it changes when anything the rule
    /// says changes, and not when the rule only moves in its file.
    ///
    /// The first line holds the fields of the claim itself:
    /// `"{kind}|{status}|{hardness}|{modality}|{priority}|{owner email}|{subject}|{sources}"`.
    /// Then follows one line per assertion:
    /// `"{profile}|{subject}|{property}|{operator}|{value kind}:{value_key}|{condition}"`.
    /// The lines of the assertions are sorted, so their order does not count,
    /// and equal lines are all kept, so removing one of two equal assertions
    /// changes the fingerprint. A claim with no assertion has the first line
    /// only.
    ///
    /// Left out on purpose:
    ///
    /// - the assertion ids, which the ReqSpec parser makes from line numbers;
    /// - the claim id and the title, which is the claim name;
    /// - the scope, which repeats the source alias or names the module;
    /// - `rationale`, `supersedes`, and the spans and the confidence of an
    ///   assertion: the parser writes none of them, or copies the span of the
    ///   claim.
    ///
    /// Enums are written by their `stable_name`, **never** by `Debug`, so the
    /// fingerprint is stable across compiler versions and enum renames. Every
    /// user-supplied field is escaped via [`escape_fingerprint_field`], so no
    /// payload can stand in for a delimiter. The kind of a value is written
    /// before its [`value_key`], so the string `"72"` is not the integer `72`.
    /// The condition is written as its [`condition_key`]; no condition and an
    /// empty one are both the empty string.
    pub fn semantic_fingerprint(&self) -> String {
        let mut sources: Vec<String> = self
            .source_spans
            .iter()
            .map(|span| {
                format!(
                    "{}:{}",
                    escape_fingerprint_field(&span.artifact_id.to_string()),
                    escape_fingerprint_field(&span.segment_id.to_string())
                )
            })
            .collect();
        sources.sort();
        let header = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            self.kind.stable_name(),
            self.status.stable_name(),
            self.hardness.stable_name(),
            self.modality.stable_name(),
            self.priority,
            escape_fingerprint_field(&self.owner.email),
            subject_key(self.subject.as_ref()),
            sources.join(",")
        );
        let mut lines: Vec<String> = self
            .assertions
            .iter()
            .map(|assertion| {
                let condition = assertion.condition.as_deref().map(condition_key);
                format!(
                    "{}|{}",
                    assertion.content_key(),
                    escape_fingerprint_field(&condition.unwrap_or_default())
                )
            })
            .collect();
        lines.sort();
        lines.insert(0, header);
        lines.join("\n")
    }
}

/// The subject of a claim or an assertion in a fingerprint: the entity type,
/// then `{key:value,...}`, also when the selector is empty; the empty string
/// for no subject.
fn subject_key(subject: Option<&Subject>) -> String {
    let Some(subject) = subject else {
        return String::new();
    };
    let selector: Vec<String> = subject
        .selector
        .iter()
        .map(|(key, value)| {
            format!(
                "{}:{}",
                escape_fingerprint_field(key),
                escape_fingerprint_field(value)
            )
        })
        .collect();
    format!(
        "{}{{{}}}",
        escape_fingerprint_field(&subject.entity_type),
        selector.join(",")
    )
}

/// A value in a fingerprint: its kind, a `:` and its [`value_key`]. The items
/// of a list and of a map have their kind too, and their number stands before
/// the bracket, because a bracket inside a string is not escaped.
fn kind_and_value_key(value: &Value) -> String {
    let kind = match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Integer(_) => "integer",
        Value::Float(_) => "float",
        Value::String(_) => "string",
        Value::List(values) => {
            let items: Vec<String> = values.iter().map(kind_and_value_key).collect();
            return format!("list:{}[{}]", items.len(), items.join(","));
        }
        Value::Map(values) => {
            let items: Vec<String> = values
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{}:{}",
                        escape_fingerprint_field(key),
                        kind_and_value_key(value)
                    )
                })
                .collect();
            return format!("map:{}{{{}}}", items.len(), items.join(","));
        }
    };
    format!("{kind}:{}", value_key(value))
}

/// The text of [`Assertion::condition`] in the form two conditions are
/// compared in: equal for two texts that differ only in the whitespace
/// outside double quotes or in the order of the tests that the bare word
/// `and` joins on one `where` line.
///
/// The result is the condition itself, reordered, so two conditions that say
/// different things never have one key. Three rules keep that true:
///
/// - Text inside double quotes is never cut, as in the solver.
/// - A `where` line is reordered only when every test on it has a form known
///   to be one test ([`is_one_test`]). A line with anything else, such as
///   `or`, `xor`, `between` or a parenthesis, keeps its order: `a and b or c`
///   is not `c and b or a`.
/// - Tests change places only between two `&&`. The solver reads the text
///   after a bare `&&` on a `where` line in another way than the text before.
#[must_use]
pub fn condition_key(condition: &str) -> String {
    // Lines, each of parts joined by `&&`, each of words. The parser joins
    // the lines of a block with ` && ` too, so a line starts at a part whose
    // first word is `where` or `forall`.
    let mut lines: Vec<Vec<Vec<&str>>> = vec![vec![Vec::new()]];
    let mut on_where_line = false;
    for word in words_outside_quotes(condition) {
        // `a==1&&b==2` is cut on a `where` line only, as the solver does it.
        let pieces = if on_where_line {
            cut_at_bare_joint(word)
        } else {
            vec![word]
        };
        for piece in pieces {
            let line = lines.last_mut().expect("there is always a line");
            if piece == "&&" {
                line.push(Vec::new());
                continue;
            }
            let part = line.last_mut().expect("a line always has a part");
            if part.is_empty() && matches!(piece, "where" | "forall") {
                on_where_line = piece == "where";
                if line.len() > 1 {
                    line.pop();
                    lines.push(vec![vec![piece]]);
                    continue;
                }
            }
            let line = lines.last_mut().expect("there is always a line");
            line.last_mut()
                .expect("a line always has a part")
                .push(piece);
        }
    }
    let lines: Vec<String> = lines
        .iter()
        .map(|line| {
            let sorted: Option<Vec<String>> = if line[0].first() == Some(&"where") {
                line.iter().map(|part| sorted_tests(part)).collect()
            } else {
                None
            };
            sorted
                .unwrap_or_else(|| line.iter().map(|part| part.join(" ")).collect())
                .join(" && ")
        })
        .collect();
    lines.join(" && ")
}

/// The words of a condition: cut at the whitespace outside double quotes,
/// quotes included.
fn words_outside_quotes(text: &str) -> Vec<&str> {
    let mut quoted = false;
    text.split(|c: char| {
        if c == '"' {
            quoted = !quoted;
        }
        !quoted && c.is_whitespace()
    })
    .filter(|word| !word.is_empty())
    .collect()
}

/// A word cut at every `&&` outside double quotes; each `&&` is a piece of
/// its own.
fn cut_at_bare_joint(word: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (index, character) in word.char_indices() {
        if character == '"' {
            quoted = !quoted;
        } else if !quoted && index >= start && word[index..].starts_with("&&") {
            pieces.push(&word[start..index]);
            pieces.push(&word[index..index + 2]);
            start = index + 2;
        }
    }
    pieces.push(&word[start..]);
    pieces.retain(|piece| !piece.is_empty());
    pieces
}

/// The tests of one part of a `where` line, sorted and joined with `and`;
/// `None` when a test has no form of [`is_one_test`].
fn sorted_tests(part: &[&str]) -> Option<String> {
    let (keyword, words) = match part.split_first() {
        Some((&"where", rest)) => ("where ", rest),
        _ => ("", part),
    };
    let mut tests: Vec<&[&str]> = words.split(|word| *word == "and").collect();
    if !tests.iter().all(|test| is_one_test(test)) {
        return None;
    }
    tests.sort();
    let tests: Vec<String> = tests.iter().map(|test| test.join(" ")).collect();
    Some(format!("{keyword}{}", tests.join(" and ")))
}

/// Whether the words between two `and` are one test and nothing else: a path
/// with a `.`, or a path, a comparison and one value. Outside double quotes a
/// path or a value has only letters, digits, `_`, `.`, `-` and the signs of file
/// paths, URLs and emails (`/`, `:`, `@`, `%`, `+`, `*`, `#`, `$`,
/// `?`, `~`, `,`, `=`, `&`), so a word with another connective (`b=>x.c`, `p||q`) is none.
fn is_one_test(words: &[&str]) -> bool {
    let is_plain = |word: &str| {
        word.split('"').step_by(2).all(|bare| {
            bare.chars()
                .all(|c| c.is_alphanumeric() || "_.-".contains(c) || "/:@%+*#$?~,=&".contains(c))
        })
    };
    match words {
        [path] => path.contains('.') && is_plain(path),
        [path, "==" | "!=" | "<" | "<=" | ">" | ">=", value] => is_plain(path) && is_plain(value),
        _ => false,
    }
}

/// Escape the fingerprint's delimiter set in a user-supplied field so that
/// payload bytes can never be mistaken for structure.
///
/// Order matters: backslash is escaped first so the escapes we introduce for
/// the remaining delimiters are not themselves re-escaped on a second pass.
/// The escape set covers every separator used by [`Claim::semantic_fingerprint`]
/// and [`value_key`]:
///
/// - `\` (escape character itself)
/// - `\n` (line separator in `semantic_fingerprint`)
/// - `|` (field separator in `semantic_fingerprint`)
/// - `,` (list-item separator in `value_key`'s `List` and `Map` arms, and
///   between the sources of a claim)
/// - `:` (key/value separator in `value_key`'s `Map` arm, and after the kind
///   of a value)
///
/// This is module-private; the only legitimate callers live in this file.
fn escape_fingerprint_field(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('|', "\\|")
        .replace(',', "\\,")
        .replace(':', "\\:")
}

/// Stable, `Debug`-free string projection of a [`Value`] used by
/// [`Claim::semantic_fingerprint`]. User-supplied substrings (the contents of
/// `Value::String`, map keys, and recursive results) are escaped via
/// [`escape_fingerprint_field`] before being joined with the structural
/// delimiters `,` and `:`, so a payload byte cannot impersonate structure.
///
/// Exposed (`pub`) so the single canonical projection is reused by
/// `hueraki-solver`'s constraint-atom builder instead of being re-implemented —
/// one escaping/NaN-canonicalization policy, one place to evolve it
/// (DEFER-RAKI-W1-5).
pub fn value_key(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::Float(value) => {
            // Canonicalize NaN: IEEE-754 defines NaN != NaN and admits many
            // distinct bit patterns, but for fingerprinting two NaN-valued
            // assertions are semantically the same "not a number". Collapse
            // every NaN to a single token so distinct NaN payloads produce
            // identical keys instead of fingerprinting as different claims.
            // (`f64::to_string` already renders all NaNs as "NaN"; we pin the
            // token explicitly so the guarantee is intentional, not incidental.)
            if value.is_nan() {
                "NaN".to_owned()
            } else {
                value.to_string()
            }
        }
        Value::String(value) => escape_fingerprint_field(value),
        Value::List(values) => {
            // The structural `,` joining list items can never collide with a
            // comma *inside* an item: every user-supplied string is routed
            // through `escape_fingerprint_field` (in the `String`/`Map`-key
            // arms), which rewrites payload `,` to `\,`. So a raw `,` here is
            // always a structural list separator, never user content.
            let values: Vec<_> = values.iter().map(value_key).collect();
            format!("[{}]", values.join(","))
        }
        Value::Map(values) => {
            let values: Vec<_> = values
                .iter()
                .map(|(key, value)| {
                    format!("{}:{}", escape_fingerprint_field(key), value_key(value))
                })
                .collect();
            format!("{{{}}}", values.join(","))
        }
    }
}

// ---------------------------------------------------------------------------
// Conflict, waiver and oracle coverage
// ---------------------------------------------------------------------------

/// Conflict category.
///
/// Any new variant MUST be added to [`ConflictKind::stable_name`] — the
/// exhaustive match there is the compile-time guard against silent drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictKind {
    HardContradiction,
    SoftPolicyConflict,
    PriorityInversion,
    Ambiguity,
    MissingDefinition,
    ScopeCollision,
    StaleRequirement,
    TraceGap,
    ImplementationDrift,
    EvidenceConflict,
    /// Two requirement claims share a subject but disagree on the
    /// `requires` property's expected value. Distinct from
    /// `HardContradiction` because it specifically signals
    /// requirement-text divergence (per-AC grain) rather than a
    /// generic boolean / numeric equality clash. Wave 13 / per-AC
    /// projection grain — fires when two acceptance-criterion claims
    /// point at the same subject (e.g. cross-doc AC reuse) with
    /// non-matching object strings. iter1 uses exact-mismatch on the
    /// string value; iter2 may switch to a fuzzy distance gate.
    DivergentRequirement,
}

impl ConflictKind {
    /// Stable lowercase snake-case identifier suitable for fingerprints,
    /// serialization, and other wire-format uses.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant, since downstream consumers (e.g. CLI rendering
    /// and drift detection) treat these strings as a frozen wire contract.
    pub fn stable_name(&self) -> &'static str {
        match self {
            ConflictKind::HardContradiction => "hard_contradiction",
            ConflictKind::SoftPolicyConflict => "soft_policy_conflict",
            ConflictKind::PriorityInversion => "priority_inversion",
            ConflictKind::Ambiguity => "ambiguity",
            ConflictKind::MissingDefinition => "missing_definition",
            ConflictKind::ScopeCollision => "scope_collision",
            ConflictKind::StaleRequirement => "stale_requirement",
            ConflictKind::TraceGap => "trace_gap",
            ConflictKind::ImplementationDrift => "implementation_drift",
            ConflictKind::EvidenceConflict => "evidence_conflict",
            ConflictKind::DivergentRequirement => "divergent_requirement",
        }
    }
}

/// A conflict discovered by a solver/oracle/drift detector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub id: ConflictId,
    pub kind: ConflictKind,
    pub claims: Vec<ClaimId>,
    pub assertion_labels: Vec<String>,
    pub decision_required_from: Vec<OwnerRef>,
    pub explanation: String,
}

/// Bounded permission to keep a known violation active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiver {
    pub id: WaiverId,
    pub conflict_id: ConflictId,
    pub approved_by: OwnerRef,
    pub rationale: String,
    pub scope: Scope,
    pub expires_at: Option<String>,
}

impl Waiver {
    /// Validate waiver accountability.
    pub fn validate(&self) -> Result<(), ValidationError> {
        validate_email(&self.approved_by.email)?;
        if self.rationale.trim().is_empty() {
            return Err(ValidationError::Empty("waiver rationale"));
        }
        if self.scope.is_empty() {
            return Err(ValidationError::Empty("waiver scope"));
        }
        Ok(())
    }
}

/// Type of executable oracle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OracleKind {
    Smt,
    MaxSmt,
    Datalog,
    Shape,
    ApiSchema,
    PropertyBasedTest,
    Visual,
    CodeContract,
    Temporal,
    ManualReview,
}

/// Claim-to-oracle coverage edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleCoverage {
    pub claim_id: ClaimId,
    pub assertion_id: Option<AssertionId>,
    pub oracle_id: OracleId,
    pub oracle_kind: OracleKind,
}

// ---------------------------------------------------------------------------
// Teleological layer (walking skeleton)
// ---------------------------------------------------------------------------
//
// A claim is not desirable in the abstract; it is desirable *toward* something.
// This layer models that "something" as [`Objective`]s and the contribution
// edges from claims to objectives. [`desirability_weighted`] scores a claim
// over its currently-active contribution edges and [`explain`] lists them.

id_type!(ObjectiveId, "objective");

/// Direction of optimization pressure on an [`Objective`].
///
/// Any new variant MUST be added to [`Direction::stable_name`] — the exhaustive
/// match there is the compile-time guard against silent wire drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Minimize,
    Maximize,
}

impl Direction {
    /// Stable lowercase identifier suitable for fingerprints and wire formats.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant.
    pub fn stable_name(&self) -> &'static str {
        match self {
            Direction::Minimize => "minimize",
            Direction::Maximize => "maximize",
        }
    }
}

/// Relative MCDA weight of an [`Objective`] axis (increment 49, digs 16/44).
///
/// A non-negative, finite multiplier on the signed contribution that lands on
/// (or propagates up to) this axis. Modelled on [`Confidence`]: a validated
/// f64 newtype. It derives only `PartialEq` — never `Eq`/`Hash` — because
/// `f64` is not `Eq`; that constraint cascades to every type embedding it.
///
/// The [`Default`] is `1.0` (a neutral, sign-preserving weight), so an
/// objective created without an explicit weight behaves exactly like the
/// pre-weight skeleton. NOTE: the derived `Default` for an `f64` newtype would
/// be `0.0` (silently erasing every contribution), so the impl below is
/// written by hand on purpose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisWeight(f64);

impl AxisWeight {
    /// Create an axis weight. Rejects non-finite (NaN/±∞) and negative values;
    /// a weight is a magnitude, so `0.0` is allowed (mutes the axis) but `< 0`
    /// is not (it would silently flip contribution signs, which only
    /// [`ContribForce`] is allowed to do).
    pub fn new(value: f64) -> Result<Self, ValidationError> {
        if value.is_finite() && value >= 0.0 {
            Ok(Self(value))
        } else {
            Err(ValidationError::InvalidRange("axis weight"))
        }
    }

    /// Return the weight.
    pub fn get(self) -> f64 {
        self.0
    }
}

impl Default for AxisWeight {
    /// Neutral weight `1.0` — see the type docs for why this is hand-written
    /// rather than derived.
    fn default() -> Self {
        Self(1.0)
    }
}

/// A goal that claims contribute toward. Desirability is always relative to a
/// set of objectives — there is no context-free notion of "good".
///
/// Increment 49 (digs 8, 16) adds two ADDITIVE fields:
/// - `weight`: the axis's MCDA weight (default `1.0`);
/// - `parent`: optional link to a higher axis, forming the **axis forest** —
///   objectives linked by `parent` make a multi-level tree (L0 mission → L1
///   strategic axes → … ). The forest MUST be acyclic.
///
/// Dropping the previous `Eq` derive is forced by `weight: AxisWeight`
/// (`f64: !Eq`); the struct keeps `PartialEq` only, matching [`Confidence`].
#[derive(Debug, Clone, PartialEq)]
pub struct Objective {
    pub id: ObjectiveId,
    pub name: String,
    pub direction: Direction,
    /// Relative MCDA weight of this axis. Default `1.0`.
    pub weight: AxisWeight,
    /// Parent axis in the multi-level tree, or `None` for a forest root.
    pub parent: Option<ObjectiveId>,
}

impl Objective {
    /// Create an objective. Rejects an empty name, mirroring the other model
    /// constructors. The weight defaults to `1.0` and `parent` to `None`, so
    /// this 3-argument signature is byte-compatible with the inc47/inc48
    /// skeleton; weight and parent are layered on via the `with_*` builders.
    pub fn new(
        id: ObjectiveId,
        name: impl Into<String>,
        direction: Direction,
    ) -> Result<Self, ValidationError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(ValidationError::Empty("objective name"));
        }
        Ok(Self {
            id,
            name,
            direction,
            weight: AxisWeight::default(),
            parent: None,
        })
    }

    /// Builder: set this axis's MCDA weight. Mirrors the crate's `with_*`
    /// idiom (e.g. [`OwnerRef::with_person_id`], [`Subject::with_selector`]).
    pub fn with_weight(mut self, weight: AxisWeight) -> Self {
        self.weight = weight;
        self
    }

    /// Builder: link this axis to a parent axis in the multi-level tree.
    pub fn with_parent(mut self, parent: ObjectiveId) -> Self {
        self.parent = Some(parent);
        self
    }
}

/// Qualitative force of a contribution edge, after the i* / NFR tradition.
///
/// Any new variant MUST be added to [`ContribForce::stable_name`] — the
/// exhaustive match there is the compile-time guard against silent wire drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContribForce {
    Make,
    Help,
    Hurt,
    Break,
}

impl ContribForce {
    /// Stable lowercase identifier suitable for fingerprints and wire formats.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant.
    pub fn stable_name(&self) -> &'static str {
        match self {
            ContribForce::Make => "make",
            ContribForce::Help => "help",
            ContribForce::Hurt => "hurt",
            ContribForce::Break => "break",
        }
    }

    /// Signed weight used by [`desirability_weighted`]: Make=+2, Help=+1, Hurt=-1,
    /// Break=-2. Positive forces push the objective toward satisfaction.
    pub fn signed_weight(&self) -> i8 {
        match self {
            ContribForce::Make => 2,
            ContribForce::Help => 1,
            ContribForce::Hurt => -1,
            ContribForce::Break => -2,
        }
    }
}

/// One condition in a [`Guard`]: the named claim must currently hold the
/// expected status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardPredicate {
    pub claim: ClaimId,
    pub expect: ClaimStatus,
}

/// A conjunction of [`GuardPredicate`]s controlling whether a contribution is
/// active. An empty `when` is unconditional — the guard is always active.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Guard {
    pub when: Vec<GuardPredicate>,
}

impl Guard {
    /// An always-active guard with no predicates.
    pub fn unconditional() -> Self {
        Self { when: Vec::new() }
    }

    /// True iff EVERY predicate matches the given status map. An empty `when`
    /// is vacuously true (always active). A predicate whose claim is absent
    /// from `statuses` is treated as not-matching, so the guard is inactive.
    pub fn is_active(&self, statuses: &BTreeMap<ClaimId, ClaimStatus>) -> bool {
        self.when
            .iter()
            .all(|p| statuses.get(&p.claim) == Some(&p.expect))
    }
}

/// A directed contribution edge from a claim to an objective, gated by an
/// optional [`Guard`]. A `guard` of `None` means the edge is always active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contribution {
    pub from: ClaimId,
    pub to: ObjectiveId,
    pub force: ContribForce,
    pub guard: Option<Guard>,
}

impl Contribution {
    /// True iff this edge contributes under the given status map: either there
    /// is no guard, or the guard is active.
    fn is_active(&self, statuses: &BTreeMap<ClaimId, ClaimStatus>) -> bool {
        match &self.guard {
            None => true,
            Some(g) => g.is_active(statuses),
        }
    }
}

/// Return the active contribution edges for a claim as `(objective, force)`
/// pairs, in the order they appear in `contributions`.
///
/// An edge whose guard is inactive under `statuses` is left out.
/// [`resolve_conflict_weighted`] uses the result to compare the active
/// objectives of two claims before it lets the greater contribution win.
pub fn explain(
    claim: &ClaimId,
    statuses: &BTreeMap<ClaimId, ClaimStatus>,
    contributions: &[Contribution],
) -> Vec<(ObjectiveId, ContribForce)> {
    contributions
        .iter()
        .filter(|c| &c.from == claim && c.is_active(statuses))
        .map(|c| (c.to.clone(), c.force))
        .collect()
}

// ---------------------------------------------------------------------------
// MCDA axis weights + multi-level propagation (increment 49, digs 8/16)
// ---------------------------------------------------------------------------

/// Axis-weighted desirability of a claim across a multi-level objective tree.
///
/// This is the MCDA/MAUT scalarization from dig 16:
/// `Σ  weight(axis) · sign(force) · magnitude(force) · active(guard)`, extended
/// with the multi-level propagation of dig 8 ("a lower-level claim inherits the
/// sign of the root it is closest to along the contribution path").
///
/// For every ACTIVE contribution `claim → O` with signed force `s`
/// (`ContribForce::signed_weight`, in `[-2, +2]`):
/// - the **base term** lands on the target axis `O`:
///   `weight(O) · s`;
/// - that term then **propagates up the parent chain**. Propagation is a
///   **path-product**: the value carried into each ancestor `A` is the value
///   that reached `A`'s child, multiplied by `A`'s own weight. So with chain
///   `O → P → G` and weights `w_O, w_P, w_G`, the single edge contributes
///   `w_O·s` to `O`, `w_O·s·w_P` to `P`, and `w_O·s·w_P·w_G` to `G`. The
///   returned scalar is the sum of all these terms over all active edges.
///
/// Because the axis forest is acyclic, a single walk up the parent chain per
/// active edge is exact — no fixpoint iteration is needed (contrast the
/// status-label propagation of dig 4, which can cycle). The walk is still
/// defended with a visited-set so a malformed (cyclic) `parent` chain
/// terminates instead of looping.
///
/// Defensive contract (never panics, never loops):
/// - an edge whose target `to` is absent from `objectives` contributes
///   nothing (the whole edge is skipped — no base term, no propagation);
/// - a `parent` id absent from `objectives`, or a parent already visited on
///   this walk (a cycle), stops the upward walk at that point.
///
/// Returns `f64` because weights are real-valued. With every weight at its
/// `1.0` default and a single-level (parentless) forest, the result is the
/// plain sum of the signed forces of the active edges.
///
/// **Float-soundness contract — the result is ALWAYS finite (never `±inf`,
/// never `NaN`).** [`AxisWeight::new`] accepts any positive *finite* weight, so
/// a single multiply can still overflow (`2.0 * 1e308 = +inf`), and a
/// subsequent `+inf * 0.0` would be `NaN`. Two distinct guards keep both out of
/// the accumulator:
///
/// 1. **Per-multiply guard (inside the walk).** Right after each
///    `carried *= weight`, if `carried` is no longer finite the un-representable
///    term is **skipped** (not added) and the upward walk for that edge stops.
///    Skipping rather than saturating is deliberate: a saturated `f64::MAX`
///    would still be finite and so would sort to the *top* in [`rank_claims`],
///    rewarding the overflow; dropping the term lets the claim fall to a
///    sane low score instead. This guard also *prevents* the `inf * 0.0 = NaN`
///    case — the walk breaks on the `+inf` before any further multiply, so a
///    weight-`0.0` parent above an overflowing child is never reached.
/// 2. **Final accumulation clamp.** Summing many large-but-finite terms can
///    itself overflow to `±inf`. If `total` ends non-finite it is clamped to
///    `f64::MAX`/`f64::MIN` (sign-preserving) so a finite value always escapes.
///    This covers a *different* cause than guard 1 (accumulation, not a single
///    term) — hence both are kept.
pub fn desirability_weighted(
    claim: &ClaimId,
    statuses: &BTreeMap<ClaimId, ClaimStatus>,
    contributions: &[Contribution],
    objectives: &[Objective],
) -> f64 {
    // Index objectives by id for O(log n) ancestor lookups.
    let by_id: BTreeMap<&ObjectiveId, &Objective> = objectives.iter().map(|o| (&o.id, o)).collect();

    let mut total = 0.0_f64;
    for edge in contributions
        .iter()
        .filter(|c| &c.from == claim && c.is_active(statuses))
    {
        // Unknown target axis ⇒ skip the whole edge (no base, no propagation).
        let Some(target) = by_id.get(&edge.to) else {
            continue;
        };
        let sign = edge.force.signed_weight() as f64;

        // Path-product walk: carried = product of weights from target up to
        // (and including) the current axis, times the edge's signed force.
        let mut carried = sign;
        let mut current: Option<&&Objective> = Some(target);
        let mut visited: BTreeSet<&ObjectiveId> = BTreeSet::new();
        while let Some(axis) = current {
            // Cycle guard: stop if we have already credited this axis.
            if !visited.insert(&axis.id) {
                break;
            }
            carried *= axis.weight.get();
            // Per-multiply float-soundness guard (guard 1, see docs): a
            // non-finite product (overflow `±inf`, or a `NaN`) is dropped and
            // the chain abandoned — never folded into `total`. Breaking here
            // before the next multiply is also what makes `inf * 0.0 = NaN`
            // unreachable.
            if !carried.is_finite() {
                break;
            }
            total += carried;
            // Walk to the parent, if any and if known.
            current = match &axis.parent {
                Some(parent_id) => by_id.get(parent_id),
                None => None,
            };
        }
    }

    // Final accumulation clamp (guard 2, see docs): summing many finite terms
    // can still overflow; saturate sign-preservingly so the return is finite.
    if total.is_finite() {
        total
    } else if total > 0.0 {
        f64::MAX
    } else {
        f64::MIN
    }
}

// ---------------------------------------------------------------------------
// Validation errors
// ---------------------------------------------------------------------------

/// Validation failures for the core model.
#[derive(Debug, Clone, PartialEq)]
pub enum ValidationError {
    Empty(&'static str),
    InvalidIdentifier {
        label: &'static str,
        value: String,
        reason: &'static str,
    },
    InvalidEmail(String),
    InvalidPriorityLabel(String),
    InvalidRange(&'static str),
    InvalidConfidence(f64),
    MissingProvenance(ClaimId),
    MissingScope(ClaimId),
    MissingAssertions(ClaimId),
    DuplicateAssertionId(AssertionId),
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidationError::Empty(field) => write!(f, "{field} must not be empty"),
            ValidationError::InvalidIdentifier {
                label,
                value,
                reason,
            } => {
                write!(f, "invalid {label} identifier {value:?}: {reason}")
            }
            ValidationError::InvalidEmail(email) => write!(f, "invalid owner email: {email}"),
            ValidationError::InvalidPriorityLabel(label) => {
                write!(f, "invalid priority label: {label}")
            }
            ValidationError::InvalidRange(label) => write!(f, "invalid {label}"),
            ValidationError::InvalidConfidence(value) => {
                write!(
                    f,
                    "confidence must be finite and within [0, 1], got {value}"
                )
            }
            ValidationError::MissingProvenance(id) => {
                write!(f, "accepted hard claim {id} must have source provenance")
            }
            ValidationError::MissingScope(id) => {
                write!(f, "accepted hard claim {id} must have explicit scope")
            }
            ValidationError::MissingAssertions(id) => {
                write!(f, "accepted hard claim {id} must contain assertions")
            }
            ValidationError::DuplicateAssertionId(id) => {
                write!(f, "duplicate assertion id: {id}")
            }
        }
    }
}

impl std::error::Error for ValidationError {}

// ---------------------------------------------------------------------------
// Defeasible conflict resolution (increment 48 / DEFER-TELEO-1)
// ---------------------------------------------------------------------------

/// The ground on which one claim defeats another in a [`Conflict`].
///
/// A *defeat* is defeasible: it is the best automatic adjudication available
/// given the evidence, not an absolute truth. Each variant names the kind of
/// evidence that justified the winner.
///
/// Any new variant MUST be added to [`DefeatBasis::stable_name`] — the
/// exhaustive match there is the compile-time guard against silent wire drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefeatBasis {
    /// The winner is a regulatory claim and the loser is not. Regulatory
    /// obligations outrank ordinary requirements regardless of priority.
    Regulatory,
    /// The winner is a [`Hardness::Hard`] claim and the loser is
    /// [`Hardness::Soft`]. A hard correctness constraint defeats a soft
    /// optimization pressure even when the soft claim is more urgent.
    HarderClaim,
    /// The winner has a strictly more urgent (numerically lower)
    /// [`PriorityRank`], used only to break ties the harder tiers left open.
    HigherPriority,
    /// The winner contributes more to the active objectives (axis-weighted
    /// desirability). NOT derived by [`resolve_conflict`] in increment 48 —
    /// it needs objective axis weights that arrive in increment 49. The
    /// variant exists so callers and persisted defeats can name this basis
    /// once that machinery lands; its absence from `resolve_conflict` is
    /// intentional, not a bug.
    GreaterContribution,
    /// A human explicitly set this defeat, overriding automatic adjudication.
    /// NOT derived by [`resolve_conflict`] — there is no automatic evidence
    /// for an explicit override; it is recorded when a person decides. The
    /// variant exists for that human-set path; its absence from
    /// `resolve_conflict` is intentional, not a bug.
    ExplicitOverride,
}

impl DefeatBasis {
    /// Stable lowercase identifier suitable for fingerprints and wire formats.
    ///
    /// Unlike `Debug`, this output is a public commitment: it MUST NOT change
    /// for an existing variant.
    pub fn stable_name(&self) -> &'static str {
        match self {
            DefeatBasis::Regulatory => "regulatory",
            DefeatBasis::HarderClaim => "harder_claim",
            DefeatBasis::HigherPriority => "higher_priority",
            DefeatBasis::GreaterContribution => "greater_contribution",
            DefeatBasis::ExplicitOverride => "explicit_override",
        }
    }
}

/// A defeasible adjudication: `winner` defeats the claims in `losers` on the
/// named `basis`.
///
/// A single conflict can involve N≥3 claims where the winner defeats SEVERAL
/// losers at once. `losers` records the COMPLETE defeated set so a downstream
/// store can supersede each one, and a renderer can print each one.
///
/// Invariants (a `Defeat` only exists for a `Resolution::Resolved`, i.e. when a
/// decisive tier found a winner against a non-empty field):
/// - `losers` is the set of all involved claims (the resolvable
///   `conflict.claims`) except the winner, in stable `conflict.claims` order,
///   deduped (every winner occurrence and any repeated id removed).
/// - `losers` is **never empty**: a `Defeat` always has at least one.
/// - There is no single "primary" defeated claim (issue #174): every reader
///   uses `losers`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Defeat {
    pub winner: ClaimId,
    /// The COMPLETE set of defeated claims (all involved claims except the
    /// winner, in stable `conflict.claims` order, deduped). Never empty.
    /// Deterministic — the store relies on this ordering to supersede each.
    pub losers: Vec<ClaimId>,
    /// Per-loser elimination basis, index-aligned with `losers` (TELEO-19).
    ///
    /// `basis` names the ground on which the WINNER prevailed; but in a
    /// narrowing tournament different losers can fall out at different tiers,
    /// so each loser carries the basis of the tier that eliminated *it*. A
    /// loser pruned in the regulatory tier records [`DefeatBasis::Regulatory`]
    /// even when the winner ultimately prevailed on, say,
    /// [`DefeatBasis::HarderClaim`]. Losers eliminated *at* the deciding tier
    /// carry `basis`. Always the same length as `losers`.
    pub loser_bases: Vec<DefeatBasis>,
    pub basis: DefeatBasis,
}

impl Defeat {
    /// The basis on which the defeated claim `claim` was eliminated, or
    /// `None` if the id is not one of this defeat's losers. See
    /// [`Defeat::loser_bases`].
    pub fn loser_basis(&self, claim: &ClaimId) -> Option<DefeatBasis> {
        self.losers
            .iter()
            .position(|l| l == claim)
            .and_then(|i| self.loser_bases.get(i).copied())
    }
}

/// Outcome of attempting to resolve a [`Conflict`] automatically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// An automatic winner was found; the [`Defeat`] names it and the basis.
    Resolved(Defeat),
    /// No automatic basis decided the conflict — route to these humans.
    Escalate(Vec<OwnerRef>),
}

/// Build the escalation owner set for a conflict: the involved claims' owners
/// (in `conflict.claims` order, deduped, first-seen wins) unioned with
/// `conflict.decision_required_from`. `OwnerRef` is not `Ord`, so dedup is
/// insertion-order Vec membership rather than a `BTreeSet`.
fn escalation_owners(conflict: &Conflict, claims: &BTreeMap<ClaimId, Claim>) -> Vec<OwnerRef> {
    let mut owners: Vec<OwnerRef> = Vec::new();
    let push = |owner: &OwnerRef, owners: &mut Vec<OwnerRef>| {
        if !owners.iter().any(|existing| existing == owner) {
            owners.push(owner.clone());
        }
    };
    for claim_id in &conflict.claims {
        if let Some(claim) = claims.get(claim_id) {
            push(&claim.owner, &mut owners);
        }
    }
    for owner in &conflict.decision_required_from {
        push(owner, &mut owners);
    }
    owners
}

/// Resolve a [`Conflict`] defeasibly: derive the unique maximal claim among
/// `conflict.claims` by a STRICT, narrowing precedence, or escalate.
///
/// The tiers form an elimination tournament — **each tier narrows the
/// candidate set the next tier operates on**, rather than scanning all claims
/// independently:
///
/// 1. **Regulatory** — if any candidate is [`ClaimKind::Regulatory`], narrow
///    the candidate set to the regulatory claims. If exactly one regulatory
///    claim exists it wins with basis [`DefeatBasis::Regulatory`]; if several,
///    the lower tiers break the tie *among them*.
/// 2. **HarderClaim** — among the surviving candidates, if any is
///    [`Hardness::Hard`], narrow to the hard ones. A unique hard claim wins
///    with basis [`DefeatBasis::HarderClaim`].
/// 3. **HigherPriority** — among the survivors, the unique numerically-lowest
///    [`PriorityRank`] wins with basis [`DefeatBasis::HigherPriority`].
/// 4. Otherwise escalate to [`escalation_owners`].
///
/// Because the harder tiers run *before* priority and they prune the candidate
/// set, a high-priority Soft claim can **never** defeat a Regulatory or Hard
/// claim — the Soft claim is eliminated in tier 1 or 2 before priority is ever
/// consulted (dig 40 lexicographic-safety invariant). A P0 Soft claim loses to
/// a P3 Hard claim.
///
/// [`DefeatBasis::GreaterContribution`] and [`DefeatBasis::ExplicitOverride`]
/// are intentionally NOT derived here: the former needs objective axis weights
/// (increment 49) and the latter is human-set, not automatically evidenced.
/// Their absence from this function is deliberate.
///
/// Defensive: a conflict referencing fewer than two resolvable claims, or any
/// referenced claim missing from `claims`, yields [`Resolution::Escalate`].
/// Never panics on missing ids or empty `claims`.
pub fn resolve_conflict(conflict: &Conflict, claims: &BTreeMap<ClaimId, Claim>) -> Resolution {
    // Resolve every referenced id. Any missing id means we cannot safely
    // auto-decide — escalate (still naming whichever owners we can identify).
    let mut candidates: Vec<&Claim> = Vec::with_capacity(conflict.claims.len());
    for claim_id in &conflict.claims {
        match claims.get(claim_id) {
            Some(claim) => candidates.push(claim),
            None => return Resolution::Escalate(escalation_owners(conflict, claims)),
        }
    }

    // Need at least two distinct claims to have something to adjudicate.
    if candidates.len() < 2 {
        return Resolution::Escalate(escalation_owners(conflict, claims));
    }

    // Capture the FULL pre-narrowing candidate set before the tiers reassign
    // `candidates`. `losers` (the complete defeated set) is derived from this,
    // not from the narrowed deciding `field`, so every involved non-winner is
    // recorded even when a tier prunes it out before the decision.
    let involved = candidates.clone();

    // Per-loser elimination basis: as each narrowing tier prunes claims OUT of
    // the surviving field, record the basis on which they were eliminated so
    // `resolved` can tag every loser with the tier that actually defeated it
    // (TELEO-19), not merely the winner's deciding basis.
    let mut pruned: Vec<(ClaimId, DefeatBasis)> = Vec::new();

    // Tier 1 — Regulatory narrows the field if any candidate is regulatory.
    let regulatory: Vec<&Claim> = candidates
        .iter()
        .copied()
        .filter(|c| c.kind == ClaimKind::Regulatory)
        .collect();
    if regulatory.len() == 1 {
        return resolved(regulatory[0], &involved, DefeatBasis::Regulatory, &pruned);
    }
    if !regulatory.is_empty() {
        // Two or more regulatory claims: the lower tiers tie-break among them.
        // The non-regulatory candidates are eliminated here on Regulatory grounds.
        for c in &candidates {
            if c.kind != ClaimKind::Regulatory {
                pruned.push((c.id.clone(), DefeatBasis::Regulatory));
            }
        }
        candidates = regulatory;
    }

    // Tier 2 — HarderClaim narrows the survivors if any is Hard.
    let hard: Vec<&Claim> = candidates
        .iter()
        .copied()
        .filter(|c| c.hardness == Hardness::Hard)
        .collect();
    if hard.len() == 1 {
        return resolved(hard[0], &involved, DefeatBasis::HarderClaim, &pruned);
    }
    if !hard.is_empty() {
        // The soft survivors are eliminated here on HarderClaim grounds.
        for c in &candidates {
            if c.hardness != Hardness::Hard {
                pruned.push((c.id.clone(), DefeatBasis::HarderClaim));
            }
        }
        candidates = hard;
    }

    // Tier 3 — HigherPriority: unique numerically-lowest rank among survivors.
    let min_rank = candidates
        .iter()
        .map(|c| c.priority)
        .min()
        .expect("candidate set is non-empty here");
    let top: Vec<&Claim> = candidates
        .iter()
        .copied()
        .filter(|c| c.priority == min_rank)
        .collect();
    if top.len() == 1 {
        return resolved(top[0], &involved, DefeatBasis::HigherPriority, &pruned);
    }

    // Tier 4 — no automatic basis decided it.
    Resolution::Escalate(escalation_owners(conflict, claims))
}

/// Construct a `Resolved` defeat for `winner`.
///
/// - `involved` is the FULL, pre-narrowing candidate set (the resolvable
///   `conflict.claims`, in stable order). `losers` is built from it: every
///   involved claim that is not the winner, deduped (all winner occurrences and
///   any repeated id removed). `losers` is never empty (a decisive
///   tier implies ≥2 involved claims, one of which is the winner).
fn resolved(
    winner: &Claim,
    involved: &[&Claim],
    basis: DefeatBasis,
    pruned: &[(ClaimId, DefeatBasis)],
) -> Resolution {
    let mut losers: Vec<ClaimId> = Vec::with_capacity(involved.len());
    let mut loser_bases: Vec<DefeatBasis> = Vec::with_capacity(involved.len());
    for c in involved {
        if c.id != winner.id && !losers.contains(&c.id) {
            // A loser eliminated at an earlier (narrowing) tier carries that
            // tier's basis; a loser that survived to the deciding tier carries
            // the deciding `basis` (TELEO-19).
            let b = pruned
                .iter()
                .find(|(id, _)| *id == c.id)
                .map(|(_, b)| *b)
                .unwrap_or(basis);
            losers.push(c.id.clone());
            loser_bases.push(b);
        }
    }
    debug_assert!(
        !losers.is_empty(),
        "a Resolved defeat always has at least one loser"
    );
    debug_assert!(
        losers.len() == loser_bases.len(),
        "loser_bases must be index-aligned with losers"
    );
    Resolution::Resolved(Defeat {
        winner: winner.id.clone(),
        losers,
        loser_bases,
        basis,
    })
}

// ---------------------------------------------------------------------------
// Weighted resolution + constraint/objective separation (inc 49, digs 15/18/41/48)
// ---------------------------------------------------------------------------

/// Relative epsilon band for the anti-Goodhart Pareto guard in the
/// GreaterContribution tier of [`resolve_conflict_weighted`] (DEFER-TELEO-15,
/// dig 43).
///
/// Two weighted-desirability magnitudes are considered "too close to call" when
/// they sit within this *relative* band of each other:
/// `(top_mag - runner_up_mag) <= PARETO_REL_EPSILON * top_mag` (with
/// `top_mag > 0`). The band is relative (a fraction of the top magnitude), not
/// absolute, so it scales correctly across the wide dynamic range of weighted
/// scores. `1e-6` means "within one part per million" — a difference this small
/// across *incommensurable* axes is treated as a non-difference rather than a
/// rankable signal, so the resolver escalates instead of pretending it ranked
/// values that are not on the same scale.
pub const PARETO_REL_EPSILON: f64 = 1e-6;

/// Resolve a [`Conflict`] with the same strict precedence as
/// [`resolve_conflict`], plus one new tie-break tier that uses axis-weighted
/// desirability (dig 15/48 [`DefeatBasis::GreaterContribution`]).
///
/// The tiers are byte-for-byte the same as [`resolve_conflict`] — Regulatory →
/// HarderClaim → HigherPriority, each NARROWING the candidate set — because
/// that function is intentionally left unchanged (this is a NEW, additive
/// function, not a refactor of it). The difference is what happens when the
/// priority tier leaves more than one survivor:
///
/// - **GreaterContribution (new tier 4)** — among the priority-tied survivors,
///   compute [`desirability_weighted`] **under the supplied `statuses`** and
///   compare by **magnitude** (absolute value). If exactly one survivor has
///   the strictly-largest magnitude it wins with basis
///   [`DefeatBasis::GreaterContribution`]. (Magnitude, not signed value,
///   because a claim that strongly *hurts* the weighted axes is as decisive a
///   contributor as one that strongly helps — the conflict is adjudicated by
///   who moves the axes most, and the sign is recorded elsewhere by the
///   contribution graph.) Because the scoring threads the real `statuses`, a
///   contribution that is *guarded inactive* in the current context counts as
///   zero in the tie-break — a muted edge cannot decide the conflict.
/// - **Escalate (tier 5)** — still tied (two survivors share the max
///   magnitude, or all magnitudes are equal) ⇒ [`escalation_owners`].
///
/// Because the harder tiers run first and prune the field, a Soft claim can
/// never reach this tier against a Hard/Regulatory one — the new tier only
/// ever ranks claims the earlier tiers could not separate (dig 40
/// lexicographic safety is preserved).
///
/// Defensive: identical to [`resolve_conflict`] — missing ids or fewer than
/// two resolvable claims ⇒ [`Resolution::Escalate`]. Never panics.
pub fn resolve_conflict_weighted(
    conflict: &Conflict,
    claims: &BTreeMap<ClaimId, Claim>,
    statuses: &BTreeMap<ClaimId, ClaimStatus>,
    contributions: &[Contribution],
    objectives: &[Objective],
) -> Resolution {
    let mut candidates: Vec<&Claim> = Vec::with_capacity(conflict.claims.len());
    for claim_id in &conflict.claims {
        match claims.get(claim_id) {
            Some(claim) => candidates.push(claim),
            None => return Resolution::Escalate(escalation_owners(conflict, claims)),
        }
    }

    if candidates.len() < 2 {
        return Resolution::Escalate(escalation_owners(conflict, claims));
    }

    // Full pre-narrowing candidate set — source of `losers` (see resolve_conflict).
    let involved = candidates.clone();

    // Per-loser elimination basis — see `resolve_conflict` (TELEO-19).
    let mut pruned: Vec<(ClaimId, DefeatBasis)> = Vec::new();

    // Tier 1 — Regulatory.
    let regulatory: Vec<&Claim> = candidates
        .iter()
        .copied()
        .filter(|c| c.kind == ClaimKind::Regulatory)
        .collect();
    if regulatory.len() == 1 {
        return resolved(regulatory[0], &involved, DefeatBasis::Regulatory, &pruned);
    }
    if !regulatory.is_empty() {
        for c in &candidates {
            if c.kind != ClaimKind::Regulatory {
                pruned.push((c.id.clone(), DefeatBasis::Regulatory));
            }
        }
        candidates = regulatory;
    }

    // Tier 2 — HarderClaim.
    let hard: Vec<&Claim> = candidates
        .iter()
        .copied()
        .filter(|c| c.hardness == Hardness::Hard)
        .collect();
    if hard.len() == 1 {
        return resolved(hard[0], &involved, DefeatBasis::HarderClaim, &pruned);
    }
    if !hard.is_empty() {
        for c in &candidates {
            if c.hardness != Hardness::Hard {
                pruned.push((c.id.clone(), DefeatBasis::HarderClaim));
            }
        }
        candidates = hard;
    }

    // Tier 3 — HigherPriority.
    let min_rank = candidates
        .iter()
        .map(|c| c.priority)
        .min()
        .expect("candidate set is non-empty here");
    let top: Vec<&Claim> = candidates
        .iter()
        .copied()
        .filter(|c| c.priority == min_rank)
        .collect();
    if top.len() == 1 {
        return resolved(top[0], &involved, DefeatBasis::HigherPriority, &pruned);
    }
    // The priority tier did not decide, but it DOES eliminate every survivor
    // whose rank is worse than the minimum — those losers fall here on
    // HigherPriority grounds before the GreaterContribution tie-break runs.
    for c in &candidates {
        if c.priority != min_rank {
            pruned.push((c.id.clone(), DefeatBasis::HigherPriority));
        }
    }

    // Tier 4 — GreaterContribution (NEW): among the priority-tied survivors,
    // the unique strictly-largest weighted-desirability magnitude wins.
    // Comparisons use `total_cmp` (a total order) rather than raw `f64` `>`/`==`
    // so intent is explicit and the strict-greater / exact-tie split stays
    // NaN-safe; `desirability_weighted` already guarantees finite magnitudes.
    //
    // Score every survivor once under the REAL status map so guarded
    // contributions that are inactive in the current context contribute
    // nothing — a muted edge must not sway the tie-break (the empty-map bug
    // this fixes).
    let mags: Vec<f64> = top
        .iter()
        .map(|c| desirability_weighted(&c.id, statuses, contributions, objectives).abs())
        .collect();

    let mut best_idx: Option<usize> = None;
    let mut best_mag = f64::NEG_INFINITY;
    let mut unique = false;
    for (i, &mag) in mags.iter().enumerate() {
        match mag.total_cmp(&best_mag) {
            std::cmp::Ordering::Greater => {
                best_mag = mag;
                best_idx = Some(i);
                unique = true;
            }
            std::cmp::Ordering::Equal => {
                unique = false;
            }
            std::cmp::Ordering::Less => {}
        }
    }
    if unique {
        if let Some(top_idx) = best_idx {
            // Anti-Goodhart Pareto / epsilon guard (DEFER-TELEO-15, dig 43):
            // a unique strict-max magnitude is NOT automatically a legitimate
            // winner. If the runner-up sits within the relative epsilon band of
            // the top AND the two candidates contribute to DIFFERENT objective
            // axes, the comparison is across *incommensurable* values and too
            // close to call — escalate instead of forcing a winner.
            //
            // The runner-up is the largest magnitude among the non-top
            // survivors (NEG_INFINITY if `top` has exactly one survivor, which
            // never happens here — tier 3 already returned on a singleton).
            let runner_up_mag = mags
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != top_idx)
                .map(|(_, &m)| m)
                .fold(f64::NEG_INFINITY, f64::max);

            // "different objectives" = the two candidates' sets of ACTIVE target
            // ObjectiveIds (from `explain` under the same statuses) are not
            // identical. Set-identity is the conservative anti-Goodhart reading:
            // any divergence in which axes are touched ⇒ incommensurable ⇒
            // escalate. (A single shared objective makes the magnitude
            // comparison commensurable and legitimate, so we keep resolving.)
            let active_objectives = |c: &Claim| -> BTreeSet<ObjectiveId> {
                explain(&c.id, statuses, contributions)
                    .into_iter()
                    .map(|(o, _force)| o)
                    .collect()
            };

            // The runner-up *candidate* (by index) for the objective-set
            // comparison: the first survivor (stable order) that attains
            // `runner_up_mag` and is not the top. Deterministic on 3+ ties.
            let runner_up_idx = mags
                .iter()
                .enumerate()
                .find(|(i, &m)| *i != top_idx && m.total_cmp(&runner_up_mag).is_eq())
                .map(|(i, _)| i);

            let near_equal = best_mag > 0.0
                && runner_up_mag.is_finite()
                && (best_mag - runner_up_mag) <= PARETO_REL_EPSILON * best_mag;

            let cross_objective = match runner_up_idx {
                Some(ru) => active_objectives(top[top_idx]) != active_objectives(top[ru]),
                None => false,
            };

            if near_equal && cross_objective {
                // Too close to call across incommensurable axes ⇒ escalate.
                return Resolution::Escalate(escalation_owners(conflict, claims));
            }

            return resolved(
                top[top_idx],
                &involved,
                DefeatBasis::GreaterContribution,
                &pruned,
            );
        }
    }

    // Tier 5 — no automatic basis decided it.
    Resolution::Escalate(escalation_owners(conflict, claims))
}

/// A claim set partitioned by the constraint/objective wall (digs 18, 41).
///
/// - `constraints`: the hard must-satisfy claims, in input order. They are
///   NOT scored and carry no MCDA value.
/// - `optimized`: the soft, optimizable claims paired with their
///   [`desirability_weighted`], sorted best-first.
#[derive(Debug, Clone, PartialEq)]
pub struct RankedClaims {
    /// Hard / Regulatory claims — boolean must-satisfy, never MCDA-scored.
    pub constraints: Vec<ClaimId>,
    /// Soft, non-Regulatory claims with their weighted desirability, DESC.
    pub optimized: Vec<(ClaimId, f64)>,
}

/// Partition claims into the **constraint tier** and the **optimization tier**,
/// the load-bearing wall of dig 41.
///
/// The partition is total and complementary — every claim lands in exactly one
/// tier:
/// - **constraints** = claims that are [`Hardness::Hard`] **OR**
///   [`ClaimKind::Regulatory`]. These are boolean must-satisfy obligations,
///   not goals; they are listed first, in input order, and are **never**
///   scored by MCDA.
/// - **optimized** = the remaining claims (Soft **and** non-Regulatory), each
///   paired with its [`desirability_weighted`], sorted DESC by score with ties
///   broken by `ClaimId` ascending for determinism.
///
/// INVARIANT (dig 41 — the wall): no weighted desirability, however large, can
/// move a Soft claim into the constraint tier or above it. The tiers are
/// **lexicographic**: correctness and compliance (constraints) come first as a
/// boolean gate; optimization (the weighted sum) only ever orders what is left.
/// A Soft claim with astronomically high desirability and a Hard claim with
/// zero contributions still land on opposite sides of the wall — economy can
/// never override correctness. This is why the optimizer is forbidden from
/// even *seeing* the constraints as scorable: they are partitioned out before
/// any score is computed.
pub fn rank_claims(
    claims: &[Claim],
    statuses: &BTreeMap<ClaimId, ClaimStatus>,
    contributions: &[Contribution],
    objectives: &[Objective],
) -> RankedClaims {
    let mut constraints: Vec<ClaimId> = Vec::new();
    let mut optimized: Vec<(ClaimId, f64)> = Vec::new();

    for claim in claims {
        let is_constraint = claim.hardness == Hardness::Hard || claim.kind == ClaimKind::Regulatory;
        if is_constraint {
            constraints.push(claim.id.clone());
        } else {
            let score = desirability_weighted(&claim.id, statuses, contributions, objectives);
            optimized.push((claim.id.clone(), score));
        }
    }

    // Sort DESC by score; break ties by ClaimId ascending so the order is
    // deterministic.
    //
    // NaN-safety in the WORST-RANK direction (property b): `desirability_weighted`
    // already guarantees finite scores, but `total_cmp` orders `NaN` as the
    // LARGEST f64 — so a (defensively-still-possible) non-finite or NaN score
    // would sort to rank 1 in a naive DESC `total_cmp`, putting a garbage claim
    // on top. Guard explicitly: any non-finite score is forced LAST regardless
    // of the other side, and only finite-vs-finite falls through to `total_cmp`.
    optimized.sort_by(|a, b| {
        match (a.1.is_finite(), b.1.is_finite()) {
            (true, false) => std::cmp::Ordering::Less, // finite a outranks non-finite b
            (false, true) => std::cmp::Ordering::Greater, // non-finite a sinks below finite b
            // both finite (the normal path) or both non-finite: DESC by score…
            _ => b.1.total_cmp(&a.1),
        }
        // …then ClaimId ascending for a deterministic tie-break.
        .then_with(|| a.0.cmp(&b.0))
    });

    RankedClaims {
        constraints,
        optimized,
    }
}

/// SHA-256 with no external crate: digests of proposals, overlays and quote hashes.
/// The module keeps the name `code` from the code-profile library removed in #312.
pub mod code {
    /// SHA-256, without an external crate or a lossy/non-cryptographic source identity.
    pub fn sha256(bytes: &[u8]) -> String {
        let mut hash = Sha256::new();
        hash.update(bytes);
        hash.finish()
    }

    /// Stream a trusted tool executable without allocating a binary-sized buffer.
    pub fn sha256_reader(mut reader: impl std::io::Read) -> std::io::Result<String> {
        let mut hash = Sha256::new();
        let mut buffer = [0_u8; 8192];
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                return Ok(hash.finish());
            }
            hash.update(&buffer[..count]);
        }
    }

    /// Domain-separated, length-delimited composition; concatenation ambiguities
    /// must not let a path/content boundary change preserve a bundle identity.
    pub fn sha256_parts(parts: &[&[u8]]) -> String {
        let mut hash = Sha256::new();
        for part in parts {
            hash.update(&(part.len() as u64).to_be_bytes());
            hash.update(part);
        }
        hash.finish()
    }

    /// The raw SHA-256 digest of the parts, concatenated with no delimiter.
    /// For the keyed constructions of `intent`, which hash digest bytes again.
    pub(crate) fn sha256_concat(parts: &[&[u8]]) -> [u8; 32] {
        let mut hash = Sha256::new();
        for part in parts {
            hash.update(part);
        }
        hash.finish_bytes()
    }

    struct Sha256 {
        state: [u32; 8],
        block: [u8; 64],
        used: usize,
        bytes: u64,
    }

    impl Sha256 {
        fn new() -> Self {
            Self {
                state: [
                    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
                    0x1f83d9ab, 0x5be0cd19,
                ],
                block: [0; 64],
                used: 0,
                bytes: 0,
            }
        }
        fn update(&mut self, mut input: &[u8]) {
            self.bytes = self.bytes.wrapping_add(input.len() as u64);
            while !input.is_empty() {
                let take = (64 - self.used).min(input.len());
                self.block[self.used..self.used + take].copy_from_slice(&input[..take]);
                self.used += take;
                input = &input[take..];
                if self.used == 64 {
                    self.compress();
                    self.used = 0;
                }
            }
        }
        fn compress(&mut self) {
            const K: [u32; 64] = [
                0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
                0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
                0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
                0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
                0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
                0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
                0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
                0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
                0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
                0xc67178f2,
            ];
            let mut words = [0_u32; 64];
            for (word, bytes) in words.iter_mut().zip(self.block.chunks_exact(4)) {
                *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            }
            for i in 16..64 {
                let a = words[i - 15];
                let b = words[i - 2];
                let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
                let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
                words[i] = words[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(words[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let choose = (e & f) ^ (!e & g);
                let t1 = h
                    .wrapping_add(s1)
                    .wrapping_add(choose)
                    .wrapping_add(K[i])
                    .wrapping_add(words[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let majority = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(majority);
                h = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            for (state, value) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
                *state = state.wrapping_add(value);
            }
        }
        fn finish(self) -> String {
            use std::fmt::Write;
            let mut result = String::with_capacity(64);
            for byte in self.finish_bytes() {
                write!(result, "{byte:02x}").expect("formatting into String cannot fail");
            }
            result
        }
        fn finish_bytes(mut self) -> [u8; 32] {
            let bits = self.bytes.wrapping_mul(8);
            self.block[self.used] = 0x80;
            self.used += 1;
            if self.used > 56 {
                self.block[self.used..].fill(0);
                self.compress();
                self.used = 0;
            }
            self.block[self.used..56].fill(0);
            self.block[56..].copy_from_slice(&bits.to_be_bytes());
            self.compress();
            let mut digest = [0_u8; 32];
            for (bytes, word) in digest.chunks_exact_mut(4).zip(self.state) {
                bytes.copy_from_slice(&word.to_be_bytes());
            }
            digest
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn sha256_standard_vectors_and_boundary_padding() {
            assert_eq!(
                sha256(b""),
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
            );
            assert_eq!(
                sha256(b"abc"),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            );
            assert_eq!(
                sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
            );
            assert_eq!(
                sha256(&vec![b'a'; 1_000_000]),
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
            );
        }

        #[test]
        fn sha256_parts_preserves_component_boundaries() {
            assert_ne!(sha256_parts(&[b"ab", b"c"]), sha256_parts(&[b"a", b"bc"]));
            assert_ne!(sha256_parts(&[b""]), sha256_parts(&[]));
        }
    }
}

/// Quote hashes of the intent layer: a source cites a statement by a hash of
/// the quoted words, never by the words themselves.
///
/// Hash the raw markdown body of the quote, not a rendered form of it. The body
/// is normalized first ([`normalize_quote`]), so an edit of line endings or of
/// spacing alone keeps the hash. A public quote is `sha256:<hex>`; a private
/// quote is `hmac:<kid>:<hex>`, an HMAC-SHA256 keyed with a secret salt whose id
/// is [`salt_kid`]. The legacy form `hmac:<hex>` is read and never written.
///
/// This module computes and compares; it reads no file and knows no CLI. The
/// verdict of [`verify_quote`] carries its text and its exit code so that a
/// caller does not derive them again.
pub mod intent {
    use std::fmt;
    use std::fmt::Write as _;

    /// Bytes hashed before the salt to make its id. See [`salt_kid`].
    const SALT_ID_DOMAIN: &[u8] = b"raki-salt-id";
    /// Block size of SHA-256 in bytes (RFC 2104 `B`).
    const BLOCK: usize = 64;
    const DIGEST_HEX: usize = 64;
    const KID_HEX: usize = 8;

    /// The text of a quote that is hashed.
    ///
    /// CRLF and a lone CR become LF, each line is trimmed, every run of
    /// whitespace inside a line becomes one space, and blank lines at both ends
    /// are dropped. A blank line between two lines of text stays.
    #[must_use]
    pub fn normalize_quote(text: &str) -> String {
        let unix = text.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<String> = unix
            .split('\n')
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        let start = lines.iter().position(|line| !line.is_empty());
        let end = lines.iter().rposition(|line| !line.is_empty());
        match (start, end) {
            (Some(start), Some(end)) => lines[start..=end].join("\n"),
            _ => String::new(),
        }
    }

    /// HMAC-SHA256 (RFC 2104) as 64 lowercase hex digits.
    #[must_use]
    pub fn hmac_sha256(key: &[u8], message: &[u8]) -> String {
        let mut block = [0_u8; BLOCK];
        if key.len() > BLOCK {
            block[..32].copy_from_slice(&super::code::sha256_concat(&[key]));
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let inner_pad = block.map(|byte| byte ^ 0x36);
        let outer_pad = block.map(|byte| byte ^ 0x5c);
        let inner = super::code::sha256_concat(&[&inner_pad, message]);
        hex(&super::code::sha256_concat(&[&outer_pad, &inner]))
    }

    /// The id of a salt: the first 8 hex digits of SHA-256 over `raki-salt-id`
    /// followed directly by the salt bytes.
    #[must_use]
    pub fn salt_kid(salt: &[u8]) -> String {
        let mut kid = hex(&super::code::sha256_concat(&[SALT_ID_DOMAIN, salt]));
        kid.truncate(KID_HEX);
        kid
    }

    /// The hash of a quote, over its normalized text: `sha256:<hex>` with no
    /// salt (a public quote), `hmac:<kid>:<hex>` with one (a private quote).
    #[must_use]
    pub fn quote_hash(text: &str, salt: Option<&[u8]>) -> String {
        let normalized = normalize_quote(text);
        match salt {
            None => format!("sha256:{}", super::code::sha256(normalized.as_bytes())),
            Some(salt) => format!(
                "hmac:{}:{}",
                salt_kid(salt),
                hmac_sha256(salt, normalized.as_bytes())
            ),
        }
    }

    /// What comparing a recorded quote hash with a quote says.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum QuoteVerdict {
        /// The hash of the quote equals the recorded one.
        Verified,
        /// The hash could be computed with the right key and differs.
        Tampered,
        /// `hmac:<kid>:<hex>` and no salt on hand has that kid.
        SaltAbsent { kid: String },
        /// Legacy `hmac:<hex>` and no legacy salt was given.
        LegacySaltAbsent,
        /// Legacy `hmac:<hex>` and the legacy salt gives another MAC. Without a
        /// kid a wrong salt and a changed quote cannot be told apart.
        LegacyMismatch,
    }

    impl QuoteVerdict {
        /// The process exit code of this verdict: 2 for `tampered`, 0 for
        /// `verified` and for every `unverifiable`.
        #[must_use]
        pub const fn exit_code(&self) -> u8 {
            match self {
                Self::Tampered => 2,
                Self::Verified
                | Self::SaltAbsent { .. }
                | Self::LegacySaltAbsent
                | Self::LegacyMismatch => 0,
            }
        }

        /// True for every `unverifiable (...)` verdict.
        #[must_use]
        pub const fn is_unverifiable(&self) -> bool {
            matches!(
                self,
                Self::SaltAbsent { .. } | Self::LegacySaltAbsent | Self::LegacyMismatch
            )
        }
    }

    impl fmt::Display for QuoteVerdict {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Verified => f.write_str("verified"),
                Self::Tampered => f.write_str("tampered"),
                Self::SaltAbsent { kid } => write!(f, "unverifiable (salt {kid} not present)"),
                Self::LegacySaltAbsent => f.write_str("unverifiable (legacy salt not present)"),
                Self::LegacyMismatch => {
                    f.write_str("unverifiable (legacy hash does not match the legacy salt)")
                }
            }
        }
    }

    /// A recorded value that is none of the three quote-hash forms.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct MalformedQuoteHash {
        pub value: String,
    }

    impl fmt::Display for MalformedQuoteHash {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "malformed quote hash `{}`: expected `sha256:<64 hex>`, `hmac:<8 hex>:<64 hex>` \
                 or `hmac:<64 hex>`, hex digits lowercase",
                self.value
            )
        }
    }

    impl std::error::Error for MalformedQuoteHash {}

    /// Compare a recorded quote hash with the quote.
    ///
    /// `salts` are the salts on hand; the one of a `hmac:<kid>:<hex>` is found
    /// by its kid ([`salt_kid`]). `legacy_salt` is used for a legacy
    /// `hmac:<hex>` only.
    ///
    /// A salt that is absent never gives `tampered`: the verdict is then
    /// `unverifiable (salt <kid> not present)`, whatever the quote is.
    ///
    /// # Errors
    ///
    /// [`MalformedQuoteHash`] when `recorded` is none of the three forms. Such
    /// a value is never `verified`.
    pub fn verify_quote(
        recorded: &str,
        text: &str,
        salts: &[&[u8]],
        legacy_salt: Option<&[u8]>,
    ) -> Result<QuoteVerdict, MalformedQuoteHash> {
        let malformed = || MalformedQuoteHash {
            value: recorded.to_owned(),
        };
        let normalized = normalize_quote(text);
        if let Some(digest) = recorded.strip_prefix("sha256:") {
            if !is_lower_hex(digest, DIGEST_HEX) {
                return Err(malformed());
            }
            let actual = super::code::sha256(normalized.as_bytes());
            return Ok(verdict_of(same_digest(&actual, digest)));
        }
        let rest = recorded.strip_prefix("hmac:").ok_or_else(malformed)?;
        let Some((kid, mac)) = rest.split_once(':') else {
            if !is_lower_hex(rest, DIGEST_HEX) {
                return Err(malformed());
            }
            let Some(salt) = legacy_salt else {
                return Ok(QuoteVerdict::LegacySaltAbsent);
            };
            let actual = hmac_sha256(salt, normalized.as_bytes());
            return Ok(if same_digest(&actual, rest) {
                QuoteVerdict::Verified
            } else {
                QuoteVerdict::LegacyMismatch
            });
        };
        if !is_lower_hex(kid, KID_HEX) || !is_lower_hex(mac, DIGEST_HEX) {
            return Err(malformed());
        }
        // Two salts can share an 8-digit kid: the quote is tampered only if
        // none of them gives the recorded MAC.
        let mut known = false;
        let mut matched = false;
        for salt in salts.iter().filter(|salt| salt_kid(salt) == kid) {
            known = true;
            matched |= same_digest(&hmac_sha256(salt, normalized.as_bytes()), mac);
        }
        if known {
            Ok(verdict_of(matched))
        } else {
            Ok(QuoteVerdict::SaltAbsent {
                kid: kid.to_owned(),
            })
        }
    }

    const fn verdict_of(matched: bool) -> QuoteVerdict {
        if matched {
            QuoteVerdict::Verified
        } else {
            QuoteVerdict::Tampered
        }
    }

    fn is_lower_hex(value: &str, len: usize) -> bool {
        value.len() == len
            && value
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }

    /// Equality of two hex digests that does not stop at the first differing
    /// byte, so the time taken does not tell how long a common prefix is.
    fn same_digest(left: &str, right: &str) -> bool {
        left.len() == right.len()
            && left
                .bytes()
                .zip(right.bytes())
                .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
                == 0
    }

    fn hex(bytes: &[u8]) -> String {
        let mut result = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            write!(result, "{byte:02x}").expect("formatting into String cannot fail");
        }
        result
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const QUOTE: &str = "We ship on Friday.\nNo later.";
        const SALT: &[u8] = b"fixed-salt";
        const OTHER_SALT: &[u8] = b"other-salt";

        fn parts(hash: &str) -> (&str, &str) {
            let rest = hash.strip_prefix("hmac:").expect("keyed form");
            rest.split_once(':').expect("kid and mac")
        }

        #[test]
        fn normalize_quote_unifies_line_endings_and_spacing() {
            assert_eq!(
                normalize_quote("\r\n\n  We   ship\ton Friday. \r\rNo later.\n \n\n"),
                "We ship on Friday.\n\nNo later."
            );
            assert_eq!(normalize_quote(" \r\n\t\n"), "");
            assert_eq!(normalize_quote(QUOTE), QUOTE);
        }

        #[test]
        fn crlf_only_and_whitespace_only_edits_keep_the_quote_hash() {
            let crlf = "We ship on Friday.\r\nNo later.";
            let lone_cr = "We ship on Friday.\rNo later.";
            let spaced = "\n  We  ship on   Friday.  \n\tNo later.\t\n\n\n";
            for salt in [None, Some(SALT)] {
                let base = quote_hash(QUOTE, salt);
                assert_eq!(quote_hash(crlf, salt), base);
                assert_eq!(quote_hash(lone_cr, salt), base);
                assert_eq!(quote_hash(spaced, salt), base);
                let reworded = quote_hash("We ship on Monday.\nNo later.", salt);
                assert_ne!(reworded, base);
            }
        }

        #[test]
        fn hmac_sha256_matches_rfc_4231_vectors() {
            // Test case 1.
            assert_eq!(
                hmac_sha256(&[0x0b; 20], b"Hi There"),
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
            );
            // Test case 2.
            assert_eq!(
                hmac_sha256(b"Jefe", b"what do ya want for nothing?"),
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
            );
            // Test case 6: a key longer than the block is hashed first.
            assert_eq!(
                hmac_sha256(
                    &[0xaa; 131],
                    b"Test Using Larger Than Block-Size Key - Hash Key First"
                ),
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
            );
        }

        #[test]
        fn salt_kid_is_first_8_hex_of_sha256_of_domain_then_salt() {
            // sha256("raki-salt-idfixed-salt") = fd282cad9cee4a11...
            assert_eq!(salt_kid(SALT), "fd282cad");
            assert_eq!(
                salt_kid(SALT),
                crate::code::sha256(b"raki-salt-idfixed-salt")[..8]
            );
            assert_eq!(salt_kid(OTHER_SALT), "cb1ec7f0");
        }

        #[test]
        fn quote_hash_is_sha256_when_public_and_keyed_hmac_when_private() {
            assert_eq!(
                quote_hash(QUOTE, None),
                "sha256:24572d69cb9b6eacb5105245e62f032c3792ba8bf865ed6bae41c291be430367"
            );
            let private = quote_hash(QUOTE, Some(SALT));
            assert_eq!(
                private,
                "hmac:fd282cad:0bcad59f1baccefbb6a133faaf713c69c1a687fcdc8ec0de828c859d2641c2a7"
            );
            // Never the bare legacy form, also for an empty salt.
            for salt in [SALT, OTHER_SALT, b""] {
                let hash = quote_hash(QUOTE, Some(salt));
                let (kid, mac) = parts(&hash);
                assert!(is_lower_hex(kid, KID_HEX));
                assert!(is_lower_hex(mac, DIGEST_HEX));
            }
        }

        #[test]
        fn rotating_the_salt_changes_both_the_kid_and_the_mac() {
            let old = quote_hash(QUOTE, Some(SALT));
            let new = quote_hash(QUOTE, Some(OTHER_SALT));
            let (old_kid, old_mac) = parts(&old);
            let (new_kid, new_mac) = parts(&new);
            assert_ne!(old_kid, new_kid);
            assert_ne!(old_mac, new_mac);
        }

        #[test]
        fn absent_salt_reads_unverifiable_exit_0_and_never_tampered() {
            let recorded = quote_hash(QUOTE, Some(SALT));
            let no_salts: &[&[u8]] = &[];
            let other_salts: &[&[u8]] = &[OTHER_SALT, b"third-salt"];
            for salts in [no_salts, other_salts] {
                for text in [QUOTE, "Entirely different words.", ""] {
                    for legacy in [None, Some(SALT)] {
                        let verdict = verify_quote(&recorded, text, salts, legacy).expect("form");
                        assert_eq!(
                            verdict.to_string(),
                            "unverifiable (salt fd282cad not present)"
                        );
                        assert_eq!(verdict.exit_code(), 0);
                        assert!(verdict.is_unverifiable());
                        assert_ne!(verdict, QuoteVerdict::Tampered);
                    }
                }
            }
        }

        #[test]
        fn keyed_hash_with_its_salt_reads_verified_or_tampered_exit_2() {
            let recorded = quote_hash(QUOTE, Some(SALT));
            let salts: &[&[u8]] = &[OTHER_SALT, SALT];
            let same = verify_quote(&recorded, "We ship  on Friday.\r\nNo later.\n", salts, None);
            let same = same.expect("form");
            assert_eq!(same.to_string(), "verified");
            assert_eq!(same.exit_code(), 0);
            let changed = verify_quote(&recorded, "We ship on Monday.\nNo later.", salts, None);
            let changed = changed.expect("form");
            assert_eq!(changed, QuoteVerdict::Tampered);
            assert!(changed.to_string().starts_with("tampered"));
            assert_eq!(changed.exit_code(), 2);
            assert!(!changed.is_unverifiable());
        }

        #[test]
        fn public_hash_reads_verified_or_tampered_exit_2() {
            let recorded = quote_hash(QUOTE, None);
            let same = verify_quote(&recorded, QUOTE, &[], None).expect("form");
            assert_eq!(same.to_string(), "verified");
            assert_eq!(same.exit_code(), 0);
            let changed = verify_quote(&recorded, "We ship on Monday.", &[SALT], None);
            let changed = changed.expect("form");
            assert!(changed.to_string().starts_with("tampered"));
            assert_eq!(changed.exit_code(), 2);
        }

        #[test]
        fn legacy_bare_hmac_verifies_with_the_legacy_salt_and_is_never_tampered() {
            let legacy = format!("hmac:{}", hmac_sha256(SALT, QUOTE.as_bytes()));
            let salts: &[&[u8]] = &[SALT, OTHER_SALT];

            let verified = verify_quote(&legacy, QUOTE, &[], Some(SALT)).expect("form");
            assert_eq!(verified.to_string(), "verified");
            assert_eq!(verified.exit_code(), 0);

            // No legacy salt: the salts found by kid are not tried.
            let absent = verify_quote(&legacy, QUOTE, salts, None).expect("form");
            assert_eq!(absent.to_string(), "unverifiable (legacy salt not present)");
            assert_eq!(absent.exit_code(), 0);

            // A mismatch: another legacy salt, or other words.
            for (text, salt) in [(QUOTE, OTHER_SALT), ("Other words.", SALT)] {
                let verdict = verify_quote(&legacy, text, salts, Some(salt)).expect("form");
                assert!(verdict.to_string().starts_with("unverifiable ("));
                assert!(verdict.is_unverifiable());
                assert_eq!(verdict.exit_code(), 0);
                assert_ne!(verdict, QuoteVerdict::Tampered);
            }
        }

        #[test]
        fn malformed_recorded_hash_is_an_error_and_never_verified() {
            let digest = crate::code::sha256(QUOTE.as_bytes());
            let mac = hmac_sha256(SALT, QUOTE.as_bytes());
            let malformed = [
                String::new(),
                "sha256:".to_owned(),
                "hmac:".to_owned(),
                digest.clone(),
                format!("sha256:{}", digest.to_uppercase()),
                format!("SHA256:{digest}"),
                format!("sha256:{}", &digest[..63]),
                format!("sha256:{digest}0"),
                format!("hmac:{}", mac.to_uppercase()),
                format!("hmac:fd282ca:{mac}"),
                format!("hmac:fd282cad0:{mac}"),
                format!("hmac:FD282CAD:{mac}"),
                format!("hmac:fd282cad:{}", &mac[..63]),
                format!("hmac:fd282cad:{mac}:"),
                format!("hmac::{mac}"),
                format!("md5:{digest}"),
                format!("sha256:{}\u{e9}", &digest[..62]),
            ];
            for value in malformed {
                let error = verify_quote(&value, QUOTE, &[SALT], Some(SALT))
                    .expect_err("a malformed value has no verdict");
                assert_eq!(error.value, value);
                assert!(error.to_string().starts_with("malformed quote hash"));
            }
        }

        /// ADR-0017 section 8: there are exactly three quote-hash forms,
        /// `sha256:<hex>`, `hmac:<kid>:<hex>` and the legacy `hmac:<hex>`. A
        /// public quote is `sha256:<hex>`; `hmac:pub:<hex>` is not a form.
        #[test]
        fn exactly_three_quote_hash_forms_and_no_hmac_pub() {
            let digest = crate::code::sha256(QUOTE.as_bytes());
            let mac = hmac_sha256(SALT, QUOTE.as_bytes());
            let forms = [
                format!("sha256:{digest}"),
                format!("hmac:{}:{mac}", salt_kid(SALT)),
                format!("hmac:{mac}"),
            ];
            for form in &forms {
                assert!(
                    verify_quote(form, QUOTE, &[SALT], Some(SALT)).is_ok(),
                    "{form}"
                );
            }
            // What `quote_hash` writes is the first form for a public quote
            // and the second for a private one.
            assert_eq!(quote_hash(QUOTE, None), forms[0]);
            assert!(quote_hash(QUOTE, None).starts_with("sha256:"));
            assert!(!quote_hash(QUOTE, None).starts_with("hmac:"));
            assert!(!quote_hash(QUOTE, Some(SALT)).starts_with("hmac:pub:"));
            // No fourth form: `hmac:pub:<hex>` and other prefixes have no
            // verdict, whatever the digest is.
            for hex in [&digest, &mac] {
                for other in [
                    format!("hmac:pub:{hex}"),
                    format!("pub:{hex}"),
                    format!("sha256:pub:{hex}"),
                    format!("sha512:{hex}"),
                    format!("hmac-sha256:{hex}"),
                    format!("blake3:{hex}"),
                ] {
                    let error = verify_quote(&other, QUOTE, &[SALT], Some(SALT))
                        .expect_err("not one of the three forms");
                    assert_eq!(error.value, other);
                }
            }
            // The message of a malformed value names the three forms.
            let message = verify_quote("hmac:pub:00", QUOTE, &[], None)
                .expect_err("malformed")
                .to_string();
            assert_eq!(message.matches("<64 hex>").count(), 3, "{message}");
            assert!(!message.contains("hmac:pub:<"), "{message}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> ClaimId {
        ClaimId::new(value).unwrap()
    }

    fn owner() -> OwnerRef {
        OwnerRef::new("alice@example.com").unwrap()
    }

    fn span() -> SourceSpan {
        SourceSpan::new(
            ArtifactId::new("src_brandbook").unwrap(),
            SegmentId::new("seg_primary_cta").unwrap(),
        )
    }

    #[test]
    fn priority_labels_are_numeric() {
        assert_eq!(PriorityRank::P0.rank(), 0);
        assert_eq!(PriorityRank::P3.label(), "P3");
        assert!(PriorityRank::P0 < PriorityRank::P3);
        assert_eq!(PriorityRank::new(4), None);
        assert_eq!(PriorityRank::parse_label("P2").unwrap().rank(), 2);
        assert!(PriorityRank::parse_label("P10").is_err());
    }

    #[test]
    fn owner_requires_contactable_email() {
        assert!(OwnerRef::new("alice@example.com").is_ok());
        assert!(OwnerRef::new("product.checkout").is_err());
    }

    #[test]
    fn source_locator_rejects_bad_ranges() {
        let locator = SourceLocator::Markdown {
            heading_path: vec!["Checkout".to_owned()],
            line_start: 12,
            line_end: 10,
        };
        assert!(locator.validate().is_err());
    }

    #[test]
    fn accepted_hard_claim_requires_provenance_scope_and_assertions() {
        let mut claim = Claim::new(
            id("claim_checkout"),
            "Checkout CTA",
            PriorityRank::P1,
            owner(),
        )
        .unwrap();
        claim.status = ClaimStatus::Accepted;
        assert!(matches!(
            claim.validate(),
            Err(ValidationError::MissingProvenance(_))
        ));

        claim.add_source_span(span());
        assert!(matches!(
            claim.validate(),
            Err(ValidationError::MissingScope(_))
        ));

        claim.scope.insert("surface", "web").unwrap();
        assert!(matches!(
            claim.validate(),
            Err(ValidationError::MissingAssertions(_))
        ));

        claim.add_assertion(
            Assertion::new(
                AssertionId::new("a_color").unwrap(),
                Profile::DesignUi,
                "color",
                AssertionOperator::Equals,
                Value::String("brand.green.600".to_owned()),
            )
            .unwrap(),
        );
        claim.validate().unwrap();
    }

    #[test]
    fn accepted_hard_code_contract_claim_does_not_require_assertions() {
        // W3-2 / DEFER-RAKI-W3-2: a CodeContract claim is "code as source" — the
        // source span is the contract, so an accepted hard code claim with NO
        // explicit assertions validates, where the same prose claim would not.
        let mut claim = Claim::new(
            id("claim_code_x"),
            "Code-extracted contract",
            PriorityRank::P1,
            owner(),
        )
        .unwrap();
        claim.kind = ClaimKind::CodeContract;
        claim.status = ClaimStatus::Accepted;
        // Provenance + scope are still mandatory and present.
        claim.add_source_span(span());
        claim.scope.insert("source", "code_root").unwrap();
        // No assertions — yet validation passes because the kind is CodeContract.
        assert!(claim.assertions.is_empty());
        claim
            .validate()
            .expect("code contract: assertions optional");

        // Control: the SAME claim as a Requirement (prose-origin) still fails.
        claim.kind = ClaimKind::Requirement;
        assert!(matches!(
            claim.validate(),
            Err(ValidationError::MissingAssertions(_))
        ));

        // Provenance remains mandatory even for CodeContract.
        claim.kind = ClaimKind::CodeContract;
        claim.source_spans.clear();
        assert!(matches!(
            claim.validate(),
            Err(ValidationError::MissingProvenance(_))
        ));
    }

    #[test]
    fn duplicate_assertion_ids_are_rejected() {
        let mut claim = Claim::new(
            id("claim_checkout"),
            "Checkout CTA",
            PriorityRank::P1,
            owner(),
        )
        .unwrap();
        claim.status = ClaimStatus::Accepted;
        claim.add_source_span(span());
        claim.scope.insert("surface", "web").unwrap();

        for _ in 0..2 {
            claim.add_assertion(
                Assertion::new(
                    AssertionId::new("a_color").unwrap(),
                    Profile::DesignUi,
                    "color",
                    AssertionOperator::Equals,
                    Value::String("red.600".to_owned()),
                )
                .unwrap(),
            );
        }

        assert!(matches!(
            claim.validate(),
            Err(ValidationError::DuplicateAssertionId(_))
        ));
    }

    #[test]
    fn waiver_requires_contact_rationale_and_scope() {
        let waiver = Waiver {
            id: WaiverId::new("waiver_1").unwrap(),
            conflict_id: ConflictId::new("conflict_1").unwrap(),
            approved_by: owner(),
            rationale: String::new(),
            scope: Scope::new(),
            expires_at: None,
        };
        assert!(matches!(waiver.validate(), Err(ValidationError::Empty(_))));
    }

    // ------------------------------------------------------------------
    // semantic_fingerprint + stable_name (W1.a)
    // ------------------------------------------------------------------

    fn assertion_with(
        a_id: &str,
        profile: Profile,
        property: &str,
        operator: AssertionOperator,
        value: Value,
    ) -> Assertion {
        Assertion::new(
            AssertionId::new(a_id).unwrap(),
            profile,
            property,
            operator,
            value,
        )
        .unwrap()
    }

    /// The first line of the fingerprint of every [`fp_claim`].
    const FP_HEADER: &str = "requirement|proposed|hard|must|P1|alice@example.com||";

    fn fp_claim(assertions: Vec<Assertion>) -> Claim {
        let mut claim = Claim::new(
            id("claim_fp"),
            "Fingerprint subject",
            PriorityRank::P1,
            owner(),
        )
        .unwrap();
        for a in assertions {
            claim.add_assertion(a);
        }
        claim
    }

    #[test]
    fn semantic_fingerprint_is_deterministic() {
        let claim = fp_claim(vec![
            assertion_with(
                "a_color",
                Profile::DesignUi,
                "color",
                AssertionOperator::Equals,
                Value::String("brand.green.600".to_owned()),
            ),
            assertion_with(
                "a_radius",
                Profile::DesignUi,
                "radius",
                AssertionOperator::Equals,
                Value::Integer(8),
            ),
        ]);
        assert_eq!(claim.semantic_fingerprint(), claim.semantic_fingerprint());
    }

    #[test]
    fn semantic_fingerprint_changes_on_assertion_value_change() {
        let a = fp_claim(vec![assertion_with(
            "a_color",
            Profile::DesignUi,
            "color",
            AssertionOperator::Equals,
            Value::String("brand.green.600".to_owned()),
        )]);
        let b = fp_claim(vec![assertion_with(
            "a_color",
            Profile::DesignUi,
            "color",
            AssertionOperator::Equals,
            Value::String("brand.red.600".to_owned()),
        )]);
        assert_ne!(a.semantic_fingerprint(), b.semantic_fingerprint());
    }

    #[test]
    fn semantic_fingerprint_changes_on_operator_change() {
        let a = fp_claim(vec![assertion_with(
            "a_color",
            Profile::DesignUi,
            "color",
            AssertionOperator::Equals,
            Value::String("brand.green.600".to_owned()),
        )]);
        let b = fp_claim(vec![assertion_with(
            "a_color",
            Profile::DesignUi,
            "color",
            AssertionOperator::NotEquals,
            Value::String("brand.green.600".to_owned()),
        )]);
        assert_ne!(a.semantic_fingerprint(), b.semantic_fingerprint());
    }

    #[test]
    fn semantic_fingerprint_is_order_independent() {
        let a1 = assertion_with(
            "a_color",
            Profile::DesignUi,
            "color",
            AssertionOperator::Equals,
            Value::String("brand.green.600".to_owned()),
        );
        let a2 = assertion_with(
            "a_radius",
            Profile::DesignUi,
            "radius",
            AssertionOperator::Equals,
            Value::Integer(8),
        );
        let forward = fp_claim(vec![a1.clone(), a2.clone()]);
        let reversed = fp_claim(vec![a2, a1]);
        assert_eq!(
            forward.semantic_fingerprint(),
            reversed.semantic_fingerprint()
        );
    }

    #[test]
    fn semantic_fingerprint_changes_with_every_field_of_the_rule() {
        let base = fp_claim(vec![assertion_with(
            "a",
            Profile::TextIntent,
            "hours",
            AssertionOperator::Equals,
            Value::Integer(72),
        )]);
        let edits: [fn(&mut Claim); 13] = [
            |c| c.kind = ClaimKind::Policy,
            |c| c.status = ClaimStatus::Accepted,
            |c| c.hardness = Hardness::Soft,
            |c| c.modality = Modality::Should,
            |c| c.priority = PriorityRank::P2,
            |c| c.owner = OwnerRef::new("bob@example.com").unwrap(),
            |c| c.subject = Some(Subject::new("door").unwrap()),
            |c| c.add_source_span(span()),
            |c| c.assertions[0].profile = Profile::DesignUi,
            |c| c.assertions[0].subject = Some(Subject::new("door").unwrap()),
            |c| c.assertions[0].condition = Some("where a.b == c".to_owned()),
            // A quoted number is another value than the bare one.
            |c| c.assertions[0].value = Value::String("72".to_owned()),
            |c| c.assertions[0].value = Value::List(vec![Value::String("72".to_owned())]),
        ];
        let mut seen = BTreeSet::from([base.semantic_fingerprint()]);
        for (index, edit) in edits.iter().enumerate() {
            let mut claim = base.clone();
            edit(&mut claim);
            assert!(seen.insert(claim.semantic_fingerprint()), "edit {index}");
        }
        let mut list = base.clone();
        list.assertions[0].value = Value::List(vec![Value::Integer(72)]);
        assert!(seen.insert(list.semantic_fingerprint()));
    }

    /// No text of a value or a condition can stand in for a separator.
    #[test]
    fn semantic_fingerprint_does_not_collide_on_value_or_condition_text() {
        let rule = |value: &str, condition: Option<&str>| {
            let mut assertion = assertion_with(
                "a",
                Profile::TextIntent,
                "x",
                AssertionOperator::Equals,
                Value::String(value.to_owned()),
            );
            assertion.condition = condition.map(str::to_owned);
            assertion
        };
        let claims = [
            vec![rule("v|where a.b == c", None)],
            vec![rule("v", Some("where a.b == c"))],
            vec![rule("v|", Some("where a.b == c"))],
            vec![rule("v", Some("where a.b == \"c|d\""))],
            vec![rule("v", Some("where a.b == \"c\\|d\""))],
            vec![rule("v\\n", None)],
            vec![rule("v\n", None)],
            vec![rule("v\ntext_intent||x|equals|string:v|", None)],
            vec![rule("v", None), rule("v", None)],
            vec![rule("v", Some("where a.b == \"c && where a.d == e\""))],
            vec![rule("v", Some("where a.b == c && where a.d == e"))],
            vec![rule("v", Some("where a.b == \"c and a.d == e\""))],
            vec![rule("v", Some("where a.b == c and a.d == e"))],
        ];
        let mut seen = BTreeSet::new();
        for assertions in claims {
            let fingerprint = fp_claim(assertions).semantic_fingerprint();
            assert!(seen.insert(fingerprint.clone()), "{fingerprint}");
        }
    }

    #[test]
    fn condition_key_ignores_the_order_of_bare_and_tests_only() {
        let same = [
            ("where v.a and v.b", "where v.b and v.a"),
            ("where  v.a  ==  1", "where v.a == 1"),
            (
                "where a != 1 and b < 2 and c <= 3 and d > -4 and e >= 5.5",
                "where e >= 5.5 and d > -4 and c <= 3 and b < 2 and a != 1",
            ),
            (
                "modality=Should && forall x : T && where v.b and v.a && where v.d and v.c",
                "modality=Should && forall x : T && where v.a and v.b && where v.c and v.d",
            ),
            (
                "where v.a == \"p and q\" and v.b",
                "where v.b and v.a == \"p and q\"",
            ),
            // A `&&` inside double quotes cuts nothing.
            (
                "where v.a == \"p&&q\" and v.b == 1",
                "where v.b == 1 and v.a == \"p&&q\"",
            ),
            ("where v.b and v.a&&v.c", "where v.a and v.b && v.c"),
            // A line with `or` does not fix the order of another line.
            (
                "where v.a or v.b && where v.c and v.d",
                "where v.a or v.b && where v.d and v.c",
            ),
        ];
        for (left, right) in same {
            assert_eq!(condition_key(left), condition_key(right), "{left}");
        }
        for sign in "_.-/:@%+*#$?~,=&".chars() {
            assert_eq!(
                condition_key(&format!("where v.a == p{sign}q and v.b == 2")),
                condition_key(&format!("where v.b == 2 and v.a == p{sign}q")),
                "{sign}"
            );
        }
        for joint in [
            "or", "OR", "||", "xor", "implies", "unless", "except", "=>", "->",
        ] {
            let line = |first: &str, last: &str| format!("where {first} and v.b {joint} {last}");
            assert_ne!(
                condition_key(&line("v.a", "v.c")),
                condition_key(&line("v.c", "v.a")),
                "{joint}"
            );
        }
        let different = [
            (
                "where v.a and v.p||v.q and v.b",
                "where v.b and v.p||v.q and v.a",
            ),
            (
                "where v.a and v.p||v.q == 1 and v.b",
                "where v.b and v.p||v.q == 1 and v.a",
            ),
            (
                "where v.a and v.p == 1=>v.q and v.b",
                "where v.b and v.p == 1=>v.q and v.a",
            ),
            ("where (v.a and v.b) and v.c", "where v.c and (v.a and v.b)"),
            ("where not v.a and v.b", "where v.b and not v.a"),
            (
                "where v.x between 1 and 5 and v.y between 2 and 6",
                "where v.x between 1 and 6 and v.y between 2 and 5",
            ),
            // `or` after a bare `&&` is on the same line.
            (
                "where v.a and v.b && v.c or v.d",
                "where v.b and v.a && v.c or v.d",
            ),
            ("where v.a and v.b && v.c", "where v.a && v.b and v.c"),
            ("where v.a == \"p and q\"", "where v.a == \"q and p\""),
            ("where v.a == \"p  q\"", "where v.a == \"p q\""),
            ("where v.a == \"p&&q\"", "where v.a == \"p && q\""),
            ("where v.a and v.a", "where v.a"),
            ("where v.a AND v.b", "where v.b AND v.a"),
            ("forall v.a and v.b : T", "forall v.b and v.a : T"),
            ("where v.a and v.b", "where v.a or v.b"),
            ("where v.a and and v.b", "where v.b and and v.a"),
        ];
        for (left, right) in different {
            assert_ne!(condition_key(left), condition_key(right), "{left}");
        }
    }

    /// A bracket in a string is no bracket of a list.
    #[test]
    fn content_key_tells_nested_lists_and_maps_with_brackets_in_strings_apart() {
        let key = |value| {
            assertion_with(
                "a",
                Profile::TextIntent,
                "x",
                AssertionOperator::Equals,
                value,
            )
            .content_key()
        };
        let text = |text: &str| Value::String(text.to_owned());
        let list = Value::List;
        assert_ne!(
            key(list(vec![list(vec![text("a")]), text("b]")])),
            key(list(vec![list(vec![text("a]"), text("b")])]))
        );
        let map = |entries: Vec<(&str, Value)>| {
            Value::Map(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            )
        };
        assert_ne!(
            key(map(vec![
                ("k", map(vec![("a", text("1"))])),
                ("l", text("2}"))
            ])),
            key(map(vec![(
                "k",
                map(vec![("a", text("1}")), ("l", text("2"))])
            )]))
        );
    }

    #[test]
    fn claim_status_stable_names_frozen() {
        // Frozen wire contract — these strings MUST NOT change. The store
        // persists ClaimStatus via stable_name(), so any drift here breaks
        // already-persisted data.
        assert_eq!(ClaimStatus::Proposed.stable_name(), "proposed");
        assert_eq!(ClaimStatus::Accepted.stable_name(), "accepted");
        assert_eq!(ClaimStatus::Rejected.stable_name(), "rejected");
        assert_eq!(ClaimStatus::Superseded.stable_name(), "superseded");
        assert_eq!(ClaimStatus::Waived.stable_name(), "waived");
    }

    #[test]
    fn profile_stable_name_covers_all_variants() {
        let variants = [
            Profile::TextIntent,
            Profile::DesignUi,
            Profile::ApiContract,
            Profile::DataLineage,
            Profile::CodeContract,
            Profile::BusinessRule,
            Profile::TemporalWorkflow,
            Profile::SecurityPolicy,
            Profile::Accessibility,
            Profile::Regulatory,
            Profile::TestOracle,
        ];
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for v in variants {
            let name = v.stable_name();
            assert!(!name.is_empty(), "stable_name for {v:?} is empty");
            assert!(
                seen.insert(name),
                "duplicate stable_name {name:?} for {v:?}"
            );
        }
        assert_eq!(seen.len(), variants.len());
    }

    #[test]
    fn operator_stable_name_covers_all_variants() {
        let variants = [
            AssertionOperator::Equals,
            AssertionOperator::NotEquals,
            AssertionOperator::In,
            AssertionOperator::NotIn,
            AssertionOperator::Contains,
            AssertionOperator::Range,
            AssertionOperator::GreaterThan,
            AssertionOperator::GreaterThanOrEqual,
            AssertionOperator::LessThan,
            AssertionOperator::LessThanOrEqual,
            AssertionOperator::Implies,
            AssertionOperator::Forbids,
            AssertionOperator::DerivesFrom,
            AssertionOperator::Matches,
            AssertionOperator::Eventually,
            AssertionOperator::Always,
        ];
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for v in variants {
            let name = v.stable_name();
            assert!(!name.is_empty(), "stable_name for {v:?} is empty");
            assert!(
                seen.insert(name),
                "duplicate stable_name {name:?} for {v:?}"
            );
        }
        assert_eq!(seen.len(), variants.len());
    }

    #[test]
    fn semantic_fingerprint_does_not_use_debug_format() {
        let claim = fp_claim(vec![assertion_with(
            "a_contract",
            Profile::CodeContract,
            "return_type",
            AssertionOperator::Equals,
            Value::String("Result<T, E>".to_owned()),
        )]);
        let fp = claim.semantic_fingerprint();
        assert!(
            fp.contains("code_contract"),
            "fingerprint should contain stable_name 'code_contract', got {fp:?}"
        );
        assert!(
            fp.contains("equals"),
            "fingerprint should contain stable_name 'equals', got {fp:?}"
        );
        assert!(
            !fp.contains("CodeContract"),
            "fingerprint must not contain Debug form 'CodeContract', got {fp:?}"
        );
        assert!(
            !fp.contains("Equals"),
            "fingerprint must not contain Debug form 'Equals', got {fp:?}"
        );
    }

    // ------------------------------------------------------------------
    // separator-collision hardening (W1.a cycle 2)
    // ------------------------------------------------------------------

    #[test]
    fn semantic_fingerprint_on_zero_assertions_is_the_first_line_only() {
        let claim = fp_claim(vec![]);
        assert_eq!(claim.semantic_fingerprint(), FP_HEADER);
    }

    #[test]
    fn semantic_fingerprint_does_not_collide_on_string_newline() {
        // Claim A: one assertion whose Value::String contains an embedded
        // newline. Without escaping, the joined fingerprint would split into
        // two apparent lines after BTreeSet sorting.
        let claim_a = fp_claim(vec![assertion_with(
            "a_one",
            Profile::DesignUi,
            "color",
            AssertionOperator::Equals,
            Value::String("x\nbrand.green.600".to_owned()),
        )]);

        // Claim B: two assertions whose combined unescaped fingerprint lines
        // would (modulo BTreeSet sort) produce the same byte sequence as
        // Claim A above if no escaping were applied.
        let claim_b = fp_claim(vec![
            assertion_with(
                "a_one",
                Profile::DesignUi,
                "color",
                AssertionOperator::Equals,
                Value::String("x".to_owned()),
            ),
            assertion_with(
                "a_two",
                Profile::DesignUi,
                "color",
                AssertionOperator::Equals,
                Value::String("brand.green.600".to_owned()),
            ),
        ]);

        assert_ne!(
            claim_a.semantic_fingerprint(),
            claim_b.semantic_fingerprint(),
            "newline in Value::String must not collide with a real line break"
        );
    }

    #[test]
    fn semantic_fingerprint_value_string_with_pipe_is_distinguishable() {
        // Same shape as the newline test but for `|` (field separator).
        let claim_a = fp_claim(vec![assertion_with(
            "a_one",
            Profile::DesignUi,
            "color",
            AssertionOperator::Equals,
            Value::String("foo|bar".to_owned()),
        )]);

        // Try to construct a Claim B whose unescaped fingerprint would
        // smuggle "foo|bar" through the assertion-id or property field. With
        // escaping, every legitimate `|` is structural and the payload's `|`
        // is escaped to `\|`.
        let claim_b = fp_claim(vec![assertion_with(
            "a_one",
            Profile::DesignUi,
            "color",
            AssertionOperator::Equals,
            Value::String("foo".to_owned()),
        )]);
        let claim_c = fp_claim(vec![assertion_with(
            "a_one",
            Profile::DesignUi,
            "color",
            AssertionOperator::Equals,
            Value::String("bar".to_owned()),
        )]);

        assert_ne!(
            claim_a.semantic_fingerprint(),
            claim_b.semantic_fingerprint()
        );
        assert_ne!(
            claim_a.semantic_fingerprint(),
            claim_c.semantic_fingerprint()
        );
        // The escaped form must appear literally, proving the `|` was escaped.
        assert!(
            claim_a.semantic_fingerprint().contains("foo\\|bar"),
            "expected literal 'foo\\|bar' in escaped fingerprint, got {:?}",
            claim_a.semantic_fingerprint()
        );
    }

    #[test]
    fn semantic_fingerprint_canonicalizes_distinct_nan_payloads() {
        // IEEE-754 admits many distinct NaN bit patterns and defines NaN != NaN.
        // `value_key` must collapse every NaN to one canonical token so two
        // assertions that both carry "not a number" produce identical
        // fingerprints instead of fingerprinting as structurally different.
        let nan_a = f64::NAN;
        // A different NaN bit pattern (sign bit + distinct payload bits).
        let nan_b = f64::from_bits(0xFFF8_0000_0000_0001);
        assert!(nan_a.is_nan() && nan_b.is_nan());
        assert_ne!(nan_a.to_bits(), nan_b.to_bits());

        let claim_a = fp_claim(vec![assertion_with(
            "a_one",
            Profile::DesignUi,
            "ratio",
            AssertionOperator::Equals,
            Value::Float(nan_a),
        )]);
        let claim_b = fp_claim(vec![assertion_with(
            "a_one",
            Profile::DesignUi,
            "ratio",
            AssertionOperator::Equals,
            Value::Float(nan_b),
        )]);

        assert_eq!(
            claim_a.semantic_fingerprint(),
            claim_b.semantic_fingerprint(),
            "distinct NaN bit patterns must canonicalize to the same fingerprint"
        );
        assert!(claim_a.semantic_fingerprint().ends_with("|float:NaN|"));
    }

    #[test]
    fn identifier_rejects_separator_characters() {
        // The fingerprint delimiter set is refused at the id boundary.
        for bad in ["a\\b", "a\nb", "a|b", "a,b", "a:b"] {
            assert!(
                matches!(
                    AssertionId::new(bad),
                    Err(ValidationError::InvalidIdentifier { .. })
                ),
                "id {bad:?} containing a separator must be rejected"
            );
        }
        // A clean id still passes.
        assert!(AssertionId::new("a_clean_id").is_ok());
    }

    #[test]
    fn escape_fingerprint_field_is_invertible_on_separator_chars() {
        // Every char in the escape set, alone, becomes its 2-char escape.
        assert_eq!(escape_fingerprint_field("\\"), "\\\\");
        assert_eq!(escape_fingerprint_field("\n"), "\\n");
        assert_eq!(escape_fingerprint_field("|"), "\\|");
        assert_eq!(escape_fingerprint_field(","), "\\,");
        assert_eq!(escape_fingerprint_field(":"), "\\:");
    }

    #[test]
    fn escape_fingerprint_field_preserves_normal_text() {
        assert_eq!(
            escape_fingerprint_field("hello world 123"),
            "hello world 123"
        );
        // Non-delimiter punctuation passes through unchanged.
        assert_eq!(
            escape_fingerprint_field("brand.green.600"),
            "brand.green.600"
        );
        // Order matters: an already-present backslash gets doubled before
        // we ever look at `n`, so "\\n" (two chars: backslash + n) becomes
        // "\\\\n" (escape the backslash; the literal `n` passes through).
        assert_eq!(escape_fingerprint_field("\\n"), "\\\\n");
    }

    // ------------------------------------------------------------------
    // Teleological layer (walking skeleton, dig 47)
    // ------------------------------------------------------------------

    fn obj(value: &str) -> ObjectiveId {
        ObjectiveId::new(value).unwrap()
    }

    fn statuses(pairs: &[(&str, ClaimStatus)]) -> BTreeMap<ClaimId, ClaimStatus> {
        pairs.iter().map(|(c, s)| (id(c), *s)).collect()
    }

    #[test]
    fn guard_is_active_when_empty() {
        let guard = Guard::unconditional();
        assert!(guard.is_active(&BTreeMap::new()));
        assert!(guard.when.is_empty());
        // Default also yields an empty (always-active) guard.
        assert!(Guard::default().is_active(&statuses(&[("x", ClaimStatus::Accepted)])));
    }

    #[test]
    fn guard_is_active_on_predicate_match() {
        let guard = Guard {
            when: vec![GuardPredicate {
                claim: id("rollback"),
                expect: ClaimStatus::Accepted,
            }],
        };
        assert!(guard.is_active(&statuses(&[("rollback", ClaimStatus::Accepted)])));
    }

    #[test]
    fn guard_is_inactive_on_predicate_mismatch() {
        let guard = Guard {
            when: vec![GuardPredicate {
                claim: id("rollback"),
                expect: ClaimStatus::Accepted,
            }],
        };
        // Wrong status.
        assert!(!guard.is_active(&statuses(&[("rollback", ClaimStatus::Rejected)])));
        // Missing claim entirely.
        assert!(!guard.is_active(&BTreeMap::new()));
    }

    #[test]
    fn guard_requires_all_predicates() {
        let guard = Guard {
            when: vec![
                GuardPredicate {
                    claim: id("a"),
                    expect: ClaimStatus::Accepted,
                },
                GuardPredicate {
                    claim: id("b"),
                    expect: ClaimStatus::Accepted,
                },
            ],
        };
        // Only one of two predicates satisfied -> inactive (conjunction).
        assert!(!guard.is_active(&statuses(&[("a", ClaimStatus::Accepted)])));
        // Both satisfied -> active.
        assert!(guard.is_active(&statuses(&[
            ("a", ClaimStatus::Accepted),
            ("b", ClaimStatus::Accepted),
        ])));
    }

    #[test]
    fn signed_weights_are_stable() {
        assert_eq!(ContribForce::Make.signed_weight(), 2);
        assert_eq!(ContribForce::Help.signed_weight(), 1);
        assert_eq!(ContribForce::Hurt.signed_weight(), -1);
        assert_eq!(ContribForce::Break.signed_weight(), -2);
    }

    #[test]
    fn objective_rejects_empty_name() {
        assert!(matches!(
            Objective::new(obj("o_cost"), "   ", Direction::Minimize),
            Err(ValidationError::Empty("objective name"))
        ));
        assert!(Objective::new(obj("o_cost"), "cost", Direction::Minimize).is_ok());
    }

    #[test]
    fn stable_names_frozen() {
        // Direction
        assert_eq!(Direction::Minimize.stable_name(), "minimize");
        assert_eq!(Direction::Maximize.stable_name(), "maximize");
        // ContribForce
        assert_eq!(ContribForce::Make.stable_name(), "make");
        assert_eq!(ContribForce::Help.stable_name(), "help");
        assert_eq!(ContribForce::Hurt.stable_name(), "hurt");
        assert_eq!(ContribForce::Break.stable_name(), "break");

        // No two variants of any enum share a stable_name.
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for n in [
            Direction::Minimize.stable_name(),
            Direction::Maximize.stable_name(),
            ContribForce::Make.stable_name(),
            ContribForce::Help.stable_name(),
            ContribForce::Hurt.stable_name(),
            ContribForce::Break.stable_name(),
        ] {
            assert!(seen.insert(n), "duplicate stable_name {n:?}");
        }
    }

    #[test]
    fn conflict_kind_stable_names_frozen() {
        // Frozen wire contract: these strings MUST NOT change for an existing
        // variant. Locks every variant against silent drift.
        assert_eq!(
            ConflictKind::HardContradiction.stable_name(),
            "hard_contradiction"
        );
        assert_eq!(
            ConflictKind::SoftPolicyConflict.stable_name(),
            "soft_policy_conflict"
        );
        assert_eq!(
            ConflictKind::PriorityInversion.stable_name(),
            "priority_inversion"
        );
        assert_eq!(ConflictKind::Ambiguity.stable_name(), "ambiguity");
        assert_eq!(
            ConflictKind::MissingDefinition.stable_name(),
            "missing_definition"
        );
        assert_eq!(
            ConflictKind::ScopeCollision.stable_name(),
            "scope_collision"
        );
        assert_eq!(
            ConflictKind::StaleRequirement.stable_name(),
            "stale_requirement"
        );
        assert_eq!(ConflictKind::TraceGap.stable_name(), "trace_gap");
        assert_eq!(
            ConflictKind::ImplementationDrift.stable_name(),
            "implementation_drift"
        );
        assert_eq!(
            ConflictKind::EvidenceConflict.stable_name(),
            "evidence_conflict"
        );

        // No two ConflictKind variants share a stable_name.
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for n in [
            ConflictKind::HardContradiction.stable_name(),
            ConflictKind::SoftPolicyConflict.stable_name(),
            ConflictKind::PriorityInversion.stable_name(),
            ConflictKind::Ambiguity.stable_name(),
            ConflictKind::MissingDefinition.stable_name(),
            ConflictKind::ScopeCollision.stable_name(),
            ConflictKind::StaleRequirement.stable_name(),
            ConflictKind::TraceGap.stable_name(),
            ConflictKind::ImplementationDrift.stable_name(),
            ConflictKind::EvidenceConflict.stable_name(),
        ] {
            assert!(seen.insert(n), "duplicate stable_name {n:?}");
        }
    }

    #[test]
    fn explain_returns_active_edges_in_order() {
        let confirm = id("confirm");
        let cost = obj("cost");
        let speed = obj("speed");
        let contributions = vec![
            Contribution {
                from: confirm.clone(),
                to: cost.clone(),
                force: ContribForce::Help,
                guard: None,
            },
            Contribution {
                from: confirm.clone(),
                to: speed.clone(),
                force: ContribForce::Hurt,
                guard: Some(Guard {
                    when: vec![GuardPredicate {
                        claim: id("rollback"),
                        expect: ClaimStatus::Accepted,
                    }],
                }),
            },
        ];
        // Without the rollback status, only the unguarded edge is active.
        let only_cost = explain(&confirm, &BTreeMap::new(), &contributions);
        assert_eq!(only_cost, vec![(cost.clone(), ContribForce::Help)]);

        // With rollback Accepted, both edges are active, in source order.
        let both = explain(
            &confirm,
            &statuses(&[("rollback", ClaimStatus::Accepted)]),
            &contributions,
        );
        assert_eq!(
            both,
            vec![(cost, ContribForce::Help), (speed, ContribForce::Hurt)]
        );
    }

    /// The dig-33/34 result made executable: the SAME claim is desirable or
    /// undesirable purely as a function of context. "Confirm before write" is
    /// friction when rollback is cheap, but insurance when rollback is gone.
    #[test]
    fn confirm_before_write_case_sign_flips() {
        let confirm = id("confirm-before-write");
        let rollback = id("cheap-rollback");
        let cost = obj("cost_of_experimentation");

        let contributions = vec![
            // When cheap rollback is available, confirmation is pure friction.
            Contribution {
                from: confirm.clone(),
                to: cost.clone(),
                force: ContribForce::Hurt,
                guard: Some(Guard {
                    when: vec![GuardPredicate {
                        claim: rollback.clone(),
                        expect: ClaimStatus::Accepted,
                    }],
                }),
            },
            // When rollback is gone, confirmation insures against irreversible
            // loss.
            Contribution {
                from: confirm.clone(),
                to: cost.clone(),
                force: ContribForce::Help,
                guard: Some(Guard {
                    when: vec![GuardPredicate {
                        claim: rollback.clone(),
                        expect: ClaimStatus::Rejected,
                    }],
                }),
            },
        ];

        // Rollback cheap/available -> only the Hurt edge fires -> undesirable.
        let cheap = statuses(&[("cheap-rollback", ClaimStatus::Accepted)]);
        assert_eq!(
            explain(&confirm, &cheap, &contributions),
            vec![(cost.clone(), ContribForce::Hurt)]
        );

        // Rollback gone -> only the Help edge fires -> desirable.
        let gone = statuses(&[("cheap-rollback", ClaimStatus::Rejected)]);
        assert_eq!(
            explain(&confirm, &gone, &contributions),
            vec![(cost, ContribForce::Help)]
        );

        // Sanity: the only thing that changed between the two answers was the
        // status of a *different* claim. Same claim, opposite sign.
        let _ = &rollback;
    }

    // -----------------------------------------------------------------------
    // Defeasible conflict resolution (increment 48 / DEFER-TELEO-1)
    // -----------------------------------------------------------------------

    /// Build a claim shell with explicit kind/hardness/priority for resolution
    /// tests. Owner email is derived so each claim can carry a distinct owner.
    fn rc_claim(cid: &str, kind: ClaimKind, hardness: Hardness, priority: PriorityRank) -> Claim {
        let owner = OwnerRef::new(format!("{cid}@example.com")).unwrap();
        let mut claim = Claim::new(id(cid), format!("claim {cid}"), priority, owner).unwrap();
        claim.kind = kind;
        claim.hardness = hardness;
        claim
    }

    /// Assemble a `Conflict` over the given claim ids plus a claim map.
    fn rc_conflict(
        claims: &[Claim],
        decision_from: &[&str],
    ) -> (Conflict, BTreeMap<ClaimId, Claim>) {
        let map: BTreeMap<ClaimId, Claim> =
            claims.iter().map(|c| (c.id.clone(), c.clone())).collect();
        let conflict = Conflict {
            id: ConflictId::new("conflict_rc").unwrap(),
            kind: ConflictKind::PriorityInversion,
            claims: claims.iter().map(|c| c.id.clone()).collect(),
            assertion_labels: Vec::new(),
            decision_required_from: decision_from
                .iter()
                .map(|e| OwnerRef::new(format!("{e}@example.com")).unwrap())
                .collect(),
            explanation: "test conflict".to_owned(),
        };
        (conflict, map)
    }

    #[test]
    fn resolve_regulatory_always_wins() {
        // A regulatory claim defeats a non-regulatory one even when the
        // non-regulatory claim is more urgent.
        let reg = rc_claim(
            "reg",
            ClaimKind::Regulatory,
            Hardness::Soft,
            PriorityRank::P3,
        );
        let req = rc_claim(
            "req",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P0,
        );
        let (conflict, map) = rc_conflict(&[reg.clone(), req.clone()], &[]);

        match resolve_conflict(&conflict, &map) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, reg.id);
                assert!(d.losers.contains(&req.id));
                // TELEO-9: 2-claim conflict ⇒ losers == [the one loser], and
                // loser is consistent with (a member of) losers.
                assert_eq!(d.losers, vec![req.id.clone()]);
                assert_eq!(d.basis, DefeatBasis::Regulatory);
            }
            other => panic!("expected Resolved(Regulatory), got {other:?}"),
        }
    }

    #[test]
    fn resolve_hard_beats_soft() {
        // THE dig-40 lexicographic-safety proof: a P0 Soft claim must LOSE to
        // a P3 Hard claim. The hardness tier runs before priority and prunes
        // the soft claim out, so priority never gets to rescue it.
        let hard = rc_claim(
            "hard",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P3,
        );
        let soft = rc_claim(
            "soft",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P0,
        );
        let (conflict, map) = rc_conflict(&[soft.clone(), hard.clone()], &[]);

        match resolve_conflict(&conflict, &map) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, hard.id, "P3 Hard must defeat P0 Soft");
                assert!(d.losers.contains(&soft.id));
                // TELEO-9: 2-claim conflict ⇒ single loser, consistent.
                assert_eq!(d.losers, vec![soft.id.clone()]);
                assert_eq!(d.basis, DefeatBasis::HarderClaim);
            }
            other => panic!("expected Resolved(HarderClaim), got {other:?}"),
        }
    }

    #[test]
    fn resolve_two_hard_one_soft_p0_soft_still_loses() {
        // Stronger invariant guard than the single-Hard case: with TWO Hard
        // claims (P1, P2) plus a Soft P0, the soft claim must be eliminated by
        // the hardness tier before priority is consulted. A naive
        // independent-count implementation would let the Soft P0 win on
        // priority; the narrowing implementation must not.
        let hard1 = rc_claim(
            "hard1",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P1,
        );
        let hard2 = rc_claim(
            "hard2",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P2,
        );
        let soft0 = rc_claim(
            "soft0",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P0,
        );
        let (conflict, map) = rc_conflict(&[soft0.clone(), hard1.clone(), hard2.clone()], &[]);

        match resolve_conflict(&conflict, &map) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, hard1.id, "P1 Hard wins among the hard survivors");
                assert_ne!(d.winner, soft0.id, "Soft P0 must NOT win");
                assert!(
                    d.losers.contains(&hard2.id),
                    "loser is drawn from the hard field"
                );
                // TELEO-9: `losers` is the COMPLETE defeated set in
                // conflict.claims order — soft0 (eliminated at the hardness
                // tier) AND hard2. This is the divergence case: the primary
                // `loser` (hard2, field-decided) is NOT losers[0] (soft0,
                // claims-order-first non-winner). loser must still be a member.
                assert_eq!(d.losers, vec![soft0.id.clone(), hard2.id.clone()]);
                assert_eq!(d.losers.len(), 2);
                assert_eq!(d.basis, DefeatBasis::HigherPriority);
                // TELEO-19: per-loser basis — soft0 fell at the HARDER tier,
                // hard2 at the PRIORITY tier. Distinct losers, distinct bases.
                assert_eq!(
                    d.loser_bases,
                    vec![DefeatBasis::HarderClaim, DefeatBasis::HigherPriority]
                );
                assert_eq!(d.loser_basis(&soft0.id), Some(DefeatBasis::HarderClaim));
                assert_eq!(d.loser_basis(&hard2.id), Some(DefeatBasis::HigherPriority));
            }
            other => panic!("expected Resolved(HigherPriority over hard set), got {other:?}"),
        }
    }

    #[test]
    fn resolve_records_distinct_per_loser_bases() {
        // TELEO-19: a single conflict where three claims are eliminated at three
        // DIFFERENT tiers. Two regulatory claims survive tier 1 (so a
        // non-regulatory claim is pruned on Regulatory grounds); the harder of
        // the two regulatory claims wins on HarderClaim grounds, defeating the
        // softer regulatory claim. The result is losers with DISTINCT bases —
        // proving `loser_bases` is not just the winner's single basis broadcast.
        let reg_hard = rc_claim(
            "reg_hard",
            ClaimKind::Regulatory,
            Hardness::Hard,
            PriorityRank::P3,
        );
        let reg_soft = rc_claim(
            "reg_soft",
            ClaimKind::Regulatory,
            Hardness::Soft,
            PriorityRank::P0,
        );
        let plain = rc_claim(
            "plain",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P0,
        );
        // claims order: plain, reg_soft, reg_hard.
        let (conflict, map) =
            rc_conflict(&[plain.clone(), reg_soft.clone(), reg_hard.clone()], &[]);

        match resolve_conflict(&conflict, &map) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, reg_hard.id, "the hard regulatory claim wins");
                assert_eq!(
                    d.basis,
                    DefeatBasis::HarderClaim,
                    "winner prevailed on hardness"
                );
                // `losers` in claims order: plain (pruned tier 1), reg_soft
                // (eliminated tier 2). The winner reg_hard is excluded.
                assert_eq!(d.losers, vec![plain.id.clone(), reg_soft.id.clone()]);
                // The crux: plain was defeated on REGULATORY grounds (it is not
                // regulatory while the field is), reg_soft on HARDER grounds.
                assert_eq!(
                    d.loser_basis(&plain.id),
                    Some(DefeatBasis::Regulatory),
                    "the non-regulatory claim fell at the regulatory tier"
                );
                assert_eq!(
                    d.loser_basis(&reg_soft.id),
                    Some(DefeatBasis::HarderClaim),
                    "the soft regulatory claim fell at the harder tier"
                );
                assert_ne!(
                    d.loser_basis(&plain.id),
                    d.loser_basis(&reg_soft.id),
                    "distinct losers carry distinct bases"
                );
                assert_eq!(d.losers.len(), d.loser_bases.len());
            }
            other => panic!("expected Resolved, got {other:?}"),
        }
    }

    #[test]
    fn resolve_higher_priority_breaks_tie() {
        // Both Soft, neither Regulatory: priority is the sole discriminator.
        let p1 = rc_claim(
            "p1",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let p2 = rc_claim(
            "p2",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P2,
        );
        let (conflict, map) = rc_conflict(&[p2.clone(), p1.clone()], &[]);

        match resolve_conflict(&conflict, &map) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, p1.id);
                assert!(d.losers.contains(&p2.id));
                // TELEO-9: 2-claim conflict ⇒ single loser, consistent.
                assert_eq!(d.losers, vec![p2.id.clone()]);
                assert_eq!(d.basis, DefeatBasis::HigherPriority);
            }
            other => panic!("expected Resolved(HigherPriority), got {other:?}"),
        }
    }

    #[test]
    fn defeat_records_all_losers_for_three_claim_conflict() {
        // TELEO-9: a 3-claim conflict with exactly ONE Regulatory claim. The
        // Regulatory tier passes the FULL candidate field, so the winner
        // defeats BOTH non-Regulatory claims at once — `losers` must record all
        // defeated claims, in stable conflict.claims order, not just one.
        let reg = rc_claim(
            "reg",
            ClaimKind::Regulatory,
            Hardness::Soft,
            PriorityRank::P3,
        );
        let loser_a = rc_claim(
            "loser_a",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P0,
        );
        let loser_b = rc_claim(
            "loser_b",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        // conflict.claims order: [reg, loser_a, loser_b].
        let (conflict, map) = rc_conflict(&[reg.clone(), loser_a.clone(), loser_b.clone()], &[]);

        match resolve_conflict(&conflict, &map) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, reg.id);
                assert_eq!(d.basis, DefeatBasis::Regulatory);
                // Both non-winners are recorded.
                assert_eq!(d.losers.len(), 2);
                assert!(d.losers.contains(&loser_a.id));
                assert!(d.losers.contains(&loser_b.id));
                // Stable conflict.claims order: loser_a precedes loser_b.
                assert_eq!(d.losers, vec![loser_a.id.clone(), loser_b.id.clone()]);
                // For the Regulatory tier the deciding field is the full set, so
                // the primary loser equals losers[0].
                assert!(d.losers.contains(&loser_a.id));
            }
            other => panic!("expected Resolved(Regulatory) over 3 claims, got {other:?}"),
        }
    }

    #[test]
    fn defeat_single_loser_two_claim_conflict() {
        // TELEO-9: a 2-claim conflict ⇒ exactly one loser. `losers` is the
        // singleton of that loser and `loser == losers[0]`.
        let reg = rc_claim(
            "reg",
            ClaimKind::Regulatory,
            Hardness::Soft,
            PriorityRank::P3,
        );
        let the_loser = rc_claim(
            "the_loser",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P0,
        );
        let (conflict, map) = rc_conflict(&[reg.clone(), the_loser.clone()], &[]);

        match resolve_conflict(&conflict, &map) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, reg.id);
                assert_eq!(d.losers, vec![the_loser.id.clone()]);
                assert!(d.losers.contains(&the_loser.id));
            }
            other => panic!("expected Resolved(Regulatory) over 2 claims, got {other:?}"),
        }
    }

    #[test]
    fn resolve_true_tie_escalates() {
        // Both Soft, both P1, neither Regulatory: no automatic basis decides.
        let a = rc_claim(
            "aa",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let b = rc_claim(
            "bb",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let (conflict, map) = rc_conflict(&[a.clone(), b.clone()], &["chief"]);

        match resolve_conflict(&conflict, &map) {
            Resolution::Escalate(owners) => {
                assert!(!owners.is_empty(), "escalation owners must be non-empty");
                // Claim owners + decision_required_from, deduped first-seen.
                let emails: Vec<&str> = owners.iter().map(|o| o.email.as_str()).collect();
                assert!(emails.contains(&"aa@example.com"));
                assert!(emails.contains(&"bb@example.com"));
                assert!(emails.contains(&"chief@example.com"));
            }
            other => panic!("expected Escalate, got {other:?}"),
        }
    }

    #[test]
    fn resolve_missing_claim_escalates() {
        // A referenced id absent from the map cannot be auto-decided: escalate
        // without panicking, naming whatever owners are resolvable.
        let present = rc_claim(
            "present",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P0,
        );
        let mut map: BTreeMap<ClaimId, Claim> = BTreeMap::new();
        map.insert(present.id.clone(), present.clone());
        let conflict = Conflict {
            id: ConflictId::new("conflict_missing").unwrap(),
            kind: ConflictKind::PriorityInversion,
            claims: vec![present.id.clone(), id("ghost")],
            assertion_labels: Vec::new(),
            decision_required_from: vec![OwnerRef::new("ref@example.com").unwrap()],
            explanation: "missing claim".to_owned(),
        };

        match resolve_conflict(&conflict, &map) {
            Resolution::Escalate(owners) => {
                let emails: Vec<&str> = owners.iter().map(|o| o.email.as_str()).collect();
                assert!(emails.contains(&"present@example.com"));
                assert!(emails.contains(&"ref@example.com"));
            }
            other => panic!("expected Escalate on missing claim, got {other:?}"),
        }
    }

    #[test]
    fn resolve_empty_claims_escalates() {
        // Fewer than two resolvable claims: nothing to adjudicate. No panic.
        let map: BTreeMap<ClaimId, Claim> = BTreeMap::new();
        let conflict = Conflict {
            id: ConflictId::new("conflict_empty").unwrap(),
            kind: ConflictKind::PriorityInversion,
            claims: Vec::new(),
            assertion_labels: Vec::new(),
            decision_required_from: vec![OwnerRef::new("lonely@example.com").unwrap()],
            explanation: "empty".to_owned(),
        };

        match resolve_conflict(&conflict, &map) {
            Resolution::Escalate(owners) => {
                assert_eq!(owners.len(), 1);
                assert_eq!(owners[0].email, "lonely@example.com");
            }
            other => panic!("expected Escalate on empty claims, got {other:?}"),
        }
    }

    #[test]
    fn defeat_basis_stable_names_frozen() {
        assert_eq!(DefeatBasis::Regulatory.stable_name(), "regulatory");
        assert_eq!(DefeatBasis::HarderClaim.stable_name(), "harder_claim");
        assert_eq!(DefeatBasis::HigherPriority.stable_name(), "higher_priority");
        assert_eq!(
            DefeatBasis::GreaterContribution.stable_name(),
            "greater_contribution"
        );
        assert_eq!(
            DefeatBasis::ExplicitOverride.stable_name(),
            "explicit_override"
        );
    }

    // -----------------------------------------------------------------------
    // MCDA axis weights + multi-level tree + constraint wall (increment 49)
    // -----------------------------------------------------------------------

    /// Always-active contribution edge from `from` to `to` with `force`.
    fn edge(from: &str, to: &str, force: ContribForce) -> Contribution {
        Contribution {
            from: id(from),
            to: obj(to),
            force,
            guard: None,
        }
    }

    #[test]
    fn axis_weight_rejects_nan_and_negative() {
        assert!(AxisWeight::new(f64::NAN).is_err());
        assert!(AxisWeight::new(f64::INFINITY).is_err());
        assert!(AxisWeight::new(-0.5).is_err());
        // Boundary: zero is a valid (muting) weight; positive is valid.
        assert_eq!(AxisWeight::new(0.0).unwrap().get(), 0.0);
        assert_eq!(AxisWeight::new(2.5).unwrap().get(), 2.5);
    }

    #[test]
    fn axis_weight_default_is_one() {
        assert_eq!(AxisWeight::default().get(), 1.0);
    }

    #[test]
    fn objective_new_defaults_weight_and_parent() {
        let o = Objective::new(obj("o_cost"), "cost", Direction::Minimize).unwrap();
        assert_eq!(o.weight.get(), 1.0);
        assert_eq!(o.parent, None);
    }

    #[test]
    fn with_weight_with_parent_build() {
        let o = Objective::new(obj("o_child"), "child axis", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(3.0).unwrap())
            .with_parent(obj("o_root"));
        assert_eq!(o.weight.get(), 3.0);
        assert_eq!(o.parent, Some(obj("o_root")));
    }

    #[test]
    fn weighted_desirability_scales_by_weight() {
        // One Help (+1) edge to a single-level axis. Weight 1.0 ⇒ +1.0;
        // weight 2.0 ⇒ score doubles to +2.0.
        let contribs = vec![edge("c", "o", ContribForce::Help)];
        let st = BTreeMap::new();

        let w1 = vec![Objective::new(obj("o"), "axis", Direction::Maximize).unwrap()];
        assert_eq!(desirability_weighted(&id("c"), &st, &contribs, &w1), 1.0);

        let w2 = vec![Objective::new(obj("o"), "axis", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(2.0).unwrap())];
        assert_eq!(desirability_weighted(&id("c"), &st, &contribs, &w2), 2.0);
    }

    #[test]
    fn weighted_desirability_propagates_to_parent_axis() {
        // Child axis weight 1.0, parent weight 2.0. A single Make (+2) edge to
        // the child contributes:
        //   to child:  w_child·s         = 1·2 = 2
        //   to parent: w_child·s·w_parent = 1·2·2 = 4
        // Total = 6. Choosing w_child=1, w_parent=2 distinguishes the
        // multiplicative path-product reading (6) from an additive-per-level
        // reading (s·w_child + s·w_parent = 2 + 4 = 6 here would coincide, so
        // make the child weight 3 to separate them below).
        let child = Objective::new(obj("o_child"), "child", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(3.0).unwrap())
            .with_parent(obj("o_parent"));
        let parent = Objective::new(obj("o_parent"), "parent", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(2.0).unwrap());
        let objs = vec![child, parent];
        let contribs = vec![edge("c", "o_child", ContribForce::Make)];
        let st = BTreeMap::new();

        // Path-product: child term = 3·2 = 6; parent term = 3·2·2 = 12; total 18.
        // (Additive-per-level would give 3·2 + 2·2 = 10 — explicitly NOT this.)
        let score = desirability_weighted(&id("c"), &st, &contribs, &objs);
        assert_eq!(score, 18.0);

        // The parent axis genuinely moved: dropping the parent from the forest
        // (so propagation stops at the child) yields only the child term.
        let child_only = vec![Objective::new(obj("o_child"), "child", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(3.0).unwrap())
            .with_parent(obj("o_parent"))];
        let score_child_only = desirability_weighted(&id("c"), &st, &contribs, &child_only);
        assert_eq!(score_child_only, 6.0);
        assert!(score > score_child_only);
    }

    #[test]
    fn weighted_desirability_defensive_on_unknown_and_cycle() {
        let st = BTreeMap::new();

        // (a) Unknown target objective id ⇒ the whole edge contributes nothing.
        let unknown = vec![Objective::new(obj("o_other"), "other", Direction::Maximize).unwrap()];
        let contribs = vec![edge("c", "o_missing", ContribForce::Make)];
        assert_eq!(
            desirability_weighted(&id("c"), &st, &contribs, &unknown),
            0.0
        );

        // (b) Artificially cyclic parent chain: a -> b -> a. The visited-set
        // must terminate the walk. Each axis is credited exactly once.
        let a = Objective::new(obj("o_a"), "a", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(1.0).unwrap())
            .with_parent(obj("o_b"));
        let b = Objective::new(obj("o_b"), "b", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(1.0).unwrap())
            .with_parent(obj("o_a"));
        let cyclic = vec![a, b];
        let contribs = vec![edge("c", "o_a", ContribForce::Help)];
        // Terminates (no infinite loop) and credits a then b once each:
        // 1·1 (a) + 1·1·1 (b) = 2.0. The key assertion is that it RETURNS.
        let score = desirability_weighted(&id("c"), &st, &contribs, &cyclic);
        assert_eq!(score, 2.0);
    }

    #[test]
    fn greater_contribution_breaks_priority_tie() {
        // Two Soft, same-priority, non-Regulatory claims tie through tiers
        // 1-3. The new weighted tier picks the one with the larger weighted
        // contribution magnitude, basis GreaterContribution.
        let big = rc_claim(
            "big",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let small = rc_claim(
            "small",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let (conflict, map) = rc_conflict(&[big.clone(), small.clone()], &[]);

        let objs = vec![Objective::new(obj("o"), "axis", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(2.0).unwrap())];
        let contribs = vec![
            // big: Make (+2) ⇒ |2·2| = 4
            edge("big", "o", ContribForce::Make),
            // small: Help (+1) ⇒ |2·1| = 2
            edge("small", "o", ContribForce::Help),
        ];
        // Real (empty) status map: these edges are unguarded, so all are active.
        let st = statuses(&[]);

        // Old resolver, with no weight machinery, escalates this tie.
        assert!(matches!(
            resolve_conflict(&conflict, &map),
            Resolution::Escalate(_)
        ));

        // New weighted resolver breaks it: `big` has the larger magnitude.
        match resolve_conflict_weighted(&conflict, &map, &st, &contribs, &objs) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, big.id);
                assert!(d.losers.contains(&small.id));
                // TELEO-9: 2-claim conflict ⇒ single loser, consistent.
                assert_eq!(d.losers, vec![small.id.clone()]);
                assert_eq!(d.basis, DefeatBasis::GreaterContribution);
            }
            other => panic!("expected Resolved(GreaterContribution), got {other:?}"),
        }

        // Equal magnitudes ⇒ still Escalate (no unique maximum).
        let tie_contribs = vec![
            edge("big", "o", ContribForce::Make),
            edge("small", "o", ContribForce::Make),
        ];
        assert!(matches!(
            resolve_conflict_weighted(&conflict, &map, &st, &tie_contribs, &objs),
            Resolution::Escalate(_)
        ));
    }

    #[test]
    fn greater_contribution_respects_guards() {
        // Two priority-tied Soft non-Regulatory claims. `big` carries the
        // larger (Make, +2) contribution but it is GUARDED on a third claim
        // `gate` being Accepted; `small` carries a smaller (Help, +1) UNguarded
        // contribution. Under statuses where `gate` is NOT accepted, big's edge
        // is muted ⇒ its weighted magnitude is 0, so the smaller-but-active
        // `small` now wins the GreaterContribution tier. This proves guards
        // affect the tie-break (the empty-map bug would have let big win).
        let big = rc_claim(
            "big",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let small = rc_claim(
            "small",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let (conflict, map) = rc_conflict(&[big.clone(), small.clone()], &[]);

        let objs = vec![Objective::new(obj("o"), "axis", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(2.0).unwrap())];

        // big's strong edge is guarded on `gate == Accepted`.
        let guarded_big = Contribution {
            from: id("big"),
            to: obj("o"),
            force: ContribForce::Make,
            guard: Some(Guard {
                when: vec![GuardPredicate {
                    claim: id("gate"),
                    expect: ClaimStatus::Accepted,
                }],
            }),
        };
        let contribs = vec![guarded_big, edge("small", "o", ContribForce::Help)];

        // (a) Guard INACTIVE (gate rejected): big's edge mutes to 0, small's
        // active Help (+1)·2 = 2 wins. small beats big — the opposite of the
        // unguarded ordering.
        let gate_off = statuses(&[("gate", ClaimStatus::Rejected)]);
        match resolve_conflict_weighted(&conflict, &map, &gate_off, &contribs, &objs) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, small.id, "active small must beat muted big");
                assert!(d.losers.contains(&big.id));
                // TELEO-9: 2-claim conflict ⇒ single loser, consistent.
                assert_eq!(d.losers, vec![big.id.clone()]);
                assert_eq!(d.basis, DefeatBasis::GreaterContribution);
            }
            other => panic!("expected Resolved(small via GreaterContribution), got {other:?}"),
        }

        // (b) Guard ACTIVE (gate accepted): big's Make (+2)·2 = 4 fires and
        // beats small's 2 — confirming the guard, not a coincidence, drove (a).
        let gate_on = statuses(&[("gate", ClaimStatus::Accepted)]);
        match resolve_conflict_weighted(&conflict, &map, &gate_on, &contribs, &objs) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, big.id, "active big must beat small");
                assert_eq!(d.basis, DefeatBasis::GreaterContribution);
            }
            other => panic!("expected Resolved(big via GreaterContribution), got {other:?}"),
        }
    }

    #[test]
    fn pareto_escalates_on_near_equal_cross_objective() {
        // DEFER-TELEO-15 (dig 43): two priority-tied Soft claims whose weighted
        // magnitudes are within PARETO_REL_EPSILON of each other but which
        // contribute to DIFFERENT objectives. The magnitude comparison is
        // across incommensurable axes and too close to call ⇒ the resolver must
        // ESCALATE rather than fabricate a GreaterContribution winner.
        let a = rc_claim(
            "a",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let b = rc_claim(
            "b",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let (conflict, map) = rc_conflict(&[a.clone(), b.clone()], &[]);

        // Two DISTINCT objectives with near-equal large weights.
        // a → X (Make +2) ⇒ |2 · 1_000_000.0|   = 2_000_000.0
        // b → Y (Make +2) ⇒ |2 ·   999_999.5|   = 1_999_999.0
        // diff = 1.0 ; band = 1e-6 · 2_000_000 = 2.0 ⇒ 1.0 <= 2.0 (in band).
        // Active objective sets differ ({X} vs {Y}) ⇒ cross-objective ⇒ Escalate.
        let objs = vec![
            Objective::new(obj("o_x"), "axis x", Direction::Maximize)
                .unwrap()
                .with_weight(AxisWeight::new(1_000_000.0).unwrap()),
            Objective::new(obj("o_y"), "axis y", Direction::Maximize)
                .unwrap()
                .with_weight(AxisWeight::new(999_999.5).unwrap()),
        ];
        let contribs = vec![
            edge("a", "o_x", ContribForce::Make),
            edge("b", "o_y", ContribForce::Make),
        ];
        let st = statuses(&[]);

        assert!(
            matches!(
                resolve_conflict_weighted(&conflict, &map, &st, &contribs, &objs),
                Resolution::Escalate(_)
            ),
            "near-equal cross-objective magnitudes must escalate, not force a winner"
        );
    }

    #[test]
    fn pareto_resolves_clear_winner_unchanged() {
        // Regression guard for DEFER-TELEO-15: a CLEARLY different magnitude
        // (50% gap, far outside the 1e-6 band) still resolves with basis
        // GreaterContribution. The Pareto guard must only fire inside the band.
        let big = rc_claim(
            "big",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let small = rc_claim(
            "small",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let (conflict, map) = rc_conflict(&[big.clone(), small.clone()], &[]);

        // big: Make(+2)·2 = 4 ; small: Help(+1)·2 = 2 — a 50% gap (>> band).
        // Same single objective, but the magnitude difference alone keeps it
        // resolving (cross-objective is irrelevant once outside the band).
        let objs = vec![Objective::new(obj("o"), "axis", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(2.0).unwrap())];
        let contribs = vec![
            edge("big", "o", ContribForce::Make),
            edge("small", "o", ContribForce::Help),
        ];
        let st = statuses(&[]);

        match resolve_conflict_weighted(&conflict, &map, &st, &contribs, &objs) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, big.id);
                assert!(d.losers.contains(&small.id));
                assert_eq!(d.basis, DefeatBasis::GreaterContribution);
            }
            other => panic!("expected Resolved(GreaterContribution), got {other:?}"),
        }
    }

    #[test]
    fn pareto_resolves_same_objective_commensurable() {
        // Regression guard for DEFER-TELEO-15: magnitudes WITHIN the epsilon
        // band but contributing to the SAME objective set are commensurable —
        // the magnitude comparison is legitimate, so the resolver still picks
        // the unique strict-max winner. The Pareto guard must NOT fire here.
        let a = rc_claim(
            "a",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let b = rc_claim(
            "b",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let (conflict, map) = rc_conflict(&[a.clone(), b.clone()], &[]);

        // Both claims touch BOTH objectives {O1, O2} (identical active sets):
        // a → O1 Make(+2)·2_000_000 + O2 Make(+2)·1   = 4_000_002.0
        // b → O1 Make(+2)·2_000_000 + O2 Help(+1)·1   = 4_000_001.0
        // diff = 1.0 ; band = 1e-6 · 4_000_002 ≈ 4.0 ⇒ in band, BUT same
        // objective set ⇒ NOT cross-objective ⇒ Resolved (a wins).
        let objs = vec![
            Objective::new(obj("o1"), "axis 1", Direction::Maximize)
                .unwrap()
                .with_weight(AxisWeight::new(2_000_000.0).unwrap()),
            Objective::new(obj("o2"), "axis 2", Direction::Maximize)
                .unwrap()
                .with_weight(AxisWeight::new(1.0).unwrap()),
        ];
        let contribs = vec![
            edge("a", "o1", ContribForce::Make),
            edge("a", "o2", ContribForce::Make),
            edge("b", "o1", ContribForce::Make),
            edge("b", "o2", ContribForce::Help),
        ];
        let st = statuses(&[]);

        match resolve_conflict_weighted(&conflict, &map, &st, &contribs, &objs) {
            Resolution::Resolved(d) => {
                assert_eq!(d.winner, a.id, "commensurable near-equal still resolves");
                assert!(d.losers.contains(&b.id));
                assert_eq!(d.basis, DefeatBasis::GreaterContribution);
            }
            other => panic!("expected Resolved(GreaterContribution), got {other:?}"),
        }
    }

    #[test]
    fn rank_keeps_hard_and_regulatory_as_constraints() {
        // THE dig-41 wall proof. A Soft claim with a HUGE weighted desirability
        // and a Hard claim with ZERO contributions: the Hard claim sits in the
        // constraint tier, the Soft claim sits in `optimized`, and no score —
        // however large — promotes the Soft claim above the wall.
        let hard = rc_claim(
            "hard_correctness",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P3,
        );
        let soft = rc_claim(
            "soft_econ",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P0,
        );
        // Also a Regulatory-but-Soft claim: Regulatory ⇒ constraint regardless
        // of hardness.
        let reg = rc_claim(
            "reg",
            ClaimKind::Regulatory,
            Hardness::Soft,
            PriorityRank::P2,
        );

        // Astronomically large axis weight feeding the soft claim.
        let objs = vec![
            Objective::new(obj("o_econ"), "economy", Direction::Maximize)
                .unwrap()
                .with_weight(AxisWeight::new(1_000_000.0).unwrap()),
        ];
        let contribs = vec![edge("soft_econ", "o_econ", ContribForce::Make)];
        let st = BTreeMap::new();

        let ranked = rank_claims(
            &[hard.clone(), soft.clone(), reg.clone()],
            &st,
            &contribs,
            &objs,
        );

        // Partition is explicit and complementary.
        assert_eq!(ranked.constraints, vec![hard.id.clone(), reg.id.clone()]);
        assert_eq!(ranked.optimized.len(), 1);
        assert_eq!(ranked.optimized[0].0, soft.id.clone());
        assert_eq!(ranked.optimized[0].1, 2_000_000.0);

        // The Hard claim is a constraint and is NEVER scored / never in optimized.
        assert!(ranked.constraints.contains(&hard.id));
        assert!(!ranked.optimized.iter().any(|(cid, _)| *cid == hard.id));
        // The Regulatory-but-Soft claim is a constraint, never optimized.
        assert!(ranked.constraints.contains(&reg.id));
        assert!(!ranked.optimized.iter().any(|(cid, _)| *cid == reg.id));
        // The huge-desirability Soft claim is NOT in the constraint tier.
        assert!(!ranked.constraints.contains(&soft.id));
    }

    #[test]
    fn rank_optimized_sorted_desc_deterministic() {
        // Three Soft claims with distinct scores, plus a score tie broken by
        // ClaimId ascending.
        let a = rc_claim(
            "a",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let b = rc_claim(
            "b",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let c = rc_claim(
            "c",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let d = rc_claim(
            "d",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );

        let objs = vec![Objective::new(obj("o"), "axis", Direction::Maximize).unwrap()];
        let contribs = vec![
            edge("a", "o", ContribForce::Make), // +2
            edge("b", "o", ContribForce::Help), // +1
            edge("c", "o", ContribForce::Help), // +1 (ties with b)
                                                // d has no edge ⇒ 0
        ];
        let st = BTreeMap::new();
        let ranked = rank_claims(
            &[d.clone(), c.clone(), b.clone(), a.clone()],
            &st,
            &contribs,
            &objs,
        );

        let order: Vec<(&str, f64)> = ranked
            .optimized
            .iter()
            .map(|(cid, s)| (cid.as_str(), *s))
            .collect();
        // DESC by score; b before c on the score tie (ClaimId asc); d last.
        assert_eq!(order, vec![("a", 2.0), ("b", 1.0), ("c", 1.0), ("d", 0.0)]);
    }

    #[test]
    fn weighted_desirability_is_finite_on_huge_weight() {
        // AxisWeight::new accepts 1e308 (finite, positive). A Make (+2) edge
        // gives 2.0 * 1e308 = +inf at the single multiply. The per-multiply
        // guard skips the un-representable term, so the result is FINITE (here
        // 0.0 because the only term was dropped), never +inf.
        let st = BTreeMap::new();
        let objs = vec![Objective::new(obj("o"), "axis", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(1e308).unwrap())];
        let contribs = vec![edge("c", "o", ContribForce::Make)];

        let score = desirability_weighted(&id("c"), &st, &contribs, &objs);
        assert!(score.is_finite(), "score must be finite, got {score}");
        assert!(!score.is_nan());
        assert_eq!(score, 0.0); // the overflowing term was skipped, not saturated
    }

    #[test]
    fn weighted_desirability_no_nan_on_zero_weight_parent() {
        // Child weight 1e308 under a weight-0 parent. The child multiply
        // (2.0 * 1e308) overflows to +inf and the walk breaks BEFORE reaching
        // the 0-weight parent, so the poisonous `+inf * 0.0 = NaN` never
        // happens. Result is finite and NOT NaN.
        let st = BTreeMap::new();
        let child = Objective::new(obj("o_child"), "child", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(1e308).unwrap())
            .with_parent(obj("o_parent"));
        let parent = Objective::new(obj("o_parent"), "parent", Direction::Maximize)
            .unwrap()
            .with_weight(AxisWeight::new(0.0).unwrap());
        let objs = vec![child, parent];
        let contribs = vec![edge("c", "o_child", ContribForce::Make)];

        let score = desirability_weighted(&id("c"), &st, &contribs, &objs);
        assert!(!score.is_nan(), "score must not be NaN, got {score}");
        assert!(score.is_finite(), "score must be finite, got {score}");
        assert_eq!(score, 0.0);
    }

    // ------------------------------------------------------------------
    // stable_name — Wave 5 additions (ClaimKind, Modality, Hardness,
    // SourceOriginKind, SourceLocator)
    // ------------------------------------------------------------------

    #[test]
    fn claim_kind_stable_names_frozen() {
        // Frozen wire contract — these strings MUST NOT change.
        assert_eq!(ClaimKind::Requirement.stable_name(), "requirement");
        assert_eq!(ClaimKind::Policy.stable_name(), "policy");
        assert_eq!(ClaimKind::Decision.stable_name(), "decision");
        assert_eq!(ClaimKind::BestPractice.stable_name(), "best_practice");
        assert_eq!(ClaimKind::DesignRule.stable_name(), "design_rule");
        assert_eq!(ClaimKind::ApiContract.stable_name(), "api_contract");
        assert_eq!(ClaimKind::DataLineage.stable_name(), "data_lineage");
        assert_eq!(ClaimKind::CodeContract.stable_name(), "code_contract");
        assert_eq!(
            ClaimKind::TemporalWorkflow.stable_name(),
            "temporal_workflow"
        );
        assert_eq!(ClaimKind::Regulatory.stable_name(), "regulatory");

        // No two variants share a stable_name.
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for n in [
            ClaimKind::Requirement.stable_name(),
            ClaimKind::Policy.stable_name(),
            ClaimKind::Decision.stable_name(),
            ClaimKind::BestPractice.stable_name(),
            ClaimKind::DesignRule.stable_name(),
            ClaimKind::ApiContract.stable_name(),
            ClaimKind::DataLineage.stable_name(),
            ClaimKind::CodeContract.stable_name(),
            ClaimKind::TemporalWorkflow.stable_name(),
            ClaimKind::Regulatory.stable_name(),
        ] {
            assert!(seen.insert(n), "duplicate ClaimKind stable_name {n:?}");
        }
    }

    #[test]
    fn modality_stable_names_frozen() {
        // Frozen wire contract — these strings MUST NOT change.
        assert_eq!(Modality::Must.stable_name(), "must");
        assert_eq!(Modality::Should.stable_name(), "should");
        assert_eq!(Modality::May.stable_name(), "may");
        assert_eq!(Modality::MustNot.stable_name(), "must_not");

        // No two variants share a stable_name.
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for n in [
            Modality::Must.stable_name(),
            Modality::Should.stable_name(),
            Modality::May.stable_name(),
            Modality::MustNot.stable_name(),
        ] {
            assert!(seen.insert(n), "duplicate Modality stable_name {n:?}");
        }
    }

    #[test]
    fn hardness_stable_names_frozen() {
        // Frozen wire contract — these strings MUST NOT change.
        assert_eq!(Hardness::Hard.stable_name(), "hard");
        assert_eq!(Hardness::Soft.stable_name(), "soft");

        // No two variants share a stable_name.
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for n in [Hardness::Hard.stable_name(), Hardness::Soft.stable_name()] {
            assert!(seen.insert(n), "duplicate Hardness stable_name {n:?}");
        }
    }

    #[test]
    fn source_origin_kind_stable_names_frozen() {
        // Frozen wire contract — these strings MUST NOT change.
        assert_eq!(SourceOriginKind::Markdown.stable_name(), "markdown");
        assert_eq!(SourceOriginKind::GoogleDoc.stable_name(), "google_doc");
        assert_eq!(SourceOriginKind::Pdf.stable_name(), "pdf");
        assert_eq!(SourceOriginKind::Image.stable_name(), "image");
        assert_eq!(SourceOriginKind::Audio.stable_name(), "audio");
        assert_eq!(SourceOriginKind::Figma.stable_name(), "figma");
        assert_eq!(SourceOriginKind::OpenApi.stable_name(), "open_api");
        assert_eq!(SourceOriginKind::JsonSchema.stable_name(), "json_schema");
        assert_eq!(SourceOriginKind::AsyncApi.stable_name(), "async_api");
        assert_eq!(SourceOriginKind::GraphQl.stable_name(), "graphql");
        assert_eq!(SourceOriginKind::Protobuf.stable_name(), "protobuf");
        assert_eq!(SourceOriginKind::Code.stable_name(), "code");
        assert_eq!(SourceOriginKind::Issue.stable_name(), "issue");
        assert_eq!(SourceOriginKind::Chat.stable_name(), "chat");
        // Other: tag is always "other" regardless of the payload string.
        assert_eq!(
            SourceOriginKind::Other("custom-format".to_owned()).stable_name(),
            "other"
        );

        // No two non-Other variants share a stable_name.
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for n in [
            SourceOriginKind::Markdown.stable_name(),
            SourceOriginKind::GoogleDoc.stable_name(),
            SourceOriginKind::Pdf.stable_name(),
            SourceOriginKind::Image.stable_name(),
            SourceOriginKind::Audio.stable_name(),
            SourceOriginKind::Figma.stable_name(),
            SourceOriginKind::OpenApi.stable_name(),
            SourceOriginKind::JsonSchema.stable_name(),
            SourceOriginKind::AsyncApi.stable_name(),
            SourceOriginKind::GraphQl.stable_name(),
            SourceOriginKind::Protobuf.stable_name(),
            SourceOriginKind::Code.stable_name(),
            SourceOriginKind::Issue.stable_name(),
            SourceOriginKind::Chat.stable_name(),
        ] {
            assert!(
                seen.insert(n),
                "duplicate SourceOriginKind stable_name {n:?}"
            );
        }
    }

    #[test]
    fn source_locator_stable_names_frozen() {
        // Frozen wire contract — these tag strings MUST NOT change.
        // Payload-carrying variants: tag-only, payload is dropped by stable_name.
        assert_eq!(
            SourceLocator::Markdown {
                heading_path: vec!["Intro".to_owned()],
                line_start: 1,
                line_end: 5,
            }
            .stable_name(),
            "markdown"
        );
        assert_eq!(
            SourceLocator::Pdf {
                page: 3,
                block: None,
            }
            .stable_name(),
            "pdf"
        );
        assert_eq!(
            SourceLocator::ImageRegion {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            }
            .stable_name(),
            "image_region"
        );
        assert_eq!(
            SourceLocator::AudioRange {
                start_ms: 0,
                end_ms: 5000,
                speaker: None,
            }
            .stable_name(),
            "audio_range"
        );
        assert_eq!(
            SourceLocator::CodeRange {
                path: "src/main.rs".to_owned(),
                symbol: Some("fn main".to_owned()),
                line_start: 1,
                line_end: 10,
            }
            .stable_name(),
            "code_range"
        );
        // Payload-free variant.
        assert_eq!(SourceLocator::WholeArtifact.stable_name(), "whole_artifact");
        // Other: tag is always "other" regardless of the payload string.
        assert_eq!(
            SourceLocator::Other("custom".to_owned()).stable_name(),
            "other"
        );

        // No two non-Other variant tags share a stable_name.
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for n in [
            "markdown",
            "pdf",
            "image_region",
            "audio_range",
            "code_range",
            "whole_artifact",
        ] {
            assert!(seen.insert(n), "duplicate SourceLocator stable_name {n:?}");
        }
    }

    #[test]
    fn rank_sorts_nonfinite_or_extreme_last() {
        // A claim whose contribution overflows (skipped ⇒ low score) must NOT
        // displace legitimately-ranked finite claims to the top. Here `huge`
        // has an overflowing 1e308 edge (skipped ⇒ score 0), while `good` has a
        // normal Make (+2)·1 = 2 edge. `good` must rank FIRST, `huge` after it —
        // the pathological claim does not jump the queue.
        let good = rc_claim(
            "good",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let huge = rc_claim(
            "huge",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );
        let mid = rc_claim(
            "mid",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P1,
        );

        let objs = vec![
            Objective::new(obj("o_norm"), "norm", Direction::Maximize).unwrap(),
            Objective::new(obj("o_huge"), "huge", Direction::Maximize)
                .unwrap()
                .with_weight(AxisWeight::new(1e308).unwrap()),
        ];
        let contribs = vec![
            edge("good", "o_norm", ContribForce::Make), // +2
            edge("mid", "o_norm", ContribForce::Help),  // +1
            edge("huge", "o_huge", ContribForce::Make), // overflow ⇒ skipped ⇒ 0
        ];
        let st = BTreeMap::new();
        let ranked = rank_claims(
            &[huge.clone(), good.clone(), mid.clone()],
            &st,
            &contribs,
            &objs,
        );

        // Every score is finite — the central soundness guarantee.
        for (cid, s) in &ranked.optimized {
            assert!(s.is_finite(), "{cid} scored non-finite {s}");
        }
        let order: Vec<(&str, f64)> = ranked
            .optimized
            .iter()
            .map(|(cid, s)| (cid.as_str(), *s))
            .collect();
        // Sane DESC ordering: good(2) > mid(1) > huge(0). The overflow claim is
        // LAST, never first.
        assert_eq!(order, vec![("good", 2.0), ("mid", 1.0), ("huge", 0.0)]);
        assert_eq!(
            order.last().unwrap().0,
            "huge",
            "overflow claim must rank last"
        );
    }

    // ------------------------------------------------------------------
    // Issue #269 (self-reversal step 7, batch 1): tests of today's
    // behaviour of the public API that no test covered.
    // ------------------------------------------------------------------

    #[test]
    fn id_types_reject_invalid_identifiers_and_keep_the_text() {
        // Every id type shares one rule; the label names the type.
        assert_eq!(ArtifactId::new(""), Err(ValidationError::Empty("artifact")));
        assert_eq!(SegmentId::new(" "), Err(ValidationError::Empty("segment")));
        assert_eq!(PersonId::new("\t"), Err(ValidationError::Empty("person")));
        assert_eq!(ClaimId::new(""), Err(ValidationError::Empty("claim")));
        assert_eq!(
            AssertionId::new(""),
            Err(ValidationError::Empty("assertion"))
        );
        assert_eq!(
            OntologyTermId::new(""),
            Err(ValidationError::Empty("ontology term"))
        );
        assert_eq!(ConflictId::new(""), Err(ValidationError::Empty("conflict")));
        assert_eq!(WaiverId::new(""), Err(ValidationError::Empty("waiver")));
        assert_eq!(OracleId::new(""), Err(ValidationError::Empty("oracle")));
        assert_eq!(
            SolverRunId::new(""),
            Err(ValidationError::Empty("solver run"))
        );
        assert_eq!(
            DriftEventId::new(""),
            Err(ValidationError::Empty("drift event"))
        );
        assert_eq!(
            ObjectiveId::new(""),
            Err(ValidationError::Empty("objective"))
        );

        for edged in [" claim_a", "claim_a ", "\nclaim_a"] {
            assert_eq!(
                ClaimId::new(edged),
                Err(ValidationError::InvalidIdentifier {
                    label: "claim",
                    value: edged.to_owned(),
                    reason: "must not have leading or trailing whitespace",
                })
            );
        }
        for separated in ["a\\b", "a\nb", "a|b", "a,b", "a:b"] {
            assert_eq!(
                ClaimId::new(separated),
                Err(ValidationError::InvalidIdentifier {
                    label: "claim",
                    value: separated.to_owned(),
                    reason: "must not contain the separator characters \\ newline | , :",
                })
            );
        }
        // Interior spaces, dots, dashes and non-ASCII letters are accepted
        // and kept verbatim by `as_str` and `Display`.
        for kept in ["claim a", "claim-a.b", "заявка_1"] {
            let id = ClaimId::new(kept).unwrap();
            assert_eq!(id.as_str(), kept);
            assert_eq!(id.to_string(), kept);
        }
    }

    #[test]
    fn priority_rank_new_parse_label_and_label_round_trip() {
        for rank in 0..=3_u8 {
            let priority = PriorityRank::new(rank).unwrap();
            assert_eq!(priority.rank(), rank);
            assert_eq!(PriorityRank::parse_label(priority.label()), Ok(priority));
            assert_eq!(priority.to_string(), priority.label());
        }
        for rank in 4..=u8::MAX {
            assert_eq!(PriorityRank::new(rank), None);
        }
        assert_eq!(
            [
                PriorityRank::P0.label(),
                PriorityRank::P1.label(),
                PriorityRank::P2.label(),
                PriorityRank::P3.label(),
            ],
            ["P0", "P1", "P2", "P3"]
        );
        assert!(PriorityRank::P0 < PriorityRank::P1);
        assert!(PriorityRank::P1 < PriorityRank::P2);
        assert!(PriorityRank::P2 < PriorityRank::P3);
        for label in ["p1", " P1", "P1 ", "P4", "P01", "1", ""] {
            assert_eq!(
                PriorityRank::parse_label(label),
                Err(ValidationError::InvalidPriorityLabel(label.to_owned()))
            );
        }
    }

    #[test]
    fn person_and_owner_builders_and_the_email_rule() {
        let person = Person::new(PersonId::new("alice").unwrap(), "alice@example.com").unwrap();
        assert_eq!(person.email, "alice@example.com");
        assert_eq!(person.display_name, None);
        assert_eq!(person.team, None);
        assert!(person.active);
        let person = person.with_display_name("Alice").with_team("checkout");
        assert_eq!(person.display_name.as_deref(), Some("Alice"));
        assert_eq!(person.team.as_deref(), Some("checkout"));

        let owner: Owner = OwnerRef::new("bob@example.com").unwrap();
        assert_eq!(owner.person_id, None);
        let owner = owner.with_person_id(PersonId::new("bob").unwrap());
        assert_eq!(owner.person_id, Some(PersonId::new("bob").unwrap()));

        for valid in ["a@b.c", "first.last@mail.example.org"] {
            assert!(OwnerRef::new(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "", "a", " a@b.c", "a@b.c ", "@b.c", "a@bc", "a@.bc", "a@bc.", "a@b@c.d",
        ] {
            assert_eq!(
                OwnerRef::new(invalid),
                Err(ValidationError::InvalidEmail(invalid.to_owned()))
            );
            assert_eq!(
                Person::new(PersonId::new("p").unwrap(), invalid),
                Err(ValidationError::InvalidEmail(invalid.to_owned()))
            );
        }
    }

    #[test]
    fn source_artifact_segment_and_span_constructors() {
        let artifact_id = ArtifactId::new("doc").unwrap();
        assert_eq!(
            SourceArtifact::new(artifact_id.clone(), SourceOriginKind::Markdown, " ", "h"),
            Err(ValidationError::Empty("source artifact uri"))
        );
        assert_eq!(
            SourceArtifact::new(artifact_id.clone(), SourceOriginKind::Markdown, "u", ""),
            Err(ValidationError::Empty("source artifact content hash"))
        );
        let artifact = SourceArtifact::new(
            artifact_id.clone(),
            SourceOriginKind::Pdf,
            "docs/a.pdf",
            "sha256:00",
        )
        .unwrap();
        assert_eq!(artifact.version, 1);
        assert_eq!(artifact.mime_type, None);
        assert_eq!(artifact.previous_version, None);
        assert_eq!(artifact.uri, "docs/a.pdf");
        assert_eq!(artifact.content_hash, "sha256:00");

        let segment_id = SegmentId::new("seg").unwrap();
        assert_eq!(
            SourceSegment::new(
                segment_id.clone(),
                artifact_id.clone(),
                SourceLocator::Pdf {
                    page: 0,
                    block: None
                },
            ),
            Err(ValidationError::InvalidRange("pdf page"))
        );
        let segment = SourceSegment::new(
            segment_id.clone(),
            artifact_id.clone(),
            SourceLocator::WholeArtifact,
        )
        .unwrap();
        assert_eq!(segment.normalized_text, None);
        assert_eq!(segment.locator, SourceLocator::WholeArtifact);

        let span = SourceSpan::new(artifact_id.clone(), segment_id.clone());
        assert_eq!(span.artifact_id, artifact_id);
        assert_eq!(span.segment_id, segment_id);
    }

    #[test]
    fn source_locator_validate_bounds_each_variant() {
        let markdown = |line_start, line_end| SourceLocator::Markdown {
            heading_path: Vec::new(),
            line_start,
            line_end,
        };
        let code = |line_start, line_end| SourceLocator::CodeRange {
            path: "src/lib.rs".to_owned(),
            symbol: None,
            line_start,
            line_end,
        };
        for (start, end) in [(0, 0), (0, 5), (5, 4)] {
            assert_eq!(
                markdown(start, end).validate(),
                Err(ValidationError::InvalidRange("source line range"))
            );
            assert_eq!(
                code(start, end).validate(),
                Err(ValidationError::InvalidRange("source line range"))
            );
        }
        for (start, end) in [(1, 1), (3, 9)] {
            assert_eq!(markdown(start, end).validate(), Ok(()));
            assert_eq!(code(start, end).validate(), Ok(()));
        }
        assert_eq!(
            SourceLocator::Pdf {
                page: 0,
                block: None
            }
            .validate(),
            Err(ValidationError::InvalidRange("pdf page"))
        );
        assert_eq!(
            SourceLocator::Pdf {
                page: 1,
                block: None
            }
            .validate(),
            Ok(())
        );
        let region = |width, height| SourceLocator::ImageRegion {
            x: 0,
            y: 0,
            width,
            height,
        };
        assert_eq!(
            region(0, 4).validate(),
            Err(ValidationError::InvalidRange("image region"))
        );
        assert_eq!(
            region(4, 0).validate(),
            Err(ValidationError::InvalidRange("image region"))
        );
        assert_eq!(region(1, 1).validate(), Ok(()));
        let audio = |start_ms, end_ms| SourceLocator::AudioRange {
            start_ms,
            end_ms,
            speaker: None,
        };
        assert_eq!(
            audio(10, 10).validate(),
            Err(ValidationError::InvalidRange("audio range"))
        );
        assert_eq!(
            audio(10, 9).validate(),
            Err(ValidationError::InvalidRange("audio range"))
        );
        assert_eq!(audio(0, 1).validate(), Ok(()));
        assert_eq!(SourceLocator::WholeArtifact.validate(), Ok(()));
        assert_eq!(SourceLocator::Other(String::new()).validate(), Ok(()));
    }

    #[test]
    fn confidence_and_axis_weight_bounds() {
        for value in [0.0, 0.5, 1.0] {
            assert_eq!(Confidence::new(value).unwrap().get(), value);
        }
        for value in [-0.1, 1.000_001, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(matches!(
                Confidence::new(value),
                Err(ValidationError::InvalidConfidence(_))
            ));
        }
        for value in [0.0, 0.25, 1.0, 1e308] {
            assert_eq!(AxisWeight::new(value).unwrap().get(), value);
        }
        for value in [-1e-12, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                AxisWeight::new(value),
                Err(ValidationError::InvalidRange("axis weight"))
            );
        }
        assert_eq!(AxisWeight::default().get(), 1.0);
    }

    #[test]
    fn source_origin_and_locator_stable_names_ignore_the_payload() {
        assert_eq!(
            SourceOriginKind::Other("anything".to_owned()).stable_name(),
            "other"
        );
        assert_eq!(SourceLocator::Other("x".to_owned()).stable_name(), "other");
        assert_eq!(
            SourceLocator::Markdown {
                heading_path: vec!["H".to_owned()],
                line_start: 1,
                line_end: 2,
            }
            .stable_name(),
            "markdown"
        );
    }

    #[test]
    fn claim_new_defaults_and_validate_order_of_refusals() {
        assert_eq!(
            Claim::new(id("c"), "  ", PriorityRank::P1, owner()),
            Err(ValidationError::Empty("claim title"))
        );
        let mut claim = Claim::new(id("c"), "Title", PriorityRank::P2, owner()).unwrap();
        assert_eq!(claim.kind, ClaimKind::Requirement);
        assert_eq!(claim.status, ClaimStatus::Proposed);
        assert_eq!(claim.modality, Modality::Must);
        assert_eq!(claim.hardness, Hardness::Hard);
        assert_eq!(claim.priority, PriorityRank::P2);
        assert!(claim.scope.is_empty());
        assert!(claim.subject.is_none());
        assert!(claim.assertions.is_empty());
        assert!(claim.source_spans.is_empty());
        assert!(claim.rationale.is_none());
        assert!(claim.supersedes.is_empty());
        // A proposed hard claim with nothing else validates.
        assert_eq!(claim.validate(), Ok(()));
        // An accepted SOFT claim needs no provenance, scope or assertion.
        claim.status = ClaimStatus::Accepted;
        claim.hardness = Hardness::Soft;
        assert_eq!(claim.validate(), Ok(()));
        // An accepted hard claim: provenance first, then scope, then assertions.
        claim.hardness = Hardness::Hard;
        assert_eq!(
            claim.validate(),
            Err(ValidationError::MissingProvenance(id("c")))
        );
        let mut assertion = assertion_with(
            "a1",
            Profile::TextIntent,
            "color",
            AssertionOperator::Equals,
            Value::String("red".to_owned()),
        );
        // An assertion-level span alone is provenance enough.
        assertion.add_source_span(span());
        assert_eq!(assertion.source_spans, vec![span()]);
        let mut with_assertion = claim.clone();
        with_assertion.add_assertion(assertion.clone());
        assert_eq!(
            with_assertion.validate(),
            Err(ValidationError::MissingScope(id("c")))
        );
        with_assertion.scope.insert("surface", "web").unwrap();
        assert_eq!(with_assertion.validate(), Ok(()));
        claim.add_source_span(span());
        claim.scope.insert("surface", "web").unwrap();
        assert_eq!(
            claim.validate(),
            Err(ValidationError::MissingAssertions(id("c")))
        );
        // The title and the owner email are checked before everything else,
        // whatever the status.
        let mut bad = claim.clone();
        bad.title = " ".to_owned();
        assert_eq!(bad.validate(), Err(ValidationError::Empty("claim title")));
        let mut bad = claim.clone();
        bad.owner.email = "nobody".to_owned();
        assert_eq!(
            bad.validate(),
            Err(ValidationError::InvalidEmail("nobody".to_owned()))
        );
        // A duplicate assertion id is refused for a proposed claim too.
        let mut proposed = Claim::new(id("p"), "Proposed", PriorityRank::P3, owner()).unwrap();
        proposed.add_assertion(assertion.clone());
        proposed.add_assertion(assertion);
        assert_eq!(
            proposed.validate(),
            Err(ValidationError::DuplicateAssertionId(
                AssertionId::new("a1").unwrap()
            ))
        );
    }

    #[test]
    fn semantic_fingerprint_line_format_keeps_duplicates_and_value_key_projection() {
        let one = fp_claim(vec![assertion_with(
            "a1",
            Profile::DesignUi,
            "color",
            AssertionOperator::NotEquals,
            Value::String("red".to_owned()),
        )]);
        assert_eq!(
            one.semantic_fingerprint(),
            format!("{FP_HEADER}\ndesign_ui||color|not_equals|string:red|")
        );
        // The id is not part of it, and two equal assertions give two lines.
        let mut second = one.assertions[0].clone();
        second.id = AssertionId::new("a2").unwrap();
        assert_eq!(
            fp_claim(vec![second.clone()]).semantic_fingerprint(),
            one.semantic_fingerprint()
        );
        let twice = fp_claim(vec![one.assertions[0].clone(), second]);
        assert_eq!(
            twice.semantic_fingerprint(),
            format!(
                "{FP_HEADER}\n{line}\n{line}",
                line = "design_ui||color|not_equals|string:red|"
            )
        );

        // Every optional field filled in.
        let mut full = one.clone();
        full.subject = Some(
            Subject::new("door")
                .unwrap()
                .with_selector("term", "shop.Door")
                .unwrap(),
        );
        full.add_source_span(span());
        full.assertions[0].condition = Some("forall d : Door && where d.a == 1".to_owned());
        assert_eq!(
            full.semantic_fingerprint(),
            format!(
                "requirement|proposed|hard|must|P1|alice@example.com|door{{term:shop.Door}}|{}:{}\n\
                 design_ui||color|not_equals|string:red|forall d \\: Door && where d.a == 1",
                span().artifact_id,
                span().segment_id
            )
        );

        assert_eq!(value_key(&Value::Null), "null");
        assert_eq!(value_key(&Value::Bool(true)), "true");
        assert_eq!(value_key(&Value::Integer(-3)), "-3");
        assert_eq!(value_key(&Value::Float(1.5)), "1.5");
        assert_eq!(value_key(&Value::Float(f64::NAN)), "NaN");
        assert_eq!(
            value_key(&Value::String("a,b:c|d\\e\nf".to_owned())),
            "a\\,b\\:c\\|d\\\\e\\nf"
        );
        assert_eq!(
            value_key(&Value::List(vec![
                Value::Integer(1),
                Value::String("x,y".to_owned())
            ])),
            "[1,x\\,y]"
        );
        let mut map = BTreeMap::new();
        map.insert("b".to_owned(), Value::Bool(false));
        map.insert("a:".to_owned(), Value::Integer(1));
        assert_eq!(value_key(&Value::Map(map)), "{a\\::1,b:false}");
        assert_eq!(value_key(&Value::List(Vec::new())), "[]");
        assert_eq!(value_key(&Value::Map(BTreeMap::new())), "{}");
    }

    #[test]
    fn assertion_subject_scope_and_value_rules() {
        let aid = || AssertionId::new("a1").unwrap();
        let new = |property: &str| {
            Assertion::new(
                aid(),
                Profile::ApiContract,
                property,
                AssertionOperator::Equals,
                Value::Null,
            )
        };
        assert_eq!(new(" "), Err(ValidationError::Empty("assertion property")));
        for bad in ["a\\b", "a\nb", "a|b", "a,b", "a:b"] {
            assert_eq!(
                new(bad),
                Err(ValidationError::InvalidIdentifier {
                    label: "assertion property",
                    value: bad.to_owned(),
                    reason: "must not contain the separator characters \\ newline | , :",
                })
            );
        }
        let assertion = new("status.code").unwrap();
        assert_eq!(assertion.subject, None);
        assert_eq!(assertion.condition, None);
        assert!(assertion.source_spans.is_empty());
        assert_eq!(assertion.confidence, None);

        assert_eq!(
            Subject::new(" "),
            Err(ValidationError::Empty("subject entity_type"))
        );
        let subject = Subject::new("Button").unwrap();
        assert!(subject.selector.is_empty());
        assert_eq!(
            subject.clone().with_selector(" ", "v"),
            Err(ValidationError::Empty("subject selector key"))
        );
        assert_eq!(
            subject.clone().with_selector("k", ""),
            Err(ValidationError::Empty("subject selector value"))
        );
        let subject = subject
            .with_selector("role", "cta")
            .unwrap()
            .with_selector("role", "primary")
            .unwrap();
        assert_eq!(subject.selector.len(), 1);
        assert_eq!(subject.selector["role"], "primary");

        let mut scope = Scope::new();
        assert!(scope.is_empty());
        assert_eq!(scope, Scope::default());
        assert_eq!(
            scope.insert("", "v"),
            Err(ValidationError::Empty("scope key"))
        );
        assert_eq!(
            scope.insert("k", " "),
            Err(ValidationError::Empty("scope value"))
        );
        assert!(scope.is_empty());
        scope.insert("surface", "web").unwrap();
        scope.insert("market", "eu").unwrap();
        scope.insert("surface", "app").unwrap();
        assert!(!scope.is_empty());
        let dims: Vec<(&str, &str)> = scope
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(dims, vec![("market", "eu"), ("surface", "app")]);

        assert!(Value::Null.is_empty());
        assert!(Value::String(String::new()).is_empty());
        assert!(Value::List(Vec::new()).is_empty());
        assert!(Value::Map(BTreeMap::new()).is_empty());
        assert!(!Value::Bool(false).is_empty());
        assert!(!Value::Integer(0).is_empty());
        assert!(!Value::Float(0.0).is_empty());
        assert!(!Value::String("x".to_owned()).is_empty());
        assert!(!Value::List(vec![Value::Null]).is_empty());
    }

    #[test]
    fn waiver_validate_checks_email_then_rationale_then_scope() {
        let mut scope = Scope::new();
        scope.insert("surface", "web").unwrap();
        let waiver = Waiver {
            id: WaiverId::new("waiver_1").unwrap(),
            conflict_id: ConflictId::new("conflict_1").unwrap(),
            approved_by: owner(),
            rationale: "known gap".to_owned(),
            scope,
            expires_at: None,
        };
        assert_eq!(waiver.validate(), Ok(()));
        let mut bad = waiver.clone();
        bad.approved_by.email = "x".to_owned();
        bad.rationale = String::new();
        assert_eq!(
            bad.validate(),
            Err(ValidationError::InvalidEmail("x".to_owned()))
        );
        let mut bad = waiver.clone();
        bad.rationale = "  ".to_owned();
        bad.scope = Scope::new();
        assert_eq!(
            bad.validate(),
            Err(ValidationError::Empty("waiver rationale"))
        );
        let mut bad = waiver;
        bad.scope = Scope::new();
        assert_eq!(bad.validate(), Err(ValidationError::Empty("waiver scope")));
    }

    #[test]
    fn validation_error_display_texts() {
        let cid = id("c1");
        let cases: Vec<(ValidationError, &str)> = vec![
            (
                ValidationError::Empty("claim title"),
                "claim title must not be empty",
            ),
            (
                ValidationError::InvalidIdentifier {
                    label: "claim",
                    value: "a b ".to_owned(),
                    reason: "r",
                },
                "invalid claim identifier \"a b \": r",
            ),
            (
                ValidationError::InvalidEmail("x".to_owned()),
                "invalid owner email: x",
            ),
            (
                ValidationError::InvalidPriorityLabel("P9".to_owned()),
                "invalid priority label: P9",
            ),
            (
                ValidationError::InvalidRange("pdf page"),
                "invalid pdf page",
            ),
            (
                ValidationError::InvalidConfidence(1.5),
                "confidence must be finite and within [0, 1], got 1.5",
            ),
            (
                ValidationError::MissingProvenance(cid.clone()),
                "accepted hard claim c1 must have source provenance",
            ),
            (
                ValidationError::MissingScope(cid.clone()),
                "accepted hard claim c1 must have explicit scope",
            ),
            (
                ValidationError::MissingAssertions(cid),
                "accepted hard claim c1 must contain assertions",
            ),
            (
                ValidationError::DuplicateAssertionId(AssertionId::new("a1").unwrap()),
                "duplicate assertion id: a1",
            ),
        ];
        for (error, text) in cases {
            assert_eq!(error.to_string(), text);
        }
    }

    #[test]
    fn objective_builders_and_contrib_force_signs() {
        let objective = Objective::new(obj("o_speed"), "speed", Direction::Maximize).unwrap();
        assert_eq!(objective.weight, AxisWeight::default());
        assert_eq!(objective.parent, None);
        let objective = objective
            .with_weight(AxisWeight::new(0.0).unwrap())
            .with_parent(obj("o_root"))
            .with_parent(obj("o_mission"));
        assert_eq!(objective.weight.get(), 0.0);
        assert_eq!(objective.parent, Some(obj("o_mission")));
        assert_eq!(objective.name, "speed");
        assert_eq!(objective.direction, Direction::Maximize);
        // A positive force helps, a negative force hurts; Make and Break
        // weigh twice as much as Help and Hurt.
        for force in [
            ContribForce::Make,
            ContribForce::Help,
            ContribForce::Hurt,
            ContribForce::Break,
        ] {
            let weight = force.signed_weight();
            assert_eq!(
                weight > 0,
                matches!(force, ContribForce::Make | ContribForce::Help)
            );
            assert_eq!(
                weight.abs() == 2,
                matches!(force, ContribForce::Make | ContribForce::Break)
            );
        }
    }

    #[test]
    fn guard_with_an_absent_claim_is_inactive_and_contribution_without_guard_counts() {
        let guard = Guard {
            when: vec![GuardPredicate {
                claim: id("absent"),
                expect: ClaimStatus::Proposed,
            }],
        };
        assert!(!guard.is_active(&statuses(&[("other", ClaimStatus::Proposed)])));
        assert_eq!(Guard::unconditional(), Guard::default());
        // An edge with `guard: None` is always active; an edge whose guard
        // is inactive adds nothing.
        let contributions = vec![
            edge("c", "o", ContribForce::Help),
            Contribution {
                from: id("c"),
                to: obj("o"),
                force: ContribForce::Make,
                guard: Some(guard),
            },
        ];
        assert_eq!(
            explain(&id("c"), &BTreeMap::new(), &contributions),
            vec![(obj("o"), ContribForce::Help)]
        );
    }

    #[test]
    fn resolve_conflict_bases_loser_basis_and_escalation_owner_order() {
        // Hard beats Soft on HarderClaim even when the soft claim is P0.
        let hard = rc_claim(
            "hard",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P3,
        );
        let soft = rc_claim(
            "soft",
            ClaimKind::Requirement,
            Hardness::Soft,
            PriorityRank::P0,
        );
        let (conflict, map) = rc_conflict(&[soft.clone(), hard.clone()], &[]);
        let Resolution::Resolved(defeat) = resolve_conflict(&conflict, &map) else {
            panic!("expected Resolved");
        };
        assert_eq!(defeat.winner, id("hard"));
        assert_eq!(defeat.losers, vec![id("soft")]);
        assert_eq!(defeat.basis, DefeatBasis::HarderClaim);
        assert_eq!(
            defeat.loser_basis(&id("soft")),
            Some(DefeatBasis::HarderClaim)
        );
        assert_eq!(defeat.loser_basis(&id("hard")), None);
        assert_eq!(defeat.loser_basis(&id("nobody")), None);

        // Two hard claims: the lower rank wins on HigherPriority; a third,
        // soft claim falls on HarderClaim.
        let p1 = rc_claim(
            "p1",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P1,
        );
        let p2 = rc_claim(
            "p2",
            ClaimKind::Requirement,
            Hardness::Hard,
            PriorityRank::P2,
        );
        let (conflict, map) = rc_conflict(&[p2.clone(), soft.clone(), p1.clone()], &[]);
        let Resolution::Resolved(defeat) = resolve_conflict(&conflict, &map) else {
            panic!("expected Resolved");
        };
        assert_eq!(defeat.winner, id("p1"));
        assert_eq!(defeat.basis, DefeatBasis::HigherPriority);
        assert_eq!(defeat.losers, vec![id("p2"), id("soft")]);
        assert_eq!(
            defeat.loser_bases,
            vec![DefeatBasis::HigherPriority, DefeatBasis::HarderClaim]
        );

        // One claim only: escalate to its owner, then to the
        // decision_required_from owners, in order and without repeats.
        let (conflict, map) = rc_conflict(std::slice::from_ref(&p1), &["chief", "p1", "chief"]);
        match resolve_conflict(&conflict, &map) {
            Resolution::Escalate(owners) => {
                let emails: Vec<&str> = owners.iter().map(|o| o.email.as_str()).collect();
                assert_eq!(emails, vec!["p1@example.com", "chief@example.com"]);
            }
            other => panic!("expected Escalate, got {other:?}"),
        }
        assert_eq!(PARETO_REL_EPSILON, 1e-6);
    }

    #[test]
    fn code_sha256_reader_and_length_prefixed_parts() {
        use crate::code::{sha256, sha256_parts, sha256_reader};
        let data: Vec<u8> = (0..20_000_u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(sha256_reader(&data[..]).unwrap(), sha256(&data));
        assert_eq!(sha256_reader(&b""[..]).unwrap(), sha256(b""));
        let digest = sha256(b"abc");
        assert_eq!(digest.len(), 64);
        assert!(digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        // Each part is preceded by its length as 8 big-endian bytes.
        let mut framed = Vec::new();
        for part in [&b"ab"[..], &b""[..], &b"c"[..]] {
            framed.extend_from_slice(&(part.len() as u64).to_be_bytes());
            framed.extend_from_slice(part);
        }
        assert_eq!(sha256_parts(&[b"ab", b"", b"c"]), sha256(&framed));
        assert_eq!(sha256_parts(&[]), sha256(b""));
    }

    #[test]
    fn intent_normalize_hmac_and_salt_kid_shapes() {
        use crate::intent::{hmac_sha256, normalize_quote, salt_kid};
        assert_eq!(normalize_quote("a\r\nb\rc"), "a\nb\nc");
        assert_eq!(normalize_quote("  a \t  b  "), "a b");
        assert_eq!(normalize_quote("\n\n a \n\n\n b \n\n"), "a\n\n\nb");
        assert_eq!(normalize_quote(""), "");
        let mac = hmac_sha256(b"key", b"message");
        assert_eq!(mac.len(), 64);
        assert!(mac.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_ne!(hmac_sha256(b"key2", b"message"), mac);
        let kid = salt_kid(b"s");
        assert_eq!(kid, crate::code::sha256(b"raki-salt-ids")[..8]);
        assert_eq!(salt_kid(b""), crate::code::sha256(b"raki-salt-id")[..8]);
    }

    #[test]
    fn intent_quote_verdict_exit_codes_texts_and_malformed_message() {
        use crate::intent::{MalformedQuoteHash, QuoteVerdict};
        let rows = [
            (QuoteVerdict::Verified, 0, false, "verified"),
            (QuoteVerdict::Tampered, 2, false, "tampered"),
            (
                QuoteVerdict::SaltAbsent {
                    kid: "0123abcd".to_owned(),
                },
                0,
                true,
                "unverifiable (salt 0123abcd not present)",
            ),
            (
                QuoteVerdict::LegacySaltAbsent,
                0,
                true,
                "unverifiable (legacy salt not present)",
            ),
            (
                QuoteVerdict::LegacyMismatch,
                0,
                true,
                "unverifiable (legacy hash does not match the legacy salt)",
            ),
        ];
        for (verdict, code, unverifiable, text) in rows {
            assert_eq!(verdict.exit_code(), code);
            assert_eq!(verdict.is_unverifiable(), unverifiable);
            assert_eq!(verdict.to_string(), text);
        }
        let malformed = MalformedQuoteHash {
            value: "md5:x".to_owned(),
        };
        assert_eq!(
            malformed.to_string(),
            "malformed quote hash `md5:x`: expected `sha256:<64 hex>`, \
             `hmac:<8 hex>:<64 hex>` or `hmac:<64 hex>`, hex digits lowercase"
        );
    }
}
