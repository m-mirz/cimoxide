//! The classes for unbalanced grids: read, written to a file of their own and
//! read back, with units and names as `phases.rs` has them.

use cimmodel::base::AttrKind;
use cimmodel::convert::{
    dataset_from_json, dataset_to_json, dataset_to_xml, dataset_to_xml_for_profile,
};
use cimmodel::registry::type_registry;
use cimmodel::{CimDataset, phases};

/// A load with parts, and a line of two phases with its matrix.
const GRID: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:cim="http://iec.ch/TC57/CIM100#">
  <cim:EnergyConsumer rdf:ID="_load">
    <cim:IdentifiedObject.name>Load</cim:IdentifiedObject.name>
    <cim:EnergyConsumer.p>0.07</cim:EnergyConsumer.p>
    <cim:EnergyConsumer.phaseConnection rdf:resource="http://iec.ch/TC57/CIM100#PhaseShuntConnectionKind.Y"/>
  </cim:EnergyConsumer>
  <cim:EnergyConsumerPhase rdf:ID="_load-a">
    <cim:IdentifiedObject.mRID>load-a</cim:IdentifiedObject.mRID>
    <cim:IdentifiedObject.name>Load A</cim:IdentifiedObject.name>
    <cim:EnergyConsumerPhase.EnergyConsumer rdf:resource="#_load"/>
    <cim:EnergyConsumerPhase.phase rdf:resource="http://iec.ch/TC57/CIM100#SinglePhaseKind.A"/>
    <cim:EnergyConsumerPhase.p>0.07</cim:EnergyConsumerPhase.p>
  </cim:EnergyConsumerPhase>
  <cim:ACLineSegment rdf:ID="_line">
    <cim:Conductor.length>2</cim:Conductor.length>
    <cim:ACLineSegment.PerLengthImpedance rdf:resource="#_z"/>
  </cim:ACLineSegment>
  <cim:LinearShuntCompensator rdf:ID="_cap">
    <cim:IdentifiedObject.name>Cap</cim:IdentifiedObject.name>
    <cim:ShuntCompensator.phaseConnection rdf:resource="http://iec.ch/TC57/CIM100#PhaseShuntConnectionKind.D"/>
  </cim:LinearShuntCompensator>
  <cim:LinearShuntCompensatorPhase rdf:ID="_cap-b">
    <cim:ShuntCompensatorPhase.ShuntCompensator rdf:resource="#_cap"/>
    <cim:LinearShuntCompensatorPhase.bPerSection>0.001</cim:LinearShuntCompensatorPhase.bPerSection>
  </cim:LinearShuntCompensatorPhase>
  <cim:PerLengthPhaseImpedance rdf:ID="_z">
    <cim:PerLengthPhaseImpedance.conductorCount>1</cim:PerLengthPhaseImpedance.conductorCount>
  </cim:PerLengthPhaseImpedance>
  <cim:PhaseImpedanceData rdf:ID="_z-11">
    <cim:PhaseImpedanceData.PhaseImpedance rdf:resource="#_z"/>
    <cim:PhaseImpedanceData.row>1</cim:PhaseImpedanceData.row>
    <cim:PhaseImpedanceData.column>1</cim:PhaseImpedanceData.column>
    <cim:PhaseImpedanceData.r>0.29</cim:PhaseImpedanceData.r>
  </cim:PhaseImpedanceData>
</rdf:RDF>"##;

fn grid() -> CimDataset {
    CimDataset::decode_str(GRID).unwrap()
}

fn same(a: &CimDataset, b: &CimDataset) {
    assert_eq!(dataset_to_json(a), dataset_to_json(b));
}

#[test]
fn the_objects_are_of_known_classes() {
    let ds = grid();
    assert!(ds.foreign.is_empty(), "{:?}", ds.unknown_classes());
    assert_eq!(ds.by_type["EnergyConsumerPhase"], ["_load-a"]);
    let part = &ds.entries["_load-a"];
    assert_eq!(
        part.get_ref("EnergyConsumerPhase.EnergyConsumer"),
        Some("_load")
    );
    assert_eq!(
        part.get_ref("EnergyConsumerPhase.phase"),
        Some("SinglePhaseKind.A")
    );
}

#[test]
fn they_are_written_and_read_back() {
    let ds = grid();
    same(
        &ds,
        &CimDataset::decode_str(&dataset_to_xml(&ds).unwrap()).unwrap(),
    );
    let json = dataset_to_json(&ds).to_string();
    same(&ds, &dataset_from_json(&json).unwrap());
}

/// PH holds the parts and what CGMES's objects have with them; EQ and SSH hold
/// nothing of it. Together they are the grid again.
#[test]
fn they_go_to_a_file_of_their_own() {
    let ds = grid();
    let file = |code| dataset_to_xml_for_profile(&ds, code).unwrap();
    let (eq, ssh, ph) = (file("EQ"), file("SSH"), file(phases::CODE));

    assert!(ph.contains(phases::PROFILE), "{ph}");
    for text in [
        "<cim:EnergyConsumerPhase rdf:ID=\"_load-a\">",
        "<cim:IdentifiedObject.name>Load A</cim:IdentifiedObject.name>",
        "<cim:EnergyConsumer rdf:about=\"#_load\">",
        "rdf:resource=\"http://iec.ch/TC57/CIM100#PhaseShuntConnectionKind.Y\"",
        "<cim:ACLineSegment.PerLengthImpedance rdf:resource=\"#_z\"/>",
        "<cim:ShuntCompensator rdf:about=\"#_cap\">",
    ] {
        assert!(ph.contains(text), "{text} not in {ph}");
    }
    for text in ["<cim:EnergyConsumer.p>", "<cim:Conductor.length>", ">Load<"] {
        assert!(!ph.contains(text), "{text} in {ph}");
    }
    for text in ["Phase", "PerLength", "phaseConnection"] {
        assert!(!eq.contains(text) && !ssh.contains(text), "{text}");
    }

    let mut all = CimDataset::new();
    for xml in [eq, ssh, ph] {
        all.merge(CimDataset::decode_str(&xml).unwrap());
    }
    for (id, e) in &ds.entries {
        assert_eq!(e.to_json_value(), all.entries[id].to_json_value(), "{id}");
        assert_eq!(e.type_name(), all.entries[id].type_name());
    }
}

/// Every class inherits what its superclass has, and every reference and
/// enumeration names something the table holds.
#[test]
fn the_table_is_whole() {
    let reg = type_registry();
    let schema = reg.schema("cgmes").unwrap();
    let new: Vec<_> = schema
        .classes
        .iter()
        .filter(|c| c.origins == [phases::CODE])
        .collect();
    assert_eq!(new.len(), 10);
    for class in &new {
        assert!(
            !class.comment.is_empty() && !class.comment.contains("  "),
            "{}",
            class.local
        );
        for a in class.attrs {
            assert_eq!(a.id.split_once('.').unwrap().0, class.local);
            assert!(
                !a.comment.is_empty() && !a.comment.contains("  "),
                "{}",
                a.id
            );
            match a.kind {
                AttrKind::Association => assert!(reg.by_type_name(a.range).is_some(), "{}", a.id),
                AttrKind::Enum => assert!(schema.enumeration(a.range).is_some(), "{}", a.id),
                AttrKind::Literal => assert!(!a.xsd.is_empty(), "{}", a.id),
            }
        }
    }
    let chain = |c: &str| -> Vec<&str> {
        reg.chain(reg.by_type_name(c).unwrap())
            .iter()
            .map(|c| c.local)
            .collect()
    };
    assert_eq!(
        chain("LinearShuntCompensatorPhase"),
        [
            "IdentifiedObject",
            "PowerSystemResource",
            "ShuntCompensatorPhase",
            "LinearShuntCompensatorPhase"
        ]
    );
    assert_eq!(
        chain("PerLengthPhaseImpedance"),
        [
            "IdentifiedObject",
            "PerLengthLineParameter",
            "PerLengthImpedance",
            "PerLengthPhaseImpedance"
        ]
    );
    assert!(schema.enums.is_sorted_by_key(|e| e.local));
    assert!(schema.profiles.is_sorted());
}

/// What the CGMES table had, it has still, in the same places.
#[test]
fn cgmes_stays_as_it_is() {
    let before = &cimmodel::cgmes_classes::SCHEMA;
    let after = phases::extend(before);
    for (a, b) in after.classes.iter().zip(before.classes) {
        assert_eq!(
            (a.local, a.super_class, a.concrete),
            (b.local, b.super_class, b.concrete)
        );
        for attr in b.attrs {
            assert!(a.attr(attr.id).is_some(), "{}", attr.id);
        }
    }
    assert_eq!(
        phases::extend(after).classes.len(),
        after.classes.len(),
        "added twice"
    );
}

#[test]
fn unknown_classes_are_counted() {
    let xml = GRID
        .replace("EnergyConsumerPhase rdf:ID", "NoSuchClass rdf:ID")
        .replace("</cim:EnergyConsumerPhase>", "</cim:NoSuchClass>");
    let ds = CimDataset::decode_str(&xml).unwrap();
    let unknown: Vec<_> = ds.unknown_classes().into_iter().collect();
    assert_eq!(unknown, [("http://iec.ch/TC57/CIM100#NoSuchClass", 1)]);
}
