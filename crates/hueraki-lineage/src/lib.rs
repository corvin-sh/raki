//! Requirement and ETL/ELT lineage graph.
//!
//! The graph is intentionally not tied to one data-lineage vendor. OpenLineage,
//! dbt manifests, Airflow DAGs, warehouse catalogs, ReqSpec source provenance,
//! and solver conflicts all reduce to typed nodes plus directed relations.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use hueraki_core::{AssertionOperator, Claim, Conflict, SourceArtifact, SourceSegment, Value};

/// Lineage node category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LineageNodeKind {
    SourceArtifact,
    SourceSegment,
    Claim,
    Assertion,
    Owner,
    Conflict,
    Dataset,
    Column,
    Job,
    Oracle,
}

impl fmt::Display for LineageNodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LineageNodeKind::SourceArtifact => "source_artifact",
            LineageNodeKind::SourceSegment => "source_segment",
            LineageNodeKind::Claim => "claim",
            LineageNodeKind::Assertion => "assertion",
            LineageNodeKind::Owner => "owner",
            LineageNodeKind::Conflict => "conflict",
            LineageNodeKind::Dataset => "dataset",
            LineageNodeKind::Column => "column",
            LineageNodeKind::Job => "job",
            LineageNodeKind::Oracle => "oracle",
        })
    }
}

/// Stable lineage node id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineageNodeId(String);

impl LineageNodeId {
    /// Create a node id under a namespace.
    pub fn new(kind: LineageNodeKind, key: impl AsRef<str>) -> Self {
        Self(format!("{}:{}", kind, key.as_ref()))
    }

    /// Create a node id from an already namespaced string.
    pub fn from_raw(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrow as string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for LineageNodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A graph node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNode {
    pub id: LineageNodeId,
    pub kind: LineageNodeKind,
    pub label: String,
}

impl LineageNode {
    /// Create a graph node.
    pub fn new(kind: LineageNodeKind, key: impl AsRef<str>, label: impl Into<String>) -> Self {
        Self {
            id: LineageNodeId::new(kind, key.as_ref()),
            kind,
            label: label.into(),
        }
    }
}

/// Directed lineage relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LineageRelation {
    Contains,
    Provenance,
    Owns,
    DerivesFrom,
    DependsOn,
    Consumes,
    Produces,
    ConflictsWith,
    RequiresDecision,
}

impl fmt::Display for LineageRelation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LineageRelation::Contains => "contains",
            LineageRelation::Provenance => "provenance",
            LineageRelation::Owns => "owns",
            LineageRelation::DerivesFrom => "derives_from",
            LineageRelation::DependsOn => "depends_on",
            LineageRelation::Consumes => "consumes",
            LineageRelation::Produces => "produces",
            LineageRelation::ConflictsWith => "conflicts_with",
            LineageRelation::RequiresDecision => "requires_decision",
        })
    }
}

/// Directed lineage edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageEdge {
    pub from: LineageNodeId,
    pub to: LineageNodeId,
    pub relation: LineageRelation,
    pub label: Option<String>,
}

/// A complete requirement/data lineage graph.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequirementLineageGraph {
    nodes: BTreeMap<LineageNodeId, LineageNode>,
    edges: Vec<LineageEdge>,
}

impl RequirementLineageGraph {
    /// Create an empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or update a node.
    pub fn upsert_node(&mut self, node: LineageNode) -> LineageNodeId {
        let id = node.id.clone();
        self.nodes.insert(id.clone(), node);
        id
    }

    /// Add a directed edge. Duplicate edges are ignored.
    pub fn add_edge(
        &mut self,
        from: LineageNodeId,
        to: LineageNodeId,
        relation: LineageRelation,
        label: Option<String>,
    ) {
        let edge = LineageEdge {
            from,
            to,
            relation,
            label,
        };
        if !self.edges.contains(&edge) {
            self.edges.push(edge);
        }
    }

    /// Return nodes in stable order.
    pub fn nodes(&self) -> impl Iterator<Item = &LineageNode> {
        self.nodes.values()
    }

    /// Return edges in insertion order.
    pub fn edges(&self) -> &[LineageEdge] {
        &self.edges
    }

    /// Return a node by id.
    pub fn node(&self, id: &LineageNodeId) -> Option<&LineageNode> {
        self.nodes.get(id)
    }

    /// Downstream reachable nodes from a starting node.
    pub fn downstream(&self, start: &LineageNodeId) -> Vec<LineageNodeId> {
        self.reachable(start, Direction::Forward)
    }

    /// Upstream reachable nodes from a starting node.
    pub fn upstream(&self, start: &LineageNodeId) -> Vec<LineageNodeId> {
        self.reachable(start, Direction::Backward)
    }

    /// All edges touching one node.
    pub fn edges_for(&self, id: &LineageNodeId) -> Vec<&LineageEdge> {
        self.edges
            .iter()
            .filter(|edge| &edge.from == id || &edge.to == id)
            .collect()
    }

    fn reachable(&self, start: &LineageNodeId, direction: Direction) -> Vec<LineageNodeId> {
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::from([start.clone()]);
        while let Some(current) = queue.pop_front() {
            for edge in &self.edges {
                let next = match direction {
                    Direction::Forward if edge.from == current => Some(edge.to.clone()),
                    Direction::Backward if edge.to == current => Some(edge.from.clone()),
                    _ => None,
                };
                if let Some(next) = next {
                    if seen.insert(next.clone()) {
                        queue.push_back(next);
                    }
                }
            }
        }
        seen.remove(start);
        seen.into_iter().collect()
    }
}

#[derive(Debug, Clone, Copy)]
enum Direction {
    Forward,
    Backward,
}

/// Build a graph from source artifacts, source segments, claims, and conflicts.
pub fn build_requirement_lineage(
    artifacts: &[SourceArtifact],
    segments: &[SourceSegment],
    claims: &[Claim],
    conflicts: &[Conflict],
) -> RequirementLineageGraph {
    let mut graph = RequirementLineageGraph::new();

    for artifact in artifacts {
        graph.upsert_node(LineageNode::new(
            LineageNodeKind::SourceArtifact,
            artifact.id.to_string(),
            artifact.uri.clone(),
        ));
    }
    for segment in segments {
        let segment_node = graph.upsert_node(LineageNode::new(
            LineageNodeKind::SourceSegment,
            segment.id.to_string(),
            segment.id.to_string(),
        ));
        let artifact_node = LineageNodeId::new(
            LineageNodeKind::SourceArtifact,
            segment.artifact_id.to_string(),
        );
        graph.add_edge(
            artifact_node,
            segment_node,
            LineageRelation::Contains,
            Some("artifact contains segment".to_owned()),
        );
    }

    for claim in claims {
        add_claim(&mut graph, claim);
    }
    for conflict in conflicts {
        add_conflict(&mut graph, conflict);
    }

    graph
}

fn add_claim(graph: &mut RequirementLineageGraph, claim: &Claim) {
    let claim_node = graph.upsert_node(LineageNode::new(
        LineageNodeKind::Claim,
        claim.id.to_string(),
        claim.title.clone(),
    ));
    let owner_node = graph.upsert_node(LineageNode::new(
        LineageNodeKind::Owner,
        claim.owner.email.clone(),
        claim.owner.email.clone(),
    ));
    graph.add_edge(
        owner_node,
        claim_node.clone(),
        LineageRelation::Owns,
        Some("owner is accountable for claim".to_owned()),
    );
    for span in &claim.source_spans {
        let artifact_node = LineageNodeId::new(
            LineageNodeKind::SourceArtifact,
            span.artifact_id.to_string(),
        );
        let segment_node =
            LineageNodeId::new(LineageNodeKind::SourceSegment, span.segment_id.to_string());
        graph.add_edge(
            artifact_node,
            claim_node.clone(),
            LineageRelation::Provenance,
            None,
        );
        graph.add_edge(
            segment_node,
            claim_node.clone(),
            LineageRelation::Provenance,
            None,
        );
    }
    for assertion in &claim.assertions {
        let assertion_label = format!("{}::{}", claim.id, assertion.id);
        let assertion_node = graph.upsert_node(LineageNode::new(
            LineageNodeKind::Assertion,
            assertion_label.clone(),
            assertion.property.clone(),
        ));
        graph.add_edge(
            claim_node.clone(),
            assertion_node.clone(),
            LineageRelation::Contains,
            None,
        );
        for span in &assertion.source_spans {
            let segment_node =
                LineageNodeId::new(LineageNodeKind::SourceSegment, span.segment_id.to_string());
            graph.add_edge(
                segment_node,
                assertion_node.clone(),
                LineageRelation::Provenance,
                None,
            );
        }
        if assertion.operator == AssertionOperator::DerivesFrom {
            add_data_lineage_assertion(graph, &assertion.property, &assertion.value);
            let output_node = lineage_value_node(&assertion.property);
            graph.add_edge(
                output_node,
                assertion_node.clone(),
                LineageRelation::DependsOn,
                Some("assertion constrains derived output".to_owned()),
            );
        }
    }
}

fn add_conflict(graph: &mut RequirementLineageGraph, conflict: &Conflict) {
    let conflict_node = graph.upsert_node(LineageNode::new(
        LineageNodeKind::Conflict,
        conflict.id.to_string(),
        conflict.explanation.clone(),
    ));
    for claim_id in &conflict.claims {
        let claim_node = LineageNodeId::new(LineageNodeKind::Claim, claim_id.to_string());
        graph.add_edge(
            claim_node,
            conflict_node.clone(),
            LineageRelation::ConflictsWith,
            None,
        );
    }
    for owner in &conflict.decision_required_from {
        let owner_node = graph.upsert_node(LineageNode::new(
            LineageNodeKind::Owner,
            owner.email.clone(),
            owner.email.clone(),
        ));
        graph.add_edge(
            conflict_node.clone(),
            owner_node,
            LineageRelation::RequiresDecision,
            None,
        );
    }
}

fn add_data_lineage_assertion(graph: &mut RequirementLineageGraph, output: &str, input: &Value) {
    let output_node = lineage_value_node(output);
    graph.upsert_node(LineageNode {
        id: output_node.clone(),
        kind: classify_data_node(output),
        label: output.to_owned(),
    });

    for input_key in lineage_inputs(input) {
        let input_node = lineage_value_node(&input_key);
        graph.upsert_node(LineageNode {
            id: input_node.clone(),
            kind: classify_data_node(&input_key),
            label: input_key,
        });
        graph.add_edge(
            input_node,
            output_node.clone(),
            LineageRelation::DerivesFrom,
            None,
        );
    }
}

fn lineage_value_node(value: &str) -> LineageNodeId {
    LineageNodeId::new(classify_data_node(value), strip_lineage_wrapper(value))
}

fn lineage_inputs(value: &Value) -> Vec<String> {
    match value {
        Value::String(value) => vec![value.clone()],
        Value::List(values) => values.iter().flat_map(lineage_inputs).collect(),
        _ => Vec::new(),
    }
}

fn classify_data_node(value: &str) -> LineageNodeKind {
    if strip_lineage_wrapper(value).contains('.') {
        LineageNodeKind::Column
    } else {
        LineageNodeKind::Dataset
    }
}

fn strip_lineage_wrapper(value: &str) -> String {
    value
        .trim()
        .strip_prefix("lineage.column(\"")
        .and_then(|rest| rest.strip_suffix("\")"))
        .unwrap_or_else(|| value.trim())
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hueraki_core::{
        ArtifactId, Assertion, AssertionId, ClaimId, ClaimStatus, OwnerRef, PriorityRank, Profile,
        SegmentId, SourceLocator, SourceOriginKind, SourceSpan,
    };

    fn artifact() -> SourceArtifact {
        SourceArtifact::new(
            ArtifactId::new("artifact_docs").unwrap(),
            SourceOriginKind::Markdown,
            "docs/data.md",
            "sha256:a",
        )
        .unwrap()
    }

    fn segment() -> SourceSegment {
        SourceSegment::new(
            SegmentId::new("segment_docs").unwrap(),
            ArtifactId::new("artifact_docs").unwrap(),
            SourceLocator::Markdown {
                heading_path: Vec::new(),
                line_start: 1,
                line_end: 3,
            },
        )
        .unwrap()
    }

    fn claim() -> Claim {
        let mut claim = Claim::new(
            ClaimId::new("claim_lineage").unwrap(),
            "Owner mart lineage",
            PriorityRank::P1,
            OwnerRef::new("data@example.com").unwrap(),
        )
        .unwrap();
        claim.status = ClaimStatus::Accepted;
        claim.scope.insert("source", "docs").unwrap();
        claim.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_docs").unwrap(),
            SegmentId::new("segment_docs").unwrap(),
        ));
        let mut assertion = Assertion::new(
            AssertionId::new("assertion_owner").unwrap(),
            Profile::DataLineage,
            "lineage.column(\"mart.current_claims.owner_email\")",
            AssertionOperator::DerivesFrom,
            Value::String("lineage.column(\"attr_Person_email.value\")".to_owned()),
        )
        .unwrap();
        assertion.add_source_span(SourceSpan::new(
            ArtifactId::new("artifact_docs").unwrap(),
            SegmentId::new("segment_docs").unwrap(),
        ));
        claim.add_assertion(assertion);
        claim
    }

    #[test]
    fn builds_requirement_and_data_lineage_graph() {
        let graph = build_requirement_lineage(&[artifact()], &[segment()], &[claim()], &[]);
        assert!(graph
            .nodes()
            .any(|node| node.id.as_str() == "claim:claim_lineage"));
        assert!(graph.edges().iter().any(|edge| {
            edge.relation == LineageRelation::DerivesFrom
                && edge.from.as_str() == "column:attr_Person_email.value"
                && edge.to.as_str() == "column:mart.current_claims.owner_email"
        }));
    }

    #[test]
    fn downstream_from_source_segment_reaches_claim_and_assertion() {
        let graph = build_requirement_lineage(&[artifact()], &[segment()], &[claim()], &[]);
        let start = LineageNodeId::new(LineageNodeKind::SourceSegment, "segment_docs");
        let downstream = graph.downstream(&start);
        assert!(downstream
            .iter()
            .any(|id| id.as_str() == "claim:claim_lineage"));
        assert!(downstream
            .iter()
            .any(|id| id.as_str() == "assertion:claim_lineage::assertion_owner"));
    }

    #[test]
    fn conflict_edges_route_to_owner() {
        let conflict = Conflict {
            id: hueraki_core::ConflictId::new("conflict_lineage").unwrap(),
            kind: hueraki_core::ConflictKind::HardContradiction,
            claims: vec![ClaimId::new("claim_lineage").unwrap()],
            assertion_labels: vec!["claim_lineage::assertion_owner".to_owned()],
            decision_required_from: vec![OwnerRef::new("data@example.com").unwrap()],
            explanation: "lineage contradiction".to_owned(),
        };
        let graph = build_requirement_lineage(&[], &[], &[claim()], &[conflict]);
        assert!(graph.edges().iter().any(|edge| {
            edge.relation == LineageRelation::RequiresDecision
                && edge.to.as_str() == "owner:data@example.com"
        }));
    }

    // -----------------------------------------------------------------------
    // Issue #257 (self-reversal step 7, batch 6): evidence for the lineage
    // claims. Each test pins the behaviour the code has today.
    // -----------------------------------------------------------------------

    fn raw(id: &str) -> LineageNodeId {
        LineageNodeId::from_raw(id)
    }

    fn ids(list: &[LineageNodeId]) -> Vec<&str> {
        list.iter().map(LineageNodeId::as_str).collect()
    }

    #[test]
    fn node_ids_are_kind_colon_key_and_from_raw_is_verbatim() {
        let kinds = [
            LineageNodeKind::SourceArtifact,
            LineageNodeKind::SourceSegment,
            LineageNodeKind::Claim,
            LineageNodeKind::Assertion,
            LineageNodeKind::Owner,
            LineageNodeKind::Conflict,
            LineageNodeKind::Dataset,
            LineageNodeKind::Column,
            LineageNodeKind::Job,
            LineageNodeKind::Oracle,
        ];
        let got: Vec<String> = kinds
            .iter()
            .map(|kind| LineageNodeId::new(*kind, "k").to_string())
            .collect();
        assert_eq!(
            got,
            vec![
                "source_artifact:k",
                "source_segment:k",
                "claim:k",
                "assertion:k",
                "owner:k",
                "conflict:k",
                "dataset:k",
                "column:k",
                "job:k",
                "oracle:k",
            ]
        );
        // The key is taken as is, colons included.
        assert_eq!(
            LineageNodeId::new(LineageNodeKind::Assertion, "c::a").as_str(),
            "assertion:c::a"
        );
        // from_raw keeps the string verbatim: no namespace is added or parsed.
        assert_eq!(raw("no namespace").as_str(), "no namespace");
        assert_eq!(
            raw("claim:claim_x"),
            LineageNodeId::new(LineageNodeKind::Claim, "claim_x")
        );
        let node = LineageNode::new(LineageNodeKind::Owner, "a@example.com", "Alice");
        assert_eq!(node.id.as_str(), "owner:a@example.com");
        assert_eq!(node.kind, LineageNodeKind::Owner);
        assert_eq!(node.label, "Alice");

        let relations: Vec<String> = [
            LineageRelation::Contains,
            LineageRelation::Provenance,
            LineageRelation::Owns,
            LineageRelation::DerivesFrom,
            LineageRelation::DependsOn,
            LineageRelation::Consumes,
            LineageRelation::Produces,
            LineageRelation::ConflictsWith,
            LineageRelation::RequiresDecision,
        ]
        .iter()
        .map(|r| r.to_string())
        .collect();
        assert_eq!(
            relations,
            vec![
                "contains",
                "provenance",
                "owns",
                "derives_from",
                "depends_on",
                "consumes",
                "produces",
                "conflicts_with",
                "requires_decision",
            ]
        );
    }

    #[test]
    fn upsert_replaces_by_id_and_add_edge_ignores_an_equal_edge() {
        let mut graph = RequirementLineageGraph::new();
        let b = graph.upsert_node(LineageNode::new(LineageNodeKind::Job, "b", "first"));
        assert_eq!(b.as_str(), "job:b");
        let a = graph.upsert_node(LineageNode::new(LineageNodeKind::Job, "a", "a"));
        let again = graph.upsert_node(LineageNode::new(LineageNodeKind::Job, "b", "second"));
        assert_eq!(again, b);
        // nodes(): one per id, in id order; the later upsert won.
        let nodes: Vec<(&str, &str)> = graph
            .nodes()
            .map(|n| (n.id.as_str(), n.label.as_str()))
            .collect();
        assert_eq!(nodes, vec![("job:a", "a"), ("job:b", "second")]);
        assert_eq!(graph.node(&b).map(|n| n.label.as_str()), Some("second"));
        assert_eq!(graph.node(&raw("job:none")), None);

        graph.add_edge(b.clone(), a.clone(), LineageRelation::Consumes, None);
        graph.add_edge(a.clone(), b.clone(), LineageRelation::Produces, None);
        // Equal on from, to, relation and label: ignored.
        graph.add_edge(b.clone(), a.clone(), LineageRelation::Consumes, None);
        // A different label, or a different relation, is another edge.
        graph.add_edge(
            b.clone(),
            a.clone(),
            LineageRelation::Consumes,
            Some("x".to_owned()),
        );
        graph.add_edge(b.clone(), a.clone(), LineageRelation::DependsOn, None);
        // An edge may name an id that has no node.
        graph.add_edge(
            raw("dataset:ghost"),
            a.clone(),
            LineageRelation::Produces,
            None,
        );
        let edges: Vec<(&str, &str, LineageRelation, Option<&str>)> = graph
            .edges()
            .iter()
            .map(|e| {
                (
                    e.from.as_str(),
                    e.to.as_str(),
                    e.relation,
                    e.label.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            edges,
            vec![
                ("job:b", "job:a", LineageRelation::Consumes, None),
                ("job:a", "job:b", LineageRelation::Produces, None),
                ("job:b", "job:a", LineageRelation::Consumes, Some("x")),
                ("job:b", "job:a", LineageRelation::DependsOn, None),
                ("dataset:ghost", "job:a", LineageRelation::Produces, None),
            ]
        );
        assert_eq!(graph.nodes().count(), 2);
    }

    #[test]
    fn downstream_and_upstream_are_sorted_transitive_reach_without_start() {
        let mut graph = RequirementLineageGraph::new();
        // d -> b -> c, b -> a, e -> b, and a cycle c -> d.
        for (from, to) in [
            ("job:d", "job:b"),
            ("job:b", "job:c"),
            ("job:b", "job:a"),
            ("job:e", "job:b"),
            ("job:c", "job:d"),
            ("job:x", "job:y"),
        ] {
            graph.add_edge(raw(from), raw(to), LineageRelation::DependsOn, None);
        }
        assert_eq!(
            ids(&graph.downstream(&raw("job:b"))),
            vec!["job:a", "job:c", "job:d"]
        );
        assert_eq!(
            ids(&graph.upstream(&raw("job:b"))),
            vec!["job:c", "job:d", "job:e"]
        );
        assert_eq!(ids(&graph.downstream(&raw("job:a"))), Vec::<&str>::new());
        assert_eq!(ids(&graph.upstream(&raw("job:y"))), vec!["job:x"]);
        // A self loop ends too, and the start is still left out.
        graph.add_edge(raw("job:s"), raw("job:s"), LineageRelation::DependsOn, None);
        assert!(graph.downstream(&raw("job:s")).is_empty());
        assert!(graph.upstream(&raw("job:s")).is_empty());
        // An unknown id reaches nothing.
        assert!(graph.downstream(&raw("job:unknown")).is_empty());
    }

    #[test]
    fn edges_for_lists_every_edge_touching_the_node_in_insertion_order() {
        let mut graph = RequirementLineageGraph::new();
        graph.add_edge(raw("a"), raw("b"), LineageRelation::Owns, None);
        graph.add_edge(raw("c"), raw("d"), LineageRelation::Owns, None);
        graph.add_edge(raw("c"), raw("a"), LineageRelation::Contains, None);
        graph.add_edge(raw("a"), raw("a"), LineageRelation::DependsOn, None);
        let touching: Vec<(&str, &str)> = graph
            .edges_for(&raw("a"))
            .into_iter()
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect();
        assert_eq!(touching, vec![("a", "b"), ("c", "a"), ("a", "a")]);
        assert!(graph.edges_for(&raw("z")).is_empty());
    }

    #[test]
    fn build_maps_sources_owner_claim_assertion_and_conflict_edges() {
        let conflict = Conflict {
            id: hueraki_core::ConflictId::new("conflict_lineage").unwrap(),
            kind: hueraki_core::ConflictKind::HardContradiction,
            claims: vec![ClaimId::new("claim_lineage").unwrap()],
            assertion_labels: Vec::new(),
            decision_required_from: vec![OwnerRef::new("ops@example.com").unwrap()],
            explanation: "lineage contradiction".to_owned(),
        };
        let graph = build_requirement_lineage(&[artifact()], &[segment()], &[claim()], &[conflict]);
        let edges: Vec<(&str, &str, LineageRelation, Option<&str>)> = graph
            .edges()
            .iter()
            .map(|e| {
                (
                    e.from.as_str(),
                    e.to.as_str(),
                    e.relation,
                    e.label.as_deref(),
                )
            })
            .collect();
        let assertion = "assertion:claim_lineage::assertion_owner";
        assert_eq!(
            edges,
            vec![
                (
                    "source_artifact:artifact_docs",
                    "source_segment:segment_docs",
                    LineageRelation::Contains,
                    Some("artifact contains segment"),
                ),
                (
                    "owner:data@example.com",
                    "claim:claim_lineage",
                    LineageRelation::Owns,
                    Some("owner is accountable for claim"),
                ),
                (
                    "source_artifact:artifact_docs",
                    "claim:claim_lineage",
                    LineageRelation::Provenance,
                    None,
                ),
                (
                    "source_segment:segment_docs",
                    "claim:claim_lineage",
                    LineageRelation::Provenance,
                    None,
                ),
                (
                    "claim:claim_lineage",
                    assertion,
                    LineageRelation::Contains,
                    None,
                ),
                (
                    "source_segment:segment_docs",
                    assertion,
                    LineageRelation::Provenance,
                    None,
                ),
                (
                    "column:attr_Person_email.value",
                    "column:mart.current_claims.owner_email",
                    LineageRelation::DerivesFrom,
                    None,
                ),
                (
                    "column:mart.current_claims.owner_email",
                    assertion,
                    LineageRelation::DependsOn,
                    Some("assertion constrains derived output"),
                ),
                (
                    "claim:claim_lineage",
                    "conflict:conflict_lineage",
                    LineageRelation::ConflictsWith,
                    None,
                ),
                (
                    "conflict:conflict_lineage",
                    "owner:ops@example.com",
                    LineageRelation::RequiresDecision,
                    None,
                ),
            ]
        );
        let nodes: Vec<(&str, LineageNodeKind, &str)> = graph
            .nodes()
            .map(|n| (n.id.as_str(), n.kind, n.label.as_str()))
            .collect();
        assert_eq!(
            nodes,
            vec![
                (
                    "assertion:claim_lineage::assertion_owner",
                    LineageNodeKind::Assertion,
                    "lineage.column(\"mart.current_claims.owner_email\")",
                ),
                (
                    "claim:claim_lineage",
                    LineageNodeKind::Claim,
                    "Owner mart lineage",
                ),
                (
                    "column:attr_Person_email.value",
                    LineageNodeKind::Column,
                    "lineage.column(\"attr_Person_email.value\")",
                ),
                (
                    "column:mart.current_claims.owner_email",
                    LineageNodeKind::Column,
                    "lineage.column(\"mart.current_claims.owner_email\")",
                ),
                (
                    "conflict:conflict_lineage",
                    LineageNodeKind::Conflict,
                    "lineage contradiction",
                ),
                (
                    "owner:data@example.com",
                    LineageNodeKind::Owner,
                    "data@example.com",
                ),
                (
                    "owner:ops@example.com",
                    LineageNodeKind::Owner,
                    "ops@example.com",
                ),
                (
                    "source_artifact:artifact_docs",
                    LineageNodeKind::SourceArtifact,
                    "docs/data.md",
                ),
                (
                    "source_segment:segment_docs",
                    LineageNodeKind::SourceSegment,
                    "segment_docs",
                ),
            ]
        );
    }

    #[test]
    fn derives_from_adds_dataset_or_column_nodes_and_other_operators_add_none() {
        let mut claim = Claim::new(
            ClaimId::new("claim_marts").unwrap(),
            "Marts",
            PriorityRank::P2,
            OwnerRef::new("data@example.com").unwrap(),
        )
        .unwrap();
        claim.add_assertion(
            Assertion::new(
                AssertionId::new("assertion_orders").unwrap(),
                Profile::DataLineage,
                "orders_mart",
                AssertionOperator::DerivesFrom,
                Value::List(vec![
                    Value::String("raw_orders".to_owned()),
                    Value::String(" lineage.column(\"raw.customers.id\") ".to_owned()),
                    Value::Integer(7),
                ]),
            )
            .unwrap(),
        );
        claim.add_assertion(
            Assertion::new(
                AssertionId::new("assertion_plain").unwrap(),
                Profile::DataLineage,
                "plain.column",
                AssertionOperator::Equals,
                Value::String("other.column".to_owned()),
            )
            .unwrap(),
        );
        let graph = build_requirement_lineage(&[], &[], &[claim], &[]);
        let data: Vec<(&str, LineageNodeKind)> = graph
            .nodes()
            .filter(|n| matches!(n.kind, LineageNodeKind::Dataset | LineageNodeKind::Column))
            .map(|n| (n.id.as_str(), n.kind))
            .collect();
        assert_eq!(
            data,
            vec![
                ("column:raw.customers.id", LineageNodeKind::Column),
                ("dataset:orders_mart", LineageNodeKind::Dataset),
                ("dataset:raw_orders", LineageNodeKind::Dataset),
            ]
        );
        let derived: Vec<(&str, &str, LineageRelation)> = graph
            .edges()
            .iter()
            .filter(|e| {
                matches!(
                    e.relation,
                    LineageRelation::DerivesFrom | LineageRelation::DependsOn
                )
            })
            .map(|e| (e.from.as_str(), e.to.as_str(), e.relation))
            .collect();
        assert_eq!(
            derived,
            vec![
                (
                    "dataset:raw_orders",
                    "dataset:orders_mart",
                    LineageRelation::DerivesFrom
                ),
                (
                    "column:raw.customers.id",
                    "dataset:orders_mart",
                    LineageRelation::DerivesFrom
                ),
                (
                    "dataset:orders_mart",
                    "assertion:claim_marts::assertion_orders",
                    LineageRelation::DependsOn
                ),
            ]
        );
    }
}
