//! PowSyBl networks (IIDM) converted to CGMES: a small one whose values are
//! checked, and those of benchmark-grids (OpenRAO's and what PowSyBl reads from
//! PSS/E files), which must convert, validate and read the same as objects.

mod objects;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cimimport::Options;
use cimmodel::{CimDataset, Element};

/// Two substations with a line and a transformer whose steps are a table, in a
/// file of version 1.12. One id is a UUID.
const SMALL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<iidm:network xmlns:iidm="http://www.powsybl.org/schema/iidm/1_12" id="small" caseDate="2026-01-02T03:04:05.000+01:00" forecastDistance="0" sourceFormat="test" minimumValidationLevel="STEADY_STATE_HYPOTHESIS">
  <iidm:substation id="S1" country="BE">
    <iidm:voltageLevel id="VH" nominalV="380.0" lowVoltageLimit="360.0" highVoltageLimit="420.0" topologyKind="BUS_BREAKER">
      <iidm:busBreakerTopology>
        <iidm:bus id="BH" v="384.0" angle="0.0"/>
        <iidm:bus id="BH2" v="384.0" angle="0.0"/>
        <iidm:switch id="COUPLER" kind="BREAKER" retained="true" open="false" bus1="BH" bus2="BH2"/>
      </iidm:busBreakerTopology>
      <iidm:generator id="6d2f7e0a-11c4-4b0e-9a55-0d5a3c7b1e01" name="G1" energySource="HYDRO" minP="-50.0" maxP="200.0" ratedS="250.0" voltageRegulatorOn="true" targetP="120.0" targetV="384.0" targetQ="0.0" bus="BH" connectableBus="BH" p="-120.0" q="-30.0">
        <iidm:minMaxReactiveLimits minQ="-100.0" maxQ="1.7976931348623157E308"/>
      </iidm:generator>
    </iidm:voltageLevel>
    <iidm:voltageLevel id="VL" nominalV="110.0" topologyKind="NODE_BREAKER">
      <iidm:nodeBreakerTopology>
        <iidm:busbarSection id="BBS" node="0"/>
        <iidm:switch id="D1" kind="DISCONNECTOR" retained="false" open="false" node1="0" node2="1"/>
        <iidm:switch id="D2" kind="DISCONNECTOR" retained="false" open="true" node1="0" node2="2"/>
        <iidm:internalConnection node1="1" node2="3"/>
        <iidm:bus v="112.0" angle="-3.5" nodes="0,1,3"/>
      </iidm:nodeBreakerTopology>
      <iidm:shunt id="SH" sectionCount="2" voltageRegulatorOn="false" node="3">
        <iidm:shuntNonLinearModel>
          <iidm:section b="0.001" g="0.0"/>
          <iidm:section b="0.003" g="0.0"/>
        </iidm:shuntNonLinearModel>
      </iidm:shunt>
      <iidm:load id="OFF" loadType="UNDEFINED" p0="5.0" q0="1.0" node="2"/>
    </iidm:voltageLevel>
    <iidm:twoWindingsTransformer id="T" r="0.5" x="10.0" g="0.0" b="0.0" ratedU1="380.0" ratedU2="115.0" bus1="BH" connectableBus1="BH" voltageLevelId1="VH" node2="1" voltageLevelId2="VL">
      <iidm:phaseTapChanger regulating="false" lowTapPosition="-1" tapPosition="1" regulationMode="FIXED_TAP">
        <iidm:step r="0.0" x="0.0" g="0.0" b="0.0" rho="1.0" alpha="-5.0"/>
        <iidm:step r="0.0" x="0.0" g="0.0" b="0.0" rho="1.0" alpha="0.0"/>
        <iidm:step r="0.0" x="0.0" g="0.0" b="0.0" rho="1.0" alpha="6.0"/>
      </iidm:phaseTapChanger>
    </iidm:twoWindingsTransformer>
  </iidm:substation>
  <iidm:substation id="S2" country="FR">
    <iidm:voltageLevel id="VF" nominalV="380.0" topologyKind="BUS_BREAKER">
      <iidm:busBreakerTopology><iidm:bus id="BF" v="380.0" angle="-1.0"/></iidm:busBreakerTopology>
      <iidm:load id="L" loadType="UNDEFINED" p0="100.0" q0="20.0" bus="BF" connectableBus="BF"/>
    </iidm:voltageLevel>
  </iidm:substation>
  <iidm:line id="LINE" r="1.0" x="20.0" g1="0.0" b1="0.0001" g2="0.0" b2="0.0001" bus1="BH2" connectableBus1="BH2" voltageLevelId1="VH" bus2="BF" connectableBus2="BF" voltageLevelId2="VF" selectedOperationalLimitsGroupId1="A">
    <iidm:operationalLimitsGroup1 id="A">
      <iidm:activePowerLimits permanentLimit="900.0"/>
      <iidm:currentLimits permanentLimit="1000.0">
        <iidm:temporaryLimit name="20'" acceptableDuration="1200" value="1200.0"/>
        <iidm:temporaryLimit name="0'" acceptableDuration="0"/>
      </iidm:currentLimits>
    </iidm:operationalLimitsGroup1>
  </iidm:line>
</iidm:network>
"#;

fn convert(name: &str, bytes: &[u8]) -> (cimimport::Converted, Vec<CimDataset>, CimDataset) {
    let model =
        cimimport::iidm(name, bytes, &Options::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let files: Vec<_> = (model.files.iter())
        .map(|(n, xml)| CimDataset::decode_str(xml).unwrap_or_else(|e| panic!("{n}: {e}")))
        .collect();
    let mut merged = CimDataset::new();
    files.iter().for_each(|f| merged.merge(f.clone()));
    (model, files, merged)
}

fn of_type<'a>(ds: &'a CimDataset, class: &str) -> Vec<&'a Element> {
    let all = ds.entries.values();
    all.filter(|e| e.type_name() == class).collect()
}

fn named<'a>(ds: &'a CimDataset, class: &str, name: &str) -> &'a Element {
    (of_type(ds, class).into_iter())
        .find(|e| e.get_str("IdentifiedObject.name") == Some(name))
        .unwrap_or_else(|| panic!("no {class} {name}"))
}

fn num(e: &Element, attr: &str) -> f64 {
    let text = e.get_str(attr).unwrap_or_else(|| panic!("no {attr}"));
    text.parse().unwrap()
}

fn violations(files: Vec<CimDataset>) -> BTreeMap<String, String> {
    let cfg = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
    (cimvalidation::validate_files(files, &cfg).into_iter())
        .filter(|v| v.severity.ends_with("Violation"))
        .map(|v| {
            (
                v.rule_id,
                format!("{} {}: {}", v.class, v.object_id, v.message),
            )
        })
        .collect()
}

#[test]
fn a_small_network_has_its_values() {
    let (model, files, ds) = convert("small.xiidm", SMALL.as_bytes());

    // An id that is a UUID is the mRID; the name is the file's.
    let machine = named(&ds, "SynchronousMachine", "G1");
    assert_eq!(machine.mrid(), "_6d2f7e0a-11c4-4b0e-9a55-0d5a3c7b1e01");
    assert_eq!(num(machine, "RotatingMachine.p"), -120.0);
    assert_eq!(num(machine, "SynchronousMachine.minQ"), -100.0);
    assert_eq!(num(machine, "SynchronousMachine.maxQ"), 9999.0);
    assert_eq!(of_type(&ds, "HydroGeneratingUnit").len(), 1);

    let line = named(&ds, "ACLineSegment", "LINE");
    assert_eq!(num(line, "ACLineSegment.x"), 20.0);
    assert_eq!(num(line, "ACLineSegment.bch"), 0.0002);

    // Impedances are at side 2 in IIDM and at end 1, the higher voltage, here.
    let ends = of_type(&ds, "PowerTransformerEnd");
    let end = |n: &str| {
        let is = |e: &&&Element| e.get_str("TransformerEnd.endNumber") == Some(n);
        *ends.iter().find(is).unwrap()
    };
    let ratio = (380.0_f64 / 115.0).powi(2);
    assert!((num(end("1"), "PowerTransformerEnd.x") - 10.0 * ratio).abs() < 1e-6);
    assert_eq!(num(end("2"), "PowerTransformerEnd.x"), 0.0);

    // The angle of a step has the other sign.
    let points = of_type(&ds, "PhaseTapChangerTablePoint");
    let at = |step: &str| {
        let is = |p: &&&Element| p.get_str("TapChangerTablePoint.step") == Some(step);
        num(
            points.iter().find(is).unwrap(),
            "PhaseTapChangerTablePoint.angle",
        )
    };
    assert_eq!([at("-1"), at("0"), at("1")], [5.0, 0.0, -6.0]);

    // IIDM's sections are sums, CGMES's points what each section adds.
    let mut b: Vec<f64> = (of_type(&ds, "NonlinearShuntCompensatorPoint").iter())
        .map(|p| num(p, "NonlinearShuntCompensatorPoint.b"))
        .collect();
    b.sort_by(f64::total_cmp);
    assert_eq!(b, [0.001, 0.002]);
    // Its flow follows from the voltage: 0.003 S at 112 kV.
    let shunt = named(&ds, "NonlinearShuntCompensator", "SH").mrid();
    let terminal = (of_type(&ds, "Terminal").into_iter())
        .find(|t| t.get_ref("Terminal.ConductingEquipment") == Some(shunt))
        .unwrap();
    let flow = (of_type(&ds, "SvPowerFlow").into_iter())
        .find(|f| f.get_ref("SvPowerFlow.Terminal") == Some(terminal.mrid()))
        .unwrap();
    assert!((num(flow, "SvPowerFlow.q") + 0.003 * 112.0 * 112.0).abs() < 1e-9);

    // Each kind of limit in a set of its own; the one without a value is left out.
    assert_eq!(of_type(&ds, "OperationalLimitSet").len(), 2);
    assert_eq!(of_type(&ds, "CurrentLimit").len(), 2);
    assert_eq!(of_type(&ds, "ActivePowerLimit").len(), 1);

    // The open disconnector leaves the node of the load OFF alone, without a voltage.
    assert_eq!(of_type(&ds, "TopologicalNode").len(), 5);
    assert_eq!(of_type(&ds, "SvVoltage").len(), 4);
    let says = |what: &str| model.notes.iter().any(|n| n.contains(what));
    assert!(says("1 temporary limit(s) without a value"));
    assert!(says("1 node(s) without a voltage"), "{:?}", model.notes);

    // One region for each country, as in a model merged of two.
    let found = violations(files);
    let rules: Vec<&str> = found.keys().map(String::as_str).collect();
    assert_eq!(rules, ["eq600:GeographicalRegion-EQ__4"], "{found:#?}");
    objects::same("small.xiidm", SMALL.as_bytes());
}

/// Two substations, each with a bus of 380 kV and what `at` says is at it, and
/// `rest` beside them.
fn direct_current(at: [&str; 2], before: &str, rest: &str) -> String {
    let [a, b] = [("A", at[0]), ("B", at[1])].map(|(s, at)| {
        format!(
            r#"<iidm:substation id="S{s}" country="BE">
    <iidm:voltageLevel id="V{s}" nominalV="380.0" topologyKind="BUS_BREAKER">
      <iidm:busBreakerTopology><iidm:bus id="B{s}" v="380.0" angle="0.0"/></iidm:busBreakerTopology>
      {at}
    </iidm:voltageLevel>
  </iidm:substation>"#
        )
    });
    format!(
        r#"<iidm:network xmlns:iidm="http://www.powsybl.org/schema/iidm/1_15" id="dc" caseDate="2026-01-02T03:04:05.000+01:00" forecastDistance="0" sourceFormat="test">
  {before}{a}{b}{rest}
</iidm:network>"#
    )
}

fn near(e: &Element, attr: &str, value: f64) {
    let v = num(e, attr);
    assert!(
        (v - value).abs() < 1e-9 * value.abs().max(1.0),
        "{attr} {v} for {value}"
    );
}

/// The rules broken by `files`, without those that hold for any small file.
fn broken(files: Vec<CimDataset>) -> Vec<String> {
    let known = ["AngleRefTopologicalNode-cardinality", "cscPowerTransformer"];
    let kept = |rule: &String| !known.iter().any(|k| rule.ends_with(k));
    violations(files).into_keys().filter(kept).collect()
}

#[test]
fn a_dc_link_has_a_converter_at_each_end() {
    let station = |kind: &str, id: &str, bus: &str, rest: &str| {
        format!(
            r#"<iidm:{kind}ConverterStation id="{id}" bus="{bus}" connectableBus="{bus}" {rest}/>"#
        )
    };
    let source = |id, bus, loss, q| {
        let rest = format!(
            r#"voltageRegulatorOn="false" lossFactor="{loss}" voltageSetpoint="380.0" reactivePowerSetpoint="{q}""#
        );
        station("vsc", id, bus, &rest)
    };
    let commutated = |id, bus| station("lcc", id, bus, r#"lossFactor="0.0" powerFactor="0.8""#);
    let text = direct_current(
        [
            &(source("V1", "BA", "1.0", "20.0") + &commutated("L1", "BA")),
            &(source("V2", "BB", "2.0", "-10.0") + &commutated("L2", "BB")),
        ],
        "",
        r#"<iidm:hvdcLine id="VSC" r="1.0" nominalV="100.0" convertersMode="SIDE_1_RECTIFIER_SIDE_2_INVERTER" activePowerSetpoint="100.0" maxP="200.0" converterStation1="V1" converterStation2="V2"/>
  <iidm:hvdcLine id="LCC" r="0.5" nominalV="200.0" convertersMode="SIDE_1_INVERTER_SIDE_2_RECTIFIER" activePowerSetpoint="60.0" maxP="200.0" converterStation1="L1" converterStation2="L2"/>"#,
    );
    let (_, files, ds) = convert("link.xiidm", text.as_bytes());

    // 99 MW after the losses of the rectifier, so 990 A, 0.9801 MW in the line,
    // and 2 % of the rest in the inverter.
    let [v1, v2] = ["V1", "V2"].map(|n| named(&ds, "VsConverter", n));
    near(v1, "ACDCConverter.targetPpcc", 100.0);
    near(v1, "ACDCConverter.poleLossP", 1.0);
    near(v1, "ACDCConverter.idc", 990.0);
    near(v2, "ACDCConverter.p", -98.0199 * 0.98);
    near(v2, "ACDCConverter.targetUdc", 99.01);
    // A station gives reactive power, a converter takes it.
    near(v1, "VsConverter.targetQpcc", -20.0);
    near(v2, "VsConverter.targetQpcc", 10.0);
    let control = |e: &Element, attr: &str| {
        let value = e.get_ref(attr).unwrap();
        value.rsplit('.').next().unwrap().to_string()
    };
    assert_eq!(control(v1, "VsConverter.pPccControl"), "pPcc");
    assert_eq!(control(v2, "VsConverter.pPccControl"), "udc");

    // The rectifier is at side 2, and both take reactive power.
    let [l1, l2] = ["L1", "L2"].map(|n| named(&ds, "CsConverter", n));
    assert_eq!(control(l1, "CsConverter.operatingMode"), "inverter");
    assert_eq!(control(l2, "CsConverter.operatingMode"), "rectifier");
    near(l2, "ACDCConverter.p", 60.0);
    near(l2, "ACDCConverter.q", 45.0);
    near(l1, "ACDCConverter.p", -59.955);
    near(l1, "ACDCConverter.q", 59.955 * 0.75);

    near(
        named(&ds, "DCLineSegment", "VSC"),
        "DCLineSegment.resistance",
        1.0,
    );
    assert_eq!(of_type(&ds, "DCConverterUnit").len(), 4);
    assert_eq!(broken(files), Vec::<String>::new());
    objects::same("link.xiidm", text.as_bytes());
}

#[test]
fn a_dc_grid_keeps_its_nodes_and_controls() {
    let converter = |id: &str, bus: &str, node: &str, control: &str, droop: &str| {
        format!(
            r#"<iidm:voltageSourceConverter id="{id}" dcNode1="{node}" dcConnected1="true" dcNode2="N" dcConnected2="true" idleLoss="1.0" switchingLoss="0.001" resistiveLoss="2.0" {control} voltageRegulatorOn="false" reactivePowerSetpoint="5.0" bus1="{bus}" connectableBus1="{bus}">
        <iidm:property name="CGMES.baseS" value="250.0"/>
        <iidm:droopCurve>{droop}</iidm:droopCurve>
      </iidm:voltageSourceConverter>"#
        )
    };
    let one = r#"<iidm:segment minV="-200.0" maxV="200.0" k="0.4"/>"#;
    let text = direct_current(
        [
            &converter(
                "C1",
                "BA",
                "P1",
                r#"controlMode="P_PCC_DROOP" targetP="101.0" targetVdc="200.0""#,
                one,
            ),
            &converter(
                "C2",
                "BB",
                "P3",
                r#"controlMode="V_DC" targetVdc="200.0""#,
                "",
            ),
        ],
        r#"<iidm:dcNode id="P1" nominalV="200.0"/><iidm:dcNode id="P2" nominalV="200.0"/>
  <iidm:dcNode id="P3" nominalV="200.0"/><iidm:dcNode id="N" nominalV="200.0"/>
  <iidm:dcSwitch id="SW" dcNode1="P1" dcNode2="P2" kind="BREAKER" open="false"/>
  <iidm:dcGround id="GND" dcNode="N" r="0.1" connected="true"/>
  <iidm:dcLine id="LINE" dcNode1="P2" dcNode2="P3" r="2.0" connected1="true" connected2="true"/>"#,
        "",
    );
    let (model, files, ds) = convert("grid.xiidm", text.as_bytes());

    // 100 MW beyond the idle loss at 200 kV: 500 A, with 0.5 MW for each of
    // the losses that grow with it.
    let c1 = named(&ds, "VsConverter", "C1");
    near(c1, "ACDCConverter.idc", 500.0);
    near(c1, "ACDCConverter.poleLossP", 2.0);
    near(c1, "VsConverter.targetQpcc", 5.0);
    // 0.4 kV/MW, of 200 kV and 250 MVA.
    near(c1, "VsConverter.droop", 0.5);
    let control = c1.get_ref("VsConverter.pPccControl").unwrap();
    assert!(control.ends_with("pPccAndUdcDroop"), "{control}");
    // The other takes what it leaves.
    let c2 = named(&ds, "VsConverter", "C2");
    near(c2, "ACDCConverter.p", -98.0);
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.contains("balance their DC grid"))
    );

    assert_eq!(of_type(&ds, "DCNode").len(), 4);
    assert_eq!(of_type(&ds, "DCBreaker").len(), 1);
    near(named(&ds, "DCGround", "GND"), "DCGround.r", 0.1);
    // The closed breaker makes one node of two.
    assert_eq!(of_type(&ds, "DCTopologicalNode").len(), 3);
    assert_eq!(broken(files), Vec::<String>::new());
    objects::same("grid.xiidm", text.as_bytes());
}

/// The small network with extensions that CGMES has a place for.
fn extended() -> String {
    let ours = [
        (
            "VH",
            r#"<x:slackTerminal id="6d2f7e0a-11c4-4b0e-9a55-0d5a3c7b1e01"/>"#,
        ),
        (
            "6d2f7e0a-11c4-4b0e-9a55-0d5a3c7b1e01",
            r#"<x:activePowerControl participate="true" droop="4.0" participationFactor="1.5"/>
    <x:generatorShortCircuit directTransX="115.52" directSubtransX="86.64" stepUpTransformerX="28.88"/>
    <x:generatorFortescue rz="5.776" xz="57.76" rn="11.552" xn="115.52" grounded="true" groundingR="1.0" groundingX="2.0"/>
    <x:coordinatedReactiveControl qPercent="60.0"/>"#,
        ),
        (
            "LINE",
            r#"<x:lineFortescue rz="6.0" xz="60.0" g1z="0.0" g2z="0.0" b1z="0.00003" b2z="0.00003"/>
    <x:linePosition><x:coordinate longitude="4.5" latitude="50.5"/><x:coordinate longitude="4.6" latitude="50.6"/></x:linePosition>"#,
        ),
        (
            "S1",
            r#"<x:substationPosition><x:coordinate longitude="4.5" latitude="50.5"/></x:substationPosition><x:unknown a="1"/>"#,
        ),
    ];
    let ours = ours.map(|(id, x)| format!(r#"<iidm:extension id="{id}">{x}</iidm:extension>"#));
    let end = "</iidm:network>";
    let first = r#"<iidm:network xmlns:iidm="#;
    SMALL
        .replace(first, r#"<iidm:network xmlns:x="u" xmlns:iidm="#)
        .replace(end, &format!("{}{end}", ours.join("\n  ")))
}

#[test]
fn extensions_with_a_place_in_cgmes_are_read() {
    let text = extended();
    let (model, _, ds) = convert("small.xiidm", text.as_bytes());

    let machine = named(&ds, "SynchronousMachine", "G1");
    let unit = named(&ds, "HydroGeneratingUnit", "G1");
    assert_eq!(num(machine, "SynchronousMachine.referencePriority"), 1.0);
    assert_eq!(num(machine, "SynchronousMachine.qPercent"), 60.0);
    assert_eq!(num(unit, "GeneratingUnit.normalPF"), 1.5);
    assert_eq!(num(unit, "GeneratingUnit.governorSCD"), 4.0);
    // 380 kV and 250 MVA are 577.6 ohms. The step-up transformer is before the
    // machine, in the positive sequence.
    near(machine, "SynchronousMachine.satDirectSubtransX", 0.2);
    near(machine, "SynchronousMachine.satDirectTransX", 0.25);
    near(machine, "SynchronousMachine.r2", 0.02);
    near(machine, "SynchronousMachine.x2", 0.2);
    near(machine, "SynchronousMachine.r0", 0.01);
    near(machine, "SynchronousMachine.x0", 0.1);
    assert_eq!(machine.get_str("SynchronousMachine.earthing"), Some("true"));
    near(machine, "SynchronousMachine.earthingStarPointX", 2.0);

    let line = named(&ds, "ACLineSegment", "LINE");
    near(line, "ACLineSegment.x0", 60.0);
    near(line, "ACLineSegment.b0ch", 0.00006);
    assert_eq!(of_type(&ds, "Location").len(), 2);
    assert_eq!(of_type(&ds, "PositionPoint").len(), 3);

    for code in ["SC", "GL"] {
        let file = format!("small_{code}.xml");
        assert!(model.files.iter().any(|(name, _)| *name == file), "{file}");
    }
    let left: Vec<&String> = (model.notes.iter())
        .filter(|n| n.contains("extension(s) not converted"))
        .collect();
    assert_eq!(left, ["1 extension(s) not converted: 1 unknown"]);
    objects::same("small.xiidm", text.as_bytes());
}

#[test]
fn a_load_is_fixed_or_varies_with_its_group() {
    let load = |id: &str| {
        format!(
            r#"<iidm:load id="{id}" loadType="UNDEFINED" p0="100.0" q0="50.0" bus="BA" connectableBus="BA"/>"#
        )
    };
    let detail = |id: &str, [p, q]: [f64; 2]| {
        let [vp, vq] = [100.0 - p, 50.0 - q];
        format!(
            r#"<iidm:extension id="{id}"><x:detail xmlns:x="u" fixedActivePower="{p}" fixedReactivePower="{q}" variableActivePower="{vp}" variableReactivePower="{vq}"/></iidm:extension>"#
        )
    };
    let loads = ["FIXED", "BOTH", "PLAIN"].map(load).concat();
    let rest = detail("FIXED", [100.0, 50.0]) + &detail("BOTH", [40.0, 20.0]);
    let text = direct_current([&loads, ""], "", &rest);
    let (_, files, ds) = convert("loads.xiidm", text.as_bytes());
    near(
        named(&ds, "NonConformLoad", "FIXED"),
        "EnergyConsumer.pfixed",
        100.0,
    );
    let both = named(&ds, "ConformLoad", "BOTH");
    near(both, "EnergyConsumer.p", 100.0);
    near(both, "EnergyConsumer.pfixed", 40.0);
    near(both, "EnergyConsumer.qfixed", 20.0);
    named(&ds, "EnergyConsumer", "PLAIN");
    assert_eq!(broken(files), Vec::<String>::new());
}

#[test]
fn a_transformers_windings_have_their_connection() {
    // Side 1 has the lower voltage, so it is end 2.
    let text = r#"<iidm:network xmlns:iidm="http://www.powsybl.org/schema/iidm/1_12" xmlns:x="u" id="t" caseDate="2026-01-02T03:04:05.000+01:00" forecastDistance="0" sourceFormat="test">
  <iidm:substation id="S">
    <iidm:voltageLevel id="VL" nominalV="100.0" topologyKind="BUS_BREAKER"><iidm:busBreakerTopology><iidm:bus id="BL"/></iidm:busBreakerTopology></iidm:voltageLevel>
    <iidm:voltageLevel id="VH" nominalV="400.0" topologyKind="BUS_BREAKER"><iidm:busBreakerTopology><iidm:bus id="BH"/></iidm:busBreakerTopology></iidm:voltageLevel>
    <iidm:twoWindingsTransformer id="T" r="1.0" x="40.0" g="0.0" b="0.0" ratedU1="100.0" ratedU2="400.0" bus1="BL" connectableBus1="BL" voltageLevelId1="VL" bus2="BH" connectableBus2="BH" voltageLevelId2="VH"/>
  </iidm:substation>
  <iidm:extension id="T">
    <x:twoWindingsTransformerFortescue rz="2.0" xz="32.0" freeFluxes="true" connectionType1="DELTA" connectionType2="Y_GROUNDED" groundingR1="0.0" groundingX1="0.0" groundingR2="0.5" groundingX2="3.0"/>
    <x:twoWindingsTransformerPhaseAngleClock phaseAngleClock="1"/>
  </iidm:extension>
</iidm:network>"#;
    let (_, _, ds) = convert("t.xiidm", text.as_bytes());
    let ends = of_type(&ds, "PowerTransformerEnd");
    let end = |n: &str| {
        let is = |e: &&&Element| e.get_str("TransformerEnd.endNumber") == Some(n);
        *ends.iter().find(is).unwrap()
    };
    let [high, low] = [end("1"), end("2")];
    let kind = |e: &Element| {
        let of = e.get_ref("PowerTransformerEnd.connectionKind").unwrap();
        of.rsplit('.').next().unwrap().to_string()
    };
    assert_eq!([kind(high), kind(low)], ["Yn", "D"]);
    // The file has the impedances at side 2.
    near(high, "PowerTransformerEnd.x", 40.0);
    near(high, "PowerTransformerEnd.x0", 32.0);
    near(low, "PowerTransformerEnd.x0", 0.0);
    near(high, "TransformerEnd.xground", 3.0);
    near(high, "PowerTransformerEnd.phaseAngleClock", 0.0);
    near(low, "PowerTransformerEnd.phaseAngleClock", 11.0);
}

#[test]
fn json_gives_the_same_as_xml() {
    let xml = r#"<iidm:network xmlns:iidm="http://www.powsybl.org/schema/iidm/1_15" xmlns:x="u" id="n" caseDate="2026-01-02T03:04:05.000+01:00" forecastDistance="0" sourceFormat="test">
  <iidm:substation id="S" country="BE">
    <iidm:voltageLevel id="V" nominalV="110.0" topologyKind="NODE_BREAKER">
      <iidm:nodeBreakerTopology>
        <iidm:busbarSection id="BAR" node="0"/>
        <iidm:switch id="SW" kind="BREAKER" retained="true" open="false" node1="0" node2="1"/>
        <iidm:bus v="112.0" angle="0.0" nodes="0,1"/>
        <iidm:inj node="0" fictitiousP0="1.5"/>
      </iidm:nodeBreakerTopology>
      <iidm:battery id="B" targetP="5.0" targetQ="1.0" minP="-10.0" maxP="10.0" node="0"/>
      <iidm:load id="L" loadType="UNDEFINED" p0="10.0" q0="2.0" node="1">
        <iidm:alias type="other">C&amp;D</iidm:alias>
        <iidm:property name="k" value="v"/>
      </iidm:load>
    </iidm:voltageLevel>
  </iidm:substation>
  <iidm:extension id="L"><x:detail fixedActivePower="4.0" fixedReactivePower="1.0" variableActivePower="6.0" variableReactivePower="1.0"/></iidm:extension>
</iidm:network>"#;
    let json = r#"{
  "version": "1.15", "extensionVersions": [{"extensionName": "detail", "version": "1.0"}],
  "id": "n", "caseDate": "2026-01-02T03:04:05.000+01:00", "forecastDistance": 0, "sourceFormat": "test",
  "substations": [{"id": "S", "country": "BE", "voltageLevels": [{
    "id": "V", "nominalV": 110.0, "topologyKind": "NODE_BREAKER",
    "nodeBreakerTopology": {
      "busbarSections": [{"id": "BAR", "node": 0}],
      "switches": [{"id": "SW", "kind": "BREAKER", "retained": true, "open": false, "node1": 0, "node2": 1}],
      "buses": [{"v": 112.0, "angle": 0.0, "nodes": [0, 1]}],
      "fictitiousInjections": [{"node": 0, "fictitiousP0": 1.5}]
    },
    "batteries": [{"id": "B", "targetP": 5.0, "targetQ": 1.0, "minP": -10.0, "maxP": 10.0, "node": 0}],
    "loads": [{"id": "L", "loadType": "UNDEFINED", "p0": 10.0, "q0": 2.0, "node": 1,
      "aliases": [{"type": "other", "content": "C&D"}], "properties": [{"name": "k", "value": "v"}]}]
  }]}],
  "extensions": [{"id": "L", "detail": {"fixedActivePower": 4.0, "fixedReactivePower": 1.0, "variableActivePower": 6.0, "variableReactivePower": 1.0}}]
}"#;
    let (from_xml, _, ds) = convert("n.xiidm", xml.as_bytes());
    let (from_json, _, _) = convert("n.jiidm", json.as_bytes());
    near(named(&ds, "ConformLoad", "L"), "EnergyConsumer.pfixed", 4.0);
    assert_eq!(of_type(&ds, "BatteryUnit").len(), 1);
    assert_eq!(from_json.files, from_xml.files);
    assert_eq!(from_json.notes, from_xml.notes);
    assert_eq!(from_json.source.to_json("n"), from_xml.source.to_json("n"));
    objects::same("n.jiidm", json.as_bytes());
}

#[test]
fn a_file_without_a_grid_is_refused() {
    let none = r#"<iidm:network xmlns:iidm="http://www.powsybl.org/schema/iidm/1_12" id="n"/>"#;
    let refused = |text: &str| {
        let r = cimimport::iidm("n.xiidm", text.as_bytes(), &Options::default());
        r.unwrap_err().to_string()
    };
    assert!(refused(none).contains("no voltage level"));
    assert!(!refused("<network/>").is_empty());
}

/// What the rules reject in what the files give, or lack.
const KEPT: &[&str] = &[
    // A region for each country, as a model merged of theirs has them.
    "GeographicalRegion-EQ__4",
    // Which machine is the slack, and a machine's flow, only some files say.
    "GeneratingUnit-singleActivePowerSlack",
    "TopologicalIsland.AngleRefTopologicalNode-cardinality",
    "SvPowerFlow-instance",
    // What is beyond a boundary the files do not name.
    "BoundaryPoint.toEndIsoCode-cardinality",
    "BoundaryPoint.toEndNameTso-cardinality",
    // Values as the files have them.
    "ACLineSegment-BaseVoltageDiff",
    "CurveData-equationY1",
    "CurveData-equationY2",
    "PowerTransformerEnd.b-valueRange",
    "PowerTransformerEnd.r-valueRange",
    "RotatingMachine.p-limits",
    "TapChanger.highStep-valueRangePair",
    // Steps that change the impedance change that of their own end.
    "PowerTransformerEnd.x-value",
];

/// Every IIDM file of benchmark-grids, sorted.
fn files() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/benchmark-grids");
    let mut found = Vec::new();
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            match p.extension().and_then(|e| e.to_str()) {
                _ if p.is_dir() => dirs.push(p),
                Some("xiidm" | "iidm") => found.push(p),
                _ => {}
            }
        }
    }
    found.sort();
    found
}

#[test]
fn every_file_converts_and_validates() {
    let files = files();
    assert!(
        files.len() > 20,
        "git submodule update --init testdata/benchmark-grids"
    );
    let mut unexpected = Vec::new();
    for path in files {
        let name = path.file_name().unwrap().to_str().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let (_, written, _) = convert(name, &bytes);
        for (rule, first) in violations(written) {
            if !KEPT.iter().any(|kept| rule.ends_with(kept)) {
                unexpected.push(format!("{name}: {rule} {first}"));
            }
        }
        objects::same(name, &bytes);
    }
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}
