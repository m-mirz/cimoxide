//! The model decoded from a set of files, brought up to date with an edit of them by decoding again
//! only the objects the edit touched. Decoding RealGrid's 117 MB anew takes some 0.9 s, and an edit
//! in an editor touches a handful of objects.
//!
//! In each file that changed, the elements of its index before and after are compared in document
//! order: those that differ, came or went write the objects touched. Each is removed from the model
//! and decoded again from what every file writes of it (an EQ file's element and an SSH file's),
//! the files in their order, merged as a load merges them: the model is the one a full decode
//! gives.

use std::collections::BTreeSet;

use cimmodel::CimDataset;

use crate::edit::File;
use crate::index::Element;

/// `model`, decoded from the files as they were, brought up to date with `files` as they are now
/// (in the order the model was decoded from them); `before` holds each file that changed as it
/// was, with its index. The number of objects decoded again.
///
/// An error says why the model can't be patched: a file gone or new, an edit of what is written
/// around the objects (the XML declaration, the root element), an object without an mRID, objects
/// of classes no table knows, or a difference model. The model may then be partly changed: decode
/// it anew. A model with difference models applied ([`CimDataset::apply`]) is the caller's to decode
/// anew.
pub fn refresh(model: &mut CimDataset, before: &[File], files: &[File]) -> Result<usize, String> {
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for old in before {
        let new = files
            .iter()
            .find(|f| f.name == old.name)
            .ok_or_else(|| format!("`{}` is no longer in the set", old.name))?;
        if old.text == new.text {
            continue;
        }
        touched(old, new, &mut ids)?;
    }
    let ids: Vec<String> = ids.into_iter().map(str::to_string).collect();
    for id in &ids {
        model.remove(id);
    }
    for file in files {
        let mut spans: Vec<(usize, usize)> = ids
            .iter()
            .flat_map(|id| file.index.of(id))
            .map(|e| span(file, e))
            .collect();
        if spans.is_empty() {
            continue;
        }
        spans.sort_unstable();
        let body: Vec<&str> = spans.iter().map(|&(s, e)| &file.text[s..e]).collect();
        model.merge(decode(file, &body.join("\n"))?);
    }
    Ok(ids.len())
}

/// Where `e` is written in `file`, as byte offsets.
fn span(file: &File, e: &Element) -> (usize, usize) {
    (
        file.lines.offset(file.text, e.full.start),
        file.lines.offset(file.text, e.full.end),
    )
}

/// The objects whose elements differ between `old` and `new`, two states of one file, added to
/// `ids`.
fn touched<'a>(old: &File<'a>, new: &File<'a>, ids: &mut BTreeSet<&'a str>) -> Result<(), String> {
    let (was, is) = (&old.index.elements, &new.index.elements);
    let (Some(first), Some(last)) = (was.first().zip(is.first()), was.last().zip(is.last())) else {
        return Err("a file without objects".into());
    };
    // Around the objects, the file is written as it was.
    let head = (span(old, first.0).0, span(new, first.1).0);
    let tail = (span(old, last.0).1, span(new, last.1).1);
    if old.text[..head.0] != new.text[..head.1] || old.text[tail.0..] != new.text[tail.1..] {
        return Err("an edit around the objects: the XML declaration or the root element".into());
    }
    let text = |f: &File<'a>, e: &Element| {
        let (s, e) = span(f, e);
        &f.text[s..e]
    };
    // Whether the object of `e` is written in `f` at `from` or after.
    let later = |f: &File, e: &Element, from: usize| {
        f.index
            .places_of(&e.mrid)
            .iter()
            .any(|&k| k as usize >= from)
    };
    let mut mark = |e: &'a Element| {
        if e.mrid.is_empty() {
            Err("an object without an mRID".to_string())
        } else {
            ids.insert(e.mrid.as_str());
            Ok(())
        }
    };
    let (mut i, mut j) = (0, 0);
    while i < was.len() && j < is.len() {
        let (a, b) = (&was[i], &is[j]);
        if a.mrid == b.mrid {
            if text(old, a) != text(new, b) {
                mark(b)?;
            }
            i += 1;
            j += 1;
            continue;
        }
        match (later(new, a, j), later(old, b, i)) {
            // `b` came.
            (true, false) => {
                mark(b)?;
                j += 1;
            }
            // `a` went.
            (false, _) => {
                mark(a)?;
                i += 1;
            }
            // Both moved.
            (true, true) => {
                mark(a)?;
                mark(b)?;
                i += 1;
                j += 1;
            }
        }
    }
    was[i..].iter().try_for_each(&mut mark)?;
    is[j..].iter().try_for_each(&mut mark)?;
    Ok(())
}

/// `body`, whole elements of `file`, decoded as a document of its own: with what `file` writes
/// before its objects (the XML declaration, the root's start tag) and after them.
fn decode(file: &File, body: &str) -> Result<CimDataset, String> {
    let text = file.text;
    let head = file
        .index
        .elements
        .first()
        .map_or(0, |e| file.lines.offset(text, e.full.start));
    let tail = text.rfind("</").unwrap_or(text.len());
    let doc = format!("{}{body}\n{}", &text[..head], &text[tail..]);
    let found = CimDataset::decode_str(&doc).map_err(|e| e.to_string())?;
    if !found.foreign.is_empty() {
        return Err("objects of classes no table knows".into());
    }
    if !found.differences.is_empty() {
        return Err("a difference model".into());
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};

    use super::*;
    use crate::edit::{self, Edits};
    use crate::grid::{self, Model};
    use crate::index::Index;
    use crate::text::{LineIndex, apply};
    use crate::tree;

    fn micro_grid() -> Vec<(String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../CGMES-Test-Configurations/v3.0/MicroGrid/MicroGid-BaseCase/MicroGrid-BaseCase-Merged",
        );
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".xml"))
            .collect();
        names.sort();
        names
            .into_iter()
            .map(|n| {
                let text = std::fs::read_to_string(dir.join(&n)).unwrap();
                (n, text)
            })
            .collect()
    }

    fn decode_all(texts: &[(String, String)]) -> CimDataset {
        let mut model = CimDataset::default();
        for (_, t) in texts {
            model.merge(CimDataset::decode_str(t).unwrap());
        }
        model
    }

    /// Each object as written: its class, whether only described, its fields sorted; and each
    /// class's objects, sorted.
    fn snapshot(model: &CimDataset) -> (BTreeMap<String, String>, BTreeMap<String, Vec<String>>) {
        let objects = model
            .entries
            .iter()
            .map(|(id, e)| {
                let mut fields: Vec<String> = e
                    .fields()
                    .iter()
                    .map(|(k, v)| format!("{k}={v:?}"))
                    .collect();
                fields.sort();
                let types: Vec<&str> = e.types().map(|t| t.qualified).collect();
                (id.clone(), format!("{types:?} {} {fields:?}", e.defined()))
            })
            .collect();
        let by_type = model
            .by_type
            .iter()
            .filter(|(_, ids)| !ids.is_empty())
            .map(|(t, ids)| {
                let mut ids = ids.clone();
                ids.sort();
                (t.clone(), ids)
            })
            .collect();
        (objects, by_type)
    }

    /// `edit` made of the files `texts`: the model patched, and decoded anew, alike.
    fn patched_as_decoded(
        texts: &[(String, String)],
        edit: impl for<'a> FnOnce(&[File<'a>]) -> Edits<'a>,
    ) -> usize {
        let lines: Vec<LineIndex> = texts.iter().map(|(_, t)| LineIndex::new(t)).collect();
        let indexes: Vec<Index> = texts.iter().map(|(_, t)| Index::build(t)).collect();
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
        let edits: Vec<(String, Vec<_>)> = edit(&files)
            .into_iter()
            .map(|(n, e)| (n.to_string(), e))
            .collect();
        assert!(!edits.is_empty(), "the edit changes nothing");
        let after: Vec<(String, String)> = texts
            .iter()
            .map(|(n, t)| match edits.iter().find(|(m, _)| m == n) {
                Some((_, e)) => (n.clone(), apply(t, e)),
                None => (n.clone(), t.clone()),
            })
            .collect();

        let mut model = decode_all(texts);
        let changed: Vec<&File> = files
            .iter()
            .filter(|f| edits.iter().any(|(n, _)| n == f.name))
            .collect();
        let before: Vec<File> = changed
            .iter()
            .map(|f| File {
                name: f.name,
                text: f.text,
                lines: f.lines,
                index: f.index,
            })
            .collect();
        let lines: Vec<LineIndex> = after.iter().map(|(_, t)| LineIndex::new(t)).collect();
        let indexes: Vec<Index> = after.iter().map(|(_, t)| Index::build(t)).collect();
        let files: Vec<File> = after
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
        let count = refresh(&mut model, &before, &files).unwrap();
        assert_eq!(snapshot(&model), snapshot(&decode_all(&after)));
        count
    }

    #[test]
    fn a_rename_patched_as_decoded() {
        let texts = micro_grid();
        let model = decode_all(&texts);
        let line = model.by_type["ACLineSegment"][0].clone();
        let n = patched_as_decoded(&texts, |files| {
            edit::rename(files, &line, "_renamed").unwrap()
        });
        // The line under both names, its terminals and what else refers to it.
        assert!(n >= 4, "{n}");
    }

    #[test]
    fn a_deletion_patched_as_decoded() {
        let texts = micro_grid();
        let model = decode_all(&texts);
        let line = model.by_type["ACLineSegment"][1].clone();
        patched_as_decoded(&texts, |files| {
            edit::delete(files, &HashSet::from([line.as_str()])).edits
        });
    }

    #[test]
    fn a_field_set_patched_as_decoded() {
        let texts = micro_grid();
        let model = decode_all(&texts);
        let line = model.by_type["ACLineSegment"][0].clone();
        let n = patched_as_decoded(&texts, |files| {
            edit::set_field(files, "", &line, "IdentifiedObject.name", "renamed").unwrap()
        });
        assert_eq!(n, 1);
    }

    #[test]
    fn a_breaker_added_patched_as_decoded() {
        let texts = micro_grid();
        let model = decode_all(&texts);
        let datasets = [model];
        let m = Model::new(&datasets);
        let g = grid::build(&m);
        let t = tree::build(&m);
        let (sub, inside) = g
            .nodes
            .iter()
            .filter(|n| n.kind == "Substation")
            .find_map(|n| Some((n.id.clone(), g.inside_of(&n.id)?)))
            .unwrap();
        let level = inside.groups[0].id.clone();
        let mut k = 0u8;
        let n = patched_as_decoded(&texts, |files| {
            let op = serde_json::json!({ "op": "add", "class": "Breaker", "level": level });
            let mut random = || {
                k += 1;
                [k; 16]
            };
            crate::topology::apply(files, &t, inside, &op, &mut random)
                .unwrap_or_else(|e| panic!("{sub}: {e}"))
                .edits
        });
        // The breaker, its terminals and connectivity nodes at least.
        assert!(n >= 3, "{n}");
    }

    #[test]
    fn an_edit_of_the_root_is_refused() {
        let texts = micro_grid();
        let (name, text) = &texts[1];
        let after = text.replacen("xmlns:cim=", "xmlns:x=\"urn:x\" xmlns:cim=", 1);
        let (lines, index) = (LineIndex::new(&after), Index::build(&after));
        let files = [File {
            name,
            text: &after,
            lines: &lines,
            index: &index,
        }];
        let (old_lines, old_index) = (LineIndex::new(text), Index::build(text));
        let before = [File {
            name,
            text,
            lines: &old_lines,
            index: &old_index,
        }];
        let mut model = decode_all(&texts);
        assert!(refresh(&mut model, &before, &files).is_err());
    }
}
