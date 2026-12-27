//! `cimoxide/convert`: a grid of another format, or a CGMES 2.4.15 model set,
//! written as a CGMES 3.0 model set into a directory of its own.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsp_types::Url;

#[derive(serde::Deserialize)]
pub struct Params {
    /// The file to convert: of a format of [`cimimport::Format`], or one of a
    /// CGMES 2.4.15 set.
    pub uri: Url,
    /// Files that add to it, as [`cimimport::adds`] says; if none, one beside it
    /// of the same name.
    #[serde(default)]
    pub added: Vec<Url>,
    /// Where the files go. A directory, as the client knows the workspace.
    pub out: Url,
    /// Replace files of the same names.
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Done {
    /// The format converted from.
    pub from: &'static str,
    /// The files written; empty where some `exist`.
    pub files: Vec<Url>,
    pub notes: Vec<String>,
    /// The names already there, for which nothing is written unless told to.
    pub exist: Vec<String>,
    /// CIM files besides, which are now of one set with those written.
    pub others: usize,
}

/// Converts what `p` asks for. `set` has the CIM files of `p.uri`'s model set,
/// asked for only where that file is one of them.
pub fn convert(p: &Params, set: impl FnOnce() -> Vec<(PathBuf, Arc<str>)>) -> Result<Done, String> {
    let path = |u: &Url| {
        u.to_file_path()
            .map_err(|()| format!("{u} is no file on this machine"))
    };
    let (source, out) = (path(&p.uri)?, path(&p.out)?);
    let name = source.to_string_lossy();
    // Of a `.json` file only its contents tell; `convert_with` says if it is none.
    let known = cimimport::convertible(&name) || cimimport::may_be(&name);
    let (from, mut model, sources) = match known {
        true => {
            let bytes = std::fs::read(&source).map_err(|e| format!("reading {name}: {e}"))?;
            let mut added = (p.added.iter())
                .map(|u| Ok(path(u)?.to_string_lossy().into_owned()))
                .collect::<Result<Vec<_>, String>>()?;
            if added.is_empty() {
                added = cimimport::beside(&name, |name| Path::new(name).is_file());
            }
            let read = |name: String| match std::fs::read(&name) {
                Ok(bytes) => Ok((name, bytes)),
                Err(e) => Err(format!("reading {name}: {e}")),
            };
            let added = (added.into_iter().map(read)).collect::<Result<Vec<_>, String>>()?;
            let added: Vec<_> = added.iter().map(|(n, b)| (n.as_str(), &b[..])).collect();
            let options = cimimport::Options::default();
            let model = cimimport::convert_with(&name, &bytes, &added, &options)
                .map_err(|e| e.to_string())?;
            let format = cimimport::Format::told(&name, &bytes);
            let from = format.map_or("", cimimport::Format::name);
            (from, model, vec![source.clone()])
        }
        false => {
            let files = set();
            let names: Vec<String> = files.iter().map(|(p, _)| p.display().to_string()).collect();
            let texts: Vec<(&str, &str)> = names
                .iter()
                .zip(&files)
                .map(|(n, (_, t))| (n.as_str(), &**t))
                .collect();
            let model = cimimport::cgmes24(&texts).map_err(|e| e.to_string())?;
            let sources = files.into_iter().map(|(p, _)| p).collect();
            ("CGMES 2.4.15", model, sources)
        }
    };
    // A set's directory has several files; a file's gives the name of the model's.
    let stem = match from {
        "CGMES 2.4.15" => "cgmes3".into(),
        _ => source.file_stem().unwrap_or_default().to_string_lossy(),
    };
    let names = sources.iter().filter_map(|p| p.file_name());
    let names: Vec<_> = names.map(|n| n.to_string_lossy()).collect();
    let kept = model.source.file(&stem, &names.join(", "));
    model.files.extend(kept);
    write(&out, from, model, &sources, p.overwrite)
}

fn write(
    out: &Path,
    from: &'static str,
    model: cimimport::Converted,
    sources: &[PathBuf],
    overwrite: bool,
) -> Result<Done, String> {
    let paths: Vec<PathBuf> = model.files.iter().map(|(n, _)| out.join(n)).collect();
    // Files converted from CGMES 2.4.15 keep their names.
    let same = |a: &Path, b: &Path| {
        a.canonicalize()
            .is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
    };
    if let Some(p) = paths.iter().find(|p| sources.iter().any(|s| same(p, s))) {
        return Err(format!("{} is a file being converted", p.display()));
    }
    let exist: Vec<String> = (paths.iter().zip(&model.files))
        .filter(|(p, _)| p.exists())
        .map(|(_, (name, _))| name.clone())
        .collect();
    let mut done = Done {
        from,
        files: Vec::new(),
        notes: model.notes,
        exist,
        others: 0,
    };
    if !done.exist.is_empty() && !overwrite {
        return Ok(done);
    }
    std::fs::create_dir_all(out).map_err(|e| format!("creating {}: {e}", out.display()))?;
    for (path, (_, xml)) in paths.iter().zip(&model.files) {
        std::fs::write(path, xml).map_err(|e| format!("writing {}: {e}", path.display()))?;
        done.files.extend(Url::from_file_path(path));
    }
    let there = crate::validate::collect(
        &crate::validate::SetKey::Dir(out.to_path_buf()),
        &[],
        &Default::default(),
    );
    done.others = there.iter().filter(|(p, _)| !paths.contains(p)).count();
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASE: &str = "function mpc = two\nmpc.version = '2';\nmpc.baseMVA = 100;\n\
        mpc.bus = [\n1 3 0 0 0 0 1 1 0 110 1 1.1 0.9;\n2 1 10 5 0 0 1 1 0 110 1 1.1 0.9;\n];\n\
        mpc.gen = [\n1 10 5 50 -50 1 100 1 50 0;\n];\n\
        mpc.branch = [\n1 2 0.01 0.1 0 100 0 0 0 0 1 -360 360;\n];\n";

    /// A directory of the test's own, emptied.
    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cimlsp-{}-{name}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn params(source: &Path, out: &Path, overwrite: bool) -> Params {
        Params {
            uri: Url::from_file_path(source).unwrap(),
            added: Vec::new(),
            out: Url::from_file_path(out).unwrap(),
            overwrite,
        }
    }

    #[test]
    fn a_case_is_written_and_kept_unless_told_to_overwrite() {
        let dir = dir("case");
        let (case, out) = (dir.join("two.m"), dir.join("two"));
        std::fs::write(&case, CASE).unwrap();
        let none = || panic!("a case is no set");
        let done = convert(&params(&case, &out, false), none).unwrap();
        assert_eq!((done.from, done.others), ("MATPOWER", 0));
        assert_eq!(done.files.len(), 4);
        assert!(!done.notes.is_empty());

        let eq = out.join("two_EQ.xml");
        std::fs::write(&eq, "mine").unwrap();
        let again = convert(&params(&case, &out, false), none).unwrap();
        assert!(again.files.is_empty());
        assert_eq!(again.exist.len(), 4);
        assert_eq!(std::fs::read_to_string(&eq).unwrap(), "mine");

        let again = convert(&params(&case, &out, true), none).unwrap();
        assert_eq!(again.files, done.files);
        assert_ne!(std::fs::read_to_string(&eq).unwrap(), "mine");

        // Another model's file there is of the same set.
        std::fs::copy(&eq, out.join("other_EQ.xml")).unwrap();
        let again = convert(&params(&case, &out, true), none).unwrap();
        assert_eq!(again.others, 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_left_out_is_written_beside_the_model() {
        let dir = dir("source");
        let (case, out) = (dir.join("two.m"), dir.join("two"));
        let costs = "mpc.gencost = [\n2 0 0 3 0.01 20 0;\n];\n";
        std::fs::write(&case, format!("{CASE}{costs}")).unwrap();
        let none = || panic!("a case is no set");
        let done = convert(&params(&case, &out, false), none).unwrap();
        assert_eq!((done.files.len(), done.others), (5, 0));
        assert!(done.files[0].path().ends_with("two_EQ.xml"));
        let kept = std::fs::read_to_string(out.join("two.source.json")).unwrap();
        assert!(kept.contains("\"table\":\"gencost\""), "{kept}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_no_grid_is_an_error() {
        let dir = dir("none");
        let script = dir.join("script.m");
        std::fs::write(&script, "disp('hello')").unwrap();
        let out = dir.join("script");
        assert!(convert(&params(&script, &out, false), Vec::new).is_err());
        assert!(!out.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_2_4_set_is_converted_whole_but_not_over_itself() {
        let dir = dir("old");
        let text: Arc<str> = Arc::from(
            r##"<rdf:RDF xmlns:cim="http://iec.ch/TC57/2013/CIM-schema-cim16#" xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<md:FullModel rdf:about="urn:uuid:eq"><md:Model.profile>http://entsoe.eu/CIM/EquipmentCore/3/1</md:Model.profile></md:FullModel>
<cim:BaseVoltage rdf:ID="_bv"><cim:BaseVoltage.nominalVoltage>10</cim:BaseVoltage.nominalVoltage></cim:BaseVoltage>
</rdf:RDF>"##,
        );
        let old = dir.join("a_EQ.xml");
        std::fs::write(&old, &*text).unwrap();
        let set = || vec![(old.clone(), text.clone())];
        let done = convert(&params(&old, &dir.join("new"), false), set).unwrap();
        assert_eq!(done.from, "CGMES 2.4.15");
        assert_eq!(done.files.len(), 1);
        let e = convert(&params(&old, &dir, true), set).unwrap_err();
        assert!(e.contains("being converted"), "{e}");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), &*text);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
