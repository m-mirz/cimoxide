//! Telling CGMES 2.4.15 from what only mentions it, and reading it as what it is.

use cimmodel::CimDataset;

const CIM16: &str = "http://iec.ch/TC57/2013/CIM-schema-cim16#";
const CIM100: &str = "http://iec.ch/TC57/CIM100#";

fn decode(cim: &str, body: &str) -> CimDataset {
    CimDataset::decode_str(&format!(
        r##"<rdf:RDF xmlns:cim="{cim}" xmlns:cim16="{CIM16}" xmlns:dm="http://iec.ch/TC57/61970-552/DifferenceModel/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">{body}</rdf:RDF>"##
    ))
    .unwrap()
}

const VOLTAGE: &str = r#"<cim:BaseVoltage rdf:ID="_a"/>"#;

#[test]
fn an_object_of_cim16_makes_it_2_4() {
    assert!(decode(CIM16, VOLTAGE).is_cgmes_2_4());
    // The namespace declared, or named by a value, does not.
    assert!(!decode(CIM100, VOLTAGE).is_cgmes_2_4());
}

#[test]
fn a_merged_set_tells_of_one_2_4_file() {
    let other = VOLTAGE.replace("_a", "_b");
    let mut set = decode(CIM100, VOLTAGE);
    set.merge(decode(CIM16, &other));
    assert!(set.is_cgmes_2_4());
}

#[test]
fn a_difference_model_is_told_by_its_statements() {
    let body = format!(
        r#"<dm:DifferenceModel rdf:about="urn:uuid:d"><dm:DifferenceModel.forwardDifferences rdf:parseType="Statements">{VOLTAGE}</dm:DifferenceModel.forwardDifferences></dm:DifferenceModel>"#
    );
    assert!(decode(CIM16, &body).is_cgmes_2_4());
    assert!(!decode(CIM100, &body).is_cgmes_2_4());
}

#[cfg(feature = "cgmes-2-4")]
#[test]
fn each_version_is_read_with_its_own_classes() {
    use cimmodel::registry::{CGMES_2_4, CGMES_3};
    // What 3.0 dropped, and what it added.
    let old = decode(
        CIM16,
        r#"<cim:DCTopologicalNode rdf:ID="_a"/><cim:EnergyArea rdf:ID="_b"/>"#,
    );
    assert_eq!(old.version, Some(&CGMES_2_4));
    let class = old.entries["_a"].class();
    assert_eq!(class.ns, CIM16);
    let new = decode(CIM100, r#"<cim:DCTopologicalNode rdf:ID="_a"/>"#);
    assert_eq!(new.version, Some(&CGMES_3));
    assert_eq!(new.entries["_a"].class().ns, CIM100);

    // Written back, its namespace is its own.
    let xml = cimmodel::convert::dataset_to_xml(&old).unwrap();
    assert!(xml.contains(CIM16) && !xml.contains(CIM100), "{xml}");

    // For a conversion, which makes 3.0 of it.
    let text = format!(
        r##"<rdf:RDF xmlns:cim="{CIM16}" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">{VOLTAGE}</rdf:RDF>"##
    );
    let read = CimDataset::decode_str_as_cgmes_3(&text).unwrap();
    assert_eq!(read.entries["_a"].class().ns, CIM100);
    assert!(read.is_cgmes_2_4());
}
