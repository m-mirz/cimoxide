//! Shapes a shape table has no form for, as SPARQL queries.
//!
//! Two kinds of shape depend on what a dataset holds rather than on a class: those whose
//! focus nodes a query selects (`sh:target [ a sh:SPARQLTarget ]`), and those that count a
//! class's instances (`sh:targetNode cim:X` with `sh:path [ sh:inversePath rdf:type ]`).
//! [`extract`] writes each of their constraints as the query SHACL defines it by, one row for
//! each result, in the form of an `sh:sparql` constraint, so that a program that runs those
//! runs these too. The `sh:sparql` constraints such a shape has itself are left to
//! [`super::ttl_import`].
//!
//! A constraint that cannot be written so is not left out quietly:
//! [`FileResults::not_as_query`](super::model::FileResults::not_as_query) names it.

use std::collections::HashMap;

use super::model::{SparqlConstraint, SparqlQuery, SparqlTarget};
use super::ttl_import::{
    Graph, RdfVal, collect_iri_list, extract_path, get_all, get_str, is_deactivated, sparql_targets,
};

/// The path of a shape that counts a class's instances.
const INSTANCES: &str = "^rdf:type";

/// What has no effect on whether a node conforms, or is read where the shape is found.
const NOT_CONSTRAINTS: [&str; 15] = [
    "sh:path",
    "sh:property",
    "sh:sparql",
    "sh:target",
    "sh:targetClass",
    "sh:targetNode",
    "sh:targetSubjectsOf",
    "sh:targetObjectsOf",
    "sh:name",
    "sh:description",
    "sh:message",
    "sh:severity",
    "sh:order",
    "sh:group",
    "sh:deactivated",
];

/// The most values a count is compared with: each is a variable of its own.
const MOST_VALUES: i64 = 5;

/// The constraints of the file's shapes of these kinds, and the id of each shape with one
/// that cannot be written as a query, with why.
pub(super) fn extract(
    g: &Graph,
    prefixes: &HashMap<String, String>,
) -> (Vec<SparqlConstraint>, Vec<(String, String)>) {
    let mut shapes: Vec<&String> = g.keys().collect();
    shapes.sort();
    let mut out = Out {
        g,
        prefixes,
        constraints: Vec::new(),
        failed: Vec::new(),
    };
    for shape in shapes {
        if is_deactivated(g, shape) {
            continue;
        }
        let (selected, mut nodes): (Vec<_>, Vec<_>) = sparql_targets(g, shape, prefixes)
            .into_iter()
            .partition(|t| matches!(t, SparqlTarget::Select(_)));
        nodes.retain(|t| matches!(t, SparqlTarget::Node(_)));
        for id in std::iter::once(shape.clone()).chain(collect_iri_list(g, shape, "sh:property")) {
            if is_deactivated(g, &id) {
                continue;
            }
            let mut targets = selected.clone();
            if extract_path(g, &id) == [INSTANCES] {
                targets.extend(nodes.iter().cloned());
            }
            if !targets.is_empty() {
                out.shape(shape, &id, targets);
            }
        }
    }
    (out.constraints, out.failed)
}

struct Out<'a> {
    g: &'a Graph,
    prefixes: &'a HashMap<String, String>,
    constraints: Vec<SparqlConstraint>,
    failed: Vec<(String, String)>,
}

impl Out<'_> {
    /// The constraints of `id`, which is `parent` or one of its properties.
    fn shape(&mut self, parent: &str, id: &str, targets: Vec<SparqlTarget>) {
        let path = extract_path(self.g, id);
        let rule_id = if id.starts_with("_:") { parent } else { id };
        let text = |of: &str| {
            (get_str(self.g, id, of))
                .or_else(|| (id.starts_with("_:")).then(|| get_str(self.g, parent, of))?)
                .unwrap_or_default()
        };
        let template = SparqlConstraint {
            rule_id: rule_id.to_string(),
            constraint_id: id.to_string(),
            targets,
            path: path.clone(),
            query: SparqlQuery {
                select: String::new(),
                prefixes: Vec::new(),
                declared: true,
            },
            severity: get_str(self.g, id, "sh:severity").unwrap_or_else(|| "sh:Violation".into()),
            message: text("sh:message"),
            name: text("sh:name"),
            description: text("sh:description"),
            deactivated: false,
        };
        for (component, value) in self.g.get(id).into_iter().flatten() {
            if !component.starts_with("sh:") || NOT_CONSTRAINTS.contains(&component.as_str()) {
                continue;
            }
            match check(self.g, &path, component, value, self.prefixes) {
                // The focus nodes are a set, however often the targets give one.
                Ok(check) => {
                    let select = match check {
                        Check::Node(holds) => {
                            format!("SELECT DISTINCT $this WHERE {{ FILTER(!({holds})) }}")
                        }
                        Check::Value(holds) => format!(
                            "SELECT DISTINCT $this ?value WHERE {{ $this $PATH ?value . \
                             FILTER(!({holds})) }}"
                        ),
                    };
                    let mut constraint = template.clone();
                    constraint.query.select = select;
                    self.constraints.push(constraint);
                }
                Err(why) => self.failed.push((rule_id.to_string(), why)),
            }
        }
    }
}

/// A condition as a SPARQL expression.
enum Check {
    /// On the focus node `$this`: one result where it does not hold.
    Node(String),
    /// On each value `?value` of the path: a result for each it does not hold for.
    Value(String),
}

impl Check {
    /// The condition on the focus node alone, for all its values.
    fn on_node(self, path: &str) -> String {
        match self {
            Check::Node(holds) => holds,
            Check::Value(holds) => {
                format!("NOT EXISTS {{ $this {path} ?value . FILTER(!({holds})) }}")
            }
        }
    }
}

fn check(
    g: &Graph,
    path: &[String],
    component: &str,
    value: &RdfVal,
    prefixes: &HashMap<String, String>,
) -> Result<Check, String> {
    let unsupported = || format!("{component} is not supported on a shape of this kind");
    let on_path = || path_expression(path, prefixes);
    let number = || value.as_float().ok_or_else(unsupported);
    Ok(match component {
        "sh:minCount" | "sh:maxCount" => {
            let n = value.as_int().ok_or_else(unsupported)?;
            if !(0..=MOST_VALUES).contains(&n) {
                return Err(format!("{component} {n} is over {MOST_VALUES}"));
            }
            let path = on_path()?;
            Check::Node(match component {
                "sh:minCount" if n == 0 => "true".into(),
                "sh:minCount" => format!("EXISTS {{ {} }}", different(&path, n)),
                _ => format!("NOT EXISTS {{ {} }}", different(&path, n + 1)),
            })
        }
        "sh:hasValue" => {
            let (path, test) = (on_path()?, is_term("?value", value, prefixes)?);
            Check::Node(format!("EXISTS {{ $this {path} ?value . FILTER({test}) }}"))
        }
        "sh:in" => {
            let values = value.as_list().ok_or_else(unsupported)?;
            let tests: Vec<String> = (values.iter())
                .map(|v| is_term("?value", v, prefixes))
                .collect::<Result<_, _>>()?;
            on_path()?;
            Check::Value(match tests.is_empty() {
                true => "false".into(),
                false => tests.join(" || "),
            })
        }
        "sh:class" => {
            let class = expand(value.as_iri().ok_or_else(unsupported)?, prefixes)?;
            let a = expand("rdf:type", prefixes)?;
            on_path()?;
            Check::Value(format!("EXISTS {{ ?value {a} {class} }}"))
        }
        "sh:minLength" | "sh:maxLength" => {
            let n = value.as_int().ok_or_else(unsupported)?;
            let op = if component == "sh:minLength" {
                ">="
            } else {
                "<="
            };
            on_path()?;
            Check::Value(format!("STRLEN(STR(?value)) {op} {n}"))
        }
        // A value that is not a number does not conform, which `COALESCE` says.
        "sh:minInclusive" | "sh:minExclusive" | "sh:maxInclusive" | "sh:maxExclusive" => {
            let op = match component {
                "sh:minInclusive" => ">=",
                "sh:minExclusive" => ">",
                "sh:maxInclusive" => "<=",
                _ => "<",
            };
            on_path()?;
            Check::Value(format!("COALESCE(?value {op} {:e}, false)", number()?))
        }
        "sh:and" | "sh:or" => {
            let members = value.as_list().ok_or_else(unsupported)?;
            let holds: Vec<String> = (members.iter())
                .map(|m| conforms(g, m.as_iri().ok_or_else(unsupported)?, prefixes))
                .collect::<Result<_, _>>()?;
            if !path.is_empty() || holds.is_empty() {
                return Err(unsupported());
            }
            let op = if component == "sh:and" {
                " && "
            } else {
                " || "
            };
            Check::Node(holds.join(op))
        }
        "sh:not" if path.is_empty() => {
            let inner = conforms(g, value.as_iri().ok_or_else(unsupported)?, prefixes)?;
            Check::Node(format!("!{inner}"))
        }
        _ => return Err(unsupported()),
    })
}

/// Whether `$this` conforms to the shape `id`, a member of a logical constraint.
fn conforms(g: &Graph, id: &str, prefixes: &HashMap<String, String>) -> Result<String, String> {
    let statements = g.get(id).ok_or_else(|| format!("{id} is not described"))?;
    if is_deactivated(g, id) {
        return Ok("(true)".into());
    }
    if !get_all(g, id, "sh:sparql").is_empty() {
        return Err("sh:sparql in a logical constraint is not supported".into());
    }
    let path = extract_path(g, id);
    let mut holds = Vec::new();
    for (component, value) in statements {
        if component.starts_with("sh:") && !NOT_CONSTRAINTS.contains(&component.as_str()) {
            let path_text = match path.is_empty() {
                true => String::new(),
                false => path_expression(&path, prefixes)?,
            };
            holds.push(check(g, &path, component, value, prefixes)?.on_node(&path_text));
        }
    }
    for property in collect_iri_list(g, id, "sh:property") {
        if !path.is_empty() {
            return Err("sh:property of a path's values is not supported".into());
        }
        holds.push(conforms(g, &property, prefixes)?);
    }
    Ok(match holds.is_empty() {
        true => "(true)".into(),
        false => format!("({})", holds.join(" && ")),
    })
}

/// A pattern that matches where `$this` has `n` different values.
fn different(path: &str, n: i64) -> String {
    let mut out = String::new();
    for i in 0..n {
        out += &format!("$this {path} ?value{i} . ");
        for j in 0..i {
            out += &format!("FILTER(!sameTerm(?value{i}, ?value{j})) ");
        }
    }
    out
}

/// Whether `var` is the value given. A literal is compared by its text: its datatype comes
/// from the schema, in the data and here, and the parser leaves it out.
fn is_term(
    var: &str,
    value: &RdfVal,
    prefixes: &HashMap<String, String>,
) -> Result<String, String> {
    Ok(match value {
        RdfVal::Iri(iri) => format!("sameTerm({var}, {})", expand(iri, prefixes)?),
        RdfVal::Str(s) => format!(
            "(isLiteral({var}) && STR({var}) = \"{}\")",
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
        ),
        RdfVal::Int(n) => format!("COALESCE({var} = {n}, false)"),
        RdfVal::Float(n) => format!("COALESCE({var} = {n:e}, false)"),
        RdfVal::Bool(b) => format!("COALESCE({var} = {b}, false)"),
        RdfVal::List(_) => return Err("a list as a value is not supported".into()),
    })
}

/// A prefixed name, or a `<full IRI>`, as a full IRI in angle brackets.
pub fn expand(name: &str, prefixes: &HashMap<String, String>) -> Result<String, String> {
    if name.starts_with('<') {
        return Ok(name.to_string());
    }
    let (prefix, local) = name
        .split_once(':')
        .ok_or_else(|| format!("not a prefixed name: {name}"))?;
    let ns = prefixes
        .get(prefix)
        .ok_or_else(|| format!("prefix {prefix}: is not declared"))?;
    Ok(format!("<{ns}{local}>"))
}

/// A shape's path as a SPARQL property path: segments in sequence, `^` for an inverse,
/// `|a|b` for alternatives.
pub fn path_expression(
    path: &[String],
    prefixes: &HashMap<String, String>,
) -> Result<String, String> {
    if path.is_empty() {
        return Err("the shape has no path, or one of a form that is not supported".into());
    }
    let segment = |s: &str| -> Result<String, String> {
        if let Some(alternatives) = s.strip_prefix('|') {
            let parts = alternatives
                .split('|')
                .map(|a| expand(a, prefixes))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(format!("({})", parts.join("|")))
        } else if let Some(inverse) = s.strip_prefix('^') {
            Ok(format!("^{}", expand(inverse, prefixes)?))
        } else {
            expand(s, prefixes)
        }
    };
    Ok(path
        .iter()
        .map(|s| segment(s))
        .collect::<Result<Vec<_>, _>>()?
        .join("/"))
}
