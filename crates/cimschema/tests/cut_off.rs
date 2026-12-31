//! A schema file that is cut off is an error: what was read of it would pass for the profile.

use std::path::{Path, PathBuf};

use cimschema::family;
use cimschema::import::{import_profiles, import_schema_paths};

const VOCABULARY: &str = r##"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
         xmlns:rdfs="http://www.w3.org/2000/01/rdf-schema#">
  <rdf:Description rdf:about="http://iec.ch/TC57/CIM100#Line">
    <rdf:type rdf:resource="http://www.w3.org/2000/01/rdf-schema#Class"/>
    <rdfs:label xml:lang="en">Line</rdfs:label>
  </rdf:Description>
</rdf:RDF>"##;

const DESCRIPTOR: &str = r##"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
         xmlns:dcat="http://www.w3.org/ns/dcat#">
  <rdf:Description rdf:about="http://example.org/Profile">
    <dcat:keyword>EQ</dcat:keyword>
  </rdf:Description>
</rdf:RDF>"##;

/// Asserts that `read` takes `text` whole, and refuses it, naming the file, cut anywhere.
fn refuses_a_part(name: &str, text: &str, read: impl Fn(&Path) -> Result<(), String>) {
    let path: PathBuf =
        std::env::temp_dir().join(format!("cimoxide-{}-{name}.rdf", std::process::id()));
    let file = path.to_str().unwrap();
    let result = |text: &str| {
        std::fs::write(&path, text).unwrap();
        read(&path)
    };
    let whole = result(text);
    let wrong: Vec<usize> = (0..text.len())
        .filter(|&n| !result(&text[..n]).is_err_and(|e| e.contains(file)))
        .collect();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(whole, Ok(()));
    assert!(
        wrong.is_empty(),
        "taken, or the file not named, when cut at {wrong:?}"
    );
}

#[test]
fn a_vocabulary() {
    refuses_a_part("vocabulary", VOCABULARY, |path| {
        import_schema_paths(&[path.to_path_buf()], &family::CGMES, false)
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
}

#[test]
fn a_descriptor() {
    refuses_a_part("descriptor", DESCRIPTOR, |path| {
        import_profiles(&[path.to_path_buf()])
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
}
