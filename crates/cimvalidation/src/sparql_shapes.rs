//! The profiles' `sh:sparql` constraints, run as written, and the constraints that only a
//! query can check ([`cimschema::shacl::as_query`]).
//!
//! cimoxide has hand-written rules for the constraints of the profiles it is built with
//! ([`crate::sparql`]). This module runs the queries themselves, with oxigraph through
//! `cimsparql`. [`crate::validate_files`] does so for a family whose shapes were loaded from
//! files ([`loaded`]), so that all of its rules are of one version. The queries are also the
//! reference the hand-written rules are tested against.
//!
//! A model's files go into one store as their merge, where a triple two files both state is
//! one triple (an end's `rdf:type`, restated by every profile that adds to it, would count
//! twice in a union of the files' graphs), and an NC file also into a named graph of its own
//! ([`graph_name`]):
//!
//! - **CGMES 3.0** constraints run on the merge, as ENTSO-E's reference validation runs the
//!   Complex shapes they all sit in, gated by their file's tag
//!   ([`cimschema::shacl::cgmes_manifest::sparql_tags`]): its profile in play, `!NS` when the
//!   model is not solved, `!S` when it is, `COMMON` with common checks on.
//! - **CGMES 2.4.15** constraints run on each file they are for, as its constraint files are
//!   written for one.
//! - **NC** constraints follow NC's manifests: a file a profile's manifest imports runs on
//!   each file of that profile, one only the combined manifest imports on the merge.
//!
//! Each query runs once, for all its focus nodes: `$this` becomes a variable joined with the
//! shape's targets, matched literally as the profiles are written (a `sh:targetClass` takes
//! that class's instances, not its subclasses'), and `$PATH` becomes the shape's path.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use cimmodel::CimDataset;
use cimmodel::base::FieldValue;
use cimmodel::registry::{CGMES_2_4, VERSIONS};
use cimschema::family::{self, Family};
use cimschema::profile_file::{Pool, Role};
use cimschema::shacl::as_query::{expand, path_expression};
use cimschema::shacl::model::{SparqlConstraint, SparqlTarget};
use cimschema::shacl::resolve::ShapeFiles;
use cimsparql::{CimStore, Part, QueryResults, Term};

use crate::{Config, Violation, version};

/// One constraint, ready to run.
#[derive(Debug, Clone)]
pub struct Rule {
    pub constraint: SparqlConstraint,
    pub family: &'static Family,
    /// Where it runs: the tags of its file (CGMES) or the profiles whose manifests import
    /// it (NC, `ALL` for the combined manifest).
    pub tags: Vec<String>,
    /// The query with `$this` and `$PATH` resolved and the targets joined in.
    pub query: String,
    /// Its constraint file's stem.
    pub file: String,
}

/// The constraints of a set of profile files.
#[derive(Debug, Default)]
pub struct SparqlRules {
    pub rules: Vec<Rule>,
    /// Constraints that could not be prepared, with why.
    pub skipped: Vec<(String, String)>,
}

impl SparqlRules {
    /// The constraints of the files a family's shape table was read from. A file that cannot
    /// be read is left out, as the table's loader left it out, with a warning.
    fn from_files(family: &'static Family, files: &ShapeFiles) -> Result<SparqlRules, String> {
        let mut out = SparqlRules::default();
        let nc_tags = file_tags(family, files)?;
        for path in &files.shapes {
            let _ = out.add_file(family, path, nc_tags.as_ref());
        }
        Ok(out)
    }

    /// Every constraint in the files a [`Pool`] found: each family's constraint files, and
    /// NC's manifests for where its constraints run.
    pub fn from_pool(pool: &Pool) -> Result<SparqlRules, String> {
        let mut out = SparqlRules::default();
        for family in family::FAMILIES {
            let files = ShapeFiles {
                shapes: pool.files(family, Role::Shapes),
                manifests: pool.files(family, Role::Manifest),
                descriptors: Vec::new(),
            };
            let nc_tags = file_tags(family, &files)?;
            for path in &files.shapes {
                out.add_file(family, path, nc_tags.as_ref())?;
            }
        }
        Ok(out)
    }

    fn add_file(
        &mut self,
        family: &'static Family,
        path: &std::path::Path,
        nc_tags: Option<&HashMap<String, Vec<String>>>,
    ) -> Result<(), String> {
        let file = cimschema::shacl::ttl_import::import_ttl_file(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        self.skipped.extend(file.not_as_query);
        if file.sparql.is_empty() && file.as_query.is_empty() {
            return Ok(());
        }
        let tags: Vec<String> = match nc_tags {
            Some(map) => map.get(&file.file_name).cloned().unwrap_or_default(),
            None => cimschema::shacl::cgmes_manifest::sparql_tags(&file.file_name)
                .into_iter()
                .map(String::from)
                .collect(),
        };
        for constraint in file.sparql.into_iter().chain(file.as_query) {
            if constraint.deactivated {
                continue;
            }
            if tags.is_empty() {
                self.skipped.push((
                    constraint.rule_id.clone(),
                    format!("{} is in no manifest", file.file_name),
                ));
                continue;
            }
            match prepare(&constraint, &file.prefixes) {
                Ok(query) => self.rules.push(Rule {
                    constraint,
                    family,
                    tags: tags.clone(),
                    query,
                    file: file.file_name.clone(),
                }),
                Err(e) => self.skipped.push((constraint.rule_id.clone(), e)),
            }
        }
        Ok(())
    }
}

/// Constraint file → the files it runs on: for a family that ships manifests, the profiles
/// whose manifests import it, for CGMES 2.4.15 what it says itself. `None` for CGMES 3.0.
fn file_tags(
    family: &Family,
    files: &ShapeFiles,
) -> Result<Option<HashMap<String, Vec<String>>>, String> {
    if family.is_cgmes_2_4() {
        return Ok(Some(cimschema::shacl::resolve::tags_2_4(&files.shapes)));
    }
    if family.shacl_manifest.is_some() {
        return Ok(None);
    }
    cimschema::shacl::resolve::profile_files_of(&files.manifests)
        .map(Some)
        .map_err(|e| format!("{} manifests: {e}", family.id))
}

/// The constraints of the files `family_id`'s shape table was loaded from, read once per
/// process; `None` when the generated table is in force.
pub fn loaded(family_id: &'static str) -> Option<&'static SparqlRules> {
    static RULES: Mutex<BTreeMap<&str, Option<&SparqlRules>>> = Mutex::new(BTreeMap::new());
    let files = crate::shape_source::constraint_files(family_id)?;
    let mut cache = RULES.lock().unwrap();
    *cache.entry(family_id).or_insert_with(|| {
        let family = family::by_id(family_id)?;
        match SparqlRules::from_files(family, files) {
            Ok(rules) => {
                for (rule, why) in &rules.skipped {
                    eprintln!("warning: rule {rule} not run: {why}");
                }
                Some(Box::leak(Box::new(rules)))
            }
            Err(e) => {
                eprintln!(
                    "warning: the {family_id} SPARQL constraints could not be read ({e}); \
                     falling back to the built-in rules"
                );
                None
            }
        }
    })
}

/// What a run found.
#[derive(Debug, Default)]
pub struct Report {
    /// Each finding, with the index of the file it was found in, or `None` for one found
    /// on the merge, as [`crate::validate_files_traced`] gives them.
    pub violations: Vec<(Option<usize>, Violation)>,
    /// Rules whose query failed to parse or to run, with the error.
    pub failed: Vec<(String, String)>,
    /// How many rules ran.
    pub ran: usize,
}

/// The name of a file's graph: its model's IRI (`md:FullModel`, or NC's `dcat:Dataset`),
/// else one made from its position.
pub fn graph_name(ds: &CimDataset, index: usize) -> String {
    ["FullModel", "nc:Dataset"]
        .iter()
        .find_map(|t| ds.by_type.get(*t).and_then(|ids| ids.first()))
        .map(|id| cimsparql::iri::mrid_to_iri(id))
        .unwrap_or_else(|| format!("urn:cimoxide:file:{index}"))
}

/// Run `rules` on a model's files, as `cfg` puts it: each file's own rules on its graph,
/// the rest on the merge.
pub fn validate_files(per_file: &[CimDataset], cfg: &Config, rules: &SparqlRules) -> Report {
    run_rules(per_file, cfg, &mut rules.rules.iter())
}

/// Run the constraints [`loaded`] for the families in play.
pub(crate) fn run_loaded(per_file: &[CimDataset], cfg: &Config) -> Report {
    // Asking for NC's loads its table, so only when a file or the user names it.
    let nc = crate::names_nc(&cfg.profiles)
        || (per_file.iter()).any(|ds| crate::names_nc(&crate::detect::file_profiles(ds, cfg)));
    let cgmes = (VERSIONS.into_iter())
        .filter(|v| per_file.iter().any(|ds| version::of(ds) == *v))
        .map(|v| v.family);
    let mut rules = cgmes
        .chain(nc.then_some("nc"))
        .filter_map(loaded)
        .flat_map(|r| &r.rules);
    run_rules(per_file, cfg, &mut rules)
}

fn run_rules(
    per_file: &[CimDataset],
    cfg: &Config,
    rules: &mut dyn Iterator<Item = &Rule>,
) -> Report {
    let mut report = Report::default();
    let file_profiles: Vec<Vec<String>> = per_file
        .iter()
        .map(|ds| crate::detect::file_profiles(ds, cfg))
        .collect();
    let has = |p: &str| cfg.covers(p);
    let nc_in_play =
        file_profiles.iter().any(|p| crate::names_nc(p)) || crate::names_nc(&cfg.profiles);

    // Each rule with the file it runs on, or `None` for the merge.
    let mut plan: Vec<(&Rule, Option<usize>)> = Vec::new();
    for rule in rules.filter(|r| !cfg.silenced_rules.contains(&r.constraint.rule_id)) {
        if rule.family.shacl_manifest.is_some() {
            if rule.tags.iter().any(|t| cgmes_applies(t, cfg, &has)) {
                plan.push((rule, None));
            }
            continue;
        }
        for tag in &rule.tags {
            if rule.family.is_cgmes_2_4() {
                let runs = |p: &Vec<String>| {
                    tag == "HDR" || cimschema::cgmes24::file_tags(p).contains(tag)
                };
                if tag == "HDR" || tag.split('+').any(has) {
                    plan.extend(
                        (file_profiles.iter().enumerate())
                            .filter(|(i, profiles)| {
                                *version::of(&per_file[*i]) == CGMES_2_4 && runs(profiles)
                            })
                            .map(|(i, _)| (rule, Some(i))),
                    );
                }
            } else if tag == crate::MERGED_PROFILE {
                if nc_in_play {
                    plan.push((rule, None));
                }
            } else if has(tag) {
                plan.extend(
                    (file_profiles.iter().enumerate())
                        .filter(|(_, profiles)| profiles.contains(tag))
                        .map(|(i, _)| (rule, Some(i))),
                );
            }
        }
    }
    if plan.is_empty() {
        return report;
    }

    let mut names: Vec<String> = per_file
        .iter()
        .enumerate()
        .map(|(i, ds)| graph_name(ds, i))
        .collect();
    // Two files declaring one model would share a graph; they get one each.
    let mut seen = HashSet::new();
    for (i, name) in names.iter_mut().enumerate() {
        if !seen.insert(name.clone()) {
            *name = format!("urn:cimoxide:file:{i}");
        }
    }
    // Every file goes into the merge, which CGMES 3.0's rules run on, and into a graph of its own
    // where rules run on it: NC's that its profiles' manifests name, CGMES 2.4.15's. What no rule
    // runs on is not filled, as that takes longer than the queries.
    let merge = plan.iter().any(|(_, file)| file.is_none());
    let alone: HashSet<usize> = plan.iter().filter_map(|(_, file)| *file).collect();
    let (version, _) = version::of_set(per_file);
    let parts: Vec<Part> = (names.iter().zip(per_file).enumerate())
        .map(|(i, (name, dataset))| Part {
            dataset,
            graph: alone.contains(&i).then_some(name.as_str()),
            merge: merge && version::merges(dataset, version),
        })
        .collect();
    let store = match CimStore::from_parts(&parts) {
        Ok(s) => s,
        Err(e) => {
            report
                .failed
                .push(("(store)".into(), format!("loading the files: {e}")));
            return report;
        }
    };

    let reports = crate::par::par_queue(&plan, |&(rule, file)| {
        let graph: Vec<&str> = file.map(|i| names[i].as_str()).into_iter().collect();
        let mut report = Report::default();
        run(&store, rule, &graph, file, per_file, &mut report);
        report
    });
    for one in reports {
        report.ran += one.ran;
        report.failed.extend(one.failed);
        report.violations.extend(one.violations);
    }
    report
}

/// Whether a CGMES tag applies under `cfg`.
fn cgmes_applies(tag: &str, cfg: &Config, has: &dyn Fn(&str) -> bool) -> bool {
    match tag {
        "COMMON" => cfg.common,
        "COMMON!S" => cfg.common && cfg.solved,
        "HDR" => true,
        _ => {
            if let Some(p) = tag.strip_suffix("!NS") {
                has(p) && cfg.not_solved
            } else if let Some(p) = tag.strip_suffix("!S") {
                has(p) && cfg.solved
            } else {
                has(tag.strip_prefix("X:").unwrap_or(tag))
            }
        }
    }
}

fn run(
    store: &CimStore,
    rule: &Rule,
    graphs: &[&str],
    file: Option<usize>,
    per_file: &[CimDataset],
    report: &mut Report,
) {
    report.ran += 1;
    let solutions = match store.query_in(&rule.query, graphs) {
        Ok(QueryResults::Solutions(s)) => s,
        Ok(_) => {
            report
                .failed
                .push((rule.constraint.rule_id.clone(), "not a SELECT query".into()));
            return;
        }
        Err(e) => {
            report
                .failed
                .push((rule.constraint.rule_id.clone(), e.to_string()));
            return;
        }
    };
    // The files a focus node is looked up in: the one queried, or all.
    let datasets: Vec<&CimDataset> = match file {
        Some(i) => vec![&per_file[i]],
        None => per_file.iter().collect(),
    };
    let mut references = None;
    for solution in solutions {
        let solution = match solution {
            Ok(s) => s,
            Err(e) => {
                report
                    .failed
                    .push((rule.constraint.rule_id.clone(), e.to_string()));
                return;
            }
        };
        let Some(Term::NamedNode(this)) = solution.get("this") else {
            continue;
        };
        // The object a finding is about: the focus node where it is an element. A rule
        // over the whole model targets a placeholder node (`cim:IDchecks`) and names the
        // element in `?value`; with no element it is about the model, `global`, as the
        // hand-written rules report it.
        let element = |iri: &str| {
            datasets.iter().find_map(|ds| {
                cimsparql::iri::iri_to_mrid(iri, ds)
                    .map(|m| (m.clone(), ds.entries[&m].type_name().to_string()))
            })
        };
        // A focus node that is no element, which a target's query can select: an object that
        // is referred to, but in no file.
        let mut missing = || {
            let selects = |t: &SparqlTarget| matches!(t, SparqlTarget::Select(_));
            let found = references
                .get_or_insert_with(|| references_to_missing(&datasets))
                .get(this.as_str())?;
            (rule.constraint.targets.iter().any(selects)).then(|| found.clone())
        };
        let value = match solution.get("value") {
            Some(Term::NamedNode(v)) => Some(v.as_str()),
            _ => None,
        };
        let mut from = String::new();
        let (object_id, class) = element(this.as_str())
            .or_else(|| value.and_then(element))
            .or_else(|| {
                let (object, referrer) = missing()?;
                from = format!(" Referred to by {referrer}.");
                Some((object, String::new()))
            })
            .unwrap_or_else(|| ("global".to_string(), String::new()));
        let bindings: Vec<(String, String)> = solution
            .iter()
            .map(|(var, term)| (var.as_str().to_string(), lexical(term)))
            .collect();
        report.violations.push((
            file,
            Violation {
                object_id,
                rule_id: rule.constraint.rule_id.clone(),
                class,
                property: property(&rule.constraint.path),
                message: message(&rule.constraint, &bindings) + &from,
                severity: rule.constraint.severity.clone(),
                name: rule.constraint.name.clone(),
                description: rule.constraint.description.clone(),
            },
        ));
    }
}

/// The IRI of each object that is referred to but in none of the files → its id as the
/// reference has it, and who refers to it: the first by id, and its field.
fn references_to_missing(datasets: &[&CimDataset]) -> HashMap<String, (String, String)> {
    let mut out: HashMap<String, (String, String)> = HashMap::new();
    let known = |id: &String| datasets.iter().any(|ds| ds.entries.contains_key(id));
    for (mrid, element) in datasets.iter().flat_map(|ds| &ds.entries) {
        for (field, value) in element.fields() {
            let (FieldValue::Resource(_) | FieldValue::ResourceList(_)) = value else {
                continue;
            };
            for id in element.get_refs(field).iter().filter(|id| !known(id)) {
                let referrer = format!("{mrid} ({field})");
                let entry = (out.entry(cimsparql::iri::mrid_to_iri(id)))
                    .or_insert_with(|| (id.clone(), referrer.clone()));
                if referrer < entry.1 {
                    *entry = (id.clone(), referrer);
                }
            }
        }
    }
    out
}

/// A term as a message shows it: an IRI's text, a literal's value.
fn lexical(term: &Term) -> String {
    match term {
        Term::NamedNode(n) => n.as_str().to_string(),
        Term::Literal(l) => l.value().to_string(),
        other => other.to_string(),
    }
}

/// The path as the hand-written rules name a property: the last segment's local name.
fn property(path: &[String]) -> String {
    path.last()
        .map(|s| {
            let s = s.trim_start_matches('^');
            s.rsplit_once(':').map_or(s, |(_, local)| local).to_string()
        })
        .unwrap_or_default()
}

/// The constraint's message with `{$this}`, `{?value}` and the other `{?var}` filled in.
fn message(c: &SparqlConstraint, bindings: &[(String, String)]) -> String {
    let mut text = if c.message.is_empty() {
        c.name.clone()
    } else {
        c.message.clone()
    };
    for (var, value) in bindings {
        text = text
            .replace(&format!("{{?{var}}}"), value)
            .replace(&format!("{{${var}}}"), value);
    }
    text
}

// ── Preparing a query ────────────────────────────────────────────────────

/// The constraint's query, runnable: its prefixes declared, `$PATH` replaced by the
/// shape's path and `$this` by a variable bound to the shape's targets.
pub fn prepare(
    c: &SparqlConstraint,
    file_prefixes: &HashMap<String, String>,
) -> Result<String, String> {
    let expand = |name: &str| expand(name, file_prefixes);
    let mut prefixes: Vec<(String, String)> = c.query.prefixes.clone();
    let mut targets = Vec::new();
    for target in &c.targets {
        targets.push(match target {
            SparqlTarget::Class(class) => format!("{{ ?this a {} }}", expand(class)?),
            SparqlTarget::Node(node) => format!("{{ VALUES ?this {{ {} }} }}", expand(node)?),
            SparqlTarget::SubjectsOf(p) => {
                format!("{{ ?this {} ?cimoxide_object }}", expand(p)?)
            }
            SparqlTarget::ObjectsOf(p) => {
                format!("{{ ?cimoxide_subject {} ?this }}", expand(p)?)
            }
            SparqlTarget::Select(query) => {
                for (p, ns) in &query.prefixes {
                    match prefixes.iter().find(|(q, _)| q == p) {
                        Some((_, other)) if other != ns => {
                            return Err(format!(
                                "its target binds {p}: to {ns}, its query to {other}"
                            ));
                        }
                        Some(_) => {}
                        None => prefixes.push((p.clone(), ns.clone())),
                    }
                }
                format!("{{ {} }}", query.select.replace("$this", "?this"))
            }
        });
    }
    if targets.is_empty() {
        return Err("no targets".into());
    }
    let mut body = c.query.select.replace("$this", "?this");
    if body.contains("$PATH") {
        if c.path.is_empty() {
            return Err("$PATH without a path".into());
        }
        body = body.replace("$PATH", &path_expression(&c.path, file_prefixes)?);
    }
    let body = inject(&body, &targets.join(" UNION "))?;
    let prologue: String = prefixes
        .iter()
        .map(|(p, ns)| format!("PREFIX {p}: <{ns}>\n"))
        .collect();
    Ok(format!("{prologue}{body}"))
}

/// `body` with `pattern` joined in at the start of its outermost group, so the group's
/// filters and `NOT EXISTS` see `?this` bound, and of every subquery that selects `?this`,
/// in which SHACL has it bound too: an aggregate over the focus node's values gives a row
/// also where it has none.
fn inject(body: &str, pattern: &str) -> Result<String, String> {
    let mut out = String::with_capacity(body.len() + 2 * pattern.len());
    let mut in_string: Option<char> = None;
    let mut in_comment = false;
    let mut injected = false;
    // Where the SELECT whose group comes next begins, in `body`.
    let mut select: Option<usize> = None;
    for (i, c) in body.char_indices() {
        out.push(c);
        if in_comment {
            in_comment = c != '\n';
            continue;
        }
        match in_string {
            Some(q) if c == q => in_string = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => in_string = Some(c),
                '#' => in_comment = true,
                's' | 'S' => {
                    let word = |w: &str| {
                        body.get(i..i + w.len())
                            .is_some_and(|b| b.eq_ignore_ascii_case(w))
                    };
                    let starts =
                        !body[..i].ends_with(|p: char| p.is_alphanumeric() || "?$_:".contains(p));
                    if starts && word("select") {
                        select = Some(i);
                    }
                }
                '{' => {
                    let of_this = select.take().is_some_and(|s| selects_this(&body[s..i]));
                    if !injected || of_this {
                        out.push_str(&format!(" {{ {pattern} }} "));
                        injected = true;
                    }
                }
                _ => {}
            },
        }
    }
    if injected {
        Ok(out)
    } else {
        Err("no group to bind $this in".into())
    }
}

/// Whether the text from a SELECT to its group names `?this`.
fn selects_this(head: &str) -> bool {
    head.match_indices("?this")
        .any(|(i, v)| !head[i + v.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

/// [`SparqlRules`] from explicit directories, searched as `CIMOXIDE_PROFILES` is.
pub fn from_dirs(dirs: &[PathBuf]) -> Result<SparqlRules, String> {
    SparqlRules::from_pool(&Pool::scan(dirs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_is_bound_in_the_outermost_group() {
        let q = "SELECT $this WHERE { $this a ?t . FILTER NOT EXISTS { $this ?p ?o } }"
            .replace("$this", "?this");
        let out = inject(&q, "{ ?this a <urn:C> }").unwrap();
        assert_eq!(
            out,
            "SELECT ?this WHERE { { { ?this a <urn:C> } }  ?this a ?t . FILTER NOT EXISTS { ?this ?p ?o } }"
        );
    }

    #[test]
    fn this_is_bound_in_the_subqueries_that_select_it() {
        let q = "SELECT ?this WHERE { ?this ?p ?o { SELECT ?this (MAX(?x) AS ?m) WHERE { ?x ?y ?z } GROUP BY ?this } { SELECT ?o WHERE { ?o ?y ?z } } }";
        let out = inject(q, "P").unwrap();
        assert_eq!(out.matches("{ P }").count(), 2);
        assert!(out.contains("AS ?m) WHERE { { P }  ?x ?y ?z }"), "{out}");
    }

    #[test]
    fn a_path_becomes_a_property_path() {
        let prefixes = HashMap::from([("cim".to_string(), "urn:c#".to_string())]);
        let path = vec!["^cim:A.b".to_string(), "|cim:C.d|cim:E.f".to_string()];
        assert_eq!(
            path_expression(&path, &prefixes).unwrap(),
            "^<urn:c#A.b>/(<urn:c#C.d>|<urn:c#E.f>)"
        );
    }
}
