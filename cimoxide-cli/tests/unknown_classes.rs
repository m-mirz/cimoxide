//! Objects of classes no table knows are left out of most output, and said to be.

use std::path::Path;
use std::process::{Command, Output};

const XML: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:cim="http://iec.ch/TC57/CIM100#">
  <cim:BaseVoltage rdf:ID="_a"/>
  <cim:NoSuchClass rdf:ID="_b"/>
  <cim:NoSuchClass rdf:ID="_c"/>
</rdf:RDF>"##;

fn cimox(args: &[&str]) -> (String, String) {
    let file =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("unknown-{}.xml", args.concat()));
    std::fs::write(&file, XML).unwrap();
    let Output { stdout, stderr, .. } = Command::new(env!("CARGO_BIN_EXE_cimox"))
        .args(args)
        .arg(&file)
        .output()
        .expect("run cimox");
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (text(stdout), text(stderr))
}

#[test]
fn import_counts_them_apart() {
    let (out, _) = cimox(&["import"]);
    assert!(out.contains("Total elements: 1 "), "{out}");
    assert!(out.contains("Of classes no profile has"), "{out}");
    let (out, _) = cimox(&["import", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        json["unknown_classes"]["http://iec.ch/TC57/CIM100#NoSuchClass"],
        2
    );
}

#[test]
fn validate_and_json_warn() {
    for (args, fate) in [
        (&["validate"][..], "not validated"),
        (&["convert", "--to", "json"], "left out of the JSON"),
    ] {
        let (_, err) = cimox(args);
        assert!(
            err.contains("2 object(s) of 1 class(es)") && err.contains(fate),
            "{err}"
        );
    }
}
