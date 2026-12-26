//! ReqSpec parser and canonical document model.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

use hueraki_core::{
    ArtifactId, Assertion, AssertionId, AssertionOperator, AxisWeight, Claim, ClaimId, ClaimKind,
    ClaimStatus, ContribForce, Contribution, Direction, Guard, GuardPredicate, Hardness, Modality,
    Objective, ObjectiveId, OwnerRef, Person, PersonId, PriorityRank, Profile, Scope,
    SourceArtifact, SourceLocator, SourceOriginKind, SourceSegment, SourceSpan, Subject,
    ValidationError, Value,
};

/// Canonical ReqSpec document after parsing and validation.
#[derive(Debug, Clone, PartialEq)]
pub struct ReqSpecDocument {
    pub module: String,
    pub people: Vec<Person>,
    pub artifacts: Vec<SourceArtifact>,
    pub segments: Vec<SourceSegment>,
    pub claims: Vec<Claim>,
    /// Teleological objectives declared in the document (DEFER-TELEO-10).
    ///
    /// Additive and back-compatible: a pre-teleo `.reqspec` declares no
    /// `objective` records, so this stays empty and every existing document
    /// parses byte-identically.
    pub objectives: Vec<Objective>,
    /// Teleological contribution edges (claim -> objective) declared in the
    /// document (DEFER-TELEO-10). Empty for any pre-teleo `.reqspec`.
    pub contributions: Vec<Contribution>,
    /// Non-fatal parse diagnostics surfaced on a *successful* parse
    /// (DEFER-TELEO-16).
    ///
    /// Distinct from the fatal channel: a malformed record aborts parsing and
    /// `parse_reqspec` returns `Err(Vec<SpecDiagnostic>)`. These, by contrast,
    /// are advisories about a document that parsed cleanly — e.g. a duplicate
    /// `objective <id>` declaration, where KEEP-FIRST recovery keeps the
    /// document well-formed (no duplicate ids reach `objectives`) but the
    /// redundant declaration is still worth reporting. Empty for any document
    /// with no such advisories, so every pre-DEFER-TELEO-16 spec is unchanged.
    pub diagnostics: Vec<SpecDiagnostic>,
    /// Selector attributes of every `url(...)` source, keyed by source alias
    /// (issue #181). A `url(...)` source with no attribute has an entry whose
    /// fields are all `None`. Empty for a spec with no `url(...)` source.
    pub url_sources: BTreeMap<String, UrlSelector>,
    /// The `hosts` allowlist, in the order written, each host once. Several
    /// `hosts` lines add up. Parsing compares no URL with it.
    pub hosts: Vec<String>,
    /// The path of the `signers` declaration, as written. The parser never
    /// opens it.
    pub signers: Option<String>,
    /// The module named by `extends "<module>"` when that is the first
    /// statement of the spec (issue #184). `module` then holds the same
    /// name. `None` for a spec that declares its own `module`.
    pub extends: Option<String>,
    /// The `term` declarations, in the order written (ADR-0029).
    ///
    /// Additive and back-compatible: a spec with no `term` line has none,
    /// and every such spec parses to the document it parsed to before.
    pub terms: Vec<TermDeclaration>,
    /// The `enum` declarations, in the order written (ADR-0029). Empty for
    /// a spec with no `enum` line.
    pub enums: Vec<EnumDeclaration>,
    /// The file lines of every claim, parallel to `claims` by position. A
    /// claim id is no key: the parser accepts one name under two kinds
    /// (`requirement x` and `api requirement x`), and both have the id
    /// `claim_x`. Filled by [`parse_reqspec`]; empty for a document built
    /// with [`ReqSpecDocument::new`] and the `push_*` methods.
    pub claim_spans: Vec<ClaimSpan>,
    /// The `term` blocks as written, in the order written (ADR-0036): the
    /// declaration of each term, and each block of a later text that adds
    /// `attr` lines to it. `terms` holds one entry per term; this holds one
    /// per block. Empty for a spec with no `term` line.
    pub term_blocks: Vec<TermBlock>,
}

/// One `term` line with the `attr` lines that follow it, as written
/// (ADR-0036): the declaration of a term, or a block of a later text that
/// repeats the header and adds attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermBlock {
    pub name: String,
    /// The owner alias the `term` line names.
    pub owner: String,
    /// The definition text between the quotes.
    pub definition: String,
    /// The line of the `term` line in the parsed text.
    pub line: usize,
    /// The line of the last `attr` line of the block; `line` when it has
    /// none.
    pub last_line: usize,
    /// The line of the declaration of the term: `line` for the declaration
    /// itself, an earlier line for an extension.
    pub declared_line: usize,
}

impl TermBlock {
    /// Whether the block adds `attr` lines to a term declared earlier.
    #[must_use]
    pub fn is_extension(&self) -> bool {
        self.declared_line != self.line
    }
}

/// The file lines of one claim, 1-based and inclusive: from its header line
/// (`requirement <name>`, `soft policy <name>`, ...) to its closing `}`.
/// Comments before the header are outside. A claim that the end of the file
/// cuts off before its `}` ends at its last statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimSpan {
    pub line_start: usize,
    pub line_end: usize,
}

/// The type of a term attribute (ADR-0029 section 1): one of the value
/// kinds of [`Value`], or a declared `enum`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributeType {
    Bool,
    Integer,
    Float,
    String,
    List,
    Map,
    /// The name of an `enum` of the spec.
    Enum(String),
}

impl AttributeType {
    /// The names of the value kinds, as an `attr` line spells them.
    pub const VALUE_KINDS: [&'static str; 6] =
        ["Bool", "Integer", "Float", "String", "List", "Map"];

    /// The value kind spelled `name`; `None` for every other word, also for
    /// the name of an enum.
    #[must_use]
    pub fn value_kind(name: &str) -> Option<Self> {
        match name {
            "Bool" => Some(Self::Bool),
            "Integer" => Some(Self::Integer),
            "Float" => Some(Self::Float),
            "String" => Some(Self::String),
            "List" => Some(Self::List),
            "Map" => Some(Self::Map),
            _ => None,
        }
    }

    /// The type name, as the `attr` line writes it.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Bool => "Bool",
            Self::Integer => "Integer",
            Self::Float => "Float",
            Self::String => "String",
            Self::List => "List",
            Self::Map => "Map",
            Self::Enum(name) => name,
        }
    }
}

/// One `attr <name> : <type>[ in <value>, ...]` line of a term.
#[derive(Debug, Clone, PartialEq)]
pub struct TermAttribute {
    pub name: String,
    pub ty: AttributeType,
    /// The allowed values after `in`, in the order written; empty when the
    /// line has no `in`. A rule and a `where` test with `==` or `!=` on the
    /// attribute must name one of them, and they are the closed domain of
    /// the attribute for the solver (ADR-0040).
    pub allowed: Vec<Value>,
    /// The allowed values as the `attr` line wrote them, without the quotes
    /// of a text: one for each value of `allowed`. A whole number outside
    /// the `i64` range is shown from here, because its `Float` value does
    /// not print as written (ADR-0041 section 1).
    pub allowed_written: Vec<String>,
}

/// One `term <Name> owner <person-alias> "<definition>"` declaration with
/// its `attr` lines (ADR-0029).
#[derive(Debug, Clone, PartialEq)]
pub struct TermDeclaration {
    pub name: String,
    /// The alias of the owning `person`, as written.
    pub owner: String,
    pub definition: String,
    /// The attributes, in the order written.
    pub attributes: Vec<TermAttribute>,
}

/// One `enum <Name> = a, b, c` declaration (ADR-0029).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumDeclaration {
    pub name: String,
    /// The values, in the order written, each once.
    pub values: Vec<String>,
}

/// The role a `url(...)` source plays for the claims that cite it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UrlRole {
    Intent,
    Rationale,
    Evidence,
    Constraint,
}

impl UrlRole {
    /// The word of the `role` attribute.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Intent => "intent",
            Self::Rationale => "rationale",
            Self::Evidence => "evidence",
            Self::Constraint => "constraint",
        }
    }

    /// Parse the word of a `role` attribute.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "intent" => Some(Self::Intent),
            "rationale" => Some(Self::Rationale),
            "evidence" => Some(Self::Evidence),
            "constraint" => Some(Self::Constraint),
            _ => None,
        }
    }
}

/// Whether the page a `url(...)` source names is readable by anyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UrlVisibility {
    Public,
    Private,
}

impl UrlVisibility {
    /// The word of the `visibility` attribute.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
        }
    }

    /// Parse the word of a `visibility` attribute.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "public" => Some(Self::Public),
            "private" => Some(Self::Private),
            _ => None,
        }
    }
}

/// The selector attributes written after a `url(...)` call (issue #181).
///
/// Each field is `None` when the attribute is not written. The values are
/// parsed and stored only: nothing is fetched, hashed or verified, and
/// `supersedes` is not matched against any other source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UrlSelector {
    /// `quote_hash "<hash>"`: one of the forms of [`is_quote_hash`].
    pub quote_hash: Option<String>,
    /// `date <YYYY-MM-DD>`, as written.
    pub date: Option<String>,
    /// `role <intent|rationale|evidence|constraint>`.
    pub role: Option<UrlRole>,
    /// `visibility <public|private>`.
    pub visibility: Option<UrlVisibility>,
    /// `stated_by <handle>`.
    pub stated_by: Option<String>,
    /// `supersedes "<hash>"`: same grammar as `quote_hash`; stored only.
    pub supersedes: Option<String>,
}

impl ReqSpecDocument {
    /// Create an empty document for a module.
    pub fn new(module: impl Into<String>) -> Self {
        Self {
            module: module.into(),
            people: Vec::new(),
            artifacts: Vec::new(),
            segments: Vec::new(),
            claims: Vec::new(),
            objectives: Vec::new(),
            contributions: Vec::new(),
            diagnostics: Vec::new(),
            url_sources: BTreeMap::new(),
            hosts: Vec::new(),
            signers: None,
            extends: None,
            terms: Vec::new(),
            enums: Vec::new(),
            claim_spans: Vec::new(),
            term_blocks: Vec::new(),
        }
    }

    /// The selector attributes of the `url(...)` source declared as `alias`,
    /// `None` when `alias` is not a `url(...)` source.
    #[must_use]
    pub fn url_selector(&self, alias: &str) -> Option<&UrlSelector> {
        self.url_sources.get(alias)
    }

    /// Add a person declaration.
    pub fn push_person(&mut self, person: Person) {
        self.people.push(person);
    }

    /// Add an immutable source artifact declaration.
    pub fn push_artifact(&mut self, artifact: SourceArtifact) {
        self.artifacts.push(artifact);
    }

    /// Add a source segment declaration.
    pub fn push_segment(&mut self, segment: SourceSegment) {
        self.segments.push(segment);
    }

    /// Add a claim.
    pub fn push_claim(&mut self, claim: Claim) {
        self.claims.push(claim);
    }

    /// Add a teleological objective.
    pub fn push_objective(&mut self, objective: Objective) {
        self.objectives.push(objective);
    }

    /// Add a teleological contribution edge.
    pub fn push_contribution(&mut self, contribution: Contribution) {
        self.contributions.push(contribution);
    }

    /// Validate every claim in the document, whatever its status.
    pub fn validate(&self) -> Result<(), ValidationError> {
        for claim in &self.claims {
            claim.validate()?;
        }
        Ok(())
    }
}

/// Re-export the profile namespace used by ReqSpec assertions.
pub use hueraki_core::Profile as ReqSpecProfile;

/// Source-mapped parser diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecDiagnostic {
    pub line: usize,
    pub message: String,
}

impl SpecDiagnostic {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for SpecDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for SpecDiagnostic {}

/// The keyword of the format marker of a reqspec file (ADR-0031 section 8).
const REQSPEC_MARKER: &str = "reqspec";

/// The one reqspec format version this parser reads. A file without a
/// marker is this version.
pub const REQSPEC_FORMAT_VERSION: &str = "1";

/// How the diagnostic of an unknown format marker starts, for a reqspec
/// file and for the store.
pub const UNKNOWN_FORMAT_MARKER: &str = "unknown format marker";

/// The format marker of a reqspec text: the line number and the version
/// text of a `reqspec <version>` line, when that line is the first statement
/// of the text (blank lines and `#` comments may come before it). `None`
/// for a text without a marker, which is format 1 (ADR-0031 section 8).
pub fn reqspec_format_marker(input: &str) -> Option<(usize, &str)> {
    let (line_no, line) = input
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .find(|(_, line)| !line.is_empty() && !line.starts_with('#'))?;
    let version = if line == REQSPEC_MARKER {
        ""
    } else {
        let rest = line.strip_prefix(REQSPEC_MARKER)?;
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        rest.trim()
    };
    Some((line_no, version))
}

/// The diagnostic of a reqspec text whose format marker names another
/// version than [`REQSPEC_FORMAT_VERSION`]. `None` for a text without a
/// marker and for one with `reqspec 1`. The caller reports it as an error
/// (exit 2, status `malformed_input`), not as a parse finding.
pub fn unknown_reqspec_format(input: &str) -> Option<SpecDiagnostic> {
    let (line, version) = reqspec_format_marker(input)?;
    if version == REQSPEC_FORMAT_VERSION {
        return None;
    }
    let message = if version.is_empty() {
        format!(
            "{UNKNOWN_FORMAT_MARKER} `{REQSPEC_MARKER}`: the version is missing \
             (this raki reads `{REQSPEC_MARKER} {REQSPEC_FORMAT_VERSION}`)"
        )
    } else {
        format!(
            "{UNKNOWN_FORMAT_MARKER} `{REQSPEC_MARKER} {version}`: unknown version `{version}` \
             (this raki reads `{REQSPEC_MARKER} {REQSPEC_FORMAT_VERSION}`)"
        )
    };
    Some(SpecDiagnostic::new(line, message))
}

/// Parse a ReqSpec source file.
///
/// The text may start with the format marker `reqspec 1`; a text without
/// it is format 1 and parses to the same document, but for `claim_spans`,
/// which holds the lines of the file as it is. A marker with another
/// version is refused with the one diagnostic of
/// [`unknown_reqspec_format`].
pub fn parse_reqspec(input: &str) -> Result<ReqSpecDocument, Vec<SpecDiagnostic>> {
    parse_reqspec_layers(input, &[])
}

/// [`parse_reqspec`] for a text that is several texts joined in a fixed
/// order (ADR-0036 section 1): a spec file followed by the fragment of
/// `raki propose`, or a public file followed by an overlay file. `layers`
/// holds, for each text but the last, the number of the last line of
/// `input` that belongs to it, in rising order. With no entry the whole
/// input is one text.
///
/// A `term` line of a later text that repeats the header of a term of an
/// earlier text and has `attr` lines adds them to that term. Inside one
/// text a second `term` line of one name is refused, as for a file. The
/// `attr` lines of a term end where its text ends.
pub fn parse_reqspec_layers(
    input: &str,
    layers: &[usize],
) -> Result<ReqSpecDocument, Vec<SpecDiagnostic>> {
    if let Some(diagnostic) = unknown_reqspec_format(input) {
        return Err(vec![diagnostic]);
    }
    let mut parser = Parser::new(input);
    parser.layers = layers.to_vec();
    let Some((marker_line, _)) = reqspec_format_marker(input) else {
        return parser.parse();
    };
    // The marker is the first statement and says nothing else: the parser
    // starts at the statement after it, which may be `extends`.
    parser.lines.remove(0);
    let mut document = parser.parse()?;
    // An assertion id names the line of the assertion. With a marker it
    // names the line in the file without the marker line, so that adding
    // `reqspec 1` to a file changes no id. Diagnostics keep the lines of
    // the file as it is.
    for assertion in document
        .claims
        .iter_mut()
        .flat_map(|claim| claim.assertions.iter_mut())
    {
        let line = assertion
            .id
            .as_str()
            .strip_prefix(ASSERTION_ID_PREFIX)
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > marker_line);
        if let Some(id) = line
            .and_then(|line| AssertionId::new(format!("{ASSERTION_ID_PREFIX}{}", line - 1)).ok())
        {
            assertion.id = id;
        }
    }
    Ok(document)
}

/// How the id of an assertion starts; the line number of the assertion
/// follows.
const ASSERTION_ID_PREFIX: &str = "assertion_line_";

#[derive(Debug, Clone)]
struct SourceBinding {
    artifact: SourceArtifact,
    segment: SourceSegment,
}

/// The kinds of top-level declaration whose id may be declared once per spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum DeclarationKind {
    Source,
    Person,
    Priority,
    Term,
    Enum,
}

impl DeclarationKind {
    /// Every kind, in the order [`duplicate_declaration`] tries them.
    const ALL: [Self; 5] = [
        Self::Source,
        Self::Person,
        Self::Priority,
        Self::Term,
        Self::Enum,
    ];
}

impl DeclarationKind {
    /// The keyword of the declaration, as the duplicate diagnostic names it.
    fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Person => "person",
            Self::Priority => "priority",
            Self::Term => "term",
            Self::Enum => "enum",
        }
    }
}

struct Parser<'a> {
    lines: Vec<(usize, &'a str)>,
    idx: usize,
    diagnostics: Vec<SpecDiagnostic>,
    module: Option<String>,
    people: BTreeMap<String, Person>,
    priorities: BTreeMap<String, PriorityRank>,
    sources: BTreeMap<String, SourceBinding>,
    /// File line of the first declaration of each `source` alias, `person`
    /// alias, `priority` label, `term` name and `enum` name, keyed by kind
    /// and id. A later declaration
    /// of the same id of the same kind is a fatal diagnostic (issue #180).
    /// Claim names are not tracked: one name declared twice in a file means
    /// two owners of one claim and stays legal.
    declared: BTreeMap<(DeclarationKind, String), usize>,
    claims: Vec<Claim>,
    /// The file lines of each claim of `claims`, by position.
    claim_spans: Vec<ClaimSpan>,
    /// The `term` blocks read so far, declarations and extensions.
    term_blocks: Vec<TermBlock>,
    /// The last line of each text but the last, when the input is several
    /// texts joined ([`parse_reqspec_layers`]).
    layers: Vec<usize>,
    objectives: Vec<Objective>,
    contributions: Vec<Contribution>,
    /// Non-fatal advisories collected during a successful parse (DEFER-TELEO-16).
    /// Kept separate from `diagnostics` (the fatal channel) so pushing here
    /// never flips the parse to `Err`.
    warnings: Vec<SpecDiagnostic>,
    /// Selector attributes of the `url(...)` sources, by alias (issue #181).
    url_sources: BTreeMap<String, UrlSelector>,
    /// The `hosts` allowlist collected so far.
    hosts: Vec<String>,
    /// The `signers` path and the file line that declared it.
    signers: Option<(usize, String)>,
    /// The module named by an `extends` first statement (issue #184).
    extends: Option<String>,
    /// File line of the first `extends` statement, well-formed or not.
    extends_line: Option<usize>,
    /// The well-formed `intent <claim> source <alias>` statements, in the
    /// order written (issue #186). They are resolved after the whole text
    /// is parsed, so the claim and the source may be declared later.
    intents: Vec<IntentStatement>,
    /// The well-formed `term` declarations, in the order written, with the
    /// lines that declared them (ADR-0029). Owners and attribute types are
    /// resolved after the whole text is parsed.
    terms: Vec<TermDraft>,
    /// The well-formed `enum` declarations, in the order written.
    enums: Vec<EnumDeclaration>,
    /// The names of the `enum` lines that are in error: an attribute of such
    /// a type is not reported as an unknown type as well.
    broken_enums: Vec<String>,
    /// Every `==` / `!=` assertion, bound and `where` test on a `forall`
    /// variable or under a bound subject, for the value checks that run
    /// after the whole text is parsed (ADR-0029 section 4, ADR-0040).
    enum_uses: Vec<EnumUse>,
}

/// A `term` line and its `attr` lines, before the references are resolved.
struct TermDraft {
    line: usize,
    name: String,
    owner: String,
    definition: String,
    attributes: Vec<AttrDraft>,
}

/// One `attr` line of a term, before its type is resolved.
struct AttrDraft {
    line: usize,
    name: String,
    type_name: String,
    /// The text after `in`; `None` when the line has no `in`.
    allowed: Option<String>,
}

/// One `v.<attribute> ==|!= <value>` assertion of a block with
/// `forall v : <block_type>`, or one `<attribute> ==|!= <value>` assertion of
/// a block with `subject <name> : <block_type>` (ADR-0037 section 5); the
/// same for a bound (`<`, `<=`, `>`, `>=`) and for a `==` / `!=` test of a
/// `where` line of the block (ADR-0040 sections 4 and 5).
struct EnumUse {
    /// The line of the rule, or of the `where`.
    line: usize,
    block_type: String,
    attribute: String,
    value: Value,
    /// The value as written, which the messages show for a `Float` and an
    /// `Integer`: `3.50`, `007`.
    written: String,
    /// The operator is a bound: only the kind of the value is checked.
    bound: bool,
}

/// The text of the `expected ...` diagnostic of a malformed `term` line.
const TERM_SHAPE: &str = "expected `term <Name> owner <person-alias> \"<definition>\"`";
/// What follows `duplicate term "<Name>" (first at line N)` for a `term`
/// line of a later text that differs from the declaration (ADR-0036 section
/// 2).
const TERM_OWNER_DIFFERS: &str = ": the owner differs";
const TERM_DEFINITION_DIFFERS: &str = ": the definition differs";
const TERM_OWNER_AND_DEFINITION_DIFFER: &str = ": the owner and the definition differ";
/// The same for a `term` line of a later text that is equal to the
/// declaration and adds no `attr` line.
const TERM_REPEAT_WITHOUT_ATTR: &str = ": the header is repeated without an `attr` line";

/// The text of the `expected ...` diagnostic of a malformed `attr` line.
const ATTR_SHAPE: &str =
    "expected `attr <name> : <type>` or `attr <name> : <type> in <value>[, <value>...]`";
/// The text of the `expected ...` diagnostic of a malformed `enum` line.
const ENUM_SHAPE: &str = "expected `enum <Name> = <value>[, <value>...]`";

/// One `intent <claim-name> source <alias>` statement.
struct IntentStatement {
    line: usize,
    claim: String,
    alias: String,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        let lines = input
            .lines()
            .enumerate()
            .map(|(idx, line)| (idx + 1, line.trim()))
            .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
            .collect();
        Self {
            lines,
            idx: 0,
            diagnostics: Vec::new(),
            module: None,
            people: BTreeMap::new(),
            priorities: BTreeMap::new(),
            sources: BTreeMap::new(),
            declared: BTreeMap::new(),
            claims: Vec::new(),
            claim_spans: Vec::new(),
            term_blocks: Vec::new(),
            layers: Vec::new(),
            objectives: Vec::new(),
            contributions: Vec::new(),
            warnings: Vec::new(),
            url_sources: BTreeMap::new(),
            hosts: Vec::new(),
            signers: None,
            extends: None,
            extends_line: None,
            intents: Vec::new(),
            terms: Vec::new(),
            enums: Vec::new(),
            broken_enums: Vec::new(),
            enum_uses: Vec::new(),
        }
    }

    fn parse(mut self) -> Result<ReqSpecDocument, Vec<SpecDiagnostic>> {
        self.scan();
        self.finish()
    }

    /// Read every top-level statement of the text. References between
    /// statements are resolved in [`Parser::finish`].
    fn scan(&mut self) {
        while let Some((line_no, line)) = self.peek() {
            if line.starts_with("module ") {
                self.parse_module(line_no, line);
                self.idx += 1;
            } else if line.starts_with("person ") {
                self.parse_person();
            } else if line.starts_with("priority ") {
                self.parse_priority(line_no, line);
                self.idx += 1;
            } else if line.starts_with("source ") {
                self.parse_source(line_no, line);
                self.idx += 1;
            } else if line.starts_with("objective ") {
                self.parse_objective(line_no, line);
                self.idx += 1;
            } else if line.starts_with("contribution ") {
                self.parse_contribution(line_no, line);
                self.idx += 1;
            } else if line == "hosts" || line.starts_with("hosts ") {
                self.parse_hosts(line_no, line);
                self.idx += 1;
            } else if line == "signers" || line.starts_with("signers ") {
                self.parse_signers(line_no, line);
                self.idx += 1;
            } else if line == "extends" || line.starts_with("extends ") {
                self.parse_extends(line_no, line);
                self.idx += 1;
            } else if line == "intent" || line.starts_with("intent ") {
                self.parse_intent(line_no, line);
                self.idx += 1;
            } else if line == "term" || line.starts_with("term ") {
                self.parse_term();
            } else if line == "enum" || line.starts_with("enum ") {
                self.parse_enum(line_no, line);
                self.idx += 1;
            } else if line == "attr" || line.starts_with("attr ") {
                self.error(line_no, "`attr` line outside a term");
                self.idx += 1;
            } else if is_claim_header(line) {
                self.parse_claim();
            } else if line == REQSPEC_MARKER
                || line
                    .strip_prefix(REQSPEC_MARKER)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
            {
                self.error(
                    line_no,
                    format!("the format marker `{line}` must be the first statement of the file"),
                );
                self.idx += 1;
            } else {
                self.error(line_no, format!("unexpected top-level statement: {line}"));
                self.idx += 1;
            }
        }
    }

    fn finish(mut self) -> Result<ReqSpecDocument, Vec<SpecDiagnostic>> {
        self.resolve_intents();
        let terms = self.resolve_terms();
        self.check_enum_values(&terms);

        // A spec that starts with `extends` has the module it names; a
        // malformed `extends` already has its own diagnostic.
        if self.module.is_none() && self.extends_line.is_none() {
            self.error(1, "missing `module <name>` declaration");
        }
        let extends = self.extends.take();
        if self.module.is_none() {
            self.module.clone_from(&extends);
        }

        if !self.diagnostics.is_empty() {
            return Err(self.diagnostics);
        }

        let mut document =
            ReqSpecDocument::new(self.module.unwrap_or_else(|| "unknown".to_owned()));
        for (_, person) in self.people {
            document.push_person(person);
        }
        for (_, source) in self.sources {
            document.push_artifact(source.artifact);
            document.push_segment(source.segment);
        }
        for claim in self.claims {
            document.push_claim(claim);
        }
        for objective in self.objectives {
            document.push_objective(objective);
        }
        for contribution in self.contributions {
            document.push_contribution(contribution);
        }
        // Carry non-fatal advisories (e.g. DEFER-TELEO-16 duplicate objective
        // ids) onto the successfully-parsed document.
        document.diagnostics = self.warnings;
        document.url_sources = self.url_sources;
        document.hosts = self.hosts;
        document.signers = self.signers.map(|(_, path)| path);
        document.extends = extends;
        document.terms = terms;
        document.enums = self.enums;
        document.claim_spans = self.claim_spans;
        document.term_blocks = self.term_blocks;
        if let Err(err) = document.validate() {
            return Err(vec![SpecDiagnostic::new(1, err.to_string())]);
        }
        Ok(document)
    }

    fn peek(&self) -> Option<(usize, &'a str)> {
        self.lines.get(self.idx).copied()
    }

    fn advance(&mut self) -> Option<(usize, &'a str)> {
        let current = self.peek();
        if current.is_some() {
            self.idx += 1;
        }
        current
    }

    fn error(&mut self, line: usize, message: impl Into<String>) {
        self.diagnostics.push(SpecDiagnostic::new(line, message));
    }

    /// Record the declaration of `id` as a `kind` on `line`. Returns `true`
    /// for the first declaration. A later one adds the fatal diagnostic
    /// `duplicate <kind> "<id>" (first at line N)` on its own line and returns
    /// `false`: the caller keeps the first binding, so a repeated id never
    /// shadows the earlier declaration. The rule is per kind: one identifier
    /// may be a person alias and a source alias.
    fn declare(&mut self, kind: DeclarationKind, id: &str, line: usize) -> bool {
        match self.declared.get(&(kind, id.to_owned())) {
            Some(&first) => {
                self.error(
                    line,
                    duplicate_declaration_message(kind.as_str(), id, first),
                );
                false
            }
            None => {
                self.declared.insert((kind, id.to_owned()), line);
                true
            }
        }
    }

    fn parse_module(&mut self, line_no: usize, line: &str) {
        let name = line.trim_start_matches("module ").trim();
        if name.is_empty() {
            self.error(line_no, "module name must not be empty");
            return;
        }
        if let Some(first) = self.extends_line {
            self.error(
                line_no,
                format!(
                    "`module` is not allowed in a spec that starts with `extends` (line {first})"
                ),
            );
            return;
        }
        if self.module.replace(name.to_owned()).is_some() {
            self.error(line_no, "duplicate module declaration");
        }
    }

    /// `extends "<module>"` (issue #184): the first statement of a spec
    /// that adds to the module of another file and declares none itself.
    fn parse_extends(&mut self, line_no: usize, line: &str) {
        if let Some(first) = self.extends_line {
            self.error(
                line_no,
                format!("duplicate extends (first at line {first})"),
            );
            return;
        }
        if self.idx != 0 {
            self.error(line_no, "`extends` must be the first statement of the spec");
            return;
        }
        self.extends_line = Some(line_no);
        let name = line
            .strip_prefix("extends")
            .map(str::trim)
            .and_then(|rest| rest.strip_prefix('"'))
            .and_then(|rest| rest.strip_suffix('"'))
            .filter(|name| !name.trim().is_empty() && !name.contains('"'));
        match name {
            Some(name) => self.extends = Some(name.to_owned()),
            None => self.error(
                line_no,
                format!("expected `extends \"<module>\"`, got: {line}"),
            ),
        }
    }

    /// `intent <claim-name> source <alias>` (issue #186, ADR-0020 section
    /// 6): a top-level statement of a spec that starts with `extends`. It
    /// adds a source to a claim without restating the claim. Only the shape
    /// is checked here; [`Parser::resolve_intents`] binds the names.
    fn parse_intent(&mut self, line_no: usize, line: &str) {
        if self.extends_line.is_none() {
            self.error(
                line_no,
                "`intent` is allowed only in a spec that starts with `extends`",
            );
            return;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        match tokens.as_slice() {
            ["intent", claim, "source", alias] => self.intents.push(IntentStatement {
                line: line_no,
                claim: (*claim).to_owned(),
                alias: (*alias).to_owned(),
            }),
            _ => self.error(
                line_no,
                format!("expected `intent <claim> source <alias>`, got: {line}"),
            ),
        }
    }

    /// Bind every `intent` statement once the whole text is parsed: the
    /// source `<alias>` is added to the sources of each claim named
    /// `<claim-name>` and of its assertions, as a `source` line of the
    /// claim header does. A statement that cannot be bound is a diagnostic
    /// on its own line and changes no claim.
    fn resolve_intents(&mut self) {
        let intents = std::mem::take(&mut self.intents);
        let mut seen: BTreeMap<(String, String), usize> = BTreeMap::new();
        for intent in intents {
            let IntentStatement { line, claim, alias } = intent;
            if let Some(&first) = seen.get(&(claim.clone(), alias.clone())) {
                self.error(
                    line,
                    format!("duplicate intent {claim:?} source {alias:?} (first at line {first})"),
                );
                continue;
            }
            seen.insert((claim.clone(), alias.clone()), line);
            let claim_id = format!("claim_{claim}");
            let known_claim = self.claims.iter().any(|c| c.id.as_str() == claim_id);
            if !known_claim {
                self.error(line, format!("intent: unknown claim {claim:?}"));
            }
            let Some(source) = self.sources.get(&alias) else {
                self.error(line, format!("intent: unknown source alias {alias:?}"));
                continue;
            };
            if !known_claim {
                continue;
            }
            let span = SourceSpan::new(source.artifact.id.clone(), source.segment.id.clone());
            let cited = self
                .claims
                .iter()
                .filter(|c| c.id.as_str() == claim_id)
                .any(|c| c.source_spans.contains(&span));
            if cited {
                self.error(
                    line,
                    format!("intent: claim {claim:?} already cites source {alias:?}"),
                );
                continue;
            }
            for target in self.claims.iter_mut().filter(|c| c.id.as_str() == claim_id) {
                target.add_source_span(span.clone());
                for assertion in &mut target.assertions {
                    assertion.add_source_span(span.clone());
                }
            }
        }
    }

    /// The number of the text a line belongs to: 0 for the first text, one
    /// more for each entry of `layers` the line lies after.
    fn layer(&self, line: usize) -> usize {
        self.layers.iter().filter(|last| line > **last).count()
    }

    /// `term <Name> owner <person-alias> "<definition>"` and the `attr`
    /// lines that follow it (ADR-0029 section 1). The `attr` lines are
    /// always consumed, so a term whose own line is in error costs no
    /// `outside a term` diagnostic.
    ///
    /// A `term` line of a later text that repeats the header of a term of
    /// an earlier text adds its `attr` lines to that term (ADR-0036 section
    /// 1). The `attr` lines of a block end where its text ends, so the
    /// first lines of a later text are never read into a term of an earlier
    /// one.
    fn parse_term(&mut self) {
        let Some((line_no, line)) = self.advance() else {
            return;
        };
        let layer = self.layer(line_no);
        // The header, and for an extension the place of the term it adds to
        // in `terms`.
        let header = match parse_term_header(line) {
            Ok((name, owner, definition)) => self
                .term_header(layer, line_no, name, owner, definition)
                .map(|extends| (name, owner, definition, extends)),
            Err(message) => {
                self.error(line_no, message);
                None
            }
        };
        let extends = header.and_then(|(_, _, _, extends)| extends);
        let mut attributes: Vec<AttrDraft> = Vec::new();
        let mut last_line = line_no;
        while let Some((attr_line, line)) = self.peek() {
            if line != "attr" && !line.starts_with("attr ") {
                break;
            }
            if self.layer(attr_line) != layer {
                break;
            }
            self.idx += 1;
            last_line = attr_line;
            let Some((name, type_name, allowed)) = parse_attr_line(line) else {
                self.error(attr_line, ATTR_SHAPE);
                continue;
            };
            let Some((term, _, _, _)) = header else {
                continue;
            };
            let known = extends
                .and_then(|index| self.terms.get(index))
                .into_iter()
                .flat_map(|draft| draft.attributes.iter())
                .chain(attributes.iter())
                .find(|attr| attr.name == name)
                .map(|attr| attr.line);
            if let Some(first) = known {
                let message = if extends.is_some() {
                    duplicate_term_attribute_message(name, term, first)
                } else {
                    format!("duplicate attr {name:?} in term {term:?} (first at line {first})")
                };
                self.error(attr_line, message);
                continue;
            }
            attributes.push(AttrDraft {
                line: attr_line,
                name: name.to_owned(),
                type_name: type_name.to_owned(),
                allowed: allowed.map(str::to_owned),
            });
        }
        let Some((name, owner, definition, extends)) = header else {
            return;
        };
        let declared_line = match extends {
            None => {
                self.terms.push(TermDraft {
                    line: line_no,
                    name: name.to_owned(),
                    owner: owner.to_owned(),
                    definition: definition.to_owned(),
                    attributes,
                });
                line_no
            }
            Some(index) => {
                let declared_line = self.terms[index].line;
                if last_line == line_no {
                    self.error(
                        line_no,
                        format!(
                            "{}{TERM_REPEAT_WITHOUT_ATTR}",
                            duplicate_declaration_message("term", name, declared_line)
                        ),
                    );
                    return;
                }
                self.terms[index].attributes.append(&mut attributes);
                declared_line
            }
        };
        self.term_blocks.push(TermBlock {
            name: name.to_owned(),
            owner: owner.to_owned(),
            definition: definition.to_owned(),
            line: line_no,
            last_line,
            declared_line,
        });
    }

    /// Judge a well-formed `term` line of text number `layer`. `Some(None)`
    /// for the declaration of a new term, `Some(Some(index))` for a line
    /// that extends the term at `index` of `terms`, and `None`, with the
    /// diagnostic added, for a line that is refused: a second block of the
    /// name in one text, or a header of a later text that differs from the
    /// declaration in owner or definition (ADR-0036 section 2).
    fn term_header(
        &mut self,
        layer: usize,
        line_no: usize,
        name: &str,
        owner: &str,
        definition: &str,
    ) -> Option<Option<usize>> {
        let in_this_text = self
            .term_blocks
            .iter()
            .find(|block| block.name == name && self.layer(block.line) == layer)
            .map(|block| block.line);
        if let Some(first) = in_this_text {
            // A second block of the name in one text: the rule of every
            // declaration id, also when the two headers are equal.
            self.error(line_no, duplicate_declaration_message("term", name, first));
            return None;
        }
        let Some(index) = self.terms.iter().position(|draft| draft.name == name) else {
            return self
                .declare(DeclarationKind::Term, name, line_no)
                .then_some(None);
        };
        let draft = &self.terms[index];
        let detail = match (draft.owner == owner, draft.definition == definition) {
            (true, true) => return Some(Some(index)),
            (false, true) => TERM_OWNER_DIFFERS,
            (true, false) => TERM_DEFINITION_DIFFERS,
            (false, false) => TERM_OWNER_AND_DEFINITION_DIFFER,
        };
        let first = draft.line;
        self.error(
            line_no,
            format!(
                "{}{detail}",
                duplicate_declaration_message("term", name, first)
            ),
        );
        None
    }

    /// `enum <Name> = a, b, c` (ADR-0029 section 1). One line gives at most
    /// one diagnostic.
    fn parse_enum(&mut self, line_no: usize, line: &str) {
        let parsed = line
            .strip_prefix("enum")
            .and_then(|rest| rest.split_once('='))
            .map(|(name, values)| (name.trim(), values.trim()))
            .filter(|(name, _)| is_declaration_name(name));
        let Some((name, values)) = parsed else {
            self.error(line_no, ENUM_SHAPE);
            return;
        };
        if AttributeType::value_kind(name).is_some() {
            self.error(
                line_no,
                format!("enum name {name:?} is the name of a value kind"),
            );
            return;
        }
        if !self.declare(DeclarationKind::Enum, name, line_no) {
            return;
        }
        match parse_enum_values(name, values) {
            Ok(values) => self.enums.push(EnumDeclaration {
                name: name.to_owned(),
                values,
            }),
            Err(message) => {
                self.broken_enums.push(name.to_owned());
                self.error(line_no, message);
            }
        }
    }

    /// Resolve the owner and the attribute types of every term, after the
    /// whole text is parsed: the `person` and the `enum` a term names may be
    /// declared after it (ADR-0029 section 2). A reference that cannot be
    /// resolved is a diagnostic on the line that wrote it.
    fn resolve_terms(&mut self) -> Vec<TermDeclaration> {
        let drafts = std::mem::take(&mut self.terms);
        let mut terms = Vec::with_capacity(drafts.len());
        for draft in drafts {
            let person = (DeclarationKind::Person, draft.owner.clone());
            if !self.declared.contains_key(&person) {
                self.error(
                    draft.line,
                    format!(
                        "unknown owner alias {:?} of term {:?}",
                        draft.owner, draft.name
                    ),
                );
            }
            let mut attributes = Vec::with_capacity(draft.attributes.len());
            for attr in draft.attributes {
                if self.broken_enums.contains(&attr.type_name) {
                    continue;
                }
                match resolve_attr(&draft.name, &attr, &self.enums) {
                    Ok(attribute) => attributes.push(attribute),
                    Err(message) => self.error(attr.line, message),
                }
            }
            terms.push(TermDeclaration {
                name: draft.name,
                owner: draft.owner,
                definition: draft.definition,
                attributes,
            });
        }
        terms
    }

    /// The value checks of a rule and of a `where` test on a declared
    /// attribute: the attribute of the term that the `forall` type of the
    /// block, or the type of its bound subject, names. In this order, and
    /// the first one that fails gives the error (ADR-0040 section 5):
    ///
    /// 1. ADR-0029 section 4 and ADR-0037 section 5: with `==` / `!=` on an
    ///    enum-typed attribute the value is a value of the enum;
    /// 2. on a `Bool` or an `Integer` attribute the value is of that kind,
    ///    as [`value_of_type`] reads it, the one reading that the `in` list
    ///    of the `attr` line goes through too (ADR-0041 section 1);
    /// 3. with `==` / `!=` on an attribute with an `in` list the value is
    ///    one of the allowed values.
    ///
    /// Every other rule and test is not checked.
    fn check_enum_values(&mut self, terms: &[TermDeclaration]) {
        let uses = std::mem::take(&mut self.enum_uses);
        if terms.is_empty() {
            return;
        }
        for used in uses {
            let term_name = used
                .block_type
                .rsplit_once('.')
                .map_or(used.block_type.as_str(), |(_, last)| last);
            let Some(term) = terms.iter().find(|term| term.name == term_name) else {
                continue;
            };
            let Some(attr) = term
                .attributes
                .iter()
                .find(|attr| attr.name == used.attribute)
            else {
                continue;
            };
            let written = match &used.value {
                // As it was written: `3.0`, not `3`, `3.50`, not `3.5`, and
                // `007`, not `7`.
                Value::Float(_) | Value::Integer(_) => used.written.clone(),
                value => shown_value(value),
            };
            let here = format!(
                "value {written:?} of attribute \"{}.{}\"",
                term.name, used.attribute
            );
            let declared = match &attr.ty {
                AttributeType::Enum(name) => self.enums.iter().find(|e| &e.name == name),
                _ => None,
            };
            if let (Some(declared), false) = (declared, used.bound) {
                let in_enum =
                    matches!(&used.value, Value::String(text) if declared.values.contains(text));
                if !in_enum {
                    let hint = match nearest_enum_value(&written, &declared.values) {
                        Some(near) => format!("; did you mean {near:?}?"),
                        None => format!(" (allowed: {})", declared.values.join(", ")),
                    };
                    self.error(
                        used.line,
                        format!("{here} is not in enum {:?}{hint}", declared.name),
                    );
                    continue;
                }
            }
            let read = value_of_type(&attr.ty, used.value.clone(), &written);
            if matches!(attr.ty, AttributeType::Bool | AttributeType::Integer) && read.is_none() {
                let hint = match &used.value {
                    // Only a quoted text gives a `String` that reads as a
                    // number or a boolean.
                    Value::String(text)
                        if value_of_type(&attr.ty, parse_value(text), text).is_some() =>
                    {
                        format!("a quoted value is a String; write {text}")
                    }
                    _ if attr.ty == AttributeType::Bool => "expected true or false".to_owned(),
                    _ => "expected a whole number".to_owned(),
                };
                self.error(
                    used.line,
                    format!("{here} is not of type {} ({hint})", attr.ty.name()),
                );
                continue;
            }
            if used.bound || attr.allowed.is_empty() {
                continue;
            }
            if !read.is_some_and(|value| is_allowed(&attr.allowed, &value)) {
                let allowed: Vec<String> = attr
                    .allowed
                    .iter()
                    .enumerate()
                    .map(|(index, value)| {
                        // A whole number outside the `i64` range is a
                        // `Float` here, which prints rounded.
                        match (&attr.ty, value, attr.allowed_written.get(index)) {
                            (AttributeType::Integer, Value::Float(_), Some(text)) => text.clone(),
                            _ => shown_value(value),
                        }
                    })
                    .collect();
                self.error(
                    used.line,
                    format!(
                        "{here} is not an allowed value (allowed: {})",
                        allowed.join(", ")
                    ),
                );
            }
        }
    }

    fn parse_person(&mut self) {
        let Some((line_no, header)) = self.advance() else {
            return;
        };
        let Some(alias) = header
            .strip_prefix("person ")
            .and_then(|s| s.strip_suffix('{'))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            self.error(line_no, "expected `person <alias> {`");
            return;
        };

        let mut fields = BTreeMap::new();
        while let Some((field_line, line)) = self.advance() {
            if line == "}" {
                break;
            }
            match parse_assignment(line) {
                Some((key, value)) => {
                    fields.insert(key.to_owned(), value.to_owned());
                }
                None => self.error(field_line, format!("invalid person field: {line}")),
            }
        }

        // The body is consumed first so a repeated person costs one
        // diagnostic, on its header line, and the parse resumes after `}`.
        if !self.declare(DeclarationKind::Person, alias, line_no) {
            return;
        }

        let Some(email) = fields.get("email").cloned() else {
            self.error(line_no, format!("person {alias} must declare `email`"));
            return;
        };

        let id = match PersonId::new(format!("person_{alias}")) {
            Ok(id) => id,
            Err(err) => {
                self.error(line_no, err.to_string());
                return;
            }
        };
        match Person::new(id, email) {
            Ok(mut person) => {
                if let Some(display_name) = fields.get("display_name") {
                    person.display_name = Some(display_name.clone());
                }
                if let Some(team) = fields.get("team") {
                    person.team = Some(team.clone());
                }
                self.people.insert(alias.to_owned(), person);
            }
            Err(err) => self.error(line_no, err.to_string()),
        }
    }

    fn parse_priority(&mut self, line_no: usize, line: &str) {
        let Some((label, rank_text)) = line
            .strip_prefix("priority ")
            .and_then(|s| s.split_once('='))
            .map(|(label, rank)| (label.trim(), rank.trim()))
        else {
            self.error(line_no, "expected `priority Pn = n`");
            return;
        };
        if !self.declare(DeclarationKind::Priority, label, line_no) {
            return;
        }

        let Ok(rank) = rank_text.parse::<u8>() else {
            self.error(
                line_no,
                format!("priority rank must be numeric, got {rank_text:?}"),
            );
            return;
        };
        let Some(priority) = PriorityRank::new(rank) else {
            self.error(line_no, "priority rank must be in 0..3");
            return;
        };
        if priority.label() != label {
            self.error(
                line_no,
                format!(
                    "priority label {label:?} does not match rank {}",
                    priority.rank()
                ),
            );
            return;
        }
        self.priorities.insert(label.to_owned(), priority);
    }

    fn parse_source(&mut self, line_no: usize, line: &str) {
        let Some((alias, rhs)) = line
            .strip_prefix("source ")
            .and_then(|s| s.split_once('='))
            .map(|(alias, rhs)| (alias.trim(), rhs.trim()))
        else {
            self.error(line_no, "expected `source <alias> = <kind>(...) <locator>`");
            return;
        };
        if !self.declare(DeclarationKind::Source, alias, line_no) {
            return;
        }

        // Overrides populated only by the `code(...)` branch (W2). Other
        // branches leave them `None`, preserving prior behaviour exactly.
        let mut hash_override: Option<String> = None;
        let mut version_override: Option<u64> = None;
        // Set when a `code(...)` source has a malformed `version` clause, so the
        // failure diagnostic below can name the offending token precisely.
        let mut version_error: Option<String> = None;
        // Set only by the `url(...)` branch (issue #181).
        let mut url_selector: Option<UrlSelector> = None;
        let parsed = if rhs.starts_with("url(") {
            // A `url(...)` source reports its own diagnostics: a bad URL or
            // attribute never falls through to `unsupported source declaration`.
            match parse_url_source(rhs) {
                Ok((url, selector)) => {
                    url_selector = Some(selector);
                    Some((SourceOriginKind::Issue, url, SourceLocator::WholeArtifact))
                }
                Err(message) => {
                    self.error(line_no, format!("source `{alias}`: {message}"));
                    return;
                }
            }
        } else if rhs.starts_with("markdown(") {
            // ADR-0013 section 3: an optional trailing `hash "<16 hex>"` pins
            // the source to the digest of the lines it cites. The clause is
            // split off first, so the locator parse below sees what it saw
            // before the clause existed.
            let (rhs, pin) = match split_markdown_pin(rhs) {
                Ok(split) => split,
                Err(found) => {
                    self.error(
                        line_no,
                        format!(
                            "source `{alias}`: `hash` must be followed by 16 lowercase hex digits in double quotes, got {found:?}"
                        ),
                    );
                    return;
                }
            };
            hash_override = pin;
            parse_call_arg(rhs, "markdown").and_then(|path| {
                parse_lines_locator(rhs).map(|(start, end)| {
                    (
                        SourceOriginKind::Markdown,
                        path,
                        SourceLocator::Markdown {
                            heading_path: Vec::new(),
                            line_start: start,
                            line_end: end,
                        },
                    )
                })
            })
        } else if rhs.starts_with("pdf(") {
            parse_call_arg(rhs, "pdf").and_then(|path| {
                parse_page_locator(rhs).map(|page| {
                    (
                        SourceOriginKind::Pdf,
                        path,
                        SourceLocator::Pdf { page, block: None },
                    )
                })
            })
        } else if rhs.starts_with("openapi(") {
            parse_call_arg(rhs, "openapi").map(|path| {
                (
                    SourceOriginKind::OpenApi,
                    path,
                    SourceLocator::WholeArtifact,
                )
            })
        } else if rhs.starts_with("code(") {
            // Labeled block: the `code(...)` form chains three fallible parses
            // (path, hash, version) that must all succeed to yield a source.
            // `break 'code None` lets any one failure bail to the single `None`
            // outcome without nesting or a helper fn, while still running the
            // shared `Some(...)` construction once on the success path.
            'code: {
                let Some(path) = parse_call_arg(rhs, "code") else {
                    break 'code None;
                };
                let Some(hash) = parse_quoted_after(rhs, "hash") else {
                    break 'code None;
                };
                let version = match parse_u64_after(rhs, "version") {
                    None => 1,
                    Some(Ok(n)) => n,
                    Some(Err(token)) => {
                        // Surface the offending `version` token instead of the
                        // generic fallback below, so the author sees exactly
                        // what failed to parse as a u64.
                        version_error = Some(token);
                        break 'code None;
                    }
                };
                hash_override = Some(hash);
                version_override = Some(version);
                Some((SourceOriginKind::Code, path, SourceLocator::WholeArtifact))
            }
        } else {
            None
        };

        let Some((origin_kind, uri, locator)) = parsed else {
            match version_error {
                Some(token) if token.is_empty() => self.error(
                    line_no,
                    format!("source `{alias}`: `version` clause is missing its u64 value"),
                ),
                Some(token) => self.error(
                    line_no,
                    format!("source `{alias}`: `version` value {token:?} is not a u64"),
                ),
                None => self.error(line_no, format!("unsupported source declaration: {rhs}")),
            }
            return;
        };

        let artifact_id = match ArtifactId::new(format!("artifact_{alias}")) {
            Ok(id) => id,
            Err(err) => {
                self.error(line_no, err.to_string());
                return;
            }
        };
        let segment_id = match hueraki_core::SegmentId::new(format!("segment_{alias}")) {
            Ok(id) => id,
            Err(err) => {
                self.error(line_no, err.to_string());
                return;
            }
        };
        let content_hash =
            hash_override.unwrap_or_else(|| format!("decl:{:016x}", fnv1a64(line.as_bytes())));
        let mut artifact =
            match SourceArtifact::new(artifact_id.clone(), origin_kind, uri, content_hash) {
                Ok(artifact) => artifact,
                Err(err) => {
                    self.error(line_no, err.to_string());
                    return;
                }
            };
        if let Some(version) = version_override {
            artifact.version = version;
        }
        let segment = match SourceSegment::new(segment_id, artifact_id, locator) {
            Ok(segment) => segment,
            Err(err) => {
                self.error(line_no, err.to_string());
                return;
            }
        };
        self.sources
            .insert(alias.to_owned(), SourceBinding { artifact, segment });
        if let Some(selector) = url_selector {
            self.url_sources.insert(alias.to_owned(), selector);
        }
    }

    /// Parse a `hosts <host>[, <host>...]` line (issue #181): the allowlist
    /// of hosts. Several lines add up and a host is kept once. The list is
    /// only stored: no `url(...)` source is compared with it here.
    fn parse_hosts(&mut self, line_no: usize, line: &str) {
        let list = line.strip_prefix("hosts").unwrap_or("").trim();
        if list.is_empty() {
            self.error(line_no, "expected `hosts <host>[, <host>...]`, got no host");
            return;
        }
        let mut hosts = Vec::new();
        for entry in list.split(',') {
            let host = entry.trim();
            if host.is_empty() {
                self.error(line_no, "hosts: empty entry in the host list");
                return;
            }
            if host.contains(char::is_whitespace) {
                self.error(
                    line_no,
                    format!("hosts: entry {host:?} contains whitespace (separate hosts with `,`)"),
                );
                return;
            }
            hosts.push(host.to_owned());
        }
        for host in hosts {
            if !self.hosts.contains(&host) {
                self.hosts.push(host);
            }
        }
    }

    /// Parse a `signers "<path>"` line (issue #181), at most one per spec.
    /// The path is only stored: the parser opens no file.
    fn parse_signers(&mut self, line_no: usize, line: &str) {
        if let Some((first, _)) = &self.signers {
            let first = *first;
            self.error(
                line_no,
                format!("duplicate signers (first at line {first})"),
            );
            return;
        }
        let value = line.strip_prefix("signers").unwrap_or("").trim();
        let path = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .filter(|path| !path.is_empty() && !path.contains('"'));
        match path {
            Some(path) => self.signers = Some((line_no, path.to_owned())),
            None => self.error(
                line_no,
                format!("expected `signers \"<path>\"` with a non-empty path, got {value:?}"),
            ),
        }
    }

    /// Parse an `objective` record (DEFER-TELEO-10), line-oriented and
    /// consistent with the existing single-line record style (`priority`,
    /// `source`):
    ///
    /// ```text
    /// objective <id> <minimize|maximize> [weight <f64>] [parent <objective-id>]
    /// ```
    ///
    /// Absent `weight` ⇒ [`AxisWeight`] default (1.0); absent `parent` ⇒
    /// `None`. The bare `<id>` and `<parent>` tokens are namespaced to
    /// `objective_<id>` before [`ObjectiveId::new`], mirroring the bare-in /
    /// prefix-out convention used elsewhere (`owner alice` ⇒ `person_alice`,
    /// claim `<name>` ⇒ `claim_<name>`). The same transform is applied to a
    /// contribution's `to-objective-id` so the two cross-reference. Every
    /// fallible step emits a [`SpecDiagnostic`] — this never panics.
    fn parse_objective(&mut self, line_no: usize, line: &str) {
        let rest = line.trim_start_matches("objective ").trim();
        let mut tokens = rest.split_whitespace();

        let Some(id) = tokens.next() else {
            self.error(line_no, "expected `objective <id> <minimize|maximize>`");
            return;
        };
        let Some(direction_tok) = tokens.next() else {
            self.error(
                line_no,
                format!("objective {id:?} requires a direction (minimize|maximize)"),
            );
            return;
        };
        let direction = match direction_tok {
            "minimize" => Direction::Minimize,
            "maximize" => Direction::Maximize,
            other => {
                self.error(
                    line_no,
                    format!(
                        "objective {id:?} has unknown direction {other:?} (expected minimize|maximize)"
                    ),
                );
                return;
            }
        };

        // Optional `weight <f64>` and/or `parent <objective-id>` tail, in any
        // order. Absent ⇒ AxisWeight default / parent None.
        let mut weight: Option<AxisWeight> = None;
        let mut parent: Option<ObjectiveId> = None;
        while let Some(kw) = tokens.next() {
            match kw {
                "weight" => {
                    let Some(value) = tokens.next() else {
                        self.error(
                            line_no,
                            format!("objective {id:?} `weight` requires an f64 value"),
                        );
                        return;
                    };
                    let Ok(parsed) = value.parse::<f64>() else {
                        self.error(
                            line_no,
                            format!("objective {id:?} weight {value:?} is not a number"),
                        );
                        return;
                    };
                    match AxisWeight::new(parsed) {
                        Ok(aw) => weight = Some(aw),
                        Err(err) => {
                            self.error(
                                line_no,
                                format!("objective {id:?} invalid weight {value:?}: {err}"),
                            );
                            return;
                        }
                    }
                }
                "parent" => {
                    let Some(p) = tokens.next() else {
                        self.error(
                            line_no,
                            format!("objective {id:?} `parent` requires an objective id"),
                        );
                        return;
                    };
                    match ObjectiveId::new(format!("objective_{p}")) {
                        Ok(pid) => parent = Some(pid),
                        Err(err) => {
                            self.error(
                                line_no,
                                format!("objective {id:?} invalid parent {p:?}: {err}"),
                            );
                            return;
                        }
                    }
                }
                other => {
                    self.error(
                        line_no,
                        format!(
                            "objective {id:?} has unknown attribute {other:?} (expected weight|parent)"
                        ),
                    );
                    return;
                }
            }
        }

        let oid = match ObjectiveId::new(format!("objective_{id}")) {
            Ok(oid) => oid,
            Err(err) => {
                self.error(line_no, format!("invalid objective id {id:?}: {err}"));
                return;
            }
        };
        // DEFER-TELEO-16: reject a second `objective <id>` with an id that was
        // already declared earlier in the same document. Recovery is
        // KEEP-FIRST + non-fatal diagnose: the first declaration wins and stays
        // in `objectives` (so `doc.objectives` carries no duplicate ids), the
        // redundant one is skipped, and a `SpecDiagnostic` is pushed onto the
        // non-fatal `warnings` channel rather than `diagnostics`. This keeps a
        // previously-buggy-but-accepted spec parsing (back-compat) while
        // surfacing the redundancy. The advisory is observable on the returned
        // document via `ReqSpecDocument::diagnostics`.
        if self.objectives.iter().any(|existing| existing.id == oid) {
            self.warnings.push(SpecDiagnostic::new(
                line_no,
                format!("duplicate objective id {id:?} (keeping the first declaration)"),
            ));
            return;
        }
        let mut objective = match Objective::new(oid, id, direction) {
            Ok(objective) => objective,
            Err(err) => {
                self.error(line_no, format!("invalid objective {id:?}: {err}"));
                return;
            }
        };
        if let Some(w) = weight {
            objective = objective.with_weight(w);
        }
        if let Some(p) = parent {
            objective = objective.with_parent(p);
        }
        self.objectives.push(objective);
    }

    /// Parse a `contribution` record (DEFER-TELEO-10):
    ///
    /// ```text
    /// contribution <from-claim-id> <make|help|hurt|break> <to-objective-id> [when <claim-id>=<Status> ...]
    /// ```
    ///
    /// The optional `when` predicates form a [`Guard`]; absent ⇒ `guard: None`
    /// (the edge is always active). The bare `<from-claim-id>` (and any
    /// `when <claim-id>`) are namespaced to `claim_<id>` to match how declared
    /// claims are stored; `<to-objective-id>` is namespaced to
    /// `objective_<id>` to match [`parse_objective`].
    ///
    /// Cross-reference validation (does the referenced objective / claim
    /// actually exist?) is intentionally NOT performed here: per
    /// DEFER-TELEO-10, forward/unknown references are allowed at parse time
    /// and the CLI/core layer decides activeness. Only the id *syntax*, the
    /// force token, and the `when` predicate shape are validated — each failure
    /// is a [`SpecDiagnostic`], never a panic.
    fn parse_contribution(&mut self, line_no: usize, line: &str) {
        let rest = line.trim_start_matches("contribution ").trim();
        let mut tokens = rest.split_whitespace();

        let Some(from_id) = tokens.next() else {
            self.error(
                line_no,
                "expected `contribution <from-claim-id> <make|help|hurt|break> <to-objective-id>`",
            );
            return;
        };
        let Some(force_tok) = tokens.next() else {
            self.error(
                line_no,
                format!("contribution from {from_id:?} requires a force (make|help|hurt|break)"),
            );
            return;
        };
        let force = match force_tok {
            "make" => ContribForce::Make,
            "help" => ContribForce::Help,
            "hurt" => ContribForce::Hurt,
            "break" => ContribForce::Break,
            other => {
                self.error(
                    line_no,
                    format!(
                        "contribution from {from_id:?} has unknown force {other:?} (expected make|help|hurt|break)"
                    ),
                );
                return;
            }
        };
        let Some(to_id) = tokens.next() else {
            self.error(
                line_no,
                format!("contribution from {from_id:?} requires a target objective id"),
            );
            return;
        };

        // Optional `when <claim-id>=<Status> ...` guard predicates.
        let mut predicates: Vec<GuardPredicate> = Vec::new();
        let mut saw_when = false;
        for tok in tokens {
            if tok == "when" && !saw_when {
                saw_when = true;
                continue;
            }
            if !saw_when {
                self.error(
                    line_no,
                    format!(
                        "contribution from {from_id:?} has unexpected token {tok:?} (expected `when` or end of line)"
                    ),
                );
                return;
            }
            let Some((claim_tok, status_tok)) = tok.split_once('=') else {
                self.error(
                    line_no,
                    format!(
                        "contribution from {from_id:?} guard predicate {tok:?} must be `<claim-id>=<Status>`"
                    ),
                );
                return;
            };
            if claim_tok.is_empty() || status_tok.is_empty() {
                self.error(
                    line_no,
                    format!(
                        "contribution from {from_id:?} guard predicate {tok:?} must be `<claim-id>=<Status>`"
                    ),
                );
                return;
            }
            let expect = match parse_status(Some(status_tok)) {
                Ok(status) => status,
                Err(message) => {
                    self.error(
                        line_no,
                        format!("contribution from {from_id:?} guard predicate: {message}"),
                    );
                    return;
                }
            };
            let claim = match ClaimId::new(format!("claim_{claim_tok}")) {
                Ok(claim) => claim,
                Err(err) => {
                    self.error(
                        line_no,
                        format!(
                            "contribution from {from_id:?} guard predicate has invalid claim id {claim_tok:?}: {err}"
                        ),
                    );
                    return;
                }
            };
            predicates.push(GuardPredicate { claim, expect });
        }

        // A bare `when` keyword with no predicates is malformed — the task
        // contract is that a malformed `when` is a diagnostic (an unconditional
        // edge is expressed by omitting `when` entirely, not by an empty one).
        if saw_when && predicates.is_empty() {
            self.error(
                line_no,
                format!(
                    "contribution from {from_id:?} has a `when` keyword with no `<claim-id>=<Status>` predicates"
                ),
            );
            return;
        }

        let from = match ClaimId::new(format!("claim_{from_id}")) {
            Ok(from) => from,
            Err(err) => {
                self.error(
                    line_no,
                    format!("contribution has invalid from-claim id {from_id:?}: {err}"),
                );
                return;
            }
        };
        let to = match ObjectiveId::new(format!("objective_{to_id}")) {
            Ok(to) => to,
            Err(err) => {
                self.error(
                    line_no,
                    format!("contribution has invalid to-objective id {to_id:?}: {err}"),
                );
                return;
            }
        };
        let guard = if predicates.is_empty() {
            None
        } else {
            Some(Guard { when: predicates })
        };
        self.contributions.push(Contribution {
            from,
            to,
            force,
            guard,
        });
    }

    fn parse_claim(&mut self) {
        let Some((header_line, header)) = self.advance() else {
            return;
        };
        let Some(mut draft) = ClaimDraft::from_header(header) else {
            self.error(header_line, format!("invalid claim header: {header}"));
            return;
        };

        // The line of the first `owner`, `priority`, `source` and `status`
        // line of this claim, in the order of `CLAIM_HEADER_FIELDS`. A second
        // line of one field is an error and the first value is kept: the
        // later line never replaces it (issue #219).
        let mut first_lines: [Option<usize>; CLAIM_HEADER_FIELDS.len()] =
            [None; CLAIM_HEADER_FIELDS.len()];
        while let Some((line_no, line)) = self.advance() {
            if line == "{" {
                break;
            }
            let field = CLAIM_HEADER_FIELDS
                .iter()
                .enumerate()
                .find_map(|(index, field)| {
                    let value = line.strip_prefix(field)?.strip_prefix(' ')?;
                    Some((index, *field, value.trim()))
                });
            let Some((index, field, value)) = field else {
                self.error(line_no, format!("unexpected claim header field: {line}"));
                continue;
            };
            if let Some(first) = first_lines[index] {
                self.error(line_no, duplicate_claim_header_field_message(field, first));
                continue;
            }
            first_lines[index] = Some(line_no);
            let slot = match field {
                "owner" => &mut draft.owner_alias,
                "priority" => &mut draft.priority_label,
                "source" => &mut draft.source_alias,
                _ => &mut draft.status,
            };
            *slot = Some(value.to_owned());
        }

        // The file line of each assertion of `draft.assertions`.
        // The line of each assertion and the last word of it: for a number,
        // the value as written.
        let mut assertion_lines: Vec<(usize, String)> = Vec::new();
        let mut where_lines: Vec<usize> = Vec::new();
        let mut forall_lines: Vec<usize> = Vec::new();
        // Lines that parse but do not say what they seem to say.
        let mut rule_warnings: Vec<(usize, String)> = Vec::new();
        while let Some((line_no, line)) = self.advance() {
            if line == "}" {
                break;
            }
            if let Some(subject) = line.strip_prefix("subject ").map(str::trim) {
                // The last `subject` line of a block counts, with its type or
                // without (ADR-0037 section 1).
                match typed_subject(subject) {
                    None => {
                        draft.subject_text = Some(subject.to_owned());
                        draft.subject_type = None;
                    }
                    Some(Some((name, subject_type))) => {
                        draft.subject_text = Some(name.to_owned());
                        draft.subject_type = Some(subject_type.to_owned());
                    }
                    Some(None) => self.error(line_no, SUBJECT_SHAPE),
                }
                continue;
            }
            if line.starts_with("forall ") || line.starts_with("where ") {
                // A quoted text ends on its own line, so the solver can read
                // the quotes of the joined lines as one text.
                if line.matches('"').count() % 2 == 1 {
                    let keyword = line.split(' ').next().unwrap_or(line);
                    self.error(
                        line_no,
                        format!("unterminated double quote in a `{keyword}` line"),
                    );
                    continue;
                }
                if line.starts_with("where ") {
                    where_lines.push(line_no);
                } else {
                    forall_lines.push(line_no);
                }
                draft.conditions.push(line.to_owned());
                continue;
            }
            if let Some(assertion) = parse_assertion_line(line_no, line, draft.default_profile) {
                match assertion {
                    Ok(assertion) => {
                        if let Some(warning) = not_in_name_warning(line, &assertion.property) {
                            rule_warnings.push((line_no, warning));
                        }
                        let last_word = line.split_whitespace().next_back().unwrap_or("");
                        assertion_lines.push((line_no, last_word.to_owned()));
                        draft.assertions.push(assertion);
                    }
                    Err(diag) => self.diagnostics.push(diag),
                }
            } else {
                self.error(line_no, format!("unexpected claim body statement: {line}"));
            }
        }

        // The last line read is the closing `}`, or the last statement of
        // the file when the claim has none.
        let line_end = self.lines[self.idx - 1].0;

        if let Some(subject_type) = &draft.subject_type {
            // The block of a bound subject has no variable (ADR-0037
            // section 1).
            for line in forall_lines {
                self.error(
                    line,
                    "a block with `subject <name> : <Term>` takes no `forall` line",
                );
            }
            // The type stands where a `forall` line stands: first in the
            // text of the block, where the solver reads it.
            draft
                .conditions
                .insert(0, format!("{BOUND_SUBJECT_PART}{subject_type}"));
            // The first word of a property is an attribute of the type, so it
            // names no profile, as in `v.<property>` under `forall`. This is
            // the profile the parser sets. The solver can replace it: its
            // `prefix_profile` reads a profile prefix (such as `design_ui.`
            // or `api.`) from the alias of the typed id.
            for assertion in &mut draft.assertions {
                if assertion.operator != AssertionOperator::Always {
                    assertion.profile = draft.default_profile;
                }
            }
        }
        self.note_enum_uses(&draft, &assertion_lines, &where_lines);
        if draft.forall_binding().is_none() {
            let warning = where_without_forall_warning(draft.subject_text.is_some());
            rule_warnings.extend(where_lines.iter().map(|line| (*line, warning.clone())));
        }
        rule_warnings.sort_by_key(|(line, _)| *line);

        match self.finish_claim(header_line, draft) {
            Ok(claim) => {
                // A claim that is not solved can mislead nobody.
                if matches!(claim.status, ClaimStatus::Accepted | ClaimStatus::Proposed) {
                    for (line, warning) in rule_warnings {
                        self.warnings.push(SpecDiagnostic::new(
                            line,
                            format!("{RULE_WARNING_PREFIX}claim={} {warning}", claim.id),
                        ));
                    }
                }
                self.claims.push(claim);
                self.claim_spans.push(ClaimSpan {
                    line_start: header_line,
                    line_end,
                });
            }
            Err(diag) => self.diagnostics.push(diag),
        }
    }

    /// Remember the `v.<attribute> ==|!= <value>` assertions of a block with
    /// `forall v : T`, for [`Parser::check_enum_values`]. The `forall` line
    /// is the first one of the block, as the solver reads it (ADR-0026
    /// section 1). In the block of a bound subject every property is an
    /// attribute of the type of the subject (ADR-0037 section 3). An
    /// assertion with a bound is remembered for the kind check, and so are
    /// the `==` / `!=` tests of the `where` lines of the block, each with the
    /// line of its `where` (ADR-0040 section 4). `where_lines` holds the line
    /// of each `where` line of `draft.conditions`, in the order written.
    /// Nothing of the claim is changed.
    fn note_enum_uses(
        &mut self,
        draft: &ClaimDraft,
        assertion_lines: &[(usize, String)],
        where_lines: &[usize],
    ) {
        // The variable is `None` under a bound subject, which has none.
        let (variable, block_type) = match (&draft.subject_type, draft.forall_binding()) {
            (Some(subject_type), _) => (None, subject_type.as_str()),
            (None, Some((variable, forall_type))) => (Some(variable), forall_type),
            (None, None) => return,
        };
        for (assertion, (line, written)) in draft.assertions.iter().zip(assertion_lines) {
            let line = *line;
            let bound = match assertion.operator {
                AssertionOperator::Equals | AssertionOperator::NotEquals => false,
                AssertionOperator::GreaterThan
                | AssertionOperator::GreaterThanOrEqual
                | AssertionOperator::LessThan
                | AssertionOperator::LessThanOrEqual => true,
                _ => continue,
            };
            let attribute = match variable {
                Some(variable) => assertion
                    .property
                    .strip_prefix(variable)
                    .and_then(|rest| rest.strip_prefix('.')),
                None => Some(assertion.property.as_str()),
            };
            if let Some(attribute) = attribute {
                self.enum_uses.push(EnumUse {
                    line,
                    block_type: block_type.to_owned(),
                    attribute: attribute.to_owned(),
                    value: assertion.value.clone(),
                    written: written.clone(),
                    bound,
                });
            }
        }

        // A test of a `where` line is on the variable its path starts with,
        // when exactly one `forall` line of the block binds that name: this
        // is how the solver finds the variable of a guard test.
        let bindings = draft.forall_bindings();
        let type_of = |name: &str| {
            let mut types = bindings
                .iter()
                .filter(|(variable, _)| *variable == name)
                .map(|(_, ty)| *ty);
            let ty = types.next()?;
            types.next().is_none().then_some(ty)
        };
        let guards = draft
            .conditions
            .iter()
            .filter(|condition| condition.starts_with("where "));
        for (guard, &line) in guards.zip(where_lines) {
            for (path, written) in where_tests(guard) {
                let (test_type, attribute) = match &draft.subject_type {
                    Some(subject_type) => (subject_type.as_str(), path),
                    None => {
                        let Some((name, attribute)) = path.split_once('.') else {
                            continue;
                        };
                        let Some(ty) = type_of(name) else {
                            continue;
                        };
                        // A value that is a path of a variable of the block
                        // names another attribute, not a value.
                        let names_attribute = !written.starts_with('"')
                            && written
                                .split_once('.')
                                .is_some_and(|(name, _)| type_of(name).is_some());
                        if names_attribute {
                            continue;
                        }
                        (ty, attribute)
                    }
                };
                self.enum_uses.push(EnumUse {
                    line,
                    block_type: test_type.to_owned(),
                    attribute: attribute.to_owned(),
                    value: parse_value(written),
                    written: written.to_owned(),
                    bound: false,
                });
            }
        }
    }

    fn finish_claim(&self, line_no: usize, draft: ClaimDraft) -> Result<Claim, SpecDiagnostic> {
        let owner_alias = draft
            .owner_alias
            .as_deref()
            .ok_or_else(|| SpecDiagnostic::new(line_no, "claim must declare `owner <alias>`"))?;
        let owner_person = self.people.get(owner_alias).ok_or_else(|| {
            SpecDiagnostic::new(line_no, format!("unknown owner alias {owner_alias:?}"))
        })?;
        let owner = OwnerRef::new(owner_person.email.clone())
            .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?
            .with_person_id(owner_person.id.clone());

        let priority_label = draft.priority_label.as_deref().ok_or_else(|| {
            SpecDiagnostic::new(line_no, "claim must declare `priority P0|P1|P2|P3`")
        })?;
        let priority = self
            .priorities
            .get(priority_label)
            .copied()
            .ok_or_else(|| {
                SpecDiagnostic::new(
                    line_no,
                    format!("unknown priority label {priority_label:?}"),
                )
            })?;

        let claim_id = hueraki_core::ClaimId::new(format!("claim_{}", draft.name))
            .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?;
        let mut claim = Claim::new(claim_id, draft.name.clone(), priority, owner)
            .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?;
        claim.kind = draft.kind;
        claim.status = parse_status(draft.status.as_deref())
            .map_err(|message| SpecDiagnostic::new(line_no, message))?;
        claim.modality = Modality::Must;
        // Hardness comes from the optional leading `soft` modifier on the claim
        // header (DEFER-TELEO-10). Absent ⇒ `Hardness::Hard`, preserving the
        // prior unconditional default and keeping every existing claim Hard.
        claim.hardness = draft.hardness;
        if let Some(subject_text) = draft.subject_text {
            let mut subject = Subject::new(subject_text)
                .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?;
            if let Some(subject_type) = draft.subject_type {
                subject = subject
                    .with_selector(SUBJECT_TERM_SELECTOR, subject_type)
                    .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?;
            }
            claim.subject = Some(subject);
        }
        let mut scope = Scope::new();
        if let Some(source_alias) = draft.source_alias.as_deref() {
            let source = self.sources.get(source_alias).ok_or_else(|| {
                SpecDiagnostic::new(line_no, format!("unknown source alias {source_alias:?}"))
            })?;
            let span = SourceSpan::new(source.artifact.id.clone(), source.segment.id.clone());
            claim.add_source_span(span.clone());
            for assertion in &mut claim.assertions {
                assertion.add_source_span(span.clone());
            }
            scope
                .insert("source", source_alias)
                .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?;
        }
        for assertion in draft.assertions {
            let mut assertion = assertion;
            if let Some(source_alias) = draft.source_alias.as_deref() {
                if let Some(source) = self.sources.get(source_alias) {
                    assertion.add_source_span(SourceSpan::new(
                        source.artifact.id.clone(),
                        source.segment.id.clone(),
                    ));
                }
            }
            if !draft.conditions.is_empty() {
                let scope_text = draft.conditions.join(" && ");
                // A non-`must` binary assertion carries `modality=<Name>` in
                // the condition slot, the only text a parser writes there.
                // Keep that prefix and append the block's `forall` / `where`
                // text, so the assertion stays in the same scope (and solver
                // profile) as its `must` twin; every other assertion has no
                // condition and gets the block's text alone.
                assertion.condition = Some(match assertion.condition.take() {
                    None => scope_text,
                    Some(modality) => format!("{modality} && {scope_text}"),
                });
            }
            claim.add_assertion(assertion);
        }
        if scope.is_empty() {
            scope
                .insert(
                    "module",
                    // A spec that starts with `extends` has the module it
                    // names (issue #186): its claims are scoped to it.
                    self.module
                        .as_deref()
                        .or(self.extends.as_deref())
                        .unwrap_or("unknown"),
                )
                .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?;
        }
        claim.scope = scope;
        claim
            .validate()
            .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?;
        Ok(claim)
    }
}

#[derive(Debug)]
struct ClaimDraft {
    name: String,
    kind: ClaimKind,
    hardness: Hardness,
    default_profile: Profile,
    owner_alias: Option<String>,
    priority_label: Option<String>,
    source_alias: Option<String>,
    status: Option<String>,
    subject_text: Option<String>,
    /// The type of a typed `subject` line, as written (ADR-0037).
    subject_type: Option<String>,
    conditions: Vec<String>,
    assertions: Vec<Assertion>,
}

impl ClaimDraft {
    /// The variable and the type of the first `forall v : T` line of the
    /// block, as the solver reads it (ADR-0026 section 1).
    fn forall_binding(&self) -> Option<(&str, &str)> {
        self.conditions.iter().find_map(|condition| {
            let (variable, ty) = condition.strip_prefix("forall ")?.split_once(':')?;
            let (variable, ty) = (variable.trim(), ty.trim());
            (!variable.is_empty() && !ty.is_empty()).then_some((variable, ty))
        })
    }

    /// The variable and the type of every `forall v : T` line of the block,
    /// in the order written.
    fn forall_bindings(&self) -> Vec<(&str, &str)> {
        self.conditions
            .iter()
            .filter_map(|condition| {
                let (variable, ty) = condition.strip_prefix("forall ")?.split_once(':')?;
                let (variable, ty) = (variable.trim(), ty.trim());
                (!variable.is_empty() && !ty.is_empty()).then_some((variable, ty))
            })
            .collect()
    }

    fn from_header(header: &str) -> Option<Self> {
        let tokens: Vec<_> = header.split_whitespace().collect();
        // Optional leading `soft ` modifier (DEFER-TELEO-10): when present the
        // claim is `Hardness::Soft`; absent ⇒ `Hardness::Hard`, the prior
        // unconditional default (back-compat). We strip it, then match the
        // remainder against the SAME kind-arm list that `is_claim_header`
        // gates on — the two must stay in lockstep.
        let (hardness, rest): (Hardness, &[&str]) = match tokens.split_first() {
            Some((&"soft", tail)) => (Hardness::Soft, tail),
            _ => (Hardness::Hard, tokens.as_slice()),
        };
        let (kind, default_profile, name) = match rest {
            ["requirement", name] => (ClaimKind::Requirement, Profile::TextIntent, *name),
            ["policy", name] => (ClaimKind::Policy, Profile::TextIntent, *name),
            ["regulatory", name] => (ClaimKind::Regulatory, Profile::Regulatory, *name),
            ["api", "requirement", name] => (ClaimKind::ApiContract, Profile::ApiContract, *name),
            ["lineage", "requirement", name] => {
                (ClaimKind::DataLineage, Profile::DataLineage, *name)
            }
            ["code_contract", "requirement", name] => {
                (ClaimKind::CodeContract, Profile::CodeContract, *name)
            }
            ["temporal", "requirement", name] => (
                ClaimKind::TemporalWorkflow,
                Profile::TemporalWorkflow,
                *name,
            ),
            _ => return None,
        };
        Some(Self {
            name: name.to_owned(),
            kind,
            hardness,
            default_profile,
            owner_alias: None,
            priority_label: None,
            source_alias: None,
            status: Some("accepted".to_owned()),
            subject_text: None,
            subject_type: None,
            conditions: Vec::new(),
            assertions: Vec::new(),
        })
    }
}

/// How the message of a rule warning starts: a line of a claim body that
/// parses but does not say what it seems to say. A rule warning is one of
/// [`ReqSpecDocument::diagnostics`]; it changes nothing of the claim.
const RULE_WARNING_PREFIX: &str = "rule warning: ";

/// The text of the diagnostic of a malformed typed `subject` line.
const SUBJECT_SHAPE: &str = "expected `subject <name> : <Term>`";

/// The selector of the subject of a parsed claim that holds the type of a
/// typed `subject` line, as written (ADR-0037 section 3).
pub const SUBJECT_TERM_SELECTOR: &str = "term";

/// How the part of a condition text starts that holds the type of a bound
/// subject: `subject : <Type>` (ADR-0037 section 3). The solver reads it as
/// it reads the `forall v : T` part.
const BOUND_SUBJECT_PART: &str = "subject : ";

/// The type a claim's `subject` line names (`subject <name> : <Type>`), as
/// written; `None` for a claim without a `subject` line and for one whose
/// line has no type (an unbound subject).
pub fn bound_subject_type(claim: &Claim) -> Option<&str> {
    claim
        .subject
        .as_ref()?
        .selector
        .get(SUBJECT_TERM_SELECTOR)
        .map(String::as_str)
}

/// Read what follows the keyword of a `subject` line (ADR-0037 section 1).
/// `None`: the line has no type, because no `:` stands on it as a word of
/// its own. `Some(Some((name, type)))`: a typed line. `Some(None)`: a typed
/// line that is not `<name> : <Type>`, with one word without a double quote
/// as the name and words of ASCII letters, digits and `_` joined by `.` as
/// the type.
fn typed_subject(text: &str) -> Option<Option<(&str, &str)>> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if !words.contains(&":") {
        return None;
    }
    let [name, ":", subject_type] = words[..] else {
        return Some(None);
    };
    let is_word = |word: &str| {
        word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let well_formed = name != ":" && !name.contains('"') && subject_type.split('.').all(is_word);
    Some(well_formed.then_some((name, subject_type)))
}

/// The rule warning of a `where` line in a block without a usable `forall`
/// line, without its prefix and claim.
fn where_without_forall_warning(has_subject: bool) -> String {
    let forall = if has_subject {
        "write `forall x : <Term>` in place of the `subject` line"
    } else {
        "add a line `forall x : <Term>`"
    };
    format!(
        "kind=where_without_forall: this `where` does not limit the rule, because the block \
         has no `forall` line; {forall} and test `x.<attribute>` in the `where`"
    )
}

/// The rule warning of an assertion line such as `must not a.b == c`, without
/// its prefix and claim. The parser takes `not a.b` for the name of the
/// attribute (`property`), so the line forbids nothing. `None` for every
/// other line, `pre` and `always` lines included.
fn not_in_name_warning(line: &str, property: &str) -> Option<String> {
    let (keyword, rest) = line.split_once(' ')?;
    let (not, _) = property.split_once(char::is_whitespace)?;
    if !not.eq_ignore_ascii_case("not") {
        return None;
    }
    // The rest of the line after `not`, as written.
    let predicate = rest.trim_start().get(not.len()..)?.trim_start();
    let instead = format!("`must_not {predicate}`");
    let advice = match keyword {
        "should" => format!(
            "there is no `should_not`: write {instead}, or keep `should` and turn the test \
             around (`!=` for `==`)"
        ),
        "must" | "may" | "post" => format!("write {instead}"),
        "must_not" => format!("write `not` once: {instead}"),
        _ => return None,
    };
    Some(format!(
        "kind=not_in_name: `{keyword} {not}` is read as `{keyword}` on an attribute named \
         `{property}`, so this line forbids nothing; {advice}"
    ))
}

/// The fields a claim header may carry between its `requirement <name>`
/// line and its `{`. Each may appear at most once in one claim.
const CLAIM_HEADER_FIELDS: [&str; 4] = ["owner", "priority", "source", "status"];

/// The text of the diagnostic for a second `owner`, `priority`, `source` or
/// `status` line in the header of one claim (issue #219). The field is not
/// quoted, so [`duplicate_declaration`] does not read this message as a
/// repeated declaration id.
#[must_use]
pub fn duplicate_claim_header_field_message(field: &str, first: usize) -> String {
    format!("duplicate {field} in claim header (first at line {first})")
}

/// Read the message of a diagnostic for a repeated claim header field back
/// into the field (`owner`, `priority`, `source` or `status`) and the line
/// of its first line in the parsed text; `None` for every other message. A
/// caller that parsed two texts as one uses it to name the first line in
/// the numbering of the text the claim is in.
#[must_use]
pub fn duplicate_claim_header_field(message: &str) -> Option<(&'static str, usize)> {
    let rest = message.strip_prefix("duplicate ")?;
    let (field, tail) = rest.split_once(" in claim header (first at line ")?;
    let field = CLAIM_HEADER_FIELDS
        .into_iter()
        .find(|known| *known == field)?;
    let first_line = tail.strip_suffix(')')?.parse().ok()?;
    Some((field, first_line))
}

/// The text of the diagnostic for a repeated `source`, `person`, `priority`,
/// `term` or `enum` id (issue #180, ADR-0029). [`duplicate_declaration`]
/// reads it back.
fn duplicate_declaration_message(kind: &str, id: &str, first: usize) -> String {
    format!("duplicate {kind} {id:?} (first at line {first})")
}

/// What a `duplicate <kind> "<id>" (first at line N)` diagnostic says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DuplicateDeclaration<'a> {
    /// `source`, `person`, `priority`, `term` or `enum`.
    pub kind: &'static str,
    /// The id in double quotes, as the diagnostic prints it.
    pub quoted_id: &'a str,
    /// The line of the first declaration in the parsed text.
    pub first_line: usize,
    /// What follows the closing bracket: empty, or for a `term` line of a
    /// later text why it is no extension, starting with `: ` (ADR-0036
    /// section 2).
    pub detail: &'a str,
}

/// The text of the diagnostic for an `attr` line of a term extension whose
/// name the term has already (ADR-0036 section 2).
/// [`duplicate_term_attribute`] reads it back.
fn duplicate_term_attribute_message(attr: &str, term: &str, first: usize) -> String {
    format!("duplicate attribute {attr:?} of term {term:?} (first at line {first})")
}

/// Read the message of a diagnostic for a repeated attribute of a term
/// extension back into the text before ` (first at line N)` and the line of
/// the first `attr` line in the parsed text; `None` for every other
/// message. A caller that parsed two texts as one uses it to name that line
/// in the numbering of its own text.
#[must_use]
pub fn duplicate_term_attribute(message: &str) -> Option<(&str, usize)> {
    message.strip_prefix("duplicate attribute \"")?;
    let (head, tail) = message.rsplit_once(" (first at line ")?;
    let first_line = tail.strip_suffix(')')?.parse().ok()?;
    Some((head, first_line))
}

/// The `term` blocks of `input` as the parser reads them at top level
/// (ADR-0036): every well-formed `term` line with the lines of its `attr`
/// lines, whether or not the text parses as a spec. The text is read alone,
/// as one text: a line that repeats an earlier `term` line of the text is
/// not a block. `raki` uses it to find the block of a term in a file, and
/// the `term` lines of a stored fragment.
#[must_use]
pub fn term_blocks(input: &str) -> Vec<TermBlock> {
    let mut parser = Parser::new(input);
    if reqspec_format_marker(input).is_some() && !parser.lines.is_empty() {
        parser.lines.remove(0);
    }
    parser.scan();
    parser.term_blocks
}

/// Read the message of a diagnostic for a repeated `source`, `person`,
/// `priority`, `term` or `enum` id back into its parts; `None` for every other message. A
/// caller that parsed two files as one text uses it to report the repeat
/// with the line numbers of each file (issue #186).
#[must_use]
pub fn duplicate_declaration(message: &str) -> Option<DuplicateDeclaration<'_>> {
    let rest = message.strip_prefix("duplicate ")?;
    let kind = DeclarationKind::ALL
        .into_iter()
        .map(DeclarationKind::as_str)
        .find(|kind| {
            rest.strip_prefix(kind)
                .is_some_and(|after| after.starts_with(" \""))
        })?;
    let rest = rest.strip_prefix(kind)?.strip_prefix(' ')?;
    let (quoted_id, tail) = rest.rsplit_once(" (first at line ")?;
    let (first_line, detail) = tail.split_once(')')?;
    let first_line = first_line.parse().ok()?;
    let known_detail = detail.is_empty()
        || (kind == "term"
            && [
                TERM_OWNER_DIFFERS,
                TERM_DEFINITION_DIFFERS,
                TERM_OWNER_AND_DEFINITION_DIFFER,
                TERM_REPEAT_WITHOUT_ATTR,
            ]
            .contains(&detail));
    (quoted_id.ends_with('"') && known_detail).then_some(DuplicateDeclaration {
        kind,
        quoted_id,
        first_line,
        detail,
    })
}

/// A term or enum name: ASCII letters, digits and `_`, starting with a
/// letter (ADR-0029 section 1).
fn is_declaration_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// An attribute name: words of letters, digits and `_`, each starting with
/// a letter or `_`, joined by `.`.
fn is_attribute_name(name: &str) -> bool {
    name.split('.').all(|word| {
        word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The first whitespace-separated word of `text` and the trimmed rest.
fn split_word(text: &str) -> (&str, &str) {
    let text = text.trim();
    match text.split_once(char::is_whitespace) {
        Some((word, rest)) => (word, rest.trim()),
        None => (text, ""),
    }
}

/// The name, the owner alias and the definition of a `term` line; `Err` is
/// the message of its diagnostic.
fn parse_term_header(line: &str) -> Result<(&str, &str, &str), String> {
    let rest = line.strip_prefix("term").unwrap_or(line);
    let (name, rest) = split_word(rest);
    let (keyword, rest) = split_word(rest);
    if !is_declaration_name(name) || keyword != "owner" {
        return Err(TERM_SHAPE.to_owned());
    }
    // The alias ends at the first space or at the opening quote.
    let alias_end = rest
        .find(|c: char| c.is_whitespace() || c == '"')
        .unwrap_or(rest.len());
    let (alias, rest) = (&rest[..alias_end], rest[alias_end..].trim());
    if alias.is_empty() {
        return Err(TERM_SHAPE.to_owned());
    }
    let quoted = rest
        .strip_prefix('"')
        .and_then(|after| after.split_once('"'));
    let Some((definition, tail)) = quoted else {
        return Err(format!("term {name:?} has no quoted definition"));
    };
    if !tail.trim().is_empty() {
        return Err(TERM_SHAPE.to_owned());
    }
    let definition = definition.trim();
    if definition.is_empty() {
        return Err(format!("term {name:?} has an empty definition"));
    }
    Ok((name, alias, definition))
}

/// The name, the type name and the text after `in` of an `attr` line;
/// `None` for a line of another shape.
fn parse_attr_line(line: &str) -> Option<(&str, &str, Option<&str>)> {
    let rest = line.strip_prefix("attr")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let (name, rest) = rest.split_once(':')?;
    let name = name.trim();
    let (type_name, tail) = split_word(rest);
    if !is_attribute_name(name) || !is_declaration_name(type_name) {
        return None;
    }
    if tail.is_empty() {
        return Some((name, type_name, None));
    }
    let (keyword, allowed) = split_word(tail);
    (keyword == "in").then_some((name, type_name, Some(allowed)))
}

/// The values of an `enum` line, in the order written; `Err` is the message
/// of the diagnostic of the first value that is wrong.
fn parse_enum_values(name: &str, text: &str) -> Result<Vec<String>, String> {
    if text.is_empty() {
        return Err(format!("enum {name:?} has no value"));
    }
    let mut values: Vec<String> = Vec::new();
    for value in text.split(',').map(str::trim) {
        if value.is_empty() {
            return Err(format!("empty value in enum {name:?}"));
        }
        let is_word = value.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        // A word an assertion reads as a number or a boolean (`true`, `nan`,
        // `inf`) could never be matched by an assertion value.
        if !is_word || parse_value(value) != Value::String(value.to_owned()) {
            return Err(format!(
                "invalid value {value:?} in enum {name:?} (a value is a word that starts with a letter or \"_\" and is not a number, true or false)"
            ));
        }
        if values.iter().any(|seen| seen == value) {
            return Err(format!("duplicate value {value:?} in enum {name:?}"));
        }
        values.push(value.to_owned());
    }
    Ok(values)
}

/// Split the allowed values of an `attr` line at the commas that are not
/// inside a quoted string.
fn split_allowed_values(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (index, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                parts.push(text[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts
}

/// The attribute of an `attr` line of the term `term`, with its type and
/// its allowed values resolved against the enums of the spec, and each
/// allowed value as written, without the quotes of a text; `Err` is the
/// message of its diagnostic.
fn resolve_attr(
    term: &str,
    attr: &AttrDraft,
    enums: &[EnumDeclaration],
) -> Result<TermAttribute, String> {
    let name = attr.name.as_str();
    let declared = enums.iter().find(|e| e.name == attr.type_name);
    let ty = match (AttributeType::value_kind(&attr.type_name), declared) {
        (Some(kind), _) => kind,
        (None, Some(declared)) => AttributeType::Enum(declared.name.clone()),
        (None, None) => {
            return Err(format!(
                "unknown type {:?} of attr {name:?} in term {term:?} (expected {} or a declared enum)",
                attr.type_name,
                AttributeType::VALUE_KINDS.join(", ")
            ));
        }
    };
    let mut allowed: Vec<Value> = Vec::new();
    let mut allowed_written: Vec<String> = Vec::new();
    let Some(text) = attr.allowed.as_deref() else {
        return Ok(TermAttribute {
            name: name.to_owned(),
            ty,
            allowed,
            allowed_written,
        });
    };
    let here = format!("attr {name:?} in term {term:?}");
    if matches!(ty, AttributeType::List | AttributeType::Map) {
        return Err(format!(
            "{here}: type {} takes no allowed values",
            ty.name()
        ));
    }
    for written in split_allowed_values(text) {
        if written.is_empty() {
            return Err(format!("{here}: empty allowed value"));
        }
        // The value as the messages show it: without its quotes.
        let shown = written
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'))
            .unwrap_or(written);
        let value = match (&ty, value_of_type(&ty, parse_value(written), written)) {
            (AttributeType::Enum(enum_name), Some(Value::String(text)))
                if declared.is_some_and(|e| !e.values.contains(&text)) =>
            {
                return Err(format!(
                    "{here}: allowed value {shown:?} is not in enum {enum_name:?}"
                ));
            }
            (_, Some(value)) => value,
            (AttributeType::Enum(enum_name), None) => {
                return Err(format!(
                    "{here}: allowed value {shown:?} is not in enum {enum_name:?}"
                ));
            }
            (_, None) => {
                return Err(format!(
                    "{here}: allowed value {shown:?} is not of type {}",
                    ty.name()
                ));
            }
        };
        if is_allowed(&allowed, &value) {
            return Err(format!("{here}: duplicate allowed value {shown:?}"));
        }
        allowed.push(value);
        allowed_written.push(shown.to_owned());
    }
    Ok(TermAttribute {
        name: name.to_owned(),
        ty,
        allowed,
        allowed_written,
    })
}

/// ADR-0040 section 5: `value`, which was written `written`, read as a value
/// of the type `ty`; `None` when it is not one. It is the one reading of a
/// value against a declared type: the `in` list of an `attr` line, a rule and
/// a `where` test all go through it, so they accept the same values.
///
/// A `Bool` is `true` or `false` and an `Integer` is an integer literal,
/// both written bare. An integer literal outside the `i64` range is an
/// `Integer` too (ADR-0041 section 1): it is the `Float` that
/// [`parse_value`] gives for it, so it is matched by its number. `1.5`,
/// `1e30` and `inf` are `Float` values that are no integer literal. An
/// integer literal is a `Float` value (`in 1, 2.5`). A double-quoted text is
/// a `String` whatever it holds, so `"true"` is no `Bool` and `"3"` is no
/// `Integer`. For an enum type every `String` is returned: the caller looks
/// the word up in the enum. `List` and `Map` take no value.
fn value_of_type(ty: &AttributeType, value: Value, written: &str) -> Option<Value> {
    match (ty, value) {
        (AttributeType::Integer, value @ Value::Float(_)) if is_integer_literal(written) => {
            Some(value)
        }
        (AttributeType::Bool, value @ Value::Bool(_))
        | (AttributeType::Integer, value @ Value::Integer(_))
        | (AttributeType::Float, value @ Value::Float(_))
        | (AttributeType::String | AttributeType::Enum(_), value @ Value::String(_)) => Some(value),
        #[allow(clippy::cast_precision_loss)]
        (AttributeType::Float, Value::Integer(number)) => Some(Value::Float(number as f64)),
        _ => None,
    }
}

/// Whether `written` is an integer literal: an optional sign and digits,
/// whatever its size.
fn is_integer_literal(written: &str) -> bool {
    let digits = written.strip_prefix(['-', '+']).unwrap_or(written);
    !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit())
}

/// Whether `value` is one of the `allowed` values of an `in` list. `nan` is
/// the value `nan` there, though as a number it equals nothing.
fn is_allowed(allowed: &[Value], value: &Value) -> bool {
    let is_nan = |value: &Value| matches!(value, Value::Float(number) if number.is_nan());
    allowed
        .iter()
        .any(|one| one == value || (is_nan(one) && is_nan(value)))
}

/// A value as the messages of the value checks show it: a text without its
/// quotes, a number and a boolean as written.
fn shown_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Integer(number) => number.to_string(),
        Value::Float(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null | Value::List(_) | Value::Map(_) => String::new(),
    }
}

/// Whether a word of a `where` line has a parenthesis outside double quotes.
fn has_bare_parenthesis(word: &str) -> bool {
    word.split('"')
        .step_by(2)
        .any(|outside| outside.contains(['(', ')']))
}

/// The `==` and `!=` tests of one `where` line, as `(path, value)` with the
/// value as written, quotes included (ADR-0040 section 4).
///
/// The line is cut into words at the whitespace and at every `||` and `&&`
/// outside double quotes, so one written without spaces joins two tests, as
/// the solver reads it (ADR-0041 section 3). The `(` a word starts with and
/// the `)` it ends with are not part of it, so a test, a value or a group
/// of tests may stand in parentheses. A test is three words in a row: a
/// path, `==` or `!=`, a value. A joint (`and`, `or`, `&&`, `||`) is a word
/// that is no path and no value, so `g.k == || x` is no test; `or` counts
/// in any letter case (`OR`, `Or`), as the solver reads it. A guard with
/// `or` or `||`, which the solver never calls disjoint, is checked too. A
/// test whose path or value still has a parenthesis outside quotes
/// (`rgb(1)`) is left out, as is a test written without spaces.
fn where_tests(line: &str) -> Vec<(&str, &str)> {
    let text = line.strip_prefix("where ").unwrap_or(line);
    let mut words: Vec<&str> = Vec::new();
    let (mut start, mut quoted) = (None, false);
    for (index, character) in text.char_indices() {
        // A `|` next to another one: both characters of a `||`. The same
        // for the `&` of a `&&`.
        let joint = matches!(character, '|' | '&')
            && (text[index + 1..].starts_with(character) || text[..index].ends_with(character));
        if !quoted && (character.is_whitespace() || joint) {
            if let Some(from) = start.take() {
                words.push(&text[from..index]);
            }
            // A `&&` or a `||` stays a word, as ` && ` is one: the words
            // on its two sides are no test (`g.k == && x`, `g.k == || x`).
            if joint && text[index + 1..].starts_with(character) {
                words.push(&text[index..index + 2]);
            }
            continue;
        }
        if character == '"' {
            quoted = !quoted;
        }
        start.get_or_insert(index);
    }
    if let Some(from) = start {
        words.push(&text[from..]);
    }
    let words: Vec<&str> = words
        .into_iter()
        .map(|word| word.trim_start_matches('(').trim_end_matches(')'))
        .filter(|word| !word.is_empty())
        .collect();
    const JOINTS: [&str; 5] = ["and", "&&", "||", "==", "!="];
    // `or` is a joint in any letter case, as the solver reads it; `and` is
    // one in lower case only.
    let is_joint = |word: &str| JOINTS.contains(&word) || word.eq_ignore_ascii_case("or");
    let mut tests = Vec::new();
    for index in 1..words.len().saturating_sub(1) {
        if !matches!(words[index], "==" | "!=") {
            continue;
        }
        let (path, value) = (words[index - 1], words[index + 1]);
        let is_operand = |word: &str| !is_joint(word) && !has_bare_parenthesis(word);
        if is_operand(path) && is_operand(value) {
            tests.push((path, value));
        }
    }
    tests
}

/// The edit distance of two words (insert, delete or replace one
/// character), compared without ASCII case.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().map(|c| c.to_ascii_lowercase()).collect();
    let b: Vec<char> = b.chars().map(|c| c.to_ascii_lowercase()).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, &ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let replaced = diagonal + usize::from(ca != cb);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}

/// The did-you-mean hint of the enum value check (ADR-0029 section 4): the
/// enum value nearest to `written`, the first one on a tie, when its edit
/// distance is at most a third of the longer word (1 is always allowed)
/// and smaller than the length of the shorter word; `None` when no value is
/// that close.
fn nearest_enum_value<'a>(written: &str, values: &'a [String]) -> Option<&'a str> {
    let mut best: Option<(usize, &str)> = None;
    for value in values {
        let distance = edit_distance(written, value);
        let longer = written.chars().count().max(value.chars().count());
        let shorter = written.chars().count().min(value.chars().count());
        if distance > (longer / 3).max(1) || distance >= shorter {
            continue;
        }
        if best.map_or(true, |(least, _)| distance < least) {
            best = Some((distance, value));
        }
    }
    best.map(|(_, value)| value)
}

/// The keyword before the name and the name of a claim header line
/// (`requirement <name>`, `soft policy <name>`, `api requirement <name>`,
/// ...); `None` for a line that is not a claim header. The line is taken
/// trimmed, as the parser sees it.
#[must_use]
pub fn claim_header_name(line: &str) -> Option<(&str, &str)> {
    if !is_claim_header(line) {
        return None;
    }
    let mut tokens = line.split_whitespace().rev();
    let name = tokens.next()?;
    let keyword = tokens.next()?;
    Some((keyword, name))
}

fn is_claim_header(line: &str) -> bool {
    let tokens: Vec<_> = line.split_whitespace().collect();
    // Mirror `ClaimDraft::from_header`: strip an optional leading `soft `
    // modifier, then test the remainder against the kind-arm list. Keeping
    // these two in lockstep is load-bearing — a header that `from_header` maps
    // but `is_claim_header` rejects would never be dispatched to `parse_claim`.
    let rest: &[&str] = match tokens.split_first() {
        Some((&"soft", tail)) => tail,
        _ => tokens.as_slice(),
    };
    matches!(
        rest,
        ["requirement", _]
            | ["policy", _]
            | ["regulatory", _]
            | ["api", "requirement", _]
            | ["lineage", "requirement", _]
            | ["code_contract", "requirement", _]
            | ["temporal", "requirement", _]
    )
}

fn parse_assignment(line: &str) -> Option<(&str, String)> {
    let (key, value) = line.split_once('=')?;
    let value = value.trim().trim_matches('"').to_owned();
    Some((key.trim(), value))
}

fn parse_call_arg(text: &str, function: &str) -> Option<String> {
    let prefix = format!("{function}(\"");
    let rest = text.strip_prefix(&prefix)?;
    let (arg, _) = rest.split_once("\")")?;
    Some(arg.to_owned())
}

/// Parse a trailing ` <keyword> "<value>"` clause out of `text`.
///
/// Uses `rfind` so an earlier occurrence of `keyword` inside an upstream
/// quoted token (e.g. a path containing `"hash"`) does not mask the trailing
/// clause. Returns `None` when the clause is absent or malformed (missing
/// opening or closing quote); callers route `None` into the existing
/// `unsupported source declaration` diagnostic.
fn parse_quoted_after(text: &str, keyword: &str) -> Option<String> {
    // The needle hard-codes EXACTLY one space on each side of the keyword
    // (` <keyword> "`). A double space before the quote (e.g. `hash  "x"`) will
    // not match, so the clause reads as absent and the caller emits its
    // `unsupported source declaration` diagnostic — the grammar is
    // single-space-delimited by design, not whitespace-tolerant.
    let needle = format!(" {keyword} \"");
    let start = text.rfind(&needle)? + needle.len();
    let rest = text.get(start..)?;
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

/// Parse a trailing ` <keyword> <u64>` clause out of `text`.
///
/// Tri-state result distinguishes three cases the W2 grammar must separate:
/// * `None`             — keyword absent; caller applies its default.
/// * `Some(Ok(n))`      — parsed value (zero is accepted per design decision #3).
/// * `Some(Err(token))` — keyword present but value missing, negative,
///   overflowing, or non-numeric. The caller routes through the existing
///   `unsupported source declaration` diagnostic. The offending token is
///   returned for future diagnostic enrichment.
fn parse_u64_after(text: &str, keyword: &str) -> Option<Result<u64, String>> {
    let needle = format!(" {keyword}");
    let idx = text.rfind(&needle)?;
    let after = text.get(idx + needle.len()..)?;
    // Enforce a word boundary: the keyword must end at EOF or whitespace.
    // Otherwise ` versioning` would spuriously match `version`.
    let rest = match after.chars().next() {
        None => return Some(Err(String::new())),
        Some(c) if c.is_whitespace() => after.trim_start(),
        Some(_) => return None,
    };
    let token = rest.split_whitespace().next().unwrap_or("");
    if token.is_empty() {
        return Some(Err(String::new()));
    }
    Some(token.parse::<u64>().map_err(|_| token.to_owned()))
}

fn parse_lines_locator(text: &str) -> Option<(u32, u32)> {
    let (_, range) = text.split_once(" lines ")?;
    let (start, end) = range.split_once("..")?;
    Some((start.trim().parse().ok()?, end.trim().parse().ok()?))
}

/// Split the optional `hash "<digest>"` clause off the right-hand side of a
/// `markdown(...)` source (ADR-0013 section 3).
///
/// The clause is looked for only after the ` lines ` locator that follows
/// the closing `")` of the call, so a path that contains the word `hash` is
/// not a clause. `Ok((rest, None))` when there is no clause: `rest` is then
/// `rhs` itself and the source parses exactly as it did before the clause
/// existed. `Ok((rest, Some(pin)))` for a well-formed clause, with `rest`
/// the declaration without it. `Err(text)` carries what followed `hash`
/// when that is not exactly one quoted digest of 16 lowercase hex digits.
fn split_markdown_pin(rhs: &str) -> Result<(&str, Option<String>), String> {
    let Some(call_end) = rhs.find("\")") else {
        return Ok((rhs, None));
    };
    let Some(lines_at) = rhs[call_end..].find(" lines ") else {
        return Ok((rhs, None));
    };
    let range_at = call_end + lines_at + " lines ".len();
    let range = &rhs[range_at..];
    // The clause keyword is the second whitespace-separated word after
    // ` lines `: `<a>..<b> hash ...`.
    let Some(space) = range.find(char::is_whitespace) else {
        return Ok((rhs, None));
    };
    let tail = range[space..].trim_start();
    let Some(after) = tail.strip_prefix("hash") else {
        return Ok((rhs, None));
    };
    if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
        // `hashes`, `hash=...`: not the keyword; the locator parse rejects it.
        return Ok((rhs, None));
    }
    let value = after.trim();
    let digest = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .filter(|d| is_pin_digest(d));
    match digest {
        Some(digest) => Ok((&rhs[..range_at + space], Some(digest.to_owned()))),
        None => Err(value.to_owned()),
    }
}

/// The attribute keywords of a `url(...)` source.
const URL_ATTRIBUTES: [&str; 6] = [
    "quote_hash",
    "date",
    "role",
    "visibility",
    "stated_by",
    "supersedes",
];

/// Parse the right-hand side of a `url(...)` source (issue #181): the call
/// `url("https://<host>[/...]")` and then zero or more attributes, each at
/// most once and in any order. Text only: nothing is fetched or verified.
///
/// `Err` carries the diagnostic text without the `source <alias>` prefix.
fn parse_url_source(rhs: &str) -> Result<(String, UrlSelector), String> {
    let malformed =
        || format!("expected `url(\"https://<host>[/...]\")` and then attributes, got {rhs:?}");
    let rest = rhs.strip_prefix("url(\"").ok_or_else(malformed)?;
    let (url, tail) = rest.split_once("\")").ok_or_else(malformed)?;
    if url_source_host(url).is_none() {
        return Err(format!(
            "url must start with `https://` and name a host, without whitespace, got {url:?}"
        ));
    }
    if tail.chars().next().is_some_and(|c| !c.is_whitespace()) {
        return Err(malformed());
    }

    let mut selector = UrlSelector::default();
    let mut seen: Vec<&str> = Vec::new();
    let mut words = tail.split_whitespace();
    while let Some(word) = words.next() {
        let Some(keyword) = URL_ATTRIBUTES.iter().copied().find(|k| *k == word) else {
            return Err(format!(
                "unknown url attribute {word:?} (expected one of {})",
                URL_ATTRIBUTES.join(", ")
            ));
        };
        if seen.contains(&keyword) {
            return Err(format!("`{keyword}` is given more than once"));
        }
        seen.push(keyword);
        // A keyword in value position means the value was left out.
        let value = match words.next() {
            Some(value) if !URL_ATTRIBUTES.contains(&value) => value,
            _ => return Err(format!("`{keyword}` is missing its value")),
        };
        match keyword {
            "quote_hash" => selector.quote_hash = Some(parse_quote_hash_value(keyword, value)?),
            "supersedes" => selector.supersedes = Some(parse_quote_hash_value(keyword, value)?),
            "date" => {
                if !is_plausible_date(value) {
                    return Err(format!(
                        "`date` must be YYYY-MM-DD with month 01..12 and day 01..31, got {value:?}"
                    ));
                }
                selector.date = Some(value.to_owned());
            }
            "role" => {
                selector.role = Some(UrlRole::parse(value).ok_or_else(|| {
                    format!(
                        "`role` must be intent, rationale, evidence or constraint, got {value:?}"
                    )
                })?);
            }
            "visibility" => {
                selector.visibility = Some(UrlVisibility::parse(value).ok_or_else(|| {
                    format!("`visibility` must be public or private, got {value:?}")
                })?);
            }
            _ => selector.stated_by = Some(value.to_owned()),
        }
    }
    Ok((url.to_owned(), selector))
}

/// The value of a `quote_hash` or `supersedes` attribute: a quote hash in
/// double quotes. `Err` names the keyword and quotes the offending word.
fn parse_quote_hash_value(keyword: &str, word: &str) -> Result<String, String> {
    word.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .filter(|hash| is_quote_hash(hash))
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "`{keyword}` must be \"sha256:<64 hex>\", \"hmac:<8 hex>:<64 hex>\" or \"hmac:<64 hex>\" in double quotes with lowercase hex digits, got {word:?}"
            )
        })
}

/// The host of the URL of a `url(...)` source: the text between `https://`
/// and the first `/`, `?` or `#`. `None` when the URL does not start with
/// `https://`, has an empty host, or contains whitespace or a double quote.
#[must_use]
pub fn url_source_host(url: &str) -> Option<&str> {
    if url.contains(|c: char| c.is_whitespace() || c == '"') {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (!host.is_empty()).then_some(host)
}

/// True for a quote hash (issue #181), hex digits lowercase: `sha256:` plus
/// 64 hex digits, `hmac:` plus 8 hex digits, `:`, plus 64 hex digits, or the
/// legacy `hmac:` plus 64 hex digits. Nothing else is one.
#[must_use]
pub fn is_quote_hash(text: &str) -> bool {
    let hex = |s: &str, len: usize| {
        s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    if let Some(digest) = text.strip_prefix("sha256:") {
        return hex(digest, 64);
    }
    let Some(rest) = text.strip_prefix("hmac:") else {
        return false;
    };
    match rest.split_once(':') {
        Some((key_id, digest)) => hex(key_id, 8) && hex(digest, 64),
        None => hex(rest, 64),
    }
}

/// True for `YYYY-MM-DD` with ASCII digits, month `01..12` and day `01..31`.
/// The day is not checked against the month.
fn is_plausible_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = &bytes[range];
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0')))
    };
    let (Some(_), Some(month), Some(day)) = (number(0..4), number(5..7), number(8..10)) else {
        return false;
    };
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// True for the text of a source pin: exactly 16 lowercase hex digits, the
/// rendering of [`evidence_digest_of`].
#[must_use]
pub fn is_pin_digest(text: &str) -> bool {
    text.len() == 16 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The pin of a source artifact (ADR-0013 section 3): `Some(digest)` for a
/// `markdown(...)` source declared with a `hash` clause, `None` for every
/// other artifact. An unpinned markdown source carries a `decl:` hash, which
/// is never a pin.
#[must_use]
pub fn markdown_pin(artifact: &SourceArtifact) -> Option<&str> {
    (artifact.origin_kind == SourceOriginKind::Markdown && is_pin_digest(&artifact.content_hash))
        .then_some(artifact.content_hash.as_str())
}

fn parse_page_locator(text: &str) -> Option<u32> {
    let (_, page) = text.split_once(" page ")?;
    page.trim().parse().ok()
}

fn parse_status(status: Option<&str>) -> Result<ClaimStatus, String> {
    match status.unwrap_or("accepted") {
        "proposed" => Ok(ClaimStatus::Proposed),
        "accepted" => Ok(ClaimStatus::Accepted),
        "rejected" => Ok(ClaimStatus::Rejected),
        "superseded" => Ok(ClaimStatus::Superseded),
        "waived" => Ok(ClaimStatus::Waived),
        other => Err(format!("unknown claim status {other:?}")),
    }
}

fn parse_assertion_line(
    line_no: usize,
    line: &str,
    default_profile: Profile,
) -> Option<Result<Assertion, SpecDiagnostic>> {
    let (modality, body) = if let Some(body) = line.strip_prefix("must ") {
        (Modality::Must, body)
    } else if let Some(body) = line.strip_prefix("should ") {
        (Modality::Should, body)
    } else if let Some(body) = line.strip_prefix("may ") {
        (Modality::May, body)
    } else if let Some(body) = line.strip_prefix("must_not ") {
        (Modality::MustNot, body)
    } else if let Some(body) = line.strip_prefix("post ") {
        (Modality::Must, body)
    } else if let Some(body) = line.strip_prefix("pre ") {
        return Some(parse_precondition(line_no, body, default_profile));
    } else {
        let body = line.strip_prefix("always ")?;
        return Some(parse_temporal_assertion(line_no, body));
    };

    Some(parse_binary_assertion(
        line_no,
        body,
        default_profile,
        modality,
    ))
}

fn parse_precondition(
    line_no: usize,
    body: &str,
    default_profile: Profile,
) -> Result<Assertion, SpecDiagnostic> {
    Assertion::new(
        AssertionId::new(format!("{ASSERTION_ID_PREFIX}{line_no}"))
            .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?,
        default_profile,
        "pre",
        AssertionOperator::Matches,
        Value::String(body.trim().to_owned()),
    )
    .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))
}

fn parse_temporal_assertion(line_no: usize, body: &str) -> Result<Assertion, SpecDiagnostic> {
    Assertion::new(
        AssertionId::new(format!("{ASSERTION_ID_PREFIX}{line_no}"))
            .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?,
        Profile::TemporalWorkflow,
        "always",
        AssertionOperator::Always,
        Value::String(body.trim().to_owned()),
    )
    .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))
}

fn parse_binary_assertion(
    line_no: usize,
    body: &str,
    default_profile: Profile,
    modality: Modality,
) -> Result<Assertion, SpecDiagnostic> {
    let operators = [
        (" derives_from ", AssertionOperator::DerivesFrom),
        (" contains ", AssertionOperator::Contains),
        (" == ", AssertionOperator::Equals),
        (" != ", AssertionOperator::NotEquals),
        (" >= ", AssertionOperator::GreaterThanOrEqual),
        (" <= ", AssertionOperator::LessThanOrEqual),
        (" > ", AssertionOperator::GreaterThan),
        (" < ", AssertionOperator::LessThan),
    ];

    for (needle, op) in operators {
        if let Some((left, right)) = body.split_once(needle) {
            let profile = infer_profile(left).unwrap_or(default_profile);
            let mut assertion = Assertion::new(
                AssertionId::new(format!("{ASSERTION_ID_PREFIX}{line_no}"))
                    .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?,
                profile,
                left.trim(),
                op,
                parse_value(right.trim()),
            )
            .map_err(|err| SpecDiagnostic::new(line_no, err.to_string()))?;
            if modality != Modality::Must {
                assertion.condition = Some(format!("modality={modality:?}"));
            }
            return Ok(assertion);
        }
    }

    Err(SpecDiagnostic::new(
        line_no,
        format!("could not parse assertion expression: {body}"),
    ))
}

/// Split what the parser stores in [`Assertion::condition`] into the
/// modality of the assertion and the `forall` / `where` text of its block,
/// lines joined with ` && ` (`None` for a block without such lines). The
/// parser writes the modality of a non-`must` assertion as a
/// `modality=<Name>` prefix of that text; no prefix means `must`.
#[must_use]
pub fn assertion_modality_and_scope(assertion: &Assertion) -> (Modality, Option<&str>) {
    let Some(condition) = assertion.condition.as_deref() else {
        return (Modality::Must, None);
    };
    for modality in [Modality::MustNot, Modality::Should, Modality::May] {
        let Some(rest) = condition.strip_prefix(&format!("modality={modality:?}")) else {
            continue;
        };
        if rest.is_empty() {
            return (modality, None);
        }
        if let Some(scope) = rest.strip_prefix(" && ") {
            return (modality, Some(scope));
        }
    }
    (Modality::Must, Some(condition))
}

fn infer_profile(left: &str) -> Option<Profile> {
    let prefix = left.trim().split(['.', '(']).next()?;
    match prefix {
        "design_ui" => Some(Profile::DesignUi),
        "api" => Some(Profile::ApiContract),
        "lineage" => Some(Profile::DataLineage),
        "security" => Some(Profile::SecurityPolicy),
        "accessibility" => Some(Profile::Accessibility),
        _ => None,
    }
}

fn parse_value(text: &str) -> Value {
    if let Ok(value) = text.parse::<i64>() {
        return Value::Integer(value);
    }
    if let Ok(value) = text.parse::<f64>() {
        return Value::Float(value);
    }
    match text {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        quoted if quoted.starts_with('"') && quoted.ends_with('"') && quoted.len() >= 2 => {
            Value::String(quoted[1..quoted.len() - 1].to_owned())
        }
        other => Value::String(other.to_owned()),
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Content digest of a lineage span (DEC-RAKI-004 D3 — amends DEC-RAKI-003 D5).
///
/// PURE: does no file IO — the caller passes the file's raw bytes. Deterministic
/// across runs and impls so the digest stored in `store.txt` is comparable.
///
/// Canonicalization contract (implemented EXACTLY — the digest is observable on
/// disk and compared across runs, so any deviation is a wire break):
///
/// * Input = the raw bytes of lines `[line_start, line_end]`, **1-based
///   inclusive**.
/// * Uses the file's **raw bytes**, including each selected line's original
///   terminator (`\n` or `\r\n`). **No CRLF/LF normalization.** If the span
///   includes the final line of a file with no trailing newline, no terminator
///   is appended (the slice simply runs to EOF).
/// * Hash = **FNV-1a, 64-bit** (the same `fnv1a64` used for candidate ids),
///   rendered as **lowercase zero-padded 16-char hex** via `format!("{h:016x}")`.
///
/// Degenerate spans (the contract is silent; we pick total functions over
/// panics since this is a pure helper): `line_start == 0`, `line_start >
/// line_end`, or a `line_start` past EOF all select an empty byte slice, whose
/// digest is the FNV-1a offset basis rendered as `cbf29ce484222325`. A
/// `line_end` past EOF clamps to EOF (hashes from `line_start` to end of file).
pub fn evidence_digest_of(file_bytes: &[u8], line_start: u32, line_end: u32) -> String {
    let span = span_bytes(file_bytes, line_start, line_end);
    format!("{:016x}", fnv1a64(span))
}

/// Return the raw byte slice of lines `[line_start, line_end]` (1-based
/// inclusive) from `file_bytes`, terminators preserved (see
/// [`evidence_digest_of`] for the full contract). Returns an empty slice for
/// degenerate spans. A "line" runs from the byte after the previous `\n` up to
/// and including its own `\n` (or EOF for the final, unterminated line); `\r`
/// before a `\n` is part of the line, never stripped.
fn span_bytes(file_bytes: &[u8], line_start: u32, line_end: u32) -> &[u8] {
    // Degenerate: 1-based lines start at 1, and an empty/inverted range selects
    // nothing. Returning &[] keeps the function total (no panic in a pure fn).
    if line_start == 0 || line_start > line_end {
        return &[];
    }

    // Walk byte-by-byte tracking the current 1-based line number. `start_byte`
    // is set when we enter line `line_start`; `end_byte` when we pass the end of
    // line `line_end` (the byte just after its `\n`). Terminators stay in the
    // slice because `end_byte` is taken AFTER the `\n`.
    let mut line: u32 = 1;
    let mut start_byte: Option<usize> = None;
    let mut end_byte: Option<usize> = None;

    if line == line_start {
        start_byte = Some(0);
    }
    for (i, &b) in file_bytes.iter().enumerate() {
        if b == b'\n' {
            // Line `line` ends at byte `i` (inclusive); the next line begins at
            // `i + 1`.
            if line == line_end {
                end_byte = Some(i + 1);
                break;
            }
            line += 1;
            if line == line_start {
                start_byte = Some(i + 1);
            }
        }
    }

    // `start_byte` unset ⇒ `line_start` was past EOF ⇒ empty span.
    let start = match start_byte {
        Some(s) => s,
        None => return &[],
    };
    // `end_byte` unset ⇒ `line_end` ran past EOF (file's last line had no
    // trailing `\n`, or `line_end` exceeds the line count) ⇒ clamp to EOF.
    let end = end_byte.unwrap_or(file_bytes.len());
    &file_bytes[start..end]
}

// ---------------------------------------------------------------------------
// REQ-INV-002 — Invariant reqspec schema (walking skeleton)
//
// Schema per <requirements>/xprod/invariants/hueraki.md:
//   id, title, seam, kind, upstream-ref, enforcement { mechanism, location },
//   status, adversarial-coverage, defer-trigger.
//
// Zero-deps constraint (see AGENTS.md): no serde / no derive. Round-trip via
// a hand-rolled `key: value` line format suitable for embedding in YAML-ish
// inventories. Field order is fixed for deterministic emission.
// ---------------------------------------------------------------------------

/// Architectural seam the invariant guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvariantSeam {
    Wire,
    Storage,
    Model,
    Resource,
    Auth,
    Concurrency,
}

impl InvariantSeam {
    /// Stable kebab-case label used in serialized form.
    pub fn as_str(self) -> &'static str {
        match self {
            InvariantSeam::Wire => "wire",
            InvariantSeam::Storage => "storage",
            InvariantSeam::Model => "model",
            InvariantSeam::Resource => "resource",
            InvariantSeam::Auth => "auth",
            InvariantSeam::Concurrency => "concurrency",
        }
    }

    /// Parse a kebab-case label. Case-sensitive.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "wire" => Some(InvariantSeam::Wire),
            "storage" => Some(InvariantSeam::Storage),
            "model" => Some(InvariantSeam::Model),
            "resource" => Some(InvariantSeam::Resource),
            "auth" => Some(InvariantSeam::Auth),
            "concurrency" => Some(InvariantSeam::Concurrency),
            _ => None,
        }
    }

    /// The six canonical seams in their canonical order.
    pub const ALL: [InvariantSeam; 6] = [
        InvariantSeam::Wire,
        InvariantSeam::Storage,
        InvariantSeam::Model,
        InvariantSeam::Resource,
        InvariantSeam::Auth,
        InvariantSeam::Concurrency,
    ];
}

/// Category of the invariant's enforcement intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvariantKind {
    Charset,
    Bound,
    Validation,
    FeaturePresence,
    Observability,
    Redaction,
}

impl InvariantKind {
    pub fn as_str(self) -> &'static str {
        match self {
            InvariantKind::Charset => "charset",
            InvariantKind::Bound => "bound",
            InvariantKind::Validation => "validation",
            InvariantKind::FeaturePresence => "feature-presence",
            InvariantKind::Observability => "observability",
            InvariantKind::Redaction => "redaction",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "charset" => Some(InvariantKind::Charset),
            "bound" => Some(InvariantKind::Bound),
            "validation" => Some(InvariantKind::Validation),
            "feature-presence" => Some(InvariantKind::FeaturePresence),
            "observability" => Some(InvariantKind::Observability),
            "redaction" => Some(InvariantKind::Redaction),
            _ => None,
        }
    }
}

/// Mechanism by which the invariant is enforced in code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnforcementMechanism {
    Validator,
    Type,
    RuntimeCheck,
    Middleware,
    Config,
}

impl EnforcementMechanism {
    pub fn as_str(self) -> &'static str {
        match self {
            EnforcementMechanism::Validator => "validator",
            EnforcementMechanism::Type => "type",
            EnforcementMechanism::RuntimeCheck => "runtime-check",
            EnforcementMechanism::Middleware => "middleware",
            EnforcementMechanism::Config => "config",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "validator" => Some(EnforcementMechanism::Validator),
            "type" => Some(EnforcementMechanism::Type),
            "runtime-check" => Some(EnforcementMechanism::RuntimeCheck),
            "middleware" => Some(EnforcementMechanism::Middleware),
            "config" => Some(EnforcementMechanism::Config),
            _ => None,
        }
    }
}

/// Pair of `(mechanism, location)`. Location is an arbitrary code path string
/// (e.g. `crates/checkout/src/validator.rs:42-58`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enforcement {
    pub mechanism: EnforcementMechanism,
    pub location: Option<String>,
}

/// Lifecycle status of an invariant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvariantStatus {
    Proposed,
    Implemented,
    Deferred,
    Invalid,
}

impl InvariantStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            InvariantStatus::Proposed => "proposed",
            InvariantStatus::Implemented => "implemented",
            InvariantStatus::Deferred => "deferred",
            InvariantStatus::Invalid => "invalid",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "proposed" => Some(InvariantStatus::Proposed),
            "implemented" => Some(InvariantStatus::Implemented),
            "deferred" => Some(InvariantStatus::Deferred),
            "invalid" => Some(InvariantStatus::Invalid),
            _ => None,
        }
    }
}

/// Whether adversarial test coverage is required for this invariant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdversarialCoverage {
    Required,
    Optional,
    NotApplicable,
}

impl AdversarialCoverage {
    pub fn as_str(self) -> &'static str {
        match self {
            AdversarialCoverage::Required => "required",
            AdversarialCoverage::Optional => "optional",
            AdversarialCoverage::NotApplicable => "not-applicable",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "required" => Some(AdversarialCoverage::Required),
            "optional" => Some(AdversarialCoverage::Optional),
            "not-applicable" => Some(AdversarialCoverage::NotApplicable),
            _ => None,
        }
    }
}

/// How a candidate invariant was detected during ingestion (DEC-RAKI-002
/// §Decision item 2). Detection reach is graded: `Tag` is the strongest
/// signal (explicit `REQ-*` marker authored by a human), `Signature` is
/// mid-strength (exported Rust surface), `Heuristic` is the weakest
/// (language-agnostic keyword/path mapping). Provenance reuses the existing
/// `upstream_ref` field — there is no separate provenance field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvariantDetection {
    Tag,
    Signature,
    Heuristic,
    /// Not detected at all: a person or an agent declared the invariant with
    /// `raki invariant add` (ADR-0006). No port candidate stands behind it.
    Manual,
}

impl InvariantDetection {
    pub fn as_str(self) -> &'static str {
        match self {
            InvariantDetection::Tag => "tag",
            InvariantDetection::Signature => "signature",
            InvariantDetection::Heuristic => "heuristic",
            InvariantDetection::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "tag" => Some(InvariantDetection::Tag),
            "signature" => Some(InvariantDetection::Signature),
            "heuristic" => Some(InvariantDetection::Heuristic),
            "manual" => Some(InvariantDetection::Manual),
            _ => None,
        }
    }
}

/// Maximum allowed `Invariant::confidence` value (DEC-RAKI-002 §Decision
/// item 3: `confidence: 0..3`). Values above this are rejected on parse.
pub const INVARIANT_CONFIDENCE_MAX: u8 = 3;

/// An invariant — a single typed assertion extracted from an upstream codebase
/// for tracking and drift detection. See REQ-INV-002.
///
/// `detection` records *how* the invariant was found and `confidence`
/// (0..=3) records *how strongly*; both were added by DEC-RAKI-002 to keep
/// candidate-grade ingestion honest about its reach. Provenance reuses
/// `upstream_ref` (file:line or symbol) — DEC-RAKI-002 explicitly rejects a
/// separate provenance field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invariant {
    pub id: String,
    pub title: String,
    pub seam: InvariantSeam,
    pub kind: InvariantKind,
    pub detection: InvariantDetection,
    pub confidence: u8,
    pub upstream_ref: String,
    pub enforcement: Enforcement,
    pub status: InvariantStatus,
    pub adversarial_coverage: AdversarialCoverage,
    pub defer_trigger: Option<String>,
    /// Defer attribution (issue #93, ADR-0007): who deferred the invariant
    /// with `raki invariant defer --by`. `None` for every record written
    /// before the field existed and for a `deferred` block written by hand.
    /// Emitted as `defer-by:` only when `Some`, directly after
    /// `defer-trigger`, so an old-format block round-trips byte-identically.
    /// Cleared together with `defer_trigger` when `attach_lineage` implements
    /// the invariant.
    pub defer_by: Option<String>,
    /// Promotion provenance (DEC-RAKI-003 D1/D2): the `INV-CAND-<hex>` id of
    /// the port candidate this invariant was promoted from. `None` for
    /// hand-authored or `detect_invariant_candidates`-detected invariants —
    /// provenance is only captured at `raki invariant promote` time. Emitted only when
    /// `Some` (mirrors `enforcement-location` / `defer-trigger`).
    pub source_candidate_id: Option<String>,
    /// Promotion provenance (DEC-RAKI-003 D1/D2): content hash of the source
    /// `graph.json` at promote time, so a promoted invariant's provenance
    /// survives a later `raki port` overwriting the port snapshot. `None`
    /// when not promoted from a port candidate. Emitted only when `Some`.
    pub source_graph_hash: Option<String>,
    /// Claim link (issue #53): the bare id of the ReqSpec claim this invariant
    /// implements (e.g. `claim_checkout_total`), set by `raki invariant promote --claim`.
    /// `None` for every record written before the field existed and for
    /// invariants promoted without `--claim`. Emitted only when `Some`, so an
    /// old-format block round-trips byte-identically.
    pub claim: Option<String>,
}

/// Error returned by [`Invariant::parse`] when a record is malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvariantParseError {
    pub message: String,
}

impl fmt::Display for InvariantParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invariant parse error: {}", self.message)
    }
}

impl std::error::Error for InvariantParseError {}

impl Invariant {
    /// Serialize to a deterministic `key: value` block. One field per line.
    /// `detection` and `confidence` (DEC-RAKI-002) are always emitted, placed
    /// between `kind` and `upstream-ref`. `enforcement.location` and
    /// `defer_trigger` / `defer_by` are emitted only when set.
    pub fn to_block(&self) -> String {
        // SECURITY (REQ-INV-004 adversary CRITICAL): every user-sourced string
        // field is run through `sanitize_block_field` so a value containing a
        // newline (or any ASCII/Unicode control char) cannot inject a second
        // parseable `key: value` line into the block. Without this, a crafted
        // `source_candidate_id = "X\nstatus: implemented"` would forge a
        // `status` field — and `Invariant::parse`'s last-write-wins `BTreeMap`
        // would honour the forgery, bypassing create-only (D2) / proposed-only
        // (D3) integrity. Enum / numeric fields are static and never sanitized.
        let mut out = String::new();
        out.push_str(&format!("id: {}\n", sanitize_block_field(&self.id)));
        out.push_str(&format!("title: {}\n", sanitize_block_field(&self.title)));
        out.push_str(&format!("seam: {}\n", self.seam.as_str()));
        out.push_str(&format!("kind: {}\n", self.kind.as_str()));
        out.push_str(&format!("detection: {}\n", self.detection.as_str()));
        out.push_str(&format!("confidence: {}\n", self.confidence));
        out.push_str(&format!(
            "upstream-ref: {}\n",
            sanitize_block_field(&self.upstream_ref)
        ));
        out.push_str(&format!(
            "enforcement-mechanism: {}\n",
            self.enforcement.mechanism.as_str()
        ));
        if let Some(loc) = &self.enforcement.location {
            out.push_str(&format!(
                "enforcement-location: {}\n",
                sanitize_block_field(loc)
            ));
        }
        out.push_str(&format!("status: {}\n", self.status.as_str()));
        out.push_str(&format!(
            "adversarial-coverage: {}\n",
            self.adversarial_coverage.as_str()
        ));
        if let Some(trigger) = &self.defer_trigger {
            out.push_str(&format!(
                "defer-trigger: {}\n",
                sanitize_block_field(trigger)
            ));
        }
        // Defer attribution (issue #93) — emitted only when set.
        if let Some(by) = &self.defer_by {
            out.push_str(&format!("defer-by: {}\n", sanitize_block_field(by)));
        }
        // DEC-RAKI-003 D1/D2 promotion provenance — emitted only when present
        // (a hand-authored or detected invariant carries neither).
        if let Some(cand) = &self.source_candidate_id {
            out.push_str(&format!(
                "source-candidate-id: {}\n",
                sanitize_block_field(cand)
            ));
        }
        if let Some(hash) = &self.source_graph_hash {
            out.push_str(&format!(
                "source-graph-hash: {}\n",
                sanitize_block_field(hash)
            ));
        }
        // Claim link (issue #53) — emitted only when set.
        if let Some(claim) = &self.claim {
            out.push_str(&format!("claim: {}\n", sanitize_block_field(claim)));
        }
        out
    }

    /// Parse a block produced by [`Invariant::to_block`] (or any equivalent
    /// `key: value` set, line-oriented, with `#` comments and blank lines
    /// ignored). Field order is not significant.
    pub fn parse(input: &str) -> Result<Self, InvariantParseError> {
        let mut fields: BTreeMap<String, String> = BTreeMap::new();
        for (lineno, raw) in input.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = match line.split_once(':') {
                Some(pair) => pair,
                None => {
                    return Err(InvariantParseError {
                        message: format!(
                            "line {}: expected `key: value`, got `{}`",
                            lineno + 1,
                            raw
                        ),
                    });
                }
            };
            fields.insert(key.trim().to_string(), value.trim().to_string());
        }

        fn take_required(
            fields: &mut BTreeMap<String, String>,
            key: &str,
        ) -> Result<String, InvariantParseError> {
            fields.remove(key).ok_or_else(|| InvariantParseError {
                message: format!("missing required field `{key}`"),
            })
        }

        let id = take_required(&mut fields, "id")?;
        let title = take_required(&mut fields, "title")?;
        let seam_raw = take_required(&mut fields, "seam")?;
        let seam = InvariantSeam::parse(&seam_raw).ok_or_else(|| InvariantParseError {
            message: format!("unknown seam `{seam_raw}`"),
        })?;
        let kind_raw = take_required(&mut fields, "kind")?;
        let kind = InvariantKind::parse(&kind_raw).ok_or_else(|| InvariantParseError {
            message: format!("unknown kind `{kind_raw}`"),
        })?;
        let detection_raw = take_required(&mut fields, "detection")?;
        let detection =
            InvariantDetection::parse(&detection_raw).ok_or_else(|| InvariantParseError {
                message: format!("unknown detection `{detection_raw}`"),
            })?;
        let confidence_raw = take_required(&mut fields, "confidence")?;
        let confidence: u8 = confidence_raw.parse().map_err(|_| InvariantParseError {
            message: format!("confidence `{confidence_raw}` is not a u8 in 0..=3"),
        })?;
        if confidence > INVARIANT_CONFIDENCE_MAX {
            return Err(InvariantParseError {
                message: format!(
                    "confidence {confidence} out of range (max {INVARIANT_CONFIDENCE_MAX})"
                ),
            });
        }
        let upstream_ref = take_required(&mut fields, "upstream-ref")?;
        let mech_raw = take_required(&mut fields, "enforcement-mechanism")?;
        let mechanism =
            EnforcementMechanism::parse(&mech_raw).ok_or_else(|| InvariantParseError {
                message: format!("unknown enforcement mechanism `{mech_raw}`"),
            })?;
        let location = fields.remove("enforcement-location");
        let status_raw = take_required(&mut fields, "status")?;
        let status = InvariantStatus::parse(&status_raw).ok_or_else(|| InvariantParseError {
            message: format!("unknown status `{status_raw}`"),
        })?;
        let adv_raw = take_required(&mut fields, "adversarial-coverage")?;
        let adversarial_coverage =
            AdversarialCoverage::parse(&adv_raw).ok_or_else(|| InvariantParseError {
                message: format!("unknown adversarial-coverage `{adv_raw}`"),
            })?;
        let defer_trigger = fields.remove("defer-trigger");
        // Defer attribution (issue #93): parse-tolerant, `None` when absent.
        let defer_by = fields.remove("defer-by");
        // DEC-RAKI-003 D1/D2 promotion provenance — optional, read when present
        // (`None` for hand-authored / detected invariants).
        let source_candidate_id = fields.remove("source-candidate-id");
        let source_graph_hash = fields.remove("source-graph-hash");
        // Claim link (issue #53): parse-tolerant, `None` when the line is absent.
        let claim = fields.remove("claim");

        // Cross-field guard: deferred status SHOULD have a trigger. Walking-
        // skeleton treats absence as a soft warning, not a hard error — full
        // enforcement lands with REQ-INV-005 closure-check oracle.

        Ok(Invariant {
            id,
            title,
            seam,
            kind,
            detection,
            confidence,
            upstream_ref,
            enforcement: Enforcement {
                mechanism,
                location,
            },
            status,
            adversarial_coverage,
            defer_trigger,
            defer_by,
            source_candidate_id,
            source_graph_hash,
            claim,
        })
    }
}

// ---------------------------------------------------------------------------
// REQ-INV-040 — Store walking skeleton (cross-repo wiring)
//
// Native binding entry point for in-process consumers (embedding hosts). Reads
// `.hueraki/store/invariants.txt` — one `Invariant::to_block` record per entry,
// records separated by a single blank line. Missing directory or missing file
// is NOT an error: empty Store is returned so agents running outside a ported
// repo do not crash. See <requirements>/xprod/invariants/wiring.md.
//
// Known walking-skeleton limitations (REQ-INV-040, deferred to follow-ups):
//   * Single-file flat layout; no per-id files or indices.
//   * Eager load on open() — caches whole file in memory. Fine for the
//     walking-skeleton record count (10s-100s); review for 1000s+.
//   * No write path: agents may not append/mutate via Store yet — that ships
//     when `raki port` learns to materialize invariants into the store file
//     (separate REQ).
// ---------------------------------------------------------------------------

/// Error returned by [`Store::open`] when reading or parsing the store fails.
///
/// Note: a missing `.hueraki/store/` directory or missing `invariants.txt` /
/// `lineage.txt` file is intentionally NOT an error — both produce an empty
/// view. This graceful-degradation behaviour is part of REQ-INV-040.
#[derive(Debug)]
#[non_exhaustive]
pub enum StoreError {
    /// The store directory existed but a backing file could not be read
    /// (permission, IO, etc.). Distinct from "absent file → empty store".
    Io(std::io::Error),
    /// A record in `invariants.txt` failed to parse via [`Invariant::parse`].
    Parse(InvariantParseError),
    /// A record in `lineage.txt` failed to parse via [`LineageEntry::parse`].
    LineageParse(LineageParseError),
    /// An id collision. Two callers raise this:
    /// * [`Store::promote_invariant`] — promotion targeted an id that already
    ///   exists without the same `Some(_)` source candidate on both sides: a
    ///   *different* candidate, or `None` on either side (e.g. promoting onto a
    ///   hand-authored id) (DEC-RAKI-003 D2 — promotion is create-only; no
    ///   silent merge of two candidates onto one id, no silent no-op when
    ///   provenance is absent).
    /// * [`Store::rename_invariant`] — the `new` id is already taken by another
    ///   invariant (DEFER-INV-L4-2). In the rename case `existing_source` /
    ///   `incoming_source` carry the `source_candidate_id` of the invariant at
    ///   `new` and the invariant being renamed, respectively — informational
    ///   provenance, not a promote merge.
    IdConflict {
        /// The store id that is already taken (by a different source candidate
        /// for promote, or by a distinct invariant for rename).
        id: String,
        /// For promote: the existing invariant's `source_candidate_id`. For
        /// rename: the `source_candidate_id` of the invariant already at `new`.
        /// `None` when that invariant was hand-authored / detected, not promoted.
        existing_source: Option<String>,
        /// For promote: the `source_candidate_id` of the invariant the caller
        /// tried to promote onto the same id. For rename: the
        /// `source_candidate_id` of the invariant being renamed.
        incoming_source: Option<String>,
    },
    /// [`Store::attach_lineage`] / [`Store::detach_lineage`] referenced an
    /// invariant id not present in the store. The cli maps this to a "run
    /// `raki invariant promote` first" message (DEC-RAKI-003 D3). Carries the id.
    InvariantNotFound(String),
    /// An invariant's `status` forbids the requested mutation. Three callers
    /// raise this:
    /// * [`Store::attach_lineage`] targeted an `invalid` invariant
    ///   (DEC-RAKI-003 D3 transition table as amended by ADR-0007: a
    ///   `deferred` invariant is implemented by attach, not rejected).
    /// * [`Store::defer_invariant`] targeted an `implemented` or `invalid`
    ///   invariant (ADR-0007).
    /// * [`Store::remove_invariant`] targeted an `implemented` invariant
    ///   (DEFER-INV-L4-2 — the operator must demote it first via
    ///   `raki lineage attach --remove`, so removal does not silently orphan proven
    ///   lineage). The `status` label is then `implemented`.
    RejectedStatus {
        /// The invariant id whose status forbids the mutation.
        id: String,
        /// The current status label (`invalid` for attach; `implemented` /
        /// `invalid` for defer; `implemented` for remove).
        status: &'static str,
    },
    /// [`Store::detach_lineage`] found no lineage entry matching the given
    /// identity key for the invariant. Carries the invariant id.
    LineageNotFound(String),
    /// A promotion's `Invariant::status` was not `proposed` on a *create*
    /// (DEC-RAKI-003 D2 — a freshly promoted invariant must be `proposed`).
    InvalidPromoteStatus {
        /// The invariant id being promoted.
        id: String,
        /// The (non-`proposed`) status label the caller supplied.
        status: &'static str,
    },
    /// A caller supplied a structurally invalid identifier. Raised by
    /// [`Store::rename_invariant`] when the `new` id is empty (DEFER-INV-L4-2).
    /// Control-char injection is handled at serialize time by
    /// `sanitize_block_field`, so this guards only the empty case for now;
    /// `reason` is a static label the cli can surface verbatim.
    InvalidId {
        /// The offending identifier (empty string for the empty-id case).
        id: String,
        /// Why the identifier was rejected (e.g. `"must not be empty"`).
        reason: &'static str,
    },
    /// [`Store::defer_invariant`] refused a request for a reason other than
    /// the invariant's status (issue #93, ADR-0007): an empty trigger or
    /// attribution, a claim that differs from the stored claim link, or a
    /// record to create whose id is not the requested id. The store is
    /// unchanged.
    DeferRejected {
        /// The invariant id of the request.
        id: String,
        /// Why the request was refused; the cli surfaces it verbatim.
        reason: String,
    },
    /// [`Store::attach_lineage_with_title`] was given a title for an
    /// invariant that is not `deferred` (issue #95, ADR-0007): the title of an
    /// invariant is only replaced on the `deferred → implemented` move. The
    /// store is unchanged: no lineage entry was added or refreshed.
    TitleRejected {
        /// The invariant id of the request.
        id: String,
        /// The current status label (`proposed` or `implemented`).
        status: &'static str,
    },
    /// [`Store::attach_lineage_replacing`] found two or more line-range spans
    /// of the invariant in the file (issue #102, ADR-0010): it cannot tell
    /// which one the new span replaces. The store is unchanged.
    AmbiguousReplace {
        /// The invariant id of the request.
        id: String,
        /// The file of the request.
        file: String,
        /// The stored line-range spans of the invariant in that file, in
        /// store order. Always two or more.
        spans: Vec<LineageEntry>,
    },
    /// [`StoreLock::acquire`] found the lock file held by a command that is
    /// still running (ADR-0012 §1). Nothing was written; the caller does not
    /// wait and may try again.
    Locked {
        /// The lock file.
        path: std::path::PathBuf,
        /// Who holds it, as the lock file says: `pid N (command)`.
        holder: String,
    },
    /// The caller expected another store version than the current one
    /// (ADR-0012 §5, `--expect-hash`). Nothing was written.
    VersionMismatch {
        /// The version the caller expected.
        expected: String,
        /// The version of the store as it is.
        actual: String,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "store io error: {e}"),
            StoreError::Parse(e) => write!(f, "store parse error: {e}"),
            StoreError::LineageParse(e) => write!(f, "lineage parse error: {e}"),
            StoreError::IdConflict {
                id,
                existing_source,
                incoming_source,
            } => write!(
                f,
                "id conflict: `{id}` already promoted from source {existing_source:?}, \
                 cannot re-promote from {incoming_source:?}"
            ),
            StoreError::InvariantNotFound(id) => {
                write!(
                    f,
                    "invariant `{id}` not in store (run `raki invariant promote` first)"
                )
            }
            StoreError::RejectedStatus { id, status } => {
                write!(f, "rejected: invariant `{id}` is `{status}`")
            }
            StoreError::LineageNotFound(id) => {
                write!(f, "no matching lineage entry for invariant `{id}`")
            }
            StoreError::InvalidPromoteStatus { id, status } => write!(
                f,
                "promote rejected: invariant `{id}` must be `proposed`, got `{status}`"
            ),
            StoreError::InvalidId { id, reason } => {
                write!(f, "invalid invariant id `{id}`: {reason}")
            }
            StoreError::DeferRejected { id, reason } => {
                write!(f, "defer rejected for invariant `{id}`: {reason}")
            }
            StoreError::TitleRejected { id, status } => write!(
                f,
                "title rejected: invariant `{id}` is `{status}`; a title is only replaced \
                 when the invariant moves from deferred to implemented"
            ),
            StoreError::Locked { path, holder } => {
                write!(f, "store is locked: {} is held by {holder}", path.display())
            }
            StoreError::VersionMismatch { expected, actual } => write!(
                f,
                "store version mismatch: expected {expected}, the store is at {actual}"
            ),
            StoreError::AmbiguousReplace { id, file, spans } => {
                write!(
                    f,
                    "replace rejected: invariant `{id}` has {} line-range spans in `{file}`:",
                    spans.len()
                )?;
                for span in spans {
                    write!(f, " {}:{}-{}", span.file, span.line_start, span.line_end)?;
                    if let Some(symbol) = &span.symbol {
                        write!(f, " ({symbol})")?;
                    }
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Io(e) => Some(e),
            StoreError::Parse(e) => Some(e),
            StoreError::LineageParse(e) => Some(e),
            StoreError::IdConflict { .. }
            | StoreError::InvariantNotFound(_)
            | StoreError::RejectedStatus { .. }
            | StoreError::LineageNotFound(_)
            | StoreError::InvalidPromoteStatus { .. }
            | StoreError::InvalidId { .. }
            | StoreError::DeferRejected { .. }
            | StoreError::TitleRejected { .. }
            | StoreError::AmbiguousReplace { .. }
            | StoreError::Locked { .. }
            | StoreError::VersionMismatch { .. } => None,
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl From<InvariantParseError> for StoreError {
    fn from(e: InvariantParseError) -> Self {
        StoreError::Parse(e)
    }
}

impl From<LineageParseError> for StoreError {
    fn from(e: LineageParseError) -> Self {
        StoreError::LineageParse(e)
    }
}

// ---------------------------------------------------------------------------
// REQ-INV-004 — Lineage from invariant → code symbols (walking skeleton).
//
// Spec: <requirements>/xprod/invariants/hueraki.md.
//
// Design dig outcome: option (c) — ship query surface only, defer extractor.
//   The spec dependency line says "code-symbol-resolver (likely tree-sitter
//   integration)" but AGENTS.md mandates zero external Rust deps
//   (no tree-sitter, syn, etc.). This skeleton stores lineage entries that
//   have been populated *out-of-band* (by hand, by a future feature-gated
//   extractor, or by an external tool emitting block-format records) and
//   exposes the bidirectional query surface that REQ-INV-005 closure-check
//   needs. The zero-deps invariant remains intact.
//
// Deferred to follow-up REQs:
//   * Code-symbol extractor (any of the three options revisited later)
//   * Stale-detection (warn when a lineage entry points at deleted code) —
//     becomes meaningful once an extractor exists; moot for hand-curated
//     entries.
//   * Write path (`Store::upsert_lineage`, persistence after `raki check`)
//   * Spec acceptance bullet mentions `.hueraki/store/lineage.json`; this
//     skeleton uses `.hueraki/store/lineage.txt` block-format for consistency
//     with `invariants.txt` and the zero-deps rule (no JSON parser in tree).
// ---------------------------------------------------------------------------

/// How a [`LineageEntry`] finds its code span (issue #101, ADR-0009).
///
/// The store block carries the marker as an `anchor:` line. A block without
/// the line is a line-range span, so every block written before the field
/// existed keeps its meaning and round-trips byte-identically.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LineageAnchor {
    /// The span is the stored `line-start..=line-end` range. No `anchor:`
    /// line is written.
    #[default]
    Lines,
    /// `anchor: symbol` — the span is the definition of `symbol` in `file`,
    /// looked up again each time the span is checked. The stored
    /// `line-start`/`line-end` are the range found at attach time and are only
    /// a hint.
    Symbol,
    /// An `anchor:` value this version does not know (a hand-edited or newer
    /// store). The value is kept so the block is written back as it was read.
    /// A reader must not report such a span as fresh: its range cannot be
    /// trusted.
    Unknown(String),
}

impl LineageAnchor {
    /// The value of the `anchor:` line, `None` when no line is written.
    pub fn marker(&self) -> Option<&str> {
        match self {
            LineageAnchor::Lines => None,
            LineageAnchor::Symbol => Some("symbol"),
            LineageAnchor::Unknown(value) => Some(value.as_str()),
        }
    }

    /// Read the value of an `anchor:` line. Only `symbol` is known.
    pub fn from_marker(value: &str) -> Self {
        if value == "symbol" {
            LineageAnchor::Symbol
        } else {
            LineageAnchor::Unknown(value.to_string())
        }
    }
}

/// A single lineage entry binding an invariant to a code span. Populated
/// out-of-band in the walking skeleton; future REQs will add automated
/// extraction.
///
/// `Default` is derived (DEC-RAKI-004 D3): a freshly defaulted entry is all
/// empty/`None`/`0`. This lets new optional fields land without churning every
/// struct literal across the workspace — construct the fields you care about
/// and `..Default::default()` for the rest. (Lesson from a prior 78-file
/// fixup: add `Default` at the first schema extension.)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineageEntry {
    /// The `REQ-INV-*` id this entry attaches to.
    pub invariant_id: String,
    /// Repository-relative path to the file containing the enforcing code.
    pub file: String,
    /// First line of the enforcing span (1-based, inclusive).
    pub line_start: u32,
    /// Last line of the enforcing span (1-based, inclusive). May equal
    /// `line_start` for single-line spans.
    pub line_end: u32,
    /// Optional fully-qualified symbol (e.g. `crate::module::fn_name`)
    /// covering the span. `None` when the span is not symbol-scoped (e.g.
    /// a module-level static).
    pub symbol: Option<String>,
    /// Optional free-form evidence string (e.g. "validator regex",
    /// "type-system enforced", "middleware in tower::Layer"). Helps reviewers
    /// understand *how* the invariant is enforced at this span.
    pub evidence: Option<String>,
    /// Human attribution — the `--by` contact who attached this lineage
    /// (DEC-RAKI-003 D4). Empty `String` for legacy blocks predating the field
    /// (parse-tolerant); the closure-check oracle (REQ-INV-005) treats empty as
    /// *not* satisfying the `implemented` contract, but the parser never rejects
    /// it. New attaches always carry a non-empty value.
    pub attributed_by: String,
    /// ISO `YYYY-MM-DD` date the lineage was attached (DEC-RAKI-003 D4). Empty
    /// `String` for legacy blocks (parse-tolerant); same closure-check policy as
    /// `attributed_by`. New attaches default to today (UTC) at the cli layer.
    pub date: String,
    /// Content digest of the lineage span at attach time (DEC-RAKI-004 D3 —
    /// amends DEC-RAKI-003 D5). `Some(<16-hex>)` is the [`evidence_digest_of`]
    /// FNV-1a hash of the raw bytes of lines `[line_start, line_end]` of the
    /// enforcing file as they were when the lineage was attached. `None` for
    /// legacy blocks predating the field, or when the cli could not read the
    /// span. The drift oracle (a later cli wave) compares the stored digest to a
    /// freshly computed one to surface *semantic* drift even when line numbers
    /// are unchanged. Emitted only when `Some` (mirrors `symbol`/`evidence`), so
    /// a legacy block lacking it round-trips byte-identically.
    pub evidence_digest: Option<String>,
    /// Claim link (issue #53): the bare id of the ReqSpec claim this code span
    /// implements, set by `raki lineage attach --claim`. `None` for legacy
    /// blocks and for attaches without `--claim`. Emitted only when `Some`, so
    /// an old-format block round-trips byte-identically.
    pub claim: Option<String>,
    /// How the span is found (issue #101, ADR-0009): by its stored line range
    /// (the default, no `anchor:` line in the block) or by looking up `symbol`
    /// in `file` when the span is checked.
    pub anchor: LineageAnchor,
    /// Whether the span is a test of the invariant or its implementation
    /// (issue #155), set by `raki lineage attach --span-kind`. `None` when
    /// the block has no `span-kind:` line; such a span reads as
    /// [`SpanKind::Impl`] ([`LineageEntry::kind`]) and is saved back without
    /// the line. It is not the free-text `evidence`.
    pub span_kind: Option<SpanKind>,
}

/// What a lineage span is (issue #155): the code that implements the
/// invariant, or a test of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SpanKind {
    /// The enforcing code. The kind of a block without a `span-kind:` line.
    #[default]
    Impl,
    /// A test of the invariant.
    Test,
}

impl SpanKind {
    /// The value of the `span-kind:` line and of `--span-kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            SpanKind::Impl => "impl",
            SpanKind::Test => "test",
        }
    }

    /// Read a `span-kind:` value. Only `test` and `impl` are kinds.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "impl" => Some(SpanKind::Impl),
            "test" => Some(SpanKind::Test),
            _ => None,
        }
    }
}

/// Error returned by [`LineageEntry::parse`] when a record is malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageParseError {
    pub message: String,
}

impl fmt::Display for LineageParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "lineage parse error: {}", self.message)
    }
}

impl std::error::Error for LineageParseError {}

impl LineageEntry {
    /// The kind of the span: the stored one, [`SpanKind::Impl`] for a block
    /// without a `span-kind:` line (issue #155).
    pub fn kind(&self) -> SpanKind {
        self.span_kind.unwrap_or_default()
    }

    /// Serialize to a deterministic `key: value` block. Optional fields are
    /// emitted only when set. Field order mirrors the struct declaration.
    pub fn to_block(&self) -> String {
        // SECURITY (REQ-INV-004 adversary CRITICAL): mirror the sanitization in
        // `Invariant::to_block`. A crafted `attributed_by =
        // "alice\ninvariant-id: REQ-INV-ADMIN"` would otherwise inject a second
        // `invariant-id` line, and `LineageEntry::parse`'s last-write-wins
        // `BTreeMap` would re-target the lineage onto a forged invariant. Strip
        // control chars at serialize time so no value can break the line-
        // oriented block format. `line_start`/`line_end` are u32 (no sanitize).
        let mut out = String::new();
        out.push_str(&format!(
            "invariant-id: {}\n",
            sanitize_block_field(&self.invariant_id)
        ));
        out.push_str(&format!("file: {}\n", sanitize_block_field(&self.file)));
        out.push_str(&format!("line-start: {}\n", self.line_start));
        out.push_str(&format!("line-end: {}\n", self.line_end));
        if let Some(sym) = &self.symbol {
            out.push_str(&format!("symbol: {}\n", sanitize_block_field(sym)));
        }
        // Issue #101: the anchor marker sits next to `file` and `symbol`. It
        // is written only for a span that is not a plain line range, so a
        // block without it round-trips byte-identically. Sanitized like every
        // other field: an unknown value read from a hand-edited store is
        // written back, and must not break the line format.
        if let Some(marker) = self.anchor.marker() {
            out.push_str(&format!("anchor: {}\n", sanitize_block_field(marker)));
        }
        if let Some(ev) = &self.evidence {
            out.push_str(&format!("evidence: {}\n", sanitize_block_field(ev)));
        }
        // DEC-RAKI-003 D4 / D6: emit attribution + date only when non-empty.
        // Conditional emit (mirroring symbol/evidence) keeps a legacy block
        // lacking these fields byte-identical across a parse→serialize round
        // trip — re-saving an old store never silently injects empty fields.
        if !self.attributed_by.is_empty() {
            out.push_str(&format!(
                "attributed-by: {}\n",
                sanitize_block_field(&self.attributed_by)
            ));
        }
        if !self.date.is_empty() {
            out.push_str(&format!("date: {}\n", sanitize_block_field(&self.date)));
        }
        // DEC-RAKI-004 D3: emit the evidence digest only when `Some` (mirrors
        // symbol/evidence), so a legacy block lacking it round-trips byte-
        // identically across parse→serialize. Sanitized like every other
        // user-adjacent field even though `evidence_digest_of` only ever
        // produces `[0-9a-f]{16}` — defense in depth against a hand-edited
        // store.txt carrying a control char.
        if let Some(digest) = &self.evidence_digest {
            out.push_str(&format!(
                "evidence-digest: {}\n",
                sanitize_block_field(digest)
            ));
        }
        // Claim link (issue #53) — emitted only when set.
        if let Some(claim) = &self.claim {
            out.push_str(&format!("claim: {}\n", sanitize_block_field(claim)));
        }
        // Span kind (issue #155) — emitted only when set, so a block without
        // the line is saved back byte-identically.
        if let Some(kind) = self.span_kind {
            out.push_str(&format!("span-kind: {}\n", kind.as_str()));
        }
        out
    }

    /// Parse a block produced by [`LineageEntry::to_block`] (or any equivalent
    /// `key: value` set, line-oriented, with `#` comments and blank lines
    /// ignored). Field order is not significant.
    pub fn parse(input: &str) -> Result<Self, LineageParseError> {
        let mut fields: BTreeMap<String, String> = BTreeMap::new();
        for (lineno, raw) in input.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = match line.split_once(':') {
                Some(pair) => pair,
                None => {
                    return Err(LineageParseError {
                        message: format!(
                            "line {}: expected `key: value`, got `{}`",
                            lineno + 1,
                            raw
                        ),
                    });
                }
            };
            fields.insert(key.trim().to_string(), value.trim().to_string());
        }

        fn take_required(
            fields: &mut BTreeMap<String, String>,
            key: &str,
        ) -> Result<String, LineageParseError> {
            fields.remove(key).ok_or_else(|| LineageParseError {
                message: format!("missing required field `{key}`"),
            })
        }

        fn parse_line_no(raw: &str, key: &str) -> Result<u32, LineageParseError> {
            raw.parse::<u32>().map_err(|_| LineageParseError {
                message: format!("`{key}` must be u32, got `{raw}`"),
            })
        }

        let invariant_id = take_required(&mut fields, "invariant-id")?;
        let file = take_required(&mut fields, "file")?;
        let line_start_raw = take_required(&mut fields, "line-start")?;
        let line_start = parse_line_no(&line_start_raw, "line-start")?;
        let line_end_raw = take_required(&mut fields, "line-end")?;
        let line_end = parse_line_no(&line_end_raw, "line-end")?;
        if line_end < line_start {
            return Err(LineageParseError {
                message: format!("`line-end` ({line_end}) is before `line-start` ({line_start})"),
            });
        }
        let symbol = fields.remove("symbol");
        let evidence = fields.remove("evidence");
        // Issue #174: `raki lineage attach` always writes who attached the
        // span and when, so a block without either line is not a block this
        // binary wrote. It is rejected, not read with empty defaults.
        let attributed_by = take_required(&mut fields, "attributed-by")?;
        let date = take_required(&mut fields, "date")?;
        // Optional: attach omits the digest when it could not read the span.
        let evidence_digest = fields.remove("evidence-digest");
        // Claim link (issue #53): optional, `None` when the line is absent.
        let claim = fields.remove("claim");
        // Anchor marker (issue #101): absent = line range. The only value is
        // `symbol`, and a symbol-anchored block names its symbol (issue #174).
        let anchor = match fields.remove("anchor") {
            None => LineageAnchor::Lines,
            Some(value) => match LineageAnchor::from_marker(&value) {
                LineageAnchor::Unknown(value) => {
                    return Err(LineageParseError {
                        message: format!("unknown `anchor` value `{value}` (expected `symbol`)"),
                    });
                }
                anchor => anchor,
            },
        };
        if anchor == LineageAnchor::Symbol && symbol.is_none() {
            return Err(LineageParseError {
                message: "`anchor: symbol` needs a `symbol` line".to_string(),
            });
        }
        // Span kind (issue #155): optional; a value that is not a kind is
        // rejected, never read as `impl`.
        let span_kind = match fields.remove("span-kind") {
            None => None,
            Some(value) => Some(SpanKind::parse(&value).ok_or_else(|| LineageParseError {
                message: format!("unknown `span-kind` value `{value}` (expected `test` or `impl`)"),
            })?),
        };

        Ok(LineageEntry {
            invariant_id,
            file,
            line_start,
            line_end,
            symbol,
            evidence,
            attributed_by,
            date,
            evidence_digest,
            claim,
            anchor,
            span_kind,
        })
    }
}

// ---------------------------------------------------------------------------
// REQ-INV-003 — Drift detection delta format (walking skeleton)
//
// Spec: <requirements>/xprod/invariants/hueraki.md.
//
// Wire shape: each `DriftEntry` is one row of the drift report. The on-disk
// envelope at `.hueraki/port/drift.json` is `{"invariants": [<entry>, ...]}`;
// the `--format json` output of `raki drift` is the bare array `[<entry>...]`.
//
// Severity is intentionally `String` for this skeleton — REQ-INV-003 does not
// yet pin a closed set; future REQs may introduce an enum. Adversarial /
// closure-check oracles (REQ-INV-004 / 005) will consume the structured
// fields. Zero-deps constraint: hand-rolled JSON emitter + a parser scoped to
// this exact schema. The parser tolerates whitespace, the four canonical
// status spellings, and standard JSON string escapes (`\"`, `\\`, `\n`,
// `\t`, `\r`); it does NOT implement the full JSON grammar.
// ---------------------------------------------------------------------------

/// Match state for a single invariant when comparing upstream → target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriftStatus {
    /// Invariant is present and enforced as upstream specifies.
    Matched,
    /// Invariant is absent from the target.
    Missing,
    /// Invariant is partially present (some seam / enforcement covered, not all).
    Partial,
    /// Invariant is present but differs in semantics from upstream.
    Divergent,
}

impl DriftStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            DriftStatus::Matched => "matched",
            DriftStatus::Missing => "missing",
            DriftStatus::Partial => "partial",
            DriftStatus::Divergent => "divergent",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "matched" => Some(DriftStatus::Matched),
            "missing" => Some(DriftStatus::Missing),
            "partial" => Some(DriftStatus::Partial),
            "divergent" => Some(DriftStatus::Divergent),
            _ => None,
        }
    }

    /// Whether this status counts toward the CLI exit code per
    /// REQ-INV-003 ("exit code = count of missing+partial+divergent").
    pub fn counts_as_drift(self) -> bool {
        !matches!(self, DriftStatus::Matched)
    }

    /// Single-glyph table marker (REQ-INV-003 `--format table`).
    pub fn glyph(self) -> &'static str {
        match self {
            DriftStatus::Matched => "✓",
            DriftStatus::Missing => "✗",
            DriftStatus::Partial => "⚠",
            DriftStatus::Divergent => "≠",
        }
    }
}

/// One row of the drift report. Schema (per spec):
/// `{invariant_id, status, evidence, location, severity}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftEntry {
    pub invariant_id: String,
    pub status: DriftStatus,
    pub evidence: String,
    pub location: String,
    /// Severity bucket as a free-form string for the walking skeleton.
    /// Closed enum deferred until REQ-INV-004 / 005 ship.
    pub severity: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftParseError {
    pub message: String,
}

impl fmt::Display for DriftParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "drift parse error: {}", self.message)
    }
}

impl std::error::Error for DriftParseError {}

impl DriftEntry {
    /// Emit a JSON object representation. Field order is fixed for
    /// deterministic output. Strings are escaped per [`json_escape`].
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        out.push('{');
        out.push_str("\"invariant_id\":\"");
        out.push_str(&json_escape(&self.invariant_id));
        out.push_str("\",\"status\":\"");
        out.push_str(self.status.as_str());
        out.push_str("\",\"evidence\":\"");
        out.push_str(&json_escape(&self.evidence));
        out.push_str("\",\"location\":\"");
        out.push_str(&json_escape(&self.location));
        out.push_str("\",\"severity\":\"");
        out.push_str(&json_escape(&self.severity));
        out.push_str("\"}");
        out
    }
}

/// Emit a JSON array of entries as a single line (compact, deterministic).
/// Used by `raki drift --format json`.
pub fn drift_entries_to_json_array(entries: &[DriftEntry]) -> String {
    let mut out = String::new();
    out.push('[');
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&entry.to_json());
    }
    out.push(']');
    out
}

/// Emit the on-disk envelope: `{"invariants": [...]}`.
pub fn drift_envelope_json(entries: &[DriftEntry]) -> String {
    let mut out = String::from("{\"invariants\": ");
    out.push_str(&drift_entries_to_json_array(entries));
    out.push('}');
    out
}

/// Parse the on-disk envelope `{"invariants": [{...}, ...]}` and return the
/// embedded entries.  Tolerates whitespace and supports a minimal subset of
/// JSON escapes (`\"`, `\\`, `\n`, `\t`, `\r`). Not a general JSON parser.
pub fn parse_drift_envelope(input: &str) -> Result<Vec<DriftEntry>, DriftParseError> {
    let mut p = JsonCursor::new(input);
    p.skip_ws();
    p.expect(b'{')?;
    p.skip_ws();
    let key = p.parse_string()?;
    if key != "invariants" {
        return Err(DriftParseError {
            message: format!("expected envelope key `invariants`, got `{key}`"),
        });
    }
    p.skip_ws();
    p.expect(b':')?;
    p.skip_ws();
    let entries = p.parse_drift_array()?;
    p.skip_ws();
    p.expect(b'}')?;
    // Trailing whitespace tolerated.
    Ok(entries)
}

// ---------------------------------------------------------------------------
// DEC-RAKI-002 Level 1 — `.hueraki/port/drift.json` envelope (DEFER-INV-L1-1).
//
// Canonical wire format for the `raki port` first-run drift baseline. Promoted
// here from a cli-local implementation (`hueraki-cli` `serialize_port_drift` /
// `parse_port_drift_envelope`) so the wire format's source of truth lives in
// `hueraki-spec` alongside the rest of the drift schema.
//
// On-disk shape (deterministic, spaceless — byte-compatible with what the cli
// currently writes):
//
// ```json
// {"schema":1,"invariants":[],"candidates":[
//   {"id":"INV-CAND-…","upstream_ref":"path:line","seam":"wire",
//    "kind":"feature-presence","detection":"heuristic","confidence":0,
//    "target_state":"not_linked"}
// ]}
// ```
//
//   * `invariants` is the existing hard-drift array (`DriftEntry`) that
//     [`parse_drift_envelope`] validates and that bears the `raki drift` exit
//     code. On a fresh port it is empty.
//   * `candidates` is candidate drift (unverified) — every entry carries
//     `detection` / `confidence` (the candidate-grading signal, DEC-RAKI-002,
//     DEFER-INV-L1-4) and `target_state` (currently only `not_linked`). It is
//     informational and never a hard `missing`.
//
// One schema (issue #174): an envelope without `"schema":1` is rejected,
// the walking-skeleton form `{"invariants":[…]}` and `{}` included, and a
// candidate object needs `detection` and `confidence` like every other
// field. Zero-deps: reuses the crate-private
// [`JsonCursor`] machinery, not a parallel scanner.
// ---------------------------------------------------------------------------

/// The one `schema` value of a port drift envelope: what
/// [`serialize_port_drift_envelope`] emits and the only value
/// [`parse_port_drift_envelope`] accepts (issue #174).
pub const PORT_DRIFT_SCHEMA_CURRENT: u32 = 1;

/// DoS bound enforced at parse time on the `candidates` and `invariants`
/// arrays of a port drift envelope. `.hueraki/port/drift.json` is
/// attacker-influenceable on-disk input (a hostile upstream repo could craft
/// it), so an unbounded array would let a crafted file exhaust memory before
/// any downstream validation runs. The cap fires *before* the over-limit push,
/// so it never allocates past the bound. 100k is generous for any real port
/// baseline — a genuine artifact carries tens, not tens of thousands, of
/// entries — while staying far below any size that threatens the process.
pub const MAX_PORT_DRIFT_CANDIDATES: usize = 100_000;

/// Reconciliation state of a candidate invariant in the port drift baseline.
///
/// Extensible: future states (e.g. `Linked`, `Stale`) add an enum arm plus an
/// `as_str` / `parse` line. Unknown labels are rejected on parse with a clear
/// error so a forward-incompatible artifact fails loudly rather than silently
/// dropping a candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateDriftStatus {
    /// Candidate has not yet been linked to an authored `REQ-INV-*` invariant.
    NotLinked,
}

impl CandidateDriftStatus {
    /// Stable snake_case label used in serialized form.
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateDriftStatus::NotLinked => "not_linked",
        }
    }

    /// Parse a snake_case label. Case-sensitive. Returns `None` for unknown
    /// labels; callers route `None` into a [`DriftParseError`].
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "not_linked" => Some(CandidateDriftStatus::NotLinked),
            _ => None,
        }
    }
}

/// One candidate-drift row in the port envelope. Mirrors the subset of an
/// [`Invariant`] that the first-run baseline carries plus a [`target_state`].
///
/// `detection` and `confidence` (DEC-RAKI-002 §Decision item 2/3) carry the
/// candidate-grading signal so a cross-product consumer reading `drift.json`
/// *alone* (without the candidate graph) keeps the detection-reach / strength
/// information: `detection` is how the candidate was found (graded
/// `Tag` > `Signature` > `Heuristic`) and `confidence` is the 0..=3 strength.
/// (DEFER-INV-L1-4.)
///
/// Serialized field order is fixed and deterministic:
/// `id, upstream_ref, seam, kind, detection, confidence, target_state` — the
/// two new fields sit between `kind` and `target_state`, mirroring their
/// placement on [`Invariant`] (between `kind` and `upstream-ref` there, but
/// here `upstream_ref` already precedes `kind`, so they follow `kind`).
///
/// Both fields are required: a `drift.json` candidate object that lacks
/// `detection` or `confidence` is refused by the parser (issue #174 removed
/// the former tolerant default of [`InvariantDetection::Heuristic`] and `0`),
/// so no candidate is read with a grade or strength it never stated. The
/// schema is not bumped (`schema` stays `1`); see
/// `port_drift_envelope_rejects_a_candidate_without_detection_or_confidence`.
///
/// [`target_state`]: CandidateDrift::target_state
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateDrift {
    /// Deterministic candidate id (e.g. `INV-CAND-<16hex>`).
    pub id: String,
    /// Provenance reference (file:line or symbol). Reuses the invariant
    /// `upstream_ref` convention — there is no separate provenance field.
    pub upstream_ref: String,
    /// Architectural seam the candidate touches.
    pub seam: InvariantSeam,
    /// Enforcement-intent category of the candidate.
    pub kind: InvariantKind,
    /// How the candidate was detected (DEC-RAKI-002 §item 2). Required.
    pub detection: InvariantDetection,
    /// Detection strength, 0..=3 (DEC-RAKI-002 §item 3, bounded by
    /// [`INVARIANT_CONFIDENCE_MAX`]). Required.
    pub confidence: u8,
    /// Reconciliation state (currently always `NotLinked` on a fresh port).
    pub target_state: CandidateDriftStatus,
}

/// The full `.hueraki/port/drift.json` envelope: the hard-drift `invariants`
/// array (exit-code-bearing) plus the informational `candidates` array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortDriftEnvelope {
    /// Wire schema version: always [`PORT_DRIFT_SCHEMA_CURRENT`] for a
    /// parsed envelope.
    pub schema: u32,
    /// Hard-drift rows (`DriftEntry`) — counted toward the `raki drift` exit
    /// code. Reuses the existing [`DriftEntry`] type unchanged.
    pub invariants: Vec<DriftEntry>,
    /// Candidate-drift rows — informational, never hard drift.
    pub candidates: Vec<CandidateDrift>,
}

/// Serialize a [`PortDriftEnvelope`] to deterministic, spaceless JSON.
///
/// Top-level key order `schema,invariants,candidates` with no spaces; candidate
/// field order `id,upstream_ref,seam,kind,detection,confidence,target_state`
/// (the `detection` / `confidence` grading signal — DEC-RAKI-002,
/// DEFER-INV-L1-4 — sits between `kind` and `target_state`). `confidence` is
/// emitted as a bare JSON number, `detection` as a quoted enum label. The
/// `invariants` array is delegated to [`drift_entries_to_json_array`] (itself
/// spaceless). Strings are escaped via the same JSON subset as the rest of the
/// drift schema.
pub fn serialize_port_drift_envelope(env: &PortDriftEnvelope) -> String {
    let mut out = String::new();
    out.push_str("{\"schema\":");
    out.push_str(&env.schema.to_string());
    out.push_str(",\"invariants\":");
    out.push_str(&drift_entries_to_json_array(&env.invariants));
    out.push_str(",\"candidates\":[");
    for (i, c) in env.candidates.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":\"");
        out.push_str(&json_escape(&c.id));
        out.push_str("\",\"upstream_ref\":\"");
        out.push_str(&json_escape(&c.upstream_ref));
        out.push_str("\",\"seam\":\"");
        out.push_str(c.seam.as_str());
        out.push_str("\",\"kind\":\"");
        out.push_str(c.kind.as_str());
        out.push_str("\",\"detection\":\"");
        out.push_str(c.detection.as_str());
        out.push_str("\",\"confidence\":");
        out.push_str(&c.confidence.to_string());
        out.push_str(",\"target_state\":\"");
        out.push_str(c.target_state.as_str());
        out.push_str("\"}");
    }
    out.push_str("]}");
    out
}

/// Parse a `.hueraki/port/drift.json` envelope into a typed
/// [`PortDriftEnvelope`].
///
/// Accepts the `{schema,invariants,candidates}` shape with `"schema":1` and
/// nothing else (issue #174): an envelope without the `schema` key, the
/// walking-skeleton form `{"invariants":[…]}` and the empty object `{}`
/// included, and one with another `schema` value, is rejected. The
/// `invariants` array is delegated verbatim to the strict [`parse_drift_envelope`]
/// (its `DriftEntry` validation is reused unchanged). Unknown top-level keys,
/// unknown candidate fields, and unknown `target_state` labels are rejected.
pub fn parse_port_drift_envelope(input: &str) -> Result<PortDriftEnvelope, DriftParseError> {
    let mut p = JsonCursor::new(input);
    p.skip_ws();
    p.expect(b'{')?;

    let mut schema: Option<u32> = None;
    let mut invariants: Option<Vec<DriftEntry>> = None;
    let mut candidates: Option<Vec<CandidateDrift>> = None;

    p.skip_ws();
    // The empty object `{}` has no `schema` key (issue #174).
    if p.peek() == Some(b'}') {
        return Err(missing_port_drift_schema());
    }

    loop {
        p.skip_ws();
        let key = p.parse_string()?;
        p.skip_ws();
        p.expect(b':')?;
        p.skip_ws();
        match key.as_str() {
            "schema" => {
                if schema.is_some() {
                    return Err(DriftParseError {
                        message: "duplicate key `schema`".to_string(),
                    });
                }
                schema = Some(p.parse_u32()?);
            }
            "invariants" => {
                if invariants.is_some() {
                    return Err(DriftParseError {
                        message: "duplicate key `invariants`".to_string(),
                    });
                }
                invariants = Some(p.parse_drift_array()?);
            }
            "candidates" => {
                if candidates.is_some() {
                    return Err(DriftParseError {
                        message: "duplicate key `candidates`".to_string(),
                    });
                }
                candidates = Some(p.parse_candidate_array()?);
            }
            other => {
                return Err(DriftParseError {
                    message: format!("unknown envelope key `{other}`"),
                });
            }
        }
        p.skip_ws();
        match p.bump() {
            Some(b',') => continue,
            Some(b'}') => break,
            Some(other) => {
                return Err(DriftParseError {
                    message: format!("expected `,` or `}}`, got `{}`", other as char),
                });
            }
            None => {
                return Err(DriftParseError {
                    message: "unterminated drift envelope".to_string(),
                });
            }
        }
    }

    let schema = schema.ok_or_else(missing_port_drift_schema)?;
    if schema != PORT_DRIFT_SCHEMA_CURRENT {
        return Err(DriftParseError {
            message: format!(
                "unsupported `schema` {schema} (expected {PORT_DRIFT_SCHEMA_CURRENT})"
            ),
        });
    }
    Ok(PortDriftEnvelope {
        schema,
        invariants: invariants.unwrap_or_default(),
        candidates: candidates.unwrap_or_default(),
    })
}

/// The error for a port drift envelope without the `schema` key.
fn missing_port_drift_schema() -> DriftParseError {
    DriftParseError {
        message: format!(
            "missing key `schema` (expected \"schema\":{PORT_DRIFT_SCHEMA_CURRENT}); \
             run `raki port` to write a current drift file"
        ),
    }
}

/// Escape a string for embedding in JSON. Per the limited subset above.
fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // Walking skeleton: emit other control chars verbatim;
            // production hardening tracked under REQ-INV-004 / 005.
            other => out.push(other),
        }
    }
    out
}

/// Tiny purpose-built JSON cursor for the drift schema. Not a general parser.
struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    fn new(input: &'a str) -> Self {
        JsonCursor {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if b == b' ' || b == b'\n' || b == b'\r' || b == b'\t' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect(&mut self, want: u8) -> Result<(), DriftParseError> {
        match self.bump() {
            Some(got) if got == want => Ok(()),
            Some(got) => Err(DriftParseError {
                message: format!(
                    "expected `{}` at byte {}, got `{}`",
                    want as char,
                    self.pos - 1,
                    got as char
                ),
            }),
            None => Err(DriftParseError {
                message: format!("expected `{}`, got end of input", want as char),
            }),
        }
    }

    fn parse_string(&mut self) -> Result<String, DriftParseError> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            match self.bump() {
                None => {
                    return Err(DriftParseError {
                        message: "unterminated string literal".to_string(),
                    });
                }
                Some(b'"') => return Ok(out),
                Some(b'\\') => match self.bump() {
                    Some(b'"') => out.push('"'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'n') => out.push('\n'),
                    Some(b'r') => out.push('\r'),
                    Some(b't') => out.push('\t'),
                    Some(b'/') => out.push('/'),
                    Some(other) => {
                        return Err(DriftParseError {
                            message: format!("unsupported escape `\\{}`", other as char),
                        });
                    }
                    None => {
                        return Err(DriftParseError {
                            message: "trailing backslash".to_string(),
                        });
                    }
                },
                // Non-escape, non-terminator byte: accumulate the whole
                // contiguous run as a UTF-8 slice. The cursor wraps a `&str`
                // so every byte sits on a valid codepoint, and the run
                // boundaries (`"` / `\`) are ASCII — never mid-codepoint.
                // Pushing `byte as char` here would split multi-byte
                // codepoints (each continuation byte → a spurious Latin-1
                // char), corrupting non-ASCII `id`/`upstream_ref`/`file`
                // values. (adversary long-tail: UTF-8 `b as char`.)
                Some(_) => {
                    let start = self.pos - 1;
                    while let Some(b) = self.peek() {
                        if b == b'"' || b == b'\\' {
                            break;
                        }
                        self.pos += 1;
                    }
                    let slice =
                        std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| {
                            DriftParseError {
                                message: "invalid UTF-8 in string literal".to_string(),
                            }
                        })?;
                    out.push_str(slice);
                }
            }
        }
    }

    fn parse_drift_array(&mut self) -> Result<Vec<DriftEntry>, DriftParseError> {
        self.expect(b'[')?;
        let mut out = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(out);
        }
        loop {
            self.skip_ws();
            // DoS bound: reject before the over-limit allocation, not after.
            if out.len() >= MAX_PORT_DRIFT_CANDIDATES {
                return Err(DriftParseError {
                    message: format!(
                        "invariants array exceeds maximum of {MAX_PORT_DRIFT_CANDIDATES} entries"
                    ),
                });
            }
            out.push(self.parse_drift_object()?);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b']') => return Ok(out),
                Some(other) => {
                    return Err(DriftParseError {
                        message: format!("expected `,` or `]`, got `{}`", other as char),
                    });
                }
                None => {
                    return Err(DriftParseError {
                        message: "unterminated array".to_string(),
                    });
                }
            }
        }
    }

    /// Parse a bare JSON unsigned-integer scalar (used for `schema`). Tolerates
    /// neither sign nor decimal point — the wire format only emits `0`/`1`.
    fn parse_u32(&mut self) -> Result<u32, DriftParseError> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(DriftParseError {
                message: "expected unsigned integer for `schema`".to_string(),
            });
        }
        let text =
            std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| DriftParseError {
                message: "non-utf8 in `schema` value".to_string(),
            })?;
        text.parse::<u32>().map_err(|_| DriftParseError {
            message: format!("`schema` value `{text}` is not a u32"),
        })
    }

    /// Parse a bare JSON unsigned-integer scalar for a candidate `confidence`
    /// (DEFER-INV-L1-4). Mirrors [`JsonCursor::parse_u32`] but parses to `u8`
    /// and reports a `confidence`-specific diagnostic. The range check
    /// (`<= INVARIANT_CONFIDENCE_MAX`) is applied by the caller. Tolerates
    /// neither sign nor decimal point — the wire format only emits `0..=3`.
    fn parse_confidence(&mut self) -> Result<u8, DriftParseError> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(DriftParseError {
                message: "expected unsigned integer for `confidence` in candidate".to_string(),
            });
        }
        let text =
            std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| DriftParseError {
                message: "non-utf8 in `confidence` value".to_string(),
            })?;
        text.parse::<u8>().map_err(|_| DriftParseError {
            message: format!("`confidence` value `{text}` is not a u8 in 0..=3"),
        })
    }

    /// Parse the `candidates` array into typed [`CandidateDrift`] values.
    fn parse_candidate_array(&mut self) -> Result<Vec<CandidateDrift>, DriftParseError> {
        self.expect(b'[')?;
        let mut out = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(out);
        }
        loop {
            self.skip_ws();
            // DoS bound: reject before the over-limit allocation, not after.
            if out.len() >= MAX_PORT_DRIFT_CANDIDATES {
                return Err(DriftParseError {
                    message: format!(
                        "candidates array exceeds maximum of {MAX_PORT_DRIFT_CANDIDATES} entries"
                    ),
                });
            }
            out.push(self.parse_candidate_object()?);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b']') => return Ok(out),
                Some(other) => {
                    return Err(DriftParseError {
                        message: format!("expected `,` or `]`, got `{}`", other as char),
                    });
                }
                None => {
                    return Err(DriftParseError {
                        message: "unterminated candidates array".to_string(),
                    });
                }
            }
        }
    }

    /// Parse a single candidate object. Validates `seam` / `kind` via the
    /// existing enum parsers, `detection` via [`InvariantDetection`], and
    /// `target_state` via [`CandidateDriftStatus`]. `confidence` is a bare JSON
    /// integer bounded by [`INVARIANT_CONFIDENCE_MAX`]. Unknown fields are
    /// rejected.
    ///
    /// Tolerant-default (DEFER-INV-L1-4): `detection` and `confidence` are
    /// optional. When a candidate object omits either (a pre-DEFER-INV-L1-4
    /// artifact), `detection` defaults to [`InvariantDetection::Heuristic`] and
    /// `confidence` to `0`. The duplicate-key guard still applies to both, and a
    /// present-but-invalid value (unknown detection, confidence > 3) is rejected.
    fn parse_candidate_object(&mut self) -> Result<CandidateDrift, DriftParseError> {
        self.expect(b'{')?;
        let mut id: Option<String> = None;
        let mut upstream_ref: Option<String> = None;
        let mut seam: Option<InvariantSeam> = None;
        let mut kind: Option<InvariantKind> = None;
        let mut detection: Option<InvariantDetection> = None;
        let mut confidence: Option<u8> = None;
        let mut target_state: Option<CandidateDriftStatus> = None;
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect(b':')?;
            self.skip_ws();
            // `confidence` is a bare JSON number; every other field is a quoted
            // string. Read the value inside the matched arm rather than
            // unconditionally before the match.
            match key.as_str() {
                "id" => {
                    if id.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `id` in candidate".to_string(),
                        });
                    }
                    id = Some(self.parse_string()?);
                }
                "upstream_ref" => {
                    if upstream_ref.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `upstream_ref` in candidate".to_string(),
                        });
                    }
                    upstream_ref = Some(self.parse_string()?);
                }
                "seam" => {
                    if seam.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `seam` in candidate".to_string(),
                        });
                    }
                    let value = self.parse_string()?;
                    seam = Some(InvariantSeam::parse(&value).ok_or_else(|| DriftParseError {
                        message: format!("unknown seam `{value}` in candidate"),
                    })?);
                }
                "kind" => {
                    if kind.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `kind` in candidate".to_string(),
                        });
                    }
                    let value = self.parse_string()?;
                    kind = Some(InvariantKind::parse(&value).ok_or_else(|| DriftParseError {
                        message: format!("unknown kind `{value}` in candidate"),
                    })?);
                }
                "detection" => {
                    if detection.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `detection` in candidate".to_string(),
                        });
                    }
                    let value = self.parse_string()?;
                    detection =
                        Some(
                            InvariantDetection::parse(&value).ok_or_else(|| DriftParseError {
                                message: format!("unknown detection `{value}` in candidate"),
                            })?,
                        );
                }
                "confidence" => {
                    if confidence.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `confidence` in candidate".to_string(),
                        });
                    }
                    let value = self.parse_confidence()?;
                    if value > INVARIANT_CONFIDENCE_MAX {
                        return Err(DriftParseError {
                            message: format!(
                                "confidence {value} out of range (max {INVARIANT_CONFIDENCE_MAX}) in candidate"
                            ),
                        });
                    }
                    confidence = Some(value);
                }
                "target_state" => {
                    if target_state.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `target_state` in candidate".to_string(),
                        });
                    }
                    let value = self.parse_string()?;
                    target_state = Some(CandidateDriftStatus::parse(&value).ok_or_else(|| {
                        DriftParseError {
                            message: format!("unknown target_state `{value}` in candidate"),
                        }
                    })?);
                }
                other => {
                    return Err(DriftParseError {
                        message: format!("unknown field `{other}` in candidate"),
                    });
                }
            }
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b'}') => break,
                Some(other) => {
                    return Err(DriftParseError {
                        message: format!("expected `,` or `}}`, got `{}`", other as char),
                    });
                }
                None => {
                    return Err(DriftParseError {
                        message: "unterminated candidate object".to_string(),
                    });
                }
            }
        }
        Ok(CandidateDrift {
            id: id.ok_or_else(|| DriftParseError {
                message: "missing field `id` in candidate".to_string(),
            })?,
            upstream_ref: upstream_ref.ok_or_else(|| DriftParseError {
                message: "missing field `upstream_ref` in candidate".to_string(),
            })?,
            seam: seam.ok_or_else(|| DriftParseError {
                message: "missing field `seam` in candidate".to_string(),
            })?,
            kind: kind.ok_or_else(|| DriftParseError {
                message: "missing field `kind` in candidate".to_string(),
            })?,
            detection: detection.ok_or_else(|| DriftParseError {
                message: "missing field `detection` in candidate".to_string(),
            })?,
            confidence: confidence.ok_or_else(|| DriftParseError {
                message: "missing field `confidence` in candidate".to_string(),
            })?,
            target_state: target_state.ok_or_else(|| DriftParseError {
                message: "missing field `target_state` in candidate".to_string(),
            })?,
        })
    }

    fn parse_drift_object(&mut self) -> Result<DriftEntry, DriftParseError> {
        self.expect(b'{')?;
        let mut invariant_id: Option<String> = None;
        let mut status: Option<DriftStatus> = None;
        let mut evidence: Option<String> = None;
        let mut location: Option<String> = None;
        let mut severity: Option<String> = None;
        loop {
            self.skip_ws();
            // empty object {} not expected by schema, but tolerate the comma
            // boundary case
            if self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect(b':')?;
            self.skip_ws();
            let value = self.parse_string()?;
            match key.as_str() {
                "invariant_id" => {
                    if invariant_id.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `invariant_id` in drift entry".to_string(),
                        });
                    }
                    invariant_id = Some(value);
                }
                "status" => {
                    if status.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `status` in drift entry".to_string(),
                        });
                    }
                    status = Some(DriftStatus::parse(&value).ok_or_else(|| DriftParseError {
                        message: format!("unknown status `{value}`"),
                    })?);
                }
                "evidence" => {
                    if evidence.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `evidence` in drift entry".to_string(),
                        });
                    }
                    evidence = Some(value);
                }
                "location" => {
                    if location.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `location` in drift entry".to_string(),
                        });
                    }
                    location = Some(value);
                }
                "severity" => {
                    if severity.is_some() {
                        return Err(DriftParseError {
                            message: "duplicate key `severity` in drift entry".to_string(),
                        });
                    }
                    severity = Some(value);
                }
                other => {
                    return Err(DriftParseError {
                        message: format!("unknown field `{other}` in drift entry"),
                    });
                }
            }
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b'}') => break,
                Some(other) => {
                    return Err(DriftParseError {
                        message: format!("expected `,` or `}}`, got `{}`", other as char),
                    });
                }
                None => {
                    return Err(DriftParseError {
                        message: "unterminated object".to_string(),
                    });
                }
            }
        }
        Ok(DriftEntry {
            invariant_id: invariant_id.ok_or_else(|| DriftParseError {
                message: "missing field `invariant_id`".to_string(),
            })?,
            status: status.ok_or_else(|| DriftParseError {
                message: "missing field `status`".to_string(),
            })?,
            evidence: evidence.ok_or_else(|| DriftParseError {
                message: "missing field `evidence`".to_string(),
            })?,
            location: location.ok_or_else(|| DriftParseError {
                message: "missing field `location`".to_string(),
            })?,
            severity: severity.ok_or_else(|| DriftParseError {
                message: "missing field `severity`".to_string(),
            })?,
        })
    }
}

/// Result of [`Store::promote_invariant`] (DEC-RAKI-003 D2 — create-only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromoteOutcome {
    /// The id was absent; the invariant was inserted at `status: proposed`.
    Inserted,
    /// The id already existed and both its and the incoming
    /// `source_candidate_id` were the same `Some(_)` — a true re-promote of
    /// the same candidate, so a no-op. The existing block (status, lineage,
    /// every field) is left untouched. A `None` on either side is a conflict,
    /// not a no-op.
    NoOp,
}

/// What [`Store::attach_lineage`] did to the lineage set, independent of any
/// status change (DEC-RAKI-003 D3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachEntryAction {
    /// No prior entry shared the identity key; a new [`LineageEntry`] was
    /// appended.
    Appended,
    /// An entry with the same identity key (`file`, `line_start`, `line_end`,
    /// `symbol`; for a symbol-anchored span `file` and `symbol`) already
    /// existed; it was refreshed in place (evidence / attributed_by / date,
    /// and for a symbol-anchored span the line range and digest) — no new
    /// entry, no count change.
    UpdatedInPlace,
    /// [`Store::attach_lineage_replacing`] found exactly one line-range span
    /// of the invariant in the file, with a different identity key, and
    /// stored the new entry in its place (issue #102, ADR-0010) — no count
    /// change. Carries the span that was replaced.
    Replaced {
        /// First line of the replaced span.
        line_start: u32,
        /// Last line of the replaced span.
        line_end: u32,
        /// Symbol label of the replaced span, if it had one.
        symbol: Option<String>,
    },
}

/// Result of [`Store::attach_lineage`] (DEC-RAKI-003 D3). Reports both the
/// lineage-set action and the status transition (if any) so the cli can render
/// the right message ("attached, flipped to implemented" vs "span appended" vs
/// "evidence refreshed").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachOutcome {
    /// What happened to the lineage set.
    pub entry_action: AttachEntryAction,
    /// `Some((from, to))` when the invariant's status changed
    /// (`proposed → implemented`, or `deferred → implemented` since
    /// ADR-0007); `None` when it was unchanged (already `implemented`).
    pub status_change: Option<(InvariantStatus, InvariantStatus)>,
}

/// Result of [`Store::defer_invariant`] (issue #93, ADR-0007).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferOutcome {
    /// The id was not in the store; the supplied record was inserted as
    /// `deferred`.
    Created,
    /// An existing invariant is now `deferred` with the given trigger. `from`
    /// is its previous status: `proposed`, or `deferred` for a re-defer that
    /// replaced the trigger.
    Deferred {
        /// The status before the call.
        from: InvariantStatus,
    },
}

/// Result of [`Store::detach_lineage`] (DEC-RAKI-003 D3).
///
/// DEC-RAKI-004 T: the former `removed: bool` field was removed — it was always
/// `true` on the `Ok` path (a missing entry returns `Err(LineageNotFound)`), so
/// it carried no information. A successful detach is now communicated by the
/// `Ok` itself; only the status side-effect remains observable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetachOutcome {
    /// `Some((from, to))` when removing the last lineage entry of an
    /// `implemented` invariant demoted it (`implemented → proposed`); `None`
    /// when no status change occurred.
    pub demoted: Option<(InvariantStatus, InvariantStatus)>,
}

/// Result of [`Store::remove_invariant`] (DEFER-INV-L4-2 — promote-correction
/// path). Reports how many lineage entries were cascade-removed alongside the
/// invariant so the cli can render "removed REQ-INV-X and N lineage span(s)".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveOutcome {
    /// Number of lineage entries (whose `invariant_id` matched the removed
    /// invariant) that were cascade-removed. `0` when the invariant had no
    /// attached lineage.
    pub lineage_entries_removed: usize,
}

/// Read-only view over `.hueraki/store/invariants.txt` and
/// `.hueraki/store/lineage.txt`.
///
/// Layout (walking skeleton):
///
/// ```text
/// <Invariant::to_block output>
/// <blank line>
/// <Invariant::to_block output>
/// ```
///
/// `Store::open` is tolerant: if the directory or either file is absent, an
/// empty store / empty lineage view is returned. Only IO failures on an
/// *existing* file and parse failures on its content surface as [`StoreError`].
#[derive(Debug, Clone)]
pub struct Store {
    invariants: Vec<Invariant>,
    lineage: Vec<LineageEntry>,
    /// Recorded upstream root for store-only confinement (RT-HUERAKI-1 tighter
    /// fix, DEFER-RT-HUERAKI-1-RESID). Written at `port`/`promote` time via
    /// [`Store::set_port_upstream_root`] and stored as a `type: store_meta`
    /// block in `store.txt`. `None` for legacy stores that predate this field
    /// — callers MUST fall back to `workspace_roots_for_store` when `None`
    /// (back-compat contract: existing behavior is preserved).
    port_upstream_root: Option<String>,
}

/// Hard cap on the byte size of any single backing store file
/// (`store.txt` / `invariants.txt` / `lineage.txt`) that [`Store::open`] will
/// read into memory (RT-HUERAKI-2, CWE-400 / CWE-789).
///
/// `Store::open` is the **native binding entry point for in-process consumers**
/// (hosts embedding `hueraki-spec`). Its rustdoc concedes an
/// eager whole-file load. An attacker who can place a multi-GB
/// `.hueraki/store/store.txt` would otherwise force an unbounded allocation in a
/// **long-lived host process**, OOM-killing it — a far larger blast radius than
/// a one-shot CLI run. We therefore stat the file first and refuse to read any
/// store file larger than this cap, surfacing a typed [`StoreError::Io`] (which
/// the cli already maps to its store-IO exit band) instead of allocating.
///
/// 64 MiB is generous for a real store: store records are short text blocks, so
/// a 64 MiB store is already far beyond any plausible living-spec size. Pick a
/// cap an order of magnitude above realistic stores so legitimate use never
/// trips it while still bounding the allocation hard.
pub const MAX_STORE_BYTES: u64 = 64 * 1024 * 1024;

impl Store {
    /// Capped read of one backing store file (RT-HUERAKI-2). Stats the file
    /// FIRST and refuses — without allocating — when its logical size exceeds
    /// [`MAX_STORE_BYTES`], so an attacker-controlled oversized store cannot
    /// OOM an in-process binding consumer. The caller has already confirmed the
    /// path `exists()`. A genuinely-missing-by-now file or a stat/read error
    /// folds into [`StoreError::Io`] exactly as the prior bare `read_to_string`
    /// did, so error classification downstream is unchanged.
    fn read_store_file_capped(path: &std::path::Path) -> Result<String, StoreError> {
        let meta = std::fs::metadata(path)?;
        let len = meta.len();
        if len > MAX_STORE_BYTES {
            return Err(StoreError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "store file `{}` is {len} bytes, exceeding the {} byte cap \
                     (MAX_STORE_BYTES) — refusing to load (RT-HUERAKI-2); split \
                     or prune the store",
                    path.display(),
                    MAX_STORE_BYTES
                ),
            )));
        }
        Ok(std::fs::read_to_string(path)?)
    }

    /// The version of this store (ADR-0012 §3): [`content_version`] of the
    /// `store.txt` bytes [`Store::save`] writes for it. Equal stores have
    /// equal versions. An empty store has the version of the format marker
    /// line, which is all its `store.txt` holds; a store that is not on disk
    /// at all has the version of zero bytes ([`Store::open_with_version`]).
    pub fn version(&self) -> String {
        content_version(self.render_combined().as_bytes())
    }

    /// [`Store::open`] together with the version of what is on disk
    /// (ADR-0012 §3). With a `store.txt` the version is [`content_version`] of
    /// its bytes as they are, read once for both results. With the two
    /// legacy files it is the version of the `store.txt` the first save
    /// would write. With no store file at all (no directory, or an empty
    /// one) it is the version of zero bytes: nothing is on disk, and the
    /// format marker is written by the first save.
    pub fn open_with_version(path: &std::path::Path) -> Result<(Self, String), StoreError> {
        let combined_file = path.join("store.txt");
        if combined_file.exists() {
            let contents = Self::read_store_file_capped(&combined_file)?;
            let version = content_version(contents.as_bytes());
            return Ok((Self::from_combined(&contents)?, version));
        }
        let legacy = ["invariants.txt", "lineage.txt"]
            .iter()
            .any(|name| path.join(name).exists());
        let store = Self::open(path)?;
        let version = if legacy {
            store.version()
        } else {
            content_version(b"")
        };
        Ok((store, version))
    }

    /// Open the store rooted at `path` (typically `.hueraki/store/`).
    ///
    /// **Read precedence (DEC-RAKI-004 D2 — amends DEC-RAKI-003 D6):** if the
    /// combined `store.txt` exists it is **authoritative** and the legacy
    /// `invariants.txt` / `lineage.txt` are ignored entirely. Otherwise the
    /// store falls back to reading the two legacy files (the old behavior). This
    /// dual-read is the migration bridge: a store written by the old code reads
    /// fine here, and the first `save` upgrades it to `store.txt`.
    ///
    /// * Missing directory / missing `store.txt` *and* missing legacy files
    ///   → empty store / empty lineage, `Ok` (graceful degradation, REQ-INV-040).
    /// * IO error on an existing file → `Err(StoreError::Io)`.
    /// * Parse error on any record → `Err(StoreError::Parse)` or
    ///   `Err(StoreError::LineageParse)`.
    pub fn open(path: &std::path::Path) -> Result<Self, StoreError> {
        let combined_file = path.join("store.txt");
        if combined_file.exists() {
            // RT-HUERAKI-2: size-capped read (the binding OOM site).
            let contents = Self::read_store_file_capped(&combined_file)?;
            return Self::from_combined(&contents);
        }

        // Legacy fallback: two separate files (pre-DEC-RAKI-004 layout).
        let invariants_file = path.join("invariants.txt");
        let mut invariants = Vec::new();
        if invariants_file.exists() {
            // RT-HUERAKI-2: same size cap on the legacy invariants file.
            let contents = Self::read_store_file_capped(&invariants_file)?;
            for block in split_blocks(&contents) {
                let trimmed = block.trim();
                if trimmed.is_empty() {
                    continue;
                }
                invariants.push(Invariant::parse(trimmed)?);
            }
        }

        let lineage_file = path.join("lineage.txt");
        let mut lineage = Vec::new();
        if lineage_file.exists() {
            // RT-HUERAKI-2: same size cap on the legacy lineage file.
            let contents = Self::read_store_file_capped(&lineage_file)?;
            for block in split_blocks(&contents) {
                let trimmed = block.trim();
                if trimmed.is_empty() {
                    continue;
                }
                lineage.push(LineageEntry::parse(trimmed)?);
            }
        }

        Ok(Store {
            invariants,
            lineage,
            port_upstream_root: None,
        })
    }

    /// Parse combined `store.txt` content (DEC-RAKI-004 D2). Blocks are
    /// separated by blank lines; each block's FIRST line is a `type:`
    /// discriminator (`invariant` or `lineage`). We dispatch on `type:` BEFORE
    /// calling the per-record parser, then hand the WHOLE block (including the
    /// `type:` line) to `Invariant::parse` / `LineageEntry::parse` — those
    /// parsers ignore the unknown `type` key (it is never `take_required`), so
    /// no stripping is needed and the round-trip stays simple. A block missing a
    /// `type:` line is a hard parse error (a corrupt store.txt must not be
    /// silently guessed at).
    fn from_combined(contents: &str) -> Result<Self, StoreError> {
        let mut invariants = Vec::new();
        let mut lineage = Vec::new();
        let mut port_upstream_root: Option<String> = None;
        for block in split_blocks(contents) {
            let mut trimmed = block.trim();
            if let Some((format, rest)) = store_format_marker(trimmed) {
                if format != STORE_FORMAT {
                    return Err(StoreError::Parse(InvariantParseError {
                        message: format!(
                            "{UNKNOWN_FORMAT_MARKER} `format: {format}` in store.txt \
                             (this raki reads `format: {STORE_FORMAT}`)"
                        ),
                    }));
                }
                // A marker without a blank line after it: the rest of the
                // block is a record.
                trimmed = rest.trim();
            }
            if trimmed.is_empty() {
                continue;
            }
            match combined_block_type(trimmed) {
                Some("invariant") => invariants.push(Invariant::parse(trimmed)?),
                Some("lineage") => lineage.push(LineageEntry::parse(trimmed)?),
                Some("store_meta") => {
                    // Optional metadata block — parsed tolerantly. Unknown keys
                    // within the block are silently skipped (forward-compat).
                    // Last-write-wins if multiple store_meta blocks appear (not
                    // expected in a well-formed file, but not a hard error).
                    if let Some(root) = parse_store_meta_block(trimmed) {
                        port_upstream_root = Some(root);
                    }
                }
                Some(other) => {
                    return Err(StoreError::Parse(InvariantParseError {
                        message: format!(
                            "store.txt block has unknown `type: {other}` \
                             (expected `invariant`, `lineage`, or `store_meta`)"
                        ),
                    }));
                }
                None => {
                    return Err(StoreError::Parse(InvariantParseError {
                        message: "store.txt block is missing its leading `type:` \
                                  discriminator line"
                            .to_string(),
                    }));
                }
            }
        }
        Ok(Store {
            invariants,
            lineage,
            port_upstream_root,
        })
    }

    /// Look up a single invariant by `REQ-INV-*` id. `None` when absent.
    pub fn get(&self, id: &str) -> Option<&Invariant> {
        self.invariants.iter().find(|i| i.id == id)
    }

    /// All loaded invariants in file order.
    pub fn all(&self) -> &[Invariant] {
        &self.invariants
    }

    /// All lineage entries for a given invariant id, in file order.
    /// Returns an empty slice when nothing is recorded.
    ///
    /// REQ-INV-004 forward query (invariant → code spans).
    pub fn lineage(&self, invariant_id: &str) -> Vec<&LineageEntry> {
        self.lineage
            .iter()
            .filter(|e| e.invariant_id == invariant_id)
            .collect()
    }

    /// All lineage entries pointing at the given file path. Reverse query
    /// (file → invariants depending on this file).
    ///
    /// REQ-INV-004 reverse query.
    pub fn lineage_for_file(&self, path: &str) -> Vec<&LineageEntry> {
        self.lineage.iter().filter(|e| e.file == path).collect()
    }

    /// All loaded lineage entries in file order. Convenience accessor for
    /// downstream consumers (e.g. REQ-INV-005 closure-check oracle).
    pub fn lineage_all(&self) -> &[LineageEntry] {
        &self.lineage
    }

    // -----------------------------------------------------------------------
    // DEFER-RT-HUERAKI-1-RESID — recorded upstream root for store-only
    // confinement (RT-HUERAKI-1 tighter fix, step A schema primitive).
    // -----------------------------------------------------------------------

    /// Return the upstream root recorded in store metadata, or `None` for
    /// legacy stores that predate this field.
    ///
    /// **Fallback contract (cli step B):** when `None`, the cli MUST fall back
    /// to `workspace_roots_for_store` — preserving the existing behavior and
    /// the pinned drift-advisory test contract. When `Some(root)`, the cli
    /// SHOULD use ONLY that path as the confinement root, replacing the broader
    /// workspace-parent heuristic with the recorded, legitimate upstream tree.
    pub fn port_upstream_root(&self) -> Option<&str> {
        self.port_upstream_root.as_deref()
    }

    /// Record the upstream tree of the last `raki port` run in store metadata.
    ///
    /// Since ADR-0006 `raki port` passes the upstream directory **relative to
    /// the port target** (`.`, `src`, `../upstream`, `/` separators), so the
    /// committed store holds no machine-specific path. A store written by an
    /// older raki may still hold an absolute path; it parses unchanged. The
    /// value is audit data: it never widens read confinement. Persisted via
    /// [`Store::save`] as a `type: store_meta` block in `store.txt`.
    /// Idempotent: the last call before `save` wins.
    pub fn set_port_upstream_root(&mut self, root: String) {
        self.port_upstream_root = Some(root);
    }

    /// Drop the recorded upstream root, so [`Store::save`] writes no
    /// `store_meta` block. `raki port` calls this when the upstream cannot be
    /// expressed relative to the target (ADR-0006): no line is better than an
    /// absolute one.
    pub fn clear_port_upstream_root(&mut self) {
        self.port_upstream_root = None;
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-003 — spec-store write capability (W-L1).
    //
    // `open` stays read-only-by-contract; mutation goes through the three
    // methods below and is persisted only by an explicit `save`. The in-memory
    // `Store` is the curated projection; the cli layer is responsible for
    // calling `save` after a successful mutation (so a dry-run can mutate then
    // discard).
    // -----------------------------------------------------------------------

    /// Promote a port candidate into the spec store as a tracked invariant
    /// (DEC-RAKI-003 D2 — **create-only**).
    ///
    /// * If `inv.id` is absent: the invariant is inserted. Its `status` MUST be
    ///   `proposed` (a freshly promoted invariant is unproven) — otherwise
    ///   [`StoreError::InvalidPromoteStatus`].
    /// * If `inv.id` is present and BOTH the existing block and the incoming
    ///   invariant carry the same `source_candidate_id: Some(_)`:
    ///   [`PromoteOutcome::NoOp`] — the existing block (status, lineage, all
    ///   fields) is left **untouched**.
    /// * If `inv.id` is present and the `source_candidate_id`s differ, OR
    ///   either side is `None` (no shared provenance — including a promote
    ///   landing on a hand-authored id): [`StoreError::IdConflict`] (no silent
    ///   merge, no silent no-op).
    ///
    /// Promotion NEVER changes an existing invariant's `status` or lineage —
    /// it cannot demote an already-`implemented` / `deferred` invariant.
    pub fn promote_invariant(&mut self, inv: Invariant) -> Result<PromoteOutcome, StoreError> {
        if let Some(existing) = self.invariants.iter().find(|i| i.id == inv.id) {
            // Create-only: an existing id is a no-op iff BOTH sides carry the
            // SAME `Some(_)` provenance — a true re-promote of the same
            // candidate. A `None` on either side means there is no shared
            // candidate identity to vouch for the collision, so it is a
            // conflict (no silent merge). In particular `None == None`
            // (hand-authored id, no provenance) is NOT a match: a promote
            // landing on a hand-authored id must error, never silently no-op.
            if let (Some(existing_src), Some(incoming_src)) =
                (&existing.source_candidate_id, &inv.source_candidate_id)
            {
                if existing_src == incoming_src {
                    return Ok(PromoteOutcome::NoOp);
                }
            }
            return Err(StoreError::IdConflict {
                id: inv.id,
                existing_source: existing.source_candidate_id.clone(),
                incoming_source: inv.source_candidate_id,
            });
        }
        if inv.status != InvariantStatus::Proposed {
            return Err(StoreError::InvalidPromoteStatus {
                id: inv.id,
                status: inv.status.as_str(),
            });
        }
        self.invariants.push(inv);
        Ok(PromoteOutcome::Inserted)
    }

    /// Attach a lineage entry to an invariant, applying the DEC-RAKI-003 D3
    /// status-transition table and identity-key semantics.
    ///
    /// * The invariant MUST already be in the store (promote first); else
    ///   [`StoreError::InvariantNotFound`].
    /// * Status gate (transition table, amended by ADR-0007):
    ///   `proposed → implemented`; `deferred → implemented`, clearing
    ///   `defer_trigger` and `defer_by` (the planned work is done, so the
    ///   trigger no longer applies); `implemented` stays `implemented`;
    ///   `invalid` is **rejected** with [`StoreError::RejectedStatus`].
    /// * Identity key = (`file`, `line_start`, `line_end`, `symbol`). An entry
    ///   for the same invariant id sharing the key is refreshed in place
    ///   ([`AttachEntryAction::UpdatedInPlace`]); a different key is appended
    ///   ([`AttachEntryAction::Appended`]).
    /// * A symbol-anchored entry ([`LineageAnchor::Symbol`], issue #101) has
    ///   the identity key (`file`, `symbol`): its line range is where the
    ///   symbol was last found, so attaching it again after the symbol moved
    ///   refreshes the one entry. It never shares a key with a line-range
    ///   entry.
    ///
    /// The status check runs *before* any lineage mutation, so a rejected
    /// attach leaves the store unchanged.
    pub fn attach_lineage(&mut self, entry: LineageEntry) -> Result<AttachOutcome, StoreError> {
        self.attach_lineage_with_title(entry, None)
    }

    /// [`Store::attach_lineage`] that can also give a deferred invariant its
    /// real title at the moment its work lands (issue #95, ADR-0007).
    ///
    /// With `title: None` this is exactly [`Store::attach_lineage`]. With
    /// `Some(title)`:
    ///
    /// * the existing errors come first: an unknown id is
    ///   [`StoreError::InvariantNotFound`], an `invalid` invariant is
    ///   [`StoreError::RejectedStatus`];
    /// * the invariant must be `deferred`, else
    ///   [`StoreError::TitleRejected`] (`proposed` or `implemented`): the
    ///   title is replaced only on the `deferred → implemented` move;
    /// * the title is stored trimmed; one that is empty after the trim or
    ///   holds a control character is refused with
    ///   [`StoreError::DeferRejected`] (the store is one `key: value` per
    ///   line). The cli validates the title before it opens the store.
    ///
    /// Every check runs before any mutation, so an error leaves the store
    /// unchanged (no lineage entry added or refreshed, no title change), and
    /// the title is set together with the status flip: no path leaves the new
    /// title on a `deferred` invariant. Memory only; the caller persists via
    /// [`Store::save`].
    pub fn attach_lineage_with_title(
        &mut self,
        entry: LineageEntry,
        title: Option<&str>,
    ) -> Result<AttachOutcome, StoreError> {
        self.attach_lineage_inner(entry, title, false)
    }

    /// [`Store::attach_lineage_with_title`] in replace mode (issue #102,
    /// ADR-0010): the new line-range span takes the place of the one
    /// line-range span the invariant already has in the same file, so a span
    /// whose code moved is corrected in one step instead of a detach and an
    /// attach.
    ///
    /// The candidates are the entries of `entry.invariant_id` with
    /// `entry.file` and a line-range anchor ([`LineageAnchor::Lines`]). A
    /// span of another invariant, a span in another file and a
    /// symbol-anchored span (which already follows its symbol) are neither
    /// removed nor counted.
    ///
    /// * no candidate: the entry is appended, exactly as without replace
    ///   ([`AttachEntryAction::Appended`]);
    /// * one candidate with the entry's identity key: it is refreshed in
    ///   place ([`AttachEntryAction::UpdatedInPlace`]);
    /// * one candidate with another key: the entry is stored in its place
    ///   ([`AttachEntryAction::Replaced`] carries the old range). When
    ///   `entry.claim` is `None` the claim link of the replaced span is kept;
    ///   every other field comes from `entry`;
    /// * two or more candidates: [`StoreError::AmbiguousReplace`] listing
    ///   them.
    ///
    /// The errors of [`Store::attach_lineage_with_title`] come first, and
    /// every check runs before any mutation: an error leaves the store
    /// unchanged, in particular the old span is not removed. An entry that is
    /// not a line-range span is attached as without replace. Memory only; the
    /// caller persists via [`Store::save`].
    pub fn attach_lineage_replacing(
        &mut self,
        entry: LineageEntry,
        title: Option<&str>,
    ) -> Result<AttachOutcome, StoreError> {
        self.attach_lineage_inner(entry, title, true)
    }

    /// Shared body of the attach forms. `replace` selects the issue #102
    /// rule of [`Store::attach_lineage_replacing`].
    fn attach_lineage_inner(
        &mut self,
        mut entry: LineageEntry,
        title: Option<&str>,
        replace: bool,
    ) -> Result<AttachOutcome, StoreError> {
        let inv_idx = self
            .invariants
            .iter()
            .position(|i| i.id == entry.invariant_id)
            .ok_or_else(|| StoreError::InvariantNotFound(entry.invariant_id.clone()))?;

        // Status gate first (no mutation on rejection).
        let current = self.invariants[inv_idx].status;
        if current == InvariantStatus::Invalid {
            return Err(StoreError::RejectedStatus {
                id: entry.invariant_id,
                status: current.as_str(),
            });
        }

        // Title gate (issue #95), still before any mutation: a title is only
        // accepted on the deferred → implemented move.
        let title = match title {
            None => None,
            Some(raw) => {
                if current != InvariantStatus::Deferred {
                    return Err(StoreError::TitleRejected {
                        id: entry.invariant_id,
                        status: current.as_str(),
                    });
                }
                let trimmed = raw.trim();
                if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
                    return Err(StoreError::DeferRejected {
                        id: entry.invariant_id,
                        reason: "the title must not be empty or hold a control character"
                            .to_string(),
                    });
                }
                Some(trimmed.to_string())
            }
        };

        // Identity-key match within the same invariant id.
        let key = lineage_identity_key(&entry);
        let existing_idx = self
            .lineage
            .iter()
            .position(|e| e.invariant_id == entry.invariant_id && lineage_identity_key(e) == key);

        // Replace gate (issue #102), the last check before any mutation:
        // the line-range spans of this invariant in this file decide between
        // append (none), replace (one) and a refusal (two or more).
        let mut replaced_idx = None;
        if replace && entry.anchor == LineageAnchor::Lines {
            let candidates: Vec<usize> = self
                .lineage
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.invariant_id == entry.invariant_id
                        && e.file == entry.file
                        && e.anchor == LineageAnchor::Lines
                })
                .map(|(idx, _)| idx)
                .collect();
            match candidates.as_slice() {
                [] => {}
                // The one span already has the new key: a refresh in place.
                [only] if Some(*only) == existing_idx => {}
                [only] => replaced_idx = Some(*only),
                _ => {
                    return Err(StoreError::AmbiguousReplace {
                        id: entry.invariant_id,
                        file: entry.file,
                        spans: candidates
                            .iter()
                            .map(|&idx| self.lineage[idx].clone())
                            .collect(),
                    });
                }
            }
        }

        let entry_action = match (replaced_idx, existing_idx) {
            (Some(idx), _) => {
                let old = &self.lineage[idx];
                let action = AttachEntryAction::Replaced {
                    line_start: old.line_start,
                    line_end: old.line_end,
                    symbol: old.symbol.clone(),
                };
                // The claim link survives a move of the code; only an
                // explicit new claim changes it.
                if entry.claim.is_none() {
                    entry.claim = old.claim.clone();
                }
                // Issue #155: so does the span kind.
                if entry.span_kind.is_none() {
                    entry.span_kind = old.span_kind;
                }
                self.lineage[idx] = entry;
                action
            }
            (None, Some(idx)) => {
                // Update in place: refresh evidence / attributed_by / date.
                // file/line/symbol are the key and are already equal (for a
                // symbol-anchored entry the line range is refreshed too).
                self.lineage[idx] = entry;
                AttachEntryAction::UpdatedInPlace
            }
            (None, None) => {
                self.lineage.push(entry);
                AttachEntryAction::Appended
            }
        };

        // Status transition (after lineage mutation succeeds).
        let status_change = match current {
            InvariantStatus::Proposed | InvariantStatus::Deferred => {
                let inv = &mut self.invariants[inv_idx];
                inv.status = InvariantStatus::Implemented;
                // ADR-0007: an implemented invariant carries no defer data.
                inv.defer_trigger = None;
                inv.defer_by = None;
                // Issue #95: `title` is `Some` only when `current` is
                // `deferred` (gate above), so it lands with the flip.
                if let Some(title) = title {
                    inv.title = title;
                }
                Some((current, InvariantStatus::Implemented))
            }
            InvariantStatus::Implemented | InvariantStatus::Invalid => None,
        };

        Ok(AttachOutcome {
            entry_action,
            status_change,
        })
    }

    /// Mark an invariant's work as planned (issue #93, ADR-0007): set
    /// `status: deferred` with a trigger and the attribution of who deferred.
    ///
    /// * `id` in the store and `proposed` or `deferred`: the status becomes
    ///   `deferred`, `defer_trigger` and `defer_by` are replaced by the given
    ///   values ([`DeferOutcome::Deferred`] carries the previous status). No
    ///   other field of the invariant, no other invariant and no lineage
    ///   entry changes. `create` is ignored.
    /// * `id` in the store and `implemented` or `invalid`:
    ///   [`StoreError::RejectedStatus`]. An implemented invariant is demoted
    ///   with `raki lineage attach --remove` first; an invalid one is not planned work.
    /// * `claim` given for an existing invariant: equal to the stored claim
    ///   link it is accepted, on an invariant without a link it sets the link,
    ///   and a different stored link is [`StoreError::DeferRejected`]. The
    ///   caller validates the claim id against the spec.
    /// * `id` not in the store: `create` is inserted with `status: deferred`,
    ///   the trigger and the attribution ([`DeferOutcome::Created`]); without
    ///   `create`, [`StoreError::InvariantNotFound`]. A `create` whose id is
    ///   not `id` is [`StoreError::DeferRejected`].
    ///
    /// `trigger` and `by` are stored trimmed and must not be empty after the
    /// trim ([`StoreError::DeferRejected`]): closure only accepts a
    /// `deferred` invariant with a non-empty trigger. Every check runs before
    /// any mutation, so an error leaves the store unchanged. Like the other
    /// mutators this changes memory only; the caller persists via
    /// [`Store::save`].
    pub fn defer_invariant(
        &mut self,
        id: &str,
        trigger: &str,
        by: &str,
        claim: Option<&str>,
        create: Option<Invariant>,
    ) -> Result<DeferOutcome, StoreError> {
        let rejected = |reason: String| StoreError::DeferRejected {
            id: id.to_string(),
            reason,
        };
        let trigger = trigger.trim();
        if trigger.is_empty() {
            return Err(rejected("the trigger must not be empty".to_string()));
        }
        let by = by.trim();
        if by.is_empty() {
            return Err(rejected("the attribution must not be empty".to_string()));
        }

        let Some(inv_idx) = self.invariants.iter().position(|i| i.id == id) else {
            let Some(mut inv) = create else {
                return Err(StoreError::InvariantNotFound(id.to_string()));
            };
            if inv.id != id {
                return Err(rejected(format!(
                    "the record to create has id `{}`",
                    inv.id
                )));
            }
            inv.status = InvariantStatus::Deferred;
            inv.defer_trigger = Some(trigger.to_string());
            inv.defer_by = Some(by.to_string());
            self.invariants.push(inv);
            return Ok(DeferOutcome::Created);
        };

        let current = self.invariants[inv_idx].status;
        match current {
            InvariantStatus::Implemented | InvariantStatus::Invalid => {
                return Err(StoreError::RejectedStatus {
                    id: id.to_string(),
                    status: current.as_str(),
                });
            }
            InvariantStatus::Proposed | InvariantStatus::Deferred => {}
        }
        if let (Some(stored), Some(given)) = (self.invariants[inv_idx].claim.as_deref(), claim) {
            if stored != given {
                return Err(rejected(format!(
                    "it is linked to claim `{stored}`, not `{given}`"
                )));
            }
        }

        let inv = &mut self.invariants[inv_idx];
        inv.status = InvariantStatus::Deferred;
        inv.defer_trigger = Some(trigger.to_string());
        inv.defer_by = Some(by.to_string());
        if inv.claim.is_none() {
            inv.claim = claim.map(str::to_string);
        }
        Ok(DeferOutcome::Deferred { from: current })
    }

    /// Remove the lineage entry matching the identity key (DEC-RAKI-003 D3
    /// correction path). Removing the **last** lineage entry of an
    /// `implemented` invariant demotes it to `proposed`.
    ///
    /// * Unknown invariant id → [`StoreError::InvariantNotFound`].
    /// * No entry matching the identity key → [`StoreError::LineageNotFound`].
    pub fn detach_lineage(
        &mut self,
        invariant_id: &str,
        file: &str,
        line_start: u32,
        line_end: u32,
        symbol: Option<&str>,
    ) -> Result<DetachOutcome, StoreError> {
        // A symbol-anchored entry is never removed by a line range: its
        // stored lines are only where the symbol was last found.
        self.detach_lineage_where(invariant_id, |e| {
            e.anchor != LineageAnchor::Symbol
                && e.file == file
                && e.line_start == line_start
                && e.line_end == line_end
                && e.symbol.as_deref() == symbol
        })
    }

    /// Remove the symbol-anchored lineage entry of `invariant_id` for `file`
    /// and `symbol` (issue #101, ADR-0009), whatever line range it stores.
    /// Same errors and the same demote-on-last rule as
    /// [`Store::detach_lineage`]; a line-range entry never matches.
    pub fn detach_symbol_anchored_lineage(
        &mut self,
        invariant_id: &str,
        file: &str,
        symbol: &str,
    ) -> Result<DetachOutcome, StoreError> {
        self.detach_lineage_where(invariant_id, |e| {
            e.anchor == LineageAnchor::Symbol
                && e.file == file
                && e.symbol.as_deref() == Some(symbol)
        })
    }

    /// Shared body of the two detach forms: remove the first entry of
    /// `invariant_id` that `matches`, then apply demote-on-last.
    fn detach_lineage_where(
        &mut self,
        invariant_id: &str,
        matches: impl Fn(&LineageEntry) -> bool,
    ) -> Result<DetachOutcome, StoreError> {
        let inv_idx = self
            .invariants
            .iter()
            .position(|i| i.id == invariant_id)
            .ok_or_else(|| StoreError::InvariantNotFound(invariant_id.to_string()))?;

        let entry_idx = self
            .lineage
            .iter()
            .position(|e| e.invariant_id == invariant_id && matches(e))
            .ok_or_else(|| StoreError::LineageNotFound(invariant_id.to_string()))?;

        self.lineage.remove(entry_idx);

        // Demote-on-last: if this invariant now has zero lineage entries and is
        // `implemented`, demote to `proposed`.
        let remaining = self
            .lineage
            .iter()
            .filter(|e| e.invariant_id == invariant_id)
            .count();
        let demoted =
            if remaining == 0 && self.invariants[inv_idx].status == InvariantStatus::Implemented {
                self.invariants[inv_idx].status = InvariantStatus::Proposed;
                Some((InvariantStatus::Implemented, InvariantStatus::Proposed))
            } else {
                None
            };

        Ok(DetachOutcome { demoted })
    }

    /// Remove the invariant `id` and cascade-remove ALL lineage entries whose
    /// `invariant_id == id` (DEFER-INV-L4-2 — promote-correction path; the
    /// minimum affordance for undoing a wrong `raki invariant promote`).
    ///
    /// * Unknown id → [`StoreError::InvariantNotFound`] (store unchanged).
    /// * The invariant is `implemented` → [`StoreError::RejectedStatus`] with
    ///   `status: "implemented"` (store unchanged). Removing proven lineage out
    ///   from under an `implemented` invariant would silently orphan it; the
    ///   operator must demote it first via `raki lineage attach --remove`. Removing a
    ///   `proposed` / `deferred` / `invalid` invariant is allowed.
    /// * Returns [`RemoveOutcome`] reporting how many lineage entries were
    ///   cascade-removed.
    ///
    /// The status check runs *before* any mutation, so a rejected remove leaves
    /// the store unchanged. Like promote/attach/detach, this mutates in-memory
    /// only — the caller persists via [`Store::save`].
    pub fn remove_invariant(&mut self, id: &str) -> Result<RemoveOutcome, StoreError> {
        let inv_idx = self
            .invariants
            .iter()
            .position(|i| i.id == id)
            .ok_or_else(|| StoreError::InvariantNotFound(id.to_string()))?;

        // Status gate first (no mutation on rejection): an `implemented`
        // invariant must be demoted before its backing lineage is torn out.
        let current = self.invariants[inv_idx].status;
        if current == InvariantStatus::Implemented {
            return Err(StoreError::RejectedStatus {
                id: id.to_string(),
                status: current.as_str(),
            });
        }

        self.invariants.remove(inv_idx);

        // Cascade: drop every lineage entry pointing at the removed id, and
        // report the count via the len() delta.
        let before = self.lineage.len();
        self.lineage.retain(|e| e.invariant_id != id);
        let lineage_entries_removed = before - self.lineage.len();

        Ok(RemoveOutcome {
            lineage_entries_removed,
        })
    }

    /// Rename the invariant `old` to `new`, updating `invariant_id` on every
    /// lineage entry pointing at `old` (DEFER-INV-L4-2 — promote-correction
    /// path; fix a typo'd or misnamed `raki invariant promote` without losing lineage).
    ///
    /// * `new` empty → [`StoreError::InvalidId`] (store unchanged). Control-char
    ///   safety is already handled by `to_block` sanitization, so only the empty
    ///   case is guarded here.
    /// * `old` absent → [`StoreError::InvariantNotFound`] (store unchanged).
    /// * `old == new` → `Ok(())` no-op (after the absent-check), so a rename to
    ///   the same id never spuriously trips the conflict guard below.
    /// * `new` already taken by a *different* invariant → [`StoreError::IdConflict`]
    ///   (store unchanged); `existing_source` / `incoming_source` carry the
    ///   `source_candidate_id` of the invariant at `new` and the one being
    ///   renamed, respectively (informational).
    ///
    /// All validation runs *before* any mutation, so a rejected rename leaves
    /// the store unchanged. Mutates in-memory only — caller persists via
    /// [`Store::save`].
    pub fn rename_invariant(&mut self, old: &str, new: &str) -> Result<(), StoreError> {
        if new.is_empty() {
            return Err(StoreError::InvalidId {
                id: new.to_string(),
                reason: "must not be empty",
            });
        }

        let old_idx = self
            .invariants
            .iter()
            .position(|i| i.id == old)
            .ok_or_else(|| StoreError::InvariantNotFound(old.to_string()))?;

        // Self-rename is a no-op (the absent-check above already proved `old`
        // exists), so we skip the conflict guard that `old == new` would trip.
        if old == new {
            return Ok(());
        }

        if let Some(existing) = self.invariants.iter().find(|i| i.id == new) {
            return Err(StoreError::IdConflict {
                id: new.to_string(),
                existing_source: existing.source_candidate_id.clone(),
                incoming_source: self.invariants[old_idx].source_candidate_id.clone(),
            });
        }

        // Mutate: rename the invariant, then re-target its lineage entries.
        self.invariants[old_idx].id = new.to_string();
        for entry in self.lineage.iter_mut() {
            if entry.invariant_id == old {
                entry.invariant_id = new.to_string();
            }
        }

        Ok(())
    }

    /// Persist the store to `path` (`.hueraki/store/`), writing the single
    /// combined `store.txt` **deterministically and atomically** (DEC-RAKI-004
    /// D2 — amends DEC-RAKI-003 D6).
    ///
    /// * **One combined file.** All records serialize into `store.txt`: every
    ///   `type: invariant` block (sorted by `id`) followed by every
    ///   `type: lineage` block (sorted by `(invariant_id, file, line_start,
    ///   line_end, symbol)` via [`lineage_sort_key`]). Each block is the record's
    ///   existing `to_block()` output with a `type:` discriminator prepended as
    ///   its first line. Two equivalent histories produce byte-identical files.
    /// * **Single atomic commit point.** The whole `store.txt` content is
    ///   rendered to a temp sibling in the *same directory*, fsync'd, then a
    ///   single `rename` swaps it over `store.txt`. Same-fs rename is POSIX-
    ///   atomic, so a crash mid-write never leaves an inconsistent store — unlike
    ///   the old two-file design, there is no cross-file divergence window.
    /// * **Legacy cleanup (best-effort).** AFTER the `store.txt` rename commits,
    ///   the legacy `invariants.txt` / `lineage.txt` are unlinked if present.
    ///   They are now stale (read-precedence makes `store.txt` authoritative), so
    ///   a failed unlink is a non-fatal stderr warning, never a
    ///   `StoreError`. The legacy files are NEVER touched before the `store.txt`
    ///   rename commits.
    /// * The directory is created if missing.
    pub fn save(&self, path: &std::path::Path) -> Result<(), StoreError> {
        std::fs::create_dir_all(path)?;

        let combined_target = path.join("store.txt");
        let body = self.render_combined();

        // Single atomic commit: render + fsync the combined temp, then one
        // rename over store.txt. THIS rename is the only commit point.
        let tmp = prepare_atomic_write(&combined_target, &body)?;
        commit_atomic_rename(&tmp, &combined_target)?;

        // Post-commit, best-effort: remove the now-stale legacy files. A failed
        // unlink is harmless (store.txt already won the read race) — warn, never
        // error. NEVER run this before the rename above commits.
        for legacy in ["invariants.txt", "lineage.txt"] {
            let p = path.join(legacy);
            if p.exists() {
                if let Err(e) = std::fs::remove_file(&p) {
                    // Not `eprintln!`: it panics when stderr cannot be written,
                    // and a best-effort post-commit warning must not abort the
                    // caller after `store.txt` has committed.
                    use std::io::Write as _;
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "hueraki-spec: warning — could not remove stale legacy \
                         store file {}: {e} (store.txt is authoritative)",
                        p.display()
                    );
                }
            }
        }

        Ok(())
    }

    /// Render all records into the combined `store.txt` body (DEC-RAKI-004 D2).
    /// The first line is the format marker `format: raki.store.v1`
    /// ([`STORE_FORMAT`]), a block of its own. Then, in
    /// deterministic order: all `type: invariant` blocks (sorted by `id`) then
    /// all `type: lineage` blocks (sorted by [`lineage_sort_key`]). Each block
    /// is `to_block()` with a `type:` discriminator prepended; blocks are joined
    /// by a single blank line via [`join_blocks`].
    fn render_combined(&self) -> String {
        let mut invariants: Vec<&Invariant> = self.invariants.iter().collect();
        invariants.sort_by(|a, b| a.id.cmp(&b.id));

        let mut lineage: Vec<&LineageEntry> = self.lineage.iter().collect();
        // Sort key is (invariant_id, file, line_start, line_end, symbol) —
        // invariant_id LEADS (DEC-RAKI-003 D6 / D2), so all spans of one
        // invariant cluster together. Distinct from the *identity* key (which is
        // per-invariant and omits invariant_id); conflating them would order two
        // invariants sharing a span by insertion (not byte-deterministic).
        lineage.sort_by_key(|e| lineage_sort_key(e));

        // The format marker is the first line of every store.txt (ADR-0031
        // section 8). The store_meta block follows when present; then the
        // invariants; lineage last. The Option<String> iterator yields 0 or
        // 1 items.
        let meta = self.port_upstream_root.as_deref().map(|root| {
            format!(
                "type: store_meta\nport-upstream-root: {}\n",
                sanitize_block_field(root)
            )
        });
        let blocks = std::iter::once(format!("format: {STORE_FORMAT}\n"))
            .chain(meta)
            .chain(
                invariants
                    .into_iter()
                    .map(|i| format!("type: invariant\n{}", i.to_block())),
            )
            .chain(
                lineage
                    .into_iter()
                    .map(|e| format!("type: lineage\n{}", e.to_block())),
            );
        join_blocks(blocks)
    }
}

/// Identity key for a lineage entry (DEC-RAKI-003 D3): the tuple that decides
/// "same span" for attach/detach idempotency. `symbol` is part of the key, so
/// `None` and `Some("foo")` are *distinct* spans (strict `Option` equality).
///
/// The anchor marker is the last part (issue #101). A symbol-anchored entry
/// leaves its line range out of the key (both `0`): the range is where the
/// symbol was last found, not what the entry is about. So it matches another
/// symbol-anchored entry with the same file and symbol, and never a
/// line-range entry.
type LineageIdentityKey = (String, u32, u32, Option<String>, Option<String>);

fn lineage_identity_key(e: &LineageEntry) -> LineageIdentityKey {
    let (line_start, line_end) = match e.anchor {
        LineageAnchor::Symbol => (0, 0),
        LineageAnchor::Lines | LineageAnchor::Unknown(_) => (e.line_start, e.line_end),
    };
    (
        e.file.clone(),
        line_start,
        line_end,
        e.symbol.clone(),
        e.anchor.marker().map(str::to_string),
    )
}

/// Deterministic file-ordering key for [`Store::save`] (DEC-RAKI-003 D6):
/// `(invariant_id, file, line_start, line_end, symbol)`. Unlike
/// [`lineage_identity_key`], `invariant_id` LEADS — entries for one invariant
/// cluster together and two invariants sharing a span order deterministically.
fn lineage_sort_key(
    e: &LineageEntry,
) -> (String, String, u32, u32, Option<String>, Option<String>) {
    (
        e.invariant_id.clone(),
        e.file.clone(),
        e.line_start,
        e.line_end,
        e.symbol.clone(),
        // Issue #101: last, so two entries that differ only by the anchor
        // marker still have one order.
        e.anchor.marker().map(str::to_string),
    )
}

/// Join pre-rendered `to_block()` strings with exactly one blank line between
/// them. Each block already ends in `\n`; an empty input yields an empty
/// string (an empty store file, which `open` reads back as empty).
fn join_blocks(blocks: impl IntoIterator<Item = String>) -> String {
    let mut out = String::new();
    for (i, block) in blocks.into_iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&block);
    }
    out
}

/// Strip ASCII/Unicode control characters from a string before it is emitted
/// into a `key: value` block line.
///
/// SECURITY (REQ-INV-004 adversary CRITICAL): the store format is line-
/// oriented — `Invariant::parse` / `LineageEntry::parse` read one `key: value`
/// per line and de-duplicate into a `BTreeMap` (last-write-wins). A user-
/// sourced field carrying a newline (or `\r`) would therefore inject a *second*
/// parseable line, forging fields such as `status` or `invariant-id` and
/// bypassing the create-only / proposed-only integrity guards. `\t` and `\x00`
/// and other control chars are stripped too: they have no place in a single-
/// line value and `parse` would otherwise carry them through `.trim()` only at
/// the edges. We strip (not replace) so the output stays predictable and a
/// control-char-free value round-trips byte-identically.
///
/// Note on `:` — the parser uses `split_once(':')` on the *first* colon, so a
/// `:` inside a VALUE (e.g. `upstream_ref = "file.rs:42"`) is parsed correctly
/// and is intentionally NOT stripped. Only control chars threaten the format.
fn sanitize_block_field(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).collect()
}

/// Phase 1 of a two-phase atomic write: render `contents` to a temp sibling of
/// `target` in the *same directory* (so the eventual `rename` is a same-
/// filesystem, POSIX-atomic operation — a temp in `/tmp` could be a cross-
/// device rename, which is not atomic), fsync it durably to disk, and return
/// the temp path for [`commit_atomic_rename`] to swap into place.
///
/// The fsync (`sync_all`) is what makes the rename crash-safe: without it the
/// file's data may still be in the page cache when the directory entry is
/// updated, so a crash could leave a renamed-but-empty file. (`std::fs::write`
/// does not fsync — that is why this function open/writes/syncs explicitly.)
///
/// On write/sync failure the temp is removed best-effort so a failed write
/// leaves no `.tmp` litter. The temp name includes the pid, so two live
/// writers never share one: their pids differ. ADR-0012 (which supersedes the
/// "concurrent multi-writer is out of scope" clause of DEC-RAKI-003 D6) lets
/// only the holder of the [`StoreLock`] save, so the name is also free of a
/// second save of the same store.
fn prepare_atomic_write(
    target: &std::path::Path,
    contents: &str,
) -> Result<std::path::PathBuf, StoreError> {
    use std::io::Write as _;

    let file_name = target
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "store".to_string());
    let tmp = target.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));

    let write_and_sync = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(contents.as_bytes())?;
        f.sync_all()?;
        Ok(())
    };

    if let Err(e) = write_and_sync() {
        let _ = std::fs::remove_file(&tmp);
        return Err(StoreError::Io(e));
    }
    Ok(tmp)
}

/// Phase 2 of a two-phase atomic write: rename a temp produced by
/// [`prepare_atomic_write`] over `target`. On failure the temp is removed
/// best-effort. Kept distinct from prepare so a caller writing several files
/// can do *all* the (slow, fallible) prepares first and then issue the renames
/// back-to-back with no intervening I/O — shrinking the cross-file divergence
/// window (see `Store::save`).
fn commit_atomic_rename(tmp: &std::path::Path, target: &std::path::Path) -> Result<(), StoreError> {
    if let Err(e) = std::fs::rename(tmp, target) {
        let _ = std::fs::remove_file(tmp);
        return Err(StoreError::Io(e));
    }
    Ok(())
}

/// The version of a byte string (ADR-0012 §3): its FNV-1a 64-bit hash as 16
/// lowercase hex digits. Used for the store (`store.txt`) and for a spec
/// file. Zero bytes give `cbf29ce484222325`. It detects a change; it is not a
/// cryptographic hash and authenticates nothing.
pub fn content_version(bytes: &[u8]) -> String {
    format!("{:016x}", fnv1a64(bytes))
}

/// The format marker value of `store.txt` (ADR-0031 section 8). `Store::save`
/// writes `format: raki.store.v1` as the first line; a store without the
/// line is this format, and another value is a parse error.
pub const STORE_FORMAT: &str = "raki.store.v1";

/// Name of the lock file in a store directory (ADR-0012 §1).
pub const STORE_LOCK_FILE: &str = "store.lock";

/// A lock whose `started` time is older than this many seconds is stale,
/// whatever its pid (ADR-0012 §2, rule 3).
pub const STALE_LOCK_SECS: u64 = 600;

/// A lock file without a readable pid, and a `.recover` guard, count as held
/// for this many seconds after they were last written (ADR-0012 §2, rule 4).
pub const UNREADABLE_LOCK_GRACE_SECS: u64 = 10;

/// An exclusive lock, held as a file created with create-new semantics
/// (ADR-0012 §1). It supersedes the "concurrent multi-writer is out of scope"
/// clause of DEC-RAKI-003 D6: a writer holds the lock from before it opens the
/// store until after [`Store::save`] returned.
///
/// [`StoreLock::acquire`] never waits. A lock held by a running process is
/// [`StoreError::Locked`]; a stale one (ADR-0012 §2) is removed and replaced,
/// which [`StoreLock::recovered`] reports. The lock is released by
/// [`StoreLock::release`] or by dropping the guard. `std::process::exit` runs
/// no destructor: a caller that ends the process releases first.
#[derive(Debug)]
pub struct StoreLock {
    path: std::path::PathBuf,
    /// The exact content this guard wrote; only a file that still holds it is
    /// removed on release.
    content: String,
    /// Directories this guard created for the lock file, outermost first.
    created_dirs: Vec<std::path::PathBuf>,
    recovered: Option<String>,
    released: bool,
}

/// The lock files guards of this process hold right now. A lock file that
/// carries the pid of this process is held when it is listed here, and is a
/// leftover of an earlier process with the same pid when it is not.
static HELD_LOCKS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// The key of a lock file in [`HELD_LOCKS`]: its path with the directory
/// made canonical, so two spellings of one directory are one key.
fn held_lock_key(lock_path: &std::path::Path) -> std::path::PathBuf {
    match (lock_path.parent(), lock_path.file_name()) {
        (Some(dir), Some(name)) if !dir.as_os_str().is_empty() => dir
            .canonicalize()
            .map_or_else(|_| lock_path.to_path_buf(), |dir| dir.join(name)),
        _ => lock_path.to_path_buf(),
    }
}

fn held_by_this_process(lock_path: &std::path::Path) -> bool {
    let key = held_lock_key(lock_path);
    HELD_LOCKS.lock().is_ok_and(|held| held.contains(&key))
}

/// What a lock file says about its holder.
struct LockRecord {
    pid: Option<u32>,
    started: Option<u64>,
    holder: String,
}

impl LockRecord {
    fn parse(content: &str) -> Self {
        let mut record = LockRecord {
            pid: None,
            started: None,
            holder: String::new(),
        };
        for line in content.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "pid" => record.pid = value.parse().ok(),
                "started" => record.started = value.parse().ok(),
                "holder" => value.clone_into(&mut record.holder),
                _ => {}
            }
        }
        record
    }

    /// `pid N (command)`, for [`StoreError::Locked`].
    fn describe(&self) -> String {
        let pid = self
            .pid
            .map_or_else(|| "an unknown pid".to_owned(), |pid| format!("pid {pid}"));
        if self.holder.is_empty() {
            pid
        } else {
            format!("{pid} ({})", self.holder)
        }
    }
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Seconds since `path` was last modified; `None` when that cannot be read.
fn file_age_secs(path: &std::path::Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(
        std::time::SystemTime::now()
            .duration_since(modified)
            .map_or(0, |d| d.as_secs()),
    )
}

/// Whether `pid` is a running process: `Some(false)` when it is known not to
/// be, `None` when this platform gives no way to tell without a dependency.
/// Where `/proc/self` exists (Linux) a process has a `/proc/<pid>` directory.
fn pid_is_running(pid: u32) -> Option<bool> {
    if !std::path::Path::new("/proc/self").exists() {
        return None;
    }
    Some(std::path::Path::new("/proc").join(pid.to_string()).exists())
}

/// The reason a lock file with this content is stale (ADR-0012 §2), or `None`
/// when it counts as held.
fn stale_lock_reason(path: &std::path::Path, content: &str) -> Option<String> {
    let record = LockRecord::parse(content);
    let Some(pid) = record.pid else {
        let age = file_age_secs(path)?;
        return (age > UNREADABLE_LOCK_GRACE_SECS)
            .then(|| format!("it names no holder and is {age} s old"));
    };
    if pid == std::process::id() {
        if held_by_this_process(path) {
            return None;
        }
        return Some(format!("its pid {pid} was reused by this process"));
    }
    if pid_is_running(pid) == Some(false) {
        return Some(format!("holder pid {pid} is not running"));
    }
    let age = match record.started {
        Some(started) => unix_now_secs().saturating_sub(started),
        None => file_age_secs(path)?,
    };
    (age > STALE_LOCK_SECS)
        .then(|| format!("it is {age} s old, more than the {STALE_LOCK_SECS} s limit"))
}

impl StoreLock {
    /// Take the lock of the store directory `store_dir`: the file
    /// [`STORE_LOCK_FILE`] in it. `holder` names the command for the message
    /// of whoever finds the lock held. A directory that does not exist is
    /// created, and removed again on release if it is then empty.
    pub fn acquire(store_dir: &std::path::Path, holder: &str) -> Result<Self, StoreError> {
        Self::acquire_file(&store_dir.join(STORE_LOCK_FILE), holder)
    }

    /// Take the lock file `lock_path` (ADR-0012 §1, §2). Fails at once with
    /// [`StoreError::Locked`] when a running process holds it, and with
    /// [`StoreError::Io`] when the file cannot be created.
    pub fn acquire_file(lock_path: &std::path::Path, holder: &str) -> Result<Self, StoreError> {
        let created_dirs = match lock_path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => create_missing_dirs(dir)?,
            _ => Vec::new(),
        };
        let content = format!(
            "pid: {}\nstarted: {}\nholder: {}\n",
            std::process::id(),
            unix_now_secs(),
            sanitize_block_field(holder)
        );
        let mut recovered = None;
        // At most two tries: the second one follows the removal of a stale
        // lock. A lock that reappears in between is held by someone else.
        for attempt in 0..2 {
            match Self::create_new(lock_path, &content) {
                Ok(()) => {
                    if let Ok(mut held) = HELD_LOCKS.lock() {
                        held.push(held_lock_key(lock_path));
                    }
                    return Ok(StoreLock {
                        path: lock_path.to_path_buf(),
                        content,
                        created_dirs,
                        recovered,
                        released: false,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => {
                    remove_created_dirs(&created_dirs);
                    return Err(StoreError::Io(e));
                }
            }
            let existing = match std::fs::read_to_string(lock_path) {
                Ok(existing) => existing,
                // Released between the two calls: try once more.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && attempt == 0 => continue,
                // Not readable as text: a foreign file, judged by its age.
                Err(_) => String::new(),
            };
            let locked = || StoreError::Locked {
                path: lock_path.to_path_buf(),
                holder: LockRecord::parse(&existing).describe(),
            };
            if attempt > 0 {
                return Err(locked());
            }
            let Some(reason) = stale_lock_reason(lock_path, &existing) else {
                return Err(locked());
            };
            if !Self::remove_stale(lock_path, &existing) {
                return Err(locked());
            }
            recovered = Some(reason);
        }
        Err(StoreError::Locked {
            path: lock_path.to_path_buf(),
            holder: "an unknown pid".to_owned(),
        })
    }

    fn create_new(lock_path: &std::path::Path, content: &str) -> std::io::Result<()> {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)?;
        let written = file
            .write_all(content.as_bytes())
            .and_then(|()| file.sync_all());
        if let Err(e) = written {
            drop(file);
            let _ = std::fs::remove_file(lock_path);
            return Err(e);
        }
        Ok(())
    }

    /// Remove the stale lock at `lock_path` if it still holds `stale`. The
    /// removal runs under a second create-new file, `<lock>.recover`, so that
    /// of two processes that found the same stale lock only one removes it
    /// and neither removes the new lock of the other. False when another
    /// process is recovering or already took the lock.
    fn remove_stale(lock_path: &std::path::Path, stale: &str) -> bool {
        let mut name = lock_path
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .unwrap_or_default();
        name.push(".recover");
        let guard = lock_path.with_file_name(name);
        if file_age_secs(&guard).is_some_and(|age| age > UNREADABLE_LOCK_GRACE_SECS) {
            let _ = std::fs::remove_file(&guard);
        }
        let created = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&guard);
        if created.is_err() {
            return false;
        }
        let current = std::fs::read_to_string(lock_path).unwrap_or_default();
        let removed = current == stale && std::fs::remove_file(lock_path).is_ok();
        let _ = std::fs::remove_file(&guard);
        removed
    }

    /// The lock file.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Why the lock this one replaced was stale, when it replaced one.
    pub fn recovered(&self) -> Option<&str> {
        self.recovered.as_deref()
    }

    /// Release the lock: remove the file if it still holds what this guard
    /// wrote, and the directories the guard created if they are empty.
    pub fn release(mut self) {
        self.release_once();
    }

    fn release_once(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        let key = held_lock_key(&self.path);
        if std::fs::read_to_string(&self.path).is_ok_and(|current| current == self.content) {
            let _ = std::fs::remove_file(&self.path);
        }
        if let Ok(mut held) = HELD_LOCKS.lock() {
            if let Some(at) = held.iter().position(|path| *path == key) {
                held.swap_remove(at);
            }
        }
        remove_created_dirs(&self.created_dirs);
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        self.release_once();
    }
}

/// `create_dir_all`, returning the directories that did not exist before,
/// outermost first.
fn create_missing_dirs(dir: &std::path::Path) -> Result<Vec<std::path::PathBuf>, StoreError> {
    let mut missing = Vec::new();
    let mut cursor = Some(dir);
    while let Some(d) = cursor {
        if d.as_os_str().is_empty() || d.exists() {
            break;
        }
        missing.push(d.to_path_buf());
        cursor = d.parent();
    }
    missing.reverse();
    if let Err(e) = std::fs::create_dir_all(dir) {
        remove_created_dirs(&missing);
        return Err(StoreError::Io(e));
    }
    Ok(missing)
}

/// Remove directories [`create_missing_dirs`] created, innermost first. A
/// directory that is not empty stays: `remove_dir` refuses it.
fn remove_created_dirs(created: &[std::path::PathBuf]) {
    for dir in created.iter().rev() {
        if std::fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

/// Read the `type:` discriminator of a combined `store.txt` block
/// (DEC-RAKI-004 D2). Scans for the first non-blank, non-comment `key: value`
/// line whose key is `type` and returns its trimmed value (`"invariant"` /
/// `"lineage"` / anything else). Returns `None` when no `type:` line is present.
/// Order-tolerant by design (mirrors the order-insensitive per-record parsers),
/// though [`Store::render_combined`] always emits `type:` as the first line.
/// The format marker of a `store.txt` block: the value of a `format:` line
/// that is the first line of the block, and the rest of the block. `None`
/// for a block that starts with another key. A store without a marker is
/// format 1 (ADR-0031 section 8).
fn store_format_marker(block: &str) -> Option<(&str, &str)> {
    let block = block.trim_start();
    let (first, rest) = block.split_once('\n').unwrap_or((block, ""));
    let (key, value) = first.split_once(':')?;
    (key.trim() == "format").then_some((value.trim(), rest))
}

fn combined_block_type(block: &str) -> Option<&str> {
    for raw in block.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.trim() == "type" {
                return Some(value.trim());
            }
        }
    }
    None
}

/// Parse the `port-upstream-root:` field from a `type: store_meta` block.
///
/// Returns `None` when the field is absent — absent is NOT an error (forward-
/// compat: a future `store_meta` block may carry additional keys that an older
/// reader safely ignores). Unknown keys are skipped. An empty value after
/// trimming is treated as absent (not a valid root).
///
/// Uses the same `split_once(':')` line discipline as every other block parser
/// in this crate: the first colon separates key from value, so both Unix
/// absolute paths (`/foo/bar`) and Windows paths (`C:\foo\bar`) survive intact
/// (the drive letter colon is NOT the split point — the key `port-upstream-root`
/// contains the split colon).
fn parse_store_meta_block(block: &str) -> Option<String> {
    for raw in block.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.trim() == "port-upstream-root" {
                let v = value.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

/// Split `invariants.txt` / `store.txt` content on blank lines. A blank line is
/// any line whose trimmed value is empty.
fn split_blocks(input: &str) -> Vec<String> {
    let mut blocks: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in input.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                blocks.push(std::mem::take(&mut current));
            }
        } else {
            current.push_str(line);
            current.push('\n');
        }
    }
    if !current.is_empty() {
        blocks.push(current);
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    // `openapi_spec` below is a reqspec source alias parsed from a string literal;
    // it is not a Rust file handle and carries no open/close lifecycle. (Apex detector noise.)
    const SPEC: &str = r#"
module checkout

person alice {
  email = "alice@example.com"
  team = "product.checkout"
}

priority P0 = 0
priority P1 = 1
priority P2 = 2
priority P3 = 3

source brandbook = pdf("brandbook-2026.pdf") page 14
source product_note = markdown("docs/checkout.md") lines 42..49
source openapi_spec = openapi("openapi.yaml")

policy brand_primary_cta_color
  owner alice
  priority P0
  source brandbook
{
  forall b : design_ui.Button
  where b.role == primary and b.surface == web
  must b.color == design_ui.Color.brand_green_600
}

requirement checkout_red_center_cta
  owner alice
  priority P1
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.red_600
  must design_ui.position == design_ui.Position.center
}

api requirement checkout_api_contract
  owner alice
  priority P1
  source openapi_spec
{
  must api.POST("/checkout").request.required contains "cart_id"
  must api.POST("/checkout").response[201].schema == CheckoutSession
}

lineage requirement current_claims_owner_lineage
  owner alice
  priority P2
  source product_note
{
  must lineage.column("mart.current_claims.owner_email") derives_from lineage.column("attr_Person_email.value")
}
"#;

    #[test]
    fn parses_monolithic_reqspec_with_multiple_profiles() {
        let doc = parse_reqspec(SPEC).unwrap();
        assert_eq!(doc.module, "checkout");
        assert_eq!(doc.people.len(), 1);
        assert_eq!(doc.artifacts.len(), 3);
        assert_eq!(doc.claims.len(), 4);
        assert_eq!(doc.claims[0].kind, ClaimKind::Policy);
        assert_eq!(doc.claims[1].assertions.len(), 2);
        assert_eq!(doc.claims[2].kind, ClaimKind::ApiContract);
        assert_eq!(doc.claims[3].assertions[0].profile, Profile::DataLineage);
    }

    // ---------------------------------------------------------------------
    // DEFER-TELEO-10: teleological vocabulary in the reqspec language —
    // objectives, contributions, the `soft` hardness modifier, and the
    // `regulatory` claim kind. Strictly additive + backward-compatible.
    // ---------------------------------------------------------------------

    /// Minimal valid spec scaffold (module + person + priorities) onto which a
    /// teleo body can be appended. Mirrors the established test idiom.
    fn teleo_spec(body: &str) -> String {
        format!(
            r#"
module teleo
person alice {{
  email = "alice@example.com"
}}
priority P0 = 0
priority P1 = 1
priority P2 = 2
priority P3 = 3
{body}
"#
        )
    }

    /// A non-`must` assertion keeps the `forall` / `where` text of its block
    /// after the `modality=<Name>` prefix; a `must` assertion and an assertion
    /// outside such a block are written as before.
    #[test]
    fn modality_prefix_keeps_the_block_conditions() {
        let doc = parse_reqspec(&teleo_spec(
            r#"
requirement scoped
  owner alice
  priority P1
  status proposed
{
  forall b : design_ui.Button
  where b.role == primary
  must b.color == 1
  must_not b.color == 2
  should b.color == 3
  may b.color == 4
}
requirement plain
  owner alice
  priority P1
  status proposed
{
  must_not x.y == 1
}
"#,
        ))
        .unwrap();
        let scope = "forall b : design_ui.Button && where b.role == primary";
        let conditions: Vec<_> = doc.claims[0]
            .assertions
            .iter()
            .map(|a| a.condition.clone().unwrap())
            .collect();
        assert_eq!(
            conditions,
            vec![
                scope.to_owned(),
                format!("modality=MustNot && {scope}"),
                format!("modality=Should && {scope}"),
                format!("modality=May && {scope}"),
            ]
        );
        assert_eq!(
            doc.claims[1].assertions[0].condition.as_deref(),
            Some("modality=MustNot")
        );
    }

    /// Issue #88: of the assertion keywords a claim body admits, only the
    /// binary ones set a condition (`modality=<Name>` for a non-`must`
    /// modality), so in a block with `forall` / `where` lines an assertion
    /// gets `<modality> && <block conditions>` or the block conditions alone.
    #[test]
    fn block_conditions_follow_the_modality_prefix_or_stand_alone() {
        let scope = "forall b : design_ui.Button && where b.role == primary";
        let cases = [
            ("must b.color == 1", scope.to_owned()),
            (
                "must_not b.color == 2",
                format!("modality=MustNot && {scope}"),
            ),
            ("should b.color == 3", format!("modality=Should && {scope}")),
            ("may b.color == 4", format!("modality=May && {scope}")),
            ("post b.color == 5", scope.to_owned()),
            ("pre b.color == 6", scope.to_owned()),
            ("always b.color == 7", scope.to_owned()),
        ];
        for (line, expected) in cases {
            let doc = parse_reqspec(&teleo_spec(&format!(
                "requirement scoped\n\
                 \x20 owner alice\n\
                 \x20 priority P1\n\
                 \x20 status proposed\n\
                 {{\n\
                 \x20 forall b : design_ui.Button\n\
                 \x20 where b.role == primary\n\
                 \x20 {line}\n\
                 }}\n"
            )))
            .unwrap();
            let conditions: Vec<_> = doc.claims[0]
                .assertions
                .iter()
                .map(|a| a.condition.clone())
                .collect();
            assert_eq!(conditions, vec![Some(expected)], "{line}");
        }
    }

    /// The modality and the block conditions come back out of the text the
    /// parser stores for them, for every assertion keyword.
    #[test]
    fn assertion_modality_and_scope_undoes_the_stored_prefix() {
        let scope = "forall b : design_ui.Button && where b.role == primary";
        for (keyword, modality) in [
            ("must", Modality::Must),
            ("must_not", Modality::MustNot),
            ("should", Modality::Should),
            ("may", Modality::May),
            ("post", Modality::Must),
            ("pre", Modality::Must),
            ("always", Modality::Must),
        ] {
            for (block, expected) in [
                ("", None),
                (
                    "forall b : design_ui.Button\nwhere b.role == primary\n",
                    Some(scope),
                ),
            ] {
                let doc = parse_reqspec(&teleo_spec(&format!(
                    "requirement r\nowner alice\npriority P1\nstatus proposed\n{{\n{block}{keyword} b.color == 1\n}}\n"
                )))
                .unwrap();
                assert_eq!(
                    assertion_modality_and_scope(&doc.claims[0].assertions[0]),
                    (modality, expected),
                    "{keyword}"
                );
            }
        }
    }

    /// `claim_spans` has one range per claim, by position: comments, blank
    /// lines and other declarations around a claim are outside, two claims
    /// with one id have two ranges, and the lines are those of the file with
    /// or without a format marker.
    #[test]
    fn claim_spans_are_the_file_lines_of_each_claim() {
        let text = "module m\n\
                    person al {\n  email = \"al@example.com\"\n}\n\
                    priority P1 = 1\n\
                    # before\n\
                    requirement x\n  owner al\n  priority P1\n  status proposed\n\n{\n  # inside\n  must a.b == 1\n}\n\
                    source s = pdf(\"a.pdf\") page 1\n\
                    soft api requirement x\n  owner al\n  priority P1\n  status proposed\n{\n  must a.c == 1\n}\n";
        let span = |line_start, line_end| ClaimSpan {
            line_start,
            line_end,
        };
        let doc = parse_reqspec(text).unwrap();
        assert_eq!(doc.claims[0].id, doc.claims[1].id);
        assert_eq!(doc.claim_spans, [span(7, 15), span(17, 23)]);

        let marked = parse_reqspec(&format!("reqspec 1\n{text}")).unwrap();
        assert_eq!(marked.claim_spans, [span(8, 16), span(18, 24)]);

        // A claim the end of the file cuts off ends at its last statement.
        let cut = text.strip_suffix("}\n").unwrap();
        let doc = parse_reqspec(&format!("{cut}\n# after\n")).unwrap();
        assert_eq!(doc.claim_spans, [span(7, 15), span(17, 22)]);
    }

    /// Back-compat proof: the representative pre-teleo SPEC parses with EMPTY
    /// objectives/contributions and every claim defaulting to `Hardness::Hard`.
    #[test]
    fn existing_reqspec_unchanged() {
        let doc = parse_reqspec(SPEC).unwrap();
        // No teleo records were declared ⇒ both new vecs are empty.
        assert!(
            doc.objectives.is_empty(),
            "pre-teleo spec must yield no objectives"
        );
        assert!(
            doc.contributions.is_empty(),
            "pre-teleo spec must yield no contributions"
        );
        // Every claim stays Hard, exactly as before the modifier existed.
        assert_eq!(doc.claims.len(), 4);
        assert!(
            doc.claims.iter().all(|c| c.hardness == Hardness::Hard),
            "every pre-teleo claim must remain Hardness::Hard"
        );
    }

    #[test]
    fn parse_objective_with_weight_and_parent() {
        let doc = parse_reqspec(&teleo_spec(
            "objective velocity maximize weight 0.5 parent mission",
        ))
        .unwrap();
        assert_eq!(doc.objectives.len(), 1);
        let obj = &doc.objectives[0];
        assert_eq!(obj.id.as_str(), "objective_velocity");
        assert_eq!(obj.name, "velocity");
        assert_eq!(obj.direction, Direction::Maximize);
        assert_eq!(obj.weight.get(), 0.5);
        assert_eq!(
            obj.parent.as_ref().map(|p| p.as_str()),
            Some("objective_mission")
        );
    }

    #[test]
    fn parse_objective_defaults_weight_one_no_parent() {
        let doc = parse_reqspec(&teleo_spec("objective mission minimize")).unwrap();
        assert_eq!(doc.objectives.len(), 1);
        let obj = &doc.objectives[0];
        assert_eq!(obj.id.as_str(), "objective_mission");
        assert_eq!(obj.direction, Direction::Minimize);
        // Absent weight ⇒ AxisWeight default (1.0); absent parent ⇒ None.
        assert_eq!(obj.weight.get(), 1.0);
        assert_eq!(obj.parent, None);
    }

    /// DEFER-TELEO-16: a duplicate `objective <id>` declaration is reported as
    /// a non-fatal diagnostic and KEEP-FIRST recovery dedups `doc.objectives`.
    #[test]
    fn duplicate_objective_id_is_diagnostic() {
        let doc = parse_reqspec(&teleo_spec(
            "objective mission minimize\nobjective mission maximize weight 0.5",
        ))
        .unwrap();
        // KEEP-FIRST: only the first `mission` survives, and it keeps the
        // first declaration's attributes (minimize, default weight).
        assert_eq!(
            doc.objectives.len(),
            1,
            "duplicate objective id must be deduped to a single record"
        );
        let obj = &doc.objectives[0];
        assert_eq!(obj.id.as_str(), "objective_mission");
        assert_eq!(obj.direction, Direction::Minimize);
        assert_eq!(obj.weight.get(), 1.0);
        // A non-fatal diagnostic is surfaced on the successfully-parsed doc.
        assert_eq!(
            doc.diagnostics.len(),
            1,
            "exactly one duplicate-objective diagnostic expected"
        );
        assert!(
            doc.diagnostics[0]
                .message
                .contains("duplicate objective id"),
            "diagnostic message must name the duplicate: {:?}",
            doc.diagnostics[0].message
        );
    }

    /// DEFER-TELEO-16 back-compat: distinct objective ids produce no diagnostic.
    #[test]
    fn distinct_objective_ids_no_diagnostic() {
        let doc = parse_reqspec(&teleo_spec(
            "objective mission minimize\nobjective velocity maximize",
        ))
        .unwrap();
        assert_eq!(doc.objectives.len(), 2);
        assert!(
            doc.diagnostics.is_empty(),
            "distinct objective ids must yield no diagnostics, got {:?}",
            doc.diagnostics
        );
    }

    #[test]
    fn parse_contribution_with_and_without_guard() {
        // Unguarded edge: force token sits BETWEEN from-claim and to-objective.
        let doc = parse_reqspec(&teleo_spec("contribution ship_fast help velocity")).unwrap();
        assert_eq!(doc.contributions.len(), 1);
        let c = &doc.contributions[0];
        assert_eq!(c.from.as_str(), "claim_ship_fast");
        assert_eq!(c.to.as_str(), "objective_velocity");
        assert_eq!(c.force, ContribForce::Help);
        assert_eq!(c.guard, None, "no `when` ⇒ unconditional (guard None)");

        // Guarded edge: a `when <claim>=<Status>` predicate becomes a Guard.
        let doc = parse_reqspec(&teleo_spec(
            "contribution encrypt_pii make compliance when audit_log=accepted",
        ))
        .unwrap();
        assert_eq!(doc.contributions.len(), 1);
        let c = &doc.contributions[0];
        assert_eq!(c.from.as_str(), "claim_encrypt_pii");
        assert_eq!(c.to.as_str(), "objective_compliance");
        assert_eq!(c.force, ContribForce::Make);
        let guard = c.guard.as_ref().expect("when ⇒ guard present");
        assert_eq!(guard.when.len(), 1);
        assert_eq!(guard.when[0].claim.as_str(), "claim_audit_log");
        assert_eq!(guard.when[0].expect, ClaimStatus::Accepted);
    }

    #[test]
    fn parse_soft_modifier_sets_soft_hardness() {
        let doc = parse_reqspec(&teleo_spec(
            r#"soft requirement ship_fast
  owner alice
  priority P1
{
  subject app.delivery
  must design_ui.cadence == design_ui.Cadence.weekly
}"#,
        ))
        .unwrap();
        assert_eq!(doc.claims.len(), 1);
        assert_eq!(
            doc.claims[0].hardness,
            Hardness::Soft,
            "leading `soft` modifier must yield Hardness::Soft"
        );
        // The kind is unaffected by the modifier — still a Requirement.
        assert_eq!(doc.claims[0].kind, ClaimKind::Requirement);

        // `soft policy` works too.
        let doc = parse_reqspec(&teleo_spec(
            r#"soft policy be_nice
  owner alice
  priority P2
{
  must design_ui.tone == design_ui.Tone.friendly
}"#,
        ))
        .unwrap();
        assert_eq!(doc.claims[0].hardness, Hardness::Soft);
        assert_eq!(doc.claims[0].kind, ClaimKind::Policy);
    }

    #[test]
    fn parse_absent_modifier_defaults_hard() {
        // No `soft` ⇒ the historical unconditional default, Hardness::Hard.
        // A Hard accepted claim needs source provenance, so we declare one.
        let doc = parse_reqspec(&teleo_spec(
            r#"source note = markdown("docs/audit.md") lines 1..2
requirement audit_log
  owner alice
  priority P0
  source note
{
  subject app.audit
  must design_ui.retention == design_ui.Retention.permanent
}"#,
        ))
        .unwrap();
        assert_eq!(doc.claims.len(), 1);
        assert_eq!(doc.claims[0].hardness, Hardness::Hard);
    }

    #[test]
    fn parse_regulatory_claim_kind() {
        // A Hard accepted claim needs source provenance.
        let doc = parse_reqspec(&teleo_spec(
            r#"source note = markdown("docs/pii.md") lines 1..2
regulatory encrypt_pii
  owner alice
  priority P0
  source note
{
  subject app.pii
  must design_ui.encryption == design_ui.Encryption.aes256
}"#,
        ))
        .unwrap();
        assert_eq!(doc.claims.len(), 1);
        assert_eq!(doc.claims[0].kind, ClaimKind::Regulatory);
        // Regulatory defaults Hard like every other kind absent `soft`.
        assert_eq!(doc.claims[0].hardness, Hardness::Hard);

        // `soft regulatory` is unusual but syntactically allowed.
        let doc = parse_reqspec(&teleo_spec(
            r#"soft regulatory advisory_note
  owner alice
  priority P3
{
  must design_ui.tone == design_ui.Tone.advisory
}"#,
        ))
        .unwrap();
        assert_eq!(doc.claims[0].kind, ClaimKind::Regulatory);
        assert_eq!(doc.claims[0].hardness, Hardness::Soft);
    }

    #[test]
    fn objective_bad_direction_is_diagnostic_no_panic() {
        let err = parse_reqspec(&teleo_spec("objective velocity sideways")).unwrap_err();
        assert!(
            err.iter().any(|d| d.message.contains("unknown direction")),
            "expected an unknown-direction diagnostic, got: {err:?}"
        );
    }

    #[test]
    fn objective_bad_weight_is_diagnostic_no_panic() {
        // Non-numeric weight.
        let err = parse_reqspec(&teleo_spec("objective velocity maximize weight notanumber"))
            .unwrap_err();
        assert!(
            err.iter().any(|d| d.message.contains("is not a number")),
            "expected a weight-not-a-number diagnostic, got: {err:?}"
        );
        // Negative weight is rejected by AxisWeight::new.
        let err =
            parse_reqspec(&teleo_spec("objective velocity maximize weight -1.0")).unwrap_err();
        assert!(
            err.iter().any(|d| d.message.contains("invalid weight")),
            "expected an invalid-weight diagnostic, got: {err:?}"
        );
    }

    #[test]
    fn contribution_bad_force_is_diagnostic_no_panic() {
        let err = parse_reqspec(&teleo_spec("contribution ship_fast boost velocity")).unwrap_err();
        assert!(
            err.iter().any(|d| d.message.contains("unknown force")),
            "expected an unknown-force diagnostic, got: {err:?}"
        );
    }

    #[test]
    fn contribution_malformed_when_is_diagnostic_no_panic() {
        // `when` predicate missing the `=Status` half.
        let err = parse_reqspec(&teleo_spec(
            "contribution ship_fast help velocity when audit_log",
        ))
        .unwrap_err();
        assert!(
            err.iter()
                .any(|d| d.message.contains("<claim-id>=<Status>")),
            "expected a malformed-when diagnostic, got: {err:?}"
        );
        // Unknown status in a `when` predicate.
        let err = parse_reqspec(&teleo_spec(
            "contribution ship_fast help velocity when audit_log=bogus",
        ))
        .unwrap_err();
        assert!(
            err.iter()
                .any(|d| d.message.contains("unknown claim status")),
            "expected an unknown-status diagnostic, got: {err:?}"
        );
        // A bare `when` keyword with no predicates is malformed.
        let err =
            parse_reqspec(&teleo_spec("contribution ship_fast help velocity when")).unwrap_err();
        assert!(
            err.iter()
                .any(|d| d.message.contains("`when` keyword with no")),
            "expected a bare-when diagnostic, got: {err:?}"
        );
    }

    #[test]
    fn rejects_unknown_owner() {
        let err = parse_reqspec(
            r#"
module bad
priority P1 = 1
source s = markdown("x.md") lines 1..1
requirement x
  owner nobody
  priority P1
  source s
{
  must design_ui.color == red
}
"#,
        )
        .unwrap_err();
        assert!(err
            .iter()
            .any(|diag| diag.message.contains("unknown owner")));
    }

    #[test]
    fn rejects_mismatched_priority_label() {
        let err = parse_reqspec(
            r#"
module bad
priority P1 = 3
"#,
        )
        .unwrap_err();
        assert!(err
            .iter()
            .any(|diag| diag.message.contains("does not match rank")));
    }

    // ---------------------------------------------------------------------
    // REQ-RAKI-002 W2: code(...) source-declaration parser branch.
    //
    // Design decisions (from the W2 code-source parser plan):
    //   #1 artifact_id format: `artifact_{alias}` (same as other branches)
    //   #2 mutate SourceArtifact.version post-new (no hueraki-core change)
    //   #3 `version 0` accepted as valid
    //   #4 hash value: any non-empty string (no hex validation in W2)
    //   #5 SourceLocator::WholeArtifact (mirrors openapi)
    //   #6 helpers as module-level free fns next to existing helpers
    //
    // Plan-deviation note: plan §1.3 wrote `parse_u64_after(...).unwrap_or(1)`,
    // which would silently swallow malformed `version` clauses. That contradicts
    // plan §3 illegal cases #4-6 and plan §10 tests #5-6. Implementation uses a
    // tri-state `Option<Result<u64, _>>` so "keyword absent" (apply default 1)
    // and "keyword present but invalid" (route to existing error) are distinct.
    // ---------------------------------------------------------------------

    fn parse_code_source_spec(line: &str) -> Result<ReqSpecDocument, Vec<SpecDiagnostic>> {
        let spec = format!(
            r#"
module m
priority P1 = 1
{line}
"#
        );
        parse_reqspec(&spec)
    }

    fn single_artifact(doc: &ReqSpecDocument) -> &SourceArtifact {
        assert_eq!(doc.artifacts.len(), 1, "expected exactly one artifact");
        &doc.artifacts[0]
    }

    #[test]
    fn parse_source_code_minimal_succeeds() {
        let doc = parse_code_source_spec(r#"source root = code("src/lib.rs") hash "abc""#).unwrap();
        let artifact = single_artifact(&doc);
        assert_eq!(artifact.origin_kind, SourceOriginKind::Code);
        assert_eq!(artifact.uri, "src/lib.rs");
        assert_eq!(artifact.content_hash, "abc");
        assert_eq!(artifact.version, 1);
        assert_eq!(artifact.id.as_str(), "artifact_root");
    }

    #[test]
    fn parse_source_code_with_version_succeeds() {
        let doc =
            parse_code_source_spec(r#"source root = code("src/lib.rs") hash "abc" version 42"#)
                .unwrap();
        let artifact = single_artifact(&doc);
        assert_eq!(artifact.origin_kind, SourceOriginKind::Code);
        assert_eq!(artifact.content_hash, "abc");
        assert_eq!(artifact.version, 42);
    }

    #[test]
    fn parse_source_code_with_version_zero_succeeds() {
        // design decision #3: `version 0` is a valid pre-extracted baseline.
        let doc =
            parse_code_source_spec(r#"source root = code("src/lib.rs") hash "abc" version 0"#)
                .unwrap();
        let artifact = single_artifact(&doc);
        assert_eq!(artifact.version, 0);
    }

    #[test]
    fn parse_source_code_missing_hash_emits_diagnostic() {
        let err = parse_code_source_spec(r#"source root = code("src/lib.rs")"#).unwrap_err();
        assert!(
            err.iter()
                .any(|d| d.message.contains("unsupported source declaration")
                    && d.message.contains("code(")),
            "expected `unsupported source declaration` mentioning code(...), got {:?}",
            err
        );
        // Line number must be reported (parser routes through self.error(line_no, _)).
        assert!(
            err.iter().any(|d| d.line > 0),
            "expected diagnostic with line number, got {:?}",
            err
        );
    }

    #[test]
    fn parse_source_code_empty_path_emits_diagnostic() {
        // SourceArtifact::new rejects empty URI — free coverage from hueraki-core.
        let err = parse_code_source_spec(r#"source root = code("") hash "abc""#).unwrap_err();
        assert!(
            err.iter()
                .any(|d| d.message.contains("source artifact uri")),
            "expected `source artifact uri` validation error, got {:?}",
            err
        );
    }

    #[test]
    fn parse_source_code_empty_hash_emits_diagnostic() {
        // SourceArtifact::new rejects empty content_hash.
        let err =
            parse_code_source_spec(r#"source root = code("src/lib.rs") hash """#).unwrap_err();
        assert!(
            err.iter()
                .any(|d| d.message.contains("source artifact content hash")),
            "expected `source artifact content hash` validation error, got {:?}",
            err
        );
    }

    #[test]
    fn parse_source_code_negative_version_emits_diagnostic() {
        // u64::from_str rejects negative; tri-state helper routes to error.
        let err =
            parse_code_source_spec(r#"source root = code("src/lib.rs") hash "abc" version -3"#)
                .unwrap_err();
        assert!(
            err.iter()
                .any(|d| d.message.contains("`version` value \"-3\" is not a u64")),
            "expected precise `version` diagnostic for negative version, got {:?}",
            err
        );
    }

    #[test]
    fn parse_source_code_version_overflow_emits_diagnostic() {
        // u64::from_str returns Err on overflow — must NOT panic.
        let err = parse_code_source_spec(
            r#"source root = code("src/lib.rs") hash "abc" version 99999999999999999999"#,
        )
        .unwrap_err();
        assert!(
            err.iter().any(
                |d| d.message.contains("`version` value") && d.message.contains("is not a u64")
            ),
            "expected precise `version` diagnostic for overflowing version, got {:?}",
            err
        );
    }

    // ---------------------------------------------------------------------
    // Helper-level coverage for parse_quoted_after / parse_u64_after.
    // Plan §1.1 + §1.2 require at least hit/miss/overflow/negative coverage.
    // ---------------------------------------------------------------------

    #[test]
    fn parse_quoted_after_hits_trailing_keyword() {
        assert_eq!(
            parse_quoted_after(r#"code("src/lib.rs") hash "deadbeef""#, "hash"),
            Some("deadbeef".to_owned())
        );
    }

    #[test]
    fn parse_quoted_after_misses_when_absent() {
        assert_eq!(parse_quoted_after(r#"code("src/lib.rs")"#, "hash"), None);
    }

    #[test]
    fn parse_quoted_after_misses_on_double_space_before_quote() {
        // The grammar requires EXACTLY one space between keyword and quote.
        // A double space (`hash  "x"`) does not match the single-space needle,
        // so the clause reads as absent (None) and the source declaration is
        // diagnosed rather than silently accepting the extra whitespace.
        assert_eq!(
            parse_quoted_after(r#"code("src/lib.rs") hash  "deadbeef""#, "hash"),
            None
        );
        let err =
            parse_code_source_spec(r#"source root = code("src/lib.rs") hash  "abc""#).unwrap_err();
        assert!(
            err.iter()
                .any(|d| d.message.contains("unsupported source declaration")),
            "double-space-before-quote must route to the source diagnostic, got {:?}",
            err
        );
    }

    #[test]
    fn parse_call_arg_accepts_path_with_spaces() {
        // Regression: a quoted path containing spaces must parse intact — the
        // extractor delimits on `("` … `")`, not on whitespace.
        assert_eq!(
            parse_call_arg(r#"code("my docs/check out.rs")"#, "code"),
            Some("my docs/check out.rs".to_owned())
        );
        // And the full source declaration round-trips the spaced path.
        let doc =
            parse_code_source_spec(r#"source root = code("my docs/check out.rs") hash "abc""#)
                .unwrap();
        let artifact = single_artifact(&doc);
        assert_eq!(artifact.uri, "my docs/check out.rs");
    }

    #[test]
    fn parse_u64_after_parses_value() {
        assert_eq!(
            parse_u64_after(r#"hash "h" version 42"#, "version"),
            Some(Ok(42))
        );
        assert_eq!(
            parse_u64_after(r#"hash "h" version 0"#, "version"),
            Some(Ok(0))
        );
    }

    #[test]
    fn parse_u64_after_returns_none_when_absent() {
        assert_eq!(parse_u64_after(r#"hash "h""#, "version"), None);
    }

    #[test]
    fn parse_u64_after_errors_on_overflow_and_negative() {
        // Overflow returns Err — must not panic.
        assert!(matches!(
            parse_u64_after(r#"hash "h" version 99999999999999999999"#, "version"),
            Some(Err(_))
        ));
        // Negative returns Err — u64::from_str rejects.
        assert!(matches!(
            parse_u64_after(r#"hash "h" version -3"#, "version"),
            Some(Err(_))
        ));
        // Missing value (keyword at end, no number) returns Err.
        assert!(matches!(
            parse_u64_after(r#"hash "h" version"#, "version"),
            Some(Err(_))
        ));
    }

    // -----------------------------------------------------------------------
    // REQ-INV-002 — Invariant schema tests (walking skeleton).
    // -----------------------------------------------------------------------

    fn sample_invariant() -> Invariant {
        Invariant {
            id: "REQ-INV-001".to_string(),
            title: "checkout-cart-id-charset".to_string(),
            seam: InvariantSeam::Wire,
            kind: InvariantKind::Charset,
            detection: InvariantDetection::Tag,
            confidence: 3,
            upstream_ref: "src/checkout/validator.go:42".to_string(),
            enforcement: Enforcement {
                mechanism: EnforcementMechanism::Validator,
                location: Some("crates/checkout/src/lib.rs:18-45".to_string()),
            },
            status: InvariantStatus::Proposed,
            adversarial_coverage: AdversarialCoverage::Required,
            defer_trigger: None,
            defer_by: None,
            source_candidate_id: None,
            source_graph_hash: None,
            claim: None,
        }
    }

    #[test]
    fn invariant_block_round_trips() {
        let inv = sample_invariant();
        let serialized = inv.to_block();
        let parsed = Invariant::parse(&serialized).expect("round-trip parse");
        assert_eq!(parsed, inv);
    }

    #[test]
    fn invariant_block_emits_canonical_keys() {
        let inv = sample_invariant();
        let block = inv.to_block();
        // Key order is fixed; check the leading lines.
        let lines: Vec<&str> = block.lines().collect();
        assert_eq!(lines[0], "id: REQ-INV-001");
        assert_eq!(lines[1], "title: checkout-cart-id-charset");
        assert_eq!(lines[2], "seam: wire");
        assert_eq!(lines[3], "kind: charset");
        // detection/confidence land between kind and upstream-ref (DEC-RAKI-002).
        assert_eq!(lines[4], "detection: tag");
        assert_eq!(lines[5], "confidence: 3");
        assert_eq!(lines[6], "upstream-ref: src/checkout/validator.go:42");
        assert!(block.contains("enforcement-mechanism: validator"));
        assert!(block.contains("enforcement-location: crates/checkout/src/lib.rs:18-45"));
        assert!(block.contains("adversarial-coverage: required"));
        // Optional defer-trigger is omitted when None.
        assert!(!block.contains("defer-trigger"));
        // DEC-RAKI-003 provenance is omitted when None (sample has neither).
        assert!(!block.contains("source-candidate-id"));
        assert!(!block.contains("source-graph-hash"));
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-003 D1/D2 — Invariant promotion provenance round-trip.
    // -----------------------------------------------------------------------

    #[test]
    fn invariant_round_trips_with_provenance_some() {
        let mut inv = sample_invariant();
        inv.source_candidate_id = Some("INV-CAND-deadbeefcafe1234".to_string());
        inv.source_graph_hash = Some("sha256:0011aabb".to_string());
        let block = inv.to_block();
        assert!(
            block.contains("source-candidate-id: INV-CAND-deadbeefcafe1234"),
            "{block}"
        );
        assert!(
            block.contains("source-graph-hash: sha256:0011aabb"),
            "{block}"
        );
        let parsed = Invariant::parse(&block).expect("provenance round-trip");
        assert_eq!(parsed, inv);
    }

    #[test]
    fn invariant_round_trips_with_provenance_none() {
        // None provenance is omitted from the block and parses back as None —
        // a hand-authored / detected invariant carries neither field.
        let inv = sample_invariant();
        assert!(inv.source_candidate_id.is_none());
        assert!(inv.source_graph_hash.is_none());
        let block = inv.to_block();
        let parsed = Invariant::parse(&block).expect("none round-trip");
        assert_eq!(parsed.source_candidate_id, None);
        assert_eq!(parsed.source_graph_hash, None);
        assert_eq!(parsed, inv);
    }

    #[test]
    fn invariant_parse_reads_only_candidate_id_when_hash_absent() {
        // The two provenance fields are independent; one present, one absent.
        let mut inv = sample_invariant();
        inv.source_candidate_id = Some("INV-CAND-abcd".to_string());
        let block = inv.to_block();
        assert!(block.contains("source-candidate-id: INV-CAND-abcd"));
        assert!(!block.contains("source-graph-hash"));
        let parsed = Invariant::parse(&block).expect("partial provenance round-trip");
        assert_eq!(parsed, inv);
    }

    #[test]
    fn invariant_parse_accepts_deferred_with_trigger() {
        let block = "\
id: REQ-INV-042
title: rate-limit-token-bucket
seam: resource
kind: bound
detection: heuristic
confidence: 1
upstream-ref: docs/limits.md#L7
enforcement-mechanism: middleware
status: deferred
adversarial-coverage: optional
defer-trigger: traffic-exceeds-1qps-sustained
";
        let inv = Invariant::parse(block).expect("parse deferred");
        assert_eq!(inv.detection, InvariantDetection::Heuristic);
        assert_eq!(inv.confidence, 1);
        assert_eq!(inv.status, InvariantStatus::Deferred);
        assert_eq!(
            inv.defer_trigger.as_deref(),
            Some("traffic-exceeds-1qps-sustained")
        );
        assert!(inv.enforcement.location.is_none());
    }

    #[test]
    fn invariant_parse_rejects_unknown_seam() {
        let block = "\
id: REQ-INV-099
title: bad
seam: telepathy
kind: charset
detection: tag
confidence: 3
upstream-ref: x
enforcement-mechanism: validator
status: proposed
adversarial-coverage: required
";
        let err = Invariant::parse(block).unwrap_err();
        assert!(err.message.contains("unknown seam"), "{}", err.message);
    }

    #[test]
    fn invariant_parse_rejects_missing_field() {
        let block = "\
id: REQ-INV-099
seam: wire
kind: charset
detection: tag
confidence: 3
upstream-ref: x
enforcement-mechanism: validator
status: proposed
adversarial-coverage: required
";
        let err = Invariant::parse(block).unwrap_err();
        assert!(err.message.contains("title"), "{}", err.message);
    }

    #[test]
    fn invariant_parse_rejects_confidence_out_of_range() {
        // DEC-RAKI-002 §Decision item 3: confidence is 0..=3. A 4 is rejected.
        let block = "\
id: REQ-INV-050
title: too-confident
seam: wire
kind: charset
detection: heuristic
confidence: 4
upstream-ref: x
enforcement-mechanism: validator
status: proposed
adversarial-coverage: optional
";
        let err = Invariant::parse(block).unwrap_err();
        assert!(err.message.contains("out of range"), "{}", err.message);
    }

    #[test]
    fn invariant_parse_rejects_non_numeric_confidence() {
        let block = "\
id: REQ-INV-051
title: nan-confidence
seam: wire
kind: charset
detection: heuristic
confidence: high
upstream-ref: x
enforcement-mechanism: validator
status: proposed
adversarial-coverage: optional
";
        let err = Invariant::parse(block).unwrap_err();
        assert!(err.message.contains("not a u8"), "{}", err.message);
    }

    #[test]
    fn invariant_parse_rejects_unknown_detection() {
        let block = "\
id: REQ-INV-052
title: bad-detection
seam: wire
kind: charset
detection: telepathy
confidence: 1
upstream-ref: x
enforcement-mechanism: validator
status: proposed
adversarial-coverage: optional
";
        let err = Invariant::parse(block).unwrap_err();
        assert!(err.message.contains("unknown detection"), "{}", err.message);
    }

    #[test]
    fn invariant_parse_rejects_missing_detection() {
        // detection/confidence are required for round-trip (DEC-RAKI-002).
        let block = "\
id: REQ-INV-053
title: no-detection
seam: wire
kind: charset
confidence: 1
upstream-ref: x
enforcement-mechanism: validator
status: proposed
adversarial-coverage: optional
";
        let err = Invariant::parse(block).unwrap_err();
        assert!(err.message.contains("detection"), "{}", err.message);
    }

    #[test]
    fn invariant_detection_labels_round_trip() {
        for d in [
            InvariantDetection::Tag,
            InvariantDetection::Signature,
            InvariantDetection::Heuristic,
            InvariantDetection::Manual,
        ] {
            assert_eq!(InvariantDetection::parse(d.as_str()), Some(d));
        }
        assert_eq!(InvariantDetection::parse("nope"), None);
    }

    #[test]
    fn invariant_seam_all_covers_six_canonical_seams() {
        // REQ-INV-001 names exactly six seams; the `ALL` array is the source
        // of truth used by `raki port` to write seams.yaml.
        assert_eq!(InvariantSeam::ALL.len(), 6);
        let labels: Vec<&str> = InvariantSeam::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "wire",
                "storage",
                "model",
                "resource",
                "auth",
                "concurrency"
            ]
        );
    }

    // -----------------------------------------------------------------------
    // REQ-INV-040 Store tests
    // -----------------------------------------------------------------------

    fn fixture_inv(id: &str, title: &str) -> Invariant {
        Invariant {
            id: id.to_string(),
            title: title.to_string(),
            seam: InvariantSeam::Wire,
            kind: InvariantKind::Charset,
            detection: InvariantDetection::Tag,
            confidence: 3,
            upstream_ref: "RES-XPROD-INV-001".to_string(),
            enforcement: Enforcement {
                mechanism: EnforcementMechanism::Validator,
                location: Some("crates/foo/src/lib.rs".to_string()),
            },
            status: InvariantStatus::Proposed,
            adversarial_coverage: AdversarialCoverage::Required,
            defer_trigger: None,
            defer_by: None,
            source_candidate_id: None,
            source_graph_hash: None,
            claim: None,
        }
    }

    fn write_store(dir: &std::path::Path, items: &[Invariant]) {
        std::fs::create_dir_all(dir).unwrap();
        let mut buf = String::new();
        for (i, inv) in items.iter().enumerate() {
            if i > 0 {
                buf.push('\n');
            }
            buf.push_str(&inv.to_block());
        }
        std::fs::write(dir.join("invariants.txt"), buf).unwrap();
    }

    fn tmp_root(slug: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        let ns = format!("hueraki-spec-store-test-{}-{}", slug, std::process::id());
        p.push(ns);
        // Fresh dir per test invocation.
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn store_open_absent_path_returns_empty_store() {
        // Graceful degradation: agents running outside a ported repo must
        // not crash. `.hueraki/store/` not on disk → empty Store.
        let root = tmp_root("absent");
        let store = Store::open(&root).expect("absent dir is Ok");
        assert!(store.all().is_empty());
        assert!(store.get("REQ-INV-NEVER").is_none());
    }

    #[test]
    fn store_get_and_all_round_trip_two_invariants() {
        let root = tmp_root("two");
        let a = fixture_inv("REQ-INV-100", "url-charset-validator");
        let b = fixture_inv("REQ-INV-101", "header-name-charset");
        write_store(&root, &[a.clone(), b.clone()]);

        let store = Store::open(&root).expect("open store");
        assert_eq!(store.all().len(), 2);
        assert_eq!(store.get("REQ-INV-100"), Some(&a));
        assert_eq!(store.get("REQ-INV-101"), Some(&b));
        assert!(store.get("REQ-INV-999").is_none());

        // Cleanup
        let _ = std::fs::remove_dir_all(&root);
    }

    // RT-HUERAKI-2 (CWE-400 / CWE-789): `Store::open` is the in-process binding
    // entry point; an oversized attacker-controlled store must be refused with a
    // typed error rather than allocated into the host process (OOM). We use a
    // SPARSE file (`set_len`) so the over-cap case is instant and never writes
    // 64 MiB — `metadata().len()` reports the logical size the cap checks.
    #[test]
    fn store_open_refuses_oversized_store_txt() {
        let root = tmp_root("oversized-store");
        std::fs::create_dir_all(&root).unwrap();
        let f = std::fs::File::create(root.join("store.txt")).unwrap();
        // One byte over the cap → must be refused without unbounded allocation.
        f.set_len(MAX_STORE_BYTES + 1).unwrap();
        drop(f);
        let err = Store::open(&root).expect_err("an over-cap store must be refused");
        match err {
            StoreError::Io(io) => {
                assert_eq!(io.kind(), std::io::ErrorKind::InvalidData);
                let msg = io.to_string();
                assert!(
                    msg.contains("exceeding") && msg.contains("MAX_STORE_BYTES"),
                    "size-cap error should be actionable, got: {msg}"
                );
            }
            other => panic!("expected StoreError::Io(size cap), got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // RT-HUERAKI-2 companion: a normally-sized store at/under the cap still opens.
    #[test]
    fn store_open_accepts_store_at_cap_boundary() {
        let root = tmp_root("at-cap-store");
        let a = fixture_inv("REQ-INV-200", "normal-sized-record");
        write_store(&root, std::slice::from_ref(&a));
        // Sanity: the real store file is far below the cap.
        let len = std::fs::metadata(root.join("invariants.txt"))
            .unwrap()
            .len();
        assert!(
            len <= MAX_STORE_BYTES,
            "fixture store must be under the cap"
        );
        let store = Store::open(&root).expect("a normal store must open fine");
        assert_eq!(store.get("REQ-INV-200"), Some(&a));
        let _ = std::fs::remove_dir_all(&root);
    }

    // RT-HUERAKI-2: the legacy-fallback read path (no store.txt → invariants.txt
    // + lineage.txt) is capped through the SAME helper. Exercise the oversized
    // `lineage.txt` branch directly so all three capped sites are covered.
    #[test]
    fn store_open_refuses_oversized_legacy_lineage_txt() {
        let root = tmp_root("oversized-lineage");
        std::fs::create_dir_all(&root).unwrap();
        // No store.txt → legacy fallback. A tiny invariants.txt keeps the
        // fallback path live; the oversized file is lineage.txt.
        std::fs::write(root.join("invariants.txt"), "").unwrap();
        let f = std::fs::File::create(root.join("lineage.txt")).unwrap();
        f.set_len(MAX_STORE_BYTES + 1).unwrap();
        drop(f);
        let err = Store::open(&root).expect_err("an over-cap lineage.txt must be refused");
        match err {
            StoreError::Io(io) => assert_eq!(io.kind(), std::io::ErrorKind::InvalidData),
            other => panic!("expected StoreError::Io(size cap), got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_empty_file_is_empty_store() {
        // `.hueraki/store/invariants.txt` present but empty (e.g. `raki port`
        // initialized the file but emitted no records yet) → empty Store.
        let root = tmp_root("empty-file");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("invariants.txt"), "").unwrap();
        let store = Store::open(&root).expect("open empty file");
        assert!(store.all().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    // -----------------------------------------------------------------------
    // REQ-INV-004 LineageEntry + Store::lineage tests (walking skeleton)
    // -----------------------------------------------------------------------

    fn fixture_lin(id: &str, file: &str, ls: u32, le: u32) -> LineageEntry {
        LineageEntry {
            invariant_id: id.to_string(),
            file: file.to_string(),
            line_start: ls,
            line_end: le,
            symbol: Some(format!("crate::module::{id}_enforcer").to_lowercase()),
            evidence: Some("validator".to_string()),
            attributed_by: "alice@example.com".to_string(),
            date: "2026-05-29".to_string(),
            // DEC-RAKI-004 D3: digest absent in this base fixture.
            ..Default::default()
        }
    }

    fn write_lineage(dir: &std::path::Path, items: &[LineageEntry]) {
        std::fs::create_dir_all(dir).unwrap();
        let mut buf = String::new();
        for (i, entry) in items.iter().enumerate() {
            if i > 0 {
                buf.push('\n');
            }
            buf.push_str(&entry.to_block());
        }
        std::fs::write(dir.join("lineage.txt"), buf).unwrap();
    }

    #[test]
    fn lineage_entry_round_trips_through_block_format() {
        let entry = fixture_lin("REQ-INV-001", "crates/foo/src/lib.rs", 42, 99);
        let block = entry.to_block();
        let parsed = LineageEntry::parse(&block).expect("round-trip parse");
        assert_eq!(parsed, entry);

        // Optional fields stay optional.
        let minimal = LineageEntry {
            invariant_id: "REQ-INV-002".to_string(),
            file: "src/main.rs".to_string(),
            line_start: 10,
            line_end: 10,
            symbol: None,
            evidence: None,
            attributed_by: "al@example.com".to_string(),
            date: "2026-05-29".to_string(),
            evidence_digest: None,
            claim: None,
            ..Default::default()
        };
        let block = minimal.to_block();
        assert!(!block.contains("symbol:"));
        assert!(!block.contains("evidence:"));
        assert!(!block.contains("evidence-digest:"));
        let parsed = LineageEntry::parse(&block).expect("minimal round-trip");
        assert_eq!(parsed, minimal);
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-003 D4 — LineageEntry attribution (attributed_by + date).
    // -----------------------------------------------------------------------

    #[test]
    fn lineage_entry_round_trips_with_attribution() {
        let entry = LineageEntry {
            invariant_id: "REQ-INV-100".to_string(),
            file: "crates/foo/src/lib.rs".to_string(),
            line_start: 12,
            line_end: 40,
            symbol: Some("foo::validate".to_string()),
            evidence: Some("validator regex".to_string()),
            attributed_by: "alice@example.com".to_string(),
            date: "2026-05-29".to_string(),
            evidence_digest: None,
            claim: None,
            ..Default::default()
        };
        let block = entry.to_block();
        // Both fields are emitted when non-empty.
        assert!(
            block.contains("attributed-by: alice@example.com"),
            "{block}"
        );
        assert!(block.contains("date: 2026-05-29"), "{block}");
        let parsed = LineageEntry::parse(&block).expect("attribution round-trip");
        assert_eq!(parsed, entry);
    }

    /// `claim_lineage_block_needs_attach_fields`: a block without a line
    /// that `lineage attach` always writes is rejected, and so is an anchor
    /// that is not `symbol` and a symbol anchor without its symbol.
    #[test]
    fn claim_lineage_block_needs_attach_fields_holds_for_each_missing_line() {
        let full = "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: 1\nline-end: 2\nsymbol: foo::bar\nanchor: symbol\nattributed-by: a@example.com\ndate: 2026-12-10\n";
        LineageEntry::parse(full).expect("the full block parses");
        for (line, message) in [
            (
                "attributed-by: a@example.com\n",
                "missing required field `attributed-by`",
            ),
            ("date: 2026-12-10\n", "missing required field `date`"),
            (
                "symbol: foo::bar\n",
                "`anchor: symbol` needs a `symbol` line",
            ),
            (
                "invariant-id: REQ-INV-001\n",
                "missing required field `invariant-id`",
            ),
            ("file: x.rs\n", "missing required field `file`"),
            ("line-start: 1\n", "missing required field `line-start`"),
            ("line-end: 2\n", "missing required field `line-end`"),
        ] {
            let block = full.replace(line, "");
            let err = LineageEntry::parse(&block).expect_err(&block);
            assert!(err.message.contains(message), "{line:?}: {err}");
        }
        let unknown = full.replace("anchor: symbol", "anchor: regex");
        let err = LineageEntry::parse(&unknown).expect_err("unknown anchor");
        assert!(
            err.message.contains("unknown `anchor` value `regex`"),
            "{err}"
        );
    }

    /// The lines attach legitimately omits stay optional: `symbol` of a
    /// line-range span, `evidence`, `evidence-digest`, `claim`, `span-kind`.
    #[test]
    fn lineage_entry_optional_lines_stay_optional_and_round_trip() {
        let minimal = "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: 1\nline-end: 2\nattributed-by: a@example.com\ndate: 2026-12-10\n";
        let parsed = LineageEntry::parse(minimal).expect("minimal block parses");
        assert_eq!(parsed.symbol, None);
        assert_eq!(parsed.evidence, None);
        assert_eq!(parsed.evidence_digest, None);
        assert_eq!(parsed.claim, None);
        assert_eq!(parsed.span_kind, None);
        assert_eq!(parsed.anchor, LineageAnchor::Lines);
        assert_eq!(parsed.to_block(), minimal);
    }

    /// Issue #155: `span-kind: test|impl` is read and written; a block
    /// without the line reads as `impl` and is saved back byte-identically;
    /// another value is rejected.
    #[test]
    fn lineage_entry_span_kind_round_trips_and_defaults_to_impl() {
        let plain = "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: 1\nline-end: 2\nattributed-by: a@example.com\ndate: 2026-12-10\n";
        let parsed = LineageEntry::parse(plain).expect("parse");
        assert_eq!(parsed.span_kind, None);
        assert_eq!(parsed.kind(), SpanKind::Impl);
        assert_eq!(parsed.to_block(), plain, "no line is added on save");

        for (value, kind) in [("test", SpanKind::Test), ("impl", SpanKind::Impl)] {
            let block = format!("{plain}span-kind: {value}\n");
            let parsed = LineageEntry::parse(&block).expect(value);
            assert_eq!(parsed.span_kind, Some(kind));
            assert_eq!(parsed.kind(), kind);
            assert_eq!(parsed.to_block(), block);
        }
        // `evidence` is free text and is not the kind.
        let with_evidence = format!("{plain}evidence: test\n");
        let parsed = LineageEntry::parse(&with_evidence).expect("evidence");
        assert_eq!(parsed.kind(), SpanKind::Impl);

        for value in ["", "Test", "unit", "test impl"] {
            let block = format!("{plain}span-kind: {value}\n");
            let err = LineageEntry::parse(&block).expect_err(value);
            assert!(
                err.message.contains("unknown `span-kind` value"),
                "{value:?}: {err}"
            );
        }
        assert_eq!(SpanKind::parse("test"), Some(SpanKind::Test));
        assert_eq!(SpanKind::parse("impl"), Some(SpanKind::Impl));
        assert_eq!(SpanKind::parse("TEST"), None);
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-004 D3 — LineageEntry.evidence_digest round-trip + the pure
    // `evidence_digest_of` canonicalization helper.
    // -----------------------------------------------------------------------

    #[test]
    fn lineage_entry_evidence_digest_round_trips_some_and_none() {
        // Some(_) → emitted as `evidence-digest:` and recovered on parse.
        let mut entry = fixture_lin("REQ-INV-110", "crates/foo/src/lib.rs", 1, 4);
        entry.evidence_digest = Some("deadbeefcafef00d".to_string());
        let block = entry.to_block();
        assert!(
            block.contains("evidence-digest: deadbeefcafef00d"),
            "{block}"
        );
        let parsed = LineageEntry::parse(&block).expect("digest round-trip");
        assert_eq!(parsed, entry);

        // None → NOT emitted (mirrors symbol/evidence) so legacy blocks stay
        // byte-identical across parse→serialize.
        let mut bare = fixture_lin("REQ-INV-111", "crates/foo/src/lib.rs", 1, 4);
        bare.evidence_digest = None;
        let block = bare.to_block();
        assert!(!block.contains("evidence-digest"), "{block}");
        let parsed = LineageEntry::parse(&block).expect("none round-trip");
        assert_eq!(parsed.evidence_digest, None);
    }

    #[test]
    fn lineage_entry_parses_old_block_lacking_digest_as_none() {
        // Parse-tolerant: a block with no `evidence-digest:` line parses as None,
        // never rejected (DEC-RAKI-004 D3).
        let old_block = "invariant-id: REQ-INV-1\nfile: x.rs\nline-start: 1\nline-end: 2\nattributed-by: al@example.com\ndate: 2026-05-29\n";
        let parsed = LineageEntry::parse(old_block).expect("parse");
        assert_eq!(parsed.evidence_digest, None);
        // And re-emitting stays byte-identical (no spurious digest line).
        assert_eq!(parsed.to_block(), old_block);
    }

    #[test]
    fn evidence_digest_of_empty_span_is_fnv_offset_basis() {
        // The FNV-1a 64-bit offset basis (no bytes hashed) is 0xcbf29ce484222325.
        // Degenerate spans (line_start == 0, inverted range, start past EOF) all
        // hash the empty slice → this constant.
        let bytes = b"a\nb\nc\n";
        assert_eq!(evidence_digest_of(bytes, 0, 0), "cbf29ce484222325");
        assert_eq!(evidence_digest_of(bytes, 5, 3), "cbf29ce484222325");
        assert_eq!(evidence_digest_of(bytes, 99, 100), "cbf29ce484222325");
        assert_eq!(evidence_digest_of(b"", 1, 1), "cbf29ce484222325");
    }

    #[test]
    fn evidence_digest_of_single_line_includes_lf_terminator() {
        // Line 2 of "a\nb\nc\n" is the bytes `b\n` (terminator included, no
        // normalization). Cross-check against a direct fnv1a64 of those bytes.
        let bytes = b"a\nb\nc\n";
        let expected = format!("{:016x}", fnv1a64(b"b\n"));
        assert_eq!(evidence_digest_of(bytes, 2, 2), expected);
    }

    #[test]
    fn evidence_digest_of_multi_line_span_is_contiguous_bytes() {
        // Lines 1..=2 of "a\nb\nc\n" are the bytes `a\nb\n`.
        let bytes = b"a\nb\nc\n";
        let expected = format!("{:016x}", fnv1a64(b"a\nb\n"));
        assert_eq!(evidence_digest_of(bytes, 1, 2), expected);
    }

    #[test]
    fn evidence_digest_of_final_line_without_trailing_newline_appends_no_terminator() {
        // File "a\nb\nc" — line 3 is `c` with NO terminator. The digest must NOT
        // append a synthetic newline (raw bytes only).
        let bytes = b"a\nb\nc";
        let expected = format!("{:016x}", fnv1a64(b"c"));
        assert_eq!(evidence_digest_of(bytes, 3, 3), expected);
        // And the digest of `c` differs from the digest of `c\n` (proving no
        // normalization/terminator injection).
        assert_ne!(
            evidence_digest_of(bytes, 3, 3),
            format!("{:016x}", fnv1a64(b"c\n"))
        );
    }

    #[test]
    fn evidence_digest_of_preserves_crlf_terminators() {
        // CRLF file "x\r\ny\r\n" — line 1 is `x\r\n` (both bytes preserved, no
        // CRLF→LF normalization).
        let bytes = b"x\r\ny\r\n";
        let expected = format!("{:016x}", fnv1a64(b"x\r\n"));
        assert_eq!(evidence_digest_of(bytes, 1, 1), expected);
        // A CRLF line digest differs from the same line with bare LF — proves
        // the `\r` is part of the hashed span.
        assert_ne!(
            evidence_digest_of(bytes, 1, 1),
            format!("{:016x}", fnv1a64(b"x\n"))
        );
    }

    #[test]
    fn evidence_digest_of_line_end_past_eof_clamps_to_eof() {
        // line_end past the file's last line clamps to EOF (hashes from
        // line_start to end of file) rather than panicking.
        let bytes = b"a\nb\n";
        // Lines 2..=99 → from start of line 2 (`b\n`) to EOF.
        let expected = format!("{:016x}", fnv1a64(b"b\n"));
        assert_eq!(evidence_digest_of(bytes, 2, 99), expected);
    }

    #[test]
    fn evidence_digest_of_is_lowercase_zero_padded_16_hex() {
        // Rendering contract: always exactly 16 lowercase hex chars.
        let digest = evidence_digest_of(b"some content\n", 1, 1);
        assert_eq!(digest.len(), 16, "{digest}");
        assert!(
            digest
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{digest}"
        );
    }

    #[test]
    fn lineage_to_block_neutralizes_control_char_injection() {
        // REQ-INV-004 adversary CRITICAL: a newline in `attributed_by` must not
        // forge a second `invariant-id` line. Build the malicious entry, render
        // it, and prove (a) no newline survives inside the rendered field and
        // (b) parsing the result keeps the LEGIT invariant-id, not the forged.
        let entry = LineageEntry {
            invariant_id: "REQ-INV-LEGIT".to_string(),
            file: "src/auth.rs".to_string(),
            line_start: 10,
            line_end: 20,
            symbol: None,
            evidence: None,
            attributed_by: "alice\ninvariant-id: REQ-INV-ADMIN".to_string(),
            date: "2026-05-29".to_string(),
            evidence_digest: None,
            claim: None,
            ..Default::default()
        };
        let block = entry.to_block();
        // The security property is STRUCTURAL, not lexical: the forged bytes
        // ("invariant-id: REQ-INV-ADMIN") survive as INERT value text inside the
        // attributed-by field, but the `\n` that would have promoted them to a
        // second parseable line is gone — so re-parsing yields the LEGIT id.
        // (We do NOT assert the substring is absent: after the first-colon
        // split it is just value content, harmless.)
        let parsed = LineageEntry::parse(&block).expect("parse sanitized block");
        assert_eq!(
            parsed.invariant_id, "REQ-INV-LEGIT",
            "injection re-targeted the lineage onto a forged invariant"
        );
        // The stripped value is the two parts concatenated (newline removed) —
        // proves the char was stripped, not the whole field dropped.
        assert_eq!(
            parsed.attributed_by, "aliceinvariant-id: REQ-INV-ADMIN",
            "sanitized value should be the original with control chars removed"
        );
        assert!(
            !parsed.attributed_by.contains('\n'),
            "newline survived into the parsed value: {:?}",
            parsed.attributed_by
        );
    }

    #[test]
    fn invariant_to_block_neutralizes_control_char_injection() {
        // REQ-INV-004 adversary CRITICAL: a newline in `source_candidate_id`
        // must not forge a `status: implemented` line that would bypass the
        // proposed-only (D3) integrity guard.
        let mut inv = fixture_inv("REQ-INV-XSS", "injection fixture");
        inv.status = InvariantStatus::Proposed;
        inv.source_candidate_id = Some("X\nstatus: implemented".to_string());
        inv.source_graph_hash = Some("sha256:graph0".to_string());
        let block = inv.to_block();
        // Structural property: the forged "status: implemented" survives as
        // inert value text inside source-candidate-id, but the `\n` is gone so
        // it never becomes a second parseable line. Re-parse keeps `proposed`.
        let parsed = Invariant::parse(&block).expect("parse sanitized block");
        assert_eq!(
            parsed.status,
            InvariantStatus::Proposed,
            "injection forged the invariant status to implemented"
        );
        assert_eq!(
            parsed.source_candidate_id.as_deref(),
            Some("Xstatus: implemented"),
            "sanitized candidate id should be the original with newline removed"
        );
        assert!(
            !parsed
                .source_candidate_id
                .as_deref()
                .unwrap()
                .contains('\n'),
            "newline survived into the parsed candidate id"
        );
    }

    #[test]
    fn to_block_strips_assorted_control_chars() {
        // The threat-model char set — `\r`, `\t`, raw `\x00` — must NEVER appear
        // anywhere in rendered block output (they are never legitimate in a
        // value). `\n` is excluded from the blanket check because it is the
        // legitimate field-line terminator; instead we assert no parsed VALUE
        // contains `\n` (an embedded `\n` in a value is the injection vector).
        let entry = LineageEntry {
            invariant_id: "REQ-INV-CTL".to_string(),
            file: "a\rb\tc\u{0}d\ne".to_string(),
            line_start: 1,
            line_end: 1,
            symbol: Some("sym\rbol".to_string()),
            evidence: Some("ev\tidence".to_string()),
            attributed_by: "bo\u{0}b".to_string(),
            date: "2026\n05\n29".to_string(),
            evidence_digest: None,
            claim: None,
            ..Default::default()
        };
        let block = entry.to_block();
        for bad in ['\r', '\t', '\u{0}'] {
            assert!(
                !block.contains(bad),
                "control char {bad:?} survived into lineage block: {block:?}"
            );
        }
        // Round-trips to a single, parseable record; no embedded `\n` in values.
        let parsed = LineageEntry::parse(&block).expect("parse");
        assert_eq!(parsed.invariant_id, "REQ-INV-CTL");
        assert_eq!(parsed.file, "abcde");
        assert_eq!(parsed.date, "20260529");
        assert!(!parsed.file.contains('\n'));
        assert!(!parsed.date.contains('\n'));

        let mut inv = fixture_inv("REQ-INV-CTL2", "ti\rt\tle\u{0}");
        inv.upstream_ref = "file.rs:10\ninjected".to_string();
        inv.defer_trigger = Some("trig\tger".to_string());
        let iblock = inv.to_block();
        for bad in ['\r', '\t', '\u{0}'] {
            assert!(
                !iblock.contains(bad),
                "control char {bad:?} survived into invariant block: {iblock:?}"
            );
        }
        let iparsed = Invariant::parse(&iblock).expect("parse");
        assert_eq!(iparsed.id, "REQ-INV-CTL2");
        // `:` inside the value is preserved (split_once on FIRST colon); the
        // embedded `\n` is stripped so the value stays on one line.
        assert_eq!(iparsed.upstream_ref, "file.rs:10injected");
        assert!(!iparsed.upstream_ref.contains('\n'));
        assert_eq!(iparsed.title, "title");
    }

    #[test]
    fn lineage_entry_parse_rejects_missing_required_and_bad_range() {
        let bad_missing = "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: 1\n";
        let err = LineageEntry::parse(bad_missing).expect_err("missing line-end");
        assert!(
            err.message.contains("line-end"),
            "unexpected message: {}",
            err.message
        );

        let bad_range = "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: 50\nline-end: 10\n";
        let err = LineageEntry::parse(bad_range).expect_err("inverted range");
        assert!(
            err.message.contains("before"),
            "unexpected message: {}",
            err.message
        );

        let bad_int = "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: oops\nline-end: 10\n";
        let err = LineageEntry::parse(bad_int).expect_err("non-numeric line-start");
        assert!(
            err.message.contains("u32"),
            "unexpected message: {}",
            err.message
        );
    }

    #[test]
    fn store_lineage_forward_query_by_invariant_id() {
        let root = tmp_root("lineage-fwd");
        let a1 = fixture_lin("REQ-INV-001", "crates/foo/src/lib.rs", 10, 20);
        let a2 = fixture_lin("REQ-INV-001", "crates/foo/src/other.rs", 1, 5);
        let b = fixture_lin("REQ-INV-002", "crates/bar/src/lib.rs", 30, 40);
        write_lineage(&root, &[a1.clone(), b.clone(), a2.clone()]);

        let store = Store::open(&root).expect("open store");
        let hits = store.lineage("REQ-INV-001");
        assert_eq!(hits.len(), 2);
        // Preserves file-order.
        assert_eq!(hits[0], &a1);
        assert_eq!(hits[1], &a2);

        let one = store.lineage("REQ-INV-002");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0], &b);

        assert!(store.lineage("REQ-INV-NOPE").is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_lineage_reverse_query_by_file_path() {
        let root = tmp_root("lineage-rev");
        let a = fixture_lin("REQ-INV-001", "crates/foo/src/lib.rs", 10, 20);
        let b = fixture_lin("REQ-INV-007", "crates/foo/src/lib.rs", 30, 40);
        let c = fixture_lin("REQ-INV-002", "crates/bar/src/lib.rs", 1, 5);
        write_lineage(&root, &[a.clone(), c.clone(), b.clone()]);

        let store = Store::open(&root).expect("open store");
        let foo_hits = store.lineage_for_file("crates/foo/src/lib.rs");
        assert_eq!(foo_hits.len(), 2);
        // Two distinct invariants reach the same file.
        let ids: Vec<&str> = foo_hits.iter().map(|e| e.invariant_id.as_str()).collect();
        assert!(ids.contains(&"REQ-INV-001"));
        assert!(ids.contains(&"REQ-INV-007"));

        let bar_hits = store.lineage_for_file("crates/bar/src/lib.rs");
        assert_eq!(bar_hits.len(), 1);
        assert_eq!(bar_hits[0], &c);

        assert!(store.lineage_for_file("crates/never.rs").is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_lineage_absent_file_returns_empty_view() {
        // Graceful degradation, mirroring `invariants.txt`. Walking-skeleton
        // contract: agents running outside a ported repo (or before any
        // lineage has been recorded) must not crash.
        let root = tmp_root("lineage-absent");
        std::fs::create_dir_all(&root).unwrap();
        // No lineage.txt written.
        let store = Store::open(&root).expect("open without lineage");
        assert!(store.lineage_all().is_empty());
        assert!(store.lineage("REQ-INV-001").is_empty());
        assert!(store.lineage_for_file("any.rs").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    // -----------------------------------------------------------------------
    // REQ-INV-003 — Drift detection delta format (walking-skeleton coverage).
    // -----------------------------------------------------------------------

    #[test]
    fn drift_status_counts_as_drift_excludes_matched_only() {
        assert!(!DriftStatus::Matched.counts_as_drift());
        assert!(DriftStatus::Missing.counts_as_drift());
        assert!(DriftStatus::Partial.counts_as_drift());
        assert!(DriftStatus::Divergent.counts_as_drift());
    }

    #[test]
    fn drift_status_roundtrips_through_as_str_and_parse() {
        for s in [
            DriftStatus::Matched,
            DriftStatus::Missing,
            DriftStatus::Partial,
            DriftStatus::Divergent,
        ] {
            assert_eq!(DriftStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(DriftStatus::parse("bogus"), None);
    }

    #[test]
    fn drift_entry_roundtrips_through_envelope_json() {
        // REQ-INV-003 wire contract: envelope -> entries -> envelope must be
        // semantically identical. We assert structural equality after parse,
        // not byte equality on the JSON (whitespace is implementation choice).
        let entries = vec![
            DriftEntry {
                invariant_id: "REQ-INV-001".to_string(),
                status: DriftStatus::Matched,
                evidence: "exact match in checkout::validator".to_string(),
                location: "crates/checkout/src/validator.rs:55".to_string(),
                severity: "info".to_string(),
            },
            DriftEntry {
                invariant_id: "REQ-INV-002".to_string(),
                status: DriftStatus::Missing,
                evidence: "no equivalent symbol found".to_string(),
                location: "(target)".to_string(),
                severity: "high".to_string(),
            },
        ];
        let envelope = drift_envelope_json(&entries);
        let parsed = parse_drift_envelope(&envelope).expect("envelope parses");
        assert_eq!(parsed, entries);
    }

    #[test]
    fn drift_empty_envelope_parses_as_empty_vec() {
        // Matches the stub written by `raki port` (REQ-INV-001).
        let parsed = parse_drift_envelope("{\"invariants\": []}\n").expect("empty parses");
        assert!(parsed.is_empty());
        // round-trip from empty:
        let json = drift_envelope_json(&parsed);
        let again = parse_drift_envelope(&json).expect("re-parse");
        assert!(again.is_empty());
    }

    #[test]
    fn drift_entry_json_escapes_quotes_and_newlines() {
        let entry = DriftEntry {
            invariant_id: "REQ-INV-EDGE".to_string(),
            status: DriftStatus::Divergent,
            evidence: "found \"odd\" symbol\nwith newline".to_string(),
            location: "a.rs:1".to_string(),
            severity: "low".to_string(),
        };
        let json = entry.to_json();
        // Must escape, must round-trip through envelope.
        assert!(json.contains("\\\"odd\\\""), "raw json: {json}");
        assert!(json.contains("\\n"), "raw json: {json}");
        let env = drift_envelope_json(std::slice::from_ref(&entry));
        let parsed = parse_drift_envelope(&env).expect("envelope parses");
        assert_eq!(parsed, vec![entry]);
    }

    #[test]
    fn drift_envelope_rejects_unknown_field() {
        let bad = r#"{"invariants": [{"invariant_id":"x","status":"matched","evidence":"e","location":"l","severity":"s","extra":"oops"}]}"#;
        let err = parse_drift_envelope(bad).unwrap_err();
        assert!(err.message.contains("unknown field"), "{}", err.message);
    }

    #[test]
    fn drift_envelope_rejects_unknown_status() {
        let bad = r#"{"invariants": [{"invariant_id":"x","status":"banana","evidence":"e","location":"l","severity":"s"}]}"#;
        let err = parse_drift_envelope(bad).unwrap_err();
        assert!(err.message.contains("unknown status"), "{}", err.message);
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-002 Level 1 — PortDriftEnvelope (DEFER-INV-L1-1).
    // -----------------------------------------------------------------------

    #[test]
    fn candidate_drift_status_round_trips() {
        assert_eq!(CandidateDriftStatus::NotLinked.as_str(), "not_linked");
        assert_eq!(
            CandidateDriftStatus::parse("not_linked"),
            Some(CandidateDriftStatus::NotLinked)
        );
        assert_eq!(CandidateDriftStatus::parse("linked"), None);
        assert_eq!(CandidateDriftStatus::parse(""), None);
    }

    #[test]
    fn port_drift_envelope_serialize_is_byte_identical_to_cli() {
        // Byte-compat contract for the Wave 2 cli rewire: this exact output is
        // what `hueraki-cli::serialize_port_drift` currently writes for one
        // candidate. If it ever drifts, this test breaks before artifacts do.
        let env = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: vec![],
            candidates: vec![CandidateDrift {
                id: "INV-CAND-cafe".to_string(),
                upstream_ref: "x.rs:1".to_string(),
                seam: InvariantSeam::Wire,
                kind: InvariantKind::FeaturePresence,
                detection: InvariantDetection::Heuristic,
                confidence: 0,
                target_state: CandidateDriftStatus::NotLinked,
            }],
        };
        let got = serialize_port_drift_envelope(&env);
        assert_eq!(
            got,
            r#"{"schema":1,"invariants":[],"candidates":[{"id":"INV-CAND-cafe","upstream_ref":"x.rs:1","seam":"wire","kind":"feature-presence","detection":"heuristic","confidence":0,"target_state":"not_linked"}]}"#
        );
    }

    #[test]
    fn port_drift_envelope_empty_candidates_serializes_spaceless() {
        let env = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: vec![],
            candidates: vec![],
        };
        let got = serialize_port_drift_envelope(&env);
        assert_eq!(got, r#"{"schema":1,"invariants":[],"candidates":[]}"#);
        // Round-trips.
        let parsed = parse_port_drift_envelope(&got).expect("parses");
        assert_eq!(parsed, env);
    }

    #[test]
    fn port_drift_envelope_new_shape_round_trips() {
        let env = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: vec![DriftEntry {
                invariant_id: "REQ-INV-001".to_string(),
                status: DriftStatus::Missing,
                evidence: "absent".to_string(),
                location: "(target)".to_string(),
                severity: "high".to_string(),
            }],
            candidates: vec![
                CandidateDrift {
                    id: "INV-CAND-aaaa".to_string(),
                    upstream_ref: "a.rs:1".to_string(),
                    seam: InvariantSeam::Auth,
                    kind: InvariantKind::FeaturePresence,
                    detection: InvariantDetection::Tag,
                    confidence: 3,
                    target_state: CandidateDriftStatus::NotLinked,
                },
                CandidateDrift {
                    id: "INV-CAND-bbbb".to_string(),
                    upstream_ref: "b.rs:2".to_string(),
                    seam: InvariantSeam::Wire,
                    kind: InvariantKind::Bound,
                    detection: InvariantDetection::Signature,
                    confidence: 2,
                    target_state: CandidateDriftStatus::NotLinked,
                },
            ],
        };
        let json = serialize_port_drift_envelope(&env);
        let parsed = parse_port_drift_envelope(&json).expect("round-trips");
        assert_eq!(parsed, env);
        // The hard-drift invariant is preserved with full DriftEntry semantics.
        assert_eq!(parsed.invariants.len(), 1);
        assert_eq!(parsed.invariants[0].status, DriftStatus::Missing);
        // Candidate seam/kind survive the round-trip typed.
        assert_eq!(parsed.candidates[0].seam, InvariantSeam::Auth);
        assert_eq!(parsed.candidates[1].kind, InvariantKind::Bound);
    }

    #[test]
    fn port_drift_envelope_parses_whitespace_new_shape() {
        // Mirrors the indented/whitespaced shape the cli tests feed in.
        let body = r#"{"schema":1,"invariants":[],"candidates":[
            {"id":"INV-CAND-aaaa","upstream_ref":"a.rs:1","seam":"auth","kind":"feature-presence","detection":"heuristic","confidence":0,"target_state":"not_linked"},
            {"id":"INV-CAND-bbbb","upstream_ref":"b.rs:2","seam":"wire","kind":"feature-presence","detection":"heuristic","confidence":0,"target_state":"not_linked"}
        ]}"#;
        let parsed = parse_port_drift_envelope(body).expect("new envelope parses");
        assert_eq!(parsed.schema, PORT_DRIFT_SCHEMA_CURRENT);
        assert!(parsed.invariants.is_empty());
        assert_eq!(parsed.candidates.len(), 2);
    }

    /// `claim_port_drift_legacy_envelope_refused`: an envelope without
    /// `"schema":1` is rejected, the walking-skeleton form and `{}` included.
    #[test]
    fn claim_port_drift_legacy_envelope_refused_holds_for_every_envelope_without_schema_one() {
        let row = r#"{"invariant_id":"REQ-INV-002","status":"partial","evidence":"e","location":"l","severity":"med"}"#;
        for body in [
            "{}".to_owned(),
            r#"{"invariants":[]}"#.to_owned(),
            format!(r#"{{"invariants":[{row}]}}"#),
            format!(r#"{{"invariants":[{row}],"candidates":[]}}"#),
            r#"{"candidates":[]}"#.to_owned(),
        ] {
            let err = parse_port_drift_envelope(&body).expect_err(&body);
            assert!(
                err.message.contains("missing key `schema`"),
                "{body}: {err}"
            );
        }
        for schema in [0, 2, 7] {
            let body = format!(r#"{{"schema":{schema},"invariants":[],"candidates":[]}}"#);
            let err = parse_port_drift_envelope(&body).expect_err(&body);
            assert!(
                err.message
                    .contains(&format!("unsupported `schema` {schema}")),
                "{body}: {err}"
            );
        }
        // The same rows under `"schema":1` parse.
        let body = format!(r#"{{"schema":1,"invariants":[{row}],"candidates":[]}}"#);
        let parsed = parse_port_drift_envelope(&body).expect("schema 1 parses");
        assert_eq!(parsed.schema, PORT_DRIFT_SCHEMA_CURRENT);
        assert_eq!(parsed.invariants[0].status, DriftStatus::Partial);
        assert!(parsed.candidates.is_empty());
    }

    #[test]
    fn port_drift_envelope_rejects_unknown_top_level_key() {
        let body = r#"{"bogus":[]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("unknown envelope key"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_rejects_unknown_candidate_field() {
        let body = r#"{"schema":1,"invariants":[],"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bound","detection":"heuristic","confidence":0,"target_state":"not_linked","extra":"oops"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("unknown field") && err.message.contains("candidate"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_rejects_unknown_target_state() {
        let body = r#"{"schema":1,"invariants":[],"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bound","detection":"heuristic","confidence":0,"target_state":"linked"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("unknown target_state"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_rejects_unknown_candidate_seam_and_kind() {
        let bad_seam = r#"{"schema":1,"candidates":[{"id":"x","upstream_ref":"r","seam":"bogus","kind":"bound","detection":"heuristic","confidence":0,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(bad_seam).unwrap_err();
        assert!(err.message.contains("unknown seam"), "{}", err.message);

        let bad_kind = r#"{"schema":1,"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bogus","detection":"heuristic","confidence":0,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(bad_kind).unwrap_err();
        assert!(err.message.contains("unknown kind"), "{}", err.message);
    }

    #[test]
    fn port_drift_envelope_rejects_missing_candidate_field() {
        // `target_state` omitted.
        let body = r#"{"schema":1,"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bound","detection":"tag","confidence":1}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("missing field") && err.message.contains("target_state"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_escapes_quotes_and_backslashes_in_id_and_ref() {
        // JSON escaping in `id` / `upstream_ref` must round-trip exactly,
        // including embedded quotes, backslashes, and newlines.
        let env = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: vec![],
            candidates: vec![CandidateDrift {
                id: r#"INV-CAND-"weird"\path"#.to_string(),
                upstream_ref: "a\\b.rs:1\nnote\t\"q\"".to_string(),
                seam: InvariantSeam::Storage,
                kind: InvariantKind::Validation,
                detection: InvariantDetection::Signature,
                confidence: 1,
                target_state: CandidateDriftStatus::NotLinked,
            }],
        };
        let json = serialize_port_drift_envelope(&env);
        // Escapes are present in the wire form.
        assert!(json.contains(r#"\"weird\""#), "json: {json}");
        assert!(json.contains("\\\\path"), "json: {json}");
        assert!(json.contains("\\n"), "json: {json}");
        let parsed = parse_port_drift_envelope(&json).expect("escaped round-trips");
        assert_eq!(parsed, env);
    }

    #[test]
    fn port_drift_envelope_with_escaped_string_round_trips() {
        let body = r#"{"schema":1,"invariants":[{"invariant_id":"REQ-INV-9","status":"divergent","evidence":"e\"q\"","location":"l","severity":"s"}]}"#;
        let parsed = parse_port_drift_envelope(body).expect("parses");
        assert_eq!(parsed.schema, PORT_DRIFT_SCHEMA_CURRENT);
        assert_eq!(parsed.invariants[0].evidence, "e\"q\"");
        let reserialized = serialize_port_drift_envelope(&parsed);
        assert!(reserialized.starts_with(r#"{"schema":1,"#));
        // Re-parsing the reserialized form is stable.
        let twice = parse_port_drift_envelope(&reserialized).expect("re-parse");
        assert_eq!(twice, parsed);
    }

    // --- Adversary review hardening (attacker-influenceable on-disk input) ---

    #[test]
    fn port_drift_envelope_rejects_duplicate_top_level_key() {
        // A crafted file repeating `candidates` must not silently last-wins.
        let body = r#"{"schema":1,"candidates":[],"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bound","detection":"heuristic","confidence":0,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("duplicate") && err.message.contains("candidates"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_rejects_duplicate_schema_key() {
        let body = r#"{"schema":1,"schema":2}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("duplicate") && err.message.contains("schema"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_rejects_duplicate_candidate_field() {
        // Repeated `id` inside a candidate object must be rejected, not last-wins.
        let body = r#"{"schema":1,"candidates":[{"id":"x","id":"y","upstream_ref":"r","seam":"wire","kind":"bound","detection":"heuristic","confidence":0,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("duplicate")
                && err.message.contains("id")
                && err.message.contains("candidate"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_duplicate_enum_field_reports_duplication_not_unknown() {
        // A duplicate `seam` whose second value is malformed must still fail as a
        // duplicate (the duplicate check precedes the enum-parse), so an attacker
        // can't mask a duplicate-key probe behind an "unknown seam" message.
        let body = r#"{"schema":1,"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","seam":"bogus","kind":"bound","detection":"heuristic","confidence":0,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("duplicate") && err.message.contains("seam"),
            "{}",
            err.message
        );
        assert!(!err.message.contains("unknown seam"), "{}", err.message);
    }

    // --- DEFER-INV-L1-4: candidate `detection` / `confidence` grading signal ---

    #[test]
    fn port_drift_envelope_candidate_detection_confidence_round_trips() {
        // The two grading endpoints (strongest Tag/3 and weakest Heuristic/0,
        // the `unwrap_or(0)` boundary) must serialize→parse faithfully so a
        // consumer reading drift.json alone keeps detection-reach + strength.
        let env = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: vec![],
            candidates: vec![
                CandidateDrift {
                    id: "INV-CAND-tag".to_string(),
                    upstream_ref: "a.rs:1".to_string(),
                    seam: InvariantSeam::Auth,
                    kind: InvariantKind::FeaturePresence,
                    detection: InvariantDetection::Tag,
                    confidence: 3,
                    target_state: CandidateDriftStatus::NotLinked,
                },
                CandidateDrift {
                    id: "INV-CAND-heur".to_string(),
                    upstream_ref: "b.rs:2".to_string(),
                    seam: InvariantSeam::Wire,
                    kind: InvariantKind::Bound,
                    detection: InvariantDetection::Heuristic,
                    confidence: 0,
                    target_state: CandidateDriftStatus::NotLinked,
                },
            ],
        };
        let json = serialize_port_drift_envelope(&env);
        let parsed = parse_port_drift_envelope(&json).expect("round-trips");
        assert_eq!(parsed, env);
        // Grading fields survive typed and at both boundaries.
        assert_eq!(parsed.candidates[0].detection, InvariantDetection::Tag);
        assert_eq!(parsed.candidates[0].confidence, 3);
        assert_eq!(
            parsed.candidates[1].detection,
            InvariantDetection::Heuristic
        );
        assert_eq!(parsed.candidates[1].confidence, 0);
    }

    #[test]
    fn port_drift_envelope_candidate_field_order_is_pinned() {
        // Byte-shape contract for downstream consumers: `detection` and
        // `confidence` sit between `kind` and `target_state`, in that order,
        // with `confidence` a bare number and `detection` a quoted enum label.
        let env = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: vec![],
            candidates: vec![CandidateDrift {
                id: "INV-CAND-order".to_string(),
                upstream_ref: "x.rs:9".to_string(),
                seam: InvariantSeam::Storage,
                kind: InvariantKind::Validation,
                detection: InvariantDetection::Signature,
                confidence: 2,
                target_state: CandidateDriftStatus::NotLinked,
            }],
        };
        let got = serialize_port_drift_envelope(&env);
        assert_eq!(
            got,
            r#"{"schema":1,"invariants":[],"candidates":[{"id":"INV-CAND-order","upstream_ref":"x.rs:9","seam":"storage","kind":"validation","detection":"signature","confidence":2,"target_state":"not_linked"}]}"#
        );
    }

    /// Issue #174: a candidate object needs `detection` and `confidence`.
    #[test]
    fn port_drift_envelope_rejects_a_candidate_without_detection_or_confidence() {
        for (fields, missing) in [
            ("", "detection"),
            (r#""confidence":1,"#, "detection"),
            (r#""detection":"tag","#, "confidence"),
        ] {
            let body = format!(
                r#"{{"schema":1,"invariants":[],"candidates":[{{"id":"INV-CAND-old","upstream_ref":"r.rs:1","seam":"wire","kind":"bound",{fields}"target_state":"not_linked"}}]}}"#
            );
            let err = parse_port_drift_envelope(&body).expect_err(&body);
            assert!(
                err.message
                    .contains(&format!("missing field `{missing}` in candidate")),
                "{body}: {err}"
            );
        }
    }

    #[test]
    fn port_drift_envelope_rejects_confidence_over_max() {
        // `confidence: 4` exceeds INVARIANT_CONFIDENCE_MAX (3) and is rejected.
        let body = r#"{"schema":1,"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bound","detection":"tag","confidence":4,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("out of range") && err.message.contains("max 3"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_rejects_unknown_candidate_detection() {
        // A present-but-unknown `detection` label is rejected (NOT defaulted).
        let body = r#"{"schema":1,"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bound","detection":"bogus","confidence":1,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(err.message.contains("unknown detection"), "{}", err.message);
    }

    #[test]
    fn port_drift_envelope_rejects_duplicate_candidate_detection() {
        // A repeated `detection` key must fail as a duplicate (the dup check
        // precedes the enum-parse), not as "unknown detection" — so an attacker
        // can't mask a duplicate-key probe behind a malformed second value.
        let body = r#"{"schema":1,"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bound","detection":"tag","detection":"bogus","confidence":1,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("duplicate") && err.message.contains("detection"),
            "{}",
            err.message
        );
        assert!(
            !err.message.contains("unknown detection"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_rejects_duplicate_candidate_confidence() {
        // A repeated `confidence` key must fail as a duplicate (the dup check
        // precedes the range check), not as "out of range" — the second value
        // here (5) would otherwise trip the range guard.
        let body = r#"{"schema":1,"candidates":[{"id":"x","upstream_ref":"r","seam":"wire","kind":"bound","detection":"tag","confidence":1,"confidence":5,"target_state":"not_linked"}]}"#;
        let err = parse_port_drift_envelope(body).unwrap_err();
        assert!(
            err.message.contains("duplicate") && err.message.contains("confidence"),
            "{}",
            err.message
        );
        assert!(!err.message.contains("out of range"), "{}", err.message);
    }

    #[test]
    fn drift_entry_rejects_duplicate_field() {
        // DEFER-INV-L1-6: a crafted drift entry repeating a key must be
        // rejected, not silently last-wins (which would forge the field value).
        // Cover every one of the five `DriftEntry` fields.
        let cases = [
            (
                r#"{"schema":1,"invariants":[{"invariant_id":"a","invariant_id":"b","status":"divergent","evidence":"e","location":"l","severity":"s"}]}"#,
                "invariant_id",
            ),
            (
                r#"{"schema":1,"invariants":[{"invariant_id":"a","status":"divergent","status":"missing","evidence":"e","location":"l","severity":"s"}]}"#,
                "status",
            ),
            (
                r#"{"schema":1,"invariants":[{"invariant_id":"a","status":"divergent","evidence":"e","evidence":"e2","location":"l","severity":"s"}]}"#,
                "evidence",
            ),
            (
                r#"{"schema":1,"invariants":[{"invariant_id":"a","status":"divergent","evidence":"e","location":"l","location":"l2","severity":"s"}]}"#,
                "location",
            ),
            (
                r#"{"schema":1,"invariants":[{"invariant_id":"a","status":"divergent","evidence":"e","location":"l","severity":"s","severity":"s2"}]}"#,
                "severity",
            ),
        ];
        for (body, field) in cases {
            // Both the standalone drift parser and the port envelope share
            // `parse_drift_object`; exercise both entry points.
            let err = parse_drift_envelope(&body.replace(r#""schema":1,"#, "")).unwrap_err();
            assert!(
                err.message.contains("duplicate") && err.message.contains(field),
                "standalone {field}: {}",
                err.message
            );
            let err = parse_port_drift_envelope(body).unwrap_err();
            assert!(
                err.message.contains("duplicate") && err.message.contains(field),
                "port {field}: {}",
                err.message
            );
        }
    }

    #[test]
    fn drift_entry_duplicate_status_reports_duplication_not_unknown() {
        // A duplicate `status` whose second value is malformed must still fail
        // as a duplicate (the duplicate check precedes the enum-parse), so an
        // attacker can't mask a duplicate-key probe behind "unknown status".
        let body = r#"{"schema":1,"invariants":[{"invariant_id":"a","status":"divergent","status":"bogus","evidence":"e","location":"l","severity":"s"}]}"#;
        let err = parse_drift_envelope(&body.replace(r#""schema":1,"#, "")).unwrap_err();
        assert!(
            err.message.contains("duplicate") && err.message.contains("status"),
            "{}",
            err.message
        );
        assert!(!err.message.contains("unknown status"), "{}", err.message);
    }

    #[test]
    fn parse_string_preserves_multibyte_utf8_round_trip() {
        // Adversary long-tail: `parse_string` used `b as char`, which split
        // multi-byte codepoints into spurious Latin-1 chars. `upstream_ref`
        // now holds file paths, so a non-ASCII path must survive
        // serialize → parse intact. Cover Latin-1-accented + Cyrillic + CJK.
        let path_accented = "src/café/módulo.rs:10";
        let path_cyrillic = "src/модуль/файл.rs:42";
        let path_cjk = "src/模块/文件.rs:7";
        let env = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: vec![],
            candidates: vec![CandidateDrift {
                id: "INV-CAND-café".to_string(),
                upstream_ref: format!("{path_accented} {path_cyrillic} {path_cjk}"),
                seam: InvariantSeam::Storage,
                kind: InvariantKind::Validation,
                detection: InvariantDetection::Tag,
                confidence: 3,
                target_state: CandidateDriftStatus::NotLinked,
            }],
        };
        let json = serialize_port_drift_envelope(&env);
        let parsed = parse_port_drift_envelope(&json).expect("utf-8 round-trips");
        assert_eq!(parsed, env, "multi-byte values corrupted on parse");
        // Belt-and-suspenders: the exact bytes survive (no Latin-1 split).
        assert_eq!(parsed.candidates[0].id, "INV-CAND-café");
        assert!(parsed.candidates[0].upstream_ref.contains(path_cyrillic));
        assert!(parsed.candidates[0].upstream_ref.contains(path_cjk));
    }

    #[test]
    fn parse_string_preserves_utf8_mixed_with_escapes() {
        // The slice-accumulation path must coexist with escape handling: a
        // value mixing multi-byte runs and `\"` / `\n` escapes round-trips.
        let env = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: vec![],
            candidates: vec![CandidateDrift {
                id: "INV-CAND-1".to_string(),
                upstream_ref: "café\"quote\"\nстрока\tмодуль".to_string(),
                seam: InvariantSeam::Storage,
                kind: InvariantKind::Validation,
                detection: InvariantDetection::Heuristic,
                confidence: 0,
                target_state: CandidateDriftStatus::NotLinked,
            }],
        };
        let json = serialize_port_drift_envelope(&env);
        let parsed = parse_port_drift_envelope(&json).expect("escaped utf-8 round-trips");
        assert_eq!(parsed, env);
    }

    #[test]
    fn port_drift_envelope_candidates_array_at_limit_parses_over_limit_rejects() {
        // Build a candidates array of exactly MAX_PORT_DRIFT_CANDIDATES entries
        // (must parse) and one of MAX + 1 (must reject before over-allocating).
        fn candidate(i: usize) -> String {
            format!(
                r#"{{"id":"INV-CAND-{i}","upstream_ref":"r","seam":"wire","kind":"bound","detection":"heuristic","confidence":0,"target_state":"not_linked"}}"#
            )
        }
        fn envelope(n: usize) -> String {
            let mut s = String::from(r#"{"schema":1,"candidates":["#);
            for i in 0..n {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&candidate(i));
            }
            s.push_str("]}");
            s
        }

        let at_limit = envelope(MAX_PORT_DRIFT_CANDIDATES);
        let parsed = parse_port_drift_envelope(&at_limit).expect("at-limit array parses");
        assert_eq!(parsed.candidates.len(), MAX_PORT_DRIFT_CANDIDATES);

        let over_limit = envelope(MAX_PORT_DRIFT_CANDIDATES + 1);
        let err = parse_port_drift_envelope(&over_limit).unwrap_err();
        assert!(
            err.message.contains("candidates array exceeds maximum"),
            "{}",
            err.message
        );
    }

    #[test]
    fn port_drift_envelope_invariants_array_over_limit_rejects() {
        // The shared `parse_drift_array` cap also bounds the `invariants` array
        // reached via the port envelope.
        let mut s = String::from(r#"{"schema":1,"invariants":["#);
        for i in 0..(MAX_PORT_DRIFT_CANDIDATES + 1) {
            if i > 0 {
                s.push(',');
            }
            s.push_str(
                r#"{"invariant_id":"REQ-INV-1","status":"missing","evidence":"e","location":"l","severity":"s"}"#,
            );
        }
        s.push_str("]}");
        let err = parse_port_drift_envelope(&s).unwrap_err();
        assert!(
            err.message.contains("invariants array exceeds maximum"),
            "{}",
            err.message
        );
    }

    #[test]
    fn standalone_drift_envelope_still_parses_moderate_array_after_cap() {
        // Guard against the shared cap weakening the standalone parser: a normal
        // (well under-limit) `parse_drift_envelope` input must still succeed.
        let mut s = String::from(r#"{"invariants":["#);
        for i in 0..10 {
            if i > 0 {
                s.push(',');
            }
            s.push_str(
                r#"{"invariant_id":"REQ-INV-1","status":"missing","evidence":"e","location":"l","severity":"s"}"#,
            );
        }
        s.push_str("]}");
        let parsed = parse_drift_envelope(&s).expect("moderate standalone envelope parses");
        assert_eq!(parsed.len(), 10);
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-003 — Store write capability (promote / attach / detach / save).
    // -----------------------------------------------------------------------

    /// A promotable (proposed) invariant carrying a given candidate provenance.
    fn promotable_inv(id: &str, candidate: &str) -> Invariant {
        let mut inv = fixture_inv(id, &format!("{id} fixture"));
        inv.source_candidate_id = Some(candidate.to_string());
        inv.source_graph_hash = Some("sha256:graph0".to_string());
        inv
    }

    /// A lineage entry carrying attribution (DEC-RAKI-003 D4).
    fn attributed_lin(
        id: &str,
        file: &str,
        ls: u32,
        le: u32,
        symbol: Option<&str>,
    ) -> LineageEntry {
        LineageEntry {
            invariant_id: id.to_string(),
            file: file.to_string(),
            line_start: ls,
            line_end: le,
            symbol: symbol.map(str::to_string),
            evidence: Some("validator".to_string()),
            attributed_by: "alice@example.com".to_string(),
            date: "2026-05-29".to_string(),
            evidence_digest: None,
            claim: None,
            ..Default::default()
        }
    }

    // --- promote_invariant (create-only) ---

    #[test]
    fn promote_inserts_when_id_absent() {
        let root = tmp_root("promote-insert");
        let mut store = Store::open(&root).expect("open empty");
        let outcome = store
            .promote_invariant(promotable_inv("REQ-INV-200", "INV-CAND-aaaa"))
            .expect("promote");
        assert_eq!(outcome, PromoteOutcome::Inserted);
        assert!(store.get("REQ-INV-200").is_some());
        assert_eq!(
            store.get("REQ-INV-200").unwrap().status,
            InvariantStatus::Proposed
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn promote_is_noop_when_id_present_with_matching_source() {
        let root = tmp_root("promote-noop");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-201", "INV-CAND-bbbb"))
            .expect("first promote");
        // Re-promote same id + same candidate ⇒ no-op.
        let outcome = store
            .promote_invariant(promotable_inv("REQ-INV-201", "INV-CAND-bbbb"))
            .expect("re-promote");
        assert_eq!(outcome, PromoteOutcome::NoOp);
        assert_eq!(store.all().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn promote_errors_when_id_present_with_different_source() {
        let root = tmp_root("promote-conflict");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-202", "INV-CAND-cccc"))
            .expect("first promote");
        let err = store
            .promote_invariant(promotable_inv("REQ-INV-202", "INV-CAND-dddd"))
            .expect_err("conflicting source");
        match err {
            StoreError::IdConflict {
                id,
                existing_source,
                incoming_source,
            } => {
                assert_eq!(id, "REQ-INV-202");
                assert_eq!(existing_source.as_deref(), Some("INV-CAND-cccc"));
                assert_eq!(incoming_source.as_deref(), Some("INV-CAND-dddd"));
            }
            other => panic!("expected IdConflict, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn promote_errors_when_promoting_candidate_onto_hand_authored_id() {
        // DEFER (promote None==None): the real CLI path. A hand-authored
        // invariant carries `source_candidate_id: None`. Promoting a candidate
        // (`Some(x)`) onto that id must CONFLICT, not silently no-op (the old
        // `existing == incoming` check let `None != Some(x)` fall through to
        // IdConflict here, but the symmetric `None == None` case below was the
        // real bug). Asserts the existing-`None` half of the guard.
        let root = tmp_root("promote-onto-hand-authored");
        let mut store = Store::open(&root).expect("open empty");
        // Seed a hand-authored invariant (no provenance) via the public path.
        let outcome = store
            .promote_invariant(fixture_inv("REQ-INV-205", "hand-authored"))
            .expect("seed hand-authored");
        assert_eq!(outcome, PromoteOutcome::Inserted);
        assert_eq!(store.get("REQ-INV-205").unwrap().source_candidate_id, None);
        // Now promote a real candidate onto that same id.
        let err = store
            .promote_invariant(promotable_inv("REQ-INV-205", "INV-CAND-real"))
            .expect_err("candidate onto hand-authored id must conflict");
        match err {
            StoreError::IdConflict {
                id,
                existing_source,
                incoming_source,
            } => {
                assert_eq!(id, "REQ-INV-205");
                assert_eq!(existing_source, None);
                assert_eq!(incoming_source.as_deref(), Some("INV-CAND-real"));
            }
            other => panic!("expected IdConflict, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn promote_errors_when_both_sources_none_not_silent_noop() {
        // DEFER (promote None==None): the library-level regression. Two
        // hand-authored invariants (both `source_candidate_id: None`) sharing
        // an id must CONFLICT, not no-op. The old `existing == inv` check
        // treated `None == None` as a match and returned NoOp, silently
        // swallowing a genuine id collision with no shared provenance.
        let root = tmp_root("promote-none-none");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(fixture_inv("REQ-INV-206", "first hand-authored"))
            .expect("seed first");
        let err = store
            .promote_invariant(fixture_inv("REQ-INV-206", "second hand-authored"))
            .expect_err("None==None collision must conflict, not no-op");
        match err {
            StoreError::IdConflict {
                id,
                existing_source,
                incoming_source,
            } => {
                assert_eq!(id, "REQ-INV-206");
                assert_eq!(existing_source, None);
                assert_eq!(incoming_source, None);
            }
            other => panic!("expected IdConflict, got {other:?}"),
        }
        // Store is unchanged: the original block survives untouched.
        assert_eq!(store.all().len(), 1);
        assert_eq!(
            store.get("REQ-INV-206").unwrap().title,
            "first hand-authored"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn promote_never_mutates_existing_status_or_lineage() {
        // Spec D2: a re-promote (no-op) must never demote an already-implemented
        // invariant nor disturb its lineage.
        let root = tmp_root("promote-no-mutate");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-203", "INV-CAND-eeee"))
            .expect("promote");
        // Attach to flip it to implemented.
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-203",
                "src/a.rs",
                1,
                5,
                Some("a::f"),
            ))
            .expect("attach");
        assert_eq!(
            store.get("REQ-INV-203").unwrap().status,
            InvariantStatus::Implemented
        );
        // Re-promote (matching source) — must stay implemented, lineage intact.
        let outcome = store
            .promote_invariant(promotable_inv("REQ-INV-203", "INV-CAND-eeee"))
            .expect("re-promote");
        assert_eq!(outcome, PromoteOutcome::NoOp);
        assert_eq!(
            store.get("REQ-INV-203").unwrap().status,
            InvariantStatus::Implemented
        );
        assert_eq!(store.lineage("REQ-INV-203").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn promote_rejects_non_proposed_status_on_create() {
        let root = tmp_root("promote-bad-status");
        let mut store = Store::open(&root).expect("open empty");
        let mut inv = promotable_inv("REQ-INV-204", "INV-CAND-ffff");
        inv.status = InvariantStatus::Implemented;
        let err = store.promote_invariant(inv).expect_err("non-proposed");
        match err {
            StoreError::InvalidPromoteStatus { id, status } => {
                assert_eq!(id, "REQ-INV-204");
                assert_eq!(status, "implemented");
            }
            other => panic!("expected InvalidPromoteStatus, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- attach_lineage (status transitions + identity key) ---

    #[test]
    fn attach_flips_proposed_to_implemented() {
        let root = tmp_root("attach-flip");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-210", "INV-CAND-1"))
            .expect("promote");
        let outcome = store
            .attach_lineage(attributed_lin("REQ-INV-210", "src/x.rs", 10, 20, None))
            .expect("attach");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        assert_eq!(
            outcome.status_change,
            Some((InvariantStatus::Proposed, InvariantStatus::Implemented))
        );
        assert_eq!(
            store.get("REQ-INV-210").unwrap().status,
            InvariantStatus::Implemented
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attach_same_identity_key_updates_in_place_no_status_change() {
        let root = tmp_root("attach-update");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-211", "INV-CAND-2"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-211",
                "src/x.rs",
                10,
                20,
                Some("x::f"),
            ))
            .expect("first attach");
        // Same identity key (file/lines/symbol), different evidence + attribution.
        let mut refreshed = attributed_lin("REQ-INV-211", "src/x.rs", 10, 20, Some("x::f"));
        refreshed.evidence = Some("refreshed evidence".to_string());
        refreshed.attributed_by = "bob@example.com".to_string();
        let outcome = store.attach_lineage(refreshed).expect("re-attach");
        assert_eq!(outcome.entry_action, AttachEntryAction::UpdatedInPlace);
        // Already implemented ⇒ no status change.
        assert_eq!(outcome.status_change, None);
        // Exactly one entry; evidence + attribution refreshed.
        let entries = store.lineage("REQ-INV-211");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].evidence.as_deref(), Some("refreshed evidence"));
        assert_eq!(entries[0].attributed_by, "bob@example.com");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attach_distinct_span_appends_second_entry() {
        let root = tmp_root("attach-append");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-212", "INV-CAND-3"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin("REQ-INV-212", "src/x.rs", 10, 20, None))
            .expect("first");
        // Different line range ⇒ distinct identity key ⇒ append.
        let outcome = store
            .attach_lineage(attributed_lin("REQ-INV-212", "src/x.rs", 30, 40, None))
            .expect("second");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        assert_eq!(outcome.status_change, None); // already implemented
        assert_eq!(store.lineage("REQ-INV-212").len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attach_symbol_none_vs_some_are_distinct_spans() {
        // Identity key includes `symbol`: None and Some("x") are NOT the same
        // span, so a second attach appends rather than updating in place.
        let root = tmp_root("attach-symbol-key");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-213", "INV-CAND-4"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin("REQ-INV-213", "src/x.rs", 1, 5, None))
            .expect("none-symbol");
        let outcome = store
            .attach_lineage(attributed_lin(
                "REQ-INV-213",
                "src/x.rs",
                1,
                5,
                Some("x::f"),
            ))
            .expect("some-symbol");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        assert_eq!(store.lineage("REQ-INV-213").len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    // -----------------------------------------------------------------------
    // Issue #102, ADR-0010 — attach in replace mode.
    // -----------------------------------------------------------------------

    #[test]
    fn replace_swaps_the_one_line_range_span_of_the_file() {
        let root = tmp_root("replace-one");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-500", "INV-CAND-500"))
            .expect("promote");
        store
            .promote_invariant(promotable_inv("REQ-INV-501", "INV-CAND-501"))
            .expect("promote other");
        let mut first = attributed_lin("REQ-INV-500", "src/x.rs", 10, 20, Some("x::f"));
        first.claim = Some("C-1".to_string());
        store.attach_lineage(first).expect("first");
        // Never candidates: another file, a symbol-anchored span of the same
        // file, and another invariant's span in the same file.
        store
            .attach_lineage(attributed_lin("REQ-INV-500", "src/y.rs", 10, 20, None))
            .expect("other file");
        store
            .attach_lineage(anchored_lin("REQ-INV-500", "src/x.rs", 50, 60, "guard"))
            .expect("anchored");
        store
            .attach_lineage(attributed_lin("REQ-INV-501", "src/x.rs", 10, 20, None))
            .expect("other invariant");

        let mut moved = attributed_lin("REQ-INV-500", "src/x.rs", 30, 45, None);
        moved.evidence = Some("moved".to_string());
        let outcome = store
            .attach_lineage_replacing(moved, None)
            .expect("replace");
        assert_eq!(
            outcome.entry_action,
            AttachEntryAction::Replaced {
                line_start: 10,
                line_end: 20,
                symbol: Some("x::f".to_string()),
            }
        );
        assert_eq!(outcome.status_change, None);
        assert_eq!(
            store.get("REQ-INV-500").unwrap().status,
            InvariantStatus::Implemented
        );

        let entries = store.lineage("REQ-INV-500");
        assert_eq!(entries.len(), 3, "same number of spans");
        let ranges: Vec<_> = entries
            .iter()
            .map(|e| (e.file.as_str(), e.line_start, e.line_end, e.anchor.clone()))
            .collect();
        assert!(ranges.contains(&("src/x.rs", 30, 45, LineageAnchor::Lines)));
        assert!(!ranges.contains(&("src/x.rs", 10, 20, LineageAnchor::Lines)));
        assert!(ranges.contains(&("src/y.rs", 10, 20, LineageAnchor::Lines)));
        assert!(ranges.contains(&("src/x.rs", 50, 60, LineageAnchor::Symbol)));
        let new = entries
            .iter()
            .find(|e| e.line_start == 30)
            .expect("new span");
        // The claim link is kept; everything else is the new attach.
        assert_eq!(new.claim.as_deref(), Some("C-1"));
        assert_eq!(new.evidence.as_deref(), Some("moved"));
        assert_eq!(new.symbol, None);
        // The other invariant's span is untouched.
        let other = store.lineage("REQ-INV-501");
        assert_eq!(other.len(), 1);
        assert_eq!((other[0].line_start, other[0].line_end), (10, 20));

        // An explicit claim on the new span wins over the stored one.
        let mut reclaimed = attributed_lin("REQ-INV-500", "src/x.rs", 31, 46, None);
        reclaimed.claim = Some("C-2".to_string());
        store
            .attach_lineage_replacing(reclaimed, None)
            .expect("replace with claim");
        let entries = store.lineage("REQ-INV-500");
        assert_eq!(entries.len(), 3);
        let new = entries
            .iter()
            .find(|e| e.line_start == 31)
            .expect("new span");
        assert_eq!(new.claim.as_deref(), Some("C-2"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_appends_when_the_file_has_no_line_range_span() {
        let root = tmp_root("replace-none");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-510", "INV-CAND-510"))
            .expect("promote");
        // Zero spans at all: append and flip, as without replace.
        let outcome = store
            .attach_lineage_replacing(attributed_lin("REQ-INV-510", "src/y.rs", 1, 5, None), None)
            .expect("first");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        assert_eq!(
            outcome.status_change,
            Some((InvariantStatus::Proposed, InvariantStatus::Implemented))
        );
        // A span in another file and a symbol-anchored span in this file do
        // not count: still an append, and both stay.
        store
            .attach_lineage(anchored_lin("REQ-INV-510", "src/x.rs", 7, 12, "guard"))
            .expect("anchored");
        let outcome = store
            .attach_lineage_replacing(attributed_lin("REQ-INV-510", "src/x.rs", 1, 5, None), None)
            .expect("second");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        assert_eq!(outcome.status_change, None);
        assert_eq!(store.lineage("REQ-INV-510").len(), 3);

        // The one span with the same key is a refresh, not a replacement.
        let outcome = store
            .attach_lineage_replacing(attributed_lin("REQ-INV-510", "src/x.rs", 1, 5, None), None)
            .expect("same range");
        assert_eq!(outcome.entry_action, AttachEntryAction::UpdatedInPlace);
        assert_eq!(store.lineage("REQ-INV-510").len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_refuses_two_or_more_line_range_spans_and_changes_nothing() {
        let root = tmp_root("replace-ambiguous");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-520", "INV-CAND-520"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin("REQ-INV-520", "src/x.rs", 1, 5, None))
            .expect("first");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-520",
                "src/x.rs",
                9,
                12,
                Some("x::g"),
            ))
            .expect("second");
        let before: Vec<LineageEntry> = store.lineage_all().to_vec();

        let err = store
            .attach_lineage_replacing(
                attributed_lin("REQ-INV-520", "src/x.rs", 20, 30, None),
                None,
            )
            .expect_err("ambiguous");
        match &err {
            StoreError::AmbiguousReplace { id, file, spans } => {
                assert_eq!(id, "REQ-INV-520");
                assert_eq!(file, "src/x.rs");
                let ranges: Vec<_> = spans.iter().map(|e| (e.line_start, e.line_end)).collect();
                assert_eq!(ranges, vec![(1, 5), (9, 12)]);
            }
            other => panic!("expected AmbiguousReplace, got {other:?}"),
        }
        let text = err.to_string();
        assert!(text.contains("src/x.rs:1-5"), "{text}");
        assert!(text.contains("src/x.rs:9-12 (x::g)"), "{text}");
        assert_eq!(store.lineage_all(), before.as_slice());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_runs_the_attach_gates_before_it_touches_a_span() {
        let root = tmp_root("replace-gates");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-530", "INV-CAND-530"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin("REQ-INV-530", "src/x.rs", 1, 5, None))
            .expect("first");
        let before: Vec<LineageEntry> = store.lineage_all().to_vec();

        // A title on an implemented invariant is refused first.
        let err = store
            .attach_lineage_replacing(
                attributed_lin("REQ-INV-530", "src/x.rs", 20, 30, None),
                Some("New title"),
            )
            .expect_err("title");
        assert!(matches!(err, StoreError::TitleRejected { .. }), "{err:?}");
        // So is an unknown invariant.
        let err = store
            .attach_lineage_replacing(
                attributed_lin("REQ-INV-NOPE", "src/x.rs", 20, 30, None),
                None,
            )
            .expect_err("unknown");
        assert!(matches!(err, StoreError::InvariantNotFound(_)), "{err:?}");
        assert_eq!(store.lineage_all(), before.as_slice());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_with_a_symbol_anchored_entry_attaches_as_without_replace() {
        // The replace rule is for line-range entries only. A symbol-anchored
        // entry handed to `attach_lineage_replacing` neither removes a
        // line-range span of the file nor is refused for two of them.
        let root = tmp_root("replace-symbol-entry");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-540", "INV-CAND-540"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin("REQ-INV-540", "src/x.rs", 1, 5, None))
            .expect("line span");

        // One line-range span in the file: appended next to it, not in its
        // place.
        let outcome = store
            .attach_lineage_replacing(
                anchored_lin("REQ-INV-540", "src/x.rs", 50, 60, "guard"),
                None,
            )
            .expect("symbol entry, one line span");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        let spans = |store: &Store| -> Vec<(u32, u32, LineageAnchor)> {
            store
                .lineage("REQ-INV-540")
                .iter()
                .map(|e| (e.line_start, e.line_end, e.anchor.clone()))
                .collect()
        };
        assert_eq!(
            spans(&store),
            vec![
                (1, 5, LineageAnchor::Lines),
                (50, 60, LineageAnchor::Symbol)
            ]
        );

        // The same symbol again, at a new range: refreshed in place, and the
        // line-range span is still there.
        let outcome = store
            .attach_lineage_replacing(
                anchored_lin("REQ-INV-540", "src/x.rs", 70, 80, "guard"),
                None,
            )
            .expect("symbol entry, refresh");
        assert_eq!(outcome.entry_action, AttachEntryAction::UpdatedInPlace);
        assert_eq!(
            spans(&store),
            vec![
                (1, 5, LineageAnchor::Lines),
                (70, 80, LineageAnchor::Symbol)
            ]
        );

        // Two line-range spans in the file: a symbol-anchored entry is still
        // appended, not refused as ambiguous.
        store
            .attach_lineage(attributed_lin("REQ-INV-540", "src/x.rs", 9, 12, None))
            .expect("second line span");
        let outcome = store
            .attach_lineage_replacing(
                anchored_lin("REQ-INV-540", "src/x.rs", 90, 95, "other"),
                None,
            )
            .expect("symbol entry, two line spans");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        assert_eq!(
            spans(&store),
            vec![
                (1, 5, LineageAnchor::Lines),
                (70, 80, LineageAnchor::Symbol),
                (9, 12, LineageAnchor::Lines),
                (90, 95, LineageAnchor::Symbol)
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // -----------------------------------------------------------------------
    // Issue #101, ADR-0009 — symbol-anchored lineage entries.
    // -----------------------------------------------------------------------

    fn anchored_lin(id: &str, file: &str, ls: u32, le: u32, symbol: &str) -> LineageEntry {
        LineageEntry {
            anchor: LineageAnchor::Symbol,
            ..attributed_lin(id, file, ls, le, Some(symbol))
        }
    }

    #[test]
    fn lineage_anchor_marker_round_trips_next_to_file_and_symbol() {
        let mut entry = anchored_lin("REQ-INV-300", "src/x.rs", 7, 12, "x::guard");
        entry.evidence_digest = Some("0123456789abcdef".to_string());
        let block = entry.to_block();
        assert!(
            block.contains(
                "file: src/x.rs\nline-start: 7\nline-end: 12\nsymbol: x::guard\nanchor: symbol\n"
            ),
            "{block}"
        );
        let parsed = LineageEntry::parse(&block).expect("parse");
        assert_eq!(parsed.anchor, LineageAnchor::Symbol);
        assert_eq!(parsed, entry);
        assert_eq!(parsed.to_block(), block);
    }

    #[test]
    fn lineage_block_without_anchor_is_a_line_range_and_round_trips_byte_identically() {
        for block in [
            "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: 1\nline-end: 2\n\
             attributed-by: al@example.com\ndate: 2026-05-29\n",
            "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: 3\nline-end: 9\nsymbol: x::f\n\
             evidence: regex\nattributed-by: al@example.com\ndate: 2026-05-29\n\
             evidence-digest: 0123456789abcdef\nclaim: claim_a\n",
        ] {
            let parsed = LineageEntry::parse(block).expect("parse");
            assert_eq!(parsed.anchor, LineageAnchor::Lines);
            assert_eq!(parsed.anchor, LineageAnchor::default());
            let reemitted = parsed.to_block();
            assert!(!reemitted.contains("anchor"), "{reemitted}");
            assert_eq!(reemitted, block);
        }
    }

    /// Issue #174: an `anchor` value that is not `symbol` is rejected.
    #[test]
    fn lineage_anchor_unknown_value_is_rejected() {
        for value in ["quantum", "Symbol", "symbols", "lines", ""] {
            let block = format!(
                "invariant-id: REQ-INV-001\nfile: x.rs\nline-start: 1\nline-end: 2\nsymbol: f\nanchor: {value}\nattributed-by: al@example.com\ndate: 2026-05-29\n"
            );
            let err = LineageEntry::parse(&block).expect_err(value);
            assert!(
                err.message.contains("unknown `anchor` value"),
                "{value:?}: {err}"
            );
        }
    }

    #[test]
    fn lineage_anchor_marker_is_sanitized_on_write() {
        // A control character in the value must not start a second line that
        // re-targets the entry (same rule as every other block field).
        let entry = LineageEntry {
            anchor: LineageAnchor::Unknown("x\ninvariant-id: REQ-INV-ADMIN".to_string()),
            ..attributed_lin("REQ-INV-301", "src/x.rs", 1, 2, None)
        };
        let block = entry.to_block();
        assert_eq!(
            block
                .lines()
                .filter(|l| l.starts_with("invariant-id:"))
                .count(),
            1,
            "{block}"
        );
        // The sanitized value is one line; it is not `symbol`, so the block
        // is rejected on read instead of re-targeting the entry.
        assert!(LineageEntry::parse(&block).is_err());
    }

    #[test]
    fn lineage_anchor_symbol_attach_refreshes_in_place_when_the_range_moved() {
        let root = tmp_root("anchor-refresh");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-302", "INV-CAND-5"))
            .expect("promote");
        let first = store
            .attach_lineage(anchored_lin("REQ-INV-302", "src/x.rs", 7, 12, "guard"))
            .expect("first");
        assert_eq!(first.entry_action, AttachEntryAction::Appended);

        // Same file and symbol, another range: the one entry is refreshed.
        let mut moved = anchored_lin("REQ-INV-302", "src/x.rs", 20, 27, "guard");
        moved.evidence_digest = Some("fedcba9876543210".to_string());
        let second = store.attach_lineage(moved.clone()).expect("second");
        assert_eq!(second.entry_action, AttachEntryAction::UpdatedInPlace);
        assert_eq!(store.lineage("REQ-INV-302"), vec![&moved]);

        // Another symbol, another file, or a line-range entry on the same
        // lines and symbol are different spans.
        for other in [
            anchored_lin("REQ-INV-302", "src/x.rs", 20, 27, "other"),
            anchored_lin("REQ-INV-302", "src/y.rs", 20, 27, "guard"),
            attributed_lin("REQ-INV-302", "src/x.rs", 20, 27, Some("guard")),
        ] {
            let outcome = store.attach_lineage(other).expect("distinct");
            assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        }
        assert_eq!(store.lineage("REQ-INV-302").len(), 4);

        // The marker survives save and open.
        store.save(&root).expect("save");
        let reopened = Store::open(&root).expect("reopen");
        let anchors: Vec<&LineageAnchor> = reopened
            .lineage("REQ-INV-302")
            .iter()
            .map(|e| &e.anchor)
            .collect();
        assert_eq!(
            anchors
                .iter()
                .filter(|a| ***a == LineageAnchor::Symbol)
                .count(),
            3
        );
        assert_eq!(
            anchors
                .iter()
                .filter(|a| ***a == LineageAnchor::Lines)
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lineage_anchor_symbol_detach_ignores_lines_and_demotes_on_last() {
        let root = tmp_root("anchor-detach");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-303", "INV-CAND-6"))
            .expect("promote");
        store
            .attach_lineage(anchored_lin("REQ-INV-303", "src/x.rs", 7, 12, "guard"))
            .expect("anchored");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-303",
                "src/x.rs",
                7,
                12,
                Some("guard"),
            ))
            .expect("line range");
        assert_eq!(store.lineage("REQ-INV-303").len(), 2);

        // Unknown symbol / file: nothing removed.
        for (file, symbol) in [("src/x.rs", "other"), ("src/y.rs", "guard")] {
            let err = store
                .detach_symbol_anchored_lineage("REQ-INV-303", file, symbol)
                .expect_err("no such span");
            assert!(matches!(err, StoreError::LineageNotFound(_)), "{err:?}");
        }
        let err = store
            .detach_symbol_anchored_lineage("REQ-INV-999", "src/x.rs", "guard")
            .expect_err("unknown invariant");
        assert!(matches!(err, StoreError::InvariantNotFound(_)), "{err:?}");

        // The line-range detach takes the line-range entry, not the anchored
        // one that stores the same lines.
        let outcome = store
            .detach_lineage("REQ-INV-303", "src/x.rs", 7, 12, Some("guard"))
            .expect("line-range detach");
        assert_eq!(outcome.demoted, None);
        let left = store.lineage("REQ-INV-303");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].anchor, LineageAnchor::Symbol);
        // And cannot take the anchored one.
        let err = store
            .detach_lineage("REQ-INV-303", "src/x.rs", 7, 12, Some("guard"))
            .expect_err("anchored entry is not a line range");
        assert!(matches!(err, StoreError::LineageNotFound(_)), "{err:?}");

        let outcome = store
            .detach_symbol_anchored_lineage("REQ-INV-303", "src/x.rs", "guard")
            .expect("anchored detach");
        assert_eq!(
            outcome.demoted,
            Some((InvariantStatus::Implemented, InvariantStatus::Proposed))
        );
        assert!(store.lineage("REQ-INV-303").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attach_implements_deferred_and_clears_trigger() {
        // ADR-0007: attach is how planned work becomes done.
        let root = tmp_root("attach-deferred");
        let mut deferred = fixture_inv("REQ-INV-214", "deferred one");
        deferred.status = InvariantStatus::Deferred;
        deferred.defer_trigger = Some("issue #14".to_string());
        deferred.defer_by = Some("al@example.com".to_string());
        let other = fixture_inv("REQ-INV-216", "bystander");
        write_store(&root, &[deferred, other.clone()]);
        let mut store = Store::open(&root).expect("reopen");

        let outcome = store
            .attach_lineage(attributed_lin("REQ-INV-214", "src/x.rs", 1, 2, None))
            .expect("deferred is attachable");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        assert_eq!(
            outcome.status_change,
            Some((InvariantStatus::Deferred, InvariantStatus::Implemented))
        );
        let inv = store.get("REQ-INV-214").expect("still there");
        assert_eq!(inv.status, InvariantStatus::Implemented);
        assert_eq!(inv.defer_trigger, None);
        assert_eq!(inv.defer_by, None);
        assert_eq!(store.lineage("REQ-INV-214").len(), 1);
        assert_eq!(store.get("REQ-INV-216"), Some(&other));

        // Persisted without any defer line, and it re-opens as implemented.
        store.save(&root).expect("save");
        let text = std::fs::read_to_string(root.join("store.txt")).expect("store.txt");
        assert!(!text.contains("defer-trigger:"), "{text}");
        assert!(!text.contains("defer-by:"), "{text}");
        let reopened = Store::open(&root).expect("reopen saved");
        assert_eq!(
            reopened.get("REQ-INV-214").map(|i| i.status),
            Some(InvariantStatus::Implemented)
        );

        // A second span on the now-implemented invariant changes no status.
        let outcome = store
            .attach_lineage(attributed_lin("REQ-INV-214", "src/y.rs", 1, 2, None))
            .expect("second span");
        assert_eq!(outcome.status_change, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A deferred `REQ-INV-220` with a placeholder title plus a proposed
    /// `REQ-INV-221`, an implemented `REQ-INV-222` and an invalid
    /// `REQ-INV-223`.
    fn title_fixture(slug: &str) -> (std::path::PathBuf, Store) {
        let root = tmp_root(slug);
        let mut deferred = fixture_inv("REQ-INV-220", "Planned work for claim_a");
        deferred.status = InvariantStatus::Deferred;
        deferred.defer_trigger = Some("issue #14".to_string());
        deferred.defer_by = Some("al@example.com".to_string());
        let proposed = fixture_inv("REQ-INV-221", "proposed one");
        let mut implemented = fixture_inv("REQ-INV-222", "implemented one");
        implemented.status = InvariantStatus::Implemented;
        let mut invalid = fixture_inv("REQ-INV-223", "invalid one");
        invalid.status = InvariantStatus::Invalid;
        write_store(&root, &[deferred, proposed, implemented, invalid]);
        let store = Store::open(&root).expect("reopen");
        (root, store)
    }

    #[test]
    fn attach_with_title_retitles_a_deferred_invariant() {
        let (root, mut store) = title_fixture("attach-title-ok");
        let before = store.get("REQ-INV-220").expect("there").clone();
        let bystander = store.get("REQ-INV-221").expect("there").clone();

        let outcome = store
            .attach_lineage_with_title(
                attributed_lin("REQ-INV-220", "src/x.rs", 1, 2, None),
                Some("  Guard rejects bad input  "),
            )
            .expect("deferred accepts a title");
        assert_eq!(outcome.entry_action, AttachEntryAction::Appended);
        assert_eq!(
            outcome.status_change,
            Some((InvariantStatus::Deferred, InvariantStatus::Implemented))
        );
        // Only title, status and the defer data changed.
        let mut expected = before;
        expected.title = "Guard rejects bad input".to_string();
        expected.status = InvariantStatus::Implemented;
        expected.defer_trigger = None;
        expected.defer_by = None;
        assert_eq!(store.get("REQ-INV-220"), Some(&expected));
        assert_eq!(store.get("REQ-INV-221"), Some(&bystander));
        assert_eq!(store.lineage("REQ-INV-220").len(), 1);

        // It survives a save and a re-open.
        store.save(&root).expect("save");
        let text = std::fs::read_to_string(root.join("store.txt")).expect("store.txt");
        assert!(text.contains("title: Guard rejects bad input\n"), "{text}");
        assert!(!text.contains("Planned work for claim_a"), "{text}");
        let reopened = Store::open(&root).expect("reopen saved");
        assert_eq!(reopened.get("REQ-INV-220"), Some(&expected));

        // Implemented now: a second titled attach is refused.
        let err = store
            .attach_lineage_with_title(
                attributed_lin("REQ-INV-220", "src/y.rs", 1, 2, None),
                Some("Another title"),
            )
            .expect_err("implemented refuses a title");
        assert!(
            matches!(
                err,
                StoreError::TitleRejected {
                    status: "implemented",
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(store.get("REQ-INV-220"), Some(&expected));
        assert_eq!(store.lineage("REQ-INV-220").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attach_with_title_rejects_non_deferred_and_changes_nothing() {
        let (root, mut store) = title_fixture("attach-title-reject");
        for (id, status) in [("REQ-INV-221", "proposed"), ("REQ-INV-222", "implemented")] {
            let before = store.get(id).expect("there").clone();
            let err = store
                .attach_lineage_with_title(
                    attributed_lin(id, "src/x.rs", 1, 2, None),
                    Some("New title"),
                )
                .expect_err("non-deferred refuses a title");
            match &err {
                StoreError::TitleRejected { id: got, status: s } => {
                    assert_eq!(got, id);
                    assert_eq!(*s, status);
                }
                other => panic!("{id}: {other:?}"),
            }
            assert!(err.to_string().contains("deferred to implemented"), "{err}");
            assert_eq!(store.get(id), Some(&before), "{id}");
            assert!(store.lineage(id).is_empty(), "{id}: no span added");
        }

        // The existing errors win over the title gate.
        let err = store
            .attach_lineage_with_title(
                attributed_lin("REQ-INV-223", "src/x.rs", 1, 2, None),
                Some("New title"),
            )
            .expect_err("invalid");
        assert!(
            matches!(
                err,
                StoreError::RejectedStatus {
                    status: "invalid",
                    ..
                }
            ),
            "{err:?}"
        );
        let err = store
            .attach_lineage_with_title(
                attributed_lin("REQ-INV-999", "src/x.rs", 1, 2, None),
                Some("New title"),
            )
            .expect_err("unknown");
        assert!(matches!(err, StoreError::InvariantNotFound(_)), "{err:?}");

        // A bad title on a deferred invariant leaves it deferred, untitled
        // and without a span.
        let before = store.get("REQ-INV-220").expect("there").clone();
        for bad in ["", "   ", "two\nlines", "tab\there", "esc\u{1b}[0m"] {
            let err = store
                .attach_lineage_with_title(
                    attributed_lin("REQ-INV-220", "src/x.rs", 1, 2, None),
                    Some(bad),
                )
                .expect_err("bad title");
            assert!(matches!(err, StoreError::DeferRejected { .. }), "{err:?}");
            assert_eq!(store.get("REQ-INV-220"), Some(&before), "{bad:?}");
            assert!(store.lineage("REQ-INV-220").is_empty(), "{bad:?}");
        }
        assert!(store.lineage_all().is_empty());

        // Without a title nothing changed for a proposed invariant.
        let outcome = store
            .attach_lineage_with_title(attributed_lin("REQ-INV-221", "src/x.rs", 1, 2, None), None)
            .expect("plain attach");
        assert_eq!(
            outcome.status_change,
            Some((InvariantStatus::Proposed, InvariantStatus::Implemented))
        );
        assert_eq!(
            store.get("REQ-INV-221").map(|i| i.title.as_str()),
            Some("proposed one")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attach_still_rejects_invalid() {
        let root = tmp_root("attach-rejected");
        // `promote_invariant` only creates `proposed` invariants, so the
        // invalid block is authored directly and re-opened.
        let mut invalid = fixture_inv("REQ-INV-215", "invalid one");
        invalid.status = InvariantStatus::Invalid;
        write_store(&root, std::slice::from_ref(&invalid));
        let mut store = Store::open(&root).expect("reopen");

        let err = store
            .attach_lineage(attributed_lin("REQ-INV-215", "src/x.rs", 1, 2, None))
            .expect_err("invalid rejected");
        match err {
            StoreError::RejectedStatus { id, status } => {
                assert_eq!(id, "REQ-INV-215");
                assert_eq!(status, "invalid");
            }
            other => panic!("expected RejectedStatus, got {other:?}"),
        }
        // Store unchanged on rejection.
        assert!(store.lineage("REQ-INV-215").is_empty());
        assert_eq!(store.get("REQ-INV-215"), Some(&invalid));
        let _ = std::fs::remove_dir_all(&root);
    }

    // ----- Store::defer_invariant (issue #93, ADR-0007) -----

    #[test]
    fn defer_by_round_trips_and_is_optional() {
        let mut inv = fixture_inv("REQ-INV-230", "planned");
        // Absent: no line, parses back as `None`, block unchanged.
        let old_block = inv.to_block();
        assert!(!old_block.contains("defer-by"));
        let parsed = Invariant::parse(&old_block).expect("parse old block");
        assert_eq!(parsed.defer_by, None);
        assert_eq!(parsed.to_block(), old_block);

        // Set: emitted directly after `defer-trigger`, and read back.
        inv.status = InvariantStatus::Deferred;
        inv.defer_trigger = Some("issue #14".to_string());
        inv.defer_by = Some("al@example.com".to_string());
        let block = inv.to_block();
        assert!(
            block.contains("defer-trigger: issue #14\ndefer-by: al@example.com\n"),
            "{block}"
        );
        let parsed = Invariant::parse(&block).expect("parse new block");
        assert_eq!(parsed, inv);
        assert_eq!(parsed.to_block(), block);

        // A control character cannot forge a second line.
        inv.defer_by = Some("al\nstatus: implemented".to_string());
        let parsed = Invariant::parse(&inv.to_block()).expect("parse sanitized");
        assert_eq!(parsed.status, InvariantStatus::Deferred);
    }

    #[test]
    fn store_without_defer_by_resaves_byte_identically() {
        let root = tmp_root("defer-by-old-store");
        let mut deferred = fixture_inv("REQ-INV-231", "hand-deferred");
        deferred.status = InvariantStatus::Deferred;
        deferred.defer_trigger = Some("after the audit".to_string());
        let mut store = Store::open(&root).expect("open empty");
        store.invariants.push(deferred);
        store.save(&root).expect("save");
        let before = std::fs::read(root.join("store.txt")).expect("store.txt");
        assert!(!String::from_utf8_lossy(&before).contains("defer-by"));

        let reopened = Store::open(&root).expect("reopen");
        assert_eq!(reopened.get("REQ-INV-231").unwrap().defer_by, None);
        reopened.save(&root).expect("re-save");
        assert_eq!(std::fs::read(root.join("store.txt")).unwrap(), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn defer_moves_proposed_and_replaces_trigger_on_redefer() {
        let root = tmp_root("defer-existing");
        let mut store = Store::open(&root).expect("open empty");
        let bystander = fixture_inv("REQ-INV-233", "bystander");
        store.invariants.push(fixture_inv("REQ-INV-232", "planned"));
        store.invariants.push(bystander.clone());

        let outcome = store
            .defer_invariant(
                "REQ-INV-232",
                "  issue #14 ",
                " al@example.com ",
                None,
                None,
            )
            .expect("defer proposed");
        assert_eq!(
            outcome,
            DeferOutcome::Deferred {
                from: InvariantStatus::Proposed
            }
        );
        let inv = store.get("REQ-INV-232").unwrap();
        assert_eq!(inv.status, InvariantStatus::Deferred);
        assert_eq!(inv.defer_trigger.as_deref(), Some("issue #14"));
        assert_eq!(inv.defer_by.as_deref(), Some("al@example.com"));
        assert_eq!(store.get("REQ-INV-233"), Some(&bystander));
        assert!(store.lineage_all().is_empty());

        let once = store.get("REQ-INV-232").unwrap().clone();
        let outcome = store
            .defer_invariant("REQ-INV-232", "issue #14", "al@example.com", None, None)
            .expect("same defer again");
        assert_eq!(
            outcome,
            DeferOutcome::Deferred {
                from: InvariantStatus::Deferred
            }
        );
        assert_eq!(store.get("REQ-INV-232"), Some(&once));

        store
            .defer_invariant("REQ-INV-232", "issue #15", "bo@example.com", None, None)
            .expect("re-defer");
        let inv = store.get("REQ-INV-232").unwrap();
        assert_eq!(inv.defer_trigger.as_deref(), Some("issue #15"));
        assert_eq!(inv.defer_by.as_deref(), Some("bo@example.com"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn defer_creates_only_with_a_record_and_rejects_bad_input() {
        let root = tmp_root("defer-create");
        let mut store = Store::open(&root).expect("open empty");

        let err = store
            .defer_invariant("REQ-INV-234", "issue #14", "al@example.com", None, None)
            .expect_err("unknown id, nothing to create");
        assert!(matches!(err, StoreError::InvariantNotFound(id) if id == "REQ-INV-234"));
        assert!(store.all().is_empty());

        // The record's own status and defer fields are overridden.
        let outcome = store
            .defer_invariant(
                "REQ-INV-234",
                "issue #14",
                "al@example.com",
                None,
                Some(fixture_inv("REQ-INV-234", "planned")),
            )
            .expect("create");
        assert_eq!(outcome, DeferOutcome::Created);
        let inv = store.get("REQ-INV-234").unwrap();
        assert_eq!(inv.status, InvariantStatus::Deferred);
        assert_eq!(inv.defer_trigger.as_deref(), Some("issue #14"));
        assert_eq!(inv.defer_by.as_deref(), Some("al@example.com"));

        let before = store.all().to_vec();
        for (id, trigger, by, create) in [
            ("REQ-INV-234", "  ", "al@example.com", None),
            ("REQ-INV-234", "issue #14", "", None),
            (
                "REQ-INV-235",
                "issue #14",
                "al@example.com",
                Some(fixture_inv("REQ-INV-999", "other id")),
            ),
        ] {
            let err = store
                .defer_invariant(id, trigger, by, None, create)
                .expect_err("rejected");
            assert!(matches!(err, StoreError::DeferRejected { .. }), "{err:?}");
        }
        assert_eq!(store.all(), before.as_slice());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn defer_rejects_implemented_and_invalid() {
        let root = tmp_root("defer-rejected");
        let mut implemented = fixture_inv("REQ-INV-236", "done");
        implemented.status = InvariantStatus::Implemented;
        let mut invalid = fixture_inv("REQ-INV-237", "void");
        invalid.status = InvariantStatus::Invalid;
        write_store(&root, &[implemented, invalid]);
        let mut store = Store::open(&root).expect("reopen");
        let before = store.all().to_vec();

        for (id, label) in [("REQ-INV-236", "implemented"), ("REQ-INV-237", "invalid")] {
            let err = store
                .defer_invariant(id, "issue #14", "al@example.com", None, None)
                .expect_err("rejected status");
            match err {
                StoreError::RejectedStatus { id: got, status } => {
                    assert_eq!(got, id);
                    assert_eq!(status, label);
                }
                other => panic!("expected RejectedStatus, got {other:?}"),
            }
        }
        assert_eq!(store.all(), before.as_slice());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn defer_claim_sets_a_missing_link_and_refuses_another() {
        let root = tmp_root("defer-claim");
        let mut store = Store::open(&root).expect("open empty");
        store.invariants.push(fixture_inv("REQ-INV-238", "planned"));

        store
            .defer_invariant(
                "REQ-INV-238",
                "issue #14",
                "al@example.com",
                Some("claim_a"),
                None,
            )
            .expect("sets the link");
        assert_eq!(
            store.get("REQ-INV-238").unwrap().claim.as_deref(),
            Some("claim_a")
        );
        // The same claim again is accepted; no claim keeps the link.
        store
            .defer_invariant(
                "REQ-INV-238",
                "issue #14",
                "al@example.com",
                Some("claim_a"),
                None,
            )
            .expect("same link");
        store
            .defer_invariant("REQ-INV-238", "issue #14", "al@example.com", None, None)
            .expect("no claim");
        assert_eq!(
            store.get("REQ-INV-238").unwrap().claim.as_deref(),
            Some("claim_a")
        );

        let before = store.get("REQ-INV-238").unwrap().clone();
        let err = store
            .defer_invariant(
                "REQ-INV-238",
                "issue #99",
                "bo@example.com",
                Some("claim_b"),
                None,
            )
            .expect_err("another claim");
        assert!(matches!(err, StoreError::DeferRejected { .. }), "{err:?}");
        assert_eq!(store.get("REQ-INV-238"), Some(&before));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attach_unknown_invariant_errors() {
        let root = tmp_root("attach-unknown");
        let mut store = Store::open(&root).expect("open empty");
        let err = store
            .attach_lineage(attributed_lin("REQ-INV-NOPE", "src/x.rs", 1, 2, None))
            .expect_err("unknown id");
        match err {
            StoreError::InvariantNotFound(id) => assert_eq!(id, "REQ-INV-NOPE"),
            other => panic!("expected InvariantNotFound, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- detach_lineage (remove + demote-on-last) ---

    #[test]
    fn detach_removes_entry_and_demotes_on_last() {
        let root = tmp_root("detach-demote");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-220", "INV-CAND-5"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-220",
                "src/x.rs",
                10,
                20,
                Some("x::f"),
            ))
            .expect("attach");
        assert_eq!(
            store.get("REQ-INV-220").unwrap().status,
            InvariantStatus::Implemented
        );
        let outcome = store
            .detach_lineage("REQ-INV-220", "src/x.rs", 10, 20, Some("x::f"))
            .expect("detach");
        assert_eq!(
            outcome.demoted,
            Some((InvariantStatus::Implemented, InvariantStatus::Proposed))
        );
        assert_eq!(
            store.get("REQ-INV-220").unwrap().status,
            InvariantStatus::Proposed
        );
        assert!(store.lineage("REQ-INV-220").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detach_one_of_two_does_not_demote() {
        let root = tmp_root("detach-keep-one");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-221", "INV-CAND-6"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin("REQ-INV-221", "src/x.rs", 1, 5, None))
            .expect("first");
        store
            .attach_lineage(attributed_lin("REQ-INV-221", "src/x.rs", 9, 12, None))
            .expect("second");
        let outcome = store
            .detach_lineage("REQ-INV-221", "src/x.rs", 1, 5, None)
            .expect("detach one");
        assert_eq!(outcome.demoted, None); // one span remains
        assert_eq!(
            store.get("REQ-INV-221").unwrap().status,
            InvariantStatus::Implemented
        );
        assert_eq!(store.lineage("REQ-INV-221").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detach_unknown_entry_and_invariant_error() {
        let root = tmp_root("detach-errors");
        let mut store = Store::open(&root).expect("open empty");
        // Unknown invariant.
        let err = store
            .detach_lineage("REQ-INV-NOPE", "src/x.rs", 1, 2, None)
            .expect_err("unknown invariant");
        assert!(matches!(err, StoreError::InvariantNotFound(_)));
        // Known invariant, but no matching lineage entry.
        store
            .promote_invariant(promotable_inv("REQ-INV-222", "INV-CAND-7"))
            .expect("promote");
        let err = store
            .detach_lineage("REQ-INV-222", "src/x.rs", 1, 2, None)
            .expect_err("no matching entry");
        match err {
            StoreError::LineageNotFound(id) => assert_eq!(id, "REQ-INV-222"),
            other => panic!("expected LineageNotFound, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- remove_invariant / rename_invariant (DEFER-INV-L4-2 correction) ---

    #[test]
    fn remove_proposed_invariant_cascades_lineage_and_leaves_others() {
        let root = tmp_root("remove-proposed");
        let mut store = Store::open(&root).expect("open empty");
        // Target: a `deferred` invariant retaining two lineage spans (a
        // legitimate with-lineage, non-implemented state). Plus an unrelated
        // invariant with its own span that must survive untouched.
        let mut target = promotable_inv("REQ-INV-300", "INV-CAND-a");
        target.status = InvariantStatus::Deferred;
        store.invariants.push(target);
        store.lineage.push(attributed_lin(
            "REQ-INV-300",
            "src/a.rs",
            1,
            5,
            Some("a::f"),
        ));
        store
            .lineage
            .push(attributed_lin("REQ-INV-300", "src/b.rs", 10, 20, None));
        store
            .promote_invariant(promotable_inv("REQ-INV-301", "INV-CAND-b"))
            .expect("promote other");
        store
            .attach_lineage(attributed_lin("REQ-INV-301", "src/c.rs", 1, 2, None))
            .expect("attach other");

        let outcome = store.remove_invariant("REQ-INV-300").expect("remove");
        assert_eq!(outcome.lineage_entries_removed, 2);
        assert!(store.get("REQ-INV-300").is_none());
        assert!(store.lineage("REQ-INV-300").is_empty());
        // Unrelated invariant + its lineage untouched.
        assert!(store.get("REQ-INV-301").is_some());
        assert_eq!(store.lineage("REQ-INV-301").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_proposed_with_no_lineage_reports_zero() {
        let root = tmp_root("remove-zero");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-310", "INV-CAND-z"))
            .expect("promote");
        let outcome = store.remove_invariant("REQ-INV-310").expect("remove");
        assert_eq!(outcome.lineage_entries_removed, 0);
        assert!(store.get("REQ-INV-310").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_implemented_is_rejected_and_store_unchanged() {
        let root = tmp_root("remove-implemented");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-320", "INV-CAND-i"))
            .expect("promote");
        // Attach flips it to implemented.
        store
            .attach_lineage(attributed_lin("REQ-INV-320", "src/i.rs", 1, 9, None))
            .expect("attach");
        assert_eq!(
            store.get("REQ-INV-320").unwrap().status,
            InvariantStatus::Implemented
        );
        let err = store
            .remove_invariant("REQ-INV-320")
            .expect_err("implemented cannot be removed");
        match err {
            StoreError::RejectedStatus { id, status } => {
                assert_eq!(id, "REQ-INV-320");
                assert_eq!(status, "implemented");
            }
            other => panic!("expected RejectedStatus, got {other:?}"),
        }
        // Store unchanged: invariant + its lineage still present.
        assert!(store.get("REQ-INV-320").is_some());
        assert_eq!(store.lineage("REQ-INV-320").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_unknown_id_errors() {
        let root = tmp_root("remove-unknown");
        let mut store = Store::open(&root).expect("open empty");
        let err = store
            .remove_invariant("REQ-INV-NOPE")
            .expect_err("unknown id");
        match err {
            StoreError::InvariantNotFound(id) => assert_eq!(id, "REQ-INV-NOPE"),
            other => panic!("expected InvariantNotFound, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_updates_invariant_id_and_all_lineage() {
        let root = tmp_root("rename-ok");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-330", "INV-CAND-r"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-330",
                "src/r.rs",
                1,
                5,
                Some("r::f"),
            ))
            .expect("attach a");
        store
            .attach_lineage(attributed_lin("REQ-INV-330", "src/s.rs", 6, 8, None))
            .expect("attach b");
        store
            .rename_invariant("REQ-INV-330", "REQ-INV-331")
            .expect("rename");
        // Old id gone, new id present.
        assert!(store.get("REQ-INV-330").is_none());
        assert!(store.get("REQ-INV-331").is_some());
        // Lineage re-targeted: nothing left under old id, both under new id.
        assert!(store.lineage("REQ-INV-330").is_empty());
        assert_eq!(store.lineage("REQ-INV-331").len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_to_existing_id_conflicts_and_store_unchanged() {
        let root = tmp_root("rename-conflict");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-340", "INV-CAND-x"))
            .expect("promote x");
        store
            .promote_invariant(promotable_inv("REQ-INV-341", "INV-CAND-y"))
            .expect("promote y");
        let err = store
            .rename_invariant("REQ-INV-340", "REQ-INV-341")
            .expect_err("conflict");
        match err {
            StoreError::IdConflict {
                id,
                existing_source,
                incoming_source,
            } => {
                assert_eq!(id, "REQ-INV-341");
                assert_eq!(existing_source.as_deref(), Some("INV-CAND-y"));
                assert_eq!(incoming_source.as_deref(), Some("INV-CAND-x"));
            }
            other => panic!("expected IdConflict, got {other:?}"),
        }
        // Both invariants unchanged.
        assert!(store.get("REQ-INV-340").is_some());
        assert!(store.get("REQ-INV-341").is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_unknown_old_id_errors() {
        let root = tmp_root("rename-unknown");
        let mut store = Store::open(&root).expect("open empty");
        let err = store
            .rename_invariant("REQ-INV-NOPE", "REQ-INV-NEW")
            .expect_err("unknown old");
        match err {
            StoreError::InvariantNotFound(id) => assert_eq!(id, "REQ-INV-NOPE"),
            other => panic!("expected InvariantNotFound, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_empty_new_id_rejected() {
        let root = tmp_root("rename-empty");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-350", "INV-CAND-e"))
            .expect("promote");
        let err = store
            .rename_invariant("REQ-INV-350", "")
            .expect_err("empty new id");
        match err {
            StoreError::InvalidId { id, reason } => {
                assert_eq!(id, "");
                assert_eq!(reason, "must not be empty");
            }
            other => panic!("expected InvalidId, got {other:?}"),
        }
        // Store unchanged.
        assert!(store.get("REQ-INV-350").is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_to_same_id_is_noop() {
        let root = tmp_root("rename-self");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-360", "INV-CAND-s"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin("REQ-INV-360", "src/s.rs", 1, 2, None))
            .expect("attach");
        store
            .rename_invariant("REQ-INV-360", "REQ-INV-360")
            .expect("self-rename is Ok");
        assert!(store.get("REQ-INV-360").is_some());
        assert_eq!(store.lineage("REQ-INV-360").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_id_error_displays() {
        // Exhaustiveness guard: format the new variant so a missing Display arm
        // is caught here as well as by clippy.
        let err = StoreError::InvalidId {
            id: String::new(),
            reason: "must not be empty",
        };
        assert_eq!(
            format!("{err}"),
            "invalid invariant id ``: must not be empty"
        );
    }

    #[test]
    fn remove_then_save_open_round_trips_deterministically() {
        let root = tmp_root("remove-save-roundtrip");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-370", "INV-CAND-k"))
            .expect("promote keep");
        let mut doomed = promotable_inv("REQ-INV-371", "INV-CAND-d");
        doomed.status = InvariantStatus::Deferred;
        store.invariants.push(doomed);
        store
            .lineage
            .push(attributed_lin("REQ-INV-371", "src/d.rs", 1, 3, None));
        store
            .attach_lineage(attributed_lin("REQ-INV-370", "src/k.rs", 1, 5, None))
            .expect("attach keep");

        store.remove_invariant("REQ-INV-371").expect("remove");
        store.save(&root).expect("save");
        let reopened = Store::open(&root).expect("reopen");
        assert_eq!(reopened.all().len(), 1);
        assert!(reopened.get("REQ-INV-370").is_some());
        assert!(reopened.get("REQ-INV-371").is_none());
        assert_eq!(reopened.lineage("REQ-INV-370").len(), 1);
        assert!(reopened.lineage("REQ-INV-371").is_empty());

        // Determinism: a second save of the reopened store is byte-identical.
        // DEC-RAKI-004 D2: the combined store.txt is the single on-disk file.
        let first = std::fs::read_to_string(root.join("store.txt")).unwrap();
        reopened.save(&root).expect("re-save");
        let second = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert_eq!(first, second);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_then_save_open_round_trips_deterministically() {
        let root = tmp_root("rename-save-roundtrip");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-380", "INV-CAND-m"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-380",
                "src/m.rs",
                1,
                5,
                Some("m::f"),
            ))
            .expect("attach");
        store
            .rename_invariant("REQ-INV-380", "REQ-INV-381")
            .expect("rename");
        store.save(&root).expect("save");
        let reopened = Store::open(&root).expect("reopen");
        assert!(reopened.get("REQ-INV-380").is_none());
        assert!(reopened.get("REQ-INV-381").is_some());
        assert_eq!(reopened.lineage("REQ-INV-381").len(), 1);
        assert_eq!(reopened.lineage("REQ-INV-380").len(), 0);
        // Lineage entry's invariant_id was re-targeted on disk.
        assert_eq!(
            reopened.lineage("REQ-INV-381")[0].invariant_id,
            "REQ-INV-381"
        );

        // DEC-RAKI-004 D2: combined store.txt is the single on-disk file.
        let first = std::fs::read_to_string(root.join("store.txt")).unwrap();
        reopened.save(&root).expect("re-save");
        let second = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert_eq!(first, second);
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- save (deterministic + atomic) + round-trip ---

    #[test]
    fn save_then_open_round_trips() {
        let root = tmp_root("save-roundtrip");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-231", "INV-CAND-b"))
            .expect("promote b");
        store
            .promote_invariant(promotable_inv("REQ-INV-230", "INV-CAND-a"))
            .expect("promote a");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-230",
                "src/a.rs",
                1,
                5,
                Some("a::f"),
            ))
            .expect("attach");
        store.save(&root).expect("save");

        let reopened = Store::open(&root).expect("reopen");
        assert_eq!(reopened.all().len(), 2);
        // Provenance survived the save→open round-trip.
        assert_eq!(
            reopened
                .get("REQ-INV-230")
                .unwrap()
                .source_candidate_id
                .as_deref(),
            Some("INV-CAND-a")
        );
        assert_eq!(
            reopened.get("REQ-INV-230").unwrap().status,
            InvariantStatus::Implemented
        );
        // Attribution survived.
        let lin = reopened.lineage("REQ-INV-230");
        assert_eq!(lin.len(), 1);
        assert_eq!(lin[0].attributed_by, "alice@example.com");
        assert_eq!(lin[0].date, "2026-05-29");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_is_deterministic_regardless_of_insert_order() {
        // Two stores built from the same set in different orders must serialize
        // to byte-identical files (DEC-RAKI-003 D6).
        let root_a = tmp_root("save-det-a");
        let root_b = tmp_root("save-det-b");

        let mut store_a = Store::open(&root_a).expect("open a");
        store_a
            .promote_invariant(promotable_inv("REQ-INV-302", "INV-CAND-z"))
            .unwrap();
        store_a
            .promote_invariant(promotable_inv("REQ-INV-301", "INV-CAND-y"))
            .unwrap();
        store_a
            .attach_lineage(attributed_lin("REQ-INV-301", "src/b.rs", 5, 9, None))
            .unwrap();
        store_a
            .attach_lineage(attributed_lin(
                "REQ-INV-301",
                "src/a.rs",
                1,
                3,
                Some("a::f"),
            ))
            .unwrap();
        store_a.save(&root_a).expect("save a");

        let mut store_b = Store::open(&root_b).expect("open b");
        // Reverse insertion order.
        store_b
            .promote_invariant(promotable_inv("REQ-INV-301", "INV-CAND-y"))
            .unwrap();
        store_b
            .promote_invariant(promotable_inv("REQ-INV-302", "INV-CAND-z"))
            .unwrap();
        store_b
            .attach_lineage(attributed_lin(
                "REQ-INV-301",
                "src/a.rs",
                1,
                3,
                Some("a::f"),
            ))
            .unwrap();
        store_b
            .attach_lineage(attributed_lin("REQ-INV-301", "src/b.rs", 5, 9, None))
            .unwrap();
        store_b.save(&root_b).expect("save b");

        // DEC-RAKI-004 D2: the single combined store.txt must be byte-identical
        // regardless of insert order (determinism across both record kinds).
        let store_a = std::fs::read_to_string(root_a.join("store.txt")).unwrap();
        let store_b = std::fs::read_to_string(root_b.join("store.txt")).unwrap();
        assert_eq!(store_a, store_b, "store.txt must be byte-identical");
        // Blocks are separated by exactly one blank line.
        assert!(
            store_a.contains("\n\n"),
            "expected blank-line block separator"
        );
        // Both record kinds are present, each tagged with its discriminator.
        assert!(store_a.contains("type: invariant"), "{store_a}");
        assert!(store_a.contains("type: lineage"), "{store_a}");

        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }

    #[test]
    fn save_lineage_sort_key_leads_with_invariant_id() {
        // DEC-RAKI-003 D6: lineage sort key is (invariant_id, file, line_start,
        // line_end, symbol) with invariant_id LEADING. Two invariants each
        // carrying a lineage entry at the *same span* must order
        // deterministically (by invariant_id), not by insertion order — so the
        // file is byte-identical regardless of attach order.
        let root_a = tmp_root("save-leadkey-a");
        let root_b = tmp_root("save-leadkey-b");

        let mut store_a = Store::open(&root_a).expect("open a");
        store_a
            .promote_invariant(promotable_inv("REQ-INV-401", "INV-CAND-p"))
            .unwrap();
        store_a
            .promote_invariant(promotable_inv("REQ-INV-402", "INV-CAND-q"))
            .unwrap();
        // Both attach to the SAME span — identity key alone would tie.
        store_a
            .attach_lineage(attributed_lin("REQ-INV-402", "src/shared.rs", 1, 5, None))
            .unwrap();
        store_a
            .attach_lineage(attributed_lin("REQ-INV-401", "src/shared.rs", 1, 5, None))
            .unwrap();
        store_a.save(&root_a).expect("save a");

        let mut store_b = Store::open(&root_b).expect("open b");
        store_b
            .promote_invariant(promotable_inv("REQ-INV-402", "INV-CAND-q"))
            .unwrap();
        store_b
            .promote_invariant(promotable_inv("REQ-INV-401", "INV-CAND-p"))
            .unwrap();
        // Reverse attach order.
        store_b
            .attach_lineage(attributed_lin("REQ-INV-401", "src/shared.rs", 1, 5, None))
            .unwrap();
        store_b
            .attach_lineage(attributed_lin("REQ-INV-402", "src/shared.rs", 1, 5, None))
            .unwrap();
        store_b.save(&root_b).expect("save b");

        // DEC-RAKI-004 D2: lineage spans live in the combined store.txt now.
        let store_a = std::fs::read_to_string(root_a.join("store.txt")).unwrap();
        let store_b = std::fs::read_to_string(root_b.join("store.txt")).unwrap();
        assert_eq!(
            store_a, store_b,
            "store.txt must be byte-identical across attach order"
        );
        // REQ-INV-401 lineage block precedes REQ-INV-402 (sort by invariant_id).
        let pos_401 = store_a
            .find("invariant-id: REQ-INV-401")
            .expect("401 present");
        let pos_402 = store_a
            .find("invariant-id: REQ-INV-402")
            .expect("402 present");
        assert!(
            pos_401 < pos_402,
            "invariant_id must lead the sort:\n{store_a}"
        );

        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }

    #[test]
    fn save_is_atomic_leaves_no_temp_file() {
        let root = tmp_root("save-atomic");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-240", "INV-CAND-c"))
            .expect("promote");
        store.save(&root).expect("save");
        // No `.tmp` litter remains in the store dir.
        let leftover: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(leftover.is_empty(), "temp files left behind: {leftover:?}");
        // DEC-RAKI-004 D2: the single combined store.txt is the final file.
        assert!(root.join("store.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_with_lineage_leaves_no_temp_and_both_files_parse() {
        // REQ-INV-004 atomicity WARNING: exercise BOTH writes (invariant AND
        // lineage) under the two-phase prepare-both/rename-both path. After
        // save: no `.tmp.*` litter anywhere in the dir, and both files reopen
        // and parse cleanly (status/lineage are not diverged).
        let root = tmp_root("save-atomic-both");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-260", "INV-CAND-e"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-260",
                "src/checkout.rs",
                40,
                52,
                Some("checkout::validate"),
            ))
            .expect("attach");
        store.save(&root).expect("save");

        let leftover: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(leftover.is_empty(), "temp files left behind: {leftover:?}");

        let reopened = Store::open(&root).expect("reopen");
        assert_eq!(reopened.all().len(), 1, "invariant missing after save");
        assert_eq!(
            reopened.lineage_all().len(),
            1,
            "lineage missing after save — status/lineage diverged"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_creates_missing_directory() {
        let top = tmp_root("save-mkdir");
        // Point at a not-yet-existing nested dir under the fresh top.
        let nested = top.join("nested").join("store");
        let mut store = Store::open(&nested).expect("open absent");
        store
            .promote_invariant(promotable_inv("REQ-INV-250", "INV-CAND-d"))
            .expect("promote");
        store.save(&nested).expect("save creates dir");
        // DEC-RAKI-004 D2: the combined store.txt lands in the created dir.
        assert!(nested.join("store.txt").exists());
        // Cleanup the whole nested tree from the top.
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn save_empty_store_writes_empty_combined_file_that_reopens_empty() {
        // An empty store writes a store.txt that holds the format marker
        // line only (ADR-0031 section 8), which `open` reads back as an
        // empty store.
        let root = tmp_root("save-empty");
        let store = Store::open(&root).expect("open empty");
        store.save(&root).expect("save empty");
        assert!(root.join("store.txt").exists());
        let body = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert_eq!(body, "format: raki.store.v1\n");
        let reopened = Store::open(&root).expect("reopen empty");
        assert!(reopened.all().is_empty());
        assert!(reopened.lineage_all().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-004 D2 — combined store.txt (dual-read migration, single-rename
    // atomicity, legacy cleanup, deterministic combined ordering).
    // -----------------------------------------------------------------------

    #[test]
    fn save_writes_combined_store_txt_round_trips() {
        // A promote + attach + save produces ONE combined store.txt carrying
        // both record kinds (each tagged `type:`), and reopening recovers the
        // full store.
        let root = tmp_root("combined-roundtrip");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-500", "INV-CAND-aa"))
            .expect("promote");
        store
            .attach_lineage(attributed_lin(
                "REQ-INV-500",
                "src/c.rs",
                3,
                7,
                Some("c::f"),
            ))
            .expect("attach");
        store.save(&root).expect("save");

        // Exactly one combined file; no legacy files were created.
        assert!(root.join("store.txt").exists(), "store.txt must exist");
        assert!(
            !root.join("invariants.txt").exists(),
            "no legacy invariants.txt should be written"
        );
        assert!(
            !root.join("lineage.txt").exists(),
            "no legacy lineage.txt should be written"
        );

        let body = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert!(body.contains("type: invariant"), "{body}");
        assert!(body.contains("type: lineage"), "{body}");
        // Deterministic order: all invariant blocks precede all lineage blocks.
        let inv_pos = body.find("type: invariant").unwrap();
        let lin_pos = body.find("type: lineage").unwrap();
        assert!(
            inv_pos < lin_pos,
            "invariant blocks must precede lineage:\n{body}"
        );

        let reopened = Store::open(&root).expect("reopen");
        assert_eq!(reopened.all().len(), 1);
        assert_eq!(
            reopened.get("REQ-INV-500").unwrap().status,
            InvariantStatus::Implemented
        );
        assert_eq!(reopened.lineage("REQ-INV-500").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_dual_reads_legacy_two_file_store() {
        // Migration bridge (DEC-RAKI-004 D2): a store written by the OLD code
        // (separate invariants.txt + lineage.txt, no store.txt) must still open.
        let root = tmp_root("dual-read-legacy");
        write_store(
            &root,
            &[
                fixture_inv("REQ-INV-600", "legacy-one"),
                fixture_inv("REQ-INV-601", "legacy-two"),
            ],
        );
        write_lineage(
            &root,
            &[fixture_lin("REQ-INV-600", "crates/foo/src/lib.rs", 1, 9)],
        );
        // Sanity: only legacy files exist, no store.txt.
        assert!(!root.join("store.txt").exists());

        let store = Store::open(&root).expect("open legacy two-file store");
        assert_eq!(store.all().len(), 2);
        assert!(store.get("REQ-INV-600").is_some());
        assert!(store.get("REQ-INV-601").is_some());
        assert_eq!(store.lineage("REQ-INV-600").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_prefers_store_txt_and_ignores_legacy_files() {
        // Read precedence (DEC-RAKI-004 D2): when store.txt exists it is
        // authoritative; legacy files are ignored ENTIRELY on read, even if they
        // disagree. Seed a store.txt with REQ-INV-700 and a conflicting legacy
        // invariants.txt with REQ-INV-999; open must see only REQ-INV-700.
        let root = tmp_root("precedence");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-700", "INV-CAND-pp"))
            .expect("promote");
        store.save(&root).expect("save store.txt");
        // Now scribble a stale legacy file that disagrees.
        write_store(&root, &[fixture_inv("REQ-INV-999", "stale-legacy")]);
        assert!(root.join("invariants.txt").exists());

        let reopened = Store::open(&root).expect("reopen");
        assert_eq!(reopened.all().len(), 1, "store.txt must win the read");
        assert!(reopened.get("REQ-INV-700").is_some());
        assert!(
            reopened.get("REQ-INV-999").is_none(),
            "legacy file must be ignored when store.txt exists"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_removes_legacy_files_after_combined_rename() {
        // DEC-RAKI-004 D2 cleanup: a save over a legacy two-file store writes
        // store.txt AND best-effort removes the now-stale legacy files.
        let root = tmp_root("legacy-cleanup");
        write_store(&root, &[fixture_inv("REQ-INV-800", "to-migrate")]);
        write_lineage(
            &root,
            &[fixture_lin("REQ-INV-800", "crates/foo/src/lib.rs", 1, 3)],
        );
        assert!(root.join("invariants.txt").exists());
        assert!(root.join("lineage.txt").exists());

        // Open (dual-read), then save (writes store.txt, removes legacy).
        let store = Store::open(&root).expect("open legacy");
        store.save(&root).expect("save migrates");

        assert!(root.join("store.txt").exists(), "store.txt must be written");
        assert!(
            !root.join("invariants.txt").exists(),
            "stale invariants.txt must be removed after store.txt commits"
        );
        assert!(
            !root.join("lineage.txt").exists(),
            "stale lineage.txt must be removed after store.txt commits"
        );

        // The migrated store reopens with all records intact.
        let reopened = Store::open(&root).expect("reopen migrated");
        assert_eq!(reopened.all().len(), 1);
        assert_eq!(reopened.lineage("REQ-INV-800").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn combined_store_rejects_block_missing_type_discriminator() {
        // A hand-corrupted store.txt block with no leading `type:` line is a
        // hard parse error — never silently guessed at (DEC-RAKI-004 D2).
        let root = tmp_root("combined-no-type");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("store.txt"),
            "id: REQ-INV-001\ntitle: x\nseam: wire\n",
        )
        .unwrap();
        let err = Store::open(&root).expect_err("missing type must error");
        match err {
            StoreError::Parse(e) => assert!(
                e.message.contains("type:"),
                "expected a type-discriminator error, got: {}",
                e.message
            ),
            other => panic!("expected Parse error, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn combined_store_rejects_unknown_type_discriminator() {
        // An unknown `type:` value is a hard parse error (DEC-RAKI-004 D2).
        let root = tmp_root("combined-bad-type");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("store.txt"), "type: weird\nid: REQ-INV-1\n").unwrap();
        let err = Store::open(&root).expect_err("unknown type must error");
        match err {
            StoreError::Parse(e) => assert!(
                e.message.contains("weird"),
                "expected the unknown type to be named, got: {}",
                e.message
            ),
            other => panic!("expected Parse error, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn combined_block_type_is_order_tolerant_on_read() {
        // The READER tolerates a `type:` line that is not first (permissive read
        // / strict write — `render_combined` always emits it first). Lock this
        // in so a hand-edited store.txt with reordered keys still dispatches.
        let root = tmp_root("combined-type-not-first");
        std::fs::create_dir_all(&root).unwrap();
        // `type:` appears AFTER invariant-id here.
        let block = "\
invariant-id: REQ-INV-900
type: lineage
file: src/x.rs
line-start: 1
line-end: 2
attributed-by: al@example.com
date: 2026-05-29
";
        std::fs::write(root.join("store.txt"), block).unwrap();
        let store = Store::open(&root).expect("order-tolerant read");
        assert_eq!(store.lineage_all().len(), 1);
        assert_eq!(store.lineage("REQ-INV-900").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ADR-0006: a hand-added invariant (`detection: manual`, no promotion
    /// provenance) round-trips through `to_block`/`parse` byte-identically.
    #[test]
    fn manual_detection_invariant_round_trips_without_provenance() {
        let block = "id: REQ-INV-900\ntitle: Totals never go negative\nseam: model\n\
                     kind: validation\ndetection: manual\nconfidence: 3\n\
                     upstream-ref: claim:claim_total\nenforcement-mechanism: runtime-check\n\
                     status: proposed\nadversarial-coverage: optional\nclaim: claim_total\n";
        let inv = Invariant::parse(block).expect("manual block parses");
        assert_eq!(inv.detection, InvariantDetection::Manual);
        assert_eq!(inv.source_candidate_id, None);
        assert_eq!(inv.source_graph_hash, None);
        assert_eq!(inv.to_block(), block);
    }

    /// ADR-0006: clearing the recorded upstream root drops the `store_meta`
    /// block on the next save.
    #[test]
    fn clear_port_upstream_root_drops_the_store_meta_block() {
        let root = tmp_root("meta-clear");
        let mut store = Store::open(&root).expect("open empty");
        store.set_port_upstream_root("../upstream".to_string());
        assert!(store
            .render_combined()
            .contains("port-upstream-root: ../upstream"));
        store.clear_port_upstream_root();
        assert_eq!(store.port_upstream_root(), None);
        assert!(!store.render_combined().contains("store_meta"));
    }

    // -----------------------------------------------------------------------
    // DEFER-RT-HUERAKI-1-RESID — store_meta / port_upstream_root tests
    // -----------------------------------------------------------------------

    /// Round-trip: set a root, save, reopen → the same root comes back.
    #[test]
    fn store_meta_port_upstream_root_round_trips_via_save() {
        let root = tmp_root("meta-round-trip");
        std::fs::create_dir_all(&root).unwrap();

        let upstream = "/workspace/upstream-repo";
        let mut store = Store::open(&root).expect("open empty");
        assert!(
            store.port_upstream_root().is_none(),
            "fresh store has no root"
        );
        store.set_port_upstream_root(upstream.to_string());
        assert_eq!(store.port_upstream_root(), Some(upstream));
        store.save(&root).expect("save");

        // Reopen from disk: the root survives the round-trip.
        let reopened = Store::open(&root).expect("reopen");
        assert_eq!(
            reopened.port_upstream_root(),
            Some(upstream),
            "port_upstream_root must survive save/open round-trip"
        );

        // The raw store.txt must contain a store_meta block.
        let raw = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert!(
            raw.contains("type: store_meta"),
            "store_meta block must be present"
        );
        assert!(
            raw.contains(&format!("port-upstream-root: {upstream}")),
            "port-upstream-root field must be present"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Back-compat: a legacy store blob with no `store_meta` block parses to
    /// `None` — no error, no panic. This preserves the existing behavior for
    /// all stores written before this schema addition.
    #[test]
    fn store_meta_port_upstream_root_absent_in_legacy_store_parses_as_none() {
        let root = tmp_root("meta-legacy");
        // Write a legacy store.txt with only an invariant block — no store_meta.
        let inv = fixture_inv("REQ-INV-LEGACY", "legacy-record");
        std::fs::create_dir_all(&root).unwrap();
        // Use the invariant block format directly (no store_meta).
        let content = format!("type: invariant\n{}", inv.to_block());
        std::fs::write(root.join("store.txt"), content).unwrap();

        let store = Store::open(&root).expect("legacy store must open fine");
        assert_eq!(store.all().len(), 1, "invariant must still be readable");
        assert!(
            store.port_upstream_root().is_none(),
            "absent store_meta block must yield None, not an error"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Back-compat: a `type: store_meta` block with no `port-upstream-root:`
    /// field (e.g. a future meta block with unknown-to-this-reader keys) parses
    /// gracefully to `None` rather than erroring.
    #[test]
    fn store_meta_block_without_field_parses_as_none() {
        let root = tmp_root("meta-no-field");
        std::fs::create_dir_all(&root).unwrap();
        // A store_meta block carrying only unknown keys.
        std::fs::write(
            root.join("store.txt"),
            "type: store_meta\nfuture-key: some-value\n",
        )
        .unwrap();

        let store = Store::open(&root).expect("store_meta with unknown key must parse fine");
        assert!(
            store.port_upstream_root().is_none(),
            "store_meta block without port-upstream-root: must yield None"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// `render_combined` with `port_upstream_root = None` produces byte-
    /// identical output to the pre-metadata format — no extra blocks, no
    /// regressions on existing stores.
    #[test]
    fn store_meta_absent_root_produces_no_meta_block_in_combined() {
        let root = tmp_root("meta-none-no-block");
        let inv = fixture_inv("REQ-INV-990", "no-meta");
        std::fs::create_dir_all(&root).unwrap();

        let mut store = Store::open(&root).expect("open empty");
        store.promote_invariant(inv).expect("promote");
        store.save(&root).expect("save");

        let raw = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert!(
            !raw.contains("store_meta"),
            "no store_meta block when port_upstream_root is None"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The `store_meta` block sorts BEFORE invariant and lineage blocks in the
    /// combined file — metadata leads so readers can fast-path the root without
    /// scanning the whole file.
    #[test]
    fn store_meta_block_appears_before_invariant_and_lineage_in_combined() {
        let root = tmp_root("meta-ordering");
        std::fs::create_dir_all(&root).unwrap();

        let upstream = "/ws/up";
        let mut store = Store::open(&root).expect("open empty");
        store.set_port_upstream_root(upstream.to_string());
        store
            .promote_invariant(fixture_inv("REQ-INV-ORD", "ordering"))
            .expect("promote");
        store.save(&root).expect("save");

        let raw = std::fs::read_to_string(root.join("store.txt")).unwrap();
        let meta_pos = raw
            .find("type: store_meta")
            .expect("store_meta must be present");
        let inv_pos = raw
            .find("type: invariant")
            .expect("invariant block must be present");
        assert!(
            meta_pos < inv_pos,
            "store_meta block must appear before invariant blocks in store.txt"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Control-character injection via `port_upstream_root` is neutralized by
    /// `sanitize_block_field` — a newline in the value cannot forge a second
    /// parseable line in the store_meta block.
    ///
    /// The security property: the hostile `\n` is stripped, collapsing the
    /// injection attempt onto a single line. The parser therefore reads only
    /// ONE `port-upstream-root` key (the first), so the forged path `/injected`
    /// is never returned as the canonical root.
    #[test]
    fn store_meta_control_char_in_root_is_sanitized() {
        let root = tmp_root("meta-ctrl");
        std::fs::create_dir_all(&root).unwrap();

        // A root value with an embedded newline attempting to inject a second key.
        let hostile = "/upstream\nport-upstream-root: /injected";
        let mut store = Store::open(&root).expect("open empty");
        store.set_port_upstream_root(hostile.to_string());
        store.save(&root).expect("save");

        let raw = std::fs::read_to_string(root.join("store.txt")).unwrap();
        // The `\n` is stripped, so the store_meta block is exactly ONE line for
        // the key — there is no second `port-upstream-root:` line in the block.
        let meta_block_lines: Vec<_> = raw
            .lines()
            .filter(|l| l.starts_with("port-upstream-root:"))
            .collect();
        assert_eq!(
            meta_block_lines.len(),
            1,
            "sanitize_block_field must collapse the injection to one port-upstream-root line"
        );

        // Round-trip: the sanitized value parses back without error.
        let reopened = Store::open(&root).expect("reopen after sanitized write");
        // The root is present but the newline was stripped.
        let got = reopened
            .port_upstream_root()
            .expect("root must be Some after sanitize");
        assert!(!got.contains('\n'), "no newline in round-tripped root");
        // The forged /injected path must NOT be the returned root.
        assert_ne!(got, "/injected", "injection must not win the root value");

        let _ = std::fs::remove_dir_all(&root);
    }

    // ----- issue #53 — claim link on store records -----

    /// An invariant block exactly as the code before the claim link wrote it.
    const CLAIM_LINK_OLD_INVARIANT: &str = "id: REQ-INV-900\n\
        title: old format invariant\n\
        seam: resource\n\
        kind: feature-presence\n\
        detection: signature\n\
        confidence: 2\n\
        upstream-ref: src/lib.rs:2\n\
        enforcement-mechanism: runtime-check\n\
        status: implemented\n\
        adversarial-coverage: not-applicable\n\
        source-candidate-id: INV-CAND-00000000deadbeef\n\
        source-graph-hash: 7b02e6393ddd36fa\n";

    /// A lineage block exactly as the code before the claim link wrote it.
    const CLAIM_LINK_OLD_LINEAGE: &str = "invariant-id: REQ-INV-900\n\
        file: src/lib.rs\n\
        line-start: 1\n\
        line-end: 2\n\
        symbol: validate_token\n\
        attributed-by: alice@example.com\n\
        date: 2026-01-01\n\
        evidence-digest: 0123456789abcdef\n";

    fn claim_link_assert_no_claims(store: &Store) {
        assert_eq!(store.all().len(), 1);
        assert_eq!(store.lineage_all().len(), 1);
        assert!(store.all().iter().all(|inv| inv.claim.is_none()));
        assert!(store.lineage_all().iter().all(|e| e.claim.is_none()));
    }

    #[test]
    fn claim_link_old_format_store_txt_loads_and_resaves_byte_identical() {
        let root = tmp_root("claim-link-old-combined");
        std::fs::create_dir_all(&root).unwrap();
        let old = format!(
            "type: store_meta\nport-upstream-root: /srv/upstream\n\n\
             type: invariant\n{CLAIM_LINK_OLD_INVARIANT}\n\
             type: lineage\n{CLAIM_LINK_OLD_LINEAGE}"
        );
        assert!(!old.contains("claim:"));
        std::fs::write(root.join("store.txt"), &old).unwrap();

        let store = Store::open(&root).expect("open old-format store.txt");
        claim_link_assert_no_claims(&store);
        store.save(&root).expect("save");
        let saved = std::fs::read_to_string(root.join("store.txt")).unwrap();
        // The save adds the format marker (ADR-0031 section 8); every
        // record keeps its bytes.
        assert_eq!(
            saved,
            format!("format: raki.store.v1\n\n{old}"),
            "an old-format store.txt must re-save with unchanged records"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn claim_link_old_format_legacy_pair_loads_and_resaves_without_claim() {
        let root = tmp_root("claim-link-old-legacy");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("invariants.txt"), CLAIM_LINK_OLD_INVARIANT).unwrap();
        std::fs::write(root.join("lineage.txt"), CLAIM_LINK_OLD_LINEAGE).unwrap();

        let store = Store::open(&root).expect("open legacy two-file store");
        claim_link_assert_no_claims(&store);
        // Every record serializes back to the exact bytes it was read from.
        assert_eq!(store.all()[0].to_block(), CLAIM_LINK_OLD_INVARIANT);
        assert_eq!(store.lineage_all()[0].to_block(), CLAIM_LINK_OLD_LINEAGE);

        // `save` upgrades the pair to store.txt (DEC-RAKI-004 D2): the record
        // bytes are unchanged, only the `type:` discriminators are added.
        store.save(&root).expect("save");
        let saved = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert_eq!(
            saved,
            format!(
                "format: raki.store.v1\n\n\
                 type: invariant\n{CLAIM_LINK_OLD_INVARIANT}\n\
                 type: lineage\n{CLAIM_LINK_OLD_LINEAGE}"
            )
        );
        assert!(!saved.contains("claim:"));
        claim_link_assert_no_claims(&Store::open(&root).expect("reopen"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn claim_link_round_trips_on_both_records_through_the_store() {
        let mut inv = promotable_inv("REQ-INV-901", "INV-CAND-00000000000000a1");
        assert!(
            !inv.to_block().contains("claim:"),
            "unset claim is not emitted"
        );
        inv.claim = Some("claim_checkout_total".to_string());
        let block = inv.to_block();
        assert!(block.ends_with("claim: claim_checkout_total\n"), "{block}");
        assert_eq!(Invariant::parse(&block).unwrap(), inv);

        let mut entry = fixture_lin("REQ-INV-901", "src/lib.rs", 1, 2);
        assert!(!entry.to_block().contains("claim:"));
        entry.claim = Some("claim_checkout_total".to_string());
        let block = entry.to_block();
        assert!(block.ends_with("claim: claim_checkout_total\n"), "{block}");
        assert_eq!(LineageEntry::parse(&block).unwrap(), entry);

        let root = tmp_root("claim-link-round-trip");
        let mut store = Store::open(&root).expect("open empty");
        store.promote_invariant(inv).expect("promote");
        store.attach_lineage(entry).expect("attach");
        store.save(&root).expect("save");
        let reopened = Store::open(&root).expect("reopen");
        assert_eq!(
            reopened.get("REQ-INV-901").unwrap().claim.as_deref(),
            Some("claim_checkout_total")
        );
        assert_eq!(
            reopened.lineage("REQ-INV-901")[0].claim.as_deref(),
            Some("claim_checkout_total")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn claim_link_value_is_sanitized_against_line_injection() {
        let mut inv = promotable_inv("REQ-INV-902", "INV-CAND-00000000000000a2");
        inv.claim = Some("claim_x\nstatus: implemented".to_string());
        let parsed = Invariant::parse(&inv.to_block()).unwrap();
        assert_eq!(parsed.status, InvariantStatus::Proposed);
        assert_eq!(parsed.claim.as_deref(), Some("claim_xstatus: implemented"));

        let mut entry = fixture_lin("REQ-INV-902", "src/lib.rs", 1, 2);
        entry.claim = Some("claim_x\ninvariant-id: REQ-INV-ADMIN".to_string());
        let parsed = LineageEntry::parse(&entry.to_block()).unwrap();
        assert_eq!(parsed.invariant_id, "REQ-INV-902");
    }

    // ADR-0012 — store lock and versions (issue #121).

    /// A pid no process has: far above any `pid_max`.
    const DEAD_PID: u32 = 2_000_000_000;

    #[test]
    fn content_version_is_fnv1a64_hex_and_empty_is_the_offset_basis() {
        assert_eq!(content_version(b""), "cbf29ce484222325");
        assert_eq!(content_version(b"a"), "af63dc4c8601ec8c");
        assert_eq!(content_version(b"a").len(), 16);
        assert_ne!(content_version(b"a"), content_version(b"b"));
    }

    #[test]
    fn store_hash_is_defined_for_a_missing_and_an_empty_store() {
        let root = tmp_root("version-missing");
        // No directory at all.
        let (store, version) = Store::open_with_version(&root).expect("open missing");
        assert_eq!(version, "cbf29ce484222325");
        // A 0-byte store.txt (no marker: format 1) has the same version.
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("store.txt"), "").unwrap();
        let (_, zero) = Store::open_with_version(&root).expect("open 0-byte");
        assert_eq!(zero, version);
        // An empty store saves the format marker line and nothing else:
        // the version is that of the bytes on disk, and of `version()`.
        store.save(&root).expect("save empty");
        let (_, saved) = Store::open_with_version(&root).expect("open empty");
        assert_eq!(saved, content_version(b"format: raki.store.v1\n"));
        assert_eq!(saved, store.version());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_hash_is_equal_for_equal_stores_and_changes_with_a_saved_change() {
        let root_a = tmp_root("version-a");
        let root_b = tmp_root("version-b");
        for root in [&root_a, &root_b] {
            let mut store = Store::open(root).expect("open");
            store
                .promote_invariant(promotable_inv("REQ-INV-701", "INV-CAND-v1"))
                .unwrap();
            store.save(root).expect("save");
        }
        let (store_a, version_a) = Store::open_with_version(&root_a).unwrap();
        let (_, version_b) = Store::open_with_version(&root_b).unwrap();
        assert_eq!(version_a, version_b, "equal stores, equal versions");
        // The version is the hash of the bytes on disk, and of what a save
        // of the opened store writes.
        let bytes = std::fs::read(root_a.join("store.txt")).unwrap();
        assert_eq!(version_a, content_version(&bytes));
        assert_eq!(store_a.version(), version_a);

        // A save that changes nothing keeps the version.
        store_a.save(&root_a).unwrap();
        assert_eq!(Store::open_with_version(&root_a).unwrap().1, version_a);

        // A saved change gives another one.
        let mut changed = store_a.clone();
        changed
            .promote_invariant(promotable_inv("REQ-INV-702", "INV-CAND-v2"))
            .unwrap();
        changed.save(&root_a).unwrap();
        let (_, version_changed) = Store::open_with_version(&root_a).unwrap();
        assert_ne!(version_changed, version_a);
        assert_eq!(version_changed, changed.version());
        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }

    #[test]
    fn store_hash_of_a_legacy_store_is_that_of_its_first_save() {
        let root = tmp_root("version-legacy");
        std::fs::create_dir_all(&root).unwrap();
        let inv = promotable_inv("REQ-INV-703", "INV-CAND-v3");
        std::fs::write(root.join("invariants.txt"), inv.to_block()).unwrap();
        let (store, version) = Store::open_with_version(&root).expect("open legacy");
        store.save(&root).expect("upgrade");
        let bytes = std::fs::read(root.join("store.txt")).unwrap();
        assert_eq!(version, content_version(&bytes));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_lock_is_exclusive_and_released_on_drop() {
        let root = tmp_root("lock-exclusive");
        std::fs::create_dir_all(&root).unwrap();
        let lock = StoreLock::acquire(&root, "test first").expect("first lock");
        assert_eq!(lock.path(), root.join(STORE_LOCK_FILE));
        assert!(lock.recovered().is_none());
        let content = std::fs::read_to_string(lock.path()).unwrap();
        assert!(
            content.starts_with(&format!("pid: {}\n", std::process::id())),
            "{content}"
        );
        assert!(content.contains("holder: test first\n"), "{content}");

        // A second acquire does not wait and names the holder.
        match StoreLock::acquire(&root, "test second") {
            Err(StoreError::Locked { path, holder }) => {
                assert_eq!(path, root.join(STORE_LOCK_FILE));
                assert_eq!(holder, format!("pid {} (test first)", std::process::id()));
            }
            other => panic!("expected Locked, got {other:?}"),
        }
        // A refused acquire leaves the holder's file alone.
        assert_eq!(std::fs::read_to_string(lock.path()).unwrap(), content);
        lock.release();
        assert!(!root.join(STORE_LOCK_FILE).exists(), "released");
        let again = StoreLock::acquire(&root, "test third").expect("free again");
        drop(again);
        assert!(!root.join(STORE_LOCK_FILE).exists(), "released on drop");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_lock_of_a_dead_pid_is_recovered() {
        if pid_is_running(DEAD_PID).is_none() {
            return; // No /proc: rule 1 does not apply on this platform.
        }
        let root = tmp_root("lock-dead-pid");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(STORE_LOCK_FILE),
            format!(
                "pid: {DEAD_PID}\nstarted: {}\nholder: gone\n",
                unix_now_secs()
            ),
        )
        .unwrap();
        let lock = StoreLock::acquire(&root, "test").expect("stale lock is recovered");
        assert_eq!(
            lock.recovered(),
            Some(format!("holder pid {DEAD_PID} is not running").as_str())
        );
        assert!(!root.join("store.lock.recover").exists());
        drop(lock);
        assert!(!root.join(STORE_LOCK_FILE).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_lock_stale_rules_by_age_and_unreadable_content() {
        let root = tmp_root("lock-stale-rules");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(STORE_LOCK_FILE);
        std::fs::write(&path, "").unwrap();
        // Rule 4: no pid, young file: held.
        assert!(stale_lock_reason(&path, "").is_none());
        assert!(matches!(
            StoreLock::acquire(&root, "test"),
            Err(StoreError::Locked { .. })
        ));
        // Rule 2: the pid of this process, which holds no lock on this path.
        let own = format!(
            "pid: {}\nstarted: {}\n",
            std::process::id(),
            unix_now_secs()
        );
        assert!(stale_lock_reason(&path, &own).is_some());
        // Rule 3: older than the limit, whatever the pid. Pid 1 is running
        // wherever /proc exists.
        let old = format!(
            "pid: 1\nstarted: {}\n",
            unix_now_secs() - STALE_LOCK_SECS - 5
        );
        assert!(stale_lock_reason(&path, &old)
            .is_some_and(|reason| reason.contains("more than the 600 s limit")));
        let young = format!("pid: 1\nstarted: {}\n", unix_now_secs());
        if pid_is_running(1) == Some(true) {
            assert!(stale_lock_reason(&path, &young).is_none());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_lock_removes_the_directories_it_created_when_nothing_was_written() {
        let root = tmp_root("lock-created-dirs");
        let nested = root.join("a").join("store");
        let lock = StoreLock::acquire(&nested, "test").expect("lock in a new directory");
        assert!(nested.join(STORE_LOCK_FILE).exists());
        drop(lock);
        assert!(!root.exists(), "empty directories are removed again");

        // A store that was saved under the lock stays.
        let lock = StoreLock::acquire(&nested, "test").expect("lock");
        Store::open(&nested).unwrap().save(&nested).unwrap();
        lock.release();
        assert!(nested.join("store.txt").exists());
        assert!(!nested.join(STORE_LOCK_FILE).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_open_ignores_a_lock_file() {
        let root = tmp_root("lock-ignored-by-open");
        let lock = StoreLock::acquire(&root, "test").unwrap();
        let mut store = Store::open(&root).expect("open under the lock");
        store
            .promote_invariant(promotable_inv("REQ-INV-704", "INV-CAND-v4"))
            .unwrap();
        store.save(&root).unwrap();
        assert_eq!(Store::open(&root).unwrap().all().len(), 1);
        drop(lock);
        let _ = std::fs::remove_dir_all(&root);
    }

    // Issue #240 (self-reversal step 6, batch 8): tests of behaviour that
    // ADR-0010 and ADR-0012 state and that no test ran. None changes the code.

    /// ADR-0010 §5: `attach_lineage_replacing` checks the unknown invariant,
    /// the `invalid` status and the title gate before it counts the
    /// candidate spans. An invariant with two line-range spans in the file,
    /// which the count refuses, is refused for its status or for the title
    /// first, and nothing changes.
    #[test]
    fn replace_checks_the_status_and_the_title_before_it_counts_the_candidates() {
        let root = tmp_root("replace-check-order");
        let mut store = Store::open(&root).expect("open empty");
        for (id, candidate) in [
            ("REQ-INV-540", "INV-CAND-540"),
            ("REQ-INV-541", "INV-CAND-541"),
        ] {
            store
                .promote_invariant(promotable_inv(id, candidate))
                .expect("promote");
            for (start, end) in [(1, 5), (9, 12)] {
                store
                    .attach_lineage(attributed_lin(id, "src/x.rs", start, end, None))
                    .expect("attach");
            }
        }
        // REQ-INV-541 is `invalid` and keeps its two spans.
        let at = store
            .invariants
            .iter()
            .position(|inv| inv.id == "REQ-INV-541")
            .expect("there");
        store.invariants[at].status = InvariantStatus::Invalid;
        let invariants_before = store.all().to_vec();
        let lineage_before: Vec<LineageEntry> = store.lineage_all().to_vec();
        let new_span = |id: &str| attributed_lin(id, "src/x.rs", 20, 30, None);

        // The count alone refuses the implemented invariant: two candidates.
        let err = store
            .attach_lineage_replacing(new_span("REQ-INV-540"), None)
            .expect_err("two candidates");
        assert!(
            matches!(err, StoreError::AmbiguousReplace { .. }),
            "{err:?}"
        );
        // With a title the title gate answers, not the count.
        let err = store
            .attach_lineage_replacing(new_span("REQ-INV-540"), Some("New title"))
            .expect_err("title on an implemented invariant");
        assert!(matches!(err, StoreError::TitleRejected { .. }), "{err:?}");
        // The `invalid` status answers before the title gate and the count.
        for title in [None, Some("New title")] {
            let err = store
                .attach_lineage_replacing(new_span("REQ-INV-541"), title)
                .expect_err("invalid invariant");
            assert!(
                matches!(
                    err,
                    StoreError::RejectedStatus {
                        status: "invalid",
                        ..
                    }
                ),
                "{title:?}: {err:?}"
            );
        }
        // An unknown invariant is that error, with or without a title.
        for title in [None, Some("New title")] {
            let err = store
                .attach_lineage_replacing(new_span("REQ-INV-NOPE"), title)
                .expect_err("unknown invariant");
            assert!(
                matches!(err, StoreError::InvariantNotFound(_)),
                "{title:?}: {err:?}"
            );
        }
        // No refusal removed, added or changed a span or an invariant.
        assert_eq!(store.all(), invariants_before.as_slice());
        assert_eq!(store.lineage_all(), lineage_before.as_slice());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ADR-0012 §1: the lock file holds three lines, `pid`, `started` and
    /// `holder`, in that order, and a second acquire leaves them as they are.
    #[test]
    fn store_lock_file_holds_the_three_lines_pid_started_holder() {
        let root = tmp_root("lock-three-lines");
        std::fs::create_dir_all(&root).unwrap();
        let before = unix_now_secs();
        let lock = StoreLock::acquire(&root, "raki lineage attach").expect("lock");
        let after = unix_now_secs();
        assert_eq!(lock.path(), root.join("store.lock"));
        let content = std::fs::read_to_string(root.join("store.lock")).unwrap();
        assert!(content.ends_with('\n'), "{content:?}");
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 3, "{content:?}");
        assert_eq!(lines[0], format!("pid: {}", std::process::id()));
        let started: u64 = lines[1]
            .strip_prefix("started: ")
            .unwrap_or_else(|| panic!("{content:?}"))
            .parse()
            .expect("seconds since the epoch");
        assert!((before..=after).contains(&started), "{content:?}");
        assert_eq!(lines[2], "holder: raki lineage attach");

        // Create-new: the file that is there is not opened for writing.
        assert!(matches!(
            StoreLock::acquire(&root, "raki port"),
            Err(StoreError::Locked { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(root.join("store.lock")).unwrap(),
            content
        );
        drop(lock);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Set the modification time of `path` to `secs` seconds ago.
    fn set_file_age(path: &std::path::Path, secs: u64) {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open to set the time");
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs))
            .expect("set the modification time");
    }

    /// ADR-0012 §2, rules 3 and 4, with the numbers of the ADR: a lock is
    /// stale when its `started` is more than 600 seconds in the past, and a
    /// lock without a readable pid when the file is older than 10 seconds.
    #[test]
    fn store_lock_is_stale_after_600_seconds_and_an_unreadable_one_after_10() {
        let root = tmp_root("lock-stale-numbers");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("store.lock");

        // Rule 3. Pid 1 runs wherever /proc exists; elsewhere a pid is not
        // checked. Either way only the age decides.
        std::fs::write(&path, "").unwrap();
        let started = |age: u64| format!("pid: 1\nstarted: {}\nholder: x\n", unix_now_secs() - age);
        assert!(stale_lock_reason(&path, &started(540)).is_none());
        assert_eq!(
            stale_lock_reason(&path, &started(660))
                .as_deref()
                .map(|reason| reason.ends_with("s old, more than the 600 s limit")),
            Some(true)
        );

        // Rule 4: no pid line. Two seconds old: held. Thirty: stale.
        for content in ["", "holder: someone\n", "pid: not-a-number\n"] {
            std::fs::write(&path, content).unwrap();
            set_file_age(&path, 2);
            assert!(stale_lock_reason(&path, content).is_none(), "{content:?}");
            assert!(
                matches!(
                    StoreLock::acquire(&root, "test"),
                    Err(StoreError::Locked { .. })
                ),
                "{content:?}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);

            set_file_age(&path, 30);
            let reason = stale_lock_reason(&path, content).expect("stale");
            assert!(
                reason.starts_with("it names no holder and is "),
                "{content:?}: {reason}"
            );
            // The next acquire removes it and takes the lock.
            let lock = StoreLock::acquire(&root, "test").expect("recovered");
            assert!(
                lock.recovered()
                    .is_some_and(|r| r.starts_with("it names no holder and is ")),
                "{content:?}"
            );
            assert!(std::fs::read_to_string(&path)
                .unwrap()
                .starts_with(&format!("pid: {}\n", std::process::id())));
            drop(lock);
            assert!(!path.exists());
        }
        assert_eq!(STALE_LOCK_SECS, 600);
        assert_eq!(UNREADABLE_LOCK_GRACE_SECS, 10);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ADR-0012 §2: a stale lock is removed under a second create-new file,
    /// `store.lock.recover`. While another process holds that file the stale
    /// lock is not removed; a recover file older than 10 seconds is itself
    /// removed; no recovery leaves the file behind.
    #[test]
    fn a_stale_store_lock_is_removed_only_under_store_lock_recover() {
        let root = tmp_root("lock-recover-guard");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("store.lock");
        let guard = root.join("store.lock.recover");
        // Stale by rule 3 on every platform.
        let stale = "pid: 1\nstarted: 1\nholder: raki killed\n";
        std::fs::write(&path, stale).unwrap();

        // Another recovery is under way: the stale lock stays, and so does
        // the recover file of the other process.
        std::fs::write(&guard, "").unwrap();
        match StoreLock::acquire(&root, "test") {
            Err(StoreError::Locked { holder, .. }) => {
                assert_eq!(holder, "pid 1 (raki killed)");
            }
            other => panic!("expected Locked, got {other:?}"),
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), stale);
        assert!(guard.exists());

        // A recover file older than 10 seconds is a leftover: it is removed
        // and the recovery goes on.
        set_file_age(&guard, 30);
        let lock = StoreLock::acquire(&root, "test").expect("recovered");
        assert!(lock
            .recovered()
            .is_some_and(|reason| reason.ends_with("more than the 600 s limit")));
        assert!(!guard.exists(), "the recover file is gone");
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .starts_with(&format!("pid: {}\n", std::process::id())));
        drop(lock);

        // Without a recover file in the way: recovered, and none is left.
        std::fs::write(&path, stale).unwrap();
        let lock = StoreLock::acquire(&root, "test").expect("recovered");
        assert!(lock.recovered().is_some());
        assert!(!guard.exists());
        drop(lock);
        let names: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert!(names.is_empty(), "{names:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ADR-0012 §8: the temp file of a save is `.store.txt.tmp.<pid>` next to
    /// `store.txt`. A directory under that name makes the save fail with an
    /// IO error and `store.txt` keeps its bytes; with the name free the save
    /// goes through and leaves no file under it. `store.txt` holds no version
    /// line.
    #[test]
    fn save_writes_store_txt_through_dot_store_txt_tmp_pid() {
        let root = tmp_root("save-temp-name");
        let mut store = Store::open(&root).expect("open empty");
        store
            .promote_invariant(promotable_inv("REQ-INV-705", "INV-CAND-v5"))
            .unwrap();
        store.save(&root).expect("first save");
        let first = std::fs::read(root.join("store.txt")).unwrap();

        let temp = root.join(format!(".store.txt.tmp.{}", std::process::id()));
        assert_eq!(
            prepare_atomic_write(&root.join("store.txt"), "x").expect("temp file"),
            temp
        );
        std::fs::remove_file(&temp).unwrap();

        store
            .promote_invariant(promotable_inv("REQ-INV-706", "INV-CAND-v6"))
            .unwrap();
        std::fs::create_dir(&temp).unwrap();
        let err = store.save(&root).expect_err("the temp name is taken");
        assert!(matches!(err, StoreError::Io(_)), "{err:?}");
        assert_eq!(std::fs::read(root.join("store.txt")).unwrap(), first);
        // A temp file of another pid is not in the way.
        std::fs::remove_dir(&temp).unwrap();
        std::fs::create_dir(root.join(".store.txt.tmp.0")).unwrap();
        store.save(&root).expect("save with the name free");
        std::fs::remove_dir(root.join(".store.txt.tmp.0")).unwrap();
        assert!(!temp.exists());
        let saved = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert_ne!(saved.as_bytes(), first.as_slice());
        assert_eq!(store.version(), content_version(saved.as_bytes()));
        assert!(
            !saved.lines().any(|line| line.contains("version")),
            "{saved}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ADR-0012 consequences: `Store::open` and `Store::save` take no lock.
    /// They go through while a lock is held, leave that lock file as it is,
    /// and without one they leave no lock file of their own.
    #[test]
    fn store_open_and_save_neither_take_nor_touch_a_lock() {
        let root = tmp_root("lock-not-taken-by-the-library");
        std::fs::create_dir_all(&root).unwrap();
        let names = |root: &std::path::Path| {
            let mut names: Vec<String> = std::fs::read_dir(root)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        // No lock: open and save make `store.txt` and nothing else.
        let mut store = Store::open(&root).expect("open");
        store
            .promote_invariant(promotable_inv("REQ-INV-707", "INV-CAND-v7"))
            .unwrap();
        store.save(&root).expect("save");
        assert_eq!(names(&root), ["store.txt"]);

        // A lock that a running process holds and that is not stale: an
        // acquire is refused, open and save are not.
        let lock = StoreLock::acquire(&root, "raki other").expect("lock");
        let content = std::fs::read_to_string(lock.path()).unwrap();
        assert!(matches!(
            StoreLock::acquire(&root, "test"),
            Err(StoreError::Locked { .. })
        ));
        let (mut store, _) = Store::open_with_version(&root).expect("open under a lock");
        store
            .promote_invariant(promotable_inv("REQ-INV-708", "INV-CAND-v8"))
            .unwrap();
        store.save(&root).expect("save under a lock");
        assert_eq!(Store::open(&root).unwrap().all().len(), 2);
        assert_eq!(names(&root), ["store.lock", "store.txt"]);
        assert_eq!(std::fs::read_to_string(lock.path()).unwrap(), content);
        drop(lock);
        assert_eq!(names(&root), ["store.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    // -- ADR-0013 section 3: the `hash` clause of a markdown source --------

    fn pin_spec(source_line: &str) -> String {
        format!(
            "module pins\nperson al {{\n  email = \"al@example.com\"\n}}\npriority P0 = 0\n\
{source_line}\n\
requirement a\n  owner al\n  priority P0\n  source s\n{{\n  subject s.t\n  must x.y == 1\n}}\n"
        )
    }

    #[test]
    fn markdown_hash_clause_sets_the_content_hash_to_the_pin() {
        let doc = parse_reqspec(&pin_spec(
            "source s = markdown(\"docs/a.md\") lines 2..3 hash \"0123456789abcdef\"",
        ))
        .expect("a pinned source parses");
        let artifact = &doc.artifacts[0];
        assert_eq!(artifact.content_hash, "0123456789abcdef");
        assert_eq!(artifact.uri, "docs/a.md");
        assert_eq!(markdown_pin(artifact), Some("0123456789abcdef"));
        assert_eq!(
            doc.segments[0].locator,
            SourceLocator::Markdown {
                heading_path: Vec::new(),
                line_start: 2,
                line_end: 3,
            }
        );
    }

    #[test]
    fn markdown_source_without_hash_clause_keeps_its_decl_hash() {
        let line = "source s = markdown(\"docs/a.md\") lines 2..3";
        let doc = parse_reqspec(&pin_spec(line)).expect("an unpinned source parses");
        let artifact = &doc.artifacts[0];
        assert_eq!(
            artifact.content_hash,
            format!("decl:{:016x}", fnv1a64(line.as_bytes()))
        );
        assert_eq!(markdown_pin(artifact), None);
        // A path that holds the word is not a clause.
        let line = "source s = markdown(\"docs/hash \\\"x\\\".md\") lines 2..3";
        let doc = parse_reqspec(&pin_spec(line)).expect("the path is not a clause");
        assert!(doc.artifacts[0].content_hash.starts_with("decl:"));
    }

    #[test]
    fn markdown_hash_clause_rejects_anything_but_16_lowercase_hex() {
        for bad in [
            "hash \"0123456789ABCDEF\"",
            "hash \"0123456789abcde\"",
            "hash \"0123456789abcdef0\"",
            "hash \"0123456789abcdeg\"",
            "hash \"decl:0123456789abcdef\"",
            "hash \"\"",
            "hash 0123456789abcdef",
            "hash",
            "hash \"0123456789abcdef\" extra",
            "hash \"0123456789abcdef",
        ] {
            let err = parse_reqspec(&pin_spec(&format!(
                "source cited_doc = markdown(\"docs/a.md\") lines 2..3 {bad}"
            )))
            .expect_err(bad);
            assert!(
                err.iter()
                    .any(|d| d.message.contains("source `cited_doc`")
                        && d.message.contains("`hash`")),
                "`{bad}`: the diagnostic names the alias: {err:?}"
            );
        }
    }

    #[test]
    fn markdown_trailing_text_that_is_not_a_hash_clause_stays_unsupported() {
        for bad in ["hashes \"0123456789abcdef\"", "pin \"0123456789abcdef\""] {
            let err = parse_reqspec(&pin_spec(&format!(
                "source s = markdown(\"docs/a.md\") lines 2..3 {bad}"
            )))
            .expect_err(bad);
            assert!(
                err.iter()
                    .any(|d| d.message.contains("unsupported source declaration")),
                "`{bad}`: {err:?}"
            );
        }
    }

    #[test]
    fn markdown_pin_is_none_for_a_code_source_with_a_hex_hash() {
        let doc = parse_reqspec(&pin_spec(
            "source s = code(\"src/a.rs\") hash \"0123456789abcdef\"",
        ))
        .expect("a code source parses");
        assert_eq!(doc.artifacts[0].content_hash, "0123456789abcdef");
        assert_eq!(markdown_pin(&doc.artifacts[0]), None);
    }

    // ---------------------------------------------------------------------
    // Issue #180: a `source`, `person` or `priority` id is declared once per
    // spec. A repeated claim name stays legal (two owners of one claim).
    // ---------------------------------------------------------------------

    /// A spec with no repeated id. Line 1 is `module dup`, so the line numbers
    /// in the tests below can be read off the text: persons on 2 and 5, the
    /// priorities on 8 and 9, the source on 10.
    const UNIQUE_IDS_SPEC: &str = "module dup
person alice {
  email = \"alice@example.com\"
}
person bruna {
  email = \"bruna@example.com\"
}
priority P0 = 0
priority P1 = 1
source note = markdown(\"docs/a.md\") lines 1..2
";

    /// The single diagnostic of a spec that must fail with exactly one.
    fn only_diagnostic(spec: &str) -> SpecDiagnostic {
        let mut diagnostics = parse_reqspec(spec).expect_err("the spec must not parse");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        diagnostics.remove(0)
    }

    #[test]
    fn duplicate_source_alias_is_a_parse_error_naming_the_first_line() {
        let spec = format!(
            "{UNIQUE_IDS_SPEC}\n# a comment\nsource note = markdown(\"docs/b.md\") lines 3..4\n"
        );
        let diagnostic = only_diagnostic(&spec);
        assert_eq!(diagnostic.line, 13);
        assert_eq!(
            diagnostic.message,
            "duplicate source \"note\" (first at line 10)"
        );
        assert_eq!(
            diagnostic.to_string(),
            "line 13: duplicate source \"note\" (first at line 10)"
        );
    }

    #[test]
    fn duplicate_person_alias_is_a_parse_error_on_its_header_line() {
        let spec = format!(
            "{UNIQUE_IDS_SPEC}person alice {{\n  email = \"other@example.com\"\n}}\npriority P2 = 2\n"
        );
        let diagnostic = only_diagnostic(&spec);
        // Line 11 is the `person alice {` header of the second declaration;
        // its body is consumed, so `priority P2 = 2` after it still parses.
        assert_eq!(diagnostic.line, 11);
        assert_eq!(
            diagnostic.message,
            "duplicate person \"alice\" (first at line 2)"
        );
    }

    #[test]
    fn duplicate_priority_label_is_a_parse_error_naming_the_first_line() {
        let spec = format!("{UNIQUE_IDS_SPEC}priority P1 = 1\n");
        let diagnostic = only_diagnostic(&spec);
        assert_eq!(diagnostic.line, 11);
        assert_eq!(
            diagnostic.message,
            "duplicate priority \"P1\" (first at line 9)"
        );
    }

    #[test]
    fn every_later_duplicate_names_the_first_declaration_not_the_previous_one() {
        let spec = format!("{UNIQUE_IDS_SPEC}priority P0 = 0\npriority P0 = 0\n");
        let diagnostics = parse_reqspec(&spec).expect_err("two duplicates");
        let found: Vec<(usize, &str)> = diagnostics
            .iter()
            .map(|d| (d.line, d.message.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (11, "duplicate priority \"P0\" (first at line 8)"),
                (12, "duplicate priority \"P0\" (first at line 8)"),
            ]
        );
    }

    #[test]
    fn duplicate_rule_is_per_kind_one_id_may_be_a_person_and_a_source() {
        let unique = parse_reqspec(UNIQUE_IDS_SPEC).expect("no repeated id");
        assert_eq!(unique.people.len(), 2);
        assert_eq!(unique.artifacts.len(), 1);
        assert!(unique.diagnostics.is_empty());

        // `alice` is a person alias (line 2) and now a source alias as well.
        let spec = format!("{UNIQUE_IDS_SPEC}source alice = markdown(\"docs/b.md\") lines 3..4\n");
        let doc = parse_reqspec(&spec).expect("a person and a source may share an identifier");
        assert_eq!(doc.people.len(), 2);
        assert_eq!(doc.artifacts.len(), 2);
        assert!(doc.diagnostics.is_empty());
    }

    #[test]
    fn claim_name_declared_twice_in_one_file_still_parses_with_both_claims() {
        let claim = |owner: &str| {
            format!(
                "requirement shared_rule\n  owner {owner}\n  priority P1\n  source note\n{{\n  subject checkout.primary_cta\n  must design_ui.label == \"Pay\"\n}}\n"
            )
        };
        for (first, second) in [("alice", "alice"), ("alice", "bruna")] {
            let spec = format!("{UNIQUE_IDS_SPEC}{}{}", claim(first), claim(second));
            let doc = parse_reqspec(&spec)
                .unwrap_or_else(|err| panic!("owners {first}/{second}: {err:?}"));
            assert_eq!(doc.claims.len(), 2, "owners {first}/{second}");
            for parsed in &doc.claims {
                assert_eq!(parsed.id.as_str(), "claim_shared_rule");
            }
            assert_eq!(
                doc.claims[1].owner.email.as_str(),
                format!("{second}@example.com"),
                "owners {first}/{second}"
            );
            assert!(doc.diagnostics.is_empty(), "{:?}", doc.diagnostics);
        }
    }

    // ----- issue #181: `url(...)` sources, `hosts` and `signers` -----

    /// Five lines of declarations; a line appended to it is line 6.
    const URL_SPEC_HEAD: &str =
        "module m\nperson al {\n  email = \"al@example.com\"\n}\npriority P0 = 0\n";

    const URL_SHA: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const URL_HMAC: &str =
        "hmac:0a1b2c3d:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const URL_HMAC_LEGACY: &str =
        "hmac:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// Parse [`URL_SPEC_HEAD`] plus `appended`, which must not parse, and
    /// return its one diagnostic.
    fn url_diagnostic(appended: &str) -> SpecDiagnostic {
        let spec = format!("{URL_SPEC_HEAD}{appended}");
        let mut diagnostics = parse_reqspec(&spec).expect_err("the spec must not parse");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        diagnostics.remove(0)
    }

    fn url_document(appended: &str) -> ReqSpecDocument {
        let spec = format!("{URL_SPEC_HEAD}{appended}");
        parse_reqspec(&spec).unwrap_or_else(|d| panic!("the spec must parse: {d:?}"))
    }

    #[test]
    fn url_source_with_all_six_attributes_exposes_each_value_by_alias() {
        let line = format!(
            "source ask = url(\"https://example.com/issues/7\") quote_hash \"{URL_SHA}\" date 2026-12-11 role intent visibility public stated_by alice supersedes \"{URL_HMAC}\""
        );
        let doc = url_document(&format!(
            "{line}\nrequirement a\n  owner al\n  priority P0\n  source ask\n{{\n  subject s.t\n  must x.y == 1\n}}\n"
        ));

        let selector = doc.url_selector("ask").expect("selector of `ask`");
        assert_eq!(selector.quote_hash.as_deref(), Some(URL_SHA));
        assert_eq!(selector.date.as_deref(), Some("2026-12-11"));
        assert_eq!(selector.role, Some(UrlRole::Intent));
        assert_eq!(selector.visibility, Some(UrlVisibility::Public));
        assert_eq!(selector.stated_by.as_deref(), Some("alice"));
        assert_eq!(selector.supersedes.as_deref(), Some(URL_HMAC));
        assert_eq!(doc.url_sources.len(), 1);

        // One artifact and one whole-artifact segment under the usual ids.
        assert_eq!(doc.artifacts.len(), 1);
        let artifact = &doc.artifacts[0];
        assert_eq!(artifact.id.as_str(), "artifact_ask");
        assert_eq!(artifact.origin_kind, SourceOriginKind::Issue);
        assert_eq!(artifact.uri, "https://example.com/issues/7");
        assert_eq!(
            artifact.content_hash,
            format!("decl:{:016x}", fnv1a64(line.as_bytes()))
        );
        assert_eq!(doc.segments.len(), 1);
        assert_eq!(doc.segments[0].id.as_str(), "segment_ask");
        assert_eq!(doc.segments[0].artifact_id.as_str(), "artifact_ask");
        assert_eq!(doc.segments[0].locator, SourceLocator::WholeArtifact);

        // A claim cites the alias like any other source.
        assert_eq!(doc.claims.len(), 1);
        assert_eq!(doc.claims[0].source_spans.len(), 1);
        assert_eq!(
            doc.claims[0].source_spans[0].segment_id.as_str(),
            "segment_ask"
        );
    }

    #[test]
    fn url_source_with_no_attribute_has_every_value_absent() {
        let doc = url_document("source bare = url(\"https://example.com\")\n");
        let selector = doc.url_selector("bare").expect("selector of `bare`");
        assert_eq!(selector, &UrlSelector::default());
        assert_eq!(selector.quote_hash, None);
        assert_eq!(selector.date, None);
        assert_eq!(selector.role, None);
        assert_eq!(selector.visibility, None);
        assert_eq!(selector.stated_by, None);
        assert_eq!(selector.supersedes, None);
        assert_eq!(doc.artifacts[0].uri, "https://example.com");
        assert_eq!(doc.url_selector("other"), None);
    }

    #[test]
    fn url_source_attributes_parse_in_any_order_and_every_role_and_visibility_word() {
        let doc = url_document(&format!(
            "source a = url(\"https://h.example/x?y=1#z\") stated_by bob@example.com visibility private role constraint date 1999-01-31 quote_hash \"{URL_HMAC_LEGACY}\"\nsource b = url(\"https://h.example/\") role rationale\nsource c = url(\"https://h.example/\")   role   evidence\n"
        ));
        let a = doc.url_selector("a").expect("a");
        assert_eq!(a.stated_by.as_deref(), Some("bob@example.com"));
        assert_eq!(a.visibility, Some(UrlVisibility::Private));
        assert_eq!(a.role, Some(UrlRole::Constraint));
        assert_eq!(a.date.as_deref(), Some("1999-01-31"));
        assert_eq!(a.quote_hash.as_deref(), Some(URL_HMAC_LEGACY));
        assert_eq!(a.supersedes, None);
        assert_eq!(
            doc.url_selector("b").expect("b").role,
            Some(UrlRole::Rationale)
        );
        assert_eq!(
            doc.url_selector("c").expect("c").role,
            Some(UrlRole::Evidence)
        );
        for role in [
            UrlRole::Intent,
            UrlRole::Rationale,
            UrlRole::Evidence,
            UrlRole::Constraint,
        ] {
            assert_eq!(UrlRole::parse(role.as_str()), Some(role));
        }
        for visibility in [UrlVisibility::Public, UrlVisibility::Private] {
            assert_eq!(UrlVisibility::parse(visibility.as_str()), Some(visibility));
        }
    }

    #[test]
    fn quote_hash_accepts_exactly_the_three_forms() {
        for hash in [URL_SHA, URL_HMAC, URL_HMAC_LEGACY] {
            assert!(is_quote_hash(hash), "{hash}");
            let doc = url_document(&format!(
                "source s = url(\"https://example.com/a\") quote_hash \"{hash}\"\n"
            ));
            assert_eq!(
                doc.url_selector("s").expect("s").quote_hash.as_deref(),
                Some(hash)
            );
        }
    }

    #[test]
    fn quote_hash_outside_the_grammar_is_a_diagnostic_naming_alias_and_value() {
        let hex64 = &URL_SHA["sha256:".len()..];
        let rejected = [
            // wrong length
            format!("\"sha256:{}\"", &hex64[..63]),
            format!("\"sha256:{hex64}0\""),
            // uppercase digit
            format!("\"sha256:{}\"", hex64.to_uppercase()),
            // non-hex digit
            format!("\"sha256:{}g\"", &hex64[..63]),
            // other prefix
            format!("\"sha512:{hex64}\""),
            format!("\"{hex64}\""),
            // empty
            "\"\"".to_owned(),
            // missing quotes
            URL_SHA.to_owned(),
            // hmac: key id of the wrong length, uppercase key id, extra part
            format!("\"hmac:0a1b2c:{hex64}\""),
            format!("\"hmac:0A1B2C3D:{hex64}\""),
            format!("\"hmac:0a1b2c3d:{hex64}:00\""),
            format!("\"hmac:{}\"", &hex64[..62]),
        ];
        for value in &rejected {
            assert!(!is_quote_hash(value.trim_matches('"')) || !value.starts_with('"'));
            let diagnostic = url_diagnostic(&format!(
                "# comment\nsource pick = url(\"https://example.com/a\") quote_hash {value}\n"
            ));
            assert_eq!(diagnostic.line, 7, "{value}");
            assert!(
                diagnostic
                    .message
                    .starts_with("source `pick`: `quote_hash` must be"),
                "{}",
                diagnostic.message
            );
            assert!(
                diagnostic.message.ends_with(&format!("got {value:?}")),
                "{}",
                diagnostic.message
            );
        }
    }

    #[test]
    fn supersedes_is_validated_like_a_quote_hash_and_only_stored() {
        // The hash names no source of the spec, and `b` and `c` name each
        // other: nothing is resolved, so all of it parses.
        let doc = url_document(&format!(
            "source a = url(\"https://example.com/a\") supersedes \"{URL_HMAC_LEGACY}\"\nsource b = url(\"https://example.com/b\") quote_hash \"{URL_SHA}\" supersedes \"{URL_HMAC}\"\nsource c = url(\"https://example.com/c\") quote_hash \"{URL_HMAC}\" supersedes \"{URL_SHA}\"\n"
        ));
        assert_eq!(
            doc.url_selector("a").expect("a").supersedes.as_deref(),
            Some(URL_HMAC_LEGACY)
        );
        assert_eq!(doc.url_selector("a").expect("a").quote_hash, None);
        assert_eq!(
            doc.url_selector("b").expect("b").supersedes.as_deref(),
            Some(URL_HMAC)
        );
        assert_eq!(
            doc.url_selector("c").expect("c").supersedes.as_deref(),
            Some(URL_SHA)
        );
        assert_eq!(doc.artifacts.len(), 3);
        assert!(doc.diagnostics.is_empty());

        let diagnostic =
            url_diagnostic("source a = url(\"https://example.com/a\") supersedes \"sha256:abc\"\n");
        assert_eq!(diagnostic.line, 6);
        assert!(
            diagnostic
                .message
                .starts_with("source `a`: `supersedes` must be"),
            "{}",
            diagnostic.message
        );
        assert!(
            diagnostic.message.ends_with("got \"\\\"sha256:abc\\\"\""),
            "{}",
            diagnostic.message
        );
    }

    #[test]
    fn url_source_bad_values_are_diagnostics_on_the_line_of_the_source() {
        // (declaration after `source bad = `, text the message must contain)
        let cases = [
            // URL not https, or with an empty host
            (
                "url(\"http://example.com/a\")",
                "url must start with `https://`",
            ),
            ("url(\"example.com/a\")", "url must start with `https://`"),
            ("url(\"https://\")", "name a host"),
            ("url(\"https:///path\")", "name a host"),
            ("url(\"https://exa mple.com\")", "without whitespace"),
            (
                "url(https://example.com)",
                "expected `url(\"https://<host>[/...]\")`",
            ),
            (
                "url(\"https://example.com\"",
                "expected `url(\"https://<host>[/...]\")`",
            ),
            ("url(\"https://example.com\")role intent", "expected `url("),
            // date
            (
                "url(\"https://e.com\") date 2026-13-01",
                "`date` must be YYYY-MM-DD",
            ),
            (
                "url(\"https://e.com\") date 2026-00-10",
                "`date` must be YYYY-MM-DD",
            ),
            (
                "url(\"https://e.com\") date 2026-12-32",
                "`date` must be YYYY-MM-DD",
            ),
            (
                "url(\"https://e.com\") date 2026-12-00",
                "`date` must be YYYY-MM-DD",
            ),
            (
                "url(\"https://e.com\") date 2026-1-01",
                "`date` must be YYYY-MM-DD",
            ),
            (
                "url(\"https://e.com\") date 11.12.2026",
                "`date` must be YYYY-MM-DD",
            ),
            (
                "url(\"https://e.com\") date \"2026-12-11\"",
                "`date` must be YYYY-MM-DD",
            ),
            // role and visibility outside their words
            (
                "url(\"https://e.com\") role owner",
                "`role` must be intent, rationale, evidence or constraint, got \"owner\"",
            ),
            ("url(\"https://e.com\") role Intent", "`role` must be"),
            (
                "url(\"https://e.com\") visibility internal",
                "`visibility` must be public or private, got \"internal\"",
            ),
            // keyword with no value
            ("url(\"https://e.com\") role", "`role` is missing its value"),
            (
                "url(\"https://e.com\") quote_hash",
                "`quote_hash` is missing its value",
            ),
            (
                "url(\"https://e.com\") stated_by visibility public",
                "`stated_by` is missing its value",
            ),
            (
                "url(\"https://e.com\") date role intent",
                "`date` is missing its value",
            ),
            // attribute repeated
            (
                "url(\"https://e.com\") role intent role intent",
                "`role` is given more than once",
            ),
            (
                "url(\"https://e.com\") date 2026-01-01 visibility public date 2026-01-02",
                "`date` is given more than once",
            ),
            // unknown word after the call
            (
                "url(\"https://e.com\") lines 1..2",
                "unknown url attribute \"lines\"",
            ),
            (
                "url(\"https://e.com\") role intent hash \"0123456789abcdef\"",
                "unknown url attribute \"hash\"",
            ),
            (
                "url(\"https://e.com\") role intent extra",
                "unknown url attribute \"extra\"",
            ),
        ];
        for (declaration, expected) in cases {
            let diagnostic = url_diagnostic(&format!(
                "source ok = url(\"https://example.com\")\n\nsource bad = {declaration}\n"
            ));
            assert_eq!(diagnostic.line, 8, "{declaration}");
            assert!(
                diagnostic.message.starts_with("source `bad`: "),
                "{declaration}: {}",
                diagnostic.message
            );
            assert!(
                diagnostic.message.contains(expected),
                "{declaration}: {}",
                diagnostic.message
            );
            assert!(
                !diagnostic
                    .message
                    .contains("unsupported source declaration"),
                "{}",
                diagnostic.message
            );
        }
    }

    #[test]
    fn url_source_alias_is_unique_like_any_source_alias() {
        let diagnostic = url_diagnostic(
            "source s = url(\"https://example.com/a\")\nsource s = url(\"https://example.com/b\")\n",
        );
        assert_eq!(diagnostic.line, 7);
        assert_eq!(
            diagnostic.message,
            "duplicate source \"s\" (first at line 6)"
        );
    }

    #[test]
    fn hosts_lines_add_up_into_one_list_and_touch_no_url_source() {
        let doc = url_document(
            "hosts example.com, issues.example.org\nsource s = url(\"https://not-listed.example/a\")\nhosts chat.example.net\nhosts example.com,third.example\n",
        );
        assert_eq!(
            doc.hosts,
            [
                "example.com",
                "issues.example.org",
                "chat.example.net",
                "third.example"
            ]
        );
        // The URL host is not compared with the list: the source parses.
        assert!(doc.url_selector("s").is_some());
        assert_eq!(doc.signers, None);
    }

    #[test]
    fn hosts_with_an_empty_list_or_a_bad_entry_is_a_line_numbered_diagnostic() {
        let cases = [
            ("hosts", "got no host"),
            ("hosts   ", "got no host"),
            ("hosts ,", "empty entry"),
            ("hosts a.example,", "empty entry"),
            ("hosts a.example,,b.example", "empty entry"),
            (
                "hosts a.example b.example",
                "entry \"a.example b.example\" contains whitespace",
            ),
        ];
        for (line, expected) in cases {
            let diagnostic = url_diagnostic(&format!("hosts ok.example\n{line}\n"));
            assert_eq!(diagnostic.line, 7, "{line}");
            assert!(
                diagnostic.message.contains(expected),
                "{line}: {}",
                diagnostic.message
            );
        }
    }

    #[test]
    fn signers_path_is_stored_as_written_and_no_file_is_opened() {
        // The path names no file: parsing still succeeds.
        let doc = url_document("signers \"no/such dir/allowed_signers\"\n");
        assert_eq!(doc.signers.as_deref(), Some("no/such dir/allowed_signers"));
        assert!(doc.hosts.is_empty());
        assert!(doc.url_sources.is_empty());
    }

    #[test]
    fn signers_missing_unquoted_empty_or_repeated_is_a_line_numbered_diagnostic() {
        let cases = [
            (
                "signers",
                "expected `signers \"<path>\"` with a non-empty path, got \"\"",
            ),
            ("signers keys/allowed", "expected `signers \"<path>\"`"),
            ("signers \"\"", "expected `signers \"<path>\"`"),
            ("signers \"keys", "expected `signers \"<path>\"`"),
            ("signers \"a\" \"b\"", "expected `signers \"<path>\"`"),
        ];
        for (line, expected) in cases {
            let diagnostic = url_diagnostic(&format!("{line}\n"));
            assert_eq!(diagnostic.line, 6, "{line}");
            assert!(
                diagnostic.message.contains(expected),
                "{line}: {}",
                diagnostic.message
            );
        }

        let diagnostic = url_diagnostic("signers \"keys/a\"\n# comment\nsigners \"keys/b\"\n");
        assert_eq!(diagnostic.line, 8);
        assert_eq!(diagnostic.message, "duplicate signers (first at line 6)");
        assert_eq!(
            diagnostic.to_string(),
            "line 8: duplicate signers (first at line 6)"
        );
    }

    #[test]
    fn spec_without_url_hosts_or_signers_parses_as_before() {
        let markdown = "source note = markdown(\"docs/a.md\") lines 1..2";
        let openapi = "source api = openapi(\"openapi.yaml\")";
        let doc = url_document(&format!(
            "{markdown}\n{openapi}\nsource book = pdf(\"b.pdf\") page 3\nrequirement a\n  owner al\n  priority P0\n  source note\n{{\n  subject s.t\n  must x.y == 1\n}}\n"
        ));
        assert!(doc.url_sources.is_empty());
        assert!(doc.hosts.is_empty());
        assert_eq!(doc.signers, None);
        assert_eq!(doc.artifacts.len(), 3);
        assert_eq!(doc.segments.len(), 3);
        assert_eq!(doc.claims.len(), 1);
        let hash_of = |id: &str| {
            doc.artifacts
                .iter()
                .find(|a| a.id.as_str() == id)
                .map(|a| a.content_hash.clone())
                .expect("artifact")
        };
        assert_eq!(
            hash_of("artifact_note"),
            format!("decl:{:016x}", fnv1a64(markdown.as_bytes()))
        );
        assert_eq!(
            hash_of("artifact_api"),
            format!("decl:{:016x}", fnv1a64(openapi.as_bytes()))
        );
        assert_eq!(ReqSpecDocument::new("m").url_sources.len(), 0);
        assert!(ReqSpecDocument::new("m").hosts.is_empty());
        assert_eq!(ReqSpecDocument::new("m").signers, None);
    }

    #[test]
    fn other_source_kinds_keep_their_diagnostics_next_to_url() {
        let cases = [
            ("source x = ftp(\"a\")", "unsupported source declaration: ftp(\"a\")"),
            ("source x = urls(\"https://e.com\")", "unsupported source declaration: urls(\"https://e.com\")"),
            ("source x = markdown(\"a.md\")", "unsupported source declaration: markdown(\"a.md\")"),
            ("source x = pdf(\"a.pdf\")", "unsupported source declaration: pdf(\"a.pdf\")"),
            ("source x = openapi(a)", "unsupported source declaration: openapi(a)"),
            ("source x = code(\"a.rs\")", "unsupported source declaration: code(\"a.rs\")"),
            (
                "source x = code(\"a.rs\") hash \"h\" version abc",
                "source `x`: `version` value \"abc\" is not a u64",
            ),
            (
                "source x = markdown(\"a.md\") lines 1..2 hash \"XYZ\"",
                "source `x`: `hash` must be followed by 16 lowercase hex digits in double quotes, got \"\\\"XYZ\\\"\"",
            ),
            ("host example.com", "unexpected top-level statement: host example.com"),
            ("signer \"a\"", "unexpected top-level statement: signer \"a\""),
        ];
        for (line, expected) in cases {
            let diagnostic = url_diagnostic(&format!("{line}\n"));
            assert_eq!(diagnostic.line, 6, "{line}");
            assert_eq!(diagnostic.message, expected, "{line}");
        }
    }

    #[test]
    fn url_source_host_is_the_text_up_to_the_first_path_query_or_fragment() {
        assert_eq!(url_source_host("https://example.com"), Some("example.com"));
        assert_eq!(
            url_source_host("https://example.com/a/b"),
            Some("example.com")
        );
        assert_eq!(
            url_source_host("https://example.com?q=1"),
            Some("example.com")
        );
        assert_eq!(
            url_source_host("https://example.com#top"),
            Some("example.com")
        );
        assert_eq!(url_source_host("https://"), None);
        assert_eq!(url_source_host("https:///a"), None);
        assert_eq!(url_source_host("http://example.com"), None);
        assert_eq!(url_source_host("HTTPS://example.com"), None);
        assert_eq!(url_source_host("https://exa mple.com"), None);
    }

    // ---- issue #184: `extends "<module>"` ----

    const EXTENDS_BODY: &str = "person al {\n  email = \"al@example.com\"\n}\npriority P0 = 0\nsource note = url(\"https://example.com/issues/7\") visibility private\nrequirement a\n  owner al\n  priority P0\n  source note\n{\n  subject s.t\n  must x.y == 1\n}\n";

    #[test]
    fn extends_as_the_first_statement_names_the_module() {
        let spec = format!("# an overlay file\n\nextends \"shop\"\n{EXTENDS_BODY}");
        let doc = parse_reqspec(&spec).unwrap_or_else(|d| panic!("must parse: {d:?}"));
        assert_eq!(doc.extends.as_deref(), Some("shop"));
        assert_eq!(doc.module, "shop");
        assert_eq!(doc.claims.len(), 1);
        assert_eq!(doc.url_sources.len(), 1);

        // The statement alone is a spec of that module.
        let alone = parse_reqspec("extends \"shop\"\n").expect("extends alone parses");
        assert_eq!(alone.extends.as_deref(), Some("shop"));
        assert_eq!(alone.module, "shop");
    }

    #[test]
    fn a_spec_without_extends_parses_to_the_same_document() {
        let with_module = format!("module shop\n{EXTENDS_BODY}");
        let doc = parse_reqspec(&with_module).expect("must parse");
        assert_eq!(doc.extends, None);
        assert_eq!(doc.module, "shop");
        assert_eq!(ReqSpecDocument::new("m").extends, None);

        // Apart from `extends` itself the two documents are equal.
        let mut extended =
            parse_reqspec(&format!("extends \"shop\"\n{EXTENDS_BODY}")).expect("must parse");
        extended.extends = None;
        assert_eq!(extended, doc);
    }

    #[test]
    fn misplaced_or_malformed_extends_is_a_line_numbered_diagnostic() {
        let errors = |spec: &str| -> Vec<(usize, String)> {
            parse_reqspec(spec)
                .expect_err("the spec must not parse")
                .into_iter()
                .map(|d| (d.line, d.message))
                .collect()
        };
        // After another statement.
        assert_eq!(
            errors("module shop\nextends \"shop\"\n"),
            [(
                2,
                "`extends` must be the first statement of the spec".to_owned()
            )]
        );
        assert_eq!(
            errors("priority P0 = 0\n\nextends \"shop\"\n"),
            [
                (
                    3,
                    "`extends` must be the first statement of the spec".to_owned()
                ),
                (1, "missing `module <name>` declaration".to_owned()),
            ]
        );
        // Twice.
        assert_eq!(
            errors("extends \"shop\"\nextends \"shop\"\n"),
            [(2, "duplicate extends (first at line 1)".to_owned())]
        );
        // With `module` in the same file.
        assert_eq!(
            errors("extends \"shop\"\nmodule shop\n"),
            [(
                2,
                "`module` is not allowed in a spec that starts with `extends` (line 1)".to_owned()
            )]
        );
        // A missing, empty or unquoted name.
        for bad in [
            "extends",
            "extends shop",
            "extends \"\"",
            "extends \"shop",
            "extends \"a\" \"b\"",
        ] {
            assert_eq!(
                errors(&format!("{bad}\n")),
                [(1, format!("expected `extends \"<module>\"`, got: {bad}"))],
                "{bad}"
            );
        }
        // No longer the generic message.
        let messages = errors("module shop\nextends \"shop\"\n");
        assert!(messages
            .iter()
            .all(|(_, m)| !m.contains("unexpected top-level statement")));
    }

    // ---- issue #186: `intent <claim> source <alias>` ----

    /// `EXTENDS_BODY` plus a second source that claim `a` does not cite.
    fn intent_spec(tail: &str) -> String {
        format!(
            "extends \"shop\"\n{EXTENDS_BODY}source memo = url(\"https://example.com/issues/8\") visibility private\n{tail}"
        )
    }

    fn intent_errors(spec: &str) -> Vec<(usize, String)> {
        parse_reqspec(spec)
            .expect_err("the spec must not parse")
            .into_iter()
            .map(|d| (d.line, d.message))
            .collect()
    }

    #[test]
    fn intent_adds_a_source_to_the_named_claim_without_restating_it() {
        let plain = parse_reqspec(&intent_spec("")).expect("must parse");
        let doc = parse_reqspec(&intent_spec("intent a source memo\n"))
            .unwrap_or_else(|d| panic!("must parse: {d:?}"));
        assert_eq!(doc.claims.len(), 1);
        let spans: Vec<&str> = doc.claims[0]
            .source_spans
            .iter()
            .map(|span| span.artifact_id.as_str())
            .collect();
        assert_eq!(spans, ["artifact_note", "artifact_memo"]);
        for assertion in &doc.claims[0].assertions {
            assert!(assertion
                .source_spans
                .iter()
                .any(|span| span.artifact_id.as_str() == "artifact_memo"));
        }
        // Nothing else of the claim, and nothing else of the document, moved.
        let mut stripped = doc.clone();
        stripped.claims[0].source_spans.pop();
        for assertion in &mut stripped.claims[0].assertions {
            assertion.source_spans.pop();
        }
        assert_eq!(stripped, plain);

        // The statement may stand before the claim and the source.
        let early = format!(
            "extends \"shop\"\nintent a source memo\n{EXTENDS_BODY}source memo = url(\"https://example.com/issues/8\")\n"
        );
        let doc = parse_reqspec(&early).unwrap_or_else(|d| panic!("must parse: {d:?}"));
        assert_eq!(doc.claims[0].source_spans.len(), 2);
    }

    #[test]
    fn a_spec_with_no_intent_statement_parses_to_the_same_document() {
        // The claims of a spec that starts with `extends` are scoped to the
        // module it names, with or without a source.
        let body = "person al {\n  email = \"al@example.com\"\n}\npriority P0 = 0\nrequirement a\n  owner al\n  priority P0\n  status proposed\n{\n  subject s.t\n  must x.y == 1\n}\n";
        let with_module = parse_reqspec(&format!("module shop\n{body}")).expect("must parse");
        let mut extended = parse_reqspec(&format!("extends \"shop\"\n{body}")).expect("must parse");
        extended.extends = None;
        assert_eq!(extended, with_module);
        assert_eq!(with_module.claims[0].source_spans.len(), 0);
    }

    #[test]
    fn intent_outside_an_extends_spec_is_a_line_numbered_diagnostic() {
        let spec = format!("module shop\n{EXTENDS_BODY}intent a source note\n");
        assert_eq!(
            intent_errors(&spec),
            [(
                15,
                "`intent` is allowed only in a spec that starts with `extends`".to_owned()
            )]
        );
    }

    #[test]
    fn intent_with_an_unknown_claim_or_source_is_a_line_numbered_diagnostic() {
        assert_eq!(
            intent_errors(&intent_spec("intent ghost source memo\n")),
            [(16, "intent: unknown claim \"ghost\"".to_owned())]
        );
        assert_eq!(
            intent_errors(&intent_spec("intent a source ghost\n")),
            [(16, "intent: unknown source alias \"ghost\"".to_owned())]
        );
        assert_eq!(
            intent_errors(&intent_spec("\nintent ghost source nobody\n")),
            [
                (17, "intent: unknown claim \"ghost\"".to_owned()),
                (17, "intent: unknown source alias \"nobody\"".to_owned()),
            ]
        );
    }

    #[test]
    fn intent_with_missing_or_extra_words_is_a_line_numbered_diagnostic() {
        for bad in [
            "intent",
            "intent a",
            "intent a source",
            "intent a memo",
            "intent a sources memo",
            "intent a source memo extra",
        ] {
            assert_eq!(
                intent_errors(&intent_spec(&format!("{bad}\n"))),
                [(
                    16,
                    format!("expected `intent <claim> source <alias>`, got: {bad}")
                )],
                "{bad}"
            );
        }
    }

    #[test]
    fn intent_repeated_for_the_same_claim_and_alias_is_a_line_numbered_diagnostic() {
        assert_eq!(
            intent_errors(&intent_spec(
                "intent a source memo\n\nintent a source memo\n"
            )),
            [(
                18,
                "duplicate intent \"a\" source \"memo\" (first at line 16)".to_owned()
            )]
        );
        // The source of the claim header is cited already.
        assert_eq!(
            intent_errors(&intent_spec("intent a source note\n")),
            [(
                16,
                "intent: claim \"a\" already cites source \"note\"".to_owned()
            )]
        );
    }

    /// A spec for the claim header tests (issue #219): `person alice` on
    /// line 2, the sources `note` and `brand` on lines 6 and 7, then one
    /// claim whose `requirement twosrc` line is line 8 and whose header
    /// lines are `header`, so the first header line is line 9.
    fn claim_header_spec(header: &[&str]) -> String {
        let mut spec = String::from(
            "module m\nperson alice {\n  email = \"alice@example.com\"\n}\npriority P1 = 1\n\
             source note = markdown(\"docs/note.md\") lines 1..2\n\
             source brand = markdown(\"docs/brand.md\") lines 1..2\n\
             requirement twosrc\n",
        );
        for line in header {
            spec.push_str("  ");
            spec.push_str(line);
            spec.push('\n');
        }
        spec.push_str("{\n  subject api\n  must api.checkout.required contains \"cart_id\"\n}\n");
        spec
    }

    fn claim_header_errors(header: &[&str]) -> Vec<(usize, String)> {
        intent_errors(&claim_header_spec(header))
    }

    #[test]
    fn claim_header_repeated_owner_is_an_error_on_the_line_of_the_repeat() {
        assert_eq!(
            claim_header_errors(&["owner alice", "priority P1", "source note", "owner alice"]),
            [(
                12,
                "duplicate owner in claim header (first at line 9)".to_owned()
            )]
        );
    }

    #[test]
    fn claim_header_repeated_priority_is_an_error_on_the_line_of_the_repeat() {
        assert_eq!(
            claim_header_errors(&["owner alice", "priority P1", "priority P1", "source note"]),
            [(
                11,
                "duplicate priority in claim header (first at line 10)".to_owned()
            )]
        );
    }

    #[test]
    fn claim_header_repeated_source_is_an_error_on_the_line_of_the_repeat() {
        // Repro 1 of the issue: both sources are declared, and the second
        // line used to replace the first without a word.
        assert_eq!(
            claim_header_errors(&["owner alice", "priority P1", "source note", "source brand"]),
            [(
                12,
                "duplicate source in claim header (first at line 11)".to_owned()
            )]
        );
    }

    #[test]
    fn claim_header_repeated_status_is_an_error_on_the_line_of_the_repeat() {
        assert_eq!(
            claim_header_errors(&[
                "status accepted",
                "owner alice",
                "priority P1",
                "source note",
                "status waived",
            ]),
            [(
                13,
                "duplicate status in claim header (first at line 9)".to_owned()
            )]
        );
    }

    #[test]
    fn claim_header_repeat_after_an_unknown_first_alias_is_still_the_duplicate() {
        // Repro 2 of the issue: the first line names no declared source. The
        // repeat is reported, and the first value is the one that is kept
        // and checked: the later `source note` does not hide it.
        let errors = claim_header_errors(&[
            "owner alice",
            "priority P1",
            "source nowhere",
            "source note",
        ]);
        assert_eq!(
            errors[0],
            (
                12,
                "duplicate source in claim header (first at line 11)".to_owned()
            )
        );
        assert!(
            errors[1..]
                .iter()
                .any(|(_, message)| message.contains("nowhere")),
            "{errors:?}"
        );
        assert!(
            errors
                .iter()
                .all(|(_, message)| !message.contains("\"note\"")),
            "{errors:?}"
        );

        // Repro 3: `owner alice` then `owner ghost`. The duplicate is the
        // only error: the first owner is kept, so `ghost` is never looked up.
        assert_eq!(
            claim_header_errors(&["owner alice", "owner ghost", "priority P1", "source note"]),
            [(
                10,
                "duplicate owner in claim header (first at line 9)".to_owned()
            )]
        );
    }

    #[test]
    fn claim_header_third_line_of_a_field_names_the_first_line_again() {
        assert_eq!(
            claim_header_errors(&[
                "owner alice",
                "priority P1",
                "source note",
                "source brand",
                "source note",
            ]),
            [
                (
                    12,
                    "duplicate source in claim header (first at line 11)".to_owned()
                ),
                (
                    13,
                    "duplicate source in claim header (first at line 11)".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn claim_header_rule_is_per_claim_and_single_lines_parse_as_before() {
        let one = claim_header_spec(&["owner alice", "priority P1", "source note"]);
        let doc = parse_reqspec(&one).unwrap_or_else(|d| panic!("must parse: {d:?}"));
        assert_eq!(doc.claims.len(), 1);
        let spans: Vec<&str> = doc.claims[0]
            .source_spans
            .iter()
            .map(|span| span.artifact_id.as_str())
            .collect();
        assert_eq!(spans, ["artifact_note"]);

        // A second claim carries its own owner, priority, source and status.
        let two = format!(
            "{one}requirement other\n  owner alice\n  priority P1\n  source brand\n  \
             status accepted\n{{\n  subject api\n  must api.cart.required contains \"sku\"\n}}\n"
        );
        let doc = parse_reqspec(&two).unwrap_or_else(|d| panic!("must parse: {d:?}"));
        assert_eq!(doc.claims.len(), 2);
        let spans: Vec<&str> = doc.claims[1]
            .source_spans
            .iter()
            .map(|span| span.artifact_id.as_str())
            .collect();
        assert_eq!(spans, ["artifact_brand"]);
    }

    #[test]
    fn claim_header_duplicate_is_not_read_as_a_declaration_duplicate() {
        for field in CLAIM_HEADER_FIELDS {
            let message = duplicate_claim_header_field_message(field, 9);
            assert_eq!(
                message,
                format!("duplicate {field} in claim header (first at line 9)")
            );
            assert_eq!(duplicate_declaration(&message), None, "{message}");
            assert_eq!(duplicate_claim_header_field(&message), Some((field, 9)));
        }
        for other in [
            "duplicate source \"a\" (first at line 3)",
            "duplicate signers (first at line 2)",
            "duplicate label in claim header (first at line 2)",
            "duplicate source in claim header (first at line x)",
        ] {
            assert_eq!(duplicate_claim_header_field(other), None, "{other}");
        }
        let errors =
            claim_header_errors(&["owner alice", "priority P1", "source note", "source brand"]);
        for (_, message) in &errors {
            assert_eq!(duplicate_declaration(message), None, "{message}");
        }
    }

    #[test]
    fn duplicate_declaration_reads_the_duplicate_diagnostic_back() {
        let errors = intent_errors(
            "module m\npriority P0 = 0\nsource a = url(\"https://e.com/1\")\nsource a = url(\"https://e.com/2\")\npriority P0 = 0\n",
        );
        let parts: Vec<_> = errors
            .iter()
            .map(|(_, message)| duplicate_declaration(message).expect("a duplicate"))
            .collect();
        assert_eq!(
            parts,
            [
                DuplicateDeclaration {
                    kind: "source",
                    quoted_id: "\"a\"",
                    first_line: 3,
                    detail: "",
                },
                DuplicateDeclaration {
                    kind: "priority",
                    quoted_id: "\"P0\"",
                    first_line: 2,
                    detail: "",
                },
            ]
        );
        for other in [
            "duplicate module declaration",
            "duplicate signers (first at line 2)",
            "duplicate intent \"a\" source \"b\" (first at line 2)",
            "unexpected top-level statement: x",
        ] {
            assert_eq!(duplicate_declaration(other), None, "{other}");
        }
    }

    #[test]
    fn claim_header_name_gives_the_keyword_before_the_name() {
        assert_eq!(
            claim_header_name("requirement a"),
            Some(("requirement", "a"))
        );
        assert_eq!(claim_header_name("soft policy b"), Some(("policy", "b")));
        assert_eq!(claim_header_name("regulatory c"), Some(("regulatory", "c")));
        assert_eq!(
            claim_header_name("api requirement d"),
            Some(("requirement", "d"))
        );
        assert_eq!(claim_header_name("source x"), None);
        assert_eq!(claim_header_name("# requirement a"), None);
        assert_eq!(claim_header_name("requirement"), None);
    }

    // ---------------------------------------------------------------------
    // ADR-0029 (issue #217): `term`, `attr` and `enum` declarations, and the
    // enum value check.
    // ---------------------------------------------------------------------

    /// People, a priority and a source; line 9 is the last line.
    const GLOSSARY_HEAD: &str = "\
module shop
person omar {
  email = \"omar@example.com\"
}
priority P1 = 1
source note = markdown(\"docs/shop.md\") lines 1..3
";

    /// A claim under `forall o : shop.Order` with one `o.state` line; the
    /// assertion is on the line after `forall`.
    fn order_claim(assertion: &str) -> String {
        format!(
            "requirement order_state\n  owner omar\n  priority P1\n  source note\n{{\n  forall o : shop.Order\n  {assertion}\n}}\n"
        )
    }

    const ORDER_GLOSSARY: &str = "\
enum OrderState = placed, paid, shipped, delivered, cancelled
term Order owner omar \"A customer's request to buy the items of one cart.\"
  attr state : OrderState
  attr total_cents : Integer
";

    /// `(line, message)` of every diagnostic of a spec that must not parse.
    fn glossary_errors(spec: &str) -> Vec<(usize, String)> {
        parse_reqspec(spec)
            .expect_err("the spec must not parse")
            .into_iter()
            .map(|d| (d.line, d.message))
            .collect()
    }

    fn one_error(line: usize, message: &str) -> Vec<(usize, String)> {
        vec![(line, message.to_owned())]
    }

    /// A spec of seven lines that ends in a term block: `term Cart` on
    /// line 7, its attribute on line 8.
    const CART: &str = "term Cart owner omar \"The items.\"\n  attr size : Integer\n";

    /// `(line, message)` of every diagnostic of `text`, read as the texts
    /// that end at the lines `layers`.
    fn layer_errors(text: &str, layers: &[usize]) -> Vec<(usize, String)> {
        parse_reqspec_layers(text, layers)
            .expect_err("the text must not parse")
            .into_iter()
            .map(|d| (d.line, d.message))
            .collect()
    }

    #[test]
    fn a_later_text_that_repeats_a_term_header_adds_its_attr_lines() {
        let text = format!(
            "{GLOSSARY_HEAD}{CART}term Cart owner omar \"The items.\"\n  attr total : Integer\n  attr open : Bool\n"
        );
        let doc = parse_reqspec_layers(&text, &[8]).expect("an extension parses");
        assert_eq!(doc.terms.len(), 1);
        let names: Vec<&str> = doc.terms[0]
            .attributes
            .iter()
            .map(|attr| attr.name.as_str())
            .collect();
        assert_eq!(names, ["size", "total", "open"]);
        let block = |line, last_line, declared_line| TermBlock {
            name: "Cart".to_owned(),
            owner: "omar".to_owned(),
            definition: "The items.".to_owned(),
            line,
            last_line,
            declared_line,
        };
        assert_eq!(doc.term_blocks, [block(7, 8, 7), block(9, 11, 7)]);
        assert!(!doc.term_blocks[0].is_extension());
        assert!(doc.term_blocks[1].is_extension());
        // A third text extends the term again, and sees every attribute.
        let more = format!("{text}term Cart owner omar \"The items.\"\n  attr paid : Bool\n");
        let doc = parse_reqspec_layers(&more, &[8, 11]).expect("two extensions parse");
        assert_eq!(doc.terms[0].attributes.len(), 4);
        assert_eq!(
            layer_errors(
                &format!("{text}term Cart owner omar \"The items.\"\n  attr open : Bool\n"),
                &[8, 11]
            ),
            one_error(
                13,
                "duplicate attribute \"open\" of term \"Cart\" (first at line 11)"
            )
        );
    }

    #[test]
    fn a_file_refuses_a_second_block_of_a_term_also_with_an_equal_header() {
        // One text: the rule of every declaration id, whatever the second
        // header says.
        for second in [
            "term Cart owner omar \"The items.\"\n  attr total : Integer\n",
            "term Cart owner omar \"Other.\"\n",
        ] {
            let text = format!("{GLOSSARY_HEAD}{CART}{second}");
            assert_eq!(
                glossary_errors(&text),
                one_error(9, "duplicate term \"Cart\" (first at line 7)")
            );
            // Both blocks in the later text: the same rule there.
            assert_eq!(
                layer_errors(&text, &[6]),
                one_error(9, "duplicate term \"Cart\" (first at line 7)")
            );
        }
        // Two extension blocks of one term in one later text: the second
        // names the first block of that text.
        let twice = format!(
            "{GLOSSARY_HEAD}{CART}term Cart owner omar \"The items.\"\n  attr a : Bool\nterm Cart owner omar \"The items.\"\n  attr b : Bool\n"
        );
        assert_eq!(
            layer_errors(&twice, &[8]),
            one_error(11, "duplicate term \"Cart\" (first at line 9)")
        );
        assert_eq!(term_blocks(&twice).len(), 1);
    }

    #[test]
    fn a_repeated_term_header_that_differs_or_adds_nothing_is_refused() {
        let head =
            format!("{GLOSSARY_HEAD}{CART}person pia {{\n  email = \"pia@example.com\"\n}}\n");
        for (second, detail) in [
            ("term Cart owner pia \"The items.\"", ": the owner differs"),
            (
                "term Cart owner omar \"The items\"",
                ": the definition differs",
            ),
            (
                "term Cart owner pia \"Items.\"",
                ": the owner and the definition differ",
            ),
        ] {
            let message = format!("duplicate term \"Cart\" (first at line 7){detail}");
            // The `attr` lines of a refused header give no further error.
            assert_eq!(
                layer_errors(&format!("{head}{second}\n  attr size : Integer\n"), &[11]),
                one_error(12, &message)
            );
            let read = duplicate_declaration(&message).expect("a duplicate");
            assert_eq!(
                (read.kind, read.first_line, read.detail),
                ("term", 7, detail)
            );
        }
        let message =
            "duplicate term \"Cart\" (first at line 7): the header is repeated without an `attr` line";
        assert_eq!(
            layer_errors(
                &format!("{head}term Cart owner omar \"The items.\"\n"),
                &[11]
            ),
            one_error(12, message)
        );
        assert!(duplicate_declaration(message).is_some());
        // Only these texts may follow the bracket.
        assert_eq!(
            duplicate_declaration("duplicate term \"Cart\" (first at line 7): other"),
            None
        );
        assert_eq!(
            duplicate_declaration("duplicate source \"a\" (first at line 7): the owner differs"),
            None
        );
    }

    #[test]
    fn an_extension_refuses_an_attribute_the_term_has_and_checks_its_types() {
        let text = format!(
            "{GLOSSARY_HEAD}{CART}term Cart owner omar \"The items.\"\n  attr size : Integer\n  attr total : Integer\n  attr total : Bool\n  attr state : CartState\n"
        );
        let errors = layer_errors(&text, &[8]);
        assert_eq!(
            errors,
            [
                (
                    10,
                    "duplicate attribute \"size\" of term \"Cart\" (first at line 8)".to_owned()
                ),
                (
                    12,
                    "duplicate attribute \"total\" of term \"Cart\" (first at line 11)".to_owned()
                ),
                (
                    13,
                    "unknown type \"CartState\" of attr \"state\" in term \"Cart\" (expected Bool, Integer, Float, String, List, Map or a declared enum)".to_owned()
                ),
            ]
        );
        assert_eq!(
            duplicate_term_attribute(&errors[0].1),
            Some(("duplicate attribute \"size\" of term \"Cart\"", 8))
        );
        assert_eq!(duplicate_term_attribute(&errors[2].1), None);
        assert_eq!(
            duplicate_term_attribute("duplicate attr \"a\" in term \"T\" (first at line 2)"),
            None
        );
        assert_eq!(duplicate_declaration(&errors[0].1), None);
        // In a declaration the wording of ADR-0029 stays.
        assert_eq!(
            glossary_errors(&format!("{GLOSSARY_HEAD}{CART}  attr size : Bool\n")),
            one_error(
                9,
                "duplicate attr \"size\" in term \"Cart\" (first at line 8)"
            )
        );
    }

    #[test]
    fn the_attr_lines_of_a_term_end_where_its_text_ends() {
        // The spec ends in a term block and the later text starts with an
        // `attr` line: it is not a line of that term.
        for later in [
            "attr sneaky : Integer\n",
            "\n# a comment\n  attr sneaky : Integer\n",
        ] {
            let text = format!("{GLOSSARY_HEAD}{CART}{later}");
            let line = text.lines().count();
            assert_eq!(
                layer_errors(&text, &[8]),
                one_error(line, "`attr` line outside a term")
            );
            // As one text the same lines are one block.
            let doc = parse_reqspec(&text).expect("one text");
            assert_eq!(doc.terms[0].attributes.len(), 2);
        }
        // The same at the end of a second text, before a third.
        let text = format!(
            "{GLOSSARY_HEAD}{CART}term Cart owner omar \"The items.\"\n  attr a : Bool\n  attr b : Bool\n"
        );
        assert_eq!(
            layer_errors(&text, &[8, 10]),
            one_error(11, "`attr` line outside a term")
        );
        // A term whose own line is in error ends there too.
        assert_eq!(
            layer_errors(
                &format!("{GLOSSARY_HEAD}term Cart\n  attr a : Bool\n"),
                &[7]
            ),
            [
                (7, TERM_SHAPE.to_owned()),
                (8, "`attr` line outside a term".to_owned())
            ]
        );
    }

    #[test]
    fn term_blocks_reads_the_blocks_of_a_text_that_is_no_spec() {
        // A fragment: no module, an owner nobody declares, a broken line.
        let fragment = "# new\nterm Cart owner omar \"The items.\"\n\n  attr size : Integer\n  # in cents\n  attr total : Integer\nrequirement r\n  owner nobody\n{\n  must x.term == 1\n}\nterm Broken\n  attr a : Bool\nterm Wish owner pia \"A wish.\"\n";
        let blocks = term_blocks(fragment);
        let found: Vec<(&str, &str, usize, usize)> = blocks
            .iter()
            .map(|b| (b.name.as_str(), b.owner.as_str(), b.line, b.last_line))
            .collect();
        assert_eq!(found, [("Cart", "omar", 2, 6), ("Wish", "pia", 14, 14)]);
        assert!(blocks.iter().all(|block| !block.is_extension()));
        // With a format marker the lines are those of the file.
        let marked = format!("reqspec 1\n{fragment}");
        assert_eq!(term_blocks(&marked)[0].line, 3);
        assert!(term_blocks("module m\n").is_empty());
        // A spec with no `term` line has no block, and parses as before.
        let doc = parse_reqspec(GLOSSARY_HEAD).expect("parses");
        assert!(doc.term_blocks.is_empty());
        assert_eq!(parse_reqspec_layers(GLOSSARY_HEAD, &[3]).as_ref(), Ok(&doc));
    }

    #[test]
    fn term_without_attr_lines_is_parsed() {
        let doc = parse_reqspec(&format!(
            "{GLOSSARY_HEAD}term Cart owner omar \"The items a customer has chosen.\"\n"
        ))
        .unwrap();
        assert_eq!(
            doc.terms,
            [TermDeclaration {
                name: "Cart".to_owned(),
                owner: "omar".to_owned(),
                definition: "The items a customer has chosen.".to_owned(),
                attributes: Vec::new(),
            }]
        );
        assert!(doc.enums.is_empty());
    }

    #[test]
    fn term_with_attr_lines_keeps_names_types_and_allowed_values_in_order() {
        let doc = parse_reqspec(&format!(
            "{GLOSSARY_HEAD}term Order owner omar \"A request to buy.\"\n  attr total_cents : Integer\n\n  # a comment between two attr lines\n  attr currency : String in \"EUR\", USD, \"a, b\"\n  attr rate : Float in 1, 2.5\n  attr gift : Bool in true\n  attr tags : List\n  attr shipping.meta : Map\nterm Cart owner omar \"Chosen items.\"\n"
        ))
        .unwrap();
        assert_eq!(doc.terms.len(), 2);
        let order = &doc.terms[0];
        assert_eq!(order.name, "Order");
        let attr = |name: &str, ty: AttributeType, allowed: Vec<Value>| TermAttribute {
            name: name.to_owned(),
            ty,
            allowed_written: allowed.iter().map(shown_value).collect(),
            allowed,
        };
        let text = |s: &str| Value::String(s.to_owned());
        assert_eq!(
            order.attributes,
            [
                attr("total_cents", AttributeType::Integer, vec![]),
                attr(
                    "currency",
                    AttributeType::String,
                    vec![text("EUR"), text("USD"), text("a, b")]
                ),
                attr(
                    "rate",
                    AttributeType::Float,
                    vec![Value::Float(1.0), Value::Float(2.5)]
                ),
                attr("gift", AttributeType::Bool, vec![Value::Bool(true)]),
                attr("tags", AttributeType::List, vec![]),
                attr("shipping.meta", AttributeType::Map, vec![]),
            ]
        );
        assert!(doc.terms[1].attributes.is_empty());
    }

    #[test]
    fn enum_keeps_its_values_in_the_written_order() {
        let doc = parse_reqspec(&format!(
            "{GLOSSARY_HEAD}enum OrderState = placed, paid,shipped ,  delivered, cancelled\nenum Size = x-large, design_ui.Size.s\n"
        ))
        .unwrap();
        assert_eq!(
            doc.enums,
            [
                EnumDeclaration {
                    name: "OrderState".to_owned(),
                    values: ["placed", "paid", "shipped", "delivered", "cancelled"]
                        .map(str::to_owned)
                        .to_vec(),
                },
                EnumDeclaration {
                    name: "Size".to_owned(),
                    values: vec!["x-large".to_owned(), "design_ui.Size.s".to_owned()],
                },
            ]
        );
        assert!(doc.terms.is_empty());
    }

    #[test]
    fn enum_is_an_attribute_type_also_when_declared_after_the_term() {
        let doc = parse_reqspec(&format!(
            "{GLOSSARY_HEAD}term Order owner omar \"A request to buy.\"\n  attr state : OrderState in paid, shipped\nenum OrderState = placed, paid, shipped\n"
        ))
        .unwrap();
        let state = &doc.terms[0].attributes[0];
        assert_eq!(state.ty, AttributeType::Enum("OrderState".to_owned()));
        assert_eq!(state.ty.name(), "OrderState");
        assert_eq!(
            state.allowed,
            [
                Value::String("paid".to_owned()),
                Value::String("shipped".to_owned())
            ]
        );
    }

    #[test]
    fn term_owner_may_be_declared_after_the_term() {
        let doc = parse_reqspec(
            "module shop\nterm Cart owner late \"Chosen items.\"\nperson late {\n  email = \"late@example.com\"\n}\n",
        )
        .unwrap();
        assert_eq!(doc.terms[0].owner, "late");
    }

    #[test]
    fn term_owner_that_is_no_declared_person_is_an_error_on_the_term_line() {
        let spec = format!("{GLOSSARY_HEAD}\n# comment\nterm Cart owner nobody \"Chosen items.\"\n  attr size : Integer\n");
        assert_eq!(
            glossary_errors(&spec),
            one_error(9, "unknown owner alias \"nobody\" of term \"Cart\"")
        );
        // A source alias is not a person alias.
        let spec = format!("{GLOSSARY_HEAD}term Cart owner note \"Chosen items.\"\n");
        assert_eq!(
            glossary_errors(&spec),
            one_error(7, "unknown owner alias \"note\" of term \"Cart\"")
        );
    }

    #[test]
    fn duplicate_term_name_is_an_error_and_the_first_term_is_kept() {
        let spec = format!(
            "{GLOSSARY_HEAD}term Cart owner omar \"First.\"\n  attr size : Integer\nterm Cart owner nobody \"Second.\"\n  attr other : Unknown\nrequirement r\n  owner omar\n  priority P1\n  source note\n{{\n  must shop.x == 1\n}}\n"
        );
        // One diagnostic: the body of the repeat is read and not reported.
        assert_eq!(
            glossary_errors(&spec),
            one_error(9, "duplicate term \"Cart\" (first at line 7)")
        );
        assert_eq!(
            duplicate_declaration("duplicate term \"Cart\" (first at line 7)"),
            Some(DuplicateDeclaration {
                kind: "term",
                quoted_id: "\"Cart\"",
                first_line: 7,
                detail: "",
            })
        );
    }

    #[test]
    fn duplicate_enum_name_is_an_error_and_the_first_enum_is_kept() {
        let spec = format!(
            "{GLOSSARY_HEAD}enum S = a, b\nenum S = c\nterm T owner omar \"A thing.\"\n  attr s : S\n{}",
            "requirement r\n  owner omar\n  priority P1\n  source note\n{\n  forall t : T\n  must t.s == a\n  must t.s == c\n}\n"
        );
        // `c` is a value of the refused repeat only: the first enum is bound.
        assert_eq!(
            glossary_errors(&spec),
            vec![
                (8, "duplicate enum \"S\" (first at line 7)".to_owned()),
                (
                    18,
                    "value \"c\" of attribute \"T.s\" is not in enum \"S\" (allowed: a, b)"
                        .to_owned()
                ),
            ]
        );
        assert_eq!(
            duplicate_declaration("duplicate enum \"S\" (first at line 7)"),
            Some(DuplicateDeclaration {
                kind: "enum",
                quoted_id: "\"S\"",
                first_line: 7,
                detail: "",
            })
        );
        assert_eq!(
            duplicate_declaration("duplicate attr \"a\" in term \"T\" (first at line 2)"),
            None
        );
        assert_eq!(
            duplicate_declaration("duplicate value \"a\" in enum \"S\""),
            None
        );
    }

    #[test]
    fn term_and_enum_may_share_a_name() {
        let doc = parse_reqspec(&format!(
            "{GLOSSARY_HEAD}enum State = on, off\nterm State owner omar \"What a switch is in.\"\n  attr value : State\n"
        ))
        .unwrap();
        assert_eq!((doc.terms.len(), doc.enums.len()), (1, 1));
    }

    #[test]
    fn enum_line_errors_carry_the_line_of_the_enum() {
        for (line, message) in [
            ("enum X =", "enum \"X\" has no value"),
            ("enum X = a,, b", "empty value in enum \"X\""),
            ("enum X = a, b,", "empty value in enum \"X\""),
            ("enum X = a, b, a", "duplicate value \"a\" in enum \"X\""),
            (
                "enum X = a, 42",
                "invalid value \"42\" in enum \"X\" (a value is a word that starts with a letter or \"_\" and is not a number, true or false)",
            ),
            (
                "enum X = true",
                "invalid value \"true\" in enum \"X\" (a value is a word that starts with a letter or \"_\" and is not a number, true or false)",
            ),
            (
                "enum X = \"a b\"",
                "invalid value \"\\\"a b\\\"\" in enum \"X\" (a value is a word that starts with a letter or \"_\" and is not a number, true or false)",
            ),
            ("enum X", ENUM_SHAPE),
            ("enum", ENUM_SHAPE),
            ("enum = a", ENUM_SHAPE),
            ("enum shop.X = a", ENUM_SHAPE),
            (
                "enum String = a",
                "enum name \"String\" is the name of a value kind",
            ),
        ] {
            let spec = format!("{GLOSSARY_HEAD}\n{line}\n");
            assert_eq!(glossary_errors(&spec), one_error(8, message), "{line}");
        }
    }

    #[test]
    fn term_line_errors_carry_the_line_of_the_term() {
        for (line, message) in [
            ("term", TERM_SHAPE),
            ("term owner omar \"A thing.\"", TERM_SHAPE),
            ("term 9lives owner omar \"A thing.\"", TERM_SHAPE),
            ("term Cart omar \"A thing.\"", TERM_SHAPE),
            ("term Cart owner", TERM_SHAPE),
            ("term Cart owner \"A thing.\"", TERM_SHAPE),
            ("term Cart owner omar \"A thing.\" extra", TERM_SHAPE),
            (
                "term Cart owner omar",
                "term \"Cart\" has no quoted definition",
            ),
            (
                "term Cart owner omar A thing.",
                "term \"Cart\" has no quoted definition",
            ),
            (
                "term Cart owner omar \"A thing.",
                "term \"Cart\" has no quoted definition",
            ),
            (
                "term Cart owner omar \"\"",
                "term \"Cart\" has an empty definition",
            ),
            (
                "term Cart owner omar \"  \"",
                "term \"Cart\" has an empty definition",
            ),
        ] {
            // The attr line of a term in error is read, not reported.
            let spec = format!("{GLOSSARY_HEAD}{line}\n  attr size : Integer\n");
            assert_eq!(glossary_errors(&spec), one_error(7, message), "{line}");
        }
    }

    #[test]
    fn attr_line_errors_carry_the_line_of_the_attr() {
        let unknown = "unknown type \"Colour\" of attr \"a\" in term \"T\" (expected Bool, Integer, Float, String, List, Map or a declared enum)";
        for (line, message) in [
            ("attr a", ATTR_SHAPE),
            ("attr a String", ATTR_SHAPE),
            ("attr : String", ATTR_SHAPE),
            ("attr a :", ATTR_SHAPE),
            ("attr a b : String", ATTR_SHAPE),
            ("attr a : String of x", ATTR_SHAPE),
            ("attr a : String x, y", ATTR_SHAPE),
            ("attr first : Bool", "duplicate attr \"first\" in term \"T\" (first at line 8)"),
            ("attr a : Colour", unknown),
            ("attr a : string", "unknown type \"string\" of attr \"a\" in term \"T\" (expected Bool, Integer, Float, String, List, Map or a declared enum)"),
            ("attr a : String in", "attr \"a\" in term \"T\": empty allowed value"),
            ("attr a : String in x,, y", "attr \"a\" in term \"T\": empty allowed value"),
            ("attr a : String in x, \"x\"", "attr \"a\" in term \"T\": duplicate allowed value \"x\""),
            ("attr a : Integer in 1, two", "attr \"a\" in term \"T\": allowed value \"two\" is not of type Integer"),
            ("attr a : String in 42", "attr \"a\" in term \"T\": allowed value \"42\" is not of type String"),
            ("attr a : Bool in yes", "attr \"a\" in term \"T\": allowed value \"yes\" is not of type Bool"),
            ("attr a : List in x", "attr \"a\" in term \"T\": type List takes no allowed values"),
            ("attr a : Map in x", "attr \"a\" in term \"T\": type Map takes no allowed values"),
            ("attr a : Kind in a, z", "attr \"a\" in term \"T\": allowed value \"z\" is not in enum \"Kind\""),
            ("attr a : Kind in 1", "attr \"a\" in term \"T\": allowed value \"1\" is not in enum \"Kind\""),
        ] {
            let spec = format!(
                "{GLOSSARY_HEAD}term T owner omar \"A thing.\"\n  attr first : String\n  {line}\nenum Kind = a, b\n"
            );
            assert_eq!(glossary_errors(&spec), one_error(9, message), "{line}");
        }
    }

    #[test]
    fn attr_line_outside_a_term_is_an_error() {
        let spec = format!(
            "{GLOSSARY_HEAD}attr a : String\nterm T owner omar \"A thing.\"\n  attr b : String\npriority P2 = 2\nattr c : String\n"
        );
        assert_eq!(
            glossary_errors(&spec),
            vec![
                (7, "`attr` line outside a term".to_owned()),
                (11, "`attr` line outside a term".to_owned()),
            ]
        );
    }

    #[test]
    fn attr_of_an_enum_in_error_is_not_an_unknown_type_as_well() {
        let spec = format!(
            "{GLOSSARY_HEAD}enum Kind =\nterm T owner omar \"A thing.\"\n  attr a : Kind\n"
        );
        assert_eq!(
            glossary_errors(&spec),
            one_error(7, "enum \"Kind\" has no value")
        );
    }

    #[test]
    fn value_outside_the_enum_with_a_close_value_is_an_error_with_did_you_mean() {
        for (assertion, written) in [
            ("must o.state == shiped", "shiped"),
            ("must o.state == \"shiped\"", "shiped"),
            ("must o.state != shiped", "shiped"),
            ("must_not o.state == Shipped", "Shipped"),
            ("should o.state == shippe", "shippe"),
            ("may o.state == shippedd", "shippedd"),
        ] {
            let spec = format!("{GLOSSARY_HEAD}{ORDER_GLOSSARY}{}", order_claim(assertion));
            assert_eq!(
                glossary_errors(&spec),
                one_error(
                    17,
                    &format!(
                        "value {written:?} of attribute \"Order.state\" is not in enum \"OrderState\"; did you mean \"shipped\"?"
                    )
                ),
                "{assertion}"
            );
        }
    }

    #[test]
    fn value_outside_the_enum_with_no_close_value_lists_the_allowed_values() {
        for (assertion, written) in [
            ("must o.state == refunded", "refunded"),
            ("must o.state == 7", "7"),
            ("must o.state == true", "true"),
            ("must o.state == 1.5", "1.5"),
        ] {
            let spec = format!("{GLOSSARY_HEAD}{ORDER_GLOSSARY}{}", order_claim(assertion));
            assert_eq!(
                glossary_errors(&spec),
                one_error(
                    17,
                    &format!(
                        "value {written:?} of attribute \"Order.state\" is not in enum \"OrderState\" (allowed: placed, paid, shipped, delivered, cancelled)"
                    )
                ),
                "{assertion}"
            );
        }
    }

    #[test]
    fn enum_value_check_reads_declarations_written_after_the_claim() {
        let spec = format!(
            "{GLOSSARY_HEAD}{}{ORDER_GLOSSARY}",
            order_claim("must o.state == payd")
        );
        assert_eq!(
            glossary_errors(&spec),
            one_error(
                13,
                "value \"payd\" of attribute \"Order.state\" is not in enum \"OrderState\"; did you mean \"paid\"?"
            )
        );
        // The term is found by the last segment of the type, or the whole type.
        let spec = format!(
            "{GLOSSARY_HEAD}{ORDER_GLOSSARY}{}",
            order_claim("must o.state == payd")
        )
        .replace("forall o : shop.Order", "forall o : Order");
        assert_eq!(glossary_errors(&spec).len(), 1);
    }

    #[test]
    fn nearest_enum_value_is_the_first_closest_within_a_third_of_the_length() {
        let values: Vec<String> = ["placed", "paid", "shipped", "aa", "ab"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(nearest_enum_value("shiped", &values), Some("shipped"));
        assert_eq!(nearest_enum_value("PAID", &values), Some("paid"));
        assert_eq!(nearest_enum_value("plaecd", &values), Some("placed"));
        // A tie goes to the first written value.
        assert_eq!(nearest_enum_value("ac", &values), Some("aa"));
        assert_eq!(nearest_enum_value("refunded", &values), None);
        assert_eq!(nearest_enum_value("", &values), None);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("", "abc"), 3);
        assert_eq!(edit_distance("same", "SAME"), 0);
    }

    #[test]
    fn value_of_the_enum_parses_and_the_claims_are_what_they_are_without_declarations() {
        let claims = format!(
            "{}{}",
            order_claim("must o.state == shipped"),
            order_claim("must_not o.state == \"cancelled\"")
                .replace("order_state", "not_cancelled")
        );
        // The declarations stand after the claims, so no line number moves.
        let with = parse_reqspec(&format!("{GLOSSARY_HEAD}{claims}{ORDER_GLOSSARY}")).unwrap();
        let without = parse_reqspec(&format!("{GLOSSARY_HEAD}{claims}")).unwrap();
        assert_eq!(with.terms.len(), 1);
        assert_eq!(with.enums.len(), 1);
        assert_eq!(with.claims, without.claims);
        assert_eq!(
            with.claims[0].assertions[0].id.as_str(),
            "assertion_line_13"
        );
        let mut stripped = with.clone();
        stripped.terms.clear();
        stripped.enums.clear();
        stripped.term_blocks.clear();
        assert_eq!(stripped, without);
    }

    #[test]
    fn assertions_the_enum_check_does_not_cover_give_no_diagnostic() {
        let body = |lines: &str| {
            format!("requirement r\n  owner omar\n  priority P1\n  source note\n{{\n{lines}}}\n")
        };
        for (what, claim) in [
            (
                "an attribute the term does not declare",
                body("  forall o : shop.Order\n  must o.colour == shiped\n"),
            ),
            (
                "a value of the kind of its attribute",
                body("  forall o : shop.Order\n  must o.total_cents == 3\n  must o.total_cents >= 0\n"),
            ),
            (
                "a forall type that names no term",
                body("  forall o : shop.Invoice\n  must o.state == shiped\n"),
            ),
            (
                "a type that only contains the term name",
                body("  forall o : shop.Order.Line\n  must o.state == shiped\n"),
            ),
            (
                "a subject, which has no type",
                body("  subject shop.Order\n  must shop.Order.state == shiped\n  must state == shiped\n"),
            ),
            (
                "a property that is not on the forall variable",
                body("  forall o : shop.Order\n  must shop.state == shiped\n  must x.state == shiped\n"),
            ),
            (
                "an operator other than == and !=",
                body("  forall o : shop.Order\n  must o.state contains shiped\n  must o.state >= 3\n"),
            ),
            (
                "a where test with a value of the enum",
                body("  forall o : shop.Order\n  where o.state == shipped\n  must o.total_cents >= 0\n"),
            ),
            (
                "a where test on an attribute the term does not declare",
                body("  forall o : shop.Order\n  where o.colour == shiped\n  must o.total_cents >= 0\n"),
            ),
        ] {
            let spec = format!("{GLOSSARY_HEAD}{ORDER_GLOSSARY}{claim}");
            let doc = parse_reqspec(&spec).unwrap_or_else(|errors| panic!("{what}: {errors:?}"));
            assert!(doc.diagnostics.is_empty(), "{what}");
        }
    }

    #[test]
    fn spec_with_no_term_and_no_enum_parses_to_the_same_document_as_before() {
        let doc = parse_reqspec(SPEC).unwrap();
        assert!(doc.terms.is_empty());
        assert!(doc.enums.is_empty());
        assert!(doc.diagnostics.is_empty());
        assert_eq!(doc.claims.len(), 4);
        let empty = ReqSpecDocument::new("m");
        assert!(empty.terms.is_empty() && empty.enums.is_empty());
        // A value that would be outside an enum is nothing without one.
        let spec = format!("{GLOSSARY_HEAD}{}", order_claim("must o.state == shiped"));
        let doc = parse_reqspec(&spec).unwrap();
        assert_eq!(
            doc.claims[0].assertions[0].value,
            Value::String("shiped".to_owned())
        );
    }

    #[test]
    fn term_enum_and_attr_inside_a_claim_block_are_not_declarations() {
        let spec = format!(
            "{GLOSSARY_HEAD}requirement r\n  owner omar\n  priority P1\n  source note\n{{\n  must shop.x == 1\n  term T owner omar \"x\"\n}}\n"
        );
        assert_eq!(
            glossary_errors(&spec),
            one_error(
                13,
                "unexpected claim body statement: term T owner omar \"x\""
            )
        );
    }

    // ---- Self-reversal step 6, batch 9 (issue #251): current behaviour ----

    /// `claim_port_never_emits_detection_manual`: `InvariantDetection` has
    /// exactly four values. The match below has no wildcard arm, so a fifth
    /// value would not compile; the four labels are distinct and each one
    /// parses back to its value.
    #[test]
    fn invariant_detection_has_exactly_four_values() {
        fn index(detection: InvariantDetection) -> usize {
            match detection {
                InvariantDetection::Tag => 0,
                InvariantDetection::Signature => 1,
                InvariantDetection::Heuristic => 2,
                InvariantDetection::Manual => 3,
            }
        }
        let all = [
            InvariantDetection::Tag,
            InvariantDetection::Signature,
            InvariantDetection::Heuristic,
            InvariantDetection::Manual,
        ];
        let indexes: Vec<usize> = all.iter().map(|d| index(*d)).collect();
        assert_eq!(indexes, [0, 1, 2, 3]);
        let labels: std::collections::BTreeSet<&str> = all.iter().map(|d| d.as_str()).collect();
        assert_eq!(labels.len(), 4);
        for detection in all {
            assert_eq!(
                InvariantDetection::parse(detection.as_str()),
                Some(detection)
            );
        }
    }

    // ---------------------------------------------------------------------
    // Issue #271 (self-reversal v2 step 1): tests of the current behaviour
    // of public hueraki-spec items that had no claim.
    // ---------------------------------------------------------------------

    #[test]
    fn document_new_push_and_validate_current_behaviour() {
        let mut doc = ReqSpecDocument::new("shop");
        assert_eq!(doc.module, "shop");
        assert!(doc.people.is_empty() && doc.artifacts.is_empty() && doc.segments.is_empty());
        assert!(doc.claims.is_empty() && doc.objectives.is_empty());
        assert!(doc.contributions.is_empty() && doc.diagnostics.is_empty());
        assert!(doc.url_sources.is_empty() && doc.hosts.is_empty());
        assert!(doc.terms.is_empty() && doc.enums.is_empty());
        assert_eq!((doc.signers.clone(), doc.extends.clone()), (None, None));
        assert_eq!(doc.url_selector("any"), None);
        assert_eq!(doc.validate(), Ok(()));

        let person = Person::new(PersonId::new("omar").unwrap(), "omar@example.com").unwrap();
        doc.push_person(person.clone());
        doc.push_person(person);
        assert_eq!(doc.people.len(), 2, "push appends, no dedupe");
        let artifact = SourceArtifact::new(
            ArtifactId::new("art").unwrap(),
            SourceOriginKind::Markdown,
            "docs/a.md",
            "h",
        )
        .unwrap();
        doc.push_artifact(artifact);
        assert_eq!(doc.artifacts.len(), 1);
        let owner = OwnerRef::new("omar@example.com").unwrap();
        let mut claim = Claim::new(
            ClaimId::new("c1").unwrap(),
            "a claim",
            PriorityRank::new(1).unwrap(),
            owner,
        )
        .unwrap();
        doc.push_claim(claim.clone());
        // A proposed claim passes validation.
        assert_eq!(doc.validate(), Ok(()));
        // An accepted hard claim without provenance fails: validate returns
        // the first claim's error.
        claim.status = ClaimStatus::Accepted;
        doc.push_claim(claim);
        assert!(matches!(
            doc.validate(),
            Err(ValidationError::MissingProvenance(_))
        ));
        let objective = Objective::new(
            ObjectiveId::new("o1").unwrap(),
            "speed",
            Direction::Maximize,
        )
        .unwrap();
        doc.push_objective(objective);
        doc.push_contribution(Contribution {
            from: ClaimId::new("c1").unwrap(),
            to: ObjectiveId::new("o1").unwrap(),
            force: ContribForce::Help,
            guard: None,
        });
        assert_eq!((doc.objectives.len(), doc.contributions.len()), (1, 1));
    }

    #[test]
    fn parse_reqspec_returns_line_mapped_diagnostics_current_behaviour() {
        let doc = parse_reqspec("module m\n").expect("a module line parses");
        assert_eq!(doc.module, "m");
        assert!(doc.claims.is_empty() && doc.diagnostics.is_empty());
        let errors = parse_reqspec("module m\nbogus line\n").expect_err("unknown statement");
        assert!(!errors.is_empty());
        assert_eq!(errors[0].line, 2);
        assert_eq!(
            errors[0].to_string(),
            format!("line 2: {}", errors[0].message)
        );
        let diagnostic = SpecDiagnostic {
            line: 7,
            message: "x".to_string(),
        };
        assert_eq!(diagnostic.to_string(), "line 7: x");
    }

    #[test]
    fn attribute_type_value_kinds_and_names_current_behaviour() {
        assert_eq!(
            AttributeType::VALUE_KINDS,
            ["Bool", "Integer", "Float", "String", "List", "Map"]
        );
        for name in AttributeType::VALUE_KINDS {
            let ty = AttributeType::value_kind(name).expect(name);
            assert_eq!(ty.name(), name);
        }
        for other in ["bool", "Int", "OrderState", "", " Bool"] {
            assert_eq!(AttributeType::value_kind(other), None, "{other:?}");
        }
        assert_eq!(
            AttributeType::Enum("OrderState".into()).name(),
            "OrderState"
        );
        let doc = parse_reqspec(&format!("{GLOSSARY_HEAD}{ORDER_GLOSSARY}")).expect("glossary");
        assert_eq!(
            doc.enums,
            [EnumDeclaration {
                name: "OrderState".into(),
                values: ["placed", "paid", "shipped", "delivered", "cancelled"]
                    .map(String::from)
                    .to_vec(),
            }]
        );
        assert_eq!(doc.terms.len(), 1);
        let term = &doc.terms[0];
        assert_eq!((term.name.as_str(), term.owner.as_str()), ("Order", "omar"));
        assert_eq!(
            term.definition,
            "A customer's request to buy the items of one cart."
        );
        let attrs: Vec<(&str, &AttributeType)> = term
            .attributes
            .iter()
            .map(|a| (a.name.as_str(), &a.ty))
            .collect();
        assert_eq!(
            attrs,
            [
                ("state", &AttributeType::Enum("OrderState".into())),
                ("total_cents", &AttributeType::Integer)
            ]
        );
        assert!(term.attributes.iter().all(|a| a.allowed.is_empty()));
    }

    #[test]
    fn url_role_and_visibility_words_are_exact_current_behaviour() {
        assert_eq!(
            [
                UrlRole::Intent,
                UrlRole::Rationale,
                UrlRole::Evidence,
                UrlRole::Constraint
            ]
            .map(UrlRole::as_str),
            ["intent", "rationale", "evidence", "constraint"]
        );
        assert_eq!(
            [UrlVisibility::Public, UrlVisibility::Private].map(UrlVisibility::as_str),
            ["public", "private"]
        );
        for other in ["Intent", "", "intent ", "proof"] {
            assert_eq!(UrlRole::parse(other), None, "{other:?}");
        }
        for other in ["Public", "", "internal"] {
            assert_eq!(UrlVisibility::parse(other), None, "{other:?}");
        }
        assert!(UrlRole::Intent < UrlRole::Constraint);
        assert!(UrlVisibility::Public < UrlVisibility::Private);
        let selector = UrlSelector::default();
        assert_eq!(
            (selector.quote_hash, selector.role, selector.visibility),
            (None, None, None)
        );
    }

    #[test]
    fn invariant_enum_labels_and_parse_errors_current_behaviour() {
        let kinds = [
            InvariantKind::Charset,
            InvariantKind::Bound,
            InvariantKind::Validation,
            InvariantKind::FeaturePresence,
            InvariantKind::Observability,
            InvariantKind::Redaction,
        ];
        assert_eq!(
            kinds.map(InvariantKind::as_str),
            [
                "charset",
                "bound",
                "validation",
                "feature-presence",
                "observability",
                "redaction"
            ]
        );
        for kind in kinds {
            assert_eq!(InvariantKind::parse(kind.as_str()), Some(kind));
        }
        let mechanisms = [
            EnforcementMechanism::Validator,
            EnforcementMechanism::Type,
            EnforcementMechanism::RuntimeCheck,
            EnforcementMechanism::Middleware,
            EnforcementMechanism::Config,
        ];
        assert_eq!(
            mechanisms.map(EnforcementMechanism::as_str),
            ["validator", "type", "runtime-check", "middleware", "config"]
        );
        for mechanism in mechanisms {
            assert_eq!(
                EnforcementMechanism::parse(mechanism.as_str()),
                Some(mechanism)
            );
        }
        for seam in InvariantSeam::ALL {
            assert_eq!(InvariantSeam::parse(seam.as_str()), Some(seam));
        }
        assert_eq!(InvariantSeam::parse("Wire"), None);
        assert_eq!(InvariantKind::parse("feature_presence"), None);
        assert_eq!(EnforcementMechanism::parse("runtime_check"), None);
        assert_eq!(InvariantStatus::parse("Implemented"), None);
        assert_eq!(INVARIANT_CONFIDENCE_MAX, 3);
        let error = InvariantParseError {
            message: "m".to_string(),
        };
        assert_eq!(error.to_string(), "invariant parse error: m");
        let mut over = sample_invariant();
        over.confidence = INVARIANT_CONFIDENCE_MAX + 1;
        assert!(Invariant::parse(&over.to_block()).is_err());
        let at_max = sample_invariant();
        assert_eq!(Invariant::parse(&at_max.to_block()), Ok(at_max));
    }

    #[test]
    fn lineage_anchor_and_span_kind_current_behaviour() {
        assert_eq!(LineageAnchor::Lines.marker(), None);
        assert_eq!(LineageAnchor::Symbol.marker(), Some("symbol"));
        assert_eq!(LineageAnchor::Unknown("x".into()).marker(), Some("x"));
        assert_eq!(LineageAnchor::from_marker("symbol"), LineageAnchor::Symbol);
        assert_eq!(
            LineageAnchor::from_marker("Symbol"),
            LineageAnchor::Unknown("Symbol".into())
        );
        assert_eq!(LineageAnchor::default(), LineageAnchor::Lines);
        assert_eq!(SpanKind::Impl.as_str(), "impl");
        assert_eq!(SpanKind::Test.as_str(), "test");
        assert_eq!(SpanKind::parse("test"), Some(SpanKind::Test));
        assert_eq!(SpanKind::parse("impl"), Some(SpanKind::Impl));
        assert_eq!(SpanKind::parse("Test"), None);
        let mut entry = LineageEntry::default();
        assert_eq!(entry.kind(), SpanKind::Impl);
        entry.span_kind = Some(SpanKind::Test);
        assert_eq!(entry.kind(), SpanKind::Test);
        let error = LineageParseError {
            message: "m".to_string(),
        };
        assert_eq!(error.to_string(), "lineage parse error: m");
    }

    #[test]
    fn drift_status_glyphs_entry_json_and_envelope_current_behaviour() {
        assert_eq!(
            [
                DriftStatus::Matched,
                DriftStatus::Missing,
                DriftStatus::Partial,
                DriftStatus::Divergent
            ]
            .map(DriftStatus::glyph),
            ["✓", "✗", "⚠", "≠"]
        );
        assert_eq!(DriftStatus::parse("Matched"), None);
        let entry = DriftEntry {
            invariant_id: "REQ-INV-1".into(),
            status: DriftStatus::Partial,
            evidence: "a \"b\"".into(),
            location: "x.rs:1".into(),
            severity: "high".into(),
        };
        assert_eq!(
            entry.to_json(),
            r#"{"invariant_id":"REQ-INV-1","status":"partial","evidence":"a \"b\"","location":"x.rs:1","severity":"high"}"#
        );
        assert_eq!(drift_envelope_json(&[]), "{\"invariants\": []}");
        let envelope = drift_envelope_json(std::slice::from_ref(&entry));
        assert_eq!(parse_drift_envelope(&envelope), Ok(vec![entry]));
        let error = parse_drift_envelope("{\"other\": []}").expect_err("wrong key");
        assert_eq!(
            error.to_string(),
            "drift parse error: expected envelope key `invariants`, got `other`"
        );
    }

    #[test]
    fn port_drift_constants_and_serialize_current_behaviour() {
        assert_eq!(PORT_DRIFT_SCHEMA_CURRENT, 1);
        assert_eq!(MAX_PORT_DRIFT_CANDIDATES, 100_000);
        assert_eq!(CandidateDriftStatus::NotLinked.as_str(), "not_linked");
        assert_eq!(CandidateDriftStatus::parse("NotLinked"), None);
        let envelope = PortDriftEnvelope {
            schema: PORT_DRIFT_SCHEMA_CURRENT,
            invariants: Vec::new(),
            candidates: vec![CandidateDrift {
                id: "INV-CAND-1".into(),
                upstream_ref: "a.go:3".into(),
                seam: InvariantSeam::Wire,
                kind: InvariantKind::Bound,
                detection: InvariantDetection::Tag,
                confidence: 2,
                target_state: CandidateDriftStatus::NotLinked,
            }],
        };
        let json = serialize_port_drift_envelope(&envelope);
        assert_eq!(
            json,
            r#"{"schema":1,"invariants":[],"candidates":[{"id":"INV-CAND-1","upstream_ref":"a.go:3","seam":"wire","kind":"bound","detection":"tag","confidence":2,"target_state":"not_linked"}]}"#
        );
        assert_eq!(parse_port_drift_envelope(&json), Ok(envelope));
    }

    #[test]
    fn store_queries_upstream_root_and_error_texts_current_behaviour() {
        assert_eq!(MAX_STORE_BYTES, 64 * 1024 * 1024);
        let root = tmp_root("issue-271-queries");
        let mut store = Store::open(&root).expect("absent dir opens empty");
        assert!(store.get("REQ-INV-1").is_none());
        assert!(store.lineage_all().is_empty());
        assert_eq!(store.port_upstream_root(), None);
        store
            .promote_invariant(promotable_inv("REQ-INV-1", "INV-CAND-1"))
            .unwrap();
        store
            .attach_lineage(attributed_lin("REQ-INV-1", "src/a.rs", 1, 2, None))
            .unwrap();
        store
            .attach_lineage(attributed_lin("REQ-INV-1", "src/b.rs", 3, 4, None))
            .unwrap();
        assert_eq!(
            store.get("REQ-INV-1").map(|i| i.id.as_str()),
            Some("REQ-INV-1")
        );
        assert_eq!(store.lineage_all().len(), 2);
        let on_a = store.lineage_for_file("src/a.rs");
        assert_eq!(on_a.len(), 1);
        assert_eq!(on_a[0].line_start, 1);
        assert!(store.lineage_for_file("src/c.rs").is_empty());
        store.set_port_upstream_root("old".into());
        store.set_port_upstream_root("..".into());
        assert_eq!(store.port_upstream_root(), Some(".."));
        store.clear_port_upstream_root();
        assert_eq!(store.port_upstream_root(), None);
        assert_eq!(
            StoreError::InvariantNotFound("X".into()).to_string(),
            "invariant `X` not in store (run `raki invariant promote` first)"
        );
        assert_eq!(
            StoreError::InvalidId {
                id: String::new(),
                reason: "must not be empty"
            }
            .to_string(),
            "invalid invariant id ``: must not be empty"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_lock_constants_current_behaviour() {
        assert_eq!(STORE_LOCK_FILE, "store.lock");
        assert_eq!(STALE_LOCK_SECS, 600);
        assert_eq!(UNREADABLE_LOCK_GRACE_SECS, 10);
    }

    // -----------------------------------------------------------------------
    // ADR-0031 section 8 — format markers of a reqspec file and of the store.
    // -----------------------------------------------------------------------

    const FORMAT_MARKER_SPEC: &str = "\
module shop

person alice {
  email = \"alice@example.com\"
  display_name = \"Alice\"
  team = \"product\"
}

priority P0 = 0

source note = markdown(\"docs/shop.md\") lines 1..2

policy cta_is_red
  owner alice
  priority P0
  source note
{
  forall b : shop.Button
  must b.color == \"red\"
}
";

    #[test]
    fn claim_absent_format_marker_means_v1_for_a_reqspec_text() {
        assert_eq!(reqspec_format_marker(FORMAT_MARKER_SPEC), None);
        assert_eq!(unknown_reqspec_format(FORMAT_MARKER_SPEC), None);
        let plain = parse_reqspec(FORMAT_MARKER_SPEC).expect("a spec without a marker parses");
        assert_eq!(plain.module, "shop");
        assert_eq!(plain.claims.len(), 1);

        // The same file with `reqspec 1` as its first line is the same
        // document, whose claims stand one line further down in the file.
        let one_line_down = |mut document: ReqSpecDocument| {
            assert!(!document.claim_spans.is_empty());
            for span in &mut document.claim_spans {
                span.line_start += 1;
                span.line_end += 1;
            }
            document
        };
        let marked_text = format!("reqspec 1\n{FORMAT_MARKER_SPEC}");
        assert_eq!(reqspec_format_marker(&marked_text), Some((1, "1")));
        let marked = parse_reqspec(&marked_text).expect("a spec with `reqspec 1` parses");
        assert_eq!(marked, one_line_down(plain));
        // That includes the assertion ids, which name a line: the line in
        // the file without its marker.
        assert_eq!(
            marked.claims[0].assertions[0].id.as_str(),
            "assertion_line_19"
        );

        // Comments and blank lines may come before the marker, and the
        // statement after it may be `extends`.
        let commented = format!("# shop spec\n\nreqspec 1\n{FORMAT_MARKER_SPEC}");
        assert_eq!(reqspec_format_marker(&commented), Some((3, "1")));
        assert_eq!(
            parse_reqspec(&commented).expect("parses"),
            one_line_down(
                parse_reqspec(&format!("# shop spec\n\n{FORMAT_MARKER_SPEC}")).expect("parses")
            )
        );
        let extending = parse_reqspec("reqspec 1\nextends \"shop\"\n").expect("extends parses");
        assert_eq!(extending.extends.as_deref(), Some("shop"));
        assert_eq!(
            extending,
            parse_reqspec("extends \"shop\"\n").expect("extends parses")
        );
    }

    #[test]
    fn claim_absent_format_marker_means_v1_for_a_store() {
        let root = tmp_root("format-marker-absent");
        std::fs::create_dir_all(&root).unwrap();
        let records = format!(
            "type: store_meta\nport-upstream-root: ../upstream\n\n\
             type: invariant\n{CLAIM_LINK_OLD_INVARIANT}\n\
             type: lineage\n{CLAIM_LINK_OLD_LINEAGE}"
        );
        assert!(!records.contains("format:"));
        std::fs::write(root.join("store.txt"), &records).unwrap();
        let unmarked = Store::open(&root).expect("a store without a marker loads");

        let marked_text = format!("format: raki.store.v1\n\n{records}");
        std::fs::write(root.join("store.txt"), &marked_text).unwrap();
        let marked = Store::open(&root).expect("a store with the marker loads");

        // The same invariants, lineage and upstream root, record by record.
        assert_eq!(unmarked.all(), marked.all());
        assert_eq!(unmarked.lineage_all(), marked.lineage_all());
        assert_eq!(unmarked.port_upstream_root(), Some("../upstream"));
        assert_eq!(marked.port_upstream_root(), Some("../upstream"));
        assert_eq!(unmarked.all().len(), 1);
        assert_eq!(unmarked.all()[0].id, "REQ-INV-900");
        assert_eq!(unmarked.all()[0].upstream_ref, "src/lib.rs:2");
        assert_eq!(unmarked.lineage_all().len(), 1);
        assert_eq!(unmarked.lineage_all()[0].file, "src/lib.rs");

        // A save of either writes the marker once, as the first line, and
        // the bytes are the same every time.
        unmarked.save(&root).expect("save");
        let first = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert_eq!(first, marked_text);
        Store::open(&root)
            .expect("reopen")
            .save(&root)
            .expect("save again");
        let second = std::fs::read_to_string(root.join("store.txt")).unwrap();
        assert_eq!(second, first, "two saves are byte-identical");
        assert_eq!(second.matches("format: raki.store.v1").count(), 1);
        assert!(second.starts_with("format: raki.store.v1\n\ntype: store_meta\n"));
        // The record keys are the ones the store had before the marker.
        for key in ["upstream-ref: ", "port-upstream-root: ", "invariant-id: "] {
            assert!(second.contains(key), "{key} in {second}");
        }

        // A marker with no blank line after it is read the same way.
        std::fs::write(
            root.join("store.txt"),
            format!("format: raki.store.v1\n{records}"),
        )
        .unwrap();
        let joined = Store::open(&root).expect("a marker without a blank line loads");
        assert_eq!(joined.all(), marked.all());
        assert_eq!(joined.port_upstream_root(), Some("../upstream"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn claim_unknown_format_marker_is_an_error_for_a_reqspec_text() {
        for (version, text) in [
            ("2", format!("reqspec 2\n{FORMAT_MARKER_SPEC}")),
            ("1.1", format!("reqspec 1.1\n{FORMAT_MARKER_SPEC}")),
            ("v1", format!("reqspec v1\n{FORMAT_MARKER_SPEC}")),
            ("0", format!("reqspec 0\n{FORMAT_MARKER_SPEC}")),
        ] {
            let diagnostics = parse_reqspec(&text).expect_err("an unknown version is refused");
            assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
            assert_eq!(diagnostics[0].line, 1);
            assert!(
                diagnostics[0].message.starts_with(UNKNOWN_FORMAT_MARKER),
                "{}",
                diagnostics[0].message
            );
            assert!(
                diagnostics[0]
                    .message
                    .contains(&format!("unknown version `{version}`")),
                "{}",
                diagnostics[0].message
            );
            assert_eq!(unknown_reqspec_format(&text), Some(diagnostics[0].clone()));
            assert!(diagnostics[0].to_string().starts_with("line 1: "));
        }
        // A marker without a version names no format this parser reads.
        let bare = parse_reqspec(&format!("reqspec\n{FORMAT_MARKER_SPEC}")).expect_err("refused");
        assert_eq!(bare[0].line, 1);
        assert!(bare[0].message.starts_with(UNKNOWN_FORMAT_MARKER));
        // The diagnostic carries the line the marker is on.
        let later = unknown_reqspec_format("# c\n\nreqspec 9\nmodule shop\n").expect("refused");
        assert_eq!(later.line, 3);

        // A marker that is not the first statement is a parse diagnostic on
        // its line, not a format this parser guesses at.
        let misplaced = parse_reqspec("module shop\nreqspec 1\n").expect_err("refused");
        assert_eq!(misplaced[0].line, 2);
        assert!(
            misplaced[0].message.contains("must be the first statement"),
            "{}",
            misplaced[0].message
        );
        assert_eq!(unknown_reqspec_format("module shop\nreqspec 2\n"), None);
    }

    #[test]
    fn claim_unknown_format_marker_is_an_error_for_a_store() {
        let root = tmp_root("format-marker-unknown");
        std::fs::create_dir_all(&root).unwrap();
        for marker in [
            "format: raki.store.v2",
            "format: raki.store.v10",
            "format: raki.seams.v1",
            "format: other.store.v1",
            "format:",
        ] {
            let text = format!(
                "{marker}\n\ntype: invariant\n{CLAIM_LINK_OLD_INVARIANT}\n\
                 type: lineage\n{CLAIM_LINK_OLD_LINEAGE}"
            );
            std::fs::write(root.join("store.txt"), &text).unwrap();
            for opened in [
                Store::open(&root),
                Store::open_with_version(&root).map(|(store, _)| store),
            ] {
                let err = opened.expect_err("an unknown store format is refused");
                assert!(matches!(err, StoreError::Parse(_)), "{err:?}");
                let message = err.to_string();
                assert!(message.contains(UNKNOWN_FORMAT_MARKER), "{message}");
                assert!(message.contains(marker), "{message}");
                assert!(message.contains("raki.store.v1"), "{message}");
            }
            // The refusal reads only: the file is as it was.
            assert_eq!(
                std::fs::read_to_string(root.join("store.txt")).unwrap(),
                text
            );
        }
        // An unknown marker without a blank line after it is refused too.
        std::fs::write(
            root.join("store.txt"),
            format!("format: raki.store.v2\ntype: invariant\n{CLAIM_LINK_OLD_INVARIANT}"),
        )
        .unwrap();
        assert!(matches!(Store::open(&root), Err(StoreError::Parse(_))));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `claim_unterminated_guard_quote_refused`: a `forall` or `where` line
    /// with an odd number of double quotes is an error on that line.
    #[test]
    fn claim_unterminated_guard_quote_refused_holds_for_forall_and_where_lines() {
        // The body starts at line 13: `forall`, then `where`.
        let spec = |forall: &str, guard: &str| {
            format!(
                "module shop\n\nperson omar {{\n  email = \"omar@example.com\"\n}}\n\
                 priority P1 = 1\nsource note = markdown(\"note.md\") lines 1..2\n\
                 requirement r\n  owner omar\n  priority P1\n  source note\n{{\n  \
                 {forall}\n  {guard}\n  must x.y == 1\n}}\n"
            )
        };
        let (forall, guard) = ("forall x : m.Item", "where x.k == a");
        let errors = |forall: &str, guard: &str| -> Vec<(usize, String)> {
            parse_reqspec(&spec(forall, guard))
                .expect_err("the spec must not parse")
                .into_iter()
                .map(|d| (d.line, d.message))
                .collect()
        };
        for odd in [
            r#"where x.k == "a b"#,
            r#"where x.k == a""#,
            r#"where x.k == "a" and x.n == "b"#,
        ] {
            assert_eq!(
                errors(forall, odd),
                one_error(14, "unterminated double quote in a `where` line"),
                "{odd}"
            );
        }
        assert_eq!(
            errors(r#"forall x : "m.Item"#, guard),
            one_error(13, "unterminated double quote in a `forall` line")
        );
        // An odd quote on each line is two errors, not one closed text.
        assert_eq!(errors(r#"forall x : "m"#, r#"where x.k == a""#).len(), 2);

        // An even number of quotes, or none, is accepted and kept as written.
        for (forall, guard) in [
            (forall, guard),
            (forall, r#"where x.k == "a b" and x.n == "c""#),
            (forall, r#"where x.k == "a\""#),
            (forall, "where x.k == a && where x.j == 1"),
            (r#"forall x : "m.Item""#, guard),
        ] {
            let doc = parse_reqspec(&spec(forall, guard)).expect("the spec parses");
            assert_eq!(
                doc.claims[0].assertions[0].condition,
                Some(format!("{forall} && {guard}"))
            );
        }
    }

    /// `claim_rule_line_traps_are_warned`: the two body lines that parse but
    /// do not say what they seem to say are named, and nothing of the claim
    /// changes.
    #[test]
    fn claim_rule_line_traps_are_warned_holds_for_every_form() {
        // The body starts at line 13.
        let spec = |status: &str, body: &str| {
            format!(
                "module m\nperson al {{\n  email = \"al@example.com\"\n}}\npriority P1 = 1\n\
                 source note = markdown(\"n.md\") lines 1..2\nrequirement r\n  owner al\n  \
                 priority P1\n  source note\n  status {status}\n{{\n{body}\n}}\n"
            )
        };
        let warnings = |status: &str, body: &str| -> Vec<(usize, String)> {
            parse_reqspec(&spec(status, body))
                .expect("the spec parses")
                .diagnostics
                .into_iter()
                .map(|diagnostic| (diagnostic.line, diagnostic.message))
                .collect()
        };
        for (body, line, parts) in [
            (
                "subject s.t\nwhere x.k == a\nmust x.y == 1",
                14,
                [
                    "kind=where_without_forall",
                    "in place of the `subject` line",
                ],
            ),
            (
                "where x.k == a\nmust x.y == 1",
                13,
                ["kind=where_without_forall", "add a line `forall"],
            ),
            (
                "forall x\nwhere x.k == a\nmust x.y == 1",
                14,
                ["kind=where_without_forall", "add a line `forall"],
            ),
            (
                "subject s.t\nmust not x.y == true",
                14,
                ["kind=not_in_name", "write `must_not x.y == true`"],
            ),
            (
                "subject s.t\nmust  not  x.y contains \"not x.y\"",
                14,
                [
                    "named `not  x.y`",
                    "write `must_not x.y contains \"not x.y\"`",
                ],
            ),
            (
                "subject s.t\nmust not t == 1",
                14,
                ["named `not t`", "write `must_not t == 1`"],
            ),
            (
                "subject s.t\nmust not st != 1",
                14,
                ["named `not st`", "write `must_not st != 1`"],
            ),
            (
                "subject s.t\nmust NOT x.y == 1",
                14,
                ["`must NOT`", "write `must_not x.y == 1`"],
            ),
            (
                "subject s.t\nmay not x.y == 1",
                14,
                ["kind=not_in_name", "write `must_not x.y == 1`"],
            ),
            (
                "subject s.t\npost not x.y == 1",
                14,
                ["kind=not_in_name", "write `must_not x.y == 1`"],
            ),
            (
                "subject s.t\nshould not x.y == 1",
                14,
                ["there is no `should_not`", "`must_not x.y == 1`"],
            ),
            (
                "subject s.t\nmust_not not x.y == 1",
                14,
                ["write `not` once", "`must_not x.y == 1`"],
            ),
        ] {
            for status in ["accepted", "proposed"] {
                let found = warnings(status, body);
                assert_eq!(found.len(), 1, "{body}: {found:?}");
                assert_eq!(found[0].0, line, "{body}");
                assert!(
                    found[0].1.starts_with("rule warning: claim=claim_r kind="),
                    "{found:?}"
                );
                for part in parts {
                    assert!(found[0].1.contains(part), "{body}: {found:?}");
                }
            }
            // Not solved, so not warned about.
            assert_eq!(warnings("superseded", body), [], "{body}");
        }
        for body in [
            "forall x : m.Item\nwhere x.k == a\nmust_not x.y == 1",
            "subject s.t\nmust not == 1\nmust x.not == 1\nmust nothing.y == 1",
            "subject s.t\npre not x.y == 1\nalways not x.y",
        ] {
            assert_eq!(warnings("accepted", body), [], "{body}");
        }
        // The rule is kept as it was read.
        let document = parse_reqspec(&spec("accepted", "subject s.t\nmust not x.y == 1"))
            .expect("the spec parses");
        assert_eq!(document.claims[0].assertions[0].property, "not x.y");
    }

    // ---------------------------------------------------------------------
    // ADR-0037: a `subject` line that names its term.
    // ---------------------------------------------------------------------

    const BUTTON_GLOSSARY: &str = "\
enum Color = red, green, blue
term Button owner omar \"A button of the interface.\"
  attr color : Color
  attr r : Integer in 0, 255
";

    /// A claim `name` whose body is `lines`; the first body line is line
    /// `GLOSSARY_HEAD` + 6 of a spec that starts with the head and the claim.
    fn subject_claim(name: &str, lines: &str) -> String {
        format!("requirement {name}\n  owner omar\n  priority P1\n  source note\n{{\n{lines}}}\n")
    }

    #[test]
    fn typed_subject_line_is_read_by_its_own_colon() {
        assert_eq!(typed_subject("ui.banner"), None);
        assert_eq!(typed_subject("urn:x"), None);
        assert_eq!(typed_subject("ui.banner: Button"), None);
        assert_eq!(typed_subject("ui.banner :Button"), None);
        assert_eq!(
            typed_subject("ui.banner : Button"),
            Some(Some(("ui.banner", "Button")))
        );
        assert_eq!(
            typed_subject("accounts.reset-link   :   auth.ResetLink"),
            Some(Some(("accounts.reset-link", "auth.ResetLink")))
        );
        for malformed in [
            ":",
            ": Button",
            "ui.banner :",
            "ui.banner : ",
            ": : Button",
            "ui.banner : Button extra",
            "ui banner : Button",
            "ui.banner : : Button",
            "ui.banner : 9Button",
            "ui.banner : shop..Button",
            "ui.banner : shop.",
            "ui.banner : \"Button\"",
            "\"ui.banner\" : Button",
        ] {
            assert_eq!(typed_subject(malformed), Some(None), "{malformed}");
        }
    }

    #[test]
    fn typed_subject_keeps_the_term_with_the_claim() {
        let spec = format!(
            "{GLOSSARY_HEAD}{}",
            subject_claim(
                "banner",
                "  subject ui.banner : shop.Button\n  must color == red\n  may r <= 9\n  where x.k == a\n"
            )
        );
        let doc = parse_reqspec(&spec).unwrap();
        let claim = &doc.claims[0];
        let subject = claim.subject.as_ref().unwrap();
        assert_eq!(subject.entity_type, "ui.banner");
        assert_eq!(
            subject
                .selector
                .get(SUBJECT_TERM_SELECTOR)
                .map(String::as_str),
            Some("shop.Button")
        );
        assert_eq!(bound_subject_type(claim), Some("shop.Button"));
        // The property is kept as written; the type is the first part of the
        // block text of every assertion.
        let read: Vec<(&str, Option<&str>)> = claim
            .assertions
            .iter()
            .map(|a| (a.property.as_str(), a.condition.as_deref()))
            .collect();
        assert_eq!(
            read,
            [
                ("color", Some("subject : shop.Button && where x.k == a")),
                (
                    "r",
                    Some("modality=May && subject : shop.Button && where x.k == a")
                ),
            ]
        );
        // The last `subject` line of a block counts.
        let last = |lines: &str| {
            let spec = format!("{GLOSSARY_HEAD}{}", subject_claim("banner", lines));
            let doc = parse_reqspec(&spec).unwrap();
            let claim = doc.claims[0].clone();
            (
                claim.subject.as_ref().unwrap().entity_type.clone(),
                bound_subject_type(&claim).map(str::to_owned),
                claim.assertions[0].condition.clone(),
            )
        };
        assert_eq!(
            last("  subject a.x : Button\n  subject a.y\n  must color == red\n"),
            ("a.y".to_owned(), None, None)
        );
        assert_eq!(
            last("  subject a.x\n  subject a.y : Link\n  must color == red\n"),
            (
                "a.y".to_owned(),
                Some("Link".to_owned()),
                Some("subject : Link".to_owned())
            )
        );
    }

    /// A `subject` line without a type gives the claim it gave: no selector,
    /// no condition text, the name as written.
    #[test]
    fn untyped_subject_line_parses_as_before() {
        for name in [
            "ui.banner",
            "urn:x",
            "a:b",
            "ui.banner: Button",
            "shop.Button",
        ] {
            let lines =
                format!("  subject {name}\n  must ui.color == redd\n  must color == redd\n");
            let spec = format!(
                "{GLOSSARY_HEAD}{BUTTON_GLOSSARY}{}",
                subject_claim("banner", &lines)
            );
            let doc = parse_reqspec(&spec).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert!(doc.diagnostics.is_empty(), "{name}");
            let claim = &doc.claims[0];
            assert_eq!(claim.subject, Some(Subject::new(name).unwrap()), "{name}");
            assert_eq!(bound_subject_type(claim), None, "{name}");
            assert!(claim.assertions.iter().all(|a| a.condition.is_none()));
        }
        let none = format!(
            "{GLOSSARY_HEAD}{}",
            subject_claim("r", "  forall b : Button\n  must b.color == red\n")
        );
        assert_eq!(
            bound_subject_type(&parse_reqspec(&none).unwrap().claims[0]),
            None
        );
    }

    #[test]
    fn malformed_typed_subject_line_is_an_error_with_its_line() {
        // The body starts at line 12: the head has 6 lines, the claim head 5.
        for (lines, expected) in [
            (
                "  subject : Button\n  must color == red\n",
                one_error(12, SUBJECT_SHAPE),
            ),
            (
                "  must color == red\n  subject ui.banner :\n",
                one_error(13, SUBJECT_SHAPE),
            ),
            (
                "  subject :\n  must color == red\n",
                one_error(12, SUBJECT_SHAPE),
            ),
            (
                "  subject a b : Button\n  must color == red\n",
                one_error(12, SUBJECT_SHAPE),
            ),
            (
                "  subject a.b : Button Link\n  must color == red\n",
                one_error(12, SUBJECT_SHAPE),
            ),
            (
                "  subject a.b : 1\n  must color == red\n",
                one_error(12, SUBJECT_SHAPE),
            ),
            (
                "  subject a.b : Button\n  forall b : Button\n  must b.color == red\n",
                one_error(
                    13,
                    "a block with `subject <name> : <Term>` takes no `forall` line",
                ),
            ),
            (
                "  forall b : Button\n  must b.color == red\n  subject a.b : Button\n",
                one_error(
                    12,
                    "a block with `subject <name> : <Term>` takes no `forall` line",
                ),
            ),
        ] {
            let spec = format!("{GLOSSARY_HEAD}{}", subject_claim("banner", lines));
            assert_eq!(glossary_errors(&spec), expected, "{lines}");
        }
        // An unbound subject with a `forall` line is accepted, as before.
        let spec = format!(
            "{GLOSSARY_HEAD}{}",
            subject_claim(
                "banner",
                "  subject a.b\n  forall b : Button\n  must b.color == red\n"
            )
        );
        assert!(parse_reqspec(&spec).is_ok());
    }

    /// `claim_enum_value_outside_enum_refused` under a bound subject: the
    /// check of ADR-0029 section 4 reads the properties of the block as
    /// attributes of the term the type names.
    #[test]
    fn enum_value_outside_enum_is_refused_under_a_bound_subject() {
        let errors = |lines: &str| {
            let claim = subject_claim("banner", lines);
            // Declarations before the claim would move its lines: they stand
            // after it, which the check reads as well.
            glossary_errors(&format!("{GLOSSARY_HEAD}{claim}{BUTTON_GLOSSARY}"))
        };
        assert_eq!(
            errors("  subject ui.banner : Button\n  must color == redd\n"),
            one_error(
                13,
                "value \"redd\" of attribute \"Button.color\" is not in enum \"Color\"; did you mean \"red\"?"
            )
        );
        assert_eq!(
            errors("  subject ui.banner : shop.Button\n  must_not color != \"#FF0000\"\n"),
            one_error(
                13,
                "value \"#FF0000\" of attribute \"Button.color\" is not in enum \"Color\" (allowed: red, green, blue)"
            )
        );
        assert_eq!(
            errors("  subject ui.banner : Button\n  must color == red\n  may color == 7\n").len(),
            1
        );
        // The declarations before the claim: the same error, 4 lines later.
        let before = format!(
            "{GLOSSARY_HEAD}{BUTTON_GLOSSARY}{}",
            subject_claim(
                "banner",
                "  subject ui.banner : Button\n  must color == redd\n"
            )
        );
        assert_eq!(glossary_errors(&before)[0].0, 17);
    }

    #[test]
    fn enum_check_under_a_bound_subject_covers_what_it_covers_under_forall() {
        for (what, lines) in [
            (
                "a value of the enum",
                "  subject a.x : Button\n  must color == red\n  may color != \"blue\"\n",
            ),
            (
                "an attribute the term does not declare",
                "  subject a.x : Button\n  must colour == redd\n",
            ),
            (
                "a namespaced property is another attribute",
                "  subject a.x : Button\n  must ui.color == redd\n",
            ),
            (
                "a value of the kind and of the allowed values of its attribute",
                "  subject a.x : Button\n  must r == 255\n  must r <= 300\n",
            ),
            (
                "a type that names no term",
                "  subject a.x : Link\n  must color == redd\n",
            ),
            (
                "a type that only contains the term name",
                "  subject a.x : Button.Part\n  must color == redd\n",
            ),
            (
                "an operator other than == and !=",
                "  subject a.x : Button\n  must color contains redd\n",
            ),
            (
                "a subject whose name is the term",
                "  subject shop.Button\n  must color == redd\n",
            ),
            (
                "a subject whose name ends in the term",
                "  subject Button\n  must Button.color == redd\n",
            ),
        ] {
            let spec = format!(
                "{GLOSSARY_HEAD}{BUTTON_GLOSSARY}{}",
                subject_claim("banner", lines)
            );
            let doc = parse_reqspec(&spec).unwrap_or_else(|errors| panic!("{what}: {errors:?}"));
            assert!(doc.diagnostics.is_empty(), "{what}");
        }
    }

    /// A `where` line under a bound subject is what it is under any subject:
    /// it has no `forall`.
    #[test]
    fn where_under_a_bound_subject_gives_the_rule_warning() {
        let spec = format!(
            "{GLOSSARY_HEAD}{}",
            subject_claim(
                "banner",
                "  subject a.x : Button\n  where x.k == a\n  must color == red\n"
            )
        );
        let doc = parse_reqspec(&spec).unwrap();
        let warnings: Vec<&str> = doc.diagnostics.iter().map(|w| w.message.as_str()).collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("kind=where_without_forall"),
            "{warnings:?}"
        );
    }

    /// An `always` line has no property, so the type of a bound subject does
    /// not give it the profile of the claim: it keeps the temporal profile it
    /// has under any subject. A property line of the same block has the
    /// profile of the claim.
    #[test]
    fn an_always_line_under_a_bound_subject_keeps_the_temporal_profile() {
        let body = |subject: &str| {
            format!(
                "{GLOSSARY_HEAD}policy banner\n  owner omar\n  priority P1\n  source note\n{{\n  \
                 {subject}\n  must color == red\n  always shown implies visible\n}}\n"
            )
        };
        let profiles = |subject: &str| -> Vec<(AssertionOperator, Profile)> {
            let doc = parse_reqspec(&body(subject)).unwrap();
            doc.claims[0]
                .assertions
                .iter()
                .map(|a| (a.operator, a.profile))
                .collect()
        };
        let expected = [
            (AssertionOperator::Equals, Profile::TextIntent),
            (AssertionOperator::Always, Profile::TemporalWorkflow),
        ];
        assert_eq!(profiles("subject ui.banner : Button"), expected);
        // The unbound block of the same lines has the same profiles.
        assert_eq!(profiles("subject ui.banner"), expected);
    }

    /// The declarations of the value checks of ADR-0040. They stand after
    /// the claim in every spec of these tests, so the first body line of the
    /// claim is line 12 and the second is line 13.
    const VALUE_GLOSSARY: &str = "\
enum Color = red, green, blue
term Button owner omar \"A button of the interface.\"
  attr color : Color
  attr tone : Color in red, green
  attr on : Bool
  attr size : Integer
  attr ttl : Integer
  attr r : Integer in 0, 255
  attr ratio : Float in 1, 2.5
  attr label : String
  attr unit : String in \"px\", \"em\"
";

    /// The errors of a claim with these body lines, the declarations after
    /// it.
    fn value_errors(lines: &str) -> Vec<(usize, String)> {
        let claim = subject_claim("button_rule", lines);
        match parse_reqspec(&format!("{GLOSSARY_HEAD}{claim}{VALUE_GLOSSARY}")) {
            Ok(_) => Vec::new(),
            Err(errors) => errors.into_iter().map(|d| (d.line, d.message)).collect(),
        }
    }

    const REDD: &str =
        "value \"redd\" of attribute \"Button.color\" is not in enum \"Color\"; did you mean \"red\"?";

    /// `claim_guard_enum_word_outside_enum_refused`: an enum word in a
    /// `where` test is checked like one in a rule, on the line of the
    /// `where`, in every form of the guard.
    #[test]
    fn claim_guard_enum_word_outside_enum_refused_holds_in_every_guard_form() {
        for guard in [
            "where b.color == redd",
            "where b.color == \"redd\"",
            "where (b.color == redd)",
            "where ( b.color == redd )",
            "where b.color == (redd)",
            "where b.color != redd",
            "where b.color == redd and b.size == 1",
            "where b.size == 1 and b.color == redd",
            "where b.color == red or b.color == redd",
            "where (b.color == red) or (b.color == redd)",
            "where b.size == 1 && b.color == redd",
        ] {
            let lines = format!("  forall b : shop.Button\n  {guard}\n  must b.size == 1\n");
            assert_eq!(value_errors(&lines), one_error(13, REDD), "{guard}");
        }
        // The hint without a near value lists the enum, as in a rule.
        assert_eq!(
            value_errors("  forall b : Button\n  where b.color == 7\n  must b.size == 1\n"),
            one_error(
                13,
                "value \"7\" of attribute \"Button.color\" is not in enum \"Color\" (allowed: red, green, blue)"
            )
        );
        // Each `where` line has its own line number, and each wrong test
        // its own error.
        assert_eq!(
            value_errors(
                "  forall b : Button\n  where b.color == red\n  where b.color == redd or b.color == gren\n  must b.size == 1\n"
            ),
            vec![
                (14, REDD.to_owned()),
                (
                    14,
                    "value \"gren\" of attribute \"Button.color\" is not in enum \"Color\"; did you mean \"green\"?"
                        .to_owned()
                ),
            ]
        );
    }

    /// A `where` test with a value of the enum is accepted in every form,
    /// and a test that is not on a declared attribute is not checked.
    #[test]
    fn guard_tests_with_declared_values_and_on_undeclared_names_are_accepted() {
        for guard in [
            "where b.color == red",
            "where b.color == \"red\"",
            "where (b.color == red)",
            "where b.color == (red)",
            "where b.color != blue",
            "where b.color == red and b.size == 1",
            "where b.color == red or b.color == green",
            "where b.on == true and b.r == 255 and b.ratio == 1",
            "where b.label == anything and b.unit == \"px\"",
            // An attribute the term does not declare.
            "where b.colour == redd",
            // A path that no `forall` variable of the block starts.
            "where x.color == redd",
            "where color == redd",
            // The value is an attribute of a variable of the block.
            "where b.size == b.ttl",
            // Not a test of three words, as for the solver.
            "where b.color==redd",
            "where b.color == rgb(1)",
            // Inside a quoted value nothing is a test.
            "where b.label == \"b.color == redd\"",
            // An operator other than `==` and `!=`.
            "where b.size >= 1",
        ] {
            let lines = format!("  forall b : shop.Button\n  {guard}\n  must b.size == 1\n");
            assert_eq!(value_errors(&lines), Vec::new(), "{guard}");
        }
        // A type that names no term, and a spec without declarations.
        assert_eq!(
            value_errors("  forall b : shop.Link\n  where b.color == redd\n  must b.size == x\n"),
            Vec::new()
        );
        let claim = subject_claim(
            "button_rule",
            "  forall b : shop.Button\n  where b.color == redd and b.on == \"yes\"\n  must b.size == \"3\"\n",
        );
        assert!(parse_reqspec(&format!("{GLOSSARY_HEAD}{claim}")).is_ok());
    }

    /// A test is on the variable its path starts with. With several `forall`
    /// lines it is checked when exactly one line binds that name.
    #[test]
    fn guard_test_is_checked_against_the_type_of_its_own_forall_variable() {
        let two = "  forall p : shop.Panel\n  forall b : shop.Button\n";
        assert_eq!(
            value_errors(&format!(
                "{two}  where b.color == redd\n  must p.size == 1\n"
            )),
            one_error(14, REDD)
        );
        // `p` is a Panel, which is no declared term.
        assert_eq!(
            value_errors(&format!(
                "{two}  where p.color == redd\n  must p.size == 1\n"
            )),
            Vec::new()
        );
        // Two lines bind `b`: the test is of neither.
        assert_eq!(
            value_errors(
                "  forall b : shop.Button\n  forall b : shop.Panel\n  where b.color == redd\n  must b.size == 1\n"
            ),
            Vec::new()
        );
    }

    /// `claim_value_of_wrong_kind_or_outside_allowed_refused`: a value of the
    /// wrong kind on a `Bool` or an `Integer` attribute, and a value outside
    /// an `in` list, are refused on the line of the rule or of the `where`.
    #[test]
    fn claim_value_of_wrong_kind_or_outside_allowed_refused_holds_in_a_rule_and_a_where_test() {
        let not_bool = |value: &str| {
            format!("value {value:?} of attribute \"Button.on\" is not of type Bool (expected true or false)")
        };
        let not_integer = |attr: &str, value: &str| {
            format!(
                "value {value:?} of attribute \"Button.{attr}\" is not of type Integer (expected a whole number)"
            )
        };
        let quoted = |attr: &str, ty: &str, value: &str| {
            format!(
                "value {value:?} of attribute \"Button.{attr}\" is not of type {ty} (a quoted value is a String; write {value})"
            )
        };
        let not_allowed = |attr: &str, value: &str, allowed: &str| {
            format!(
                "value {value:?} of attribute \"Button.{attr}\" is not an allowed value (allowed: {allowed})"
            )
        };
        for (test, message) in [
            ("b.on == \"yes\"", not_bool("yes")),
            ("b.on == yes", not_bool("yes")),
            ("b.on == 1", not_bool("1")),
            ("b.on != 0", not_bool("0")),
            ("b.on == \"true\"", quoted("on", "Bool", "true")),
            ("b.ttl == \"1 hour\"", not_integer("ttl", "1 hour")),
            ("b.size == \"3\"", quoted("size", "Integer", "3")),
            ("b.size == 1.5", not_integer("size", "1.5")),
            ("b.size == 3.0", not_integer("size", "3.0")),
            // A number is named as it was written.
            ("b.size == 3.50", not_integer("size", "3.50")),
            ("b.size == 1e3", not_integer("size", "1e3")),
            ("b.size != true", not_integer("size", "true")),
            // An integer literal too: `007`, not `7`.
            ("b.on == 007", not_bool("007")),
            ("b.r == 007", not_allowed("r", "007", "0, 255")),
            ("b.r != +1", not_allowed("r", "+1", "0, 255")),
            ("b.r == 300", not_allowed("r", "300", "0, 255")),
            ("b.r != 1", not_allowed("r", "1", "0, 255")),
            // The kind is checked before the allowed values.
            ("b.r == \"0\"", quoted("r", "Integer", "0")),
            ("b.ratio == 3", not_allowed("ratio", "3", "1, 2.5")),
            ("b.ratio == fast", not_allowed("ratio", "fast", "1, 2.5")),
            ("b.unit == pt", not_allowed("unit", "pt", "px, em")),
            // In the enum, and not in the `in` list of the attribute.
            ("b.tone == blue", not_allowed("tone", "blue", "red, green")),
        ] {
            // In a rule, for every modality.
            for modality in ["must", "should", "may", "must_not"] {
                let lines = format!("  forall b : shop.Button\n  {modality} {test}\n");
                assert_eq!(
                    value_errors(&lines),
                    one_error(13, &message),
                    "{modality} {test}"
                );
            }
            // In a `where` test, in the forms of the enum check.
            for guard in [
                format!("where {test}"),
                format!("where ({test})"),
                format!("where b.color == red and {test}"),
                format!("where {test} or b.color == red"),
            ] {
                let lines = format!("  forall b : shop.Button\n  {guard}\n  must b.label == x\n");
                assert_eq!(value_errors(&lines), one_error(13, &message), "{guard}");
            }
            // Under a bound subject every path is an attribute of the type.
            let bare = test.strip_prefix("b.").unwrap();
            for line in [format!("must {bare}"), format!("where {bare}")] {
                let lines = format!("  subject ui.banner : Button\n  {line}\n  must label == x\n");
                assert_eq!(value_errors(&lines), one_error(13, &message), "{line}");
            }
        }
        // An enum word outside the enum keeps the message of the enum check.
        assert_eq!(
            value_errors("  forall b : Button\n  must b.tone == redd\n"),
            one_error(
                13,
                "value \"redd\" of attribute \"Button.tone\" is not in enum \"Color\"; did you mean \"red\"?"
            )
        );
        // A bound on a `Bool` or an `Integer` attribute gets the kind check
        // only.
        assert_eq!(
            value_errors("  forall b : Button\n  must b.ttl <= \"1 hour\"\n"),
            one_error(13, &not_integer("ttl", "1 hour"))
        );
        assert_eq!(
            value_errors("  forall b : Button\n  must b.size > 1.5\n"),
            one_error(13, &not_integer("size", "1.5"))
        );
    }

    #[test]
    fn values_of_the_declared_kind_and_of_the_allowed_list_are_accepted() {
        for rule in [
            "must b.on == true",
            "must_not b.on == false",
            "must b.size == 3",
            "must b.size != -1",
            "must b.size <= 10",
            "must b.r == 255",
            "must b.r != 0",
            // A bound is not compared with the allowed values.
            "must b.r <= 300",
            "must b.ratio == 1",
            "must b.ratio == 1.0",
            "must b.ratio == 2.5",
            "must b.unit == px",
            "must b.unit == \"em\"",
            "must b.tone == green",
            // `Float` and `String` without an `in` list are not checked.
            "must b.label == 3",
            "must b.label == true",
            // Operators the checks do not read.
            "must b.size contains x",
        ] {
            let lines = format!("  forall b : shop.Button\n  {rule}\n");
            assert_eq!(value_errors(&lines), Vec::new(), "{rule}");
        }
    }

    /// The reading of a value that ADR-0040 section 5 states: a quoted value
    /// is a `String`, so `"true"` is no `Bool` and `"3"` is no `Integer`.
    /// The `in` list of an `attr` line, a rule and a `where` test read a
    /// value through the same function.
    #[test]
    fn quoted_value_is_a_string_for_the_in_list_a_rule_and_a_where_test() {
        use AttributeType as T;
        let read = |ty: &T, written: &str| value_of_type(ty, parse_value(written), written);
        assert_eq!(read(&T::Bool, "true"), Some(Value::Bool(true)));
        assert_eq!(read(&T::Bool, "\"true\""), None);
        assert_eq!(read(&T::Bool, "yes"), None);
        assert_eq!(read(&T::Bool, "1"), None);
        assert_eq!(read(&T::Integer, "3"), Some(Value::Integer(3)));
        assert_eq!(read(&T::Integer, "-3"), Some(Value::Integer(-3)));
        assert_eq!(read(&T::Integer, "\"3\""), None);
        assert_eq!(read(&T::Integer, "1.5"), None);
        assert_eq!(read(&T::Integer, "true"), None);
        assert_eq!(read(&T::Float, "1"), Some(Value::Float(1.0)));
        assert_eq!(read(&T::Float, "2.5"), Some(Value::Float(2.5)));
        assert_eq!(read(&T::Float, "\"1\""), None);
        assert_eq!(
            read(&T::String, "\"3\""),
            Some(Value::String("3".to_owned()))
        );
        assert_eq!(read(&T::String, "px"), Some(Value::String("px".to_owned())));
        assert_eq!(read(&T::String, "3"), None);
        assert_eq!(
            read(&T::Enum("Color".to_owned()), "\"red\""),
            Some(Value::String("red".to_owned()))
        );
        assert_eq!(read(&T::Enum("Color".to_owned()), "3"), None);
        assert_eq!(read(&T::List, "x"), None);
        assert_eq!(read(&T::Map, "x"), None);

        // The three places agree on `"true"` and on `"3"`.
        for (ty, written, shown) in [("Bool", "\"true\"", "true"), ("Integer", "\"3\"", "3")] {
            let term =
                format!("term Knob owner omar \"A knob.\"\n  attr level : {ty} in {written}\n");
            assert_eq!(
                glossary_errors(&format!("{GLOSSARY_HEAD}{term}")),
                one_error(
                    8,
                    &format!(
                        "attr \"level\" in term \"Knob\": allowed value {shown:?} is not of type {ty}"
                    )
                )
            );
            let term = format!("term Knob owner omar \"A knob.\"\n  attr level : {ty}\n");
            let message = format!(
                "value {shown:?} of attribute \"Knob.level\" is not of type {ty} (a quoted value is a String; write {shown})"
            );
            for body in [
                format!("  forall k : Knob\n  must k.level == {written}\n"),
                format!("  forall k : Knob\n  where k.level == {written}\n  must k.x == 1\n"),
            ] {
                let claim = subject_claim("knob_rule", &body);
                assert_eq!(
                    glossary_errors(&format!("{GLOSSARY_HEAD}{claim}{term}")),
                    one_error(13, &message)
                );
            }
        }
    }

    #[test]
    fn where_tests_reads_the_equality_tests_of_a_guard_line() {
        assert_eq!(where_tests("where b.color == red"), [("b.color", "red")]);
        assert_eq!(
            where_tests("where (b.color == \"a b\") and ( b.size != (1) )"),
            [("b.color", "\"a b\""), ("b.size", "1")]
        );
        assert_eq!(
            where_tests("where b.a == x or b.b == y && b.c != z"),
            [("b.a", "x"), ("b.b", "y"), ("b.c", "z")]
        );
        assert_eq!(where_tests("where b.a == \"x)\""), [("b.a", "\"x)\"")]);
        assert_eq!(
            where_tests("where b.a == x||b.b == \"p||q\"||b.c != z"),
            [("b.a", "x"), ("b.b", "\"p||q\""), ("b.c", "z")]
        );
        for unread in [
            "where b.a",
            "where b.a ==",
            "where == x",
            "where b.a==x",
            "where b.a == rgb(1)",
            "where b.a == and",
            "where b.a >= 1",
            "where b.l == \"b.a == x\"",
        ] {
            assert_eq!(
                where_tests(unread).len(),
                usize::from(unread.contains('"')),
                "{unread}"
            );
        }
    }

    /// `claim_value_is_read_one_way_in_guard_in_list_and_rule`: a `&&`
    /// outside double quotes cuts the words of a `where` line wherever it
    /// stands, and inside double quotes it is text.
    #[test]
    fn claim_value_is_read_one_way_in_guard_in_list_and_rule_holds_for_a_glued_double_ampersand() {
        let both = [("g.k", "1"), ("g.j", "5")];
        for line in [
            "where g.k == 1 && g.j == 5",
            "where g.k == 1&&g.j == 5",
            "where g.k == 1&& g.j == 5",
            "where g.k == 1 &&g.j == 5",
            "where (g.k == 1)&&(g.j == 5)",
        ] {
            assert_eq!(where_tests(line), both, "{line}");
        }
        assert_eq!(where_tests("where g.s == \"a&&b\""), [("g.s", "\"a&&b\"")]);
        assert_eq!(
            where_tests("where g.s == \"a&&b\"&&g.k != 1"),
            [("g.s", "\"a&&b\""), ("g.k", "1")]
        );
        // A `&&` is a word, so the words on its two sides are no test.
        for line in ["where g.k == && x", "where g.k ==&&x", "where g.k &&== x"] {
            assert!(where_tests(line).is_empty(), "{line}");
        }
        // One `&` is no joint.
        assert_eq!(where_tests("where g.k == 1&g.j"), [("g.k", "1&g.j")]);

        // Each test of the glued line is checked on its declared attribute.
        let term = "term G owner omar \"g\"\n  attr k : Integer in 1, 2\n  attr j : Integer\n";
        let spec = |guard: &str| {
            let body = format!("  forall g : shop.G\n  where {guard}\n  must g.c == red\n");
            format!("{GLOSSARY_HEAD}{}{term}", subject_claim("g_rule", &body))
        };
        assert!(parse_reqspec(&spec("g.k == 1&&g.j == 5")).is_ok());
        assert!(parse_reqspec(&spec("g.k == && x")).is_ok());
        assert_eq!(
            glossary_errors(&spec("g.k == 3&&g.j == 5")),
            one_error(
                13,
                "value \"3\" of attribute \"G.k\" is not an allowed value (allowed: 1, 2)"
            )
        );
        assert_eq!(
            glossary_errors(&spec("g.k == 1&&g.j == x")),
            one_error(
                13,
                "value \"x\" of attribute \"G.j\" is not of type Integer (expected a whole number)"
            )
        );
    }

    /// `claim_value_is_read_one_way_in_guard_in_list_and_rule`: a `||`
    /// outside double quotes is a word of a `where` line wherever it stands,
    /// no path and no value of a test, and inside double quotes it is text.
    #[test]
    fn claim_value_is_read_one_way_in_guard_in_list_and_rule_holds_for_a_double_pipe_between_tests()
    {
        // A `||` is a word, so the words on its two sides are no test.
        for line in [
            "where g.k == || x",
            "where g.k ==||x",
            "where g.k ||== x",
            "where g.k == ||",
            "where || == x",
        ] {
            assert!(where_tests(line).is_empty(), "{line}");
        }
        // Between two whole tests it still joins them.
        let both = [("g.k", "x"), ("g.j", "5")];
        for line in [
            "where g.k == x || g.j == 5",
            "where g.k == x||g.j == 5",
            "where g.k == x|| g.j == 5",
            "where g.k == x ||g.j == 5",
            "where (g.k == x)||(g.j == 5)",
        ] {
            assert_eq!(where_tests(line), both, "{line}");
        }
        assert_eq!(
            where_tests("where b.a == x||b.b == \"p||q\"||b.c != z"),
            [("b.a", "x"), ("b.b", "\"p||q\""), ("b.c", "z")]
        );
        assert_eq!(where_tests("where g.s == \"a||b\""), [("g.s", "\"a||b\"")]);
        // One `|` is no joint.
        assert_eq!(where_tests("where g.k == 1|g.j"), [("g.k", "1|g.j")]);

        // A whole test beside a `||` is checked on its declared attribute;
        // the words on the two sides of a `||` are not.
        let term = "term G owner omar \"g\"\n  attr k : Integer\n  attr j : Integer\n";
        let spec = |guard: &str| {
            let body = format!("  forall g : shop.G\n  where {guard}\n  must g.c == red\n");
            format!("{GLOSSARY_HEAD}{}{term}", subject_claim("g_rule", &body))
        };
        for guard in [
            "g.k == || x",
            "g.k ==||x",
            "g.k ||== x",
            "g.k == 1||g.j == 5",
        ] {
            assert!(parse_reqspec(&spec(guard)).is_ok(), "{guard}");
        }
        for guard in ["g.k == x || g.j == 5", "g.k == x||g.j == 5"] {
            assert_eq!(
                glossary_errors(&spec(guard)),
                one_error(
                    13,
                    "value \"x\" of attribute \"G.k\" is not of type Integer (expected a whole number)"
                ),
                "{guard}"
            );
        }
    }

    /// `claim_value_is_read_one_way_in_guard_in_list_and_rule` and
    /// `claim_value_of_wrong_kind_or_outside_allowed_refused`: a whole number
    /// outside the `i64` range is an `Integer` for the one reading of a
    /// value, so the `in` list, a rule and a `where` test agree on it.
    #[test]
    fn claim_value_is_read_one_way_in_guard_in_list_and_rule_holds_for_a_large_whole_number() {
        use AttributeType as T;
        const LARGE: &str = "18446744073709551615";
        let read = |ty: &T, written: &str| value_of_type(ty, parse_value(written), written);
        for written in [LARGE, "-18446744073709551615", "+18446744073709551615"] {
            assert!(
                matches!(read(&T::Integer, written), Some(Value::Float(_))),
                "{written}"
            );
        }
        assert_eq!(read(&T::Integer, "+3"), Some(Value::Integer(3)));
        for written in [
            "1.5", "1e30", "inf", "-inf", "nan", "\"3\"", "+", "-", "1_000",
        ] {
            assert_eq!(read(&T::Integer, written), None, "{written}");
        }
        assert_eq!(read(&T::Bool, LARGE), None);
        assert!(is_integer_literal("007"));
        assert!(!is_integer_literal(""));
        assert!(!is_integer_literal("1.0"));

        let term =
            |allowed: &str| format!("term G owner omar \"g\"\n  attr f : Integer in {allowed}\n");
        let spec = |body: &str| {
            format!(
                "{GLOSSARY_HEAD}{}{}",
                subject_claim("g_rule", body),
                term(LARGE)
            )
        };
        let rule = |value: &str| format!("  forall g : shop.G\n  must g.f == {value}\n");
        let guard =
            |value: &str| format!("  forall g : shop.G\n  where g.f == {value}\n  must g.c == 1\n");
        // Accepted in the `in` list, in a rule and in a `where` test.
        let doc = parse_reqspec(&spec(&rule(LARGE))).unwrap();
        assert!(matches!(
            doc.terms[0].attributes[0].allowed[..],
            [Value::Float(_)]
        ));
        assert_eq!(doc.terms[0].attributes[0].allowed_written, [LARGE]);
        assert!(parse_reqspec(&spec(&guard(LARGE))).is_ok());
        // Another whole number outside the range is not allowed, and the
        // message shows the allowed one as written.
        let message = "value \"9223372036854775808\" of attribute \"G.f\" is not an allowed value (allowed: 18446744073709551615)";
        for body in [rule("9223372036854775808"), guard("9223372036854775808")] {
            assert_eq!(glossary_errors(&spec(&body)), one_error(13, message));
        }
        // The hint for a quoted large whole number: the quoted text is a
        // `String`, and the hint names the number to write in its place.
        let message = "value \"18446744073709551615\" of attribute \"G.f\" is not of type Integer (a quoted value is a String; write 18446744073709551615)";
        let quoted = format!("\"{LARGE}\"");
        for body in [rule(&quoted), guard(&quoted)] {
            assert_eq!(glossary_errors(&spec(&body)), one_error(13, message));
        }
        // A whole number inside the range next to it is shown as before.
        let mixed = format!(
            "{GLOSSARY_HEAD}{}{}",
            subject_claim("g_rule", &rule("8")),
            term("-5, 18446744073709551615, 007")
        );
        assert_eq!(
            glossary_errors(&mixed),
            one_error(
                13,
                "value \"8\" of attribute \"G.f\" is not an allowed value (allowed: -5, 18446744073709551615, 7)"
            )
        );

        // The `in` list of an `Integer` refuses what is no integer literal,
        // and the same whole number twice.
        for (allowed, shown) in [
            ("1.5", "1.5"),
            ("1e30", "1e30"),
            ("inf", "inf"),
            ("\"3\"", "3"),
        ] {
            assert_eq!(
                glossary_errors(&format!("{GLOSSARY_HEAD}{}", term(allowed))),
                one_error(
                    8,
                    &format!(
                        "attr \"f\" in term \"G\": allowed value {shown:?} is not of type Integer"
                    )
                )
            );
        }
        for (allowed, shown) in [
            ("7, 7", "7"),
            ("18446744073709551615, 18446744073709551615", LARGE),
            // Two literals that are one float are a duplicate: the message
            // shows the second one.
            (
                "18446744073709551615, 18446744073709551616",
                "18446744073709551616",
            ),
        ] {
            assert_eq!(
                glossary_errors(&format!("{GLOSSARY_HEAD}{}", term(allowed))),
                one_error(
                    8,
                    &format!("attr \"f\" in term \"G\": duplicate allowed value {shown:?}")
                )
            );
        }
    }

    /// `claim_value_is_read_one_way_in_guard_in_list_and_rule`: the bare
    /// word `or` in any letter case is a joint of a `where` line, no path
    /// and no value of a test, as the solver reads it; a quoted `"OR"` and
    /// a longer bare word that only holds the letters are values.
    #[test]
    fn where_tests_reads_or_in_any_letter_case_as_a_joint() {
        // The words on the two sides of an `or` are no test.
        for or in ["or", "OR", "Or", "oR"] {
            for line in [
                format!("where g.k == {or} x"),
                format!("where g.k == ({or}) x"),
                format!("where {or} == x"),
                format!("where g.k == {or}"),
            ] {
                assert!(where_tests(&line).is_empty(), "{line}");
            }
            // Between two whole tests it still joins them.
            let line = format!("where g.k == 1 {or} g.j == 5");
            assert_eq!(where_tests(&line), [("g.k", "1"), ("g.j", "5")], "{line}");
            let line = format!("where (g.k == 1) {or} (g.j != 5)");
            assert_eq!(where_tests(&line), [("g.k", "1"), ("g.j", "5")], "{line}");
        }
        // A quoted `or` is a value in any letter case.
        for value in ["\"OR\"", "\"Or\"", "\"or\""] {
            let line = format!("where g.s == {value}");
            assert_eq!(where_tests(&line), [("g.s", value)], "{line}");
        }
        // A longer bare word that only holds the letters is a value or a path.
        for value in ["order", "ORDER", "x.OR", "OR.x", "ORx"] {
            let line = format!("where g.s == {value}");
            assert_eq!(where_tests(&line), [("g.s", value)], "{line}");
            let line = format!("where {value} == 1");
            assert_eq!(where_tests(&line), [(value, "1")], "{line}");
        }
        // `and` is a joint in lower case only.
        assert!(where_tests("where g.k == and x").is_empty());
        assert_eq!(where_tests("where g.k == AND x"), [("g.k", "AND")]);
    }
}
