//! cimoxide-view's edits across a model set, as LSP workspace edits: its
//! files are named by their URLs.

use std::collections::{HashMap, HashSet};

use lsp_types::{
    DocumentChanges, OneOf, OptionalVersionedTextDocumentIdentifier, TextDocumentEdit, Url,
    WorkspaceEdit,
};

pub use cimview::edit::{
    Addition, File, addable, candidates, describe, prepare_rename, reference_fixes, referrers,
};

use crate::index::lsp_edit;

/// `edits`, by the URL each file is named by, as plain changes.
pub fn workspace(edits: cimview::edit::Edits) -> WorkspaceEdit {
    let changes: HashMap<Url, Vec<lsp_types::TextEdit>> = edits
        .into_iter()
        .filter_map(|(name, e)| {
            Some((
                Url::parse(name).ok()?,
                e.into_iter().map(lsp_edit).collect(),
            ))
        })
        .collect();
    WorkspaceEdit {
        changes: Some(changes),
        ..Default::default()
    }
}

/// Rename mRID `old` to `new` in every file ([`cimview::edit::rename`]).
pub fn rename(files: &[File], old: &str, new: &str) -> Result<WorkspaceEdit, String> {
    cimview::edit::rename(files, old, new).map(workspace)
}

/// What deleting objects changes ([`cimview::edit::delete`]): a plain edit, which the client
/// applies and saves once the user has confirmed the deletion.
pub struct Deletion {
    pub edit: WorkspaceEdit,
    pub objects: usize,
    pub references: usize,
}

pub fn delete(files: &[File], ids: &HashSet<&str>) -> Deletion {
    let found = cimview::edit::delete(files, ids);
    Deletion {
        edit: workspace(found.edits),
        objects: found.objects,
        references: found.references,
    }
}

/// Add field `key` to object `id` ([`cimview::edit::add_missing`]), `prefer` first.
pub fn add_missing(files: &[File], prefer: &Url, id: &str, key: &str) -> Option<Addition> {
    cimview::edit::add_missing(files, prefer.as_str(), id, key)
}

/// An object added: the edit, and where its name (else its start tag) is.
pub struct Added {
    pub edit: WorkspaceEdit,
    pub url: Url,
    pub select: lsp_types::Range,
    pub id: String,
}

/// 16 random bytes, from the standard library's hasher keys and the clock.
pub fn random() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut b = [0u8; 16];
    for (i, chunk) in b.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(now);
        h.write_usize(i);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    b
}

/// Add an object of `class` in `parent` ([`cimview::edit::add`]); equipment in a voltage level or
/// bay with its terminals and their nodes ([`cimview::topology::add`]), as without them nothing
/// joins it to the grid, and no diagram of the substation shows it.
pub fn add(
    files: &[File],
    tree: &cimview::tree::Tree,
    grid: &cimview::grid::Grid,
    parent: &str,
    class: &str,
    name: Option<&str>,
) -> Result<Added, String> {
    if let Some(added) = add_wired(files, tree, grid, parent, class, name) {
        return added;
    }
    let added = cimview::edit::add(files, tree, parent, class, name, &mut random)?;
    let url = Url::parse(&added.file).map_err(|e| e.to_string())?;
    Ok(Added {
        edit: workspace(added.edits),
        url,
        select: crate::index::lsp(added.select),
        id: added.id,
    })
}

/// [`add`] for equipment with its terminals; `None` where that is not what is added: another
/// class or container, a bus-branch model, a transformer with no second voltage level to go to.
fn add_wired(
    files: &[File],
    tree: &cimview::tree::Tree,
    grid: &cimview::grid::Grid,
    parent: &str,
    class: &str,
    name: Option<&str>,
) -> Option<Result<Added, String>> {
    use cimview::{index::local, topology};
    let elements = || files.iter().flat_map(|f| &f.index.elements);
    let written = |class: &str| elements().any(|e| local(&e.qname) == class);
    let level =
        elements().any(|e| e.mrid == parent && ["VoltageLevel", "Bay"].contains(&local(&e.qname)));
    let bus_branch = written("TopologicalNode") && !written("ConnectivityNode");
    if !level || bus_branch || topology::kind(cimview::edit::registry(files), class).is_none() {
        return None;
    }
    let inside = || {
        grid.inside
            .values()
            .find(|i| i.groups.iter().any(|g| g.id == parent))
    };
    let other = match class {
        "PowerTransformer" => Some(topology::other_level(inside()?, parent)?),
        _ => None,
    };
    let done = match topology::add(files, tree, parent, class, name, other, &mut random) {
        Ok(done) => done,
        Err(e) => return Some(Err(e)),
    };
    let id = done.select?;
    // Its name, where the edit puts it.
    let (url, select) = done.edits.iter().find_map(|(file, edits)| {
        let f = files.iter().find(|f| f.name == *file)?;
        let index = cimview::index::Index::build(&cimview::text::apply(f.text, edits));
        let element = index
            .elements
            .iter()
            .find(|e| e.mrid == id && e.id_kind == Some(cimview::index::IdKind::Id))?;
        let name = element
            .fields
            .iter()
            .find(|f| f.key() == "IdentifiedObject.name")?;
        let mut end = name.full.end;
        end.character -= format!("</{}>", name.qname).len() as u32;
        let value = cimview::text::Range::new(name.head.end, end);
        Some((Url::parse(file).ok()?, crate::index::lsp(value)))
    })?;
    Some(Ok(Added {
        edit: workspace(done.edits),
        url,
        select,
        id,
    }))
}

/// Substation `substation`'s layout `layout` (positions in pixels) written as a new DL diagram
/// `name`. The edit, and the diagram's mRID.
pub fn diagram(
    files: &[File],
    grid: &cimview::grid::Grid,
    substation: &str,
    layout: &serde_json::Value,
    name: &str,
) -> Result<(WorkspaceEdit, String), String> {
    let inside = grid
        .inside_of(substation)
        .ok_or_else(|| format!("no substation `{substation}`"))?;
    let l = inside.layout_from_json(layout);
    let objects = cimview::single_line::diagram_objects(inside, &l);
    write_new(files, &objects, name, substation)
}

/// An object to draw: its mRID, its name in the diagram, and its points.
pub type Drawing = (String, String, Vec<(f64, f64)>);

/// Objects `(mRID, name, points)` drawn as a new DL diagram `name`, of the whole grid or a part of
/// it; what the set no longer has is left out. The edit, and the diagram's mRID.
pub fn new_diagram(
    files: &[File],
    name: &str,
    objects: &[Drawing],
) -> Result<(WorkspaceEdit, String), String> {
    let objects = there(files, objects);
    let like = objects.first().map_or("", |o| o.0);
    write_new(files, &objects, name, like)
}

/// The DL diagram `diagram` changed: its objects `moved` elsewhere
/// ([`cimview::edit::move_points`]), and `added` drawn in it too. The rest of it stays as written.
pub fn change_diagram(
    files: &[File],
    diagram: &str,
    moved: &[(String, Vec<(f64, f64)>)],
    added: &[Drawing],
) -> Result<WorkspaceEdit, String> {
    let moved: Vec<(&str, Vec<(f64, f64)>)> = (moved.iter())
        .map(|(object, points)| (object.as_str(), points.clone()))
        .collect();
    let mut edits = cimview::edit::move_points(files, &moved, &mut random)?;
    let added = there(files, added);
    if !added.is_empty() {
        let more = cimview::edit::diagram(files, "", Some(diagram), "", &added, &mut random)?;
        for (file, more) in more.edits {
            match edits.iter_mut().find(|(n, _)| *n == file) {
                Some((_, es)) => es.extend(more),
                None => edits.push((file, more)),
            }
        }
    }
    Ok(workspace(edits))
}

/// Those of `objects` the set still has.
fn there<'o>(files: &[File], objects: &'o [Drawing]) -> Vec<cimview::edit::Drawn<'o>> {
    let elements = files.iter().flat_map(|f| &f.index.elements);
    let ids: HashSet<&str> = elements.map(|e| e.mrid.as_str()).collect();
    (objects.iter())
        .filter(|(id, _, _)| ids.contains(id.as_str()))
        .map(|(id, label, points)| (id.as_str(), label.as_str(), points.clone()))
        .collect()
}

/// `objects` written as a new diagram `name` in the set's DL file, else in a new DL file beside the
/// EQ file defining the object `like`.
fn write_new(
    files: &[File],
    objects: &[cimview::edit::Drawn],
    name: &str,
    like: &str,
) -> Result<(WorkspaceEdit, String), String> {
    if objects.is_empty() {
        return Err("nothing to draw".into());
    }
    let says = |text: &str, what: &str| {
        let head = text.find("FullModel").map_or("", |s| {
            let rest = &text[s..];
            &rest[..rest[1..].find("FullModel").map_or(rest.len(), |e| e + 1)]
        });
        head.contains(what)
    };
    let dl = files.iter().find(|f| says(f.text, "DiagramLayout"));
    if let Some(into) = dl {
        let written = cimview::edit::diagram(files, into.name, None, name, objects, &mut random)?;
        return Ok((workspace(written.edits), written.id));
    }
    // A new DL file, beside that EQ file.
    let source = files
        .iter()
        .find(|f| {
            f.index
                .elements
                .iter()
                .any(|e| e.mrid == like && e.id_kind == Some(cimview::index::IdKind::Id))
        })
        .ok_or_else(|| format!("no file defines `{like}`"))?;
    let text = cimview::edit::companion(source, "DL", &cimview::edit::uuid(random()))?;
    let url = Url::parse(source.name).map_err(|e| e.to_string())?;
    let path = url.to_file_path().map_err(|_| "not a file".to_string())?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("model");
    let base = if stem.contains("_EQ") {
        stem.replacen("_EQ", "_DL", 1)
    } else {
        format!("{stem}_DL")
    };
    let mut target = path.with_file_name(format!("{base}.xml"));
    let mut n = 2;
    while target.exists() {
        target = path.with_file_name(format!("{base}_{n}.xml"));
        n += 1;
    }
    let new_url =
        Url::from_file_path(&target).map_err(|_| "no URL for the new file".to_string())?;
    let (lines, index) = (
        cimview::text::LineIndex::new(&text),
        cimview::index::Index::build(&text),
    );
    let new_file = File {
        name: new_url.as_str(),
        text: &text,
        lines: &lines,
        index: &index,
    };
    let written = cimview::edit::diagram(
        std::slice::from_ref(&new_file),
        new_url.as_str(),
        None,
        name,
        objects,
        &mut random,
    )?;
    let edits: Vec<cimview::text::TextEdit> =
        written.edits.into_iter().flat_map(|(_, e)| e).collect();
    let content = cimview::text::apply(&text, &edits);
    let start = lsp_types::Position::new(0, 0);
    let operations = vec![
        lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Create(
            lsp_types::CreateFile {
                uri: new_url.clone(),
                options: None,
                annotation_id: None,
            },
        )),
        lsp_types::DocumentChangeOperation::Edit(TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier {
                uri: new_url.clone(),
                version: None,
            },
            edits: vec![OneOf::Left(lsp_types::TextEdit {
                range: lsp_types::Range::new(start, start),
                new_text: content,
            })],
        }),
    ];
    Ok((
        WorkspaceEdit {
            document_changes: Some(DocumentChanges::Operations(operations)),
            ..Default::default()
        },
        written.id,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MicroGrid's Type1 files, named by their URLs; `dl` whether its DL file is among them.
    fn micro_grid(dl: bool) -> Vec<(String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../testdata/CGMES-Test-Configurations/v3.0/MicroGrid/MicroGrid-Type1/MicroGrid-Type1-Merged",
        );
        let mut paths: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "xml"))
            .collect();
        paths.sort();
        paths
            .into_iter()
            .filter(|p| dl || !p.to_string_lossy().contains("_DL_"))
            .map(|p| {
                (
                    Url::from_file_path(&p).unwrap().to_string(),
                    std::fs::read_to_string(&p).unwrap(),
                )
            })
            .collect()
    }

    fn with<R>(
        texts: &[(String, String)],
        f: impl FnOnce(&[File], &cimview::tree::Tree, &cimview::grid::Grid) -> R,
    ) -> R {
        let datasets: Vec<cimmodel::CimDataset> = texts
            .iter()
            .map(|(_, t)| cimmodel::CimDataset::decode_str(t).unwrap())
            .collect();
        let model = cimview::grid::Model::new(&datasets);
        let (grid, tree) = (cimview::grid::build(&model), cimview::tree::build(&model));
        let lines: Vec<cimview::text::LineIndex> = texts
            .iter()
            .map(|(_, t)| cimview::text::LineIndex::new(t))
            .collect();
        let indexes: Vec<cimview::index::Index> = texts
            .iter()
            .map(|(_, t)| cimview::index::Index::build(t))
            .collect();
        let files: Vec<File> = texts
            .iter()
            .zip(&lines)
            .zip(&indexes)
            .map(|(((n, t), l), i)| File {
                name: n,
                text: t,
                lines: l,
                index: i,
            })
            .collect();
        f(&files, &tree, &grid)
    }

    fn anvers(grid: &cimview::grid::Grid) -> (String, &cimview::grid::Inside) {
        let n = grid.nodes.iter().position(|n| n.label == "Anvers").unwrap();
        (grid.nodes[n].id.clone(), &grid.inside[&n])
    }

    /// What `added` selects in the file it names, after its edit.
    fn selected(files: &[File], added: &Added) -> String {
        let f = files
            .iter()
            .find(|f| Url::parse(f.name).unwrap() == added.url)
            .unwrap();
        let edits: Vec<cimview::text::TextEdit> = added.edit.changes.as_ref().unwrap()[&added.url]
            .iter()
            .map(|e| {
                let at = |p: lsp_types::Position| cimview::text::Position::new(p.line, p.character);
                let range = cimview::text::Range::new(at(e.range.start), at(e.range.end));
                cimview::text::TextEdit::new(range, e.new_text.clone())
            })
            .collect();
        let text = cimview::text::apply(f.text, &edits);
        let r = added.select;
        assert_eq!(r.start.line, r.end.line);
        let line = text.lines().nth(r.start.line as usize).unwrap();
        line[r.start.character as usize..r.end.character as usize].to_string()
    }

    #[test]
    fn equipment_added_comes_with_its_terminals() {
        with(&micro_grid(true), |files, tree, grid| {
            let (substation, inside) = anvers(grid);
            let level = &inside.groups[0].id;
            let terminals = |a: &Added| {
                let new = a.edit.changes.as_ref().unwrap().values().flatten();
                new.map(|e| e.new_text.matches("<cim:Terminal rdf:ID").count())
                    .sum::<usize>()
            };
            let breaker = add(files, tree, grid, level, "Breaker", Some("Q1")).unwrap();
            assert_eq!(
                (terminals(&breaker), selected(files, &breaker)),
                (2, "Q1".into())
            );
            let unnamed = add(files, tree, grid, level, "ConformLoad", None).unwrap();
            assert_eq!(terminals(&unnamed), 1);
            assert_eq!(selected(files, &unnamed), "ConformLoad");
            // No equipment, or not in a voltage level: the object alone.
            let bay = add(files, tree, grid, level, "Bay", Some("B1")).unwrap();
            assert_eq!((terminals(&bay), selected(files, &bay)), (0, "B1".into()));
            let level = add(files, tree, grid, &substation, "VoltageLevel", Some("V")).unwrap();
            assert_eq!(terminals(&level), 0);
        });
    }

    #[test]
    fn a_diagram_changed_keeps_the_rest_as_written() {
        with(&micro_grid(true), |files, _, grid| {
            let (_, inside) = anvers(grid);
            let elements = || files.iter().flat_map(|f| &f.index.elements);
            let names = |e: &cimview::index::Element, key: &str| {
                let f = e.fields.iter().find(|f| f.key() == key)?;
                Some(f.resource.as_ref()?.0.clone())
            };
            let load = (inside.items.iter())
                .find(|it| it.class == "ConformLoad")
                .unwrap();
            let object = elements()
                .find(|e| names(e, "DiagramObject.IdentifiedObject").as_ref() == Some(&load.id))
                .unwrap();
            let diagram = names(object, "DiagramObject.Diagram").unwrap();
            let moved = [(object.mrid.clone(), vec![(1.0, 2.0)])];
            let change = |added: &[Drawing]| {
                let edit = change_diagram(files, &diagram, &moved, added).unwrap();
                let changes = edit.changes.unwrap();
                assert_eq!(changes.len(), 1, "the DL file alone");
                changes.into_values().next().unwrap()
            };
            let edits = change(&[]);
            let texts: Vec<&str> = edits.iter().map(|e| e.new_text.as_str()).collect();
            assert_eq!(texts, ["1", "2"]);
            // What the set has not is not drawn.
            let gone = ("_gone".to_string(), String::new(), vec![(0.0, 0.0)]);
            let new = (
                inside.groups[0].id.clone(),
                "New".to_string(),
                vec![(3.0, 4.0)],
            );
            let edits = change(&[gone, new]);
            assert_eq!(edits.len(), 3);
            assert!(edits[2].new_text.contains("New") && !edits[2].new_text.contains("_gone"));
        });
    }

    #[test]
    fn a_layout_without_a_dl_file_goes_into_a_new_one() {
        with(&micro_grid(false), |files, _, grid| {
            let (substation, inside) = anvers(grid);
            let auto = inside.layout_json(&cimview::single_line::single_line(inside));
            let (edit, id) =
                diagram(files, grid, &substation, &auto, "Anvers single-line").unwrap();
            assert!(id.starts_with('_'));
            let Some(DocumentChanges::Operations(ops)) = edit.document_changes else {
                panic!("operations")
            };
            let lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Create(created)) =
                &ops[0]
            else {
                panic!("a file created")
            };
            assert!(
                created.uri.as_str().ends_with("_BE_DL_1.xml"),
                "{}",
                created.uri
            );
            let lsp_types::DocumentChangeOperation::Edit(e) = &ops[1] else {
                panic!("its text")
            };
            let OneOf::Left(text) = &e.edits[0] else {
                panic!()
            };
            assert!(
                text.new_text.contains("Anvers single-line")
                    && text.new_text.contains("DiagramLayout")
            );
            let count = |what: &str| text.new_text.matches(what).count();
            assert_eq!(
                count("<cim:IdentifiedObject.name>"),
                count("<cim:DiagramObject rdf:ID") + count("<cim:Diagram rdf:ID"),
                "a name on each"
            );
        });
    }
}
