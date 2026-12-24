//! CGMES 2.4.15 into 3.0, on a small grid that has each thing the versions
//! differ in: a boundary node, limits, a machine's sequence impedances, a
//! transformer with its impedance at end 2, a source, a switch.

use cimmodel::{CimDataset, Element};

fn doc(id: &str, profiles: &[&str], on: &[&str], body: &str) -> String {
    let profiles: String = profiles
        .iter()
        .map(|p| format!("<md:Model.profile>http://entsoe.eu/CIM/{p}</md:Model.profile>"))
        .collect();
    let on: String = on
        .iter()
        .map(|d| format!(r#"<md:Model.DependentOn rdf:resource="urn:uuid:{d}"/>"#))
        .collect();
    format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<rdf:RDF xmlns:cim="http://iec.ch/TC57/2013/CIM-schema-cim16#" xmlns:entsoe="http://entsoe.eu/CIM/SchemaExtension/3/1#" xmlns:md="http://iec.ch/TC57/61970-552/ModelDescription/1#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<md:FullModel rdf:about="urn:uuid:{id}"><md:Model.scenarioTime>2026-01-01T00:00:00Z</md:Model.scenarioTime><md:Model.created>2026-01-01T00:00:00Z</md:Model.created><md:Model.description>d</md:Model.description><md:Model.version>7</md:Model.version><md:Model.modelingAuthoritySet>http://a.example</md:Model.modelingAuthoritySet>{profiles}{on}</md:FullModel>
{body}
</rdf:RDF>"##
    )
}

const LIMIT_KIND: &str = "http://entsoe.eu/CIM/SchemaExtension/3/1#LimitTypeKind";

fn eq() -> String {
    let body = format!(
        r##"
<cim:BaseVoltage rdf:ID="_bv"><cim:BaseVoltage.nominalVoltage>10</cim:BaseVoltage.nominalVoltage></cim:BaseVoltage>
<cim:VoltageLevel rdf:ID="_vl"><cim:VoltageLevel.BaseVoltage rdf:resource="#_bv"/></cim:VoltageLevel>
<cim:SynchronousMachine rdf:ID="_g"><cim:Equipment.EquipmentContainer rdf:resource="#_vl"/><cim:ConductingEquipment.BaseVoltage rdf:resource="#_bv"/><cim:RotatingMachine.ratedS>50</cim:RotatingMachine.ratedS><cim:RotatingMachine.ratedU>10</cim:RotatingMachine.ratedU><cim:SynchronousMachine.x2>0.2</cim:SynchronousMachine.x2></cim:SynchronousMachine>
<cim:Terminal rdf:ID="_g_t"><cim:Terminal.ConductingEquipment rdf:resource="#_g"/></cim:Terminal>
<cim:GeneratingUnit rdf:ID="_u"><cim:GeneratingUnit.initialP>5</cim:GeneratingUnit.initialP></cim:GeneratingUnit>
<cim:Breaker rdf:ID="_b"><cim:Switch.normalOpen>false</cim:Switch.normalOpen></cim:Breaker>
<cim:EnergySource rdf:ID="_s"><cim:EnergySource.voltageMagnitude>10.5</cim:EnergySource.voltageMagnitude></cim:EnergySource>
<cim:PowerTransformer rdf:ID="_t"/>
<cim:PowerTransformerEnd rdf:ID="_t1"><cim:TransformerEnd.endNumber>1</cim:TransformerEnd.endNumber><cim:PowerTransformerEnd.PowerTransformer rdf:resource="#_t"/><cim:PowerTransformerEnd.ratedU>100</cim:PowerTransformerEnd.ratedU><cim:PowerTransformerEnd.x>0</cim:PowerTransformerEnd.x><cim:PowerTransformerEnd.b>0</cim:PowerTransformerEnd.b></cim:PowerTransformerEnd>
<cim:PowerTransformerEnd rdf:ID="_t2"><cim:TransformerEnd.endNumber>2</cim:TransformerEnd.endNumber><cim:PowerTransformerEnd.PowerTransformer rdf:resource="#_t"/><cim:PowerTransformerEnd.ratedU>10</cim:PowerTransformerEnd.ratedU><cim:PowerTransformerEnd.x>0.5</cim:PowerTransformerEnd.x><cim:PowerTransformerEnd.b>0.01</cim:PowerTransformerEnd.b></cim:PowerTransformerEnd>
<cim:OperationalLimitType rdf:ID="_patl"><entsoe:OperationalLimitType.limitType rdf:resource="{LIMIT_KIND}.patl"/><cim:OperationalLimitType.acceptableDuration>45000</cim:OperationalLimitType.acceptableDuration></cim:OperationalLimitType>
<cim:OperationalLimitType rdf:ID="_tatl"><entsoe:OperationalLimitType.limitType rdf:resource="{LIMIT_KIND}.tatl"/><cim:OperationalLimitType.acceptableDuration>900</cim:OperationalLimitType.acceptableDuration></cim:OperationalLimitType>
<cim:OperationalLimitSet rdf:ID="_set"><cim:OperationalLimitSet.Equipment rdf:resource="#_g"/></cim:OperationalLimitSet>
<cim:CurrentLimit rdf:ID="_l"><cim:OperationalLimit.OperationalLimitSet rdf:resource="#_set"/><cim:OperationalLimit.OperationalLimitType rdf:resource="#_patl"/><cim:CurrentLimit.value>1200</cim:CurrentLimit.value></cim:CurrentLimit>"##
    );
    doc(
        "eq",
        &[
            "EquipmentCore/3/1",
            "EquipmentOperation/3/1",
            "EquipmentShortCircuit/3/1",
        ],
        &["bd"],
        &body,
    )
}

fn ssh() -> String {
    doc(
        "ssh",
        &["SteadyStateHypothesis/1/1"],
        &["eq"],
        r##"<cim:Breaker rdf:about="#_b"><cim:Switch.open>true</cim:Switch.open></cim:Breaker>"##,
    )
}

fn tp() -> String {
    doc(
        "tp",
        &["Topology/4/1"],
        &["eq", "tpbd"],
        r##"<cim:Terminal rdf:about="#_g_t"><cim:Terminal.TopologicalNode rdf:resource="#_x_tn"/></cim:Terminal>"##,
    )
}

fn sv() -> String {
    doc(
        "sv",
        &["StateVariables/4/1"],
        &["tp"],
        r##"<cim:SvVoltage rdf:ID="_v"><cim:SvVoltage.TopologicalNode rdf:resource="#_x_tn"/><cim:SvVoltage.v>10</cim:SvVoltage.v><cim:SvVoltage.angle>0</cim:SvVoltage.angle></cim:SvVoltage>"##,
    )
}

fn eqbd() -> String {
    doc(
        "bd",
        &["EquipmentBoundary/3/1", "EquipmentBoundaryOperation/3/1"],
        &[],
        r##"<cim:Line rdf:ID="_line"><cim:IdentifiedObject.name>L</cim:IdentifiedObject.name></cim:Line>
<cim:ConnectivityNode rdf:ID="_x"><cim:IdentifiedObject.name>X</cim:IdentifiedObject.name><cim:ConnectivityNode.ConnectivityNodeContainer rdf:resource="#_line"/><entsoe:ConnectivityNode.boundaryPoint>true</entsoe:ConnectivityNode.boundaryPoint><entsoe:ConnectivityNode.fromEndIsoCode>BE</entsoe:ConnectivityNode.fromEndIsoCode></cim:ConnectivityNode>"##,
    )
}

fn tpbd() -> String {
    doc(
        "tpbd",
        &["TopologyBoundary/3/1"],
        &["bd"],
        r##"<cim:TopologicalNode rdf:ID="_x_tn"><cim:IdentifiedObject.name>X</cim:IdentifiedObject.name><entsoe:TopologicalNode.boundaryPoint>true</entsoe:TopologicalNode.boundaryPoint><entsoe:TopologicalNode.toEndIsoCode>NL</entsoe:TopologicalNode.toEndIsoCode></cim:TopologicalNode>
<cim:TopologicalNode rdf:ID="_y_tn"><entsoe:TopologicalNode.boundaryPoint>false</entsoe:TopologicalNode.boundaryPoint></cim:TopologicalNode>
<cim:ConnectivityNode rdf:about="#_x"><cim:ConnectivityNode.TopologicalNode rdf:resource="#_x_tn"/></cim:ConnectivityNode>"##,
    )
}

struct Set {
    files: Vec<(String, CimDataset)>,
    notes: Vec<String>,
}

impl Set {
    fn of(files: &[(&str, String)]) -> Self {
        let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
        let c = cimimport::cgmes24(&files).unwrap();
        Set {
            files: c
                .files
                .into_iter()
                .map(|(n, x)| {
                    assert!(!x.contains("cim16") && !x.contains("entsoe.eu"), "{n}");
                    (n, CimDataset::decode_str(&x).unwrap())
                })
                .collect(),
            notes: c.notes,
        }
    }

    fn whole() -> Self {
        Self::of(&[
            ("in/G_EQ_1.xml", eq()),
            ("in/G_SSH_1.xml", ssh()),
            ("in/G_TP_1.xml", tp()),
            ("in/G_SV_1.xml", sv()),
            ("in/EQ_BD.xml", eqbd()),
            ("in/TP_BD.xml", tpbd()),
        ])
    }

    fn file(&self, name: &str) -> &CimDataset {
        &self.files.iter().find(|(n, _)| n == name).unwrap().1
    }

    fn get(&self, file: &str, id: &str) -> &Element {
        &self.file(file).entries[id]
    }

    fn noted(&self, what: &str) -> bool {
        self.notes.iter().any(|n| n.contains(what))
    }
}

#[test]
fn each_file_becomes_its_3_0_profiles() {
    let set = Set::whole();
    let names: Vec<&str> = set.files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "G_EQ_1.xml",
            "G_SC_1.xml",
            "G_SSH_1.xml",
            "G_TP_1.xml",
            "G_SV_1.xml",
            "EQ_BD.xml"
        ]
    );
    let header = set.get("G_EQ_1.xml", "urn:uuid:eq");
    assert_eq!(
        header.get_str("Model.profile"),
        Some("http://iec.ch/TC57/ns/CIM/CoreEquipment-EU/3.0")
    );
    assert_eq!(header.get_str("Model.version"), Some("7"));
    // TP depends on SSH in 3.0, and no longer on a boundary topology.
    assert_eq!(
        set.get("G_TP_1.xml", "urn:uuid:tp")
            .get_refs("Model.DependentOn"),
        ["urn:uuid:ssh"]
    );
}

#[test]
fn limits_are_split_and_their_types_renamed() {
    let set = Set::whole();
    let limit = set.get("G_EQ_1.xml", "_l");
    assert_eq!(limit.get_f64("CurrentLimit.normalValue"), Some(1200.0));
    assert!(limit.get("CurrentLimit.value").is_none());
    assert_eq!(
        set.get("G_SSH_1.xml", "_l").get_f64("CurrentLimit.value"),
        Some(1200.0)
    );
    let kind = |id| {
        let t = set.get("G_EQ_1.xml", id);
        (
            t.get_ref("OperationalLimitType.kind").unwrap(),
            t.get_bool("OperationalLimitType.isInfiniteDuration")
                .unwrap(),
            t.get_f64("OperationalLimitType.acceptableDuration"),
        )
    };
    assert_eq!(kind("_patl"), ("LimitKind.patl", true, None));
    assert_eq!(kind("_tatl"), ("LimitKind.tatl", false, Some(900.0)));
    // The set hangs at the terminal, its equipment having only one.
    assert_eq!(
        set.get("G_EQ_1.xml", "_set")
            .get_ref("OperationalLimitSet.Terminal"),
        Some("_g_t")
    );
}

#[test]
fn impedances_change_unit_and_end() {
    let set = Set::whole();
    // 0.2 pu on 10 kV and 50 MVA.
    let x2 = set
        .get("G_SC_1.xml", "_g")
        .get_f64("SynchronousMachine.x2")
        .unwrap();
    assert!((x2 - 0.4).abs() < 1e-12, "{x2}");
    let end = |id, key| set.get("G_EQ_1.xml", id).get_f64(key).unwrap();
    assert!((end("_t1", "PowerTransformerEnd.x") - 50.0).abs() < 1e-9);
    assert!((end("_t1", "PowerTransformerEnd.b") - 1e-4).abs() < 1e-15);
    assert_eq!(end("_t2", "PowerTransformerEnd.x"), 0.0);
}

#[test]
fn what_3_0_requires_is_filled_in() {
    let set = Set::whole();
    let ssh = |id: &str| set.get("G_SSH_1.xml", id);
    assert_eq!(ssh("_t").get_bool("Equipment.inService"), Some(true));
    assert_eq!(ssh("_b").get_bool("Switch.locked"), Some(false));
    assert_eq!(ssh("_b").get_bool("Switch.open"), Some(true));
    assert_eq!(
        ssh("_s").get_f64("EnergySource.voltageMagnitude"),
        Some(10.5)
    );
    let eq = |id: &str| set.get("G_EQ_1.xml", id);
    assert_eq!(eq("_g").get_str("IdentifiedObject.mRID"), Some("g"));
    assert_eq!(eq("_g_t").get_str("ACDCTerminal.sequenceNumber"), Some("1"));
    let sv = set.file("G_SV_1.xml");
    let switch = &sv.entries[&sv.by_type["SvSwitch"][0]];
    assert_eq!(switch.get_ref("SvSwitch.Switch"), Some("_b"));
    assert_eq!(switch.get_bool("SvSwitch.open"), Some(true));
}

#[test]
fn a_boundary_node_becomes_a_boundary_point() {
    let set = Set::whole();
    let bd = set.file("EQ_BD.xml");
    let point = &bd.entries[&bd.by_type["BoundaryPoint"][0]];
    assert_eq!(point.get_ref("BoundaryPoint.ConnectivityNode"), Some("_x"));
    assert_eq!(point.get_str("BoundaryPoint.fromEndIsoCode"), Some("BE"));
    // Only the topological node says this one.
    assert_eq!(point.get_str("BoundaryPoint.toEndIsoCode"), Some("NL"));
    assert_eq!(point.get_str("IdentifiedObject.name"), Some("X"));

    let tp = set.file("G_TP_1.xml");
    assert!(tp.entries.contains_key("_x_tn"));
    assert_eq!(
        tp.entries["_x"].get_ref("ConnectivityNode.TopologicalNode"),
        Some("_x_tn")
    );
    assert!(!tp.entries.contains_key("_y_tn"));
    assert!(set.noted("Boundary topological nodes left out"));
}

#[test]
fn what_is_dropped_is_noted() {
    let set = Set::whole();
    assert!(set.noted("GeneratingUnit.initialP left out"));
    assert!(set.noted("Base voltages of equipment left out"));
    assert!(set.noted("Durations of permanent limit types left out"));
}

#[test]
fn an_equipment_file_alone_keeps_its_limits() {
    let set = Set::of(&[("G_EQ.xml", eq())]);
    assert_eq!(set.files.len(), 2);
    assert_eq!(
        set.get("G_EQ.xml", "_l")
            .get_f64("CurrentLimit.normalValue"),
        Some(1200.0)
    );
    assert!(set.noted("no SSH file"));
    assert!(set.noted("Voltages of energy sources left out"));
}

#[test]
fn what_is_no_2_4_model_is_refused() {
    let refused = |text: &str, why: &str| {
        let e = cimimport::cgmes24(&[("a.xml", text)]).unwrap_err();
        assert!(e.to_string().contains(why), "{e}");
    };
    refused(
        &eq().replace(
            "http://entsoe.eu/CIM/EquipmentCore/3/1",
            "http://iec.ch/TC57/ns/CIM/CoreEquipment-EU/3.0",
        ),
        "no CGMES 2.4.15 profile",
    );
    refused(
        &doc("d", &["Dynamics/3/1"], &[], ""),
        "no CGMES 2.4.15 file",
    );
    refused(
        &eq().replace("md:Model.profile", "md:Model.other"),
        "no header",
    );
}

#[test]
fn converting_twice_gives_the_same() {
    let files = [("e.xml", eq()), ("s.xml", ssh()), ("b.xml", eqbd())];
    let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let a = cimimport::cgmes24(&files).unwrap();
    let b = cimimport::cgmes24(&files).unwrap();
    assert_eq!(a.files, b.files);
    assert_eq!(a.notes, b.notes);
}
