//! Shapes that only a query can check ([`cimschema::shacl::as_query`]), run on a small model.

#![cfg(feature = "sparql-shapes")]

use cimmodel::CimDataset;
use cimschema::shacl::ttl_import::import_ttl_file;
use cimsparql::{CimStore, QueryResults};
use cimvalidation::sparql_shapes::prepare;

const MODEL: &str = r##"<rdf:RDF xmlns:cim="http://iec.ch/TC57/CIM100#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <cim:Substation rdf:ID="_s1"><cim:IdentifiedObject.name>one</cim:IdentifiedObject.name></cim:Substation>
  <cim:Substation rdf:ID="_s2"/>
  <cim:VoltageLevel rdf:ID="_v1"><cim:VoltageLevel.Substation rdf:resource="#_s1"/><cim:VoltageLevel.highVoltageLimit>120</cim:VoltageLevel.highVoltageLimit></cim:VoltageLevel>
  <cim:VoltageLevel rdf:ID="_v2"><cim:VoltageLevel.Substation rdf:resource="#_v1"/><cim:VoltageLevel.highVoltageLimit>90</cim:VoltageLevel.highVoltageLimit></cim:VoltageLevel>
  <cim:VoltageLevel rdf:ID="_v3"><cim:VoltageLevel.Substation rdf:resource="#_s1"/></cim:VoltageLevel>
</rdf:RDF>"##;

/// What a shape on the objects of `class`, which a query selects, finds: each result's focus
/// node. Or why it cannot be checked.
fn selected(class: &str, body: &str) -> Result<Vec<String>, String> {
    run(&format!(
        r#"ex:S a sh:NodeShape ; sh:target [ a sh:SPARQLTarget ; sh:select "SELECT ?this WHERE {{ ?this a cim:{class} }}" ] ; {body} ."#
    ))
}

fn run(shapes: &str) -> Result<Vec<String>, String> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("as-query-{}-{n}.ttl", std::process::id()));
    let text = format!(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .\n\
         @prefix cim: <http://iec.ch/TC57/CIM100#> .\n@prefix ex: <urn:ex#> .\n{shapes}\n"
    );
    std::fs::write(&path, text).unwrap();
    let file = import_ttl_file(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    if let Some((_, why)) = file.not_as_query.into_iter().next() {
        return Err(why);
    }
    let store = CimStore::from_dataset(&CimDataset::decode_str(MODEL).unwrap()).unwrap();
    let mut found = Vec::new();
    for constraint in &file.as_query {
        let query = prepare(constraint, &file.prefixes).unwrap();
        let Ok(QueryResults::Solutions(rows)) = store.query_in(&query, &[]) else {
            panic!("{query}");
        };
        for row in rows {
            let this = row.unwrap().get("this").unwrap().to_string();
            found.push(this.rsplit(['#', '_']).next().unwrap().replace('>', ""));
        }
    }
    found.sort();
    Ok(found)
}

fn on_path(class: &str, path: &str, constraint: &str) -> Vec<String> {
    selected(
        class,
        &format!("sh:property [ sh:path {path} ; {constraint} ]"),
    )
    .unwrap()
}

#[test]
fn each_constraint_reports_what_does_not_conform() {
    let name = "cim:IdentifiedObject.name";
    let limit = "cim:VoltageLevel.highVoltageLimit";
    let substation = "cim:VoltageLevel.Substation";
    let levels = "[ sh:inversePath cim:VoltageLevel.Substation ]";
    for (class, path, constraint, expected) in [
        ("Substation", name, "sh:minCount 1", vec!["s2"]),
        ("Substation", name, "sh:maxCount 0", vec!["s1"]),
        ("Substation", levels, "sh:minCount 2", vec!["s2"]),
        ("Substation", levels, "sh:maxCount 1", vec!["s1"]),
        ("Substation", levels, "sh:maxCount 2", vec![]),
        ("Substation", name, "sh:hasValue \"one\"", vec!["s2"]),
        ("Substation", name, "sh:in ( \"two\" )", vec!["s1"]),
        ("Substation", name, "sh:in ( \"one\" \"two\" )", vec![]),
        ("Substation", name, "sh:minLength 4", vec!["s1"]),
        ("Substation", name, "sh:maxLength 3", vec![]),
        ("VoltageLevel", limit, "sh:minInclusive 100", vec!["v2"]),
        ("VoltageLevel", limit, "sh:maxExclusive 120", vec!["v1"]),
        (
            "VoltageLevel",
            substation,
            "sh:class cim:Substation",
            vec!["v2"],
        ),
        // Two constraints, a result for each.
        (
            "Substation",
            name,
            "sh:minCount 1 ; sh:minLength 4",
            vec!["s1", "s2"],
        ),
    ] {
        assert_eq!(
            on_path(class, path, constraint),
            expected,
            "{path} {constraint}"
        );
    }
}

#[test]
fn logical_constraints_give_one_result_for_a_node() {
    let limit = |c: &str| format!("[ sh:path cim:VoltageLevel.highVoltageLimit ; {c} ]");
    let (given, high) = (limit("sh:minCount 1"), limit("sh:minInclusive 100"));
    let found = |body: &str| selected("VoltageLevel", body).unwrap();
    assert_eq!(found(&format!("sh:and ( {given} {high} )")), ["v2", "v3"]);
    assert_eq!(found(&format!("sh:or ( {given} {high} )")), [""; 0]);
    assert_eq!(found(&format!("sh:not {given}")), ["v1", "v2"]);
}

#[test]
fn a_class_is_counted_over_the_model() {
    let count = |class: &str, constraint: &str| {
        run(&format!(
            "ex:S a sh:NodeShape ; sh:targetNode cim:{class} ; sh:property [ sh:path [ sh:inversePath rdf:type ] ; {constraint} ] ."
        ))
        .unwrap()
    };
    assert_eq!(count("Substation", "sh:maxCount 1"), ["Substation"]);
    assert_eq!(count("Substation", "sh:maxCount 2"), [""; 0]);
    assert_eq!(count("Bay", "sh:minCount 1"), ["Bay"]);
}

#[test]
fn what_cannot_be_written_as_a_query_is_named() {
    for body in [
        "sh:property [ sh:path cim:IdentifiedObject.name ; sh:uniqueLang true ]",
        "sh:property [ sh:path cim:IdentifiedObject.name ; sh:minCount 9 ]",
        "sh:and ( [ sh:path cim:IdentifiedObject.name ; sh:pattern \"x\" ] )",
        "sh:property [ sh:path [ sh:zeroOrMorePath cim:IdentifiedObject.name ] ; sh:minCount 1 ]",
    ] {
        assert!(selected("Substation", body).is_err(), "{body}");
    }
}
