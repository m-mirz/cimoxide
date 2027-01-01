use std::collections::HashMap;

/// A single value in a SHACL constraint payload.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum ShaclValue {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    List(Vec<String>),
    /// Nested sub-shape branches for sh:or / sh:and / sh:xone.
    /// Each inner Vec is one branch; each branch is a list of constraints.
    Shapes(Vec<Vec<ConstraintInfo>>),
}

impl ShaclValue {
    pub fn as_str(&self) -> Option<&str> {
        if let ShaclValue::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        if let ShaclValue::Int(n) = self {
            Some(*n)
        } else {
            None
        }
    }
    pub fn as_float(&self) -> Option<f64> {
        match self {
            ShaclValue::Float(f) => Some(*f),
            ShaclValue::Int(n) => Some(*n as f64),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&Vec<String>> {
        if let ShaclValue::List(v) = self {
            Some(v)
        } else {
            None
        }
    }
    pub fn as_shapes(&self) -> Option<&Vec<Vec<ConstraintInfo>>> {
        if let ShaclValue::Shapes(v) = self {
            Some(v)
        } else {
            None
        }
    }
}

/// One constraint on a property shape (e.g. sh:minCount, sh:in, sh:pattern).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ConstraintInfo {
    /// SHACL property path as simplified IRI segments (e.g. ["cim:ACLineSegment.r"]).
    pub path: Vec<String>,
    /// sh:severity simplified (e.g. "sh:Violation", "sh:Warning").
    pub severity: String,
    pub message: String,
    /// sh:name value — structured human-readable rule name (e.g. "C:301:EQ:ACLineSegment.r:valueRange").
    pub name: String,
    pub description: String,
    /// SHACL constraint component (e.g. "sh:RequiredConstraintComponent").
    pub component: String,
    /// Component-specific payload keyed by simplified predicate name.
    pub payload: HashMap<String, ShaclValue>,
    /// Shape IRI used as the machine-readable rule identifier (e.g. "equ:ACLineSegment.r-valueRange").
    pub rule_id: String,
}

/// Payload key on `sh:in` / `sh:hasValue` constraints: the values that were
/// string literals in the TTL rather than IRIs.
///
/// Both flatten to `String` in the `in` / `hasValue` payload, and the
/// difference decides how a value compares against decoded data: the decoder
/// keeps element text verbatim but stores an `rdf:resource` as its fragment.
/// Without it, `"urn:ogc:def:crs:EPSG::4326"` was cut to `4326` like an IRI.
pub const LITERALS: &str = "literals";

/// Payload key on node-level `sh:and` / `sh:or` / `sh:xone` constraints: the
/// predicates a branch used that [`ConstraintInfo`] branches cannot carry
/// (`sh:class`, `sh:not`, `sh:datatype`, ...). Non-empty means the branches as
/// imported are weaker than the schema's, so the combination must not run.
pub const UNSUPPORTED: &str = "unsupported";

/// Payload key on node-level `sh:and` / `sh:or` / `sh:xone` constraints: the
/// indices (as strings) of the branches written `[ sh:not X ]`, which conform
/// when X does not.
pub const NEGATED: &str = "negated";

/// The target of a NodeShape (what objects it applies to).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct TargetInfo {
    /// "targetClass", "targetNode", "targetSubjectsOf", "targetObjectsOf", or
    /// "sparqlTarget". Only "targetClass"/"targetNode" resolve to a concrete class for
    /// codegen (see codegen.rs's kind filter in render_file); the others carry no
    /// resolvable class and are recorded so the shape survives parsing instead of being
    /// dropped, with codegen recording an explicit skip entry for them instead.
    pub kind: String,
    /// For "targetClass"/"targetNode": simplified IRI of the target (e.g.
    /// "cim:ACLineSegment"). For "targetSubjectsOf"/"targetObjectsOf": the predicate
    /// IRI. For "sparqlTarget": the blank node id of the `sh:target [a sh:SPARQLTarget;
    /// ..]` object (not a resolvable value on its own).
    pub value: String,
}

/// A parsed and simplified SHACL shape (NodeShape or PropertyShape).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ShapeInfo {
    pub id: String,
    pub targets: Vec<TargetInfo>,
    /// Non-empty for PropertyShapes; the property path.
    pub path: Vec<String>,
    pub name: String,
    pub description: String,
    pub constraints: Vec<ConstraintInfo>,
    /// Nested sh:property shapes.
    pub properties: Vec<ShapeInfo>,
    /// `sh:closed true` — the shape's `sh:property` paths, plus
    /// `sh:ignoredProperties`, are the *only* properties the profile allows on
    /// the target class. Simplified IRIs, as [`Self::path`] uses.
    ///
    /// Read straight off the NodeShape rather than from [`Self::properties`]:
    /// the allowed set is written as constraint-less `[ sh:path X ]` blank
    /// nodes, which `build_property_shape` drops for having nothing to check.
    pub closed: Option<Vec<String>>,
    /// `sh:deactivated true` — the schema switched this shape off. Carried
    /// rather than dropped at parse time so the simplification stage can
    /// account for it like any other skip.
    pub deactivated: bool,
}

/// What a SPARQL-based constraint or target applies to.
#[derive(Debug, Clone, PartialEq)]
pub enum SparqlTarget {
    /// `sh:targetClass`: instances of the class (simplified IRI).
    Class(String),
    /// `sh:targetNode`: one node.
    Node(String),
    /// `sh:targetSubjectsOf`: subjects of the predicate.
    SubjectsOf(String),
    /// `sh:targetObjectsOf`: objects of the predicate.
    ObjectsOf(String),
    /// `sh:target [ a sh:SPARQLTarget ; sh:select … ]`: the `$this` the query selects.
    Select(SparqlQuery),
}

/// A SPARQL query as a shape file states it: its text, and the prefixes its
/// `sh:prefixes` declare.
#[derive(Debug, Clone, PartialEq)]
pub struct SparqlQuery {
    /// `sh:select`, verbatim: `$this`, `$PATH` and the prefixes still unbound.
    pub select: String,
    /// `sh:declare`'s `(sh:prefix, sh:namespace)` pairs of the `sh:prefixes`
    /// nodes, in file order; where the file declares none, its `@prefix` lines,
    /// sorted.
    pub prefixes: Vec<(String, String)>,
    /// Whether [`prefixes`](Self::prefixes) were declared with `sh:declare`, as
    /// SHACL requires. Ten of ENTSO-E's files don't; their queries run on the
    /// file's `@prefix` lines, as lenient validators run them.
    pub declared: bool,
}

/// One `sh:sparql` constraint, with what it needs to run.
///
/// The `sh:select` runs once per focus node with `$this` bound to it and, for a
/// property shape, `$PATH` replaced by the shape's path; each solution is a
/// violation of the shape.
#[derive(Debug, Clone)]
pub struct SparqlConstraint {
    /// The shape the constraint belongs to (`equ:ShuntCompensator.maximumSections-numberOfInstances`):
    /// the rule id, the one the hand-written rules report.
    pub rule_id: String,
    /// The constraint node itself (`…-numberOfInstancesSparql`).
    pub constraint_id: String,
    /// The focus nodes: the shape's own targets, or those of the node shapes it
    /// is a property of.
    pub targets: Vec<SparqlTarget>,
    /// For a property shape, its `sh:path`, as [`ShapeInfo::path`] gives it.
    pub path: Vec<String>,
    pub query: SparqlQuery,
    /// `sh:severity` of the shape (`sh:Violation` when unset).
    pub severity: String,
    /// `sh:message` of the constraint, else of the shape. May hold `{$this}`,
    /// `{?value}` and other `{?var}` templates.
    pub message: String,
    pub name: String,
    pub description: String,
    /// `sh:deactivated true` on the shape or the constraint.
    pub deactivated: bool,
}

/// All shapes extracted from one TTL file.
#[derive(Debug)]
pub struct FileResults {
    /// TTL base file name without extension (e.g. "61970-600-2_Equipment-AP-Con-Simple-SHACL").
    pub file_name: String,
    pub shapes: Vec<ShapeInfo>,
    /// The file's own `@prefix` declarations, prefix → IRI.
    ///
    /// Shapes carry simplified IRIs (`"cim:Equipment"`), and the prefix alone
    /// does not identify a class: NCP binds `cim` to `https://cim.ucaiug.io/ns#`
    /// while CGMES binds it to `http://iec.ch/TC57/CIM100#`, and the two
    /// families overlap on 164 local names. Resolving a target or a path
    /// therefore needs the map that was in scope where it was written.
    pub prefixes: HashMap<String, String>,
    /// The file's `sh:sparql` constraints, in the order of their shapes' ids.
    pub sparql: Vec<SparqlConstraint>,
    /// The constraints of its shapes that a shape table has no form for, written as queries
    /// ([`super::as_query`]). Not in [`Self::sparql`], which has what the file states.
    pub as_query: Vec<SparqlConstraint>,
    /// The shapes of that kind with a constraint that could not be written so, and why.
    pub not_as_query: Vec<(String, String)>,
}
