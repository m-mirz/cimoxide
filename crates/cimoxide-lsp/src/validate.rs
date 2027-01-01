//! Validation of a model set, reported as diagnostics.
//!
//! A CGMES model is several files — EQ, SSH, SV, TP, … — and cross-profile
//! rules need all of them, so the unit of validation is a *model set*: every
//! CIM RDF/XML file in one directory, which is how the CGMES test
//! configurations and most exchanges are laid out; or the files the user
//! chose, from any directories ([`SetKey::Chosen`]), which then belong to no
//! directory's set. The set runs through
//! [`cimvalidation::validate_files`], exactly as `cimox validate` does, and
//! each finding is placed on the file it was found in, or for one found on
//! the merged set, on every file that writes its object.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cimvalidation::Violation;
use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range, Url};

use crate::index::{IdKind, Index};

/// The code of the warning that a file is CGMES 2.4.15.
pub const CGMES_2_4: &str = "cgmes-2.4.15";

/// The first tag of `text`, for what is said of the whole file: a range that is
/// empty would not be seen, and the first line can be the whole file.
fn beginning(text: &str) -> Range {
    let line = text.lines().next().unwrap_or_default();
    let tag = &line[..line.find('>').map_or(line.len(), |at| at + 1)];
    let end = Position::new(0, tag.encode_utf16().count() as u32);
    Range::new(Position::default(), end)
}

/// What `cimox validate` takes as flags.
#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub common: bool,
    pub quality: bool,
    pub silence: Vec<String>,
}

/// One file of a validated set.
pub struct SetFile {
    pub path: PathBuf,
    pub url: Url,
    pub index: Index,
    /// What the text indexed hashes to: a file changed on disk since is indexed again before
    /// an edit is reckoned on it.
    pub seen: u64,
}

/// A text's hash, to tell whether a file is still the one indexed.
pub fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// A validated model set: its files' indexes and where each object is
/// defined, for navigation across files.
#[derive(Default)]
pub struct ModelSet {
    pub files: Vec<SetFile>,
    /// mRID → (file, element) of its `rdf:ID`, else its first `rdf:about`.
    pub defs: HashMap<String, (usize, usize)>,
    /// The grid at substation level, with each object's findings counted.
    pub grid: cimview::grid::Grid,
    /// Its diagrams as drawn.
    pub pages: Vec<cimview::page::Page>,
    /// The set's objects by container, area and class, with their findings.
    pub tree: cimview::tree::Tree,
    /// The state its SV publishes, over the grid ([`cimview::state::overlay`]), if it has one.
    pub state: Option<serde_json::Value>,
    /// Each object's findings: (property, rule, message), for the tree's fixes.
    pub findings: HashMap<String, Vec<(String, String, String)>>,
}

impl ModelSet {
    pub fn definition(&self, mrid: &str) -> Option<(&SetFile, &crate::index::Element)> {
        let &(f, e) = self.defs.get(mrid)?;
        let file = &self.files[f];
        Some((file, &file.index.elements[e]))
    }
}

impl cimview::Locations for ModelSet {
    fn location(&self, id: &str) -> serde_json::Value {
        match self.definition(id) {
            Some((file, el)) => serde_json::json!({ "uri": file.url, "range": el.head }),
            None => serde_json::Value::Null,
        }
    }
    fn files(&self) -> Vec<serde_json::Value> {
        self.files
            .iter()
            .map(|f| serde_json::json!(f.url))
            .collect()
    }
}

/// Which model set a file belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SetKey {
    /// The CIM files of a directory, less those chosen.
    Dir(PathBuf),
    /// The files the user chose, wherever they are.
    Chosen,
}

impl SetKey {
    /// The set of file `path`: the chosen one if it is among `chosen`, else its directory's.
    pub fn of(path: &Path, chosen: &[PathBuf]) -> Option<SetKey> {
        if chosen.iter().any(|c| c == path) {
            Some(SetKey::Chosen)
        } else {
            path.parent().map(|d| SetKey::Dir(d.to_path_buf()))
        }
    }

    /// What the set is called in the log: its directory, or the files chosen.
    pub fn name(&self) -> String {
        match self {
            SetKey::Dir(d) => d.display().to_string(),
            SetKey::Chosen => "the files chosen".into(),
        }
    }
}

/// The CIM files of set `key`, in name order, with open buffers in place of
/// what is on disk: a directory's, less those `chosen`; or the chosen ones,
/// those that cannot be read or are not CIM left out.
pub fn collect(
    key: &SetKey,
    chosen: &[PathBuf],
    open: &HashMap<PathBuf, Arc<str>>,
) -> Vec<(PathBuf, Arc<str>)> {
    let mut paths: Vec<PathBuf> = match key {
        SetKey::Chosen => chosen.to_vec(),
        SetKey::Dir(dir) => {
            let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")) && p.is_file()
                })
                .collect();
            // An open buffer not yet saved to this directory still belongs to it.
            for p in open.keys() {
                if p.parent() == Some(dir.as_path()) && !paths.contains(p) {
                    paths.push(p.clone());
                }
            }
            paths.retain(|p| !chosen.contains(p));
            paths
        }
    };
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .filter_map(|p| {
            let text = match open.get(&p) {
                Some(t) => t.clone(),
                None => Arc::from(std::fs::read_to_string(&p).ok()?),
            };
            crate::index::is_cim(&text).then_some((p, text))
        })
        .collect()
}

/// Validate `files` as one model set. Returns the set and the diagnostics
/// of every file in it, an empty list for a clean one.
pub fn validate(
    files: &[(PathBuf, Arc<str>)],
    opts: &Options,
) -> (ModelSet, Vec<(Url, Vec<Diagnostic>)>) {
    // Decode and index each file on its own thread, as `cimox` decodes.
    let decoded: Vec<(Result<cimmodel::CimDataset, String>, Index)> = std::thread::scope(|s| {
        files
            .iter()
            .map(|(_, text)| {
                s.spawn(move || {
                    let ds = cimmodel::CimDataset::decode_str(text).map_err(|e| e.to_string());
                    (ds, Index::build(text))
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().expect("decode thread panicked"))
            .collect()
    });

    let mut set = ModelSet::default();
    let mut datasets = Vec::new();
    // The set file each dataset was decoded from.
    let mut origin = Vec::new();
    let mut out: Vec<(Url, Vec<Diagnostic>)> = Vec::new();
    for ((path, text), (ds, index)) in files.iter().zip(decoded) {
        let Ok(url) = Url::from_file_path(path) else {
            continue;
        };
        let mut diags = Vec::new();
        match ds {
            Ok(ds) => {
                if ds.is_cgmes_2_4() {
                    diags.push(Diagnostic {
                        range: beginning(text),
                        severity: Some(DiagnosticSeverity::WARNING),
                        code: Some(NumberOrString::String(CGMES_2_4.into())),
                        source: Some("cimoxide".into()),
                        message: "CGMES 2.4.15, read and checked as CGMES 3.0: what 3.0 renamed \
                                  or dropped is not understood, and what it added is reported \
                                  missing"
                            .into(),
                        ..Default::default()
                    });
                }
                datasets.push(ds);
                origin.push(set.files.len());
            }
            // A file that does not decode drops out of the set; say why.
            Err(e) => diags.push(Diagnostic {
                range: Range::default(),
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some("cimoxide".into()),
                message: format!("not decoded, left out of validation: {e}"),
                ..Default::default()
            }),
        }
        set.files.push(SetFile {
            path: path.clone(),
            url: url.clone(),
            index,
            seen: text_hash(text),
        });
        out.push((url, diags));
    }
    for (fi, f) in set.files.iter().enumerate() {
        for (ei, el) in f.index.elements.iter().enumerate() {
            if el.mrid.is_empty() {
                continue;
            }
            let slot = set.defs.entry(el.mrid.clone()).or_insert((fi, ei));
            let held = &set.files[slot.0].index.elements[slot.1];
            if el.id_kind == Some(IdKind::Id) && held.id_kind != Some(IdKind::Id) {
                *slot = (fi, ei);
            }
        }
    }

    if !datasets.is_empty() {
        let cfg = cimvalidation::combined_config(
            &datasets,
            None,
            None,
            opts.common,
            opts.quality,
            opts.silence.clone(),
        );
        {
            let model = cimview::grid::Model::new(&datasets);
            set.grid = cimview::grid::build(&model);
            set.pages = cimview::page::build(&model, &set.grid);
            set.tree = cimview::tree::build(&model);
            set.state = cimview::state::overlay(&model, &set.grid);
        }
        let violations = cimvalidation::validate_files_traced(datasets, &cfg);
        let violations: Vec<_> = violations
            .into_iter()
            .map(|(d, v)| (d.map(|d| origin[d]), v))
            .collect();
        set.grid.add_findings(&violations);
        set.tree.add_findings(&violations);
        for (_, v) in &violations {
            if !v.object_id.is_empty() {
                set.findings.entry(v.object_id.clone()).or_default().push((
                    v.property.clone(),
                    v.rule_id.clone(),
                    v.message.clone(),
                ));
            }
        }
        place(&set, &violations, &mut out);
    }
    (set, out)
}

/// Put each finding on the files that write its object: where the finding's
/// field is written if any file writes it, else at the object's definition,
/// else on every element describing it. A finding from one file looks only
/// there — an SSH file's `cim:Equipment` lacking the mRID that the EQ file
/// writes belongs on the SSH element, not on the EQ field. A finding about an
/// object that is missing goes to the references to it. One about
/// no object in the set (a header check, a dataset-wide count) goes to the
/// top of its file, else of the first.
fn place(
    set: &ModelSet,
    violations: &[(Option<usize>, Violation)],
    out: &mut [(Url, Vec<Diagnostic>)],
) {
    let mut by_mrid: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
    for (fi, f) in set.files.iter().enumerate() {
        for (ei, el) in f.index.elements.iter().enumerate() {
            by_mrid.entry(el.mrid.as_str()).or_default().push((fi, ei));
        }
    }
    for (file, v) in violations {
        let all = by_mrid
            .get(v.object_id.as_str())
            .map_or(&[][..], Vec::as_slice);
        let local: Vec<(usize, usize)> =
            all.iter().filter(|s| Some(s.0) == *file).copied().collect();
        let (sites, def) = if local.is_empty() {
            (all, set.defs.get(v.object_id.as_str()))
        } else {
            (local.as_slice(), None)
        };
        let key = v.property.trim_start_matches('^');
        let mut placed: Vec<(usize, Range)> = sites
            .iter()
            .flat_map(|&(fi, ei)| {
                let el = &set.files[fi].index.elements[ei];
                el.fields
                    .iter()
                    .filter(|f| f.key() == key)
                    .map(move |f| (fi, crate::index::lsp(f.full)))
            })
            .collect();
        if placed.is_empty() {
            let at = |&(fi, ei): &(usize, usize)| {
                let el = &set.files[fi].index.elements[ei];
                (fi, crate::index::lsp(el.id_range.unwrap_or(el.head)))
            };
            placed = match def {
                Some(def) => vec![at(def)],
                None => sites.iter().map(at).collect(),
            };
        }
        if placed.is_empty() && !v.object_id.is_empty() {
            for (fi, f) in set.files.iter().enumerate() {
                let fields = f.index.elements.iter().flat_map(|el| &el.fields);
                placed.extend(
                    fields
                        .filter_map(|f| f.resource.as_ref())
                        .filter(|(target, _)| *target == v.object_id)
                        .map(|(_, range)| (fi, crate::index::lsp(*range))),
                );
            }
        }
        if placed.is_empty() && !out.is_empty() {
            placed.push((
                file.unwrap_or(0),
                Range::new(Position::new(0, 0), Position::new(0, 0)),
            ));
        }
        for (fi, range) in placed {
            out[fi].1.push(diagnostic(v, range));
        }
    }
}

fn diagnostic(v: &Violation, range: Range) -> Diagnostic {
    let severity = match v.severity.as_str() {
        "sh:Violation" => DiagnosticSeverity::ERROR,
        "sh:Warning" => DiagnosticSeverity::WARNING,
        _ => DiagnosticSeverity::INFORMATION,
    };
    let mut message = v.message.clone();
    if !v.object_id.is_empty() {
        let object = format!("{} {}", v.class, v.object_id);
        message.push_str(&format!(" ({})", object.trim_start()));
    }
    if !v.description.is_empty() && v.description != v.message {
        message.push_str("\n\n");
        message.push_str(&v.description);
    }
    Diagnostic {
        range,
        severity: Some(severity),
        code: Some(NumberOrString::String(v.rule_id.clone())),
        source: Some("cimoxide".into()),
        message,
        // The finding as `cimox validate --format json` names it.
        data: Some(serde_json::json!({ "object_id": v.object_id, "property": v.property })),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(profile: &str, body: &str) -> Arc<str> {
        Arc::from(format!(
            r##"<rdf:RDF xmlns:cim="http://iec.ch/TC57/CIM100#" xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <md:FullModel rdf:about="urn:uuid:{profile}">
    <md:Model.profile>http://iec.ch/TC57/ns/CIM/{profile}/3.0</md:Model.profile>
  </md:FullModel>
{body}
</rdf:RDF>"##
        ))
    }

    /// A file chosen belongs to the chosen set; the rest of its directory, and
    /// every other file, to its directory's.
    #[test]
    fn a_file_chosen_leaves_its_directorys_set() {
        let chosen = [PathBuf::from("/a/eq.xml"), PathBuf::from("/b/bd.xml")];
        assert_eq!(
            SetKey::of(Path::new("/a/eq.xml"), &chosen),
            Some(SetKey::Chosen)
        );
        assert_eq!(
            SetKey::of(Path::new("/b/bd.xml"), &chosen),
            Some(SetKey::Chosen)
        );
        assert_eq!(
            SetKey::of(Path::new("/a/ssh.xml"), &chosen),
            Some(SetKey::Dir(PathBuf::from("/a")))
        );
        assert_eq!(
            SetKey::of(Path::new("/a/eq.xml"), &[]),
            Some(SetKey::Dir(PathBuf::from("/a")))
        );
    }

    /// The chosen set holds the files chosen, from any directory, open buffers
    /// first; a directory's set its other files.
    #[test]
    fn the_chosen_set_and_a_directorys_set_split_its_files() {
        let root = std::env::temp_dir().join(format!("cimlsp-sets-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let eq = doc("CoreEquipment-EU", "");
        for p in [a.join("eq.xml"), a.join("ssh.xml"), b.join("bd.xml")] {
            std::fs::write(&p, &*eq).unwrap();
        }
        std::fs::write(a.join("notes.xml"), "<notes/>").unwrap();
        let chosen = vec![b.join("bd.xml"), a.join("eq.xml"), root.join("gone.xml")];
        let open = HashMap::from([(a.join("eq.xml"), Arc::from(&*doc("Open", "")))]);
        let names = |files: Vec<(PathBuf, Arc<str>)>| {
            files
                .into_iter()
                .map(|(p, t)| (p, t.contains("Open")))
                .collect::<Vec<_>>()
        };
        // Chosen: in name order, the open buffer's text, what is missing left out.
        assert_eq!(
            names(collect(&SetKey::Chosen, &chosen, &open)),
            [(a.join("eq.xml"), true), (b.join("bd.xml"), false)]
        );
        // Its directory: what is left, not CIM left out.
        assert_eq!(
            names(collect(&SetKey::Dir(a.clone()), &chosen, &open)),
            [(a.join("ssh.xml"), false)]
        );
        // Nothing chosen: the whole directory again.
        assert_eq!(
            collect(&SetKey::Dir(a.clone()), &[], &HashMap::new()).len(),
            2
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// The views' locations: the file of an object's `rdf:ID`, with its range.
    #[test]
    fn views_locate_an_object_where_it_is_defined() {
        use cimview::Locations;
        let ssh = doc(
            "SteadyStateHypothesis-EU",
            r##"  <cim:Equipment rdf:about="#_b">
    <cim:Equipment.inService>true</cim:Equipment.inService>
  </cim:Equipment>"##,
        );
        let eq = doc(
            "CoreEquipment-EU",
            r#"  <cim:BusbarSection rdf:ID="_b">
    <cim:IdentifiedObject.mRID>b</cim:IdentifiedObject.mRID>
  </cim:BusbarSection>"#,
        );
        let files = [
            (PathBuf::from("/set/a_SSH.xml"), ssh),
            (PathBuf::from("/set/b_EQ.xml"), eq),
        ];
        let (set, _) = validate(
            &files,
            &Options {
                common: false,
                quality: false,
                silence: vec![],
            },
        );
        let at = set.location("_b");
        assert!(
            at["uri"].as_str().unwrap().ends_with("/set/b_EQ.xml"),
            "{at}"
        );
        assert!(at["range"]["start"]["line"].is_number(), "{at}");
        assert!(set.location("nothing").is_null());
        let listed = set.files();
        assert_eq!(listed.len(), 2);
        assert!(listed[0].as_str().unwrap().ends_with("/set/a_SSH.xml"));
    }

    #[test]
    fn a_cgmes_2_4_file_is_said_to_be_one() {
        let new = doc("CoreEquipment-EU", r#"  <cim:BaseVoltage rdf:ID="_a"/>"#);
        let old = Arc::from(new.replace("CIM100#", "2013/CIM-schema-cim16#"));
        let dir = std::env::temp_dir();
        let files = vec![(dir.join("new.xml"), new), (dir.join("old.xml"), old)];
        let (_, out) = validate(&files, &Options::default());
        let said = |i: usize| {
            out[i]
                .1
                .iter()
                .filter(|d| d.message.starts_with("CGMES 2.4.15"))
                .count()
        };
        assert_eq!((said(0), said(1)), (0, 1));
        let shown = out[1].1.iter().find(|d| d.message.starts_with("CGMES"));
        let first = files[1].1.lines().next().unwrap();
        let range = shown.unwrap().range;
        assert_eq!((range.start.character, range.end.line), (0, 0));
        assert_eq!(range.end.character as usize, first.len());
    }

    #[test]
    fn a_finding_stays_in_the_file_it_was_found_in() {
        // The SSH file lacks the mRID the EQ file writes: the finding is the
        // SSH file's, so it must not land on the EQ file's mRID field.
        let eq = doc(
            "CoreEquipment-EU",
            r#"  <cim:BusbarSection rdf:ID="_b">
    <cim:IdentifiedObject.mRID>b</cim:IdentifiedObject.mRID>
  </cim:BusbarSection>"#,
        );
        let ssh = doc(
            "SteadyStateHypothesis-EU",
            r#"  <cim:Equipment rdf:ID="_b">
    <cim:Equipment.inService>true</cim:Equipment.inService>
  </cim:Equipment>"#,
        );
        let dir = std::env::temp_dir();
        let files = vec![(dir.join("x_EQ.xml"), eq), (dir.join("x_SSH.xml"), ssh)];
        let (_, out) = validate(&files, &Options::default());
        let mrid = |i: usize| -> Vec<Range> {
            out[i]
                .1
                .iter()
                .filter(|d| {
                    d.code
                        == Some(NumberOrString::String(
                            "ido:IdentifiedObject.mRID-cardinality".into(),
                        ))
                })
                .map(|d| d.range)
                .collect()
        };
        assert!(mrid(0).is_empty(), "{:?}", out[0].1);
        // On the SSH element's `rdf:ID` value.
        assert_eq!(
            mrid(1),
            [Range::new(Position::new(4, 25), Position::new(4, 27))]
        );
    }

    /// A finding on an object that no file holds is shown at the references to it.
    #[test]
    fn a_missing_objects_finding_is_at_its_references() {
        let eq = doc(
            "CoreEquipment-EU",
            r##"  <cim:Terminal rdf:ID="_t">
    <cim:Terminal.ConductingEquipment rdf:resource="#_gone"/>
  </cim:Terminal>"##,
        );
        let files = vec![(PathBuf::from("/set/a_EQ.xml"), eq)];
        let (set, mut out) = validate(&files, &Options::default());
        out[0].1.clear();
        let missing = Violation {
            object_id: "_gone".into(),
            rule_id: "sm600:All-DanglingReferences".into(),
            class: String::new(),
            property: "rdf:type".into(),
            message: "Dangling".into(),
            severity: "sh:Violation".into(),
            name: String::new(),
            description: String::new(),
        };
        place(&set, &[(None, missing)], &mut out);
        assert_eq!(out[0].1.len(), 1);
        assert_eq!(out[0].1[0].range.start.line, 5);
        assert_eq!(out[0].1[0].message, "Dangling (_gone)");
    }
}
