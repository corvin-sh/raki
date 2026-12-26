//! Solver compilation and deterministic finite-domain solving.
//!
//! Every backend receives labeled constraints and returns traceable results.
//! Conflicts (equality, inequality, numeric-bound contradictions) are detected
//! by `FiniteDomainSolver::solve_claims`; the `SolverBackend::solve` impl is a
//! decode/satisfiability shim that does not run the conflict passes.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use hueraki_core::{
    value_key, Assertion, AssertionId, AssertionOperator, Claim, ClaimId, ClaimKind, Conflict,
    ConflictId, ConflictKind, Hardness, Modality, OwnerRef, Profile, Resolution, SolverRunId,
    Value,
};

/// High-level solver status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolverStatus {
    Sat,
    Unsat,
    Unknown,
}

/// A labeled constraint in a solver bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabeledConstraint {
    pub label: String,
    pub source_claim: Option<ClaimId>,
    pub source_assertion: Option<AssertionId>,
    pub formula: String,
}

/// Input prepared for deterministic solver backends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverBundle {
    pub id: SolverRunId,
    pub constraints: Vec<LabeledConstraint>,
}

impl SolverBundle {
    /// Create an empty bundle with a stable run id.
    pub fn new(id: SolverRunId) -> Self {
        Self {
            id,
            constraints: Vec::new(),
        }
    }

    /// Add a labeled constraint.
    pub fn push_constraint(&mut self, constraint: LabeledConstraint) {
        self.constraints.push(constraint);
    }
}

/// Deterministic solver result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverResult {
    pub status: SolverStatus,
    pub unsat_core: Vec<String>,
    pub diagnostics: Vec<String>,
}

impl SolverResult {
    /// Successful satisfiable result.
    pub fn sat() -> Self {
        Self {
            status: SolverStatus::Sat,
            unsat_core: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Unsatisfiable result with a traceable core.
    pub fn unsat(unsat_core: Vec<String>, diagnostics: Vec<String>) -> Self {
        Self {
            status: SolverStatus::Unsat,
            unsat_core,
            diagnostics,
        }
    }

    /// Unknown is first-class and must not be treated as success.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            status: SolverStatus::Unknown,
            unsat_core: Vec::new(),
            diagnostics: vec![reason.into()],
        }
    }
}

/// Full solving report: backend result plus HueRaki conflict objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverReport {
    pub bundle: SolverBundle,
    pub result: SolverResult,
    pub conflicts: Vec<Conflict>,
    /// One entry for each `undecided contains` diagnostic of `result`, in
    /// the order of the diagnostics.
    pub undecided_pairs: Vec<UndecidedPair>,
}

/// One side of an [`UndecidedPair`]: an assertion and what its block says
/// about the attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndecidedSide {
    /// `<claim id>::<assertion id>`, as in the diagnostic.
    pub label: String,
    pub claim_id: ClaimId,
    pub operator: AssertionOperator,
    /// The property as written, with every segment.
    pub property: String,
    /// The variable and the type of the `forall` line of the block; `None`
    /// for a block without one.
    pub forall: Option<(String, String)>,
    /// The condition text of the block, as the ReqSpec parser writes it.
    pub condition: Option<String>,
    /// Whether the attribute is written with the `forall` variable
    /// (`v.<attribute>`), so the type of the block is part of its id.
    pub written_with_variable: bool,
    /// The property written with the `forall` variable, naming the same
    /// attribute: as written when it already is; else the variable in front
    /// of the property, in place of the type or of its namespace when the
    /// property starts with one (`shop.Item.state` and `shop.state` under
    /// `forall i : shop.Item` are `i.state`, ADR-0026 section 1). `None` for a block without a `forall`
    /// line, and for a property written with the variable of a later
    /// `forall` line of the block.
    pub typed_property: Option<String>,
}

/// A `contains` assertion and the scalar assertion it overlaps: the pair an
/// `undecided contains` diagnostic is about, as data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndecidedPair {
    pub contains: UndecidedSide,
    pub scalar: UndecidedSide,
    /// The last segment of the property, as in the diagnostic.
    pub attribute: String,
}

impl UndecidedPair {
    /// The two properties as they have to be written to be kept apart (the
    /// [`UndecidedSide::typed_property`] of each side, the `contains` side
    /// first), when both blocks have a `forall` line, the two types differ,
    /// and a side is written without its variable. `None` in every other
    /// case, when a side has no typed property, and when the conflict search
    /// still takes the two spellings for one attribute
    /// ([`AttributeId::reaches`]): an attribute that ends in `requires`
    /// (ADR-0026 section 4), or two types of which one is a prefix of the
    /// other with the full property written in both blocks.
    pub fn keep_apart(&self) -> Option<(String, String)> {
        let (_, contains_type) = self.contains.forall.as_ref()?;
        let (_, scalar_type) = self.scalar.forall.as_ref()?;
        if contains_type == scalar_type
            || (self.contains.written_with_variable && self.scalar.written_with_variable)
        {
            return None;
        }
        let contains = self.contains.typed_property.clone()?;
        let scalar = self.scalar.typed_property.clone()?;
        let id = |spelling: &str, side: &UndecidedSide| {
            AttributeId::new(spelling, side.condition.as_deref())
        };
        if id(&contains, &self.contains).reaches(&id(&scalar, &self.scalar)) {
            return None;
        }
        Some((contains, scalar))
    }
}

/// Backend interface for solver adapters.
pub trait SolverBackend {
    fn name(&self) -> &str;
    fn solve(&self, bundle: &SolverBundle) -> SolverResult;
}

/// Compile accepted claims into a traceable solver bundle.
pub fn compile_claims(claims: &[Claim], run_id: SolverRunId) -> SolverBundle {
    let mut bundle = SolverBundle::new(run_id);
    for claim in claims {
        for assertion in &claim.assertions {
            let atom = ConstraintAtom::from_claim_assertion(claim, assertion);
            bundle.push_constraint(LabeledConstraint {
                label: atom.label.clone(),
                source_claim: Some(claim.id.clone()),
                source_assertion: Some(assertion.id.clone()),
                formula: atom.to_formula(),
            });
        }
    }
    bundle
}

/// Solve claims using the built-in finite-domain backend and produce conflicts.
pub fn solve_claims(claims: &[Claim], run_id: SolverRunId) -> SolverReport {
    FiniteDomainSolver.solve_claims(claims, run_id)
}

/// [`solve_claims`] with the closed domains of the declared attributes of
/// the spec (ADR-0040 section 3): a group of assertions that leaves an
/// attribute without a value of its domain is a `conflict_domain_…`
/// conflict. With no domain it is [`solve_claims`].
pub fn solve_claims_with_domains(
    claims: &[Claim],
    domains: &DeclaredDomains,
    run_id: SolverRunId,
) -> SolverReport {
    FiniteDomainSolver.solve_with_domains(claims, domains, run_id)
}

/// The closed domains of the declared attributes of a spec (ADR-0040
/// section 3): for a term and one of its attributes, the values the
/// attribute can have. The solver depends on the core crate only, so it
/// cannot read the `term` and `enum` lines of a spec; the caller that parsed
/// them fills this type.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeclaredDomains {
    /// `(term name, attribute name)` to the values of the domain.
    domains: BTreeMap<(String, String), Vec<Value>>,
}

impl DeclaredDomains {
    /// No domain: every attribute is open.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Give the attribute `attribute` of the term `term` the closed domain
    /// `values`: its `in` list, else the values of its enum. A later call
    /// for the same attribute replaces the domain.
    pub fn insert(&mut self, term: &str, attribute: &str, values: Vec<Value>) {
        self.domains
            .insert((term.to_owned(), attribute.to_owned()), values);
    }

    /// Whether no attribute has a domain.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.domains.is_empty()
    }

    /// The domain of the attribute `attribute` of the term that the block
    /// type `block_type` names: the term is the last segment of the type,
    /// as the parser finds it (ADR-0029 section 4).
    #[must_use]
    pub fn of(&self, block_type: &str, attribute: &str) -> Option<&[Value]> {
        let term = block_type
            .rsplit_once('.')
            .map_or(block_type, |(_, last)| last);
        self.domains
            .get(&(term.to_owned(), attribute.to_owned()))
            .map(Vec::as_slice)
    }
}

/// One detected conflict paired with its defeasible resolution outcome.
///
/// `conflict_id` and `kind` are copied from the source [`Conflict`] so a caller
/// can act on the resolution without re-walking `SolverReport::conflicts`. The
/// `resolution` is the core adjudication: either an automatic [`Defeat`] or an
/// escalation to named owners.
///
/// [`Defeat`]: hueraki_core::Defeat
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictResolution {
    pub conflict_id: ConflictId,
    pub kind: ConflictKind,
    pub resolution: Resolution,
}

/// Built-in deterministic solver for finite assertion domains.
#[derive(Debug, Clone, Default)]
pub struct FiniteDomainSolver;

impl FiniteDomainSolver {
    /// Solve accepted hard/soft claims and generate conflict objects.
    pub fn solve_claims(&self, claims: &[Claim], run_id: SolverRunId) -> SolverReport {
        self.solve_with_domains(claims, &DeclaredDomains::default(), run_id)
    }

    /// [`Self::solve_claims`] with the closed domains of the declared
    /// attributes (ADR-0040 section 3).
    pub fn solve_with_domains(
        &self,
        claims: &[Claim],
        domains: &DeclaredDomains,
        run_id: SolverRunId,
    ) -> SolverReport {
        let bundle = compile_claims(claims, run_id);
        let atoms: Vec<_> = claims
            .iter()
            .flat_map(|claim| {
                claim
                    .assertions
                    .iter()
                    .map(move |assertion| ConstraintAtom::from_claim_assertion(claim, assertion))
            })
            .collect();

        let mut diagnostics = Vec::new();
        let mut undecided_pairs = Vec::new();
        let mut conflicts = find_equality_conflicts(&atoms);
        // One contradiction is reported once: `x == 30` against `x == 7` is
        // both an equality and a numeric contradiction of the same pair of
        // assertions. The equality conflict stays; the numeric one with the
        // same (sorted) label set is dropped.
        let equality_labels: BTreeSet<Vec<String>> = conflicts
            .iter()
            .map(|conflict| conflict.assertion_labels.clone())
            .collect();
        conflicts.extend(
            find_numeric_bound_conflicts(&atoms)
                .into_iter()
                .filter(|conflict| !equality_labels.contains(&conflict.assertion_labels)),
        );

        // `contains` is set membership. A pair of memberships never shares
        // a label set with an equality or numeric conflict, because those
        // passes do not read `contains` atoms.
        conflicts.extend(find_membership_conflicts(&atoms));

        // A closed domain left without a value (ADR-0040 section 3). The
        // contradiction of one set of assertions is reported once: a domain
        // conflict with the label set of a conflict found above is dropped.
        let reported: BTreeSet<Vec<String>> = conflicts
            .iter()
            .map(|conflict| conflict.assertion_labels.clone())
            .collect();
        conflicts.extend(
            find_domain_conflicts(&atoms, domains, &mut diagnostics)
                .into_iter()
                .filter(|conflict| !reported.contains(&conflict.assertion_labels)),
        );

        for atom in &atoms {
            if atom.operator == AssertionOperator::Contains {
                // Membership is decided against other memberships. Against a
                // scalar constraint (`==`, `!=`, a bound) on the same
                // property it is not: that pair stays undecided.
                if let Some(scalar) = undecided_scalar_overlap(atom, &atoms) {
                    diagnostics.push(format!(
                        "undecided contains for {}: overlaps {:?} assertion {} on {}",
                        atom.label, scalar.operator, scalar.label, atom.property_tail
                    ));
                    undecided_pairs.push(UndecidedPair {
                        contains: atom.undecided_side(),
                        scalar: scalar.undecided_side(),
                        attribute: atom.property_tail.clone(),
                    });
                }
            } else if !atom.is_supported() {
                diagnostics.push(format!(
                    "unsupported operator {:?} for {}",
                    atom.operator, atom.label
                ));
            }
        }

        if !conflicts.is_empty() {
            let mut core = BTreeSet::new();
            for conflict in &conflicts {
                for label in &conflict.assertion_labels {
                    core.insert(label.clone());
                }
            }
            let result = SolverResult::unsat(core.into_iter().collect(), diagnostics);
            return SolverReport {
                bundle,
                result,
                conflicts,
                undecided_pairs,
            };
        }

        let result = if diagnostics.is_empty() {
            SolverResult::sat()
        } else {
            SolverResult {
                status: SolverStatus::Unknown,
                unsat_core: Vec::new(),
                diagnostics,
            }
        };

        SolverReport {
            bundle,
            result,
            conflicts,
            undecided_pairs,
        }
    }
}

impl SolverBackend for FiniteDomainSolver {
    fn name(&self) -> &str {
        "finite-domain"
    }

    fn solve(&self, bundle: &SolverBundle) -> SolverResult {
        let mut diagnostics = Vec::new();
        for constraint in &bundle.constraints {
            if ConstraintAtom::from_formula(&constraint.label, &constraint.formula).is_none() {
                diagnostics.push(format!("could not decode formula for {}", constraint.label));
            }
        }
        if diagnostics.is_empty() {
            SolverResult::sat()
        } else {
            SolverResult {
                status: SolverStatus::Unknown,
                unsat_core: Vec::new(),
                diagnostics,
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ConstraintAtom {
    label: String,
    claim_id: ClaimId,
    assertion_id: AssertionId,
    profile: String,
    /// The profile read from the attribute and the kind of the claim only,
    /// compared when one side of a pair is a bound subject (ADR-0037
    /// section 4).
    unguarded_profile: String,
    subject: Option<String>,
    /// The type of a bound subject (`subject <name> : <Type>`, ADR-0037),
    /// read from the condition text.
    subject_type: Option<String>,
    property: String,
    property_tail: String,
    /// Full attribute id (ADR-0026) of the assertion, with the alias of a
    /// typed id.
    attribute: AttributeId,
    operator: AssertionOperator,
    value_key: String,
    numeric_value: Option<f64>,
    /// The number a declared `Float` value is matched by
    /// ([`find_domain_conflicts`]): `numeric_value`, and an infinite `Float`
    /// too, with its sign.
    domain_number: Option<f64>,
    owner: OwnerRef,
    priority_rank: u8,
    hard: bool,
    condition: Option<String>,
    /// Modality of the assertion, read from the `modality=…` prefix that the
    /// ReqSpec parser writes into `condition` (absent means `must`).
    modality: Modality,
}

/// Read the modality the ReqSpec parser stores as `modality=<Name>` at the
/// start of an assertion's condition. No prefix, or a name that is not a
/// modality, means `must`.
fn modality_of(condition: Option<&str>) -> Modality {
    let Some(rest) = condition.and_then(|condition| condition.trim().strip_prefix("modality="))
    else {
        return Modality::Must;
    };
    let name = rest
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        .unwrap_or("");
    match name {
        "MustNot" => Modality::MustNot,
        "Should" => Modality::Should,
        "May" => Modality::May,
        _ => Modality::Must,
    }
}

/// The operator `must_not` turns `operator` into, when a negation is defined:
/// `==` and `!=` swap, a bound becomes the opposite bound. `None` for the
/// operators that have no negation here (`derives_from`, `matches`,
/// `always`), and for `contains`, whose `must_not` form is read by the
/// membership pass (`find_membership_conflicts`) instead.
fn negated_operator(operator: AssertionOperator) -> Option<AssertionOperator> {
    match operator {
        AssertionOperator::Equals => Some(AssertionOperator::NotEquals),
        AssertionOperator::NotEquals => Some(AssertionOperator::Equals),
        AssertionOperator::GreaterThan => Some(AssertionOperator::LessThanOrEqual),
        AssertionOperator::GreaterThanOrEqual => Some(AssertionOperator::LessThan),
        AssertionOperator::LessThan => Some(AssertionOperator::GreaterThanOrEqual),
        AssertionOperator::LessThanOrEqual => Some(AssertionOperator::GreaterThan),
        _ => None,
    }
}

impl ConstraintAtom {
    /// The operator conflict search compares with: the written operator, or
    /// its negation for a `must_not` assertion. A `may` assertion keeps its
    /// written operator (ADR-0028); which pairs it is compared in is decided
    /// by `modalities_are_compared`. `None` when the atom takes no part in
    /// conflict search: a `must_not` over an operator without a negation (a
    /// `must_not contains` takes part in the membership pass only, which
    /// reads the modality itself). The written operator stays in `operator`
    /// (and in the formula), so labels and conflict ids do not depend on this.
    fn search_operator(&self) -> Option<AssertionOperator> {
        match self.modality {
            Modality::MustNot => negated_operator(self.operator),
            Modality::Must | Modality::Should | Modality::May => Some(self.operator),
        }
    }

    /// Whether the assertion is an obligation: a `must` or a `must_not`.
    fn is_obligation(&self) -> bool {
        matches!(self.modality, Modality::Must | Modality::MustNot)
    }

    /// Verb for explanations: what the assertion does with its expression.
    fn verb(&self) -> &'static str {
        match self.modality {
            Modality::Must => "requires",
            Modality::MustNot => "forbids",
            Modality::Should => "prefers",
            Modality::May => "permits",
        }
    }

    fn from_claim_assertion(claim: &Claim, assertion: &Assertion) -> Self {
        let subject = assertion_subject(claim, assertion).map(str::to_owned);
        let profile = semantic_profile(assertion);
        let property = assertion.property.trim().to_owned();
        let property_tail = property
            .rsplit_once('.')
            .map(|(_, tail)| tail)
            .unwrap_or(&property)
            .to_owned();
        let attribute = AttributeId::of(assertion);
        // The first word of a typed property is the variable of the block or
        // an attribute of its type, so it names no profile. A prefix of the
        // alias does, before the kind, as it does for the unbound id.
        let prefix_profile = attribute.alias().and_then(prefix_profile);
        let unguarded_profile = prefix_profile.unwrap_or_else(|| match attribute.alias() {
            Some(alias) => profile_with(kind_profile(claim.kind), alias),
            None => profile_with(assertion.profile, attribute.as_str()),
        });
        let label = format!("{}::{}", claim.id, assertion.id);
        Self {
            label,
            claim_id: claim.id.clone(),
            assertion_id: assertion.id.clone(),
            profile,
            unguarded_profile,
            subject,
            subject_type: bound_subject_type(assertion).map(str::to_owned),
            property,
            property_tail,
            attribute,
            operator: assertion.operator,
            value_key: value_key(&assertion.value),
            numeric_value: numeric_value(&assertion.value),
            domain_number: domain_number(&assertion.value),
            owner: claim.owner.clone(),
            priority_rank: claim.priority.rank(),
            hard: claim.hardness == Hardness::Hard,
            condition: assertion.condition.clone(),
            modality: modality_of(assertion.condition.as_deref()),
        }
    }

    /// This atom as one side of an [`UndecidedPair`].
    fn undecided_side(&self) -> UndecidedSide {
        let forall = forall_binding(self.condition.as_deref());
        // The rest of the property after `prefix` and a dot.
        let after = |prefix: &str| self.property.strip_prefix(prefix)?.strip_prefix('.');
        let written_with_variable = forall.is_some_and(|(variable, _)| after(variable).is_some());
        let typed_property = forall.and_then(|(variable, ty)| {
            if written_with_variable {
                return Some(self.property.clone());
            }
            let other_variable = condition_parts(self.condition.as_deref()?)
                .into_iter()
                .filter_map(|part| part.text.strip_prefix("forall ")?.split_once(':'))
                .any(|(other, _)| after(other.trim()).is_some());
            if other_variable {
                return None;
            }
            // The alias of `v.<rest>` is `<namespace>.<rest>`.
            let rest = ty
                .rsplit_once('.')
                .and_then(|(namespace, _)| after(namespace))
                .unwrap_or(&self.property);
            // The id of `v.<rest>` is `<type>.<rest>`.
            let rest = after(ty).unwrap_or(rest);
            Some(format!("{variable}.{rest}"))
        });
        UndecidedSide {
            label: self.label.clone(),
            claim_id: self.claim_id.clone(),
            operator: self.operator,
            property: self.property.clone(),
            forall: forall.map(|(variable, ty)| (variable.to_owned(), ty.to_owned())),
            condition: self.condition.clone(),
            written_with_variable,
            typed_property,
        }
    }

    /// The one writer of the formula. The text of a free-text field goes
    /// through `escape_formula_field`, so a `;` in it is not the end of the
    /// field; a text with no `;` and no `\` is written as it is.
    fn to_formula(&self) -> String {
        format!(
            "profile={};subject={};property={};tail={};operator={:?};value={};priority={};hard={};condition={}",
            escape_formula_field(&self.profile),
            escape_formula_field(self.subject.as_deref().unwrap_or("*")),
            escape_formula_field(&self.property),
            escape_formula_field(&self.property_tail),
            self.operator,
            escape_formula_field(&self.value_key),
            self.priority_rank,
            self.hard,
            escape_formula_field(self.condition.as_deref().unwrap_or("*"))
        )
    }

    /// The one reader of the formula: the fields come from `formula_fields`,
    /// each with the text `to_formula` was given.
    fn from_formula(label: &str, formula: &str) -> Option<Self> {
        let fields = formula_fields(formula)?;
        let field = |name: &str| fields.get(name).map(String::as_str);
        let operator = match field("operator")? {
            "Equals" => AssertionOperator::Equals,
            "NotEquals" => AssertionOperator::NotEquals,
            "GreaterThan" => AssertionOperator::GreaterThan,
            "GreaterThanOrEqual" => AssertionOperator::GreaterThanOrEqual,
            "LessThan" => AssertionOperator::LessThan,
            "LessThanOrEqual" => AssertionOperator::LessThanOrEqual,
            "Contains" => AssertionOperator::Contains,
            "DerivesFrom" => AssertionOperator::DerivesFrom,
            "Matches" => AssertionOperator::Matches,
            "Always" => AssertionOperator::Always,
            _ => return None,
        };
        let condition = match field("condition")? {
            "*" => None,
            condition => Some(condition),
        };
        let attribute = AttributeId::read(field("property")?, operator, condition);
        Some(Self {
            label: label.to_owned(),
            claim_id: ClaimId::new("decoded_claim").ok()?,
            assertion_id: AssertionId::new("decoded_assertion").ok()?,
            profile: field("profile")?.to_string(),
            // The formula has one profile; a decoded atom is not compared.
            unguarded_profile: field("profile")?.to_string(),
            subject: match field("subject")? {
                "*" => None,
                subject => Some(subject.to_owned()),
            },
            subject_type: subject_binding(condition).map(str::to_owned),
            property: field("property")?.to_string(),
            property_tail: field("tail")?.to_string(),
            attribute,
            operator,
            value_key: field("value")?.to_string(),
            numeric_value: field("value").and_then(|v| v.parse().ok()),
            domain_number: field("value")
                .and_then(|v| v.parse().ok())
                .filter(|number: &f64| !number.is_nan()),
            owner: OwnerRef::new("decoded@example.com").ok()?,
            priority_rank: field("priority")?.parse().ok()?,
            hard: field("hard")?.parse().ok()?,
            condition: condition.map(str::to_owned),
            modality: modality_of(condition),
        })
    }

    /// Whether the written operator is one of the scalar operators (`==`,
    /// `!=`, a bound). `contains` is decided too, by the membership pass, and
    /// is handled apart from this.
    fn is_supported(&self) -> bool {
        matches!(
            self.operator,
            AssertionOperator::Equals
                | AssertionOperator::NotEquals
                | AssertionOperator::GreaterThan
                | AssertionOperator::GreaterThanOrEqual
                | AssertionOperator::LessThan
                | AssertionOperator::LessThanOrEqual
        )
    }
}

/// The character between two fields of a formula.
const FORMULA_SEPARATOR: char = ';';

/// The character that escapes a separator, or itself, inside a field.
const FORMULA_ESCAPE: char = '\\';

/// The text of one field as the formula holds it: a `;` is written `\;` and
/// a `\` is written `\\`. Any other text is written as it is, so a formula
/// with no `;` and no `\` in its fields is the formula it always was.
fn escape_formula_field(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains([FORMULA_SEPARATOR, FORMULA_ESCAPE]) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut escaped = String::with_capacity(text.len() + 2);
    for character in text.chars() {
        if character == FORMULA_SEPARATOR || character == FORMULA_ESCAPE {
            escaped.push(FORMULA_ESCAPE);
        }
        escaped.push(character);
    }
    std::borrow::Cow::Owned(escaped)
}

/// The fields of a formula, by name, each with the text it was written from.
/// A field ends at a `;` that is not escaped, never at a `;` of its text. The
/// name ends at the first `=`; a part with no `=` is no field. `None` when a
/// `\` is followed by anything but `;` or `\`: `to_formula` writes no such
/// text.
fn formula_fields(formula: &str) -> Option<BTreeMap<String, String>> {
    let mut fields = BTreeMap::new();
    let mut part = String::new();
    let mut characters = formula.chars();
    loop {
        let character = characters.next();
        match character {
            Some(FORMULA_ESCAPE) => match characters.next() {
                Some(escaped @ (FORMULA_SEPARATOR | FORMULA_ESCAPE)) => part.push(escaped),
                _ => return None,
            },
            Some(FORMULA_SEPARATOR) | None => {
                if let Some((name, text)) = part.split_once('=') {
                    fields.insert(name.to_owned(), text.to_owned());
                }
                part.clear();
                if character.is_none() {
                    return Some(fields);
                }
            }
            Some(other) => part.push(other),
        }
    }
}

/// ADR-0028 section 2: whether the modalities of a pair allow a comparison.
/// A `may` assertion is compared only against a `must` or a `must_not`; a
/// pair of a `may` with a `may` or a `should` is never compared. A pair
/// without a `may` side is always compared. Every conflict pass asks this
/// next to `domains_overlap`.
fn modalities_are_compared(left: &ConstraintAtom, right: &ConstraintAtom) -> bool {
    match (
        left.modality == Modality::May,
        right.modality == Modality::May,
    ) {
        (false, false) => true,
        (true, true) => false,
        (true, false) => right.is_obligation(),
        (false, true) => left.is_obligation(),
    }
}

/// Whether either side of a pair is a `may` assertion.
fn has_may_side(left: &ConstraintAtom, right: &ConstraintAtom) -> bool {
    left.modality == Modality::May || right.modality == Modality::May
}

fn find_equality_conflicts(atoms: &[ConstraintAtom]) -> Vec<Conflict> {
    let mut conflicts = Vec::new();
    for i in 0..atoms.len() {
        for j in (i + 1)..atoms.len() {
            let left = &atoms[i];
            let right = &atoms[j];
            if !modalities_are_compared(left, right) || !domains_overlap(left, right) {
                continue;
            }
            let (Some(left_operator), Some(right_operator)) =
                (left.search_operator(), right.search_operator())
            else {
                continue;
            };
            let contradiction = match (left_operator, right_operator) {
                (AssertionOperator::Equals, AssertionOperator::Equals) => {
                    left.value_key != right.value_key
                }
                (AssertionOperator::Equals, AssertionOperator::NotEquals)
                | (AssertionOperator::NotEquals, AssertionOperator::Equals) => {
                    left.value_key == right.value_key
                }
                _ => false,
            };
            if contradiction {
                // Wave 13 / per-AC grain: when two requirement claims
                // share a subject but disagree on the `requires`
                // property's object string, classify as
                // `DivergentRequirement` rather than the generic
                // `HardContradiction`. The property is keyed off
                // `property_tail` (last segment after `.`) so dotted
                // namespaces still trigger correctly. iter1 uses
                // exact-mismatch on `value_key`; iter2 may switch to
                // a fuzzy distance gate (Levenshtein > 30%).
                // A pair with a `may` side is always a hard contradiction
                // (ADR-0028 section 4), on `requires` too.
                let kind = if left.property_tail == "requires"
                    && right.property_tail == "requires"
                    && !has_may_side(left, right)
                    && left_operator == AssertionOperator::Equals
                    && right_operator == AssertionOperator::Equals
                {
                    ConflictKind::DivergentRequirement
                } else {
                    ConflictKind::HardContradiction
                };
                // A conflict with a `should` side is a soft one, whatever
                // the shape of the contradiction.
                let kind = soft_if_should(kind, left, right);
                let prefix = match kind {
                    ConflictKind::DivergentRequirement => "divergent_requirement",
                    _ => "equality",
                };
                conflicts.push(conflict_from_atoms(
                    prefix,
                    kind,
                    left,
                    right,
                    format!(
                        "{} {} {} {:?} {}, while {} {} {} {:?} {}",
                        left.label,
                        left.verb(),
                        left.property,
                        left.operator,
                        left.value_key,
                        right.label,
                        right.verb(),
                        right.property,
                        right.operator,
                        right.value_key
                    ),
                ));
            }
        }
    }
    conflicts
}

/// Membership polarity of a `contains` atom: `Some(true)` when the value has
/// to be (or is preferred or permitted to be) a member, `Some(false)` when
/// it must not be. `None` for an atom that is not a `contains`.
fn membership_polarity(atom: &ConstraintAtom) -> Option<bool> {
    if atom.operator != AssertionOperator::Contains {
        return None;
    }
    match atom.modality {
        Modality::Must | Modality::Should | Modality::May => Some(true),
        Modality::MustNot => Some(false),
    }
}

/// `contains` as set membership: the property is a set, `contains V` says V is
/// in it and `must_not contains V` says it is not. Any number of positive
/// memberships are satisfiable together, and so are any number of negative
/// ones; the only contradiction is the same value required and forbidden.
/// A `may contains V` is a positive membership that is compared against a
/// `must_not contains V` only (ADR-0028): the value is permitted and
/// forbidden.
fn find_membership_conflicts(atoms: &[ConstraintAtom]) -> Vec<Conflict> {
    let members: Vec<_> = atoms
        .iter()
        .filter_map(|atom| membership_polarity(atom).map(|polarity| (atom, polarity)))
        .collect();

    let mut conflicts = Vec::new();
    for i in 0..members.len() {
        for j in (i + 1)..members.len() {
            let (left, left_polarity) = members[i];
            let (right, right_polarity) = members[j];
            if left_polarity == right_polarity
                || left.value_key != right.value_key
                || !modalities_are_compared(left, right)
                || !domains_overlap(left, right)
            {
                continue;
            }
            conflicts.push(conflict_from_atoms(
                "membership",
                soft_if_should(ConflictKind::HardContradiction, left, right),
                left,
                right,
                format!(
                    "{} {} {} {:?} {}, while {} {} {} {:?} {}",
                    left.label,
                    left.verb(),
                    left.property,
                    left.operator,
                    left.value_key,
                    right.label,
                    right.verb(),
                    right.property,
                    right.operator,
                    right.value_key
                ),
            ));
        }
    }
    conflicts
}

/// The first scalar assertion (`==`, `!=` or a bound) that a `contains` atom
/// overlaps, when neither is a `may`. Membership against a scalar constraint
/// on the same property is not decided by this backend, so such a pair keeps
/// the result Unknown. A pair with a `may` side is not compared and is not
/// reported as undecided (ADR-0028 section 2).
fn undecided_scalar_overlap<'a>(
    contains: &ConstraintAtom,
    atoms: &'a [ConstraintAtom],
) -> Option<&'a ConstraintAtom> {
    membership_polarity(contains)?;
    if contains.modality == Modality::May {
        return None;
    }
    atoms.iter().find(|other| {
        other.is_supported() && other.modality != Modality::May && domains_overlap(contains, other)
    })
}

fn find_numeric_bound_conflicts(atoms: &[ConstraintAtom]) -> Vec<Conflict> {
    let numeric: Vec<_> = atoms
        .iter()
        .filter(|atom| {
            atom.numeric_value.is_some()
                && matches!(
                    atom.search_operator(),
                    Some(
                        AssertionOperator::Equals
                            | AssertionOperator::GreaterThan
                            | AssertionOperator::GreaterThanOrEqual
                            | AssertionOperator::LessThan
                            | AssertionOperator::LessThanOrEqual
                    )
                )
        })
        .collect();

    let mut conflicts = Vec::new();
    for i in 0..numeric.len() {
        for j in (i + 1)..numeric.len() {
            let left = numeric[i];
            let right = numeric[j];
            if !modalities_are_compared(left, right) || !domains_overlap(left, right) {
                continue;
            }
            if numeric_pair_contradicts(left, right) {
                conflicts.push(conflict_from_atoms(
                    "numeric",
                    soft_if_should(ConflictKind::HardContradiction, left, right),
                    left,
                    right,
                    format!(
                        "{} and {} define incompatible numeric bounds for {}",
                        left.label, right.label, left.property_tail
                    ),
                ));
            }
        }
    }
    conflicts
}

/// How an assertion narrows the closed domain of its attribute (ADR-0040
/// section 3).
struct DomainRemover<'a> {
    atom: &'a ConstraintAtom,
    /// The index of the value of the assertion in the domain.
    value: usize,
    /// `must == V` keeps `V` only; `must != V` and `must_not == V` remove `V`.
    keeps: bool,
}

/// The closed domain of the attribute of an atom and the attribute name as
/// the declaration has it. `None` for an atom whose property is not typed by
/// a `forall` line or a bound subject, and for an attribute without a
/// domain.
fn declared_domain<'a>(atom: &ConstraintAtom, domains: &'a DeclaredDomains) -> Option<&'a [Value]> {
    // Only a typed id has an alias.
    atom.attribute.alias()?;
    let block_type = match BlockBinding::of(atom.condition.as_deref())? {
        BlockBinding::Forall { ty, .. } | BlockBinding::Subject { ty } => ty,
    };
    let attribute = atom
        .attribute
        .as_str()
        .strip_prefix(block_type)?
        .strip_prefix('.')?;
    domains.of(block_type, attribute)
}

/// ADR-0040 section 3: the groups of assertions that leave a declared
/// attribute without a value of its closed domain.
///
/// Only a `must ==`, a `must !=` and a `must_not ==` whose value is in the
/// domain narrow it. Assertions are grouped by full attribute id, and a
/// group is every largest set of them that overlap two by two
/// ([`domains_overlap`]: subjects, profile, guards that are not disjoint).
/// A group is a conflict when its `must !=` and `must_not ==` assertions
/// remove every value. A group that is empty only through a `must ==` holds
/// a pair of a `must ==` and an assertion that removes the value it keeps.
/// The equality pass reports that pair when both write the value with the
/// same text, and it is no domain conflict then. When the texts differ, as
/// `0` and `-0.0` or two integers that are one float do on a `Float`
/// attribute, the equality pass does not see the pair and it is reported
/// here, as a conflict of its two assertions, unless a group reported here
/// holds both already.
///
/// When the search of an attribute stops at [`GROUP_STEP_LIMIT`], the
/// conflicts found so far are returned and a line is added to `diagnostics`,
/// so the result is never `Sat`.
fn find_domain_conflicts(
    atoms: &[ConstraintAtom],
    domains: &DeclaredDomains,
    diagnostics: &mut Vec<String>,
) -> Vec<Conflict> {
    if domains.is_empty() {
        return Vec::new();
    }
    let mut by_attribute: BTreeMap<&str, (&[Value], Vec<DomainRemover<'_>>)> = BTreeMap::new();
    for atom in atoms {
        let keeps = match (atom.modality, atom.operator) {
            (Modality::Must, AssertionOperator::Equals) => true,
            (Modality::Must, AssertionOperator::NotEquals)
            | (Modality::MustNot, AssertionOperator::Equals) => false,
            _ => continue,
        };
        let Some(values) = declared_domain(atom, domains) else {
            continue;
        };
        // A value outside the domain is refused by the parser; here the
        // assertion takes no part. The value is matched as the parser
        // matches it to the `in` list (ADR-0040 section 5): a declared
        // `Float` by its number, so an integer literal is its float, `-0.0`
        // is `0`, and an infinity is itself and not the one of the other
        // sign, and `nan`, which as a number equals nothing, by its text;
        // every other declared value by its exact text.
        // A declared value that is matched by its text is looked for first:
        // an `Integer` attribute may declare `9223372036854775807` next to
        // `9223372036854775808`, which is a `Float` (ADR-0041 section 1) with
        // the number of both.
        let by_number = |value: &Value| matches!(value, Value::Float(n) if !n.is_nan());
        let Some(value) = values
            .iter()
            .position(|value| !by_number(value) && value_key(value) == atom.value_key)
            .or_else(|| {
                values.iter().position(|value| {
                    by_number(value) && domain_number(value) == atom.domain_number
                })
            })
        else {
            continue;
        };
        by_attribute
            .entry(atom.attribute.as_str())
            .or_insert_with(|| (values, Vec::new()))
            .1
            .push(DomainRemover { atom, value, keeps });
    }

    let mut conflicts: Vec<Conflict> = Vec::new();
    for (attribute, (values, removers)) in by_attribute {
        let overlaps: Vec<Vec<bool>> = removers
            .iter()
            .map(|left| {
                removers
                    .iter()
                    .map(|right| domains_overlap(left.atom, right.atom))
                    .collect()
            })
            .collect();
        // Whether the `must !=` and `must_not ==` assertions of a group and
        // of the candidates to extend it remove every value. A group that
        // can no longer be emptied is not searched further.
        let empties = |group: &[usize], candidates: &[usize]| {
            let removed: BTreeSet<usize> = group
                .iter()
                .chain(candidates)
                .map(|&index| &removers[index])
                .filter(|remover| !remover.keeps)
                .map(|remover| remover.value)
                .collect();
            removed.len() == values.len()
        };
        let (groups, complete) = maximal_groups(&overlaps, &empties);
        if !complete {
            diagnostics.push(format!(
                "undecided closed domain of {attribute}: the search stopped after \
                 {GROUP_STEP_LIMIT} steps, with assertions left to combine"
            ));
        }
        for group in groups {
            let members: Vec<&ConstraintAtom> =
                group.iter().map(|&index| removers[index].atom).collect();
            let declared: Vec<String> = values.iter().map(value_key).collect();
            let removals: Vec<String> = members.iter().map(|atom| removal_text(atom)).collect();
            let conflict = conflict_from_group(
                "domain",
                ConflictKind::HardContradiction,
                &members,
                format!(
                    "no declared value of {attribute} is left (declared: {}): {}",
                    declared.join(", "),
                    removals.join(", while ")
                ),
            );
            if !conflicts.iter().any(|seen| seen.id == conflict.id) {
                conflicts.push(conflict);
            }
        }
        // A `must ==` and an assertion that removes the value it keeps,
        // written with another text: the equality pass compares the texts
        // and does not report the pair.
        for (left, keeper) in removers.iter().enumerate() {
            if !keeper.keeps {
                continue;
            }
            for (right, remover) in removers.iter().enumerate() {
                if remover.keeps
                    || remover.value != keeper.value
                    || remover.atom.value_key == keeper.atom.value_key
                    || !overlaps[left][right]
                {
                    continue;
                }
                let members = if left < right {
                    [keeper.atom, remover.atom]
                } else {
                    [remover.atom, keeper.atom]
                };
                let conflict = conflict_from_group(
                    "domain",
                    ConflictKind::HardContradiction,
                    &members,
                    format!(
                        "no declared value of {attribute} is left (declared: {}): {}",
                        values.iter().map(value_key).collect::<Vec<_>>().join(", "),
                        members
                            .iter()
                            .map(|atom| removal_text(atom))
                            .collect::<Vec<_>>()
                            .join(", while ")
                    ),
                );
                let in_a_group = conflicts.iter().any(|seen| {
                    conflict
                        .assertion_labels
                        .iter()
                        .all(|label| seen.assertion_labels.contains(label))
                });
                if !in_a_group {
                    conflicts.push(conflict);
                }
            }
        }
    }
    conflicts
}

/// One assertion in the explanation of a domain conflict.
fn removal_text(atom: &ConstraintAtom) -> String {
    format!(
        "{} {} {} {:?} {}",
        atom.label,
        atom.verb(),
        atom.property,
        atom.operator,
        atom.value_key
    )
}

/// The most steps [`maximal_groups`] takes. A spec has a handful of
/// assertions on one attribute; the bound keeps a contrived one from running
/// long, and from listing more conflicts than can be read.
const GROUP_STEP_LIMIT: usize = 10_000;

/// Every largest set of indices that overlap two by two and that `wanted`
/// does not rule out, each in ascending order: the maximal cliques of the
/// overlap table (Bron-Kerbosch with a pivot). `wanted(group, candidates)`
/// is false when no set made of `group` and some of `candidates` is of
/// interest; the search does not go on from there. The search takes at most
/// [`GROUP_STEP_LIMIT`] steps: the flag is false when a step it still had to
/// take was cut, and the groups are then those found so far.
fn maximal_groups(
    overlaps: &[Vec<bool>],
    wanted: &dyn Fn(&[usize], &[usize]) -> bool,
) -> (Vec<Vec<usize>>, bool) {
    fn extend(
        overlaps: &[Vec<bool>],
        wanted: &dyn Fn(&[usize], &[usize]) -> bool,
        group: &mut Vec<usize>,
        mut candidates: Vec<usize>,
        mut excluded: Vec<usize>,
        steps_left: &mut Option<usize>,
        groups: &mut Vec<Vec<usize>>,
    ) {
        // `None` once a step was cut: nothing more is searched.
        let Some(left) = *steps_left else {
            return;
        };
        if !wanted(group, &candidates) {
            return;
        }
        *steps_left = left.checked_sub(1);
        if left == 0 {
            return;
        }
        if candidates.is_empty() {
            if excluded.is_empty() && !group.is_empty() {
                let mut found = group.clone();
                found.sort_unstable();
                groups.push(found);
            }
            return;
        }
        // The pivot is the member with the most neighbours among the
        // candidates: only its non-neighbours need a branch of their own.
        let neighbours = |index: usize| {
            candidates
                .iter()
                .filter(|&&other| other != index && overlaps[index][other])
                .count()
        };
        let pivot = candidates
            .iter()
            .chain(&excluded)
            .copied()
            .max_by_key(|&index| neighbours(index))
            .expect("candidates are not empty");
        let branches: Vec<usize> = candidates
            .iter()
            .copied()
            .filter(|&index| index == pivot || !overlaps[pivot][index])
            .collect();
        for index in branches {
            let near = |others: &[usize]| -> Vec<usize> {
                others
                    .iter()
                    .copied()
                    .filter(|&other| other != index && overlaps[index][other])
                    .collect()
            };
            group.push(index);
            extend(
                overlaps,
                wanted,
                group,
                near(&candidates),
                near(&excluded),
                steps_left,
                groups,
            );
            group.pop();
            candidates.retain(|&other| other != index);
            excluded.push(index);
        }
    }

    let mut groups = Vec::new();
    let mut steps_left = Some(GROUP_STEP_LIMIT);
    extend(
        overlaps,
        wanted,
        &mut Vec::new(),
        (0..overlaps.len()).collect(),
        Vec::new(),
        &mut steps_left,
        &mut groups,
    );
    groups.sort();
    (groups, steps_left.is_some())
}

/// `SoftPolicyConflict` when either side is a `should` assertion, else `kind`.
fn soft_if_should(
    kind: ConflictKind,
    left: &ConstraintAtom,
    right: &ConstraintAtom,
) -> ConflictKind {
    if left.modality == Modality::Should || right.modality == Modality::Should {
        ConflictKind::SoftPolicyConflict
    } else {
        kind
    }
}

/// The overlap test of the equality, numeric-bound and membership passes:
/// two assertions are compared only when this holds (ADR-0026 section 3).
fn domains_overlap(left: &ConstraintAtom, right: &ConstraintAtom) -> bool {
    // Wave 13: two per-AC `requires` assertions are compared whatever
    // their profiles are; subject + property overlap is the load-bearing
    // identity for per-AC blocks, and a profile mismatch must not mask the
    // divergence `ConflictKind::DivergentRequirement` has to catch. (The
    // profile no longer depends on the value text, see `semantic_profile`;
    // the exemption stays for assertions with an explicit profile.)
    // ADR-0026 section 4: such a pair is matched by the last segment, as
    // before; every other pair by the full attribute id.
    let both_requires = left.attribute.both_requires(&right.attribute);
    // ADR-0037 section 4: against a bound subject no text of the block names a
    // profile.
    let same_profile = if left.subject_type.is_some() || right.subject_type.is_some() {
        left.unguarded_profile == right.unguarded_profile
    } else {
        left.profile == right.profile
    };
    let same_profile_and_attribute =
        both_requires || (same_profile && left.attribute.same_attribute(&right.attribute));
    same_profile_and_attribute
        && bound_subjects_overlap(
            (left.subject.as_deref(), left.subject_type.as_deref()),
            (right.subject.as_deref(), right.subject_type.as_deref()),
        )
        && !guards_are_disjoint(left.condition.as_deref(), right.condition.as_deref())
}

/// One ` && `-joined part of a condition text, as [`condition_parts`] reads it.
#[derive(Debug, PartialEq, Eq)]
struct ConditionPart<'a> {
    /// The part as written, without the whitespace around it.
    text: &'a str,
    /// The words of the part. Whitespace inside a quoted text does not end a
    /// word.
    words: Vec<ConditionWord<'a>>,
    /// Whether the condition ends inside a quoted text of this part.
    unterminated: bool,
}

/// One word of a [`ConditionPart`].
#[derive(Debug, PartialEq, Eq)]
struct ConditionWord<'a> {
    /// The word as written, quotes included, so a quoted `and` is never the
    /// bare word `and`.
    raw: &'a str,
    /// The word without its double quotes: the value it stands for.
    value: String,
}

/// The one reader of quoted text in a condition. A `"` opens a text that ends
/// at the next `"`; there are no escapes and a backslash is an ordinary
/// character. The condition is cut at every ` && ` outside a quoted text, and
/// each part into words at the whitespace outside a quoted text. A text that
/// is never closed runs to the end of the condition.
///
/// On a `where` line a `&&` outside a quoted text is that joint wherever it
/// stands, also with no space on one or both sides (ADR-0041 section 3), as
/// the ReqSpec parser reads the words of the line: `where v.a == 1&&v.b == 2`
/// has the parts `where v.a == 1` and `v.b == 2`. The `where` line is the
/// part that starts with `where ` and the parts after it up to a part that
/// starts with `forall `. No other part is cut at a `&&` without spaces.
fn condition_parts(condition: &str) -> Vec<ConditionPart<'_>> {
    const JOINT: &str = " && ";
    const GLUED_JOINT: &str = "&&";
    // Whether the part that starts at `start` is on a `where` line.
    let on_where_line = |start: usize, before: bool| {
        let text = condition[start..].trim_start();
        text.starts_with("where ") || (before && !text.starts_with("forall "))
    };
    let word = |start: usize, end: usize| ConditionWord {
        raw: &condition[start..end],
        value: condition[start..end].replace('"', ""),
    };
    let mut parts = Vec::new();
    let mut words = Vec::new();
    let mut part_start = 0;
    let mut word_start = None;
    let mut quoted = false;
    let mut guard = on_where_line(0, false);
    for (index, character) in condition.char_indices() {
        // Still inside the joint that ended the last part.
        if index < part_start {
            continue;
        }
        if !quoted && character.is_whitespace() {
            if let Some(start) = word_start.take() {
                words.push(word(start, index));
            }
            if condition[index..].starts_with(JOINT) {
                parts.push(ConditionPart {
                    text: condition[part_start..index].trim(),
                    words: std::mem::take(&mut words),
                    unterminated: false,
                });
                part_start = index + JOINT.len();
                guard = on_where_line(part_start, guard);
            }
            continue;
        }
        if !quoted && guard && condition[index..].starts_with(GLUED_JOINT) {
            if let Some(start) = word_start.take() {
                words.push(word(start, index));
            }
            parts.push(ConditionPart {
                text: condition[part_start..index].trim(),
                words: std::mem::take(&mut words),
                unterminated: false,
            });
            part_start = index + GLUED_JOINT.len();
            guard = on_where_line(part_start, guard);
            continue;
        }
        if character == '"' {
            quoted = !quoted;
        }
        word_start.get_or_insert(index);
    }
    if let Some(start) = word_start {
        words.push(word(start, condition.len()));
    }
    parts.push(ConditionPart {
        text: condition[part_start..].trim(),
        words,
        unterminated: quoted,
    });
    parts
}

/// The variable and the type of the `forall` line of a block, read from the
/// condition text the ReqSpec parser writes
/// (`[modality=M && ]forall v : T[ && where …]`). The block of a bound
/// subject has none: a ` && forall v : T` inside its `where` line is guard
/// text.
fn forall_binding(condition: Option<&str>) -> Option<(&str, &str)> {
    if subject_binding(condition).is_some() {
        return None;
    }
    condition_parts(condition?).into_iter().find_map(|part| {
        let (variable, ty) = part.text.strip_prefix("forall ")?.split_once(':')?;
        let (variable, ty) = (variable.trim(), ty.trim());
        (!variable.is_empty() && !ty.is_empty()).then_some((variable, ty))
    })
}

/// The type of the bound subject of a block (`subject <name> : <Type>`,
/// ADR-0037 section 3), read from the part `subject : <Type>` that the
/// ReqSpec parser writes into the condition text. The parser writes it as
/// the first part of the text of the block, after the `modality=` part when
/// there is one, and it is read only there: a `where` line cannot stand in
/// for it.
fn subject_binding(condition: Option<&str>) -> Option<&str> {
    let part = condition_parts(condition?)
        .into_iter()
        .find(|part| !part.text.starts_with("modality="))?;
    let ty = part.text.strip_prefix("subject :")?.trim();
    (!ty.is_empty()).then_some(ty)
}

/// What types the properties of a block: its `forall` line or the type of
/// its bound subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockBinding<'a> {
    /// `forall v : T`: a property that starts with `v.` is typed.
    Forall { variable: &'a str, ty: &'a str },
    /// `subject <name> : T`: every property is typed.
    Subject { ty: &'a str },
}

impl<'a> BlockBinding<'a> {
    /// The binding of a block, read from its condition text. The parser
    /// refuses a block with both a `forall` line and a bound subject.
    fn of(condition: Option<&'a str>) -> Option<Self> {
        forall_binding(condition)
            .map(|(variable, ty)| Self::Forall { variable, ty })
            .or_else(|| subject_binding(condition).map(|ty| Self::Subject { ty }))
    }
}

/// ADR-0026 section 1 and ADR-0037 section 3: the full attribute id of an
/// assertion, and the alias of a typed id.
///
/// When the block has `forall v : T` and the property starts with `v.`, the
/// id is `T.<rest>` and the alias is that id without the last segment of `T`
/// (`b.color` under `forall b : design_ui.Button` gives
/// `design_ui.Button.color` and `design_ui.color`). When the block has
/// `subject <name> : T`, the whole property is `<rest>`: `color` there gives
/// the same id and alias. In every other case the id is the property as
/// written and there is no alias.
fn full_attribute_id(
    property: &str,
    binding: Option<BlockBinding<'_>>,
) -> (String, Option<String>) {
    let typed = binding.and_then(|binding| match binding {
        BlockBinding::Forall { variable, ty } => {
            let rest = property.strip_prefix(variable)?.strip_prefix('.')?;
            Some((ty, rest))
        }
        BlockBinding::Subject { ty } => Some((ty, property)),
    });
    match typed {
        Some((ty, rest)) => {
            let alias = match ty.rsplit_once('.') {
                Some((namespace, _)) => format!("{namespace}.{rest}"),
                None => rest.to_owned(),
            };
            (format!("{ty}.{rest}"), Some(alias))
        }
        None => (property.to_owned(), None),
    }
}

/// The full attribute id of an assertion (ADR-0026 section 1), with what
/// the comparison of two ids needs. The conflict search compares assertions
/// through this type, and so does every caller that asks whether a name
/// reaches a claim (the name check of `raki propose`, ADR-0027): there is one
/// copy of the rule.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AttributeId {
    /// The property, or the typed id: the type of a `forall` line in place of
    /// its variable, or the term of `subject <name> : <Term>` before it.
    id: String,
    /// Set only for an id typed by a `forall` line or by a bound subject
    /// (`subject <name> : <Term>`): the id with the last segment of the type
    /// removed, which is how an id written with no type names the attribute.
    alias: Option<String>,
}

impl AttributeId {
    /// The id of a property as written, in a block whose condition text is
    /// `condition` (the text the ReqSpec parser writes).
    pub fn new(property: &str, condition: Option<&str>) -> Self {
        Self::bound(property, BlockBinding::of(condition))
    }

    /// The id of the property of an assertion with this operator. A `pre` and
    /// an `always` line has no property, only that word: it is no attribute
    /// of a bound subject, as it is none of a `forall` variable.
    fn read(property: &str, operator: AssertionOperator, condition: Option<&str>) -> Self {
        if matches!(
            operator,
            AssertionOperator::Matches | AssertionOperator::Always
        ) {
            Self::bound(property, None)
        } else {
            Self::new(property, condition)
        }
    }

    /// [`Self::new`] with the binding of the condition already read.
    fn bound(property: &str, binding: Option<BlockBinding<'_>>) -> Self {
        let (id, alias) = full_attribute_id(property.trim(), binding);
        Self { id, alias }
    }

    /// The id of an assertion.
    pub fn of(assertion: &Assertion) -> Self {
        Self::read(
            &assertion.property,
            assertion.operator,
            assertion.condition.as_deref(),
        )
    }

    /// The full attribute id.
    pub fn as_str(&self) -> &str {
        &self.id
    }

    /// The alias of a typed id: an id typed by a `forall` line or by a bound
    /// subject (`subject <name> : <Term>`, ADR-0037). `None` for every other
    /// id.
    pub fn alias(&self) -> Option<&str> {
        self.alias.as_deref()
    }

    /// ADR-0026 section 2: two full attribute ids are the same attribute
    /// when they are equal, or when exactly one is typed and its alias is the
    /// other id. An id is typed by a `forall` line or by a bound subject
    /// (`subject <name> : <Term>`, ADR-0037); the rule reads the alias and
    /// not which line typed the id. Two typed ids match only when equal, so
    /// two blocks of different types never meet. Every match has the same
    /// last segment on both sides: the rule only narrows the old tail rule.
    pub fn same_attribute(&self, other: &Self) -> bool {
        if self.id == other.id {
            return true;
        }
        match (&self.alias, &other.alias) {
            (Some(alias), None) => *alias == other.id,
            (None, Some(alias)) => *alias == self.id,
            _ => false,
        }
    }

    /// ADR-0026 section 4, the `requires` exemption: both ids end in the
    /// segment `requires`. Such a pair is compared whatever the rest of the
    /// two ids is.
    pub fn both_requires(&self, other: &Self) -> bool {
        self.ends_in_requires() && other.ends_in_requires()
    }

    fn ends_in_requires(&self) -> bool {
        self.id
            .rsplit_once('.')
            .map_or(self.id.as_str(), |(_, tail)| tail)
            == "requires"
    }

    /// Whether the conflict search takes the two ids for one attribute:
    /// [`Self::same_attribute`], or the `requires` exemption
    /// ([`Self::both_requires`]).
    pub fn reaches(&self, other: &Self) -> bool {
        self.both_requires(other) || self.same_attribute(other)
    }
}

/// The type of the `forall` line of the block of an assertion, read from its
/// condition text; `None` for a block without a `forall`.
pub fn forall_type(assertion: &Assertion) -> Option<&str> {
    forall_binding(assertion.condition.as_deref()).map(|(_, ty)| ty)
}

/// The attributes the `where` guard of the block of an assertion reads
/// through the `forall` variable, as full attribute ids, in the order
/// written: every path that starts with the variable, whatever joins the
/// tests (`and`, `or`, `&&`) and with or without spaces around an operator.
/// Empty for a block without a `forall` or without a `where`. Quoted text is
/// read by the one reader of the condition, so a path inside a quoted value
/// is no attribute.
pub fn guard_attributes(assertion: &Assertion) -> Vec<AttributeId> {
    let condition = assertion.condition.as_deref();
    let Some((variable, ty)) = forall_binding(condition) else {
        return Vec::new();
    };
    let binding = Some(BlockBinding::Forall { variable, ty });
    let mut attributes = Vec::new();
    let mut in_guard = false;
    for part in condition_parts(condition.unwrap_or_default()) {
        // A `&&` inside the guard starts a part without the word `where`.
        in_guard =
            part.text.starts_with("where ") || (in_guard && !part.text.starts_with("forall "));
        if !in_guard {
            continue;
        }
        let paths = part
            .words
            .iter()
            .flat_map(|word| unquoted_text(word.raw))
            .flat_map(|text| text.split(|c| "=!<>&|()[],".contains(c)));
        for path in paths {
            let read_through_variable = path
                .strip_prefix(variable)
                .and_then(|rest| rest.strip_prefix('.'))
                .is_some_and(|rest| !rest.is_empty());
            if read_through_variable {
                attributes.push(AttributeId::bound(path, binding));
            }
        }
    }
    attributes
}

/// The type of the bound subject of the block of an assertion
/// (`subject <name> : <Type>`, ADR-0037), as written; `None` for a block
/// without a `subject` line and for one whose line has no type.
pub fn bound_subject_type(assertion: &Assertion) -> Option<&str> {
    subject_binding(assertion.condition.as_deref())
}

/// The type that types the properties of the block of an assertion: its
/// [`forall_type`], else its [`bound_subject_type`]. A declared term is
/// found from it by its last segment.
pub fn block_type(assertion: &Assertion) -> Option<&str> {
    forall_type(assertion).or_else(|| bound_subject_type(assertion))
}

/// The subject an assertion is compared under: its own, else the one of its
/// claim; `None` when the block has no `subject`.
pub fn assertion_subject<'a>(claim: &'a Claim, assertion: &'a Assertion) -> Option<&'a str> {
    assertion
        .subject
        .as_ref()
        .or(claim.subject.as_ref())
        .map(|subject| subject.entity_type.as_str())
}

/// One `==` test of a `where` guard: `v.a.b == x`.
///
/// Two tests are equal when their variable and attribute are and their
/// values do not differ ([`guard_values_differ`]): `red` and `"red"` give one
/// test, and so do the bare `1` and `1.0`.
#[derive(Debug, Clone)]
struct GuardTest {
    /// The path up to its first `.`: the `forall` variable the test is about
    /// (`v`). Empty for a path without a `.`.
    variable: String,
    /// The path after the variable (`a.b`); the whole path when it has no
    /// `.`.
    attribute: String,
    /// The value without its double quotes.
    value: String,
    /// Whether the value was written without a double quote. Only a bare
    /// value is read as a number ([`guard_values_differ`]).
    bare: bool,
}

impl PartialEq for GuardTest {
    fn eq(&self, other: &Self) -> bool {
        (&self.variable, &self.attribute) == (&other.variable, &other.attribute)
            && !guard_values_differ(self, other)
    }
}

impl Eq for GuardTest {}

/// A guard value read as a number, as the ReqSpec parser reads a rule value:
/// an integer literal inside the `i64` range, else a float literal (`2.5`,
/// `1e3`, `inf`, a whole number outside the range).
#[derive(Debug, Clone, Copy)]
enum GuardNumber {
    Integer(i64),
    Float(f64),
}

impl GuardNumber {
    fn read(text: &str) -> Option<Self> {
        if let Ok(number) = text.parse::<i64>() {
            return Some(Self::Integer(number));
        }
        text.parse::<f64>().ok().map(Self::Float)
    }

    #[allow(clippy::cast_precision_loss)]
    fn as_float(self) -> f64 {
        match self {
            Self::Integer(number) => number as f64,
            Self::Float(number) => number,
        }
    }
}

/// Whether the values of two `==` tests of guards are two values, so that
/// no entity passes both tests (ADR-0041 section 2).
///
/// Two values written bare that are both numbers are compared by their
/// number: `1`, `1.0` and `1e0` are one value, and so are `0` and `-0.0`.
/// Two integer literals inside the `i64` range are compared exactly. Every
/// other pair is compared by its text without the double quotes, so `red`
/// and `"red"` are one value, `"1"` and `"1.0"` are two, and so are `"1.0"`
/// and the bare `1`.
fn guard_values_differ(left: &GuardTest, right: &GuardTest) -> bool {
    if left.value == right.value {
        return false;
    }
    let number = |test: &GuardTest| test.bare.then(|| GuardNumber::read(&test.value)).flatten();
    match (number(left), number(right)) {
        (Some(GuardNumber::Integer(left)), Some(GuardNumber::Integer(right))) => left != right,
        #[allow(clippy::float_cmp)]
        (Some(left), Some(right)) => left.as_float() != right.as_float(),
        _ => true,
    }
}

/// The `forall` lines and the `==` tests of the `where` guard of a block.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BlockGuard {
    /// `(variable, type)` of every `forall` line, in the order written; never
    /// empty.
    bindings: Vec<(String, String)>,
    /// The `==` tests, in the order written.
    tests: Vec<GuardTest>,
}

impl BlockGuard {
    /// The type of the variable of a test: the type of the one `forall` line
    /// that binds a variable of that name. `None` when no line or more than
    /// one line binds it; such a test never makes a guard disjoint.
    fn type_of(&self, test: &GuardTest) -> Option<&str> {
        let mut types = self
            .bindings
            .iter()
            .filter(|(variable, _)| *variable == test.variable)
            .map(|(_, ty)| ty.as_str());
        let ty = types.next()?;
        types.next().is_none().then_some(ty)
    }

    /// Whether exactly one `forall` line of the block binds the type.
    fn binds_once(&self, ty: &str) -> bool {
        self.bindings
            .iter()
            .filter(|(_, other)| other == ty)
            .count()
            == 1
    }

    /// The tests as `(attribute, value)`, without their variables.
    #[cfg(test)]
    fn attribute_tests(&self) -> impl Iterator<Item = (&str, &str)> {
        self.tests
            .iter()
            .map(|test| (test.attribute.as_str(), test.value.as_str()))
    }

    /// Whether the two guards have the same tests when the variables are
    /// left out: the same attributes in the same order, each with a value
    /// that does not differ from the other one ([`guard_values_differ`]).
    fn same_attribute_tests(&self, other: &Self) -> bool {
        self.tests.len() == other.tests.len()
            && self.tests.iter().zip(&other.tests).all(|(test, other)| {
                test.attribute == other.attribute && !guard_values_differ(test, other)
            })
    }
}

/// One token of a `where` guard: a parenthesis outside quoted text, or a
/// word without the parentheses around it.
#[derive(Debug, PartialEq, Eq)]
enum GuardToken<'a> {
    Open,
    Close,
    Word {
        /// The word as written, quotes included.
        raw: &'a str,
        /// The word without its double quotes.
        value: String,
    },
}

/// The text of a word of a guard outside its double quotes: every second
/// piece of the word split at `"`. The one rule for what is syntax and what
/// is a value in a word, for the `where` part of a guard and for the text
/// after a bare ` && ` on the `where` line alike ([`guard_attributes`],
/// [`guard_tokens`], [`guard_equalities`]).
fn unquoted_text(word: &str) -> impl Iterator<Item = &str> {
    word.split('"').step_by(2)
}

/// Whether a word of a guard has a parenthesis outside quoted text.
fn has_bare_parenthesis(word: &str) -> bool {
    unquoted_text(word).any(|text| text.contains(['(', ')']))
}

/// Whether a word of a guard is the bare word `or`, in any letter case
/// (`or`, `OR`, `Or`, `oR`). A quoted `"or"` is a value, and so is an `or`
/// inside a longer quoted text; a longer bare word that only holds the
/// letters (`order`, `x.or`) is no `or`.
fn is_bare_or(word: &str) -> bool {
    word.eq_ignore_ascii_case("or")
}

/// Whether a word of a guard has `||` outside quoted text: the word `||`
/// itself, or a longer word that holds it (`p||x.k`). A quoted `"||"` is a
/// value.
fn has_bare_double_pipe(word: &str) -> bool {
    unquoted_text(word).any(|text| text.contains("||"))
}

/// Whether a word of a guard joins two tests so that either may hold: the
/// bare word `or` in any letter case ([`is_bare_or`]) or a `||` outside
/// quoted text ([`has_bare_double_pipe`]). A guard with such a word, in its
/// `where` part or after a bare ` && ` on the `where` line, is never called
/// disjoint (`claim_guard_with_double_pipe_or_any_case_or_is_never_disjoint`).
fn is_bare_disjunction(word: &str) -> bool {
    is_bare_or(word) || has_bare_double_pipe(word)
}

/// The words of a `where` guard as tokens. The `(` a word starts with and
/// the `)` it ends with are tokens of their own; both runs are outside
/// quoted text, because a word starts and ends there. `None` when what is
/// left of a word still has a parenthesis outside quoted text (`re(d`,
/// `red)or`), and when a word is `or` in any letter case or holds `||`
/// outside quoted text ([`is_bare_disjunction`]).
///
/// These are the words of the `where` part only. The text after a bare
/// ` && ` on the `where` line is no part of it and gets no tokens: it adds
/// no test, quoted text in it is a value, and a bare `or`, a `||` or a
/// parenthesis outside quotes in it makes the guard `None`, never disjoint,
/// by the same word tests as here ([`is_bare_disjunction`],
/// [`has_bare_parenthesis`]; see [`guard_equalities`]).
fn guard_tokens<'a>(words: &[ConditionWord<'a>]) -> Option<Vec<GuardToken<'a>>> {
    let mut tokens = Vec::new();
    for word in words {
        let rest = word.raw.trim_start_matches('(');
        let core = rest.trim_end_matches(')');
        if has_bare_parenthesis(core) || is_bare_disjunction(core) {
            return None;
        }
        tokens.extend((rest.len()..word.raw.len()).map(|_| GuardToken::Open));
        if !core.is_empty() {
            tokens.push(GuardToken::Word {
                raw: core,
                value: core.replace('"', ""),
            });
        }
        tokens.extend((core.len()..rest.len()).map(|_| GuardToken::Close));
    }
    Some(tokens)
}

/// The deepest nesting of parentheses [`guard_group_tests`] reads. It bounds
/// the recursion: the first scan of a guard sees its whole depth.
const GUARD_DEPTH_LIMIT: usize = 32;

/// Add the `==` tests of the tokens of a guard, or of a parenthesised group
/// of it (`grouped`), to `tests`. The tokens are cut into tests at every
/// `and` outside parentheses. A test wholly inside one pair of parentheses
/// is a group and is read the same way; the last word of a test may stand
/// in parentheses of its own (`v.a == (x)`).
///
/// A test is three words, `path == value`. Only the value may be quoted: it
/// is the word without its `"` characters. A test whose path holds a `"` or
/// whose `==` is quoted (`"=="`, `="="`) adds no test, like a test with
/// another operator; the tests beside it are kept.
///
/// `None` when a parenthesis has no partner or stands anywhere else, when a
/// group has an empty test, and when parentheses are nested deeper than
/// [`GUARD_DEPTH_LIMIT`]: such a guard is never called disjoint.
fn guard_group_tests(
    tokens: &[GuardToken<'_>],
    grouped: bool,
    tests: &mut Vec<GuardTest>,
) -> Option<()> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut items = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            GuardToken::Open if depth == GUARD_DEPTH_LIMIT => return None,
            GuardToken::Open => depth += 1,
            GuardToken::Close => depth = depth.checked_sub(1)?,
            GuardToken::Word { raw: "and", .. } if depth == 0 => {
                items.push(&tokens[start..index]);
                start = index + 1;
            }
            GuardToken::Word { .. } => {}
        }
    }
    if depth != 0 {
        return None;
    }
    items.push(&tokens[start..]);
    for item in items {
        if item.is_empty() {
            // `a and and b` without parentheses is read as before.
            if grouped {
                return None;
            }
            continue;
        }
        if item[0] == GuardToken::Open && closing_index(item) == Some(item.len() - 1) {
            guard_group_tests(&item[1..item.len() - 1], true, tests)?;
            continue;
        }
        // Only the last word may stand in parentheses: `( ( x ) )`.
        let closes = item
            .iter()
            .rev()
            .take_while(|token| **token == GuardToken::Close)
            .count();
        let last = item.len().checked_sub(closes + 1)?;
        let first_open = last.checked_sub(closes)?;
        if item[first_open..last]
            .iter()
            .any(|token| *token != GuardToken::Open)
        {
            return None;
        }
        let mut words = Vec::new();
        for token in item[..first_open].iter().chain([&item[last]]) {
            let GuardToken::Word { raw, value } = token else {
                return None;
            };
            words.push((*raw, value));
        }
        // Only the value may be quoted. The operator is matched on the word as
        // written, so a quoted `"=="` is not the operator, and a path with a
        // `"` anywhere is no path: such a test adds nothing to the guard
        // (`claim_quote_in_guard_path_or_operator_adds_no_test`).
        if let [(path, _), ("==", _), (raw, value)] = words[..] {
            if path.contains('"') {
                continue;
            }
            let (variable, attribute) = path.split_once('.').unwrap_or(("", path));
            tests.push(GuardTest {
                variable: variable.to_owned(),
                attribute: attribute.to_owned(),
                value: value.clone(),
                bare: !raw.contains('"'),
            });
        }
    }
    Some(())
}

/// The index of the `)` that closes the `(` the tokens start with.
fn closing_index(tokens: &[GuardToken<'_>]) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            GuardToken::Open => depth += 1,
            GuardToken::Close => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            GuardToken::Word { .. } => {}
        }
    }
    None
}

/// The `forall` lines and the `==` tests of the `where` guard of a block, read
/// from the condition text the ReqSpec parser writes
/// (`[modality=M && ]forall v : T && where v.a == x and v.b == y`; a block
/// with several `forall` lines has one `forall` part for each).
///
/// `None` when the condition has no `forall`, no `where`, or a `where` that
/// contains `or` in any letter case or `||` outside quotes, or when a quoted
/// text is not closed: such a
/// guard is never called disjoint from another. The same holds for the block
/// of a bound subject, whose `where` limits nothing (ADR-0037). Each test
/// keeps the variable its path starts with, the rest of the path and the
/// value without its double quotes ([`GuardTest`]). A test with another
/// operator is left out; only the `==` tests are compared.
///
/// Parentheses outside quoted text around a test, a value or a group of
/// tests do not change the guard ([`guard_tokens`], [`guard_group_tests`]).
/// A guard with any other parenthesis is `None`.
///
/// The text after a bare ` && ` on the `where` line (a part that does not
/// start with `where `) adds no test. Quoted text in it is a value. The
/// bare word `or` in any letter case, a `||` or a parenthesis outside quotes
/// in it makes the guard `None`, so it is never called disjoint: the reader
/// cannot tell what such a guard selects
/// (`claim_guard_or_after_bare_joint_is_never_disjoint`,
/// `claim_guard_with_double_pipe_or_any_case_or_is_never_disjoint`).
///
/// Only the parts after the `where` part are scanned that way. A `forall`
/// part before it is a binding whatever its words are (`forall or : T`,
/// `forall x : T(1)`), and a `forall` part after it without such a word is
/// a binding too: it does not make the guard `None`.
fn guard_equalities(condition: Option<&str>) -> Option<BlockGuard> {
    if subject_binding(condition).is_some() {
        return None;
    }
    let mut bindings = Vec::new();
    let mut tests = Vec::new();
    let mut guarded = false;
    for part in condition_parts(condition?) {
        if part.unterminated {
            return None;
        }
        if part.text.starts_with("where ") {
            guarded = true;
            // The first word is `where` itself.
            let tokens = guard_tokens(&part.words[1..])?;
            guard_group_tests(&tokens, false, &mut tests)?;
        } else if guarded
            && part
                .words
                .iter()
                .any(|word| is_bare_disjunction(word.raw) || has_bare_parenthesis(word.raw))
        {
            // A `&&` inside the guard starts a part without the word `where`,
            // whatever its first word is. A part before the guard is not
            // scanned: `guarded` is false there.
            return None;
        } else if let Some(binding) = part.text.strip_prefix("forall ") {
            let (variable, ty) = binding.split_once(':')?;
            bindings.push((variable.trim().to_owned(), ty.trim().to_owned()));
        }
    }
    if !guarded || bindings.is_empty() {
        return None;
    }
    Some(BlockGuard { bindings, tests })
}

/// Two guards cannot hold together when each has an `==` test of the same
/// attribute of the same `forall` variable against a different value. Two
/// bare numbers of equal numeric value are one value
/// ([`guard_values_differ`]).
/// Everything else overlaps: equal values, different attributes only, one
/// side without a guard.
///
/// Two blocks with one `forall` line each: the variable is the same when
/// both lines have the same type, whatever its name, and the attribute is
/// the path after the first `.` (`b.role` and `btn.role` are one attribute).
///
/// A block with several `forall` lines
/// (`claim_guard_tests_of_different_variables_are_not_disjoint`): a test is
/// a test of the variable its path starts with. Two tests are of the same
/// variable only when their variables have the same `forall` type and either
/// the same name or that type is bound by exactly one `forall` line in each
/// block, so `p.color == red` and `b.color == green` are tests of two
/// things. A test of a name that no line, or more than one line, of its
/// block binds makes nothing disjoint.
///
/// Identical guards are never disjoint, whatever their tests say.
fn guards_are_disjoint(left: Option<&str>, right: Option<&str>) -> bool {
    let (Some(left), Some(right)) = (guard_equalities(left), guard_equalities(right)) else {
        return false;
    };
    if let ([(_, left_type)], [(_, right_type)]) = (&left.bindings[..], &right.bindings[..]) {
        return left_type == right_type
            && !left.same_attribute_tests(&right)
            && left.tests.iter().any(|test| {
                right.tests.iter().any(|other| {
                    other.attribute == test.attribute && guard_values_differ(test, other)
                })
            });
    }
    if left == right {
        return false;
    }
    left.tests.iter().any(|test| {
        let Some(ty) = left.type_of(test) else {
            return false;
        };
        right.tests.iter().any(|other| {
            other.attribute == test.attribute
                && guard_values_differ(test, other)
                && right.type_of(other) == Some(ty)
                && (other.variable == test.variable
                    || (left.binds_once(ty) && right.binds_once(ty)))
        })
    })
}

/// ADR-0026 section 3: two subjects overlap when they are equal or one side
/// has none. The match is exact, with no prefix and no hierarchy.
pub fn subjects_overlap(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (None, _) | (_, None) => true,
        (Some(left), Some(right)) => left == right,
    }
}

/// ADR-0037 section 4: the subjects of two assertions overlap when
/// [`subjects_overlap`] holds for their names, or when both are bound
/// subjects of the same type as written, whatever their names. Each side is
/// the name of the subject and the type of a bound subject.
pub fn bound_subjects_overlap(
    left: (Option<&str>, Option<&str>),
    right: (Option<&str>, Option<&str>),
) -> bool {
    subjects_overlap(left.0, right.0) || (left.1.is_some() && left.1 == right.1)
}

fn numeric_pair_contradicts(left: &ConstraintAtom, right: &ConstraintAtom) -> bool {
    let Some(left_value) = left.numeric_value else {
        return false;
    };
    let Some(right_value) = right.numeric_value else {
        return false;
    };
    // The operators after modality: a `must_not` bound is the opposite bound.
    let (Some(left_operator), Some(right_operator)) =
        (left.search_operator(), right.search_operator())
    else {
        return false;
    };

    if left_operator == AssertionOperator::Equals {
        return !numeric_satisfies(left_value, right_operator, right_value);
    }
    if right_operator == AssertionOperator::Equals {
        return !numeric_satisfies(right_value, left_operator, left_value);
    }

    let left_lower = lower_bound(left_operator, left_value);
    let right_lower = lower_bound(right_operator, right_value);
    let left_upper = upper_bound(left_operator, left_value);
    let right_upper = upper_bound(right_operator, right_value);

    let lower = max_bound(left_lower, right_lower);
    let upper = min_bound(left_upper, right_upper);
    match (lower, upper) {
        (Some((lower, lower_inclusive)), Some((upper, upper_inclusive))) => {
            // Apex-MEDIUM parenthesisation fix (hardening 2026-06-29):
            // The outer `||` connects two independent emptiness conditions;
            // adding parens around the left operand makes the top-level
            // connective unambiguous at a glance.  Rust's precedence
            // (`&&` binds tighter than `||`) already produced the correct
            // grouping before this edit — this is a cosmetic clarification,
            // NOT a behaviour change.  Truth table pinned by the test
            // `numeric_bound_empty_interval_truth_table` below.
            (lower > upper) || (lower == upper && (!lower_inclusive || !upper_inclusive))
        }
        _ => false,
    }
}

fn numeric_satisfies(subject: f64, operator: AssertionOperator, bound: f64) -> bool {
    match operator {
        AssertionOperator::Equals => subject == bound,
        AssertionOperator::GreaterThan => subject > bound,
        AssertionOperator::GreaterThanOrEqual => subject >= bound,
        AssertionOperator::LessThan => subject < bound,
        AssertionOperator::LessThanOrEqual => subject <= bound,
        _ => true,
    }
}

fn lower_bound(operator: AssertionOperator, value: f64) -> Option<(f64, bool)> {
    match operator {
        AssertionOperator::GreaterThan => Some((value, false)),
        AssertionOperator::GreaterThanOrEqual => Some((value, true)),
        _ => None,
    }
}

fn upper_bound(operator: AssertionOperator, value: f64) -> Option<(f64, bool)> {
    match operator {
        AssertionOperator::LessThan => Some((value, false)),
        AssertionOperator::LessThanOrEqual => Some((value, true)),
        _ => None,
    }
}

fn max_bound(left: Option<(f64, bool)>, right: Option<(f64, bool)>) -> Option<(f64, bool)> {
    match (left, right) {
        (Some(left), Some(right)) => {
            if left.0 > right.0 {
                Some(left)
            } else if right.0 > left.0 {
                Some(right)
            } else {
                Some((left.0, left.1 && right.1))
            }
        }
        (Some(bound), None) | (None, Some(bound)) => Some(bound),
        (None, None) => None,
    }
}

fn min_bound(left: Option<(f64, bool)>, right: Option<(f64, bool)>) -> Option<(f64, bool)> {
    match (left, right) {
        (Some(left), Some(right)) => {
            if left.0 < right.0 {
                Some(left)
            } else if right.0 < left.0 {
                Some(right)
            } else {
                Some((left.0, left.1 && right.1))
            }
        }
        (Some(bound), None) | (None, Some(bound)) => Some(bound),
        (None, None) => None,
    }
}

fn conflict_from_atoms(
    prefix: &str,
    kind: ConflictKind,
    left: &ConstraintAtom,
    right: &ConstraintAtom,
    explanation: String,
) -> Conflict {
    conflict_from_group(prefix, kind, &[left, right], explanation)
}

/// The conflict of a set of assertions: its claims, labels and owners, each
/// sorted and once, and the id from the prefix and the sorted labels.
fn conflict_from_group(
    prefix: &str,
    kind: ConflictKind,
    atoms: &[&ConstraintAtom],
    explanation: String,
) -> Conflict {
    let mut claims: Vec<_> = atoms.iter().map(|atom| atom.claim_id.clone()).collect();
    claims.sort_by_key(|id| id.to_string());
    claims.dedup();
    let mut labels: Vec<_> = atoms.iter().map(|atom| atom.label.clone()).collect();
    labels.sort();
    labels.dedup();
    let mut owners: Vec<_> = atoms.iter().map(|atom| atom.owner.clone()).collect();
    owners.sort_by_key(|owner| {
        (
            owner.email.clone(),
            owner.person_id.as_ref().map(|id| id.to_string()),
        )
    });
    owners.dedup_by(|a, b| a.email == b.email);

    Conflict {
        id: ConflictId::new(format!(
            "conflict_{}_{}",
            prefix,
            deterministic_suffix(&labels.join("|"))
        ))
        .expect("generated conflict id is valid"),
        kind,
        claims,
        assertion_labels: labels,
        decision_required_from: owners,
        explanation,
    }
}

fn semantic_profile(assertion: &Assertion) -> String {
    // Of the block of a bound subject only the type is read: its `where`
    // limits nothing (ADR-0037 section 3).
    // Property and condition only. The value is not read: a value that
    // happens to contain `api.` must not move the assertion to another
    // profile and so hide a conflict with its twin.
    let mut haystack = assertion.property.clone();
    if let Some(condition) = bound_subject_type(assertion).or(assertion.condition.as_deref()) {
        haystack.push(' ');
        haystack.push_str(condition);
    }
    profile_with(assertion.profile, &haystack)
}

/// The profile the ReqSpec parser gives an assertion of a claim of this kind
/// when its property names none.
fn kind_profile(kind: ClaimKind) -> Profile {
    match kind {
        ClaimKind::ApiContract => Profile::ApiContract,
        ClaimKind::DataLineage => Profile::DataLineage,
        ClaimKind::CodeContract => Profile::CodeContract,
        ClaimKind::TemporalWorkflow => Profile::TemporalWorkflow,
        ClaimKind::Regulatory => Profile::Regulatory,
        _ => Profile::TextIntent,
    }
}

/// The profile the ReqSpec parser gives an unbound property that starts with
/// the prefix of a profile, whatever the kind of its claim. A bare word is an
/// attribute of the type and no prefix.
fn prefix_profile(alias: &str) -> Option<String> {
    let end = alias.find(['.', '('])?;
    let profile = match &alias[..end] {
        "design_ui" => Profile::DesignUi,
        "api" => Profile::ApiContract,
        "lineage" => Profile::DataLineage,
        "security" => Profile::SecurityPolicy,
        "accessibility" => Profile::Accessibility,
        _ => return None,
    };
    Some(format!("{profile:?}"))
}

/// `profile`, or the one whose prefix `haystack` holds when it is
/// `TextIntent`.
fn profile_with(profile: Profile, haystack: &str) -> String {
    let explicit = format!("{profile:?}");
    if profile != Profile::TextIntent {
        return explicit;
    }
    if haystack.contains("design_ui.") {
        "DesignUi".to_owned()
    } else if haystack.contains("api.") {
        "ApiContract".to_owned()
    } else if haystack.contains("lineage.") {
        "DataLineage".to_owned()
    } else if haystack.contains("security.") {
        "SecurityPolicy".to_owned()
    } else if haystack.contains("accessibility.") {
        "Accessibility".to_owned()
    } else {
        explicit
    }
}

fn numeric_value(value: &Value) -> Option<f64> {
    match value {
        Value::Integer(value) => Some(*value as f64),
        Value::Float(value) if value.is_finite() => Some(*value),
        _ => None,
    }
}

/// The number a value is matched to a declared `Float` value by (ADR-0040
/// section 5): [`numeric_value`], and an infinite `Float` as the infinity
/// of its sign, which equals itself only. `None` for a value that is no
/// number.
fn domain_number(value: &Value) -> Option<f64> {
    match value {
        Value::Float(value) if value.is_infinite() => Some(*value),
        _ => numeric_value(value),
    }
}

fn deterministic_suffix(input: &str) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hueraki_core::{
        ArtifactId, Assertion, ClaimStatus, Modality, PersonId, PriorityRank, Scope, SegmentId,
        SourceSpan, Subject,
    };

    fn owner(email: &str) -> OwnerRef {
        let person_id =
            PersonId::new(format!("person_{}", email.split('@').next().unwrap())).unwrap();
        OwnerRef::new(email).unwrap().with_person_id(person_id)
    }

    fn claim(id: &str, email: &str, priority: PriorityRank, assertion: Assertion) -> Claim {
        let mut claim = Claim::new(ClaimId::new(id).unwrap(), id, priority, owner(email)).unwrap();
        claim.status = ClaimStatus::Accepted;
        claim.modality = Modality::Must;
        claim.subject = Some(Subject::new("checkout.primary_cta").unwrap());
        claim.scope = Scope::new();
        claim.scope.insert("surface", "web").unwrap();
        claim.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_product_note").unwrap(),
            SegmentId::new("segment_product_note").unwrap(),
        ));
        claim.add_assertion(assertion);
        claim.validate().unwrap();
        claim
    }

    fn assertion(id: &str, property: &str, operator: AssertionOperator, value: Value) -> Assertion {
        Assertion::new(
            AssertionId::new(id).unwrap(),
            Profile::DesignUi,
            property,
            operator,
            value,
        )
        .unwrap()
    }

    #[test]
    fn conflicting_equalities_are_unsat_with_owner_routes() {
        let claims = vec![
            claim(
                "claim_brand",
                "brand@example.com",
                PriorityRank::P0,
                assertion(
                    "assertion_green",
                    "design_ui.color",
                    AssertionOperator::Equals,
                    Value::String("design_ui.Color.brand_green_600".to_owned()),
                ),
            ),
            claim(
                "claim_product",
                "product@example.com",
                PriorityRank::P1,
                assertion(
                    "assertion_red",
                    "design_ui.color",
                    AssertionOperator::Equals,
                    Value::String("design_ui.Color.red_600".to_owned()),
                ),
            ),
        ];

        let report = solve_claims(&claims, SolverRunId::new("solver_run_1").unwrap());
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].decision_required_from.len(), 2);
        assert!(report
            .result
            .unsat_core
            .contains(&"claim_brand::assertion_green".to_owned()));
    }

    #[test]
    fn equality_and_matching_not_equal_are_unsat() {
        let claims = vec![
            claim(
                "claim_a",
                "a@example.com",
                PriorityRank::P1,
                assertion(
                    "assertion_equals",
                    "design_ui.color",
                    AssertionOperator::Equals,
                    Value::String("red".to_owned()),
                ),
            ),
            claim(
                "claim_b",
                "b@example.com",
                PriorityRank::P1,
                assertion(
                    "assertion_not_equals",
                    "design_ui.color",
                    AssertionOperator::NotEquals,
                    Value::String("red".to_owned()),
                ),
            ),
        ];

        let report = solve_claims(&claims, SolverRunId::new("solver_run_neq").unwrap());
        assert_eq!(report.result.status, SolverStatus::Unsat);
    }

    #[test]
    fn incompatible_numeric_bounds_are_unsat() {
        let claims = vec![
            claim(
                "claim_min",
                "a@example.com",
                PriorityRank::P1,
                assertion(
                    "assertion_min",
                    "api.timeout_ms",
                    AssertionOperator::GreaterThan,
                    Value::Integer(5000),
                ),
            ),
            claim(
                "claim_max",
                "b@example.com",
                PriorityRank::P1,
                assertion(
                    "assertion_max",
                    "api.timeout_ms",
                    AssertionOperator::LessThanOrEqual,
                    Value::Integer(5000),
                ),
            ),
        ];

        let report = solve_claims(&claims, SolverRunId::new("solver_run_bounds").unwrap());
        assert_eq!(report.result.status, SolverStatus::Unsat);
    }

    #[test]
    fn unsupported_operators_are_unknown_not_success() {
        let claims = vec![claim(
            "claim_lineage",
            "data@example.com",
            PriorityRank::P2,
            assertion(
                "assertion_lineage",
                "lineage.output",
                AssertionOperator::DerivesFrom,
                Value::String("lineage.input".to_owned()),
            ),
        )];

        let report = solve_claims(&claims, SolverRunId::new("solver_run_unknown").unwrap());
        assert_eq!(report.result.status, SolverStatus::Unknown);
        assert!(report.result.diagnostics[0].contains("unsupported operator"));
    }

    #[test]
    fn generic_subject_overlaps_specific_subject() {
        let mut generic = assertion(
            "assertion_green",
            "b.color",
            AssertionOperator::Equals,
            Value::String("design_ui.Color.brand_green_600".to_owned()),
        );
        generic.condition = Some("forall b : design_ui.Button".to_owned());
        generic.profile = Profile::TextIntent;

        let claims = vec![
            {
                let mut claim = claim(
                    "claim_policy",
                    "brand@example.com",
                    PriorityRank::P0,
                    generic,
                );
                claim.subject = None;
                claim
            },
            claim(
                "claim_product",
                "product@example.com",
                PriorityRank::P1,
                assertion(
                    "assertion_red",
                    "design_ui.color",
                    AssertionOperator::Equals,
                    Value::String("design_ui.Color.red_600".to_owned()),
                ),
            ),
        ];

        let report = solve_claims(&claims, SolverRunId::new("solver_run_generic").unwrap());
        assert_eq!(report.result.status, SolverStatus::Unsat);
    }

    // ---- Modality, profile and single count (issue #82) --------------------

    /// Two claims `claim_a` / `claim_b` under the same subject, each with one
    /// TextIntent assertion on `x.y`; `modality` is written the way the
    /// ReqSpec parser writes it (`modality=<Debug name>` in the condition).
    fn modal_pair(
        left: (Option<&str>, AssertionOperator, Value),
        right: (Option<&str>, AssertionOperator, Value),
    ) -> SolverReport {
        let build = |id: &str, part: (Option<&str>, AssertionOperator, Value)| {
            let mut a = assertion(&format!("assertion_{id}"), "x.y", part.1, part.2);
            a.profile = Profile::TextIntent;
            a.condition = part.0.map(|name| format!("modality={name}"));
            claim(
                &format!("claim_{id}"),
                &format!("{id}@example.com"),
                PriorityRank::P1,
                a,
            )
        };
        let claims = vec![build("a", left), build("b", right)];
        solve_claims(&claims, SolverRunId::new("solver_run_modal").unwrap())
    }

    use AssertionOperator as Op;

    #[test]
    fn must_and_must_not_same_value_conflict() {
        let report = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (Some("MustNot"), Op::Equals, Value::Integer(30)),
        );
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        assert!(
            report.conflicts[0]
                .explanation
                .contains("claim_b::assertion_b forbids x.y Equals 30"),
            "{}",
            report.conflicts[0].explanation
        );
        assert!(report.conflicts[0]
            .explanation
            .contains("claim_a::assertion_a requires"));
    }

    #[test]
    fn must_and_must_not_different_value_do_not_conflict() {
        let report = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (Some("MustNot"), Op::Equals, Value::Integer(7)),
        );
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());
    }

    #[test]
    fn must_not_keeps_the_written_operator_in_the_formula() {
        let report = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (Some("MustNot"), Op::Equals, Value::Integer(30)),
        );
        let formula = &report.bundle.constraints[1].formula;
        assert!(formula.contains("operator=Equals;"), "{formula}");
        assert!(formula.contains("condition=modality=MustNot"), "{formula}");
        // A `must` formula has no modality text at all.
        assert!(report.bundle.constraints[0]
            .formula
            .ends_with("condition=*"));
    }

    #[test]
    fn must_not_negates_the_bound_operators() {
        // (must_not operator, its bound, a `must x.y == v` that contradicts it,
        //  a `must x.y == v` that agrees with it)
        let cases = [
            // must_not x > 5  is  x <= 5
            (Op::GreaterThan, 5, 6, 5),
            // must_not x >= 5  is  x < 5
            (Op::GreaterThanOrEqual, 5, 5, 4),
            // must_not x < 5  is  x >= 5
            (Op::LessThan, 5, 4, 5),
            // must_not x <= 5  is  x > 5
            (Op::LessThanOrEqual, 5, 5, 6),
        ];
        for (operator, bound, bad, good) in cases {
            let report = modal_pair(
                (None, Op::Equals, Value::Integer(bad)),
                (Some("MustNot"), operator, Value::Integer(bound)),
            );
            assert_eq!(report.conflicts.len(), 1, "{operator:?} bad={bad}");
            assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
            let report = modal_pair(
                (None, Op::Equals, Value::Integer(good)),
                (Some("MustNot"), operator, Value::Integer(bound)),
            );
            assert!(report.conflicts.is_empty(), "{operator:?} good={good}");
        }
    }

    #[test]
    fn must_not_bound_against_must_bound() {
        // must x > 10 with must_not x > 5 (x <= 5): empty interval.
        let report = modal_pair(
            (None, Op::GreaterThan, Value::Integer(10)),
            (Some("MustNot"), Op::GreaterThan, Value::Integer(5)),
        );
        assert_eq!(report.conflicts.len(), 1);
        // must x > 1 with must_not x > 5 (x <= 5): 1 < x <= 5 is not empty.
        let report = modal_pair(
            (None, Op::GreaterThan, Value::Integer(1)),
            (Some("MustNot"), Op::GreaterThan, Value::Integer(5)),
        );
        assert!(report.conflicts.is_empty());
    }

    #[test]
    fn must_not_not_equals_is_an_equality() {
        // must_not x != 30 is x == 30, which contradicts must x == 7 once.
        let report = modal_pair(
            (None, Op::Equals, Value::Integer(7)),
            (Some("MustNot"), Op::NotEquals, Value::Integer(30)),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
    }

    #[test]
    fn must_not_without_a_negation_takes_no_part_and_is_unknown() {
        let report = modal_pair(
            (None, Op::Equals, Value::String("a".to_owned())),
            (Some("MustNot"), Op::Contains, Value::String("a".to_owned())),
        );
        assert!(report.conflicts.is_empty());
        assert_eq!(report.result.status, SolverStatus::Unknown);
        assert!(
            report.result.diagnostics[0].contains("undecided contains for claim_b::assertion_b")
        );
    }

    /// The `==` and the `contains` claim of an undecided pair on `tags`,
    /// each with the property and the block text given.
    fn undecided_pair_report(
        equals: (&str, Option<&str>),
        contains: (&str, Option<&str>),
    ) -> SolverReport {
        let build = |id: &str, operator, value: &str, side: (&str, Option<&str>)| {
            let mut a = assertion(&format!("assertion_{id}"), side.0, operator, text(value));
            a.profile = Profile::TextIntent;
            a.condition = side.1.map(str::to_owned);
            let mut claim = claim(
                &format!("claim_{id}"),
                &format!("{id}@example.com"),
                PriorityRank::P1,
                a,
            );
            claim.subject = None;
            claim
        };
        let claims = vec![
            build("doc", Op::Equals, "public", equals),
            build("job", Op::Contains, "nightly", contains),
        ];
        solve_claims(&claims, SolverRunId::new("solver_run_pair").unwrap())
    }

    /// `claim_conflicts_text_names_undecided_contains_pair`: the pair of an
    /// `undecided contains` diagnostic is on the report as data, with the
    /// `forall` line of each block, and the diagnostic text is as before.
    #[test]
    fn undecided_pair_of_two_forall_types_is_reported_as_data() {
        let report = undecided_pair_report(
            ("tags", Some("forall d : Document")),
            ("tags", Some("forall j : Job")),
        );
        assert_eq!(report.result.status, SolverStatus::Unknown);
        assert_eq!(
            report.result.diagnostics,
            ["undecided contains for claim_job::assertion_job: overlaps Equals assertion claim_doc::assertion_doc on tags"]
        );
        assert_eq!(report.undecided_pairs.len(), 1);
        let pair = &report.undecided_pairs[0];
        assert_eq!(pair.contains.label, "claim_job::assertion_job");
        assert_eq!(pair.contains.claim_id.to_string(), "claim_job");
        assert_eq!(pair.contains.operator, Op::Contains);
        assert_eq!(
            pair.contains.forall,
            Some(("j".to_owned(), "Job".to_owned()))
        );
        assert!(!pair.contains.written_with_variable);
        assert_eq!(pair.scalar.label, "claim_doc::assertion_doc");
        assert_eq!(pair.scalar.claim_id.to_string(), "claim_doc");
        assert_eq!(pair.scalar.operator, Op::Equals);
        assert_eq!(
            pair.scalar.forall,
            Some(("d".to_owned(), "Document".to_owned()))
        );
        assert_eq!(pair.attribute, "tags");
        assert_eq!(
            pair.keep_apart(),
            Some(("j.tags".to_owned(), "d.tags".to_owned()))
        );
    }

    /// Written with the variable of each block, the two attributes have
    /// different full ids: the pair is not compared and nothing is undecided.
    #[test]
    fn undecided_pair_is_gone_when_each_side_names_its_variable() {
        let report = undecided_pair_report(
            ("d.tags", Some("forall d : Document")),
            ("j.tags", Some("forall j : Job")),
        );
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.undecided_pairs.is_empty());
    }

    /// The properties to write keep every segment of a dotted attribute, and
    /// a side already written with its variable stays as written.
    #[test]
    fn undecided_pair_keep_apart_writes_the_whole_property() {
        let document = Some("forall d : Document");
        let job = Some("forall j : Job");
        for (equals, contains, expected) in [
            ("meta.tags", "meta.tags", ("j.meta.tags", "d.meta.tags")),
            ("d.tags", "tags", ("j.tags", "d.tags")),
            ("tags", "j.tags", ("j.tags", "d.tags")),
            ("d.meta.tags", "meta.tags", ("j.meta.tags", "d.meta.tags")),
        ] {
            let report = undecided_pair_report((equals, document), (contains, job));
            assert_eq!(report.result.status, SolverStatus::Unknown, "{equals}");
            assert_eq!(report.undecided_pairs.len(), 1, "{equals}");
            assert_eq!(
                report.undecided_pairs[0].keep_apart(),
                Some((expected.0.to_owned(), expected.1.to_owned())),
                "{equals} {contains}"
            );
            // Written that way the two are apart.
            let apart = undecided_pair_report((expected.1, document), (expected.0, job));
            assert_eq!(apart.result.status, SolverStatus::Sat, "{equals}");
        }
    }

    /// Under a type with a namespace the variable stands in place of the
    /// namespace of a property written with it: the alias of `i.state` under
    /// `forall i : shop.Item` is `shop.state` (ADR-0026 section 1), and
    /// `i.shop.state` is another attribute.
    #[test]
    fn undecided_pair_keep_apart_puts_the_variable_in_place_of_the_namespace() {
        let order = Some("forall o : shop.Order");
        let item = Some("forall i : shop.Item");
        for (equals, contains, expected) in [
            ("o.state", "shop.state", ("i.state", "o.state")),
            ("shop.state", "i.state", ("i.state", "o.state")),
            ("shop.state", "shop.state", ("i.state", "o.state")),
            (
                "shop.meta.state",
                "i.meta.state",
                ("i.meta.state", "o.meta.state"),
            ),
            ("state", "state", ("i.state", "o.state")),
            // Written with the full type of its own block, and with the
            // type of the other block.
            (
                "shop.Item.state",
                "shop.Item.state",
                ("i.state", "o.Item.state"),
            ),
        ] {
            let report = undecided_pair_report((equals, order), (contains, item));
            assert_eq!(report.result.status, SolverStatus::Unknown, "{equals}");
            assert_eq!(report.undecided_pairs.len(), 1, "{equals}");
            assert_eq!(
                report.undecided_pairs[0].keep_apart(),
                Some((expected.0.to_owned(), expected.1.to_owned())),
                "{equals} {contains}"
            );
            // Written that way the two are apart.
            let apart = undecided_pair_report((expected.1, order), (expected.0, item));
            assert_eq!(apart.result.status, SolverStatus::Sat, "{equals}");
        }
    }

    /// The namespace of a type is all of it before its last segment, and a
    /// type without one is put aside whole.
    #[test]
    fn undecided_pair_keep_apart_reads_a_long_namespace_and_a_bare_type() {
        for (order, item, equals, contains, expected) in [
            (
                "forall o : org.shop.Order",
                "forall i : org.shop.Item",
                "org.shop.state",
                "org.shop.state",
                ("i.state", "o.state"),
            ),
            (
                "forall o : org.shop.Order",
                "forall i : org.shop.Item",
                "org.shop.Item.state",
                "org.shop.Item.state",
                ("i.state", "o.Item.state"),
            ),
            (
                "forall d : Document",
                "forall j : Job",
                "Job.tags",
                "Job.tags",
                ("j.tags", "d.Job.tags"),
            ),
        ] {
            let report = undecided_pair_report((equals, Some(order)), (contains, Some(item)));
            assert_eq!(report.result.status, SolverStatus::Unknown, "{equals}");
            assert_eq!(report.undecided_pairs.len(), 1, "{equals}");
            assert_eq!(
                report.undecided_pairs[0].keep_apart(),
                Some((expected.0.to_owned(), expected.1.to_owned())),
                "{equals} {contains}"
            );
            // Written that way the two are apart.
            let apart = undecided_pair_report((expected.1, Some(order)), (expected.0, Some(item)));
            assert_eq!(apart.result.status, SolverStatus::Sat, "{equals}");
        }
    }

    /// A property written with the variable of a later `forall` line is not
    /// typed by the first one, so no way to keep the pair apart is offered.
    #[test]
    fn undecided_pair_on_a_later_forall_variable_has_no_keep_apart() {
        let report = undecided_pair_report(
            ("x.tags", Some("forall a : A && forall x : Doc")),
            ("x.tags", Some("forall b : B && forall x : Job")),
        );
        assert_eq!(report.result.status, SolverStatus::Unknown);
        assert_eq!(report.undecided_pairs.len(), 1);
        assert_eq!(report.undecided_pairs[0].contains.typed_property, None);
        assert_eq!(report.undecided_pairs[0].keep_apart(), None);
    }

    /// Two attributes that end in `requires` are compared whatever the rest
    /// of their ids is (ADR-0026 section 4), so the variable does not keep
    /// them apart and no way is offered.
    #[test]
    fn undecided_pair_on_requires_has_no_keep_apart() {
        let document = Some("forall d : Document");
        let job = Some("forall j : Job");
        for (equals, contains) in [
            ("requires", "requires"),
            ("d.requires", "j.requires"),
            ("meta.requires", "requires"),
        ] {
            let report = undecided_pair_report((equals, document), (contains, job));
            assert_eq!(report.result.status, SolverStatus::Unknown, "{equals}");
            assert_eq!(report.undecided_pairs.len(), 1, "{equals}");
            assert_eq!(report.undecided_pairs[0].keep_apart(), None, "{equals}");
        }
    }

    /// No way to keep the pair apart is offered when a block has no `forall`
    /// line, or when both blocks have the same type.
    #[test]
    fn undecided_pair_without_two_forall_types_has_no_keep_apart() {
        for (equals, contains) in [
            (("x.tags", None), ("x.tags", None)),
            (("tags", Some("forall d : Document")), ("tags", None)),
            (
                ("tags", Some("forall d : Document")),
                ("tags", Some("forall e : Document")),
            ),
            (
                ("d.tags", Some("forall d : Document")),
                ("e.tags", Some("forall e : Document")),
            ),
        ] {
            let report = undecided_pair_report(equals, contains);
            assert_eq!(report.result.status, SolverStatus::Unknown, "{equals:?}");
            assert_eq!(report.undecided_pairs.len(), 1, "{equals:?}");
            assert_eq!(report.undecided_pairs[0].keep_apart(), None, "{equals:?}");
        }
    }

    /// When one `forall` type is a prefix of the other and both blocks write
    /// the full property, the two spellings (`a.Item.state` and `i.state`)
    /// have one full id: they are not kept apart, so no way is offered.
    #[test]
    fn undecided_pair_of_nested_forall_types_has_no_keep_apart() {
        for (outer, inner, property) in [
            ("forall a : shop", "forall i : shop.Item", "shop.Item.state"),
            ("forall j : Job", "forall p : Job.Part", "Job.Part.tags"),
            (
                "forall i : shop.Item",
                "forall s : shop.Item.Sub",
                "shop.Item.Sub.state",
            ),
        ] {
            for (equals, contains) in [(outer, inner), (inner, outer)] {
                let report =
                    undecided_pair_report((property, Some(equals)), (property, Some(contains)));
                assert_eq!(report.result.status, SolverStatus::Unknown, "{property}");
                assert_eq!(report.undecided_pairs.len(), 1, "{property}");
                assert_eq!(
                    report.undecided_pairs[0].keep_apart(),
                    None,
                    "{property} {contains}"
                );
            }
        }
    }

    /// `claim_conflicts_text_names_undecided_contains_pair`: the two
    /// spellings `keep_apart` returns are never one attribute for the
    /// conflict search, each read in the block of its side.
    #[test]
    fn undecided_pair_keep_apart_spellings_do_not_reach_each_other() {
        let blocks = [
            "forall d : Document",
            "forall j : Job",
            "forall p : Job.Part",
            "forall a : shop",
            "forall i : shop.Item",
            "forall o : shop.Order",
            "forall s : shop.Item.Sub",
        ];
        let properties = [
            "tags",
            "meta.tags",
            "requires",
            "Job.tags",
            "Job.Part.tags",
            "shop.state",
            "shop.Item.state",
            "shop.Item.Sub.state",
            "Item.state",
        ];
        let mut kept_apart = 0;
        for equals in blocks {
            for contains in blocks {
                for property in properties {
                    let report =
                        undecided_pair_report((property, Some(equals)), (property, Some(contains)));
                    assert_eq!(report.undecided_pairs.len(), 1, "{property}");
                    let pair = &report.undecided_pairs[0];
                    let Some((contains_spelling, equals_spelling)) = pair.keep_apart() else {
                        continue;
                    };
                    kept_apart += 1;
                    let contains_id = AttributeId::new(&contains_spelling, Some(contains));
                    let equals_id = AttributeId::new(&equals_spelling, Some(equals));
                    assert!(
                        !contains_id.reaches(&equals_id) && !equals_id.reaches(&contains_id),
                        "{property}: {contains_spelling} under {contains} and \
                         {equals_spelling} under {equals}"
                    );
                    // Written that way the spec is decided.
                    let apart = undecided_pair_report(
                        (&equals_spelling, Some(equals)),
                        (&contains_spelling, Some(contains)),
                    );
                    assert_eq!(apart.result.status, SolverStatus::Sat, "{property}");
                }
            }
        }
        assert!(kept_apart > 100, "{kept_apart}");
    }

    /// A run with `unsupported operator` diagnostics only has no pair.
    #[test]
    fn undecided_pair_list_is_empty_for_an_unsupported_operator() {
        let report = modal_pair(
            (None, Op::Matches, text("a")),
            (None, Op::Equals, text("a")),
        );
        assert!(report.undecided_pairs.is_empty());
    }

    fn text(value: &str) -> Value {
        Value::String(value.to_owned())
    }

    #[test]
    fn lone_must_contains_is_sat() {
        for modality in [None, Some("MustNot"), Some("Should"), Some("May")] {
            let mut a = assertion("assertion_a", "a.b", Op::Contains, text("x"));
            a.profile = Profile::TextIntent;
            a.condition = modality.map(|name| format!("modality={name}"));
            let claims = vec![claim("claim_a", "a@example.com", PriorityRank::P1, a)];
            let report = solve_claims(&claims, SolverRunId::new("solver_run_contains").unwrap());
            assert_eq!(report.result.status, SolverStatus::Sat, "{modality:?}");
            assert!(report.conflicts.is_empty(), "{modality:?}");
            assert!(report.result.diagnostics.is_empty(), "{modality:?}");
        }
    }

    #[test]
    fn may_contains_is_sat_next_to_a_must_should_or_may_contains() {
        for other in [None, Some("Should"), Some("May")] {
            for value in ["z", "w"] {
                for report in [
                    modal_pair(
                        (Some("May"), Op::Contains, text("z")),
                        (other, Op::Contains, text(value)),
                    ),
                    modal_pair(
                        (other, Op::Contains, text(value)),
                        (Some("May"), Op::Contains, text("z")),
                    ),
                ] {
                    assert_eq!(report.result.status, SolverStatus::Sat, "{other:?}");
                    assert!(report.conflicts.is_empty(), "{other:?}");
                    assert!(report.result.diagnostics.is_empty(), "{other:?}");
                }
            }
        }
        // Another value than the forbidden one: no conflict.
        let report = modal_pair(
            (Some("May"), Op::Contains, text("z")),
            (Some("MustNot"), Op::Contains, text("w")),
        );
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());
    }

    /// ADR-0028: a value that is permitted and forbidden as a member.
    #[test]
    fn may_contains_conflicts_with_must_not_contains_of_the_same_value() {
        for (left, right) in [
            (Some("May"), Some("MustNot")),
            (Some("MustNot"), Some("May")),
        ] {
            let report = modal_pair(
                (left, Op::Contains, text("amount")),
                (right, Op::Contains, text("amount")),
            );
            assert_eq!(report.result.status, SolverStatus::Unsat);
            assert_eq!(report.conflicts.len(), 1);
            let conflict = &report.conflicts[0];
            assert_eq!(conflict.kind, ConflictKind::HardContradiction);
            assert!(conflict.id.to_string().starts_with("conflict_membership_"));
            let (may, must_not) = if left == Some("May") {
                ("claim_a::assertion_a", "claim_b::assertion_b")
            } else {
                ("claim_b::assertion_b", "claim_a::assertion_a")
            };
            assert!(
                conflict
                    .explanation
                    .contains(&format!("{may} permits x.y Contains amount"))
                    && conflict
                        .explanation
                        .contains(&format!("{must_not} forbids x.y Contains amount")),
                "{}",
                conflict.explanation
            );
            assert!(report.result.diagnostics.is_empty());
        }
    }

    #[test]
    fn must_and_must_not_contains_same_value_is_one_hard_conflict() {
        for (left, right) in [(None, Some("MustNot")), (Some("MustNot"), None)] {
            let report = modal_pair(
                (left, Op::Contains, text("amount")),
                (right, Op::Contains, text("amount")),
            );
            assert_eq!(report.result.status, SolverStatus::Unsat);
            assert_eq!(report.conflicts.len(), 1);
            let conflict = &report.conflicts[0];
            assert_eq!(conflict.kind, ConflictKind::HardContradiction);
            assert!(conflict.id.to_string().starts_with("conflict_membership_"));
            assert_eq!(
                report.result.unsat_core,
                vec![
                    "claim_a::assertion_a".to_owned(),
                    "claim_b::assertion_b".to_owned()
                ]
            );
            assert!(report.result.diagnostics.is_empty());
            let (must, must_not) = if left.is_none() {
                ("a", "b")
            } else {
                ("b", "a")
            };
            assert!(
                conflict.explanation.contains(&format!(
                    "claim_{must}::assertion_{must} requires x.y Contains"
                )),
                "{}",
                conflict.explanation
            );
            assert!(
                conflict.explanation.contains(&format!(
                    "claim_{must_not}::assertion_{must_not} forbids x.y Contains"
                )),
                "{}",
                conflict.explanation
            );
        }
    }

    #[test]
    fn should_side_makes_the_contains_conflict_soft() {
        let report = modal_pair(
            (Some("Should"), Op::Contains, text("amount")),
            (Some("MustNot"), Op::Contains, text("amount")),
        );
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::SoftPolicyConflict);
        assert!(report.conflicts[0]
            .explanation
            .contains("claim_a::assertion_a prefers"));
        assert!(report.conflicts[0]
            .explanation
            .contains("claim_b::assertion_b forbids"));

        // `should` next to `must` of the same value agrees: both want it in.
        let report = modal_pair(
            (Some("Should"), Op::Contains, text("amount")),
            (None, Op::Contains, text("amount")),
        );
        assert_eq!(report.result.status, SolverStatus::Sat);
    }

    #[test]
    fn contains_of_different_values_is_sat() {
        let cases = [
            ((None, "a"), (None, "b")),
            ((None, "a"), (Some("MustNot"), "b")),
            ((Some("MustNot"), "a"), (Some("MustNot"), "b")),
            ((Some("MustNot"), "a"), (Some("MustNot"), "a")),
            ((None, "a"), (None, "a")),
        ];
        for (left, right) in cases {
            let report = modal_pair(
                (left.0, Op::Contains, text(left.1)),
                (right.0, Op::Contains, text(right.1)),
            );
            assert_eq!(
                report.result.status,
                SolverStatus::Sat,
                "{left:?} {right:?}"
            );
            assert!(report.conflicts.is_empty(), "{left:?} {right:?}");
            assert!(report.result.diagnostics.is_empty(), "{left:?} {right:?}");
        }
    }

    #[test]
    fn mixed_contains_and_scalar_overlap_is_unknown() {
        for scalar in [
            Op::Equals,
            Op::NotEquals,
            Op::GreaterThan,
            Op::LessThanOrEqual,
        ] {
            for modality in [None, Some("MustNot"), Some("Should")] {
                let report = modal_pair(
                    (None, scalar, Value::Integer(3)),
                    (modality, Op::Contains, Value::Integer(3)),
                );
                assert!(report.conflicts.is_empty(), "{scalar:?} {modality:?}");
                assert_eq!(report.result.status, SolverStatus::Unknown);
                assert_eq!(report.result.diagnostics.len(), 1);
                let diagnostic = &report.result.diagnostics[0];
                assert!(
                    diagnostic.contains("claim_b::assertion_b")
                        && diagnostic.contains("claim_a::assertion_a"),
                    "{diagnostic}"
                );
                assert!(!diagnostic.contains("unsupported operator"), "{diagnostic}");
            }
        }
    }

    #[test]
    fn may_side_keeps_mixed_contains_and_scalar_sat() {
        // ADR-0028: a pair of a `contains` and a scalar assertion with a
        // `may` side is not compared, so nothing is undecided.
        for (left, right) in [
            ((None, Op::Equals), (Some("May"), Op::Contains)),
            ((Some("MustNot"), Op::Equals), (Some("May"), Op::Contains)),
            ((Some("May"), Op::Equals), (Some("MustNot"), Op::Contains)),
            ((Some("May"), Op::Equals), (None, Op::Contains)),
            ((Some("May"), Op::NotEquals), (None, Op::Contains)),
            ((Some("May"), Op::Equals), (Some("May"), Op::Contains)),
            ((Some("May"), Op::Equals), (Some("Should"), Op::Contains)),
        ] {
            for swap in [false, true] {
                let a = (left.0, left.1, text("a"));
                let b = (right.0, right.1, text("a"));
                let report = if swap {
                    modal_pair(b, a)
                } else {
                    modal_pair(a, b)
                };
                assert_eq!(
                    report.result.status,
                    SolverStatus::Sat,
                    "{left:?} {right:?}"
                );
                assert!(report.conflicts.is_empty(), "{left:?} {right:?}");
                assert!(report.result.diagnostics.is_empty(), "{left:?} {right:?}");
            }
        }
    }

    #[test]
    fn contains_is_not_compared_outside_the_overlap_rule() {
        // Another property tail: no membership conflict, nothing undecided.
        let build = |id: &str, property: &str, modality: Option<&str>, operator, value| {
            let mut a = assertion(&format!("assertion_{id}"), property, operator, value);
            a.profile = Profile::TextIntent;
            a.condition = modality.map(|name| format!("modality={name}"));
            claim(
                &format!("claim_{id}"),
                &format!("{id}@example.com"),
                PriorityRank::P1,
                a,
            )
        };
        let run = || SolverRunId::new("solver_run_contains").unwrap();
        let claims = vec![
            build("a", "x.fields", None, Op::Contains, text("amount")),
            build(
                "b",
                "x.other",
                Some("MustNot"),
                Op::Contains,
                text("amount"),
            ),
            build("c", "x.name", None, Op::Equals, text("amount")),
        ];
        let report = solve_claims(&claims, run());
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());

        // A membership conflict next to a scalar conflict: one conflict each,
        // and the contains labels are in the membership conflict only.
        let claims = vec![
            build("a", "x.fields", None, Op::Contains, text("amount")),
            build(
                "b",
                "x.fields",
                Some("MustNot"),
                Op::Contains,
                text("amount"),
            ),
            build("c", "x.name", None, Op::Equals, text("p")),
            build("d", "x.name", None, Op::Equals, text("q")),
        ];
        let report = solve_claims(&claims, run());
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 2);
        for conflict in &report.conflicts {
            let contains_labels = conflict
                .assertion_labels
                .iter()
                .filter(|label| label.starts_with("claim_a") || label.starts_with("claim_b"))
                .count();
            let membership = conflict.id.to_string().starts_with("conflict_membership_");
            assert_eq!(contains_labels, if membership { 2 } else { 0 });
        }
    }

    // ADR-0028 (issue #215). These tests replace `may_never_conflicts`,
    // which asserted the rule of ADR-0005 that this ADR reverses.

    /// `claim_may_conflicts_with_must_and_must_not`: a `may` is compared
    /// with its written operator against a `must`.
    #[test]
    fn claim_may_conflicts_with_must_and_must_not_holds_against_a_must_per_operator() {
        for (operator, prefix) in [
            (Op::Equals, Some("conflict_equality_")),
            (Op::LessThan, Some("conflict_numeric_")),
            (Op::LessThanOrEqual, Some("conflict_numeric_")),
            (Op::NotEquals, None),
            (Op::GreaterThan, None),
            (Op::GreaterThanOrEqual, None),
        ] {
            for swap in [false, true] {
                let must = (None, Op::Equals, Value::Integer(30));
                let may = (Some("May"), operator, Value::Integer(7));
                let report = if swap {
                    modal_pair(may, must)
                } else {
                    modal_pair(must, may)
                };
                match prefix {
                    Some(prefix) => {
                        assert_eq!(report.result.status, SolverStatus::Unsat, "{operator:?}");
                        assert_eq!(report.conflicts.len(), 1, "{operator:?}");
                        let conflict = &report.conflicts[0];
                        assert_eq!(conflict.kind, ConflictKind::HardContradiction);
                        assert!(
                            conflict.id.to_string().starts_with(prefix),
                            "{operator:?} {}",
                            conflict.id
                        );
                        assert_eq!(
                            conflict.assertion_labels,
                            vec![
                                "claim_a::assertion_a".to_owned(),
                                "claim_b::assertion_b".to_owned()
                            ]
                        );
                    }
                    None => {
                        assert_eq!(report.result.status, SolverStatus::Sat, "{operator:?}");
                        assert!(report.conflicts.is_empty(), "{operator:?}");
                    }
                }
            }
        }
        // `may x != 30` against `must x == 30`: the permitted states are
        // all ruled out.
        let report = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (Some("May"), Op::NotEquals, Value::Integer(30)),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        // A `must` bound against a `may` bound with no common state.
        let report = modal_pair(
            (None, Op::GreaterThan, Value::Integer(10)),
            (Some("May"), Op::LessThan, Value::Integer(5)),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_numeric_"));
    }

    #[test]
    fn may_conflicts_with_must_not_of_the_same_value_only() {
        for swap in [false, true] {
            let may = (Some("May"), Op::Equals, Value::Integer(30));
            let must_not = (Some("MustNot"), Op::Equals, Value::Integer(30));
            let report = if swap {
                modal_pair(must_not, may)
            } else {
                modal_pair(may, must_not)
            };
            assert_eq!(report.result.status, SolverStatus::Unsat);
            assert_eq!(report.conflicts.len(), 1);
            assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
            assert!(report.conflicts[0]
                .id
                .to_string()
                .starts_with("conflict_equality_"));
        }
        // `may x == 7` against `must_not x == 30`: 7 is not forbidden.
        let report = modal_pair(
            (Some("May"), Op::Equals, Value::Integer(7)),
            (Some("MustNot"), Op::Equals, Value::Integer(30)),
        );
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());
        // `may x > 40` against `must_not x > 5` (x <= 5): no common state.
        let report = modal_pair(
            (Some("May"), Op::GreaterThan, Value::Integer(40)),
            (Some("MustNot"), Op::GreaterThan, Value::Integer(5)),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
    }

    /// The other half of the claim: a `may` against a `may` or a `should`
    /// is never a conflict, in any pass, whatever the operators and values.
    #[test]
    fn claim_may_conflicts_with_must_and_must_not_holds_for_may_against_may_or_should() {
        let operators = [
            Op::Equals,
            Op::NotEquals,
            Op::GreaterThan,
            Op::GreaterThanOrEqual,
            Op::LessThan,
            Op::LessThanOrEqual,
            Op::Contains,
        ];
        for other in ["May", "Should"] {
            for left_operator in operators {
                for right_operator in operators {
                    for (left_value, right_value) in [(30, 30), (30, 7), (7, 30)] {
                        for swap in [false, true] {
                            let may = (Some("May"), left_operator, Value::Integer(left_value));
                            let weak = (Some(other), right_operator, Value::Integer(right_value));
                            let report = if swap {
                                modal_pair(weak, may)
                            } else {
                                modal_pair(may, weak)
                            };
                            let what = format!(
                                "may {left_operator:?} {left_value} / {other} {right_operator:?} {right_value}"
                            );
                            assert!(report.conflicts.is_empty(), "{what}");
                            assert_eq!(report.result.status, SolverStatus::Sat, "{what}");
                            assert!(report.result.diagnostics.is_empty(), "{what}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn may_conflict_explanation_says_permits() {
        let report = modal_pair(
            (Some("May"), Op::Equals, Value::Integer(7)),
            (None, Op::Equals, Value::Integer(30)),
        );
        assert_eq!(
            report.conflicts[0].explanation,
            "claim_a::assertion_a permits x.y Equals 7, while \
             claim_b::assertion_b requires x.y Equals 30"
        );
        let report = modal_pair(
            (Some("MustNot"), Op::Equals, Value::Integer(30)),
            (Some("May"), Op::Equals, Value::Integer(30)),
        );
        assert_eq!(
            report.conflicts[0].explanation,
            "claim_a::assertion_a forbids x.y Equals 30, while \
             claim_b::assertion_b permits x.y Equals 30"
        );
    }

    /// A `may` conflict is resolved by priority, or escalated, as a conflict
    /// of two `must` assertions is; and it does not change the id of the
    /// `must`/`must` or `must`/`should` twin of the same labels.
    #[test]
    fn may_conflict_is_resolved_like_a_must_conflict_and_ids_are_stable() {
        let pair = |modality: Option<&str>| {
            modal_pair(
                (None, Op::Equals, Value::Integer(30)),
                (modality, Op::Equals, Value::Integer(7)),
            )
        };
        let must = pair(None);
        let may = pair(Some("May"));
        let should = pair(Some("Should"));
        // The id is built from the pass and the labels only.
        assert_eq!(must.conflicts[0].id, may.conflicts[0].id);
        assert_eq!(must.conflicts[0].id, should.conflicts[0].id);
        assert_eq!(must.conflicts[0].kind, may.conflicts[0].kind);
        assert_eq!(should.conflicts[0].kind, ConflictKind::SoftPolicyConflict);
        assert_eq!(
            must.conflicts[0].decision_required_from,
            may.conflicts[0].decision_required_from
        );
    }

    /// Two `requires` assertions with a `may` side: hard, not divergent.
    #[test]
    fn may_side_on_requires_is_a_hard_contradiction() {
        let build = |id: &str, modality: Option<&str>, value: &str| {
            let mut a = assertion(
                &format!("assertion_{id}"),
                "x.requires",
                Op::Equals,
                text(value),
            );
            a.profile = Profile::TextIntent;
            a.condition = modality.map(|name| format!("modality={name}"));
            claim(
                &format!("claim_{id}"),
                &format!("{id}@example.com"),
                PriorityRank::P1,
                a,
            )
        };
        let run = || SolverRunId::new("solver_run_requires").unwrap();
        let report = solve_claims(
            &[build("a", None, "A"), build("b", Some("May"), "B")],
            run(),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_equality_"));
        let report = solve_claims(&[build("a", None, "A"), build("b", None, "B")], run());
        assert_eq!(report.conflicts[0].kind, ConflictKind::DivergentRequirement);
    }

    /// The overlap rule holds for `may`: disjoint guards, another attribute
    /// or another subject are not compared; overlapping guards are.
    #[test]
    fn may_is_compared_only_inside_the_overlap_rule() {
        let may = |guard: Option<&str>| {
            let mut c = guarded_claim("right_claim", "d", guard, "64");
            let condition = c.assertions[0].condition.take().unwrap();
            c.assertions[0].condition = Some(format!("modality=May && {condition}"));
            c
        };
        let run = |claims: &[Claim]| solve_claims(claims, SolverRunId::new("run_may").unwrap());

        // Disjoint guards: not compared.
        let report = run(&[
            guarded_claim("left_claim", "c", Some("c.mode == v1"), "2"),
            may(Some("d.mode == v2")),
        ]);
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());

        // Overlapping guards (equal, or one side unguarded): a conflict.
        for (left, right) in [
            (Some("c.mode == v1"), Some("d.mode == v1")),
            (Some("c.mode == v1"), None),
            (None, Some("d.mode == v2")),
        ] {
            let report = run(&[guarded_claim("left_claim", "c", left, "2"), may(right)]);
            assert_eq!(
                report.result.status,
                SolverStatus::Unsat,
                "{left:?} {right:?}"
            );
            assert_eq!(report.conflicts.len(), 1);
            assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        }

        // Another attribute id, and another subject.
        let build = |id: &str, subject: &str, property: &str, modality: Option<&str>, value| {
            let mut a = assertion(&format!("assertion_{id}"), property, Op::Equals, value);
            a.profile = Profile::TextIntent;
            a.condition = modality.map(|name| format!("modality={name}"));
            let mut c = claim(
                &format!("claim_{id}"),
                &format!("{id}@example.com"),
                PriorityRank::P1,
                a,
            );
            c.subject = Some(Subject::new(subject).unwrap());
            c
        };
        for (subject, property) in [("s.one", "erasure.days"), ("s.two", "retention.days")] {
            let report = run(&[
                build("a", "s.one", "retention.days", None, Value::Integer(30)),
                build("b", subject, property, Some("May"), Value::Integer(7)),
            ]);
            assert_eq!(
                report.result.status,
                SolverStatus::Sat,
                "{subject} {property}"
            );
            assert!(report.conflicts.is_empty(), "{subject} {property}");
        }
        let report = run(&[
            build("a", "s.one", "retention.days", None, Value::Integer(30)),
            build(
                "b",
                "s.one",
                "retention.days",
                Some("May"),
                Value::Integer(7),
            ),
        ]);
        assert_eq!(report.conflicts.len(), 1);
    }

    #[test]
    fn should_side_makes_the_conflict_soft() {
        let report = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (Some("Should"), Op::Equals, Value::Integer(7)),
        );
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::SoftPolicyConflict);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_equality_"));
        assert!(report.conflicts[0]
            .explanation
            .contains("claim_b::assertion_b prefers"));

        // A numeric-only contradiction with a `should` side is soft too.
        let report = modal_pair(
            (None, Op::GreaterThan, Value::Integer(10)),
            (Some("Should"), Op::LessThan, Value::Integer(5)),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::SoftPolicyConflict);

        // `should` against `must_not` of the same value.
        let report = modal_pair(
            (Some("Should"), Op::Equals, Value::Integer(30)),
            (Some("MustNot"), Op::Equals, Value::Integer(30)),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::SoftPolicyConflict);
    }

    #[test]
    fn modality_does_not_move_the_conflict_id_of_must() {
        // The id hashes the sorted labels only.
        let must = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (None, Op::Equals, Value::Integer(7)),
        );
        let should = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (Some("Should"), Op::Equals, Value::Integer(7)),
        );
        assert_eq!(must.conflicts[0].id, should.conflicts[0].id);
        assert_eq!(must.conflicts[0].kind, ConflictKind::HardContradiction);
        assert!(must.conflicts[0].explanation.contains(
            "claim_a::assertion_a requires x.y Equals 30, while claim_b::assertion_b requires x.y Equals 7"
        ));
    }

    #[test]
    fn numeric_contradiction_of_one_pair_is_counted_once() {
        let report = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (None, Op::Equals, Value::Integer(7)),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_equality_"));
        assert_eq!(report.result.unsat_core.len(), 2);

        // A bound contradiction that is not an equality one stays.
        let report = modal_pair(
            (None, Op::Equals, Value::Integer(30)),
            (None, Op::LessThan, Value::Integer(7)),
        );
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_numeric_"));
    }

    #[test]
    fn value_text_does_not_choose_the_profile() {
        // `api.` in one value used to move that assertion to ApiContract and
        // hide the conflict with its twin.
        let build = |id: &str, value: &str| {
            let mut a = assertion(
                &format!("assertion_{id}"),
                "retention.mode",
                Op::Equals,
                Value::String(value.to_owned()),
            );
            a.profile = Profile::TextIntent;
            claim(&format!("claim_{id}"), "o@example.com", PriorityRank::P1, a)
        };
        let claims = vec![build("a", "api.Mode.keep"), build("b", "other.Mode.drop")];
        let report = solve_claims(&claims, SolverRunId::new("solver_run_profile").unwrap());
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.bundle.constraints[0]
            .formula
            .starts_with("profile=TextIntent;"));

        // Property and condition still choose it.
        let mut a = assertion("assertion_p", "api.mode", Op::Equals, Value::Integer(1));
        a.profile = Profile::TextIntent;
        assert_eq!(semantic_profile(&a), "ApiContract");
        let mut a = assertion("assertion_c", "b.mode", Op::Equals, Value::Integer(1));
        a.profile = Profile::TextIntent;
        a.condition = Some("forall b : security.Rule".to_owned());
        assert_eq!(semantic_profile(&a), "SecurityPolicy");
        // Under a bound subject the type chooses it, and a `where` does not.
        a.condition = Some("subject : security.Rule && where x.k == api.z".to_owned());
        assert_eq!(semantic_profile(&a), "SecurityPolicy");
        a.condition = Some("modality=May && subject : Rule && where x.k == api.z".to_owned());
        assert_eq!(semantic_profile(&a), "TextIntent");
    }

    /// `must` against a non-`must` twin under the same `forall`: the scope
    /// text follows the modality prefix, so both sides get the profile the
    /// condition names and are compared.
    #[test]
    fn modality_under_a_forall_keeps_the_profile_of_the_must_twin() {
        let pair = |modality: &str, value: i64| {
            let build = |id: &str, condition: String, value: i64| {
                let mut a = assertion(
                    &format!("assertion_{id}"),
                    "b.color",
                    Op::Equals,
                    Value::Integer(value),
                );
                a.profile = Profile::TextIntent;
                a.condition = Some(condition);
                let mut c = claim(
                    &format!("claim_{id}"),
                    &format!("{id}@example.com"),
                    PriorityRank::P1,
                    a,
                );
                c.subject = None;
                c
            };
            let scope = "forall b : design_ui.Button";
            let claims = vec![
                build("a", scope.to_owned(), 1),
                build("b", format!("modality={modality} && {scope}"), value),
            ];
            solve_claims(&claims, SolverRunId::new("solver_run_forall").unwrap())
        };

        let report = pair("MustNot", 1);
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        for constraint in &report.bundle.constraints {
            assert!(
                constraint.formula.starts_with("profile=DesignUi;"),
                "{}",
                constraint.formula
            );
        }

        let report = pair("Should", 2);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::SoftPolicyConflict);

        assert!(pair("MustNot", 2).conflicts.is_empty());
        // ADR-0028: `may b.color == 2` against `must b.color == 1`.
        let report = pair("May", 2);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        assert!(pair("May", 1).conflicts.is_empty());
    }

    /// One `must <var>.<property> == <value>` claim under a `forall` with
    /// the given `where` guard (`None` = no guard line).
    fn guarded_claim(id: &str, variable: &str, guard: Option<&str>, value: &str) -> Claim {
        let mut a = assertion(
            &format!("{id}_assertion"),
            &format!("{variable}.exit_code"),
            AssertionOperator::Equals,
            text(value),
        );
        let forall = format!("forall {variable} : raki.Call");
        a.condition = Some(match guard {
            Some(guard) => format!("{forall} && where {guard}"),
            None => forall,
        });
        claim(id, "cli@example.com", PriorityRank::P0, a)
    }

    fn guarded_pair_status(left: Option<&str>, right: Option<&str>) -> SolverStatus {
        let claims = [
            guarded_claim("left_claim", "c", left, "2"),
            guarded_claim("right_claim", "d", right, "64"),
        ];
        solve_claims(&claims, SolverRunId::new("run_guards").unwrap())
            .result
            .status
    }

    /// `claim_disjoint_guards_do_not_conflict`: an `==` test of the same
    /// guard attribute against different values makes the two blocks
    /// disjoint, whatever the variable is called.
    #[test]
    fn claim_disjoint_guards_do_not_conflict_holds_for_one_attribute_with_two_values() {
        assert_eq!(
            guarded_pair_status(Some("c.mode == v1"), Some("d.mode == v2")),
            SolverStatus::Sat
        );
        // One disjoint attribute is enough next to shared ones.
        assert_eq!(
            guarded_pair_status(
                Some("c.flag == valueless and c.mode == v1"),
                Some("d.mode == v2 and d.flag == valueless")
            ),
            SolverStatus::Sat
        );
        // A `must_not` twin keeps the guard after its modality prefix.
        let mut left = guarded_claim("left_claim", "c", Some("c.mode == v1"), "2");
        let condition = left.assertions[0].condition.take().unwrap();
        left.assertions[0].condition = Some(format!("modality=Should && {condition}"));
        let right = guarded_claim("right_claim", "d", Some("d.mode == v2"), "64");
        let report = solve_claims(&[left, right], SolverRunId::new("run_guards").unwrap());
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());
    }

    /// Guards that can both hold still conflict on a different asserted value.
    #[test]
    fn guards_that_can_both_hold_still_conflict() {
        for (left, right, what) in [
            (Some("c.mode == v1"), Some("d.mode == v1"), "equal values"),
            (
                Some("c.mode == v1"),
                Some("d.kind == v2"),
                "different attributes only",
            ),
            (Some("c.mode == v1"), None, "one side unguarded"),
            (None, Some("d.mode == v2"), "the other side unguarded"),
            (None, None, "no guard"),
            (
                Some("c.mode != v1"),
                Some("d.mode == v1"),
                "a test other than ==",
            ),
            (
                Some("c.mode == v1 or c.kind == x"),
                Some("d.mode == v2"),
                "a guard with or",
            ),
        ] {
            assert_eq!(
                guarded_pair_status(left, right),
                SolverStatus::Unsat,
                "{what}"
            );
        }
    }

    /// A double-quoted guard value is the same value as the bare one.
    #[test]
    fn quoted_and_bare_guard_values_are_one_value() {
        assert_eq!(
            guarded_pair_status(Some("c.mode == \"v1\""), Some("d.mode == v1")),
            SolverStatus::Unsat
        );
        for right in ["d.mode == v2", "d.mode == \"v2\""] {
            assert_eq!(
                guarded_pair_status(Some("c.mode == \"v1\""), Some(right)),
                SolverStatus::Sat,
                "{right}"
            );
        }
    }

    /// Two blocks whose `forall` types differ are not called disjoint by
    /// their guards: the attribute names are then not the same attribute.
    /// The pair is not compared at all since ADR-0026, because the asserted
    /// attribute is not the same either.
    #[test]
    fn guards_of_different_forall_types_are_not_disjoint() {
        let left = guarded_claim("left_claim", "c", Some("c.mode == v1"), "2");
        let mut right = guarded_claim("right_claim", "d", Some("d.mode == v2"), "64");
        let other = "forall d : raki.OtherCall && where d.mode == v2";
        assert!(!guards_are_disjoint(
            left.assertions[0].condition.as_deref(),
            Some(other)
        ));
        right.assertions[0].condition = Some(other.to_owned());
        let report = solve_claims(&[left, right], SolverRunId::new("run_guards").unwrap());
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());
    }

    // ---- Guards of blocks with several `forall` lines ----------------------

    /// The condition text of a block with the given `forall` lines
    /// (`v : T`) and guard.
    fn block(foralls: &[&str], guard: &str) -> String {
        let mut parts: Vec<String> = foralls.iter().map(|f| format!("forall {f}")).collect();
        parts.push(format!("where {guard}"));
        parts.join(" && ")
    }

    /// Whether the two blocks are called disjoint; asserts that the answer
    /// is the same with the blocks in the other order.
    fn blocks_are_disjoint(left: &str, right: &str) -> bool {
        let disjoint = guards_are_disjoint(Some(left), Some(right));
        assert_eq!(
            guards_are_disjoint(Some(right), Some(left)),
            disjoint,
            "{left} / {right}"
        );
        disjoint
    }

    /// The solver status of two claims that assert different values of
    /// `b.size` in the two blocks.
    fn blocks_status(left: &str, right: &str) -> SolverStatus {
        let claim_of = |id: &str, condition: &str, value: &str| {
            let mut a = assertion(
                &format!("{id}_assertion"),
                "b.size",
                AssertionOperator::Equals,
                text(value),
            );
            a.condition = Some(condition.to_owned());
            claim(id, "cli@example.com", PriorityRank::P0, a)
        };
        let claims = [
            claim_of("left_claim", left, "1"),
            claim_of("right_claim", right, "2"),
        ];
        solve_claims(&claims, SolverRunId::new("run_guards").unwrap())
            .result
            .status
    }

    const PANEL_AND_BUTTON: [&str; 2] = ["p : m.Panel", "b : m.Button"];
    const TWO_BUTTONS: [&str; 2] = ["p : m.Button", "b : m.Button"];

    /// `claim_guard_tests_of_different_variables_are_not_disjoint`: a guard
    /// is never disjoint from itself, also when two of its tests read the
    /// same attribute name through two variables.
    #[test]
    fn claim_guard_tests_of_different_variables_are_not_disjoint_holds_for_identical_guards() {
        for foralls in [PANEL_AND_BUTTON, TWO_BUTTONS] {
            for guard in [
                "p.color == red and b.color == green",
                "b.color == green and p.color == red",
                // Even a guard that no entity satisfies.
                "b.color == red and b.color == green",
                "(p.color == red) and b.color == \"green\"",
            ] {
                let text = block(&foralls, guard);
                assert!(!blocks_are_disjoint(&text, &text), "{text}");
                assert_eq!(blocks_status(&text, &text), SolverStatus::Unsat, "{text}");
            }
        }
        // One `forall` line: the same rule, whatever the variable is called.
        let (left, right) = (
            block(&["b : m.Button"], "b.color == red and b.color == green"),
            block(&["x : m.Button"], "x.color == red and x.color == green"),
        );
        assert!(!blocks_are_disjoint(&left, &left));
        assert!(!blocks_are_disjoint(&left, &right));
    }

    /// `claim_guard_tests_of_different_variables_are_not_disjoint`: tests of
    /// different `forall` variables never make two guards disjoint.
    #[test]
    fn claim_guard_tests_of_different_variables_are_not_disjoint_holds_for_two_variables() {
        for (foralls, left, right) in [
            (PANEL_AND_BUTTON, "p.color == red", "b.color == green"),
            // Two variables of one type are still two things.
            (TWO_BUTTONS, "p.color == red", "b.color == green"),
            (
                PANEL_AND_BUTTON,
                "p.color == red and b.color == green",
                "p.color == red and b.color == green and b.size >= 1",
            ),
            (
                TWO_BUTTONS,
                "p.color == red and b.color == green",
                "b.color == green and p.color == red",
            ),
        ] {
            let (left, right) = (block(&foralls, left), block(&foralls, right));
            assert!(!blocks_are_disjoint(&left, &right), "{left} / {right}");
            assert_eq!(
                blocks_status(&left, &right),
                SolverStatus::Unsat,
                "{left} / {right}"
            );
        }
        // The type decides, not the attribute name: `p` here is a panel and
        // `p` there is a button.
        assert!(!blocks_are_disjoint(
            &block(&PANEL_AND_BUTTON, "p.color == red"),
            &block(&TWO_BUTTONS, "p.color == green"),
        ));
        // A block with one line next to one with two: `b` of the left block
        // could be either button of the right block.
        assert!(!blocks_are_disjoint(
            &block(&["b : m.Button"], "b.color == red"),
            &block(&TWO_BUTTONS, "p.color == green"),
        ));
    }

    /// `claim_guard_tests_of_different_variables_are_not_disjoint`: a test of
    /// the same variable against two values still makes two guards disjoint.
    #[test]
    fn claim_guard_tests_of_different_variables_are_not_disjoint_holds_for_one_variable_with_two_values(
    ) {
        for (left_foralls, left, right_foralls, right) in [
            (
                &PANEL_AND_BUTTON[..],
                "b.color == red",
                &PANEL_AND_BUTTON[..],
                "b.color == blue",
            ),
            // The out-of-scope case of the rule stays: one variable, two values.
            (
                &PANEL_AND_BUTTON[..],
                "p.color == red",
                &PANEL_AND_BUTTON[..],
                "p.color == blue",
            ),
            (
                &PANEL_AND_BUTTON[..],
                "p.color == red and b.color == green",
                &PANEL_AND_BUTTON[..],
                "p.color == red and b.color == blue",
            ),
            // Same name and type, though the type is bound twice.
            (
                &TWO_BUTTONS[..],
                "p.color == red",
                &TWO_BUTTONS[..],
                "p.color == blue",
            ),
            // Another name, but each block has one button only.
            (
                &PANEL_AND_BUTTON[..],
                "b.color == red",
                &["q : m.Panel", "btn : m.Button"][..],
                "btn.color == blue",
            ),
            (
                &["b : m.Button"][..],
                "b.color == red",
                &PANEL_AND_BUTTON[..],
                "b.color == blue",
            ),
            // Parentheses and quotes are read as in any guard.
            (
                &PANEL_AND_BUTTON[..],
                "(b.color == \"red\")",
                &PANEL_AND_BUTTON[..],
                "b.color == (blue)",
            ),
        ] {
            let (left, right) = (block(left_foralls, left), block(right_foralls, right));
            assert!(blocks_are_disjoint(&left, &right), "{left} / {right}");
            assert_eq!(
                blocks_status(&left, &right),
                SolverStatus::Sat,
                "{left} / {right}"
            );
        }
    }

    /// In a block with several `forall` lines a test that names no variable
    /// of the block, or a name two lines bind, makes nothing disjoint.
    #[test]
    fn guard_test_of_no_one_forall_variable_is_never_disjoint() {
        for (left_foralls, left, right) in [
            // `x` is no variable of the block.
            (&PANEL_AND_BUTTON[..], "x.color == red", "x.color == blue"),
            // A path without a variable.
            (&PANEL_AND_BUTTON[..], "color == red", "color == blue"),
            // `bb` is not `b`.
            (&PANEL_AND_BUTTON[..], "bb.color == red", "b.color == blue"),
            // Two lines bind `b`.
            (
                &["b : m.Panel", "b : m.Button"][..],
                "b.color == red",
                "b.color == blue",
            ),
            (
                &["b : m.Button", "b : m.Button"][..],
                "b.color == red",
                "b.color == blue",
            ),
        ] {
            let (left, right) = (block(left_foralls, left), block(left_foralls, right));
            assert!(!blocks_are_disjoint(&left, &right), "{left} / {right}");
        }
        // With one `forall` line each, the path after the first `.` is the
        // attribute, as before.
        assert!(blocks_are_disjoint(
            &block(&["b : m.Button"], "x.color == red"),
            &block(&["btn : m.Button"], "y.color == blue"),
        ));
        // `or`, an unpaired parenthesis and an open quote: no reading.
        for guard in [
            "b.color == red or p.color == red",
            "(b.color == red",
            "b.color == \"red",
        ] {
            assert!(!blocks_are_disjoint(
                &block(&PANEL_AND_BUTTON, guard),
                &block(&PANEL_AND_BUTTON, "b.color == blue"),
            ));
        }
    }

    /// The reader keeps every `forall` line and the variable of every test.
    #[test]
    fn guard_equalities_keeps_every_forall_line_and_the_variable_of_a_test() {
        let guard = guard_equalities(Some(&block(
            &PANEL_AND_BUTTON,
            "p.color == red and b.color == green and b.size >= 2 and kind == x",
        )))
        .unwrap();
        assert_eq!(
            guard.bindings,
            vec![
                ("p".to_owned(), "m.Panel".to_owned()),
                ("b".to_owned(), "m.Button".to_owned())
            ]
        );
        let tests: Vec<(&str, &str, &str)> = guard
            .tests
            .iter()
            .map(|test| {
                (
                    test.variable.as_str(),
                    test.attribute.as_str(),
                    test.value.as_str(),
                )
            })
            .collect();
        assert_eq!(
            tests,
            vec![
                ("p", "color", "red"),
                ("b", "color", "green"),
                ("", "kind", "x")
            ]
        );
        assert_eq!(guard.type_of(&guard.tests[0]), Some("m.Panel"));
        assert_eq!(guard.type_of(&guard.tests[2]), None);
        assert!(guard.binds_once("m.Button"));
        assert!(!guard.binds_once("m.Link"));
    }

    // ---- Conflict identity by full attribute id (issue #78, ADR-0026) ------

    /// One claim with one assertion. `scope` is the `forall` line of the
    /// block (`forall v : T`) or `None`; `subject` replaces the default
    /// subject of `claim` (`checkout.primary_cta`), `None` removes it.
    fn identity_claim(
        id: &str,
        scope: Option<&str>,
        subject: Option<&str>,
        property: &str,
        operator: AssertionOperator,
        value: Value,
    ) -> Claim {
        let mut a = assertion(&format!("assertion_{id}"), property, operator, value);
        a.profile = Profile::TextIntent;
        a.condition = scope.map(str::to_owned);
        let mut c = claim(
            &format!("claim_{id}"),
            &format!("{id}@example.com"),
            PriorityRank::P1,
            a,
        );
        c.subject = subject.map(|subject| Subject::new(subject).unwrap());
        c
    }

    fn identity_report(claims: &[Claim]) -> SolverReport {
        solve_claims(claims, SolverRunId::new("run_identity").unwrap())
    }

    /// `claim_different_attributes_do_not_conflict`: two properties under one
    /// subject that share only the last segment are different attributes, in
    /// the equality, numeric-bound and membership passes.
    #[test]
    fn claim_different_attributes_do_not_conflict_holds_for_a_tail_collision() {
        let cta = Some("checkout.primary_cta");
        let pair = |left: (&str, Op, Value), right: (&str, Op, Value), subject: Option<&str>| {
            identity_report(&[
                identity_claim("a", None, subject, left.0, left.1, left.2),
                identity_claim("b", None, subject, right.0, right.1, right.2),
            ])
        };
        for (left, right, subject, what) in [
            (
                ("retention.days", Op::Equals, Value::Integer(30)),
                ("erasure.days", Op::Equals, Value::Integer(7)),
                Some("customer.record"),
                "equality, retention against erasure",
            ),
            (
                ("border.color", Op::Equals, text("blue")),
                ("text.color", Op::Equals, text("white")),
                cta,
                "equality, border against text",
            ),
            (
                ("retention.days", Op::GreaterThan, Value::Integer(30)),
                ("erasure.days", Op::LessThan, Value::Integer(7)),
                cta,
                "numeric bound",
            ),
            (
                ("border.color", Op::Equals, text("blue")),
                ("text.color", Op::NotEquals, text("blue")),
                None,
                "no subject on either side",
            ),
        ] {
            let report = pair(left, right, subject);
            assert_eq!(report.result.status, SolverStatus::Sat, "{what}");
            assert!(report.conflicts.is_empty(), "{what}");
        }

        // Membership: required in one set, forbidden in another.
        let mut forbidden = identity_claim("b", None, cta, "audit.fields", Op::Contains, text("x"));
        forbidden.assertions[0].condition = Some("modality=MustNot".to_owned());
        let report = identity_report(&[
            identity_claim("a", None, cta, "request.fields", Op::Contains, text("x")),
            forbidden,
        ]);
        assert_eq!(report.result.status, SolverStatus::Sat);

        // A scalar on another attribute leaves a `contains` decided.
        let report = identity_report(&[
            identity_claim("a", None, cta, "request.fields", Op::Contains, text("x")),
            identity_claim("b", None, cta, "audit.fields", Op::Equals, text("x")),
        ]);
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.result.diagnostics.is_empty());
    }

    /// The same written property still conflicts, with the kind and the
    /// conflict id prefix of each pass, under one subject or with one side
    /// without a subject.
    #[test]
    fn same_full_property_still_conflicts() {
        let cta = Some("checkout.primary_cta");
        for (right_subject, what) in [(cta, "same subject"), (None, "one side without subject")] {
            let report = identity_report(&[
                identity_claim(
                    "a",
                    None,
                    cta,
                    "retention.days",
                    Op::Equals,
                    Value::Integer(30),
                ),
                identity_claim(
                    "b",
                    None,
                    right_subject,
                    "retention.days",
                    Op::Equals,
                    Value::Integer(7),
                ),
            ]);
            assert_eq!(report.result.status, SolverStatus::Unsat, "{what}");
            assert_eq!(report.conflicts.len(), 1, "{what}");
            assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
            assert!(report.conflicts[0]
                .id
                .to_string()
                .starts_with("conflict_equality_"));
        }

        let report = identity_report(&[
            identity_claim(
                "a",
                None,
                cta,
                "retention.days",
                Op::GreaterThan,
                Value::Integer(30),
            ),
            identity_claim(
                "b",
                None,
                cta,
                "retention.days",
                Op::LessThan,
                Value::Integer(7),
            ),
        ]);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);

        let mut forbidden =
            identity_claim("b", None, cta, "request.fields", Op::Contains, text("x"));
        forbidden.assertions[0].condition = Some("modality=MustNot".to_owned());
        let report = identity_report(&[
            identity_claim("a", None, cta, "request.fields", Op::Contains, text("x")),
            forbidden,
        ]);
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_membership_"));

        // Different subjects never overlapped and still do not.
        let report = identity_report(&[
            identity_claim(
                "a",
                None,
                cta,
                "retention.days",
                Op::Equals,
                Value::Integer(30),
            ),
            identity_claim(
                "b",
                None,
                Some("checkout.secondary_cta"),
                "retention.days",
                Op::Equals,
                Value::Integer(7),
            ),
        ]);
        assert_eq!(report.result.status, SolverStatus::Sat);
    }

    /// Two `forall` blocks of different types are different attributes.
    #[test]
    fn forall_of_two_types_does_not_conflict() {
        let report = identity_report(&[
            identity_claim(
                "a",
                Some("forall a : x.A"),
                None,
                "a.state",
                Op::Equals,
                text("on"),
            ),
            identity_claim(
                "b",
                Some("forall b : x.B"),
                None,
                "b.state",
                Op::Equals,
                text("off"),
            ),
        ]);
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());
    }

    /// Two `forall` blocks of one type conflict, whatever the variables are
    /// called and whatever modality prefix the condition has.
    #[test]
    fn forall_of_one_type_conflicts() {
        for right_scope in ["forall b : x.A", "modality=Should && forall b : x.A"] {
            let report = identity_report(&[
                identity_claim(
                    "a",
                    Some("forall a : x.A"),
                    None,
                    "a.state",
                    Op::Equals,
                    text("on"),
                ),
                identity_claim(
                    "b",
                    Some(right_scope),
                    None,
                    "b.state",
                    Op::Equals,
                    text("off"),
                ),
            ]);
            assert_eq!(report.result.status, SolverStatus::Unsat, "{right_scope}");
            assert_eq!(report.conflicts.len(), 1, "{right_scope}");
        }
    }

    /// The checkout demo pair: `b.color` under `forall b : design_ui.Button`
    /// is `design_ui.Button.color`, and meets `design_ui.color` written under
    /// a subject. Another namespace or another attribute does not.
    #[test]
    fn forall_typed_id_meets_the_id_written_under_a_subject() {
        let policy = || {
            identity_claim(
                "policy",
                Some("forall b : design_ui.Button && where b.role == primary and b.surface == web"),
                None,
                "b.color",
                Op::Equals,
                text("design_ui.Color.brand_green_600"),
            )
        };
        let against = |property: &str| {
            identity_report(&[
                policy(),
                identity_claim(
                    "product",
                    None,
                    Some("checkout.primary_cta"),
                    property,
                    Op::Equals,
                    text("design_ui.Color.red_600"),
                ),
            ])
        };
        let report = against("design_ui.color");
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        // The id spelled with the type is the same attribute too.
        assert_eq!(against("design_ui.Button.color").conflicts.len(), 1);

        for property in [
            "design_ui.border.color",
            "design_ui.Link.color",
            "design_ui.Button.border.color",
        ] {
            assert!(against(property).conflicts.is_empty(), "{property}");
        }
    }

    #[test]
    fn full_attribute_id_replaces_the_forall_variable_by_its_type() {
        let typed = |id: &str, alias: &str| (id.to_owned(), Some(alias.to_owned()));
        assert_eq!(
            full_attribute_id(
                "b.color",
                Some(BlockBinding::Forall {
                    variable: "b",
                    ty: "design_ui.Button"
                })
            ),
            typed("design_ui.Button.color", "design_ui.color")
        );
        assert_eq!(
            full_attribute_id(
                "o.total.amount",
                BlockBinding::of(Some(
                    "modality=MustNot && forall o : Order && where o.kind == x"
                ))
            ),
            typed("Order.total.amount", "total.amount")
        );
        // Not the variable: the property is kept as written.
        for (property, condition) in [
            ("design_ui.color", Some("forall b : design_ui.Button")),
            ("bb.color", Some("forall b : design_ui.Button")),
            ("b", Some("forall b : design_ui.Button")),
            ("b.color", Some("modality=Should")),
            ("b.color", None),
        ] {
            assert_eq!(
                full_attribute_id(property, BlockBinding::of(condition)),
                (property.to_owned(), None),
                "{property} {condition:?}"
            );
        }
    }

    /// The public form of the rule (ADR-0027 uses it for the name check):
    /// `reaches` is sections 2 and 4 together, and it is what
    /// `domains_overlap` asks.
    #[test]
    fn attribute_id_reaches_by_identity_alias_or_requires() {
        let typed = AttributeId::new("b.color", Some("forall b : design_ui.Button"));
        let written = AttributeId::new("design_ui.color", None);
        assert_eq!(typed.as_str(), "design_ui.Button.color");
        assert_eq!(typed.alias(), Some("design_ui.color"));
        assert_eq!(written.alias(), None);
        assert!(typed.reaches(&written) && written.reaches(&typed));
        assert!(typed.reaches(&typed.clone()));
        let other_type = AttributeId::new("l.color", Some("forall l : design_ui.Link"));
        assert!(!typed.reaches(&other_type));
        assert!(!written.reaches(&AttributeId::new("border.color", None)));
        // Section 4: two ids that end in `requires`.
        let left = AttributeId::new("checkout.requires", None);
        let right = AttributeId::new("a.requires", Some("forall a : shop.Basket"));
        assert!(!left.same_attribute(&right));
        assert!(left.both_requires(&right) && left.reaches(&right));
        assert!(!left.reaches(&written));
        assert!(!AttributeId::new("x.requires_more", None).reaches(&left));
    }

    #[test]
    fn forall_type_and_assertion_subject_read_the_block() {
        let typed = identity_claim(
            "a",
            Some("modality=Should && forall b : design_ui.Button && where b.role == primary"),
            None,
            "b.color",
            Op::Equals,
            text("green"),
        );
        assert_eq!(forall_type(&typed.assertions[0]), Some("design_ui.Button"));
        assert_eq!(assertion_subject(&typed, &typed.assertions[0]), None);
        let subject = identity_claim(
            "b",
            None,
            Some("checkout.primary_cta"),
            "design_ui.color",
            Op::Equals,
            text("green"),
        );
        assert_eq!(forall_type(&subject.assertions[0]), None);
        assert_eq!(
            assertion_subject(&subject, &subject.assertions[0]),
            Some("checkout.primary_cta")
        );
    }

    /// The attribute id is derived from the fields a formula already holds,
    /// so a decoded atom has the id of the atom it was written from.
    #[test]
    fn formula_round_trip_keeps_the_full_attribute_id() {
        let claim = identity_claim(
            "a",
            Some("forall b : design_ui.Button"),
            None,
            "b.color",
            Op::Equals,
            text("green"),
        );
        let atom = ConstraintAtom::from_claim_assertion(&claim, &claim.assertions[0]);
        let decoded = ConstraintAtom::from_formula(&atom.label, &atom.to_formula()).unwrap();
        assert_eq!(decoded.attribute.as_str(), "design_ui.Button.color");
        assert_eq!(decoded.attribute.alias(), Some("design_ui.color"));
        assert!(!atom.to_formula().contains("design_ui.Button.color"));
    }

    /// The `requires` exemption (ADR-0026 section 4): two properties that end
    /// in `requires` are compared by that last segment, whatever the rest of
    /// the path and whatever their profiles.
    #[test]
    fn requires_pair_is_compared_by_last_segment_whatever_the_profile() {
        let cta = Some("checkout.primary_cta");
        let mut left = identity_claim("a", None, cta, "ac1.requires", Op::Equals, text("A"));
        left.assertions[0].profile = Profile::ApiContract;
        let right = identity_claim("b", None, cta, "ac2.requires", Op::Equals, text("B"));
        let report = identity_report(&[left, right]);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::DivergentRequirement);

        // Under two `forall` types as well.
        let report = identity_report(&[
            identity_claim(
                "a",
                Some("forall a : x.A"),
                None,
                "a.requires",
                Op::Equals,
                text("A"),
            ),
            identity_claim(
                "b",
                Some("forall b : x.B"),
                None,
                "b.requires",
                Op::Equals,
                text("B"),
            ),
        ]);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::DivergentRequirement);

        // One `requires` side only is not exempt.
        let report = identity_report(&[
            identity_claim("a", None, cta, "ac1.requires", Op::Equals, text("A")),
            identity_claim("b", None, cta, "ac1.needs", Op::Equals, text("B")),
        ]);
        assert!(report.conflicts.is_empty());
    }

    /// The name check of `raki propose` reads the attributes of a guard
    /// through this function: every path read through the `forall` variable,
    /// as a full attribute id.
    #[test]
    fn guard_attributes_are_the_paths_read_through_the_forall_variable() {
        let ids = |condition: Option<&str>| -> Vec<String> {
            let mut a = assertion("a", "c.exit_code", AssertionOperator::Equals, text("2"));
            a.condition = condition.map(str::to_owned);
            guard_attributes(&a)
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect()
        };
        assert_eq!(
            ids(Some(
                "modality=May && forall c : raki.Call && where c.kind == usage and c.code != 2 \
                 or other.path == 1 and c.note == \"see c.hidden and c.more\""
            )),
            ["raki.Call.kind", "raki.Call.code", "raki.Call.note"]
        );
        let alias = {
            let mut a = assertion("a", "c.exit_code", AssertionOperator::Equals, text("2"));
            a.condition = Some("forall c : raki.Call && where c.kind == usage".to_owned());
            guard_attributes(&a)[0].alias().map(str::to_owned)
        };
        assert_eq!(alias.as_deref(), Some("raki.kind"));
        // Without spaces, and joined by `&&`; a second `forall` ends the guard.
        assert_eq!(
            ids(Some(
                "forall c : raki.Call && where c.kind==usage && (c.code>=2||c.size<3) && \
                 c.note==\"a && c.hidden==1\" && forall c.d : raki.Other"
            )),
            [
                "raki.Call.kind",
                "raki.Call.code",
                "raki.Call.size",
                "raki.Call.note"
            ]
        );
        // Both sides of an operator are read.
        assert_eq!(
            ids(Some(
                "forall c : raki.Call && where c.kind == c.knd and c.size<c.max"
            )),
            [
                "raki.Call.kind",
                "raki.Call.knd",
                "raki.Call.size",
                "raki.Call.max"
            ]
        );
        // The variable is matched whole: `cc.kind` is not read through `c`.
        assert!(ids(Some("forall c : raki.Call && where cc.kind == usage")).is_empty());
        assert!(ids(Some("forall c : raki.Call")).is_empty());
        assert!(ids(Some("where c.kind == usage")).is_empty());
        assert!(ids(None).is_empty());
    }

    #[test]
    fn guard_equalities_reads_the_condition_text() {
        assert_eq!(
            guard_equalities(Some(
                "modality=MustNot && forall b : design_ui.Button && where b.role == primary and b.size >= 2"
            )),
            Some(BlockGuard {
                bindings: vec![("b".to_owned(), "design_ui.Button".to_owned())],
                tests: vec![GuardTest {
                    variable: "b".to_owned(),
                    attribute: "role".to_owned(),
                    value: "primary".to_owned(),
                    bare: true,
                }],
            })
        );
        assert_eq!(guard_equalities(Some("forall b : design_ui.Button")), None);
        assert_eq!(guard_equalities(Some("where b.role == primary")), None);
        assert_eq!(guard_equalities(None), None);
    }

    #[test]
    fn modality_of_reads_only_the_condition_prefix() {
        assert_eq!(modality_of(None), Modality::Must);
        assert_eq!(
            modality_of(Some("forall b : design_ui.Button")),
            Modality::Must
        );
        assert_eq!(modality_of(Some("modality=MustNot")), Modality::MustNot);
        assert_eq!(modality_of(Some("modality=Should")), Modality::Should);
        assert_eq!(modality_of(Some("modality=May && x")), Modality::May);
        assert_eq!(modality_of(Some("modality=Mayhem")), Modality::Must);
        assert_eq!(modality_of(Some("x && modality=May")), Modality::Must);
        // The scope text of the block follows the prefix (ReqSpec parser).
        assert_eq!(
            modality_of(Some("modality=MustNot && forall b : design_ui.Button")),
            Modality::MustNot
        );
        // Only the names the parser writes (`{:?}` of `Modality`) are read:
        // the ReqSpec keywords in lowercase are not a second spelling.
        assert_eq!(modality_of(Some("modality=must_not")), Modality::Must);
        assert_eq!(modality_of(Some("modality=should")), Modality::Must);
        assert_eq!(modality_of(Some("modality=may")), Modality::Must);
    }

    // ---- Apex-MEDIUM truth table: numeric_bound_empty_interval (2026-06-29) ------
    //
    // Pins the boolean predicate fixed in `numeric_pair_contradicts`:
    //
    //   (lower > upper)
    //       || (lower == upper && (!lower_inclusive || !upper_inclusive))
    //
    // We exercise it end-to-end via `solve_claims` so the test covers the full
    // integration path (ConstraintAtom construction, domain overlap check, and
    // the `numeric_pair_contradicts` call).  The property is `api.timeout_ms`
    // (numeric, ApiContract profile) so all atoms land on the same domain.
    //
    // Truth table — all five cases from the comment in the source:
    //   Case A: crossing bounds (lower > upper)                  → Unsat
    //   Case B: equal, lower exclusive                           → Unsat  (half-open)
    //   Case C: equal, upper exclusive                           → Unsat  (half-open)
    //   Case D: equal, both exclusive                            → Unsat  (open-open)
    //   Case E: equal, both inclusive (single-point intersection)→ Sat
    //   Case F: non-crossing, any inclusivity                    → Sat
    #[test]
    fn numeric_bound_empty_interval_truth_table() {
        fn mk(id: &str, op: AssertionOperator, v: i64, email: &str) -> Claim {
            claim(
                id,
                email,
                PriorityRank::P1,
                assertion(id, "api.timeout_ms", op, Value::Integer(v)),
            )
        }

        // Alias operators for readability.
        use AssertionOperator::{
            GreaterThan as Gt, GreaterThanOrEqual as Ge, LessThan as Lt, LessThanOrEqual as Le,
        };

        // Case A: lower 10 > upper 5 — crossing → empty → Unsat.
        {
            let claims = vec![
                mk("case_a_lo", Gt, 10, "a@example.com"),
                mk("case_a_hi", Le, 5, "b@example.com"),
            ];
            let r = solve_claims(&claims, SolverRunId::new("run_case_a").unwrap());
            assert_eq!(
                r.result.status,
                SolverStatus::Unsat,
                "Case A (crossing) must be Unsat"
            );
        }

        // Case B: lower exclusive at 5, upper inclusive at 5 — half-open → empty → Unsat.
        // (5, ∞) ∩ (-∞, 5] = empty  (the endpoint 5 is excluded from the left)
        {
            let claims = vec![
                mk("case_b_lo", Gt, 5, "a@example.com"),
                mk("case_b_hi", Le, 5, "b@example.com"),
            ];
            let r = solve_claims(&claims, SolverRunId::new("run_case_b").unwrap());
            assert_eq!(
                r.result.status,
                SolverStatus::Unsat,
                "Case B (half-open lower exclusive) must be Unsat"
            );
        }

        // Case C: lower inclusive at 5, upper exclusive at 5 — half-open → empty → Unsat.
        // [5, ∞) ∩ (-∞, 5) = empty  (the endpoint 5 is excluded from the right)
        {
            let claims = vec![
                mk("case_c_lo", Ge, 5, "a@example.com"),
                mk("case_c_hi", Lt, 5, "b@example.com"),
            ];
            let r = solve_claims(&claims, SolverRunId::new("run_case_c").unwrap());
            assert_eq!(
                r.result.status,
                SolverStatus::Unsat,
                "Case C (half-open upper exclusive) must be Unsat"
            );
        }

        // Case D: both exclusive at same point — open-open → empty → Unsat.
        // (5, ∞) ∩ (-∞, 5) = empty
        {
            let claims = vec![
                mk("case_d_lo", Gt, 5, "a@example.com"),
                mk("case_d_hi", Lt, 5, "b@example.com"),
            ];
            let r = solve_claims(&claims, SolverRunId::new("run_case_d").unwrap());
            assert_eq!(
                r.result.status,
                SolverStatus::Unsat,
                "Case D (both exclusive at same point) must be Unsat"
            );
        }

        // Case E: both inclusive at same point — single-point intersection → non-empty → Sat.
        // [5, ∞) ∩ (-∞, 5] = {5}
        {
            let claims = vec![
                mk("case_e_lo", Ge, 5, "a@example.com"),
                mk("case_e_hi", Le, 5, "b@example.com"),
            ];
            let r = solve_claims(&claims, SolverRunId::new("run_case_e").unwrap());
            assert_eq!(
                r.result.status,
                SolverStatus::Sat,
                "Case E (both inclusive at same point) must be Sat"
            );
        }

        // Case F: non-crossing (lower < upper, both inclusive) → non-empty → Sat.
        // [3, ∞) ∩ (-∞, 7] = [3, 7]
        {
            let claims = vec![
                mk("case_f_lo", Ge, 3, "a@example.com"),
                mk("case_f_hi", Le, 7, "b@example.com"),
            ];
            let r = solve_claims(&claims, SolverRunId::new("run_case_f").unwrap());
            assert_eq!(
                r.result.status,
                SolverStatus::Sat,
                "Case F (non-crossing) must be Sat"
            );
        }
    }

    // ---- Self-reversal step 6, batch 9 (issue #251): current behaviour ----

    /// `claim_solver_library_does_not_filter_by_status`: `solve_claims`
    /// solves every claim it is given. Claims with the statuses the CLI
    /// leaves out (`rejected`, `superseded`, `waived`) are compiled and
    /// still conflict when the library is called with them.
    #[test]
    fn solve_claims_solves_every_claim_it_is_given_whatever_its_status() {
        let statuses = [
            ClaimStatus::Proposed,
            ClaimStatus::Accepted,
            ClaimStatus::Rejected,
            ClaimStatus::Superseded,
            ClaimStatus::Waived,
        ];
        for left in statuses {
            for right in statuses {
                let build = |id: &str, status: ClaimStatus, value: i64| {
                    let mut a = assertion(
                        &format!("assertion_{id}"),
                        "x.y",
                        Op::Equals,
                        Value::Integer(value),
                    );
                    a.profile = Profile::TextIntent;
                    let mut c = claim(
                        &format!("claim_{id}"),
                        &format!("{id}@example.com"),
                        PriorityRank::P1,
                        a,
                    );
                    c.status = status;
                    c
                };
                let claims = vec![build("a", left, 30), build("b", right, 7)];
                let run = || SolverRunId::new("solver_run_status").unwrap();
                let bundle = compile_claims(&claims, run());
                assert_eq!(bundle.constraints.len(), 2, "{left:?} {right:?}");
                let report = solve_claims(&claims, run());
                assert_eq!(report.bundle.constraints.len(), 2, "{left:?} {right:?}");
                assert_eq!(
                    report.result.status,
                    SolverStatus::Unsat,
                    "{left:?} {right:?}"
                );
                assert_eq!(report.conflicts.len(), 1, "{left:?} {right:?}");
                assert_eq!(
                    report.result.unsat_core,
                    vec![
                        "claim_a::assertion_a".to_owned(),
                        "claim_b::assertion_b".to_owned()
                    ],
                    "{left:?} {right:?}"
                );
            }
        }
    }

    /// `claim_must_not_without_negation_is_not_checked`: a `must_not` over
    /// `derives_from`, `matches` or `always` is not negated and takes no part
    /// in conflict search: against the `must` of the same operator and value
    /// (a conflict if it were negated) it finds none, it is listed as an
    /// `unsupported operator` diagnostic, and the status is `Unknown`.
    #[test]
    fn must_not_derives_from_matches_or_always_takes_no_part_and_is_unknown() {
        for operator in [Op::DerivesFrom, Op::Matches, Op::Always] {
            let report = modal_pair(
                (None, operator, text("a")),
                (Some("MustNot"), operator, text("a")),
            );
            assert!(report.conflicts.is_empty(), "{operator:?}");
            assert_eq!(report.result.status, SolverStatus::Unknown, "{operator:?}");
            assert!(report.result.unsat_core.is_empty(), "{operator:?}");
            assert_eq!(
                report.result.diagnostics,
                vec![
                    format!("unsupported operator {operator:?} for claim_a::assertion_a"),
                    format!("unsupported operator {operator:?} for claim_b::assertion_b"),
                ],
                "{operator:?}"
            );

            // Alone, the `must_not` form is unknown as well.
            let mut a = assertion("assertion_a", "x.y", operator, text("a"));
            a.profile = Profile::TextIntent;
            a.condition = Some("modality=MustNot".to_owned());
            let lone = vec![claim("claim_a", "a@example.com", PriorityRank::P1, a)];
            let report = solve_claims(&lone, SolverRunId::new("solver_run_lone").unwrap());
            assert_eq!(report.result.status, SolverStatus::Unknown, "{operator:?}");
            assert!(report.result.diagnostics[0].starts_with("unsupported operator"));
        }
    }

    /// `claim_requires_is_a_property_not_an_operator`: `requires` is a
    /// property, so the `==` row of the negation applies. `must_not
    /// x.requires == "A"` conflicts with `must x.requires == "A"` as a
    /// `hard_contradiction`, not with `must x.requires == "B"`; two `==`
    /// assertions with different values are the `divergent_requirement`.
    #[test]
    fn must_not_requires_of_the_same_value_is_a_hard_contradiction() {
        let build = |id: &str, modality: Option<&str>, value: &str| {
            let mut a = assertion(
                &format!("assertion_{id}"),
                "x.requires",
                Op::Equals,
                text(value),
            );
            a.profile = Profile::TextIntent;
            a.condition = modality.map(|name| format!("modality={name}"));
            claim(
                &format!("claim_{id}"),
                &format!("{id}@example.com"),
                PriorityRank::P1,
                a,
            )
        };
        let run = || SolverRunId::new("solver_run_requires_not").unwrap();

        let report = solve_claims(
            &[build("a", None, "A"), build("b", Some("MustNot"), "A")],
            run(),
        );
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::HardContradiction);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_equality_"));

        let report = solve_claims(
            &[build("a", None, "B"), build("b", Some("MustNot"), "A")],
            run(),
        );
        assert_eq!(report.result.status, SolverStatus::Sat);
        assert!(report.conflicts.is_empty());

        let report = solve_claims(&[build("a", None, "A"), build("b", None, "B")], run());
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ConflictKind::DivergentRequirement);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_divergent_requirement_"));
    }

    // ---- Issue #272: current behaviour of the public API (self-reversal v2
    // step 2). Each test pins what the code does today. ----

    fn two_colour_claims() -> Vec<Claim> {
        vec![
            claim(
                "claim_brand",
                "brand@example.com",
                PriorityRank::P0,
                assertion(
                    "assertion_green",
                    "design_ui.color",
                    AssertionOperator::Equals,
                    Value::String("design_ui.Color.brand_green_600".to_owned()),
                ),
            ),
            claim(
                "claim_product",
                "product@example.com",
                PriorityRank::P1,
                assertion(
                    "assertion_red",
                    "design_ui.color",
                    AssertionOperator::Equals,
                    Value::String("design_ui.Color.red_600".to_owned()),
                ),
            ),
        ]
    }

    #[test]
    fn solver_result_constructors_and_status_current_behaviour() {
        let sat = SolverResult::sat();
        assert_eq!(sat.status, SolverStatus::Sat);
        assert!(sat.unsat_core.is_empty() && sat.diagnostics.is_empty());

        let unsat = SolverResult::unsat(vec!["c::a".to_owned()], vec!["d".to_owned()]);
        assert_eq!(unsat.status, SolverStatus::Unsat);
        assert_eq!(unsat.unsat_core, vec!["c::a".to_owned()]);
        assert_eq!(unsat.diagnostics, vec!["d".to_owned()]);

        let unknown = SolverResult::unknown("no decision");
        assert_eq!(unknown.status, SolverStatus::Unknown);
        assert!(unknown.unsat_core.is_empty());
        assert_eq!(unknown.diagnostics, vec!["no decision".to_owned()]);
        assert_ne!(unknown.status, SolverStatus::Sat);
        assert_ne!(SolverStatus::Unsat, SolverStatus::Sat);
    }

    #[test]
    fn solver_bundle_new_and_push_constraint_current_behaviour() {
        let mut bundle = SolverBundle::new(SolverRunId::new("solver_run_b").unwrap());
        assert_eq!(bundle.id.to_string(), "solver_run_b");
        assert!(bundle.constraints.is_empty());
        for label in ["second", "first", "first"] {
            bundle.push_constraint(LabeledConstraint {
                label: label.to_owned(),
                source_claim: None,
                source_assertion: None,
                formula: String::new(),
            });
        }
        let labels: Vec<_> = bundle
            .constraints
            .iter()
            .map(|c| c.label.as_str())
            .collect();
        assert_eq!(labels, ["second", "first", "first"]);

        let compiled = compile_claims(
            &two_colour_claims(),
            SolverRunId::new("solver_run_c").unwrap(),
        );
        assert_eq!(compiled.constraints.len(), 2);
        let first = &compiled.constraints[0];
        assert_eq!(first.label, "claim_brand::assertion_green");
        assert_eq!(
            first.source_claim.as_ref().unwrap().to_string(),
            "claim_brand"
        );
        assert_eq!(
            first.source_assertion.as_ref().unwrap().to_string(),
            "assertion_green"
        );
        assert!(first.formula.starts_with("profile="));
        assert!(first.formula.contains(";tail=color;"));
    }

    #[test]
    fn finite_domain_backend_and_solve_claims_current_behaviour() {
        let claims = two_colour_claims();
        let run = || SolverRunId::new("solver_run_fd").unwrap();
        assert_eq!(FiniteDomainSolver.name(), "finite-domain");

        let report = solve_claims(&claims, run());
        assert_eq!(report, FiniteDomainSolver.solve_claims(&claims, run()));
        assert_eq!(report.bundle, compile_claims(&claims, run()));
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(
            report.result.unsat_core,
            report.conflicts[0].assertion_labels
        );

        // The backend trait only decodes the formulas of a bundle: it finds
        // no conflict, so a conflicting bundle is Sat through it.
        let backend: &dyn SolverBackend = &FiniteDomainSolver;
        assert_eq!(backend.solve(&report.bundle), SolverResult::sat());
        let mut bad = SolverBundle::new(run());
        bad.push_constraint(LabeledConstraint {
            label: "x::y".to_owned(),
            source_claim: None,
            source_assertion: None,
            formula: "no fields".to_owned(),
        });
        let result = backend.solve(&bad);
        assert_eq!(result.status, SolverStatus::Unknown);
        assert_eq!(
            result.diagnostics,
            vec!["could not decode formula for x::y"]
        );

        let empty = solve_claims(&[], run());
        assert_eq!(empty.result, SolverResult::sat());
        assert!(empty.conflicts.is_empty() && empty.bundle.constraints.is_empty());
    }

    #[test]
    fn attribute_id_of_and_alias_current_behaviour() {
        let mut typed = assertion("a", "b.color", Op::Equals, text("green"));
        typed.condition = Some("forall b : design_ui.Button".to_owned());
        let id = AttributeId::of(&typed);
        assert_eq!(
            id,
            AttributeId::new("b.color", Some("forall b : design_ui.Button"))
        );
        assert_eq!(id.as_str(), "design_ui.Button.color");
        assert_eq!(id.alias(), Some("design_ui.color"));

        let plain = AttributeId::of(&assertion("p", " border.color ", Op::Equals, text("x")));
        assert_eq!(plain.as_str(), "border.color");
        assert_eq!(plain.alias(), None);

        // Two forall-typed ids meet only when equal, even with one alias.
        let link = AttributeId::new("l.color", Some("forall l : design_ui.Link"));
        assert_eq!(link.alias(), Some("design_ui.color"));
        assert!(!id.same_attribute(&link) && !id.reaches(&link));
        assert!(id.same_attribute(&AttributeId::new("design_ui.color", None)));
        assert!(!plain.both_requires(&plain));
    }

    #[test]
    fn subjects_overlap_is_exact_or_one_side_none_current_behaviour() {
        assert!(subjects_overlap(None, None));
        assert!(subjects_overlap(Some("checkout.cta"), None));
        assert!(subjects_overlap(None, Some("checkout.cta")));
        assert!(subjects_overlap(Some("checkout.cta"), Some("checkout.cta")));
        assert!(!subjects_overlap(
            Some("checkout.cta"),
            Some("checkout.cta.label")
        ));
        assert!(!subjects_overlap(Some("checkout.cta"), Some("checkout")));

        let mut own = assertion("own", "design_ui.color", Op::Equals, text("x"));
        own.subject = Some(Subject::new("checkout.secondary_cta").unwrap());
        let c = claim("claim_own", "own@example.com", PriorityRank::P1, own);
        assert_eq!(
            assertion_subject(&c, &c.assertions[0]),
            Some("checkout.secondary_cta")
        );
    }

    // ---- Quoted guard values -----------------------------------------------

    /// `(text, words as written)` of every part of a condition.
    fn parts_as_written(condition: &str) -> Vec<(&str, Vec<&str>)> {
        condition_parts(condition)
            .into_iter()
            .map(|part| {
                let words = part.words.iter().map(|word| word.raw).collect();
                (part.text, words)
            })
            .collect()
    }

    /// The `==` tests of the guard line `where <guard>` under one `forall`.
    fn guard_tests(guard: &str) -> Option<Vec<(String, String)>> {
        guard_equalities(Some(&format!("forall x : m.Item && where {guard}"))).map(|guard| {
            guard
                .attribute_tests()
                .map(|(attribute, value)| (attribute.to_owned(), value.to_owned()))
                .collect()
        })
    }

    fn tests_of(tests: &[(&str, &str)]) -> Option<Vec<(String, String)>> {
        Some(
            tests
                .iter()
                .map(|(attribute, value)| ((*attribute).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    /// The number of conflicts of `must x.y == 1` against `must x.y == 2`
    /// under the two scope texts, with the profile read from the text.
    fn scoped_conflicts(left: &str, right: &str) -> usize {
        identity_report(&[
            identity_claim("a", Some(left), None, "x.y", Op::Equals, Value::Integer(1)),
            identity_claim("b", Some(right), None, "x.y", Op::Equals, Value::Integer(2)),
        ])
        .conflicts
        .len()
    }

    /// [`scoped_conflicts`] of two `where` lines under one `forall`.
    fn where_conflicts(left: &str, right: &str) -> usize {
        scoped_conflicts(
            &format!("forall x : m.Item && where {left}"),
            &format!("forall x : m.Item && where {right}"),
        )
    }

    #[test]
    fn condition_parts_cuts_only_outside_quoted_text() {
        assert_eq!(
            parts_as_written(r#"modality=May && forall x : T && where x.k == "a && b  c" and x"#),
            vec![
                ("modality=May", vec!["modality=May"]),
                ("forall x : T", vec!["forall", "x", ":", "T"]),
                (
                    r#"where x.k == "a && b  c" and x"#,
                    vec!["where", "x.k", "==", r#""a && b  c""#, "and", "x"]
                ),
            ]
        );
        // Without a quote the cut is the plain split at ` && `.
        for plain in [
            "",
            " ",
            "a &&  && b",
            "a && && b",
            " && ",
            "a&&b && \tc\u{a0}d",
        ] {
            let split: Vec<(&str, Vec<&str>)> = plain
                .split(" && ")
                .map(|part| (part.trim(), part.split_whitespace().collect()))
                .collect();
            assert_eq!(parts_as_written(plain), split, "{plain:?}");
        }
    }

    /// `claim_quoted_guard_value_is_one_value`: the value is the text between
    /// the quotes as written, and words inside it are never guard syntax.
    #[test]
    fn claim_quoted_guard_value_is_one_value_holds_for_spaces_and_guard_words() {
        for (guard, tests) in [
            (r#"x.k == "a b""#, [("k", "a b")]),
            (r#"x.k == "a  b""#, [("k", "a  b")]),
            (r#"x.k == "a\""#, [("k", r"a\")]),
            (r#"x.k == "a == b""#, [("k", "a == b")]),
            (r#"x.k == "and""#, [("k", "and")]),
            (r#"x.k == "p or q""#, [("k", "p or q")]),
            (
                r#"x.n == "p and x.k == q and r""#,
                [("n", "p and x.k == q and r")],
            ),
            (
                r#"x.n == "p && where x.k == q""#,
                [("n", "p && where x.k == q")],
            ),
        ] {
            assert_eq!(guard_tests(guard), tests_of(&tests), "{guard}");
        }
        assert_eq!(guard_tests(r#"x.k == "a b" or x.j == 1"#), None);

        for (left, right, conflicts) in [
            (r#"x.k == "a b""#, r#"x.k == "a c""#, 0),
            (r#"x.k == "a b""#, r#"x.k == "a b""#, 1),
            (r#"x.k == "a  b""#, r#"x.k == "a b""#, 0),
            (r#"x.k == "a\""#, r#"x.k == a\"#, 1),
            (r#"x.n == "p and x.k == q and r""#, "x.k == w", 1),
            (r#"x.k == "p or q""#, r#"x.k == "r""#, 0),
            (r#"x.k == "v1""#, "x.k == v1", 1),
            (r#"x.k == "v1""#, "x.k == v2", 0),
        ] {
            assert_eq!(where_conflicts(left, right), conflicts, "{left} / {right}");
            assert_eq!(where_conflicts(right, left), conflicts, "{right} / {left}");
        }
    }

    /// `claim_quote_in_guard_path_or_operator_adds_no_test`: a test whose
    /// path holds a `"` anywhere is no `==` test, so it never makes two
    /// guards disjoint and contradictory bodies under it conflict.
    #[test]
    fn claim_quote_in_guard_path_or_operator_adds_no_test_holds_for_a_quoted_path() {
        for (left, right) in [
            (r#""p1 x.k" == v1"#, r#""p2 x.k" == v2"#),
            (r#""x.k" == v1"#, r#""x.k" == v2"#),
            (r#"x."k" == v1"#, r#"x."k" == v2"#),
            (r#"x.k"z" == v1"#, r#"x.k"z" == v2"#),
            (r#""x".k == v1"#, r#""x".k == v2"#),
            (r#"x".k" == v1"#, r#"x".k" == v2"#),
            (r#"("x.k" == v1)"#, r#"("x.k" == v2)"#),
            (r#""x.k" == v1"#, "x.k == v2"),
        ] {
            assert_eq!(guard_tests(left), tests_of(&[]), "{left}");
            assert!(
                !blocks_are_disjoint(
                    &format!("forall x : m.Item && where {left}"),
                    &format!("forall x : m.Item && where {right}"),
                ),
                "{left} / {right}"
            );
            assert_eq!(where_conflicts(left, right), 1, "{left} / {right}");
            assert_eq!(where_conflicts(right, left), 1, "{right} / {left}");
        }
    }

    /// `claim_quote_in_guard_path_or_operator_adds_no_test`: a quoted `==`
    /// is not the operator, whole (`"=="`) or in part (`="="`).
    #[test]
    fn claim_quote_in_guard_path_or_operator_adds_no_test_holds_for_a_quoted_operator() {
        for operator in [r#""==""#, r#"="=""#, r#""=""=""#, r#"=""="#] {
            let left = format!("x.k {operator} v1");
            let right = format!("x.k {operator} v2");
            assert_eq!(guard_tests(&left), tests_of(&[]), "{left}");
            assert!(
                !blocks_are_disjoint(
                    &format!("forall x : m.Item && where {left}"),
                    &format!("forall x : m.Item && where {right}"),
                ),
                "{left} / {right}"
            );
            assert_eq!(where_conflicts(&left, &right), 1, "{left} / {right}");
            assert_eq!(where_conflicts(&left, "x.k == v2"), 1, "{left}");
            assert_eq!(where_conflicts("x.k == v2", &left), 1, "{left}");
        }
    }

    /// `claim_quote_in_guard_path_or_operator_adds_no_test`: the plain tests
    /// beside a test with a quoted path or operator are read as before.
    #[test]
    fn claim_quote_in_guard_path_or_operator_adds_no_test_holds_beside_a_plain_test() {
        let left = r#""x.k" == a and x.m == b"#;
        assert_eq!(guard_tests(left), tests_of(&[("m", "b")]));
        assert_eq!(
            guard_tests(r#"x.m == b and x.k "==" a and x.n == c"#),
            tests_of(&[("m", "b"), ("n", "c")])
        );
        for (right, conflicts) in [
            (r#""x.k" == c and x.m == d"#, 0),
            (r#""x.k" == c and x.m == b"#, 1),
            (r#"x.k "==" c and x.m == d"#, 0),
            (r#"x.k "==" c and x.m == b"#, 1),
        ] {
            assert_eq!(where_conflicts(left, right), conflicts, "{left} / {right}");
            assert_eq!(where_conflicts(right, left), conflicts, "{right} / {left}");
            assert_eq!(
                blocks_are_disjoint(
                    &format!("forall x : m.Item && where {left}"),
                    &format!("forall x : m.Item && where {right}"),
                ),
                conflicts == 0,
                "{left} / {right}"
            );
        }
    }

    /// `claim_quoted_guard_value_is_one_value`: a `"` in the middle of a
    /// value word is dropped like the quotes around it, so the value is the
    /// word without its `"` characters.
    #[test]
    fn claim_quoted_guard_value_is_one_value_holds_for_a_quote_inside_a_word() {
        for (guard, value) in [
            (r#"x.k == v"1""#, "v1"),
            (r#"x.k == "v"1"#, "v1"),
            (r#"x.k == v""1"#, "v1"),
            (r#"x.k == "a b"c"#, "a bc"),
            (r#"x.k == a" and x.j == "b"#, "a and x.j == b"),
        ] {
            assert_eq!(guard_tests(guard), tests_of(&[("k", value)]), "{guard}");
        }
        for (left, right, conflicts) in [
            (r#"x.k == v"1""#, "x.k == v1", 1),
            (r#"x.k == v"1""#, "x.k == v2", 0),
            (r#"x.k == v"1""#, r#"x.k == "v1""#, 1),
            (r#"x.k == "a b"c"#, r#"x.k == "a bc""#, 1),
            (r#"x.k == "a b"c"#, r#"x.k == "a b""#, 0),
        ] {
            assert_eq!(where_conflicts(left, right), conflicts, "{left} / {right}");
            assert_eq!(where_conflicts(right, left), conflicts, "{right} / {left}");
            assert_eq!(
                blocks_are_disjoint(
                    &format!("forall x : m.Item && where {left}"),
                    &format!("forall x : m.Item && where {right}"),
                ),
                conflicts == 0,
                "{left} / {right}"
            );
        }
    }

    // ---- Parentheses in a guard --------------------------------------------

    /// `claim_parenthesised_guard_is_the_same_guard`: parentheses around a
    /// test, a value or a group of tests give the tests of the guard without
    /// them.
    #[test]
    fn claim_parenthesised_guard_is_the_same_guard_holds_for_tests_values_and_groups() {
        for (guard, plain) in [
            ("(x.a == v)", "x.a == v"),
            ("( x.a == v )", "x.a == v"),
            ("((x.a == v))", "x.a == v"),
            ("( ( x.a == v ) )", "x.a == v"),
            ("x.a == (v)", "x.a == v"),
            ("x.a == ( v )", "x.a == v"),
            ("x.a == ((v))", "x.a == v"),
            ("(x.a == (v))", "x.a == v"),
            ("(x.a == v) and (x.b == w)", "x.a == v and x.b == w"),
            ("(x.a == v and x.b == w)", "x.a == v and x.b == w"),
            ("((x.a == v) and x.b == (w))", "x.a == v and x.b == w"),
            ("(x.a == v) and x.b == w", "x.a == v and x.b == w"),
            (
                "x.a == v and ( x.b == w and (x.c == u) )",
                "x.a == v and x.b == w and x.c == u",
            ),
            (r#"(x.a == "v w")"#, r#"x.a == "v w""#),
            (r#"x.a == ("v w")"#, r#"x.a == "v w""#),
            (r#"(x.a == "(v)")"#, r#"x.a == "(v)""#),
            // A test with another operator is left out, as without parentheses.
            ("(x.n >= 3) and (x.a == v)", "x.n >= 3 and x.a == v"),
            ("x.n >= (3) and x.a == v", "x.n >= 3 and x.a == v"),
            ("(x.flag) and (x.a == v)", "x.flag and x.a == v"),
        ] {
            let tests = guard_tests(plain);
            assert!(tests.is_some(), "{plain}");
            assert_eq!(guard_tests(guard), tests, "{guard}");
        }
        assert_eq!(guard_tests("(x.a == v)"), tests_of(&[("a", "v")]));
        assert_eq!(
            guard_tests("(x.a == v) and (x.b == w)"),
            tests_of(&[("a", "v"), ("b", "w")])
        );
        assert_eq!(
            guard_tests("(x.n >= 3) and x.a == (v)"),
            tests_of(&[("a", "v")])
        );

        for (left, right, conflicts) in [
            ("x.k == red", "(x.k == red)", 1),
            ("x.k == red", "( x.k == red )", 1),
            ("x.k == red", "x.k == (red)", 1),
            ("(x.k == red)", "((x.k == red))", 1),
            ("(x.k == red)", "x.k == blue", 0),
            ("( x.k == red )", "x.k == blue", 0),
            ("x.k == (red)", "(x.k == blue)", 0),
            ("(x.k == red) and (x.m == a)", "x.k == red and x.m == b", 0),
            ("(x.k == red) and (x.m == a)", "x.m == a", 1),
        ] {
            assert_eq!(where_conflicts(left, right), conflicts, "{left} / {right}");
            assert_eq!(where_conflicts(right, left), conflicts, "{right} / {left}");
        }
    }

    /// A parenthesis inside a double-quoted value is part of the value.
    #[test]
    fn parenthesis_inside_a_quoted_guard_value_is_part_of_the_value() {
        for (guard, value) in [
            (r#"x.k == "(red)""#, "(red)"),
            (r#"x.k == "(red""#, "(red"),
            (r#"x.k == "red)""#, "red)"),
            (r#"x.k == "a (b) c""#, "a (b) c"),
            (r#"(x.k == "red)")"#, "red)"),
            (r#"x.k == (")")"#, ")"),
        ] {
            assert_eq!(guard_tests(guard), tests_of(&[("k", value)]), "{guard}");
        }
        for (left, right, conflicts) in [
            (r#"x.k == "(red)""#, "x.k == red", 0),
            (r#"x.k == "(red)""#, "(x.k == red)", 0),
            (r#"x.k == "(red)""#, r#"x.k == "(red)""#, 1),
            (r#"x.k == "(red)""#, r#"(x.k == "(red)")"#, 1),
        ] {
            assert_eq!(where_conflicts(left, right), conflicts, "{left} / {right}");
            assert_eq!(where_conflicts(right, left), conflicts, "{right} / {left}");
        }
    }

    /// A parenthesis that is not one of a pair around a test, a value or a
    /// group of tests: the guard has no reading, so it is never disjoint.
    #[test]
    fn guard_with_an_unpaired_parenthesis_is_never_disjoint() {
        for left in [
            "(x.k == red",
            "x.k == red)",
            "( x.k == red",
            "x.k == red )",
            "x.k == re(d",
            "x.k == re)d",
            "x.k == (red",
            "x.k == red(",
            "x.k == r(e)d",
            ")x.k == red(",
            "(x.k == red) or(x.m == a)",
            "(x.k == red)or (x.m == a)",
            "(x.k == red)and(x.m == a)",
            "((x.k == red)",
            "(x.k == red))",
            "(x.k == red) and (x.m == a",
            "(x.k == red and) x.m == a",
            "(x.k) == red",
            "(x.k ==) red",
            "x.k (==) red",
            "x.k (== red)",
            "(x.k == red) (x.m == a)",
            "x.k == (red blue)",
            "x.k in (red, blue)",
            "() and x.k == red",
            "(x.k == red and)",
            "(and x.k == red)",
            "x.k == red and ()",
            r#"(x.k == "red""#,
            r#"x.k == "red")"#,
            r#"x.k == "re"(d"#,
        ] {
            assert_eq!(guard_tests(left), None, "{left}");
            for right in ["x.k == blue", "(x.k == blue)", "x.m == b", left] {
                assert_eq!(where_conflicts(left, right), 1, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 1, "{right} / {left}");
            }
        }
    }

    /// Parentheses nested deeper than the limit, and a parenthesis after a
    /// bare ` && ` on the `where` line, have no reading either.
    #[test]
    fn guard_with_deep_or_late_parentheses_is_never_disjoint() {
        let nested = |depth: usize| format!("{}x.k == red{}", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(
            guard_tests(&nested(GUARD_DEPTH_LIMIT)),
            tests_of(&[("k", "red")])
        );
        assert_eq!(
            where_conflicts(&nested(GUARD_DEPTH_LIMIT), "x.k == blue"),
            0
        );
        for left in [
            nested(GUARD_DEPTH_LIMIT + 1),
            nested(50_000),
            "x.k == red && x.m == a)".to_owned(),
            "x.k == red && (x.m == a)".to_owned(),
            "x.k == red && x.m == a && x.j == (b".to_owned(),
            "x.k == red && forall (z : m.Item".to_owned(),
            "x.k == red && forall z : m.Item)".to_owned(),
        ] {
            assert_eq!(guard_tests(&left), None);
            for right in ["x.k == blue", "(x.k == blue)"] {
                assert_eq!(where_conflicts(&left, right), 1);
                assert_eq!(where_conflicts(right, &left), 1);
            }
        }
        // A parenthesis inside a quoted text after the joint is value text.
        assert_eq!(
            guard_tests(r#"x.k == red && x.m == "a)""#),
            tests_of(&[("k", "red")])
        );
    }

    /// `or` inside parentheses is `or`: the guard is never disjoint.
    #[test]
    fn guard_with_or_inside_parentheses_is_never_disjoint() {
        for left in [
            "(x.k == red or x.m == a)",
            "(x.k == red) or (x.m == a)",
            "( x.k == red or x.m == a )",
            "x.k == red and (x.m == a or x.m == b)",
            "x.k == red (or) x.m == a",
        ] {
            assert_eq!(guard_tests(left), None, "{left}");
            for right in ["x.k == blue", "(x.k == blue)", "x.m == b"] {
                assert_eq!(where_conflicts(left, right), 1, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 1, "{right} / {left}");
            }
        }
        // A quoted `or` in parentheses is a value.
        assert_eq!(guard_tests(r#"(x.k == "or")"#), tests_of(&[("k", "or")]));
    }

    /// A guard without a parenthesis is read as before the parentheses rule.
    #[test]
    fn guard_without_parentheses_is_read_as_before() {
        for (guard, tests) in [
            ("x.a == v", vec![("a", "v")]),
            ("x.a == v and x.b == w", vec![("a", "v"), ("b", "w")]),
            ("x.a == v and", vec![("a", "v")]),
            ("x.a == v and and x.b == w", vec![("a", "v"), ("b", "w")]),
            ("x.a != v and x.b == w", vec![("b", "w")]),
            ("x.a == v w and x.b == w", vec![("b", "w")]),
            ("x.flag", vec![]),
            ("a == v", vec![("a", "v")]),
            ("x.a.b == v", vec![("a.b", "v")]),
        ] {
            assert_eq!(guard_tests(guard), tests_of(&tests), "{guard}");
        }
        assert_eq!(guard_tests("x.a == v or x.b == w"), None);
    }

    /// A bare ` && ` on a `where` line ends the guard part: the tail adds no
    /// test unless it starts with `where `. The profile is read from the whole
    /// condition as written, so quoted and bare agree in every position.
    #[test]
    fn quoted_tail_after_a_bare_joint_on_a_where_line() {
        for (left, conflicts) in [
            (r#"x.k == a && x.n == "hello""#, 1),
            ("x.k == a && x.n == hello", 1),
            (r#"x.k == a && x.n == "api.z""#, 0),
            ("x.k == a && x.n == api.z", 0),
            (r#"x.n == "api.z""#, 0),
            ("x.n == api.z", 0),
        ] {
            assert_eq!(where_conflicts(left, "x.j == w"), conflicts, "{left}");
        }
        assert_eq!(
            guard_tests("x.k == a && where x.j == 1"),
            tests_of(&[("k", "a"), ("j", "1")])
        );

        for (value, conflicts) in [("api.1", 0), ("1", 1)] {
            let left = format!(r#"x.k == a && x.n == "p && where x.j == {value} && q""#);
            assert_eq!(guard_tests(&left), tests_of(&[("k", "a")]), "{left}");
            let condition = format!("forall x : m.Item && where {left}");
            let texts: Vec<&str> = condition_parts(&condition)
                .iter()
                .map(|part| part.text)
                .collect();
            assert_eq!(
                texts,
                [
                    "forall x : m.Item",
                    "where x.k == a",
                    &format!(r#"x.n == "p && where x.j == {value} && q""#),
                ]
            );
            assert_eq!(where_conflicts(&left, "x.j == 2"), conflicts, "{left}");
        }
    }

    /// A bare `or` after a bare ` && ` on the `where` line: the guard has no
    /// reading, so a pair it would hide is compared.
    #[test]
    fn bare_or_after_a_bare_joint_on_a_where_line_is_never_disjoint() {
        for left in [
            "x.k == a && x.n == b or x.k == c",
            "x.k == a && or",
            "x.k == a && where x.n == b && x.j == 1 or x.k == c",
            "x.k == a && forall z : m.Item or",
        ] {
            assert_eq!(guard_tests(left), None, "{left}");
            for right in ["x.k == c", "(x.k == c)", "x.k == b"] {
                assert_eq!(where_conflicts(left, right), 1, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 1, "{right} / {left}");
            }
        }
        // Without the `or` the same tail hides nothing: the guards are disjoint.
        assert_eq!(where_conflicts("x.k == a && x.n == b", "x.k == c"), 0);
        assert_eq!(where_conflicts("x.k == c", "x.k == a && x.n == b"), 0);
    }

    /// A quoted `or` after a bare ` && ` is a value, as in the `where` part.
    #[test]
    fn quoted_or_after_a_bare_joint_on_a_where_line_is_a_value() {
        for left in [
            r#"x.k == a && x.n == "or""#,
            r#"x.k == a && x.n == "p or q""#,
            r#"x.k == a && "or""#,
            r#"x.k == a && x.n == "p" "or" "q""#,
            "x.k == a && x.n == order",
        ] {
            assert_eq!(guard_tests(left), tests_of(&[("k", "a")]), "{left}");
            for right in ["x.k == b", "(x.k == b)"] {
                assert_eq!(where_conflicts(left, right), 0, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 0, "{right} / {left}");
            }
        }
    }

    /// A parenthesis after a closing quote behind a bare ` && ` is outside
    /// quoted text: the whole tail is scanned, not only the text before its
    /// first quote.
    #[test]
    fn parenthesis_after_a_closing_quote_behind_a_bare_joint_is_never_disjoint() {
        for left in [
            r#"x.k == a && x.n == "q")"#,
            r#"x.k == a && x.n == "q"("#,
            r#"x.k == a && x.n == "p"("q""#,
            r#"x.k == a && x.n == "(p)")"(q)""#,
        ] {
            assert_eq!(guard_tests(left), None, "{left}");
            for right in ["x.k == b", "(x.k == b)", left] {
                assert_eq!(where_conflicts(left, right), 1, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 1, "{right} / {left}");
            }
        }
        for left in [
            r#"x.k == a && x.n == "(q)""#,
            r#"x.k == a && x.n == "p""(q)""#,
            r#"x.k == a && x.n == "(" ")""#,
        ] {
            assert_eq!(guard_tests(left), tests_of(&[("k", "a")]), "{left}");
            assert_eq!(where_conflicts(left, "x.k == b"), 0, "{left}");
            assert_eq!(where_conflicts("x.k == b", left), 0, "{left}");
        }
    }

    /// The shared word tests read only the text outside the quotes.
    #[test]
    fn guard_word_tests_read_only_the_text_outside_quotes() {
        assert_eq!(
            unquoted_text(r#"a"b"c"d"e"#).collect::<Vec<_>>(),
            ["a", "c", "e"]
        );
        assert!(has_bare_parenthesis(r#""q")"#));
        assert!(!has_bare_parenthesis(r#""(q)""#));
        assert!(is_bare_or("or"));
        assert!(!is_bare_or(r#""or""#));
        for word in ["or", "OR", "Or", "oR"] {
            assert!(is_bare_or(word), "{word}");
            assert!(is_bare_disjunction(word), "{word}");
        }
        for word in ["order", "ORDER", "x.or", "x.OR", "o", r#""OR""#, r#"O"R""#] {
            assert!(!is_bare_or(word), "{word}");
            assert!(!is_bare_disjunction(word), "{word}");
        }
        for word in ["||", "p||x.k", "|||", r#""a"||"b""#, r#""a"||"#] {
            assert!(has_bare_double_pipe(word), "{word}");
            assert!(is_bare_disjunction(word), "{word}");
        }
        for word in [
            r#""||""#,
            r#""a || b""#,
            r#"x"||"y"#,
            "|",
            "a|b",
            r#"|"|"|"#,
        ] {
            assert!(!has_bare_double_pipe(word), "{word}");
            assert!(!is_bare_disjunction(word), "{word}");
        }
    }

    /// `||`, and `or` in any letter case, in the `where` part: the guard has
    /// no reading, so a pair it would hide is compared.
    #[test]
    fn double_pipe_or_any_case_or_in_the_where_part_is_never_disjoint() {
        for left in [
            "x.k == a and x.n == p || x.k == b",
            "x.k == a and x.n == p OR x.k == b",
            "x.k == a and x.n == p Or x.k == b",
            "x.k == a and x.n == p oR x.k == b",
            "x.k == a and x.n == p||x.k == b",
            "x.k == a || x.k == b",
            "x.k == a OR x.k == b",
            "x.k == a and ||",
            "(x.k == a) || (x.k == b)",
            "(x.k == a OR x.k == b)",
            "x.k == a (||) x.k == b",
            r#"x.k == a and x.n == "p"||x.k == b"#,
        ] {
            assert_eq!(guard_tests(left), None, "{left}");
            for right in ["x.k == b", "(x.k == b)", "x.k == c"] {
                assert_eq!(where_conflicts(left, right), 1, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 1, "{right} / {left}");
            }
        }
        // Without the joining word the same guard is disjoint from the other.
        assert_eq!(where_conflicts("x.k == a and x.n == p", "x.k == b"), 0);
        assert_eq!(where_conflicts("x.k == b", "x.k == a and x.n == p"), 0);
    }

    /// The same after a bare ` && ` on the `where` line.
    #[test]
    fn double_pipe_or_any_case_or_after_a_bare_joint_is_never_disjoint() {
        for left in [
            "x.k == a && x.n == p || x.k == b",
            "x.k == a && x.n == p OR x.k == b",
            "x.k == a && x.n == p Or x.k == b",
            "x.k == a && x.n == p oR x.k == b",
            "x.k == a && x.n == p||x.k == b",
            "x.k == a && ||",
            "x.k == a && OR",
            "x.k == a && where x.n == p && x.j == 1 || x.k == b",
            "x.k == a && forall z : m.Item ||",
            "x.k == a && forall z : m.Item OR",
            r#"x.k == a && x.n == "p"||x.k == b"#,
        ] {
            assert_eq!(guard_tests(left), None, "{left}");
            for right in ["x.k == b", "(x.k == b)", "x.k == c"] {
                assert_eq!(where_conflicts(left, right), 1, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 1, "{right} / {left}");
            }
        }
        assert_eq!(where_conflicts("x.k == a && x.n == p", "x.k == b"), 0);
        assert_eq!(where_conflicts("x.k == b", "x.k == a && x.n == p"), 0);
    }

    /// A quoted `||` or `OR` is a value, in the `where` part and after a bare
    /// ` && `, and a longer bare word that only holds the letters is no `or`.
    #[test]
    fn quoted_double_pipe_and_quoted_or_are_values() {
        for (left, tests) in [
            (r#"x.k == a and x.n == "||""#, vec![("k", "a"), ("n", "||")]),
            (r#"x.k == a and x.n == "OR""#, vec![("k", "a"), ("n", "OR")]),
            (
                r#"x.k == a and x.n == "a || b""#,
                vec![("k", "a"), ("n", "a || b")],
            ),
            (
                r#"x.k == a and x.n == "p OR q""#,
                vec![("k", "a"), ("n", "p OR q")],
            ),
            (
                "x.k == a and x.n == order",
                vec![("k", "a"), ("n", "order")],
            ),
            (
                "x.k == a and x.n == ORDER",
                vec![("k", "a"), ("n", "ORDER")],
            ),
            ("x.k == a and x.or == p", vec![("k", "a"), ("or", "p")]),
            ("x.k == a and x.OR == p", vec![("k", "a"), ("OR", "p")]),
            (r#"x.k == a && x.n == "||""#, vec![("k", "a")]),
            (r#"x.k == a && x.n == "OR""#, vec![("k", "a")]),
            (r#"x.k == a && x.n == "a || b""#, vec![("k", "a")]),
            (r#"x.k == a && x.n == "p OR q""#, vec![("k", "a")]),
            (r#"x.k == a && "||""#, vec![("k", "a")]),
            ("x.k == a && x.n == order", vec![("k", "a")]),
            ("x.k == a && x.n == ORDER", vec![("k", "a")]),
            ("x.k == a && x.or == p", vec![("k", "a")]),
        ] {
            assert_eq!(guard_tests(left), tests_of(&tests), "{left}");
            for right in ["x.k == b", "(x.k == b)"] {
                assert_eq!(where_conflicts(left, right), 0, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 0, "{right} / {left}");
            }
        }
        // The quoted value is compared by its text.
        assert_eq!(where_conflicts(r#"x.n == "||""#, r#"x.n == "OR""#), 0);
        assert_eq!(where_conflicts(r#"x.n == "||""#, r#"x.n == "||""#), 1);
    }

    /// A part before the `where` part is not scanned for `or`, `||` or
    /// parentheses: a `forall` line with such a word is a binding, and the
    /// guard under it is read.
    #[test]
    fn forall_part_before_the_guard_is_not_scanned() {
        for (forall, variable) in [
            ("forall or : m.Item", "or"),
            ("forall OR : m.Item", "OR"),
            ("forall x : m.Item(1)", "x"),
            ("forall x : (m.Item", "x"),
            ("forall x : m.Item or", "x"),
            ("forall x : m.Item || m.Other", "x"),
            ("modality=May && forall x : m.Item)", "x"),
            ("forall x : m.Item && forall or : m.Other(", "x"),
        ] {
            let block = |value: &str| format!("{forall} && where {variable}.k == {value}");
            let (left, right) = (block("a"), block("b"));
            let guard = guard_equalities(Some(&left)).unwrap_or_else(|| panic!("{left}"));
            assert_eq!(
                guard.tests,
                vec![GuardTest {
                    variable: variable.to_owned(),
                    attribute: "k".to_owned(),
                    value: "a".to_owned(),
                    bare: true,
                }],
                "{left}"
            );
            assert!(guards_are_disjoint(Some(&left), Some(&right)), "{left}");
            assert_eq!(scoped_conflicts(&left, &right), 0, "{left}");
            assert_eq!(scoped_conflicts(&right, &left), 0, "{left}");
        }
    }

    /// A `forall` part after the `where` part is a binding of the block and
    /// keeps the guard readable.
    #[test]
    fn forall_part_after_the_guard_keeps_the_guard_readable() {
        let block = |value: &str| {
            format!("forall x : m.Item && where x.k == {value} && forall y : m.Other")
        };
        let (left, right) = (block("a"), block("b"));
        let guard = guard_equalities(Some(&left)).unwrap();
        assert_eq!(
            guard.bindings,
            vec![
                ("x".to_owned(), "m.Item".to_owned()),
                ("y".to_owned(), "m.Other".to_owned())
            ]
        );
        assert_eq!(
            guard.tests,
            vec![GuardTest {
                variable: "x".to_owned(),
                attribute: "k".to_owned(),
                value: "a".to_owned(),
                bare: true,
            }]
        );
        assert_eq!(guard.type_of(&guard.tests[0]), Some("m.Item"));
        assert!(guards_are_disjoint(Some(&left), Some(&right)));
        assert_eq!(scoped_conflicts(&left, &right), 0);
        assert_eq!(scoped_conflicts(&right, &left), 0);
        // The same value on both sides is compared as before.
        assert_eq!(scoped_conflicts(&left, &block("a")), 1);
    }

    #[test]
    fn joint_inside_a_quoted_forall_type_does_not_cut_the_part() {
        let block = |value: &str| format!(r#"forall y : "m.T && where x.k == {value}""#);
        let (left, right) = (block("a"), block("b"));
        assert_eq!(
            forall_binding(Some(&left)),
            Some(("y", r#""m.T && where x.k == a""#))
        );
        assert_eq!(condition_parts(&left).len(), 1);
        assert_eq!(guard_equalities(Some(&left)), None);
        assert_eq!(scoped_conflicts(&left, &right), 1);
    }

    /// The ReqSpec parser refuses such a line; a condition from elsewhere is
    /// read to its end and never called disjoint.
    #[test]
    fn unterminated_quote_in_a_condition_is_never_disjoint() {
        for left in [
            r#"x.k == "a"#,
            r#"x.k == a and x.n == "b && where x.j == 1"#,
            r#"x.k == a && x.n == ""#,
        ] {
            let condition = format!("forall x : m.Item && where {left}");
            let parts = condition_parts(&condition);
            let last = parts.last().unwrap();
            assert!(last.unterminated, "{left}");
            assert!(condition.ends_with(last.text), "{left}");
            assert_eq!(guard_tests(left), None, "{left}");
            for right in ["x.k == z", "x.j == 2", left] {
                assert_eq!(where_conflicts(left, right), 1, "{left} / {right}");
                assert_eq!(where_conflicts(right, left), 1, "{right} / {left}");
            }
        }
        let parts = condition_parts(r#"where x.k == "a && where x.j == 1"#);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].words[3].value, "a && where x.j == 1");
    }

    #[test]
    fn quoted_or_alone_is_a_value_and_not_the_guard_word() {
        assert_eq!(guard_tests(r#"x.k == "or""#), tests_of(&[("k", "or")]));
        assert_eq!(where_conflicts(r#"x.k == "or""#, "x.k == r"), 0);
    }

    // ---- A subject bound to a term (ADR-0037) -------------------------------

    /// `claim_bound_subject_is_checked_and_compared_as_its_term`: the id and
    /// the alias of a property under `subject <name> : T` are those of
    /// `v.<property>` under `forall v : T`.
    #[test]
    fn bound_subject_attribute_id_is_the_forall_typed_id_of_its_type() {
        for (ty, property, id, alias) in [
            ("Button", "color", "Button.color", "color"),
            (
                "design_ui.Button",
                "color",
                "design_ui.Button.color",
                "design_ui.color",
            ),
            (
                "shop.Order",
                "total.amount",
                "shop.Order.total.amount",
                "shop.total.amount",
            ),
            ("m.Step", "requires", "m.Step.requires", "m.requires"),
        ] {
            let bound = AttributeId::new(property, Some(&format!("subject : {ty}")));
            let forall =
                AttributeId::new(&format!("v.{property}"), Some(&format!("forall v : {ty}")));
            assert_eq!(bound, forall, "{ty} {property}");
            assert_eq!(bound.as_str(), id);
            assert_eq!(bound.alias(), Some(alias));
            assert!(bound.same_attribute(&forall));
            // With a modality prefix and a `where` part the id is the same.
            for condition in [
                format!("modality=May && subject : {ty}"),
                format!("subject : {ty} && where x.k == a"),
            ] {
                assert_eq!(
                    AttributeId::new(property, Some(&condition)),
                    bound,
                    "{condition}"
                );
            }
            // The alias meets the id written without a type.
            assert!(bound.same_attribute(&AttributeId::new(alias, None)));
        }
        // Two types that differ as written are two attributes.
        let plain = AttributeId::new("color", Some("subject : Button"));
        let qualified = AttributeId::new("b.color", Some("forall b : shop.Button"));
        assert!(!plain.same_attribute(&qualified));
        assert!(!plain.same_attribute(&AttributeId::new("color", Some("subject : Link"))));
    }

    /// The type of a bound subject is read only from the part the parser
    /// writes first; a `where` line cannot stand in for it.
    #[test]
    fn subject_binding_reads_only_the_first_part_of_the_block_text() {
        assert_eq!(subject_binding(Some("subject : Button")), Some("Button"));
        assert_eq!(
            subject_binding(Some(
                "modality=MustNot && subject : m.Button && where x.k == a"
            )),
            Some("m.Button")
        );
        for condition in [
            None,
            Some("modality=May"),
            Some("forall b : Button"),
            Some("where x.k == a && subject : Button"),
            Some("modality=May && where x.k == a && subject : Button"),
            Some("subject :"),
            Some(r#"where x.k == "subject : Button""#),
        ] {
            assert_eq!(subject_binding(condition), None, "{condition:?}");
        }
        let mut a = assertion("a", "color", Op::Equals, text("red"));
        assert_eq!(bound_subject_type(&a), None);
        assert_eq!(block_type(&a), None);
        a.condition = Some("subject : m.Button".to_owned());
        assert_eq!(bound_subject_type(&a), Some("m.Button"));
        assert_eq!(block_type(&a), Some("m.Button"));
        assert_eq!(forall_type(&a), None);
        a.condition = Some("forall b : m.Link".to_owned());
        assert_eq!(bound_subject_type(&a), None);
        assert_eq!(block_type(&a), Some("m.Link"));
    }

    /// A ` && forall v : T` inside the `where` line of a bound subject binds
    /// nothing and makes no guard that could be disjoint from another.
    #[test]
    fn a_forall_inside_the_guard_of_a_bound_subject_is_not_read() {
        let condition =
            |k: &str| format!("subject : Button && where x.k == {k} && forall x : Link");
        let (a, b) = (condition("a"), condition("b"));
        assert_eq!(
            AttributeId::new("color", Some(&a)),
            AttributeId::new("color", Some("subject : Button"))
        );
        assert!(!guards_are_disjoint(Some(&a), Some(&b)));
        let mut bound = assertion("a", "color", Op::Equals, text("red"));
        bound.condition = Some(a);
        assert_eq!(forall_type(&bound), None);
        assert_eq!(block_type(&bound), Some("Button"));
        assert!(guard_attributes(&bound).is_empty());
    }

    /// A `pre` and an `always` line is no attribute of the type, in the
    /// assertion and in its formula; a property with that name is one.
    #[test]
    fn pre_and_always_under_a_bound_subject_are_no_attributes() {
        for (word, operator, id) in [
            ("pre", Op::Matches, "pre"),
            ("always", Op::Always, "always"),
            ("pre", Op::Equals, "Button.pre"),
        ] {
            let claim = subject_claim("a", "a.x", Some("Button"), word, operator, text("x"));
            let read = AttributeId::of(&claim.assertions[0]);
            assert_eq!(read.as_str(), id);
            assert_eq!(read.alias().is_some(), operator == Op::Equals);
            let atom = ConstraintAtom::from_claim_assertion(&claim, &claim.assertions[0]);
            let decoded = ConstraintAtom::from_formula("a", &atom.to_formula()).unwrap();
            assert_eq!((atom.attribute, decoded.attribute), (read.clone(), read));
        }
    }

    #[test]
    fn bound_subjects_overlap_by_name_or_by_one_type() {
        let bound = |name: &'static str, ty: &'static str| (Some(name), Some(ty));
        let unbound = |name: &'static str| (Some(name), None);
        let none = (None, None);
        for (left, right, expected, what) in [
            (
                bound("a.x", "Button"),
                bound("a.y", "Button"),
                true,
                "one type",
            ),
            (
                bound("a.x", "Button"),
                bound("a.x", "Link"),
                true,
                "one name",
            ),
            (
                bound("a.x", "Button"),
                bound("a.y", "Link"),
                false,
                "two types",
            ),
            (
                bound("a.x", "Button"),
                bound("a.y", "m.Button"),
                false,
                "as written",
            ),
            (
                bound("a.x", "Button"),
                unbound("a.y"),
                false,
                "unbound, other name",
            ),
            (
                bound("a.x", "Button"),
                unbound("a.x"),
                true,
                "unbound, same name",
            ),
            (bound("a.x", "Button"), none, true, "no subject"),
            (unbound("a.x"), unbound("a.y"), false, "two unbound names"),
            (unbound("a.x"), unbound("a.x"), true, "one unbound name"),
            (none, none, true, "no subject on either side"),
        ] {
            assert_eq!(bound_subjects_overlap(left, right), expected, "{what}");
            assert_eq!(bound_subjects_overlap(right, left), expected, "{what}");
        }
    }

    /// A claim whose block is `subject <name> : <ty>` (`ty` given) or
    /// `subject <name>`, with one assertion.
    fn subject_claim(
        id: &str,
        name: &str,
        ty: Option<&str>,
        property: &str,
        operator: AssertionOperator,
        value: Value,
    ) -> Claim {
        let scope = ty.map(|ty| format!("subject : {ty}"));
        identity_claim(id, scope.as_deref(), Some(name), property, operator, value)
    }

    /// `claim_bound_subject_is_checked_and_compared_as_its_term`: which pairs
    /// with a bound subject the solver compares (ADR-0037 section 4).
    #[test]
    fn bound_subject_is_compared_as_its_type() {
        let red = || subject_claim("a", "a.x", Some("Button"), "color", Op::Equals, text("red"));
        let blue = |claim: Claim| identity_report(&[red(), claim]).conflicts.len();
        let other = |name: &str, ty: Option<&str>, property: &str| {
            subject_claim("b", name, ty, property, Op::Equals, text("blue"))
        };
        let forall = |ty: &str| {
            identity_claim(
                "b",
                Some(&format!("forall b : {ty}")),
                None,
                "b.color",
                Op::Equals,
                text("blue"),
            )
        };
        for (claim, conflicts, what) in [
            (
                other("a.y", Some("Button"), "color"),
                1,
                "two names, one type",
            ),
            (
                other("a.x", Some("Button"), "color"),
                1,
                "one name, one type",
            ),
            (forall("Button"), 1, "the forall block of the type"),
            (
                other("a.x", None, "color"),
                1,
                "unbound, same name, the alias",
            ),
            (
                identity_claim("b", None, None, "color", Op::Equals, text("blue")),
                1,
                "no subject, the alias",
            ),
            (other("a.y", None, "color"), 0, "unbound, another name"),
            (other("a.y", None, "ui.color"), 0, "unbound, another id"),
            (other("a.y", Some("Link"), "color"), 0, "another type"),
            (
                other("a.x", Some("Link"), "color"),
                0,
                "one name, another type",
            ),
            (
                other("a.y", Some("Button"), "border.color"),
                0,
                "another attribute",
            ),
            (forall("shop.Button"), 0, "a forall type written otherwise"),
            (forall("Link"), 0, "the forall block of another type"),
        ] {
            assert_eq!(blue(claim), conflicts, "{what}");
        }
        // Equal values are no conflict, with a bound subject and with forall.
        for claim in [
            subject_claim("b", "a.y", Some("Button"), "color", Op::Equals, text("red")),
            identity_claim(
                "b",
                Some("forall b : Button"),
                None,
                "b.color",
                Op::Equals,
                text("red"),
            ),
        ] {
            let report = identity_report(&[red(), claim]);
            assert_eq!(report.result.status, SolverStatus::Sat);
            assert!(report.conflicts.is_empty());
        }
        // The numeric pass: two spellings of one subject, one type.
        let report = identity_report(&[
            subject_claim(
                "a",
                "accounts.reset_link",
                Some("ResetLink"),
                "valid_minutes",
                Op::LessThanOrEqual,
                Value::Integer(60),
            ),
            subject_claim(
                "b",
                "accounts.resetLink",
                Some("ResetLink"),
                "valid_minutes",
                Op::Equals,
                Value::Integer(1440),
            ),
        ]);
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 1);
    }

    /// The type of a bound subject is part of the formula (in `condition=`), so
    /// a decoded atom has the same type and id. It is not compared (`from_formula`).
    #[test]
    fn formula_round_trip_keeps_the_type_of_a_bound_subject() {
        let claim = subject_claim(
            "a",
            "a.x",
            Some("m.Button"),
            "color",
            Op::Equals,
            text("red"),
        );
        let atom = ConstraintAtom::from_claim_assertion(&claim, &claim.assertions[0]);
        assert_eq!(atom.subject.as_deref(), Some("a.x"));
        assert_eq!(atom.subject_type.as_deref(), Some("m.Button"));
        assert_eq!(atom.attribute.as_str(), "m.Button.color");
        let formula = atom.to_formula();
        assert!(
            formula.contains(";subject=a.x;property=color;"),
            "{formula}"
        );
        assert!(
            formula.ends_with(";condition=subject : m.Button"),
            "{formula}"
        );
        let decoded = ConstraintAtom::from_formula(&atom.label, &formula).unwrap();
        assert_eq!(decoded.subject_type, atom.subject_type);
        assert_eq!(decoded.attribute, atom.attribute);
        // An unbound subject has the formula it had.
        let unbound = subject_claim("b", "a.x", None, "ui.color", Op::Equals, text("red"));
        let atom = ConstraintAtom::from_claim_assertion(&unbound, &unbound.assertions[0]);
        assert_eq!(atom.subject_type, None);
        assert_eq!(atom.attribute, AttributeId::new("ui.color", None));
        assert!(atom.to_formula().ends_with(";condition=*"));
    }

    /// The condition the formula round trip is shown with: a quoted guard
    /// value that holds the separator of the formula and a field marker.
    const GUARD_WITH_SEPARATOR: &str =
        "forall b : design_ui.Button && where b.k == \"a;priority=x\"";

    /// `claim_solver_bundle_and_labeled_constraints`: a `;` in a quoted guard
    /// value is text of the condition, not the end of the field, so the
    /// formula is read back to the atom it was written from.
    #[test]
    fn formula_round_trip_keeps_a_quoted_guard_value_that_holds_the_separator() {
        let claim = identity_claim(
            "a",
            Some(GUARD_WITH_SEPARATOR),
            None,
            "b.color",
            Op::Equals,
            text("green"),
        );
        let atom = ConstraintAtom::from_claim_assertion(&claim, &claim.assertions[0]);
        assert_eq!(atom.condition.as_deref(), Some(GUARD_WITH_SEPARATOR));
        let formula = atom.to_formula();
        assert!(
            formula.ends_with(
                ";priority=1;hard=true;condition=forall b : design_ui.Button && where b.k == \"a\\;priority=x\""
            ),
            "{formula}"
        );
        let decoded = ConstraintAtom::from_formula(&atom.label, &formula).unwrap();
        assert_eq!(decoded.condition, atom.condition);
        assert_eq!(decoded.priority_rank, atom.priority_rank);
        assert_eq!(decoded.hard, atom.hard);
        assert_eq!(decoded.value_key, atom.value_key);
        assert_eq!(decoded.modality, atom.modality);
        assert_eq!(decoded.subject_type, atom.subject_type);
        assert_eq!(decoded.attribute.as_str(), atom.attribute.as_str());
        assert_eq!(decoded.attribute.alias(), atom.attribute.alias());
        assert_eq!(decoded.attribute.as_str(), "design_ui.Button.color");
        assert_eq!(decoded.attribute.alias(), Some("design_ui.color"));
    }

    /// The six free-text fields of an atom, in the order of the formula.
    fn formula_texts(atom: &ConstraintAtom) -> [Option<&str>; 6] {
        [
            Some(atom.profile.as_str()),
            atom.subject.as_deref(),
            Some(atom.property.as_str()),
            Some(atom.property_tail.as_str()),
            Some(atom.value_key.as_str()),
            atom.condition.as_deref(),
        ]
    }

    /// A condition that holds `;condition=` and a text value that holds
    /// `;priority=` are read back whole, and no later field of the formula
    /// is overwritten or cut by them.
    #[test]
    fn formula_round_trip_keeps_a_field_marker_inside_a_condition_and_a_value() {
        let condition = "forall b : design_ui.Button && where b.k == \"a;condition=x;hard=false\"";
        let claim = identity_claim(
            "a",
            Some(condition),
            Some("checkout.cta"),
            "b.label",
            Op::Equals,
            text("buy;priority=9;hard=false"),
        );
        let atom = ConstraintAtom::from_claim_assertion(&claim, &claim.assertions[0]);
        assert!(atom.value_key.contains("buy;priority=9;hard=false"));
        let formula = atom.to_formula();
        assert!(
            formula.contains("buy\\;priority=9\\;hard=false"),
            "{formula}"
        );
        assert!(
            formula.ends_with(";priority=1;hard=true;condition=forall b : design_ui.Button && where b.k == \"a\\;condition=x\\;hard=false\""),
            "{formula}"
        );
        let decoded = ConstraintAtom::from_formula(&atom.label, &formula).unwrap();
        assert_eq!(formula_texts(&decoded), formula_texts(&atom));
        assert_eq!(decoded.condition.as_deref(), Some(condition));
        assert_eq!(decoded.priority_rank, 1);
        assert!(decoded.hard);
        assert_eq!(decoded.operator, atom.operator);
        assert_eq!(decoded.subject_type, atom.subject_type);
        assert_eq!(decoded.attribute, atom.attribute);
    }

    /// Every free-text field (profile, subject, property, tail, value,
    /// condition) is read back as written, whatever it holds: the separator,
    /// a `=`, the escape character, or a whole field marker.
    #[test]
    fn formula_round_trip_keeps_any_text_in_every_free_text_field() {
        let claim = identity_claim("a", None, Some("s"), "b.color", Op::NotEquals, text("v"));
        let plain = ConstraintAtom::from_claim_assertion(&claim, &claim.assertions[0]);
        let texts = [
            ";",
            "=",
            "\\",
            "\\;",
            ";\\",
            "a\\",
            "\\\\;;",
            "=;=",
            ";condition=x",
            ";hard=true",
            ";priority=x",
            ";operator=Always",
            "profile=p;subject=s;property=q;tail=t;operator=Equals;value=v;priority=0;hard=false;condition=*",
        ];
        for written in texts {
            for field in 0..6 {
                let mut atom = plain.clone();
                let slot = match field {
                    0 => &mut atom.profile,
                    1 => atom.subject.as_mut().unwrap(),
                    2 => &mut atom.property,
                    3 => &mut atom.property_tail,
                    4 => &mut atom.value_key,
                    _ => atom.condition.insert(String::new()),
                };
                *slot = written.to_owned();
                let formula = atom.to_formula();
                let decoded = ConstraintAtom::from_formula(&atom.label, &formula)
                    .unwrap_or_else(|| panic!("field {field} holding {written:?}: {formula}"));
                assert_eq!(
                    formula_texts(&decoded),
                    formula_texts(&atom),
                    "field {field} holding {written:?}: {formula}"
                );
                assert_eq!(decoded.operator, atom.operator, "{formula}");
                assert_eq!(decoded.priority_rank, atom.priority_rank, "{formula}");
                assert_eq!(decoded.hard, atom.hard, "{formula}");
            }
        }
    }

    /// A formula with no `;` and no `\` in its fields is written as it was
    /// before fields were escaped, and a `\` that escapes nothing is not a
    /// formula `to_formula` writes.
    #[test]
    fn formula_round_trip_leaves_a_formula_without_separator_or_escape_as_it_was() {
        let claim = identity_claim(
            "a",
            Some("forall b : design_ui.Button && where b.k == \"a=b\""),
            None,
            "b.color",
            Op::Equals,
            text("green"),
        );
        let atom = ConstraintAtom::from_claim_assertion(&claim, &claim.assertions[0]);
        let formula = atom.to_formula();
        assert_eq!(
            formula,
            format!(
                "profile={};subject=*;property=b.color;tail=color;operator=Equals;value={};priority=1;hard=true;condition=forall b : design_ui.Button && where b.k == \"a=b\"",
                atom.profile, atom.value_key
            )
        );
        assert!(!formula.contains('\\'), "{formula}");
        let decoded = ConstraintAtom::from_formula(&atom.label, &formula).unwrap();
        assert_eq!(formula_texts(&decoded), formula_texts(&atom));
        for broken in [formula.replace("green", "gr\\een"), format!("{formula}\\")] {
            assert!(
                ConstraintAtom::from_formula(&atom.label, &broken).is_none(),
                "{broken}"
            );
        }
    }

    /// The backend trait decodes the formula of a claim whose guard value
    /// holds `;priority=x`, and still reports a text that is no formula.
    #[test]
    fn formula_round_trip_through_the_backend_decodes_a_guard_value_with_the_separator() {
        let claims = [identity_claim(
            "a",
            Some(GUARD_WITH_SEPARATOR),
            None,
            "b.color",
            Op::Equals,
            text("green"),
        )];
        let mut bundle = compile_claims(&claims, SolverRunId::new("run_formula").unwrap());
        assert_eq!(bundle.constraints.len(), 1);
        assert!(
            bundle.constraints[0].formula.contains("\"a\\;priority=x\""),
            "{}",
            bundle.constraints[0].formula
        );
        let result = FiniteDomainSolver.solve(&bundle);
        assert_eq!(result, SolverResult::sat());
        assert!(result.diagnostics.is_empty());

        bundle.push_constraint(LabeledConstraint {
            label: "x::y".to_owned(),
            source_claim: None,
            source_assertion: None,
            formula: "no fields".to_owned(),
        });
        let result = FiniteDomainSolver.solve(&bundle);
        assert_eq!(result.status, SolverStatus::Unknown);
        assert_eq!(
            result.diagnostics,
            vec!["could not decode formula for x::y"]
        );
    }

    /// `enum Hand = left, right` on `Arm.side`, and the values `0, 255` of
    /// `Button.r`.
    fn hand_domains(values: &[&str]) -> DeclaredDomains {
        let mut domains = DeclaredDomains::new();
        domains.insert(
            "Arm",
            "side",
            values.iter().map(|value| text(value)).collect(),
        );
        domains.insert("Button", "r", vec![Value::Integer(0), Value::Integer(255)]);
        domains
    }

    /// One claim `claim_<id>` of `<id>@example.com` with one assertion under
    /// the block text `scope`, with the modality `modality` (`None`: `must`).
    fn domain_claim(
        id: &str,
        scope: &str,
        modality: Option<&str>,
        property: &str,
        operator: AssertionOperator,
        value: Value,
    ) -> Claim {
        let condition = match modality {
            Some(name) => format!("modality={name} && {scope}"),
            None => scope.to_owned(),
        };
        identity_claim(id, Some(&condition), None, property, operator, value)
    }

    fn domain_report(claims: &[Claim], domains: &DeclaredDomains) -> SolverReport {
        solve_claims_with_domains(claims, domains, SolverRunId::new("run_domain").unwrap())
    }

    const ARM: &str = "forall a : m.Arm";

    /// `claim_closed_domain_without_a_value_is_a_conflict`: two claims that
    /// each forbid one of the two values of an enum are one conflict with
    /// the prefix `conflict_domain_`; with a third value they are none.
    #[test]
    fn claim_closed_domain_without_a_value_is_a_conflict_holds_for_two_exclusions() {
        for (modality, operator) in [(Some("MustNot"), Op::Equals), (None, Op::NotEquals)] {
            let claims = [
                domain_claim("a", ARM, modality, "a.side", operator, text("left")),
                domain_claim("b", ARM, modality, "a.side", operator, text("right")),
            ];
            let report = domain_report(&claims, &hand_domains(&["left", "right"]));
            assert_eq!(report.result.status, SolverStatus::Unsat);
            assert_eq!(report.conflicts.len(), 1);
            let conflict = &report.conflicts[0];
            assert!(conflict.id.to_string().starts_with("conflict_domain_"));
            assert_eq!(conflict.kind, ConflictKind::HardContradiction);
            let labels = [
                "claim_a::assertion_a".to_owned(),
                "claim_b::assertion_b".to_owned(),
            ];
            assert_eq!(conflict.assertion_labels, labels);
            assert_eq!(report.result.unsat_core, labels);
            assert_eq!(
                conflict.id.to_string(),
                format!(
                    "conflict_domain_{}",
                    deterministic_suffix("claim_a::assertion_a|claim_b::assertion_b")
                )
            );
            assert!(
                conflict.explanation.starts_with(
                    "no declared value of m.Arm.side is left (declared: left, right): "
                ),
                "{}",
                conflict.explanation
            );

            // A third value is left.
            let report = domain_report(&claims, &hand_domains(&["left", "right", "both"]));
            assert_eq!(report.result.status, SolverStatus::Sat);
            assert!(report.conflicts.is_empty());
            // Without a domain the solver says what it said.
            assert_eq!(identity_report(&claims).result.status, SolverStatus::Sat);
            assert_eq!(
                domain_report(&claims, &DeclaredDomains::new()),
                identity_report_named(&claims, "run_domain")
            );
        }
    }

    fn identity_report_named(claims: &[Claim], run: &str) -> SolverReport {
        solve_claims(claims, SolverRunId::new(run).unwrap())
    }

    /// The core of a domain conflict is every assertion that removed a value
    /// and no other, and the conflict names their claims and owners.
    #[test]
    fn domain_conflict_lists_every_assertion_that_removed_a_value_and_no_other() {
        let must_not = Some("MustNot");
        let claims = [
            domain_claim("a", ARM, must_not, "a.side", Op::Equals, text("left")),
            domain_claim("b", ARM, None, "a.side", Op::NotEquals, text("right")),
            domain_claim("c", ARM, must_not, "a.side", Op::Equals, text("both")),
            // These remove nothing.
            domain_claim(
                "d",
                ARM,
                Some("Should"),
                "a.side",
                Op::NotEquals,
                text("left"),
            ),
            domain_claim("e", ARM, Some("May"), "a.side", Op::Equals, text("left")),
            domain_claim("f", ARM, None, "a.length", Op::Equals, text("left")),
            // A second assertion on a value that is removed already.
            domain_claim("g", ARM, None, "a.side", Op::NotEquals, text("left")),
        ];
        let report = domain_report(&claims, &hand_domains(&["left", "right", "both"]));
        let domain: Vec<&Conflict> = report
            .conflicts
            .iter()
            .filter(|conflict| conflict.id.to_string().starts_with("conflict_domain_"))
            .collect();
        assert_eq!(domain.len(), 1, "{:?}", report.conflicts);
        let labels: Vec<String> = ["a", "b", "c", "g"]
            .iter()
            .map(|id| format!("claim_{id}::assertion_{id}"))
            .collect();
        assert_eq!(domain[0].assertion_labels, labels);
        assert_eq!(
            domain[0].claims,
            ["a", "b", "c", "g"].map(|id| ClaimId::new(format!("claim_{id}")).unwrap())
        );
        let owners: Vec<&str> = domain[0]
            .decision_required_from
            .iter()
            .map(|owner| owner.email.as_str())
            .collect();
        assert_eq!(
            owners,
            [
                "a@example.com",
                "b@example.com",
                "c@example.com",
                "g@example.com"
            ]
        );
        for label in &labels {
            assert!(report.result.unsat_core.contains(label), "{label}");
        }
        // Two of the three values removed: no conflict.
        let report = domain_report(&claims[..2], &hand_domains(&["left", "right", "both"]));
        assert_eq!(report.result.status, SolverStatus::Sat);
    }

    /// Only `must ==`, `must !=` and `must_not ==` remove a value: a
    /// `should`, a `may`, a `contains` and a bound remove none, and an
    /// attribute without a domain, or one that no block types, has none.
    #[test]
    fn only_must_and_must_not_equalities_remove_a_value_of_a_domain() {
        let domains = hand_domains(&["left", "right"]);
        let left = domain_claim(
            "a",
            ARM,
            Some("MustNot"),
            "a.side",
            Op::Equals,
            text("left"),
        );
        let others = [
            (Some("Should"), Op::NotEquals, text("right")),
            (Some("May"), Op::NotEquals, text("right")),
            (Some("MustNot"), Op::NotEquals, text("left")),
            (Some("MustNot"), Op::Contains, text("right")),
            (None, Op::LessThan, text("right")),
        ];
        for (modality, operator, value) in others {
            let right = domain_claim("b", ARM, modality, "a.side", operator, value);
            let report = domain_report(&[left.clone(), right], &domains);
            assert!(
                !report
                    .conflicts
                    .iter()
                    .any(|conflict| conflict.id.to_string().starts_with("conflict_domain_")),
                "{modality:?} {operator:?}: {:?}",
                report.conflicts
            );
        }
        let pair = |scope: &str, property: &str| {
            [
                domain_claim(
                    "a",
                    scope,
                    Some("MustNot"),
                    property,
                    Op::Equals,
                    text("left"),
                ),
                domain_claim(
                    "b",
                    scope,
                    Some("MustNot"),
                    property,
                    Op::Equals,
                    text("right"),
                ),
            ]
        };
        // An attribute without a domain, a type that names another term, a
        // property that the `forall` variable does not type.
        for (scope, property) in [
            (ARM, "a.grip"),
            ("forall a : m.Leg", "a.side"),
            ("forall a : m.Arm.Part", "a.side"),
            (ARM, "x.side"),
        ] {
            let report = domain_report(&pair(scope, property), &domains);
            assert_eq!(
                report.result.status,
                SolverStatus::Sat,
                "{scope} {property}"
            );
        }
        // The last segment of the type names the term, as in the parser.
        for scope in [
            ARM,
            "forall a : Arm",
            "forall limb : shop.body.Arm",
            "subject : Arm",
        ] {
            let property = if scope.starts_with("subject") {
                "side"
            } else {
                scope_property(scope)
            };
            let report = domain_report(&pair(scope, property), &domains);
            assert_eq!(report.conflicts.len(), 1, "{scope}");
        }
        // The `in` list of an Integer attribute is a domain as well, and a
        // value outside the domain takes no part.
        let numbers = |values: [i64; 2]| {
            let scope = "forall b : Button";
            [
                domain_claim(
                    "a",
                    scope,
                    Some("MustNot"),
                    "b.r",
                    Op::Equals,
                    Value::Integer(values[0]),
                ),
                domain_claim(
                    "b",
                    scope,
                    None,
                    "b.r",
                    Op::NotEquals,
                    Value::Integer(values[1]),
                ),
            ]
        };
        assert_eq!(
            domain_report(&numbers([0, 255]), &domains).conflicts.len(),
            1
        );
        assert!(domain_report(&numbers([0, 300]), &domains)
            .conflicts
            .is_empty());
        // A float domain is met by the integer literal of the same number.
        let mut floats = DeclaredDomains::new();
        floats.insert("Button", "r", vec![Value::Float(0.0), Value::Float(255.0)]);
        assert_eq!(
            domain_report(&numbers([0, 255]), &floats).conflicts.len(),
            1
        );
    }

    /// The property `<variable>.side` of a `forall <variable> : T` block.
    fn scope_property(scope: &str) -> &'static str {
        if scope.starts_with("forall limb ") {
            "limb.side"
        } else {
            "a.side"
        }
    }

    /// Values are intersected only among assertions that overlap two by two:
    /// disjoint guards are not combined, bound subjects of one type are, and
    /// two types as written are two attributes.
    #[test]
    fn domain_values_are_intersected_only_among_overlapping_assertions() {
        let domains = hand_domains(&["left", "right"]);
        let must_not = Some("MustNot");
        let guarded = |id: &str, guard: Option<&str>, value: &str| {
            let scope = match guard {
                Some(guard) => format!("{ARM} && where {guard}"),
                None => ARM.to_owned(),
            };
            domain_claim(id, &scope, must_not, "a.side", Op::Equals, text(value))
        };
        // Disjoint guards: the two rules are about different arms.
        let disjoint = [
            guarded("a", Some("a.kind == x"), "left"),
            guarded("b", Some("a.kind == y"), "right"),
        ];
        let report = domain_report(&disjoint, &domains);
        assert_eq!(report.result.status, SolverStatus::Sat);
        // Guards that can both hold, and one side without a guard.
        for (left, right) in [
            (Some("a.kind == x"), Some("a.kind == x")),
            (Some("a.kind == x"), Some("a.size == 1")),
            (Some("a.kind == x"), None),
        ] {
            let claims = [guarded("a", left, "left"), guarded("b", right, "right")];
            assert_eq!(domain_report(&claims, &domains).conflicts.len(), 1);
        }
        // A rule without a guard is in a group with each guarded rule: only
        // the group that loses every value is a conflict.
        let mixed = [
            guarded("a", Some("a.kind == x"), "left"),
            guarded("b", Some("a.kind == y"), "right"),
            guarded("c", None, "left"),
        ];
        let report = domain_report(&mixed, &domains);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(
            report.conflicts[0].assertion_labels,
            ["claim_b::assertion_b", "claim_c::assertion_c"]
        );

        let subject = |id: &str, name: &str, ty: Option<&str>, property: &str, value: &str| {
            let scope = ty.map(|ty| format!("modality=MustNot && subject : {ty}"));
            let scope = scope.unwrap_or_else(|| "modality=MustNot".to_owned());
            identity_claim(
                id,
                Some(&scope),
                Some(name),
                property,
                Op::Equals,
                text(value),
            )
        };
        // Two bound subjects of one type are one thing, whatever their names.
        let bound = [
            subject("a", "body.left_arm", Some("Arm"), "side", "left"),
            subject("b", "body.right_arm", Some("Arm"), "side", "right"),
        ];
        assert_eq!(domain_report(&bound, &domains).conflicts.len(), 1);
        // A bound subject and a `forall` block of the same type.
        let with_forall = [
            subject("a", "body.left_arm", Some("Arm"), "side", "left"),
            domain_claim(
                "b",
                "forall a : Arm",
                must_not,
                "a.side",
                Op::Equals,
                text("right"),
            ),
        ];
        assert_eq!(domain_report(&with_forall, &domains).conflicts.len(), 1);
        // `Arm` and `m.Arm` are two types as written, and an unbound subject
        // has no declared attribute.
        let two_types = [
            subject("a", "body.left_arm", Some("Arm"), "side", "left"),
            subject("b", "body.right_arm", Some("m.Arm"), "side", "right"),
        ];
        assert!(domain_report(&two_types, &domains).conflicts.is_empty());
        let unbound = [
            subject("a", "body.arm", None, "side", "left"),
            subject("b", "body.arm", None, "side", "right"),
        ];
        assert!(domain_report(&unbound, &domains).conflicts.is_empty());
    }

    /// A set of assertions that is an equality conflict already is not
    /// reported a second time as a domain conflict, and the ids of the other
    /// conflicts do not depend on the domains.
    #[test]
    fn domain_conflict_is_not_a_second_report_of_an_equality_conflict() {
        let ids = |report: &SolverReport| -> Vec<String> {
            report
                .conflicts
                .iter()
                .map(|conflict| conflict.id.to_string())
                .collect()
        };
        let must_not = Some("MustNot");
        for (values, claims) in [
            (
                vec!["left", "right"],
                vec![
                    domain_claim("a", ARM, None, "a.side", Op::Equals, text("left")),
                    domain_claim("b", ARM, None, "a.side", Op::Equals, text("right")),
                ],
            ),
            (
                vec!["left"],
                vec![
                    domain_claim("a", ARM, None, "a.side", Op::Equals, text("left")),
                    domain_claim("b", ARM, must_not, "a.side", Op::Equals, text("left")),
                ],
            ),
            (
                vec!["left", "right", "both"],
                vec![
                    domain_claim("a", ARM, None, "a.side", Op::Equals, text("left")),
                    domain_claim("b", ARM, None, "a.side", Op::Equals, text("right")),
                    domain_claim("c", ARM, None, "a.side", Op::NotEquals, text("both")),
                ],
            ),
        ] {
            let with = domain_report(&claims, &hand_domains(&values));
            let without = identity_report_named(&claims, "run_domain");
            assert_eq!(with, without, "{values:?}");
            assert_eq!(with.conflicts.len(), 1, "{values:?}");
            assert!(
                ids(&with)[0].starts_with("conflict_equality_"),
                "{values:?}"
            );
        }
        // Next to an equality conflict, the exclusions that empty the domain
        // on their own are their own conflict; the equality id stays.
        let claims = [
            domain_claim("a", ARM, None, "a.side", Op::Equals, text("left")),
            domain_claim("b", ARM, must_not, "a.side", Op::Equals, text("left")),
            domain_claim("c", ARM, must_not, "a.side", Op::Equals, text("right")),
        ];
        let with = domain_report(&claims, &hand_domains(&["left", "right"]));
        let without = identity_report_named(&claims, "run_domain");
        assert_eq!(without.conflicts.len(), 1);
        assert_eq!(with.conflicts.len(), 2);
        assert_eq!(ids(&with)[0], ids(&without)[0]);
        assert!(ids(&with)[1].starts_with("conflict_domain_"));
        assert_eq!(with.conflicts[1].assertion_labels.len(), 3);
    }

    #[test]
    fn maximal_groups_are_the_largest_sets_that_overlap_two_by_two() {
        let table = |size: usize, pairs: &[(usize, usize)]| -> Vec<Vec<bool>> {
            let mut rows = vec![vec![false; size]; size];
            for &(left, right) in pairs {
                rows[left][right] = true;
                rows[right][left] = true;
            }
            rows
        };
        let groups = |overlaps: &[Vec<bool>]| {
            let (groups, complete) = maximal_groups(overlaps, &|_, _| true);
            assert!(complete);
            groups
        };
        assert!(groups(&[]).is_empty());
        assert_eq!(groups(&table(1, &[])), [[0]]);
        assert_eq!(groups(&table(3, &[])), [[0], [1], [2]]);
        assert_eq!(groups(&table(3, &[(0, 1), (0, 2), (1, 2)])), [[0, 1, 2]]);
        // 0 and 1 do not overlap; 2 overlaps both.
        assert_eq!(
            groups(&table(3, &[(0, 2), (1, 2)])),
            [vec![0, 2], vec![1, 2]]
        );
        assert_eq!(
            groups(&table(4, &[(0, 1), (1, 2), (2, 3), (3, 0)])),
            [[0, 1], [0, 3], [1, 2], [2, 3]]
        );
    }

    /// Twelve guard attributes with three values each: the rules of one
    /// attribute are disjoint, so there are 3^12 largest groups.
    fn guarded_exclusions(side_of: impl Fn(usize, &str) -> &'static str) -> Vec<Claim> {
        let mut claims = Vec::new();
        for attribute in 0..12 {
            for guard in ["x", "y", "z"] {
                claims.push(domain_claim(
                    &format!("k{attribute}{guard}"),
                    &format!("{ARM} && where a.k{attribute} == {guard}"),
                    Some("MustNot"),
                    "a.side",
                    Op::Equals,
                    text(side_of(attribute, guard)),
                ));
            }
        }
        claims
    }

    /// The one group that empties the domain is found among 3^12 groups
    /// without reaching the step limit: a group that cannot remove every
    /// value is not searched.
    #[test]
    fn domain_conflict_is_found_among_many_guarded_groups() {
        let mut claims = guarded_exclusions(|_, _| "left");
        let all_z: Vec<String> = (0..12).map(|k| format!("a.k{k} == z")).collect();
        claims.push(domain_claim(
            "r",
            &format!("{ARM} && where {}", all_z.join(" and ")),
            Some("MustNot"),
            "a.side",
            Op::Equals,
            text("right"),
        ));
        let report = domain_report(&claims, &hand_domains(&["left", "right"]));
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert!(report.result.diagnostics.is_empty());
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_domain_"));
        // The rule on `right` and the twelve `z` rules.
        assert_eq!(report.conflicts[0].assertion_labels.len(), 13);

        // Without the rule on `right` nothing is searched.
        claims.pop();
        let report = domain_report(&claims, &hand_domains(&["left", "right"]));
        assert_eq!(report.result.status, SolverStatus::Sat);
    }

    /// A search that reaches the step limit is not silent: the conflicts
    /// found so far are reported and a diagnostic names the attribute.
    #[test]
    fn domain_search_that_reaches_the_step_limit_adds_a_diagnostic() {
        // One rule removes `right`; it is in 3^11 groups that are emptied.
        let claims = guarded_exclusions(|attribute, guard| {
            if (attribute, guard) == (11, "z") {
                "right"
            } else {
                "left"
            }
        });
        let report = domain_report(&claims, &hand_domains(&["left", "right"]));
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert!(!report.conflicts.is_empty());
        assert!(report.conflicts.len() < GROUP_STEP_LIMIT);
        assert_eq!(
            report.result.diagnostics,
            [format!(
                "undecided closed domain of m.Arm.side: the search stopped after \
                 {GROUP_STEP_LIMIT} steps, with assertions left to combine"
            )]
        );

        // The flag of the search itself: 3^9 groups are more than the limit.
        let size = 27;
        let overlaps: Vec<Vec<bool>> = (0..size)
            .map(|left| (0..size).map(|right| left / 3 != right / 3).collect())
            .collect();
        let (groups, complete) = maximal_groups(&overlaps, &|_, _| true);
        assert!(!complete);
        assert!(!groups.is_empty());
        // Nothing wanted: no step is taken and the search is complete.
        assert_eq!(maximal_groups(&overlaps, &|_, _| false), (Vec::new(), true));
    }

    /// Two whole numbers above 2^53 that are one `f64` are two values of an
    /// `in` list: excluding both empties the domain, excluding one does not.
    #[test]
    fn domain_values_above_two_to_the_53_are_told_apart() {
        let (low, high) = (9_007_199_254_740_992_i64, 9_007_199_254_740_993_i64);
        let mut domains = DeclaredDomains::new();
        domains.insert(
            "Arm",
            "side",
            vec![Value::Integer(low), Value::Integer(high)],
        );
        let exclusion = |id: &str, value: i64| {
            domain_claim(
                id,
                ARM,
                Some("MustNot"),
                "a.side",
                Op::Equals,
                Value::Integer(value),
            )
        };
        let both = [exclusion("a", low), exclusion("b", high)];
        let report = domain_report(&both, &domains);
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_domain_"));
        let one = [exclusion("a", high), exclusion("b", high)];
        assert!(domain_report(&one, &domains).conflicts.is_empty());
    }

    /// `claim_value_is_read_one_way_in_guard_in_list_and_rule`: the largest
    /// 64-bit integer and the whole number after it, which is a `Float` with
    /// the number of both, are two values of an `in` list in either order.
    #[test]
    fn domain_value_inside_the_integer_range_is_not_matched_to_a_float_next_to_it() {
        #[allow(clippy::cast_precision_loss)]
        let (inside, outside) = (Value::Integer(i64::MAX), Value::Float(i64::MAX as f64));
        let exclusion = |id: &str, value: &Value| {
            domain_claim(
                id,
                ARM,
                Some("MustNot"),
                "a.side",
                Op::Equals,
                value.clone(),
            )
        };
        for declared in [[&inside, &outside], [&outside, &inside]] {
            let mut domains = DeclaredDomains::new();
            domains.insert("Arm", "side", declared.map(Value::clone).to_vec());
            let both = [exclusion("a", &inside), exclusion("b", &outside)];
            let report = domain_report(&both, &domains);
            assert_eq!(report.conflicts.len(), 1, "{declared:?}");
            assert!(report.conflicts[0]
                .id
                .to_string()
                .starts_with("conflict_domain_"));
            for one in [&inside, &outside] {
                let twice = [exclusion("a", one), exclusion("b", one)];
                assert!(domain_report(&twice, &domains).conflicts.is_empty());
            }
        }
    }

    /// A declared `Float` value is matched by its number, as the parser
    /// matches a rule value to the `in` list: an integer literal is its
    /// float, also above 2^53, and `-0.0` is `0`.
    #[test]
    fn domain_value_of_a_float_attribute_is_matched_by_its_number() {
        let exclusion = |id: &str, value: Value| {
            domain_claim(id, ARM, Some("MustNot"), "a.side", Op::Equals, value)
        };
        #[allow(clippy::cast_precision_loss)]
        let big = 9_007_199_254_740_993_i64 as f64;
        for (declared, first, second) in [
            (
                [1.0, big],
                Value::Integer(1),
                Value::Integer(9_007_199_254_740_993),
            ),
            ([0.0, 1.0], Value::Float(-0.0), Value::Integer(1)),
            ([1.5, big], Value::Float(1.5), Value::Float(big)),
        ] {
            let mut domains = DeclaredDomains::new();
            domains.insert("Arm", "side", declared.map(Value::Float).to_vec());
            let both = [exclusion("a", first.clone()), exclusion("b", second)];
            let report = domain_report(&both, &domains);
            assert_eq!(report.conflicts.len(), 1, "{declared:?}");
            assert!(report.conflicts[0]
                .id
                .to_string()
                .starts_with("conflict_domain_"));
            assert!(report.result.diagnostics.is_empty());
            let one = [exclusion("a", first.clone()), exclusion("b", first)];
            assert!(domain_report(&one, &domains).conflicts.is_empty());
        }
    }

    /// The domain `values` of `Arm.side`, as `Float` values.
    fn float_domains(values: &[f64]) -> DeclaredDomains {
        let mut domains = DeclaredDomains::new();
        domains.insert(
            "Arm",
            "side",
            values.iter().copied().map(Value::Float).collect(),
        );
        domains
    }

    /// The conflicts of the claim `a`, `must a.side == <kept>`, with the
    /// claim `b`, `must_not a.side == <removed>` or `must a.side != <removed>`.
    fn kept_and_removed(
        domains: &DeclaredDomains,
        kept: Value,
        removed: Value,
        not_equal: bool,
    ) -> Vec<Conflict> {
        let (modality, operator) = if not_equal {
            (None, Op::NotEquals)
        } else {
            (Some("MustNot"), Op::Equals)
        };
        let claims = [
            domain_claim("a", ARM, None, "a.side", Op::Equals, kept),
            domain_claim("b", ARM, modality, "a.side", operator, removed),
        ];
        domain_report(&claims, domains).conflicts
    }

    /// On a `Float` attribute a `must ==` and an assertion that removes the
    /// same number written with another text (`0` and `-0.0`, or two
    /// integers that round to one float) leave no value. The equality pass
    /// compares the texts and does not see the pair, so the domain pass
    /// reports it: exactly one conflict, of the two assertions. Written
    /// with one text, the pair stays the equality conflict it was.
    #[test]
    fn must_equal_and_a_removal_of_one_float_written_in_two_ways_are_one_conflict() {
        let (low, high) = (9_007_199_254_740_992_i64, 9_007_199_254_740_993_i64);
        #[allow(clippy::cast_precision_loss)]
        let big = float_domains(&[low as f64, 1.0]);
        let zero = float_domains(&[0.0, 1.0]);
        let labels = ["claim_a::assertion_a", "claim_b::assertion_b"];
        for (domains, kept, removed) in [
            (&big, Value::Integer(high), Value::Integer(low)),
            (&big, Value::Integer(low), Value::Integer(high)),
            (&zero, Value::Integer(0), Value::Float(-0.0)),
            (&zero, Value::Float(-0.0), Value::Integer(0)),
            (&zero, Value::Float(-0.0), Value::Float(0.0)),
        ] {
            for not_equal in [false, true] {
                let conflicts = kept_and_removed(domains, kept.clone(), removed.clone(), not_equal);
                assert_eq!(conflicts.len(), 1, "{kept:?} {removed:?}: {conflicts:?}");
                let conflict = &conflicts[0];
                assert!(
                    conflict.id.to_string().starts_with("conflict_domain_"),
                    "{kept:?} {removed:?}: {}",
                    conflict.id
                );
                assert_eq!(conflict.kind, ConflictKind::HardContradiction);
                assert_eq!(conflict.assertion_labels, labels);
                // The same assertions in the other order are the same one
                // conflict.
                let claims = [
                    domain_claim(
                        "b",
                        ARM,
                        Some("MustNot"),
                        "a.side",
                        Op::Equals,
                        removed.clone(),
                    ),
                    domain_claim("a", ARM, None, "a.side", Op::Equals, kept.clone()),
                ];
                let swapped = domain_report(&claims, domains).conflicts;
                assert_eq!(swapped.len(), 1, "{kept:?} {removed:?}");
                assert_eq!(swapped[0].id, conflict.id);
            }
        }
        // One text: the equality conflict, with the id it has without the
        // domains, and no second report.
        for (domains, value) in [(&big, Value::Integer(high)), (&zero, Value::Integer(0))] {
            let claims = [
                domain_claim("a", ARM, None, "a.side", Op::Equals, value.clone()),
                domain_claim("b", ARM, Some("MustNot"), "a.side", Op::Equals, value),
            ];
            let with = domain_report(&claims, domains);
            let without = identity_report_named(&claims, "run_domain");
            assert_eq!(with, without);
            assert_eq!(with.conflicts.len(), 1);
            assert!(with.conflicts[0]
                .id
                .to_string()
                .starts_with("conflict_equality_"));
        }
        // Another value removed, or disjoint guards: a value is left.
        assert!(kept_and_removed(&zero, Value::Integer(0), Value::Integer(1), false).is_empty());
        let claims = [
            domain_claim(
                "a",
                "forall a : m.Arm && where a.k == x",
                None,
                "a.side",
                Op::Equals,
                Value::Integer(0),
            ),
            domain_claim(
                "b",
                "forall a : m.Arm && where a.k == y",
                Some("MustNot"),
                "a.side",
                Op::Equals,
                Value::Float(-0.0),
            ),
        ];
        assert!(domain_report(&claims, &zero).conflicts.is_empty());
        // Inside a group whose exclusions empty the domain on their own the
        // pair is part of that one conflict.
        let claims = [
            domain_claim("a", ARM, None, "a.side", Op::Equals, Value::Integer(0)),
            domain_claim(
                "b",
                ARM,
                Some("MustNot"),
                "a.side",
                Op::Equals,
                Value::Float(-0.0),
            ),
            domain_claim(
                "c",
                ARM,
                Some("MustNot"),
                "a.side",
                Op::Equals,
                Value::Integer(1),
            ),
        ];
        let conflicts = domain_report(&claims, &zero).conflicts;
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].assertion_labels.len(), 3);
    }

    /// An infinite `Float` is a value of its domain like any other number:
    /// it equals itself, and the infinity of the other sign is another
    /// value. The numeric-bound pass does not read it, as before.
    #[test]
    fn infinite_float_is_matched_by_its_number_and_its_sign() {
        let (minus, plus) = (f64::NEG_INFINITY, f64::INFINITY);
        let exclusion = |id: &str, value: f64| {
            domain_claim(
                id,
                ARM,
                Some("MustNot"),
                "a.side",
                Op::Equals,
                Value::Float(value),
            )
        };
        let one_and_plus = float_domains(&[1.0, plus]);
        let both = [exclusion("a", 1.0), exclusion("b", plus)];
        let report = domain_report(&both, &one_and_plus);
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.conflicts[0]
            .id
            .to_string()
            .starts_with("conflict_domain_"));
        // `-inf` is no value of this domain and removes none.
        let other_sign = [exclusion("a", 1.0), exclusion("b", minus)];
        assert!(domain_report(&other_sign, &one_and_plus)
            .conflicts
            .is_empty());

        let signs = float_domains(&[minus, plus]);
        let report = domain_report(&[exclusion("a", minus), exclusion("b", plus)], &signs);
        assert_eq!(report.conflicts.len(), 1);
        for value in [minus, plus] {
            let twice = [exclusion("a", value), exclusion("b", value)];
            assert!(domain_report(&twice, &signs).conflicts.is_empty());
        }
        // `must == inf` keeps `inf`: removing `-inf` leaves it, and the pair
        // is no conflict of any pass.
        for (kept, removed) in [(plus, minus), (minus, plus)] {
            let conflicts =
                kept_and_removed(&signs, Value::Float(kept), Value::Float(removed), false);
            assert!(conflicts.is_empty(), "{kept} {removed}: {conflicts:?}");
        }
        assert_eq!(domain_number(&Value::Float(plus)), Some(plus));
        assert_eq!(domain_number(&Value::Float(minus)), Some(minus));
        assert_ne!(
            domain_number(&Value::Float(minus)),
            domain_number(&Value::Float(plus))
        );
        assert_eq!(domain_number(&Value::Float(f64::NAN)), None);
        assert_eq!(numeric_value(&Value::Float(plus)), None);
    }

    /// A search that is cut before it found a conflict is Unknown, never
    /// Sat: the diagnostic is added whether or not a group was found.
    #[test]
    fn domain_search_that_stops_with_no_conflict_found_is_unknown() {
        // Every group has one rule of attribute 0, so it removes `left` and
        // one of `right` and `both`: no group empties the domain.
        let claims = guarded_exclusions(|attribute, guard| match (attribute, guard) {
            (0, "x") => "right",
            (0, "y") => "both",
            _ => "left",
        });
        let report = domain_report(&claims, &hand_domains(&["left", "right", "both"]));
        assert!(report.conflicts.is_empty());
        assert_eq!(report.result.status, SolverStatus::Unknown);
        assert_eq!(
            report.result.diagnostics,
            [format!(
                "undecided closed domain of m.Arm.side: the search stopped after \
                 {GROUP_STEP_LIMIT} steps, with assertions left to combine"
            )]
        );
    }

    /// A search that ends by itself on its last allowed step is complete;
    /// one that has a step left to take there is not.
    #[test]
    fn domain_search_that_ends_on_its_last_allowed_step_is_complete() {
        // Guard attributes whose rules are disjoint: a group has one rule
        // of each, and the search takes one step for each choice made.
        let table = |sizes: &[usize]| -> Vec<Vec<bool>> {
            let part: Vec<usize> = sizes
                .iter()
                .enumerate()
                .flat_map(|(part, &size)| vec![part; size])
                .collect();
            part.iter()
                .map(|left| part.iter().map(|right| left != right).collect())
                .collect()
        };
        // 1 + 9 + 90 + 900 + 9000 steps.
        assert_eq!(GROUP_STEP_LIMIT, 10_000);
        let (groups, complete) = maximal_groups(&table(&[9, 10, 10, 10]), &|_, _| true);
        assert!(complete);
        assert_eq!(groups.len(), 9_000);
        let (groups, complete) = maximal_groups(&table(&[10, 10, 10, 10]), &|_, _| true);
        assert!(!complete);
        assert!(groups.len() < 10_000);

        // The same through the solver: every group empties the one-value
        // domain, and no diagnostic is added.
        let mut claims = Vec::new();
        for (attribute, size) in [9, 10, 10, 10].into_iter().enumerate() {
            for guard in 0..size {
                claims.push(domain_claim(
                    &format!("k{attribute}v{guard}"),
                    &format!("{ARM} && where a.k{attribute} == v{guard}"),
                    Some("MustNot"),
                    "a.side",
                    Op::Equals,
                    text("left"),
                ));
            }
        }
        let report = domain_report(&claims, &hand_domains(&["left"]));
        assert_eq!(report.result.status, SolverStatus::Unsat);
        assert_eq!(report.conflicts.len(), 9_000);
        assert!(report.result.diagnostics.is_empty());
    }

    #[test]
    fn declared_domains_find_a_term_by_the_last_segment_of_the_type() {
        let mut domains = DeclaredDomains::new();
        assert!(domains.is_empty());
        domains.insert("Arm", "side", vec![text("left")]);
        domains.insert("Arm", "side", vec![text("left"), text("right")]);
        assert!(!domains.is_empty());
        let both = [text("left"), text("right")];
        assert_eq!(domains.of("Arm", "side"), Some(&both[..]));
        assert_eq!(domains.of("shop.Arm", "side"), Some(&both[..]));
        assert_eq!(domains.of("Arm.Part", "side"), None);
        assert_eq!(domains.of("Arm", "grip"), None);
        assert_eq!(domains.of("Leg", "side"), None);
    }

    /// `claim_value_is_read_one_way_in_guard_in_list_and_rule`: two bare
    /// numbers of equal numeric value are one guard value, so the guards are
    /// never disjoint through them; every other pair is compared by text.
    #[test]
    fn claim_value_is_read_one_way_in_guard_in_list_and_rule_holds_for_two_spellings_of_a_number() {
        for (left, right) in [
            ("1", "1.0"),
            ("1", "+1"),
            ("1", "1e0"),
            ("0", "-0.0"),
            ("2.50", "2.5"),
            ("inf", "infinity"),
            ("18446744073709551615", "18446744073709551616"),
            ("1", "\"1\""),
            ("red", "\"red\""),
        ] {
            assert_eq!(
                guarded_pair_status(
                    Some(&format!("c.mode == {left}")),
                    Some(&format!("d.mode == {right}"))
                ),
                SolverStatus::Unsat,
                "{left} against {right}"
            );
            assert_eq!(
                where_conflicts(&format!("x.k == {left}"), &format!("x.k == {right}")),
                1,
                "{left} against {right}"
            );
        }
        for (left, right) in [
            ("1", "2"),
            ("1", "1.5"),
            ("\"1\"", "\"1.0\""),
            ("1", "\"1.0\""),
            ("\"1.0\"", "1"),
            ("9007199254740992", "9007199254740993"),
            ("nan", "NaN"),
            ("1", "one"),
            ("v1", "v1.0"),
        ] {
            assert_eq!(
                guarded_pair_status(
                    Some(&format!("c.mode == {left}")),
                    Some(&format!("d.mode == {right}"))
                ),
                SolverStatus::Sat,
                "{left} against {right}"
            );
            assert_eq!(
                where_conflicts(&format!("x.k == {left}"), &format!("x.k == {right}")),
                0,
                "{left} against {right}"
            );
        }
        // One spelling against the other next to a test that differs.
        assert_eq!(
            where_conflicts("x.k == 1 and x.j == a", "x.k == 1.0 and x.j == b"),
            0
        );
        assert_eq!(
            where_conflicts("x.k == 1 and x.j == a", "x.k == 1.0 and x.j == a"),
            1
        );
        // The numeric comparison of guards with one `forall` line: next to
        // a test of the same attribute that both guards have, the guards
        // are one, as two guards that are written the same.
        assert_eq!(
            where_conflicts("x.k == 1 and x.k == 2", "x.k == 1.0 and x.k == 2"),
            1
        );
        assert_eq!(
            where_conflicts("x.k == 1 and x.k == 2", "x.k == 1 and x.k == 2"),
            1
        );
        // With several `forall` lines the values are compared the same way.
        let two =
            |guard: &str| format!("forall p : m.Panel && forall b : m.Button && where {guard}");
        assert_eq!(scoped_conflicts(&two("b.k == 1"), &two("b.k == 1.0")), 1);
        assert_eq!(scoped_conflicts(&two("b.k == 1"), &two("b.k == 2")), 0);
        // Also next to a test that both guards have: the guards are one.
        assert_eq!(
            scoped_conflicts(
                &two("b.k == 1 and b.k == 2"),
                &two("b.k == 1.0 and b.k == 2")
            ),
            1
        );
    }

    /// `claim_value_is_read_one_way_in_guard_in_list_and_rule`: a `&&`
    /// outside quoted text on the `where` line ends the `where` part with or
    /// without spaces, and inside quoted text it is the value.
    #[test]
    fn claim_value_is_read_one_way_in_guard_in_list_and_rule_holds_for_a_glued_double_ampersand() {
        let spaced = parts_as_written("forall x : T && where x.k == 1 && x.j == 5");
        for glued in [
            "forall x : T && where x.k == 1&&x.j == 5",
            "forall x : T && where x.k == 1&& x.j == 5",
            "forall x : T && where x.k == 1 &&x.j == 5",
        ] {
            assert_eq!(parts_as_written(glued), spaced, "{glued}");
        }
        assert_eq!(
            spaced,
            vec![
                ("forall x : T", vec!["forall", "x", ":", "T"]),
                ("where x.k == 1", vec!["where", "x.k", "==", "1"]),
                ("x.j == 5", vec!["x.j", "==", "5"]),
            ]
        );
        // Also after a first joint of the `where` line, and not in a
        // `forall` part, before or after the guard.
        assert_eq!(
            parts_as_written(
                "forall x : T&&U && where x.k == 1 && x.j == 5&&x.i == 6 && forall y : V&&W"
            ),
            vec![
                ("forall x : T&&U", vec!["forall", "x", ":", "T&&U"]),
                ("where x.k == 1", vec!["where", "x.k", "==", "1"]),
                ("x.j == 5", vec!["x.j", "==", "5"]),
                ("x.i == 6", vec!["x.i", "==", "6"]),
                ("forall y : V&&W", vec!["forall", "y", ":", "V&&W"]),
            ]
        );
        assert_eq!(guard_tests("x.k == 1&&x.j == 5"), tests_of(&[("k", "1")]));
        assert_eq!(guard_tests(r#"x.s == "a&&b""#), tests_of(&[("s", "a&&b")]));
        assert_eq!(
            guard_tests(r#"x.s == "a&&b"&&x.j == 5"#),
            tests_of(&[("s", "a&&b")])
        );

        // Disjoint as the same lines with ` && ` are.
        assert_eq!(
            where_conflicts("x.k == 1&&x.j == 5", "x.k == 2&&x.j == 5"),
            0
        );
        assert_eq!(
            where_conflicts("x.k == 1 && x.j == 5", "x.k == 2 && x.j == 5"),
            0
        );
        assert_eq!(
            where_conflicts("x.k == 1&&x.j == 5", "x.k == 1&&x.j == 6"),
            1
        );
        assert_eq!(where_conflicts(r#"x.s == "a&&b""#, r#"x.s == "a&&c""#), 0);
        assert_eq!(where_conflicts(r#"x.s == "a&&b""#, r#"x.s == "a&&b""#), 1);
        // What stands after the glued `&&` is read as after ` && `: an `or`
        // there makes the guard never disjoint.
        assert_eq!(
            where_conflicts("x.k == 1&&x.j == 5 or x.k == 2", "x.k == 2"),
            1
        );
    }
}
