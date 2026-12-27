//! pandapower networks converted to CGMES: `data/elements.json`, which
//! pandapower 3.5 wrote with its load flow's results, has every element of a
//! balanced network. Its values are checked, and variants of it. `data/faults.json`,
//! written the same way, has short-circuit data, positions and FACTS devices, and
//! `data/direct_current.json` a DC link and DC grids.
//! They are without the types and the empty columns that `to_json` writes too.

mod objects;

use std::collections::{BTreeMap, BTreeSet};

use cimimport::source::Value;
use cimimport::{ConvertError, Format, Options, PandapowerError};
use cimmodel::{CimDataset, Element};

const ELEMENTS: &str = include_str!("data/elements.json");
const FAULTS: &str = include_str!("data/faults.json");
const DIRECT: &str = include_str!("data/direct_current.json");

fn convert(text: &str) -> (cimimport::Converted, Vec<CimDataset>, CimDataset) {
    let model = cimimport::pandapower("elements.json", text.as_bytes(), &Options::default());
    let model = model.unwrap_or_else(|e| panic!("{e}"));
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

fn near(e: &Element, attr: &str, value: f64) {
    let text = e.get_str(attr).unwrap_or_else(|| panic!("no {attr}"));
    let v: f64 = text.parse().unwrap();
    let apart = (v - value).abs();
    assert!(
        apart < 1e-9 * value.abs().max(1.0),
        "{attr} {v} for {value}"
    );
}

/// The value of `column` in the row `index` of `table` replaced: a table is a
/// JSON text in the JSON.
fn with(text: &str, table: &str, index: usize, column: &str, value: serde_json::Value) -> String {
    let mut net: serde_json::Value = serde_json::from_str(text).unwrap();
    let frame = &mut net["_object"][table]["_object"];
    let mut data: serde_json::Value = serde_json::from_str(frame.as_str().unwrap()).unwrap();
    let columns = data["columns"].as_array().unwrap();
    let at = columns.iter().position(|c| c == column);
    let at = at.unwrap_or_else(|| panic!("no {table}.{column}"));
    data["data"][index][at] = value;
    *frame = data.to_string().into();
    net.to_string()
}

#[test]
fn every_element_has_its_values() {
    let (model, _, ds) = convert(ELEMENTS);

    // Two parallel circuits of 8 km at 0.122 + j0.112 ohm/km, 0.421 kA each,
    // derated to 0.9.
    let line = named(&ds, "ACLineSegment", "L");
    near(line, "ACLineSegment.r", 0.488);
    near(line, "ACLineSegment.x", 0.448);
    let limits = of_type(&ds, "CurrentLimit");
    let of_line = |l: &&&Element| {
        l.get_str("CurrentLimit.normalValue")
            .is_some_and(|v| (v.parse::<f64>().unwrap() - 2.0 * 0.9 * 421.0).abs() < 1e-9)
    };
    assert_eq!(limits.iter().filter(of_line).count(), 2);

    // 11 % of 112 kV and 25 MVA, all at the higher voltage; the clock at the lower.
    let [high, low] = ["T2 1", "T2 2"].map(|n| named(&ds, "PowerTransformerEnd", n));
    let ohm = 112.0 * 112.0 / 25.0;
    near(high, "PowerTransformerEnd.r", 0.006 * ohm);
    near(
        high,
        "PowerTransformerEnd.x",
        (0.11_f64.powi(2) - 0.006_f64.powi(2)).sqrt() * ohm,
    );
    near(high, "PowerTransformerEnd.g", 0.02 / 112.0 / 112.0);
    near(high, "PowerTransformerEnd.phaseAngleClock", 0.0);
    near(low, "PowerTransformerEnd.phaseAngleClock", 5.0);
    near(low, "PowerTransformerEnd.x", 0.0);

    // The three pairs' losses at the smaller rating of each make a star.
    let end = named(&ds, "PowerTransformerEnd", "T3 1");
    let [hm, ml, lh] = [0.003 / 25.0, 0.0032 / 15.0, 0.004 / 15.0];
    near(
        end,
        "PowerTransformerEnd.r",
        (hm + lh - ml) / 2.0 * 110.0 * 110.0,
    );
    // Its tap is at the terminal: the ohms go with the square of the ratio.
    let points = of_type(&ds, "RatioTapChangerTablePoint");
    let second = (points.iter())
        .find(|p| p.get_str("TapChangerTablePoint.step") == Some("2"))
        .unwrap();
    near(second, "TapChangerTablePoint.ratio", 1.024);
    near(
        second,
        "TapChangerTablePoint.x",
        (1.024_f64.powi(2) - 1.0) * 100.0,
    );

    // A load takes power, a generator is of the other sign, and both are scaled.
    let load = named(&ds, "EnergyConsumer", "Load 1");
    near(load, "EnergyConsumer.p", 2.0);
    let response = ds.entries[load.get_ref("EnergyConsumer.LoadResponse").unwrap()].clone();
    near(
        &response,
        "LoadResponseCharacteristic.pConstantImpedance",
        0.3,
    );
    near(
        &response,
        "LoadResponseCharacteristic.pConstantCurrent",
        0.2,
    );
    near(&response, "LoadResponseCharacteristic.pConstantPower", 0.5);
    near(
        named(&ds, "SynchronousMachine", "Gen 0"),
        "RotatingMachine.p",
        -0.6,
    );
    let solar = named(&ds, "PowerElectronicsConnection", "Sgen 0");
    near(solar, "PowerElectronicsConnection.p", -1.2);
    assert_eq!(of_type(&ds, "PhotoVoltaicUnit").len(), 1);
    assert_eq!(of_type(&ds, "BatteryUnit").len(), 1);
    // 0.5 MW at the shaft, loaded to 80 %, of 93 % efficiency.
    let motor = named(&ds, "AsynchronousMachine", "Motor 0");
    near(motor, "RotatingMachine.p", 0.5 * 0.8 / 0.93);
    let shunt = named(&ds, "LinearShuntCompensator", "Shunt 0");
    near(
        shunt,
        "LinearShuntCompensator.bPerSection",
        0.4 / 20.5 / 20.5,
    );
    near(shunt, "ShuntCompensator.sections", 2.0);

    // What differs by phase is there as a whole; its phases have a test of their own.
    near(
        named(&ds, "EnergyConsumer", "Asymmetric load 0"),
        "EnergyConsumer.p",
        0.45,
    );
    let record = |table: &str| {
        let found = model.source.records.iter().find(|r| r.table == table);
        found.unwrap_or_else(|| panic!("no record of {table}"))
    };
    let field = |table: &str, name: &str| {
        let fields = &record(table).fields;
        fields.iter().find(|(n, _)| n == name).unwrap().1.clone()
    };
    // A cost is that of the generator it names.
    assert_eq!(field("poly_cost", "cp1_eur_per_mw"), Value::Number(12.0));
    let machine = named(&ds, "SynchronousMachine", "Gen 0").mrid();
    assert_eq!(record("poly_cost").objects, [machine]);

    objects::same("elements.json", ELEMENTS.as_bytes());
}

#[test]
fn the_state_is_that_of_the_results() {
    let (_, files, ds) = convert(ELEMENTS);

    // The angles are without the turn of the vector groups, 150 degrees here.
    let angles: Vec<f64> = (of_type(&ds, "SvVoltage").iter())
        .map(|v| v.get_str("SvVoltage.angle").unwrap().parse().unwrap())
        .collect();
    assert_eq!(angles.len(), 6);
    assert!(angles.iter().all(|a| a.abs() < 3.0), "{angles:?}");

    // All that is taken and given leaves the losses, which the grid takes: small.
    let given: f64 = (of_type(&ds, "SvPowerFlow").iter())
        .map(|f| f.get_str("SvPowerFlow.p").unwrap().parse::<f64>().unwrap())
        .sum();
    assert!(given < 0.0 && given > -0.5, "{given}");

    // The SC holds the clocks; the zero sequence it asks for besides is not there.
    let cfg = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
    let found: BTreeMap<String, String> = (cimvalidation::validate_files(files, &cfg).into_iter())
        .filter(|v| v.severity.ends_with("Violation") && !v.rule_id.starts_with("sc:"))
        .map(|v| (v.rule_id, format!("{}: {}", v.object_id, v.message)))
        .collect();
    assert_eq!(found, BTreeMap::new());
}

#[test]
fn an_open_switch_leaves_the_line_at_its_other_end() {
    let (_, _, ds) = convert(ELEMENTS);
    let switch = named(&ds, "LoadBreakSwitch", "S");
    assert_eq!(switch.get_str("Switch.open"), Some("true"));
    // The line itself is connected at both ends, one to a node of its own.
    let line = named(&ds, "ACLineSegment", "Line 2").mrid();
    let terminals = of_type(&ds, "Terminal");
    let at = |of: &str| -> Vec<&str> {
        (terminals.iter())
            .filter(|t| t.get_ref("Terminal.ConductingEquipment") == Some(of))
            .map(|t| {
                assert_eq!(t.get_str("ACDCTerminal.connected"), Some("true"));
                t.get_ref("Terminal.TopologicalNode").unwrap()
            })
            .collect()
    };
    let shared = at(line).iter().any(|n| at(switch.mrid()).contains(n));
    assert!(shared, "the switch is at the line's end");
}

#[test]
fn a_shift_that_is_no_clock_is_a_tap_changers() {
    // 17 degrees, so clock 1 and 13 degrees less; the other transformer has 150.
    let text = with(ELEMENTS, "trafo3w", 0, "in_service", false.into());
    let (_, _, ds) = convert(&with(&text, "trafo", 0, "shift_degree", 17.0.into()));
    let changers = of_type(&ds, "PhaseTapChangerTabular").len()
        + of_type(&ds, "PhaseTapChangerSymmetrical").len()
        + of_type(&ds, "PhaseTapChangerLinear").len()
        + of_type(&ds, "PhaseTapChangerAsymmetrical").len();
    assert_eq!(changers, 1);
}

#[test]
fn a_tap_at_the_star_point_without_an_angle_is_told_of() {
    let (model, ..) = convert(ELEMENTS);
    let told = |m: &cimimport::Converted| m.notes.iter().any(|n| n.contains("star point"));
    assert!(!told(&model));
    let text = with(ELEMENTS, "trafo3w", 0, "tap_at_star_point", true.into());
    let (model, _, ds) = convert(&text);
    assert!(told(&model), "{:?}", model.notes);
    // There the impedance is not seen through the tap.
    assert_eq!(of_type(&ds, "RatioTapChanger").len(), 1);
    assert_eq!(of_type(&ds, "RatioTapChangerTablePoint").len(), 0);
}

#[test]
fn a_json_file_is_told_by_its_contents() {
    let bytes = ELEMENTS.as_bytes();
    assert_eq!(Format::of("elements.json"), None);
    assert_eq!(
        Format::told("elements.json", bytes),
        Some(Format::Pandapower)
    );
    assert_eq!(Format::told("elements.source.json", bytes), None);
    assert_eq!(Format::told("package.json", br#"{"name": "x"}"#), None);
    let failed = cimimport::convert("package.json", b"{}", &Options::default());
    assert!(matches!(failed, Err(ConvertError::Unknown(_))));

    let old = ELEMENTS.replacen(
        r#""format_version": "3.3.0""#,
        r#""format_version": "2.14.0""#,
        1,
    );
    assert_ne!(old, ELEMENTS);
    let failed = cimimport::pandapower("old.json", old.as_bytes(), &Options::default());
    assert!(matches!(failed, Err(PandapowerError::Old(_))));
}

#[test]
fn a_short_circuit_has_its_values() {
    let (_, _, ds) = convert(FAULTS);

    // 5000 MVA at 110 kV; the ratio of the reactances is 1.2, that of the
    // impedances also depends on the resistances.
    let grid = named(&ds, "ExternalNetworkInjection", "X");
    let attr = |name: &str| format!("ExternalNetworkInjection.{name}");
    let ka = 5000.0 / 3f64.sqrt() / 110.0;
    near(grid, &attr("maxInitialSymShCCurrent"), ka * 1e3);
    near(grid, &attr("maxR1ToX1Ratio"), 0.1);
    near(grid, &attr("minR0ToX0Ratio"), 0.2);
    let ratio = 1.2 * 0.15f64.hypot(1.0) / 0.1f64.hypot(1.0);
    near(grid, &attr("maxZ0ToZ1Ratio"), ratio);

    // Two circuits of 7.5 km.
    let line = named(&ds, "ACLineSegment", "L1");
    near(line, "ACLineSegment.r0", 0.4 * 7.5 / 2.0);
    near(line, "ACLineSegment.x0", 0.45 * 7.5 / 2.0);
    let b0 = std::f64::consts::TAU * 50.0 * 200e-9 * 7.5 * 2.0;
    near(line, "ACLineSegment.b0ch", b0);
    near(line, "ACLineSegment.shortCircuitEndTemperature", 80.0);

    // 9 % of 112 kV and 40 MVA, all at end 1, and a magnetising impedance of ten
    // times that. The star point at the lower voltage is earthed by 5 ohms.
    let [high, low] = ["T 1", "T 2"].map(|n| named(&ds, "PowerTransformerEnd", n));
    let z = 0.09 * 112.0 * 112.0 / 40.0;
    let r = 0.005 * 112.0 * 112.0 / 40.0;
    near(high, "PowerTransformerEnd.r0", r);
    near(high, "PowerTransformerEnd.x0", (z * z - r * r).sqrt());
    near(low, "PowerTransformerEnd.x0", 0.0);
    let b = -1.0 / (10.0 * z) / 0.4f64.hypot(1.0);
    near(high, "PowerTransformerEnd.b0", b);
    near(high, "PowerTransformerEnd.g0", -0.4 * b);
    let earthed = |e: &Element| e.get_str("TransformerEnd.grounded") == Some("true");
    assert!(earthed(low) && !earthed(high));
    near(low, "TransformerEnd.xground", 5.0);

    // The transformer that the generator names is of its unit.
    let unit = |name: &str| {
        let of = named(&ds, "PowerTransformer", name);
        of.get_str("PowerTransformer.isPartOfGeneratorUnit") == Some("true")
    };
    assert!(unit("U") && !unit("T"));
    let machine = named(&ds, "SynchronousMachine", "GG");
    near(machine, "SynchronousMachine.satDirectSubtransX", 0.2);
    near(machine, "SynchronousMachine.r", 0.01);
    near(machine, "RotatingMachine.ratedU", 10.5);
    let motor = named(&ds, "AsynchronousMachine", "M");
    near(motor, "AsynchronousMachine.iaIrRatio", 5.0);
    near(motor, "AsynchronousMachine.efficiency", 96.0);
    let wind = named(&ds, "AsynchronousMachine", "AS");
    near(wind, "AsynchronousMachine.rxLockedRotorRatio", 0.1);
    near(wind, "RotatingMachine.p", -2.0);
    let breaker = named(&ds, "Breaker", "CB");
    near(breaker, "Switch.ratedCurrent", 1250.0);

    objects::same("faults.json", FAULTS.as_bytes());
}

#[test]
fn facts_devices_have_what_their_thyristors_make() {
    let (model, _, ds) = convert(FAULTS);
    let pi = std::f64::consts::PI;
    // At 150 degrees the coil of 0.2 ohms conducts a part of the time.
    let conducts = (2.0 * pi / 6.0 - (pi / 3.0).sin()) / pi;
    let series = named(&ds, "SeriesCompensator", "TC");
    near(series, "SeriesCompensator.x", 1.0 / (conducts / 0.2 - 0.5));

    // Between never conducting and always.
    let shunt = named(&ds, "StaticVarCompensator", "SV");
    near(shunt, "StaticVarCompensator.capacitiveRating", 50.0);
    let most = 1.0 / 20.0 - 1.0 / 50.0;
    near(shunt, "StaticVarCompensator.inductiveRating", -1.0 / most);
    let field = |name: &str| {
        let record = model.source.records.iter().find(|r| r.table == "svc");
        let fields = &record.expect("a record of svc").fields;
        fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(field("x_l_ohm"), Some(Value::Number(20.0)));

    // One that does not hold its bus's voltage holds that behind its impedance.
    let source = named(&ds, "PowerElectronicsConnection", "SS source");
    let control = source
        .get_ref("RegulatingCondEq.RegulatingControl")
        .unwrap();
    near(
        &ds.entries[control],
        "RegulatingControl.targetValue",
        1.03 * 110.0,
    );
    near(
        named(&ds, "SeriesCompensator", "SS impedance"),
        "SeriesCompensator.x",
        60.0,
    );
}

#[test]
fn positions_are_those_on_the_ground() {
    let (_, _, ds) = convert(FAULTS);
    let points = of_type(&ds, "PositionPoint");
    let course = named(&ds, "ACLineSegment", "L1").mrid();
    let locations = of_type(&ds, "Location");
    let location = (locations.iter())
        .find(|l| l.get_ref("Location.PowerSystemResources") == Some(course))
        .expect("a location of the line");
    let of_line = |p: &&&Element| p.get_ref("PositionPoint.Location") == Some(location.mrid());
    assert_eq!(points.iter().filter(of_line).count(), 3);

    // Lines a hundred times shorter than their ends are apart are in a drawing.
    let mut text = FAULTS.to_string();
    for line in 0..3 {
        text = with(&text, "line", line, "length_km", 0.075.into());
    }
    let (model, _, ds) = convert(&text);
    assert!(of_type(&ds, "Location").is_empty());
    assert!(
        model.notes.iter().any(|n| n.contains("drawing")),
        "{:?}",
        model.notes
    );
    let kept = |t: &str| {
        let mut all = model.source.records.iter().filter(|r| r.table == t);
        all.any(|r| r.fields.iter().any(|(n, _)| n == "geo"))
    };
    assert!(kept("bus") && kept("line"));
}

#[test]
fn a_validation_misses_only_what_the_file_does_not_say() {
    let (_, files, _) = convert(FAULTS);
    let cfg = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
    let found: BTreeSet<String> = (cimvalidation::validate_files(files, &cfg).into_iter())
        .filter(|v| v.severity.ends_with("Violation"))
        .map(|v| v.rule_id)
        .collect();
    let missing = [
        "AsynchronousMachine.efficiency",
        "AsynchronousMachine.polePairNumber",
        "AsynchronousMachine.ratedMechanicalPower",
        "AsynchronousMachine.reversible",
        "SeriesCompensator.r0",
        "SeriesCompensator.x0",
        "SynchronousMachine.earthing",
        "SynchronousMachine.r0",
        "SynchronousMachine.r2",
        "SynchronousMachine.x0",
        "SynchronousMachine.x2",
    ];
    let missing = missing.map(|m| format!("sc:{m}-cardinality"));
    assert_eq!(found, BTreeSet::from(missing));
}

/// The value of `attr`, a number.
fn number(e: &Element, attr: &str) -> f64 {
    let text = e.get_str(attr).unwrap_or_else(|| panic!("no {attr}"));
    text.parse().unwrap()
}

#[test]
fn a_dc_link_loses_what_the_file_says() {
    let (_, _, ds) = convert(DIRECT);
    // 20 MW from the second bus to the first, less 2 % and 0.3 MW.
    let [first, second] = [1, 2].map(|k| named(&ds, "VsConverter", &format!("D converter {k}")));
    let mode = |e: &Element| e.get_ref("VsConverter.pPccControl").unwrap().to_string();
    assert!(mode(first).ends_with(".udc") && mode(second).ends_with(".pPcc"));
    near(first, "ACDCConverter.p", -19.3);
    near(second, "ACDCConverter.targetPpcc", 20.0);
    near(first, "VsConverter.targetUpcc", 1.01 * 110.0);
    // At any current: a share of the power is an amount for each ampere.
    let amps = number(first, "ACDCConverter.idc");
    near(first, "ACDCConverter.idleLoss", 0.3);
    let each = number(first, "ACDCConverter.switchingLoss");
    assert!((each * amps - 0.4).abs() < 1e-9);
    let curve = second.get_ref("VsConverter.CapabilityCurve").unwrap();
    let points = of_type(&ds, "CurveData").into_iter();
    let points: Vec<_> = points
        .filter(|p| p.get_ref("CurveData.Curve") == Some(curve))
        .collect();
    assert_eq!(points.len(), 2);
    near(points[0], "CurveData.y1value", -55.0);

    objects::same("direct_current.json", DIRECT.as_bytes());
}

#[test]
fn dc_grids_have_converters_between_their_buses_and_the_ground() {
    let (_, files, ds) = convert(DIRECT);
    // Two circuits of 100 km at 0.02 ohms/km.
    let line = named(&ds, "DCLineSegment", "LD01");
    near(line, "DCLineSegment.resistance", 1.0);

    // What one takes from the DC grid it gives to the AC grid, less its losses.
    let power = named(&ds, "VsConverter", "V0");
    let p = number(power, "ACDCConverter.p");
    let lost = number(power, "ACDCConverter.poleLossP");
    assert!((p + 12.0 - lost).abs() < 1e-9, "{p} {lost}");
    let ka = number(power, "ACDCConverter.idc") / 1e3;
    let parts = number(power, "ACDCConverter.idleLoss")
        + number(power, "ACDCConverter.resistiveLoss") * ka * ka;
    assert!((parts - lost).abs() < 1e-9);
    near(power, "VsConverter.targetQpcc", -3.0);
    near(
        named(&ds, "VsConverter", "V1"),
        "ACDCConverter.targetUdc",
        200.0,
    );

    // A stacked converter's second half has its negative pole at the grid.
    let terminals = of_type(&ds, "ACDCConverterDCTerminal");
    let pole = |converter: &str, node: &str| {
        let id = named(&ds, "VsConverter", converter).mrid();
        let node = named(&ds, "DCNode", node).mrid();
        let of = |t: &&&Element| {
            t.get_ref("ACDCConverterDCTerminal.DCConductingEquipment") == Some(id)
                && t.get_ref("DCBaseTerminal.DCNode") == Some(node)
        };
        let t = terminals.iter().find(of).expect("a terminal there");
        let pole = t.get_ref("ACDCConverterDCTerminal.polarity").unwrap();
        pole.rsplit('.').next().unwrap().to_string()
    };
    assert_eq!(pole("S0", "DC2"), "positive");
    assert_eq!(pole("S0 minus", "DC3"), "negative");
    assert_eq!(pole("S1 minus", "DC5"), "negative");

    let cfg = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
    let found: BTreeSet<String> = (cimvalidation::validate_files(files, &cfg).into_iter())
        .filter(|v| v.severity.ends_with("Violation"))
        .map(|v| v.rule_id)
        .collect();
    assert_eq!(found, BTreeSet::new());
}

#[test]
fn converters_without_results_have_what_their_grid_leaves() {
    let unsolved = DIRECT.replacen(r#""converged": true"#, r#""converged": false"#, 1);
    assert_ne!(unsolved, DIRECT);
    let [(_, _, solved), (model, _, ds)] = [DIRECT, &unsolved].map(convert);
    assert!(of_type(&ds, "SvVoltage").is_empty());
    for name in ["V0", "V1", "S0", "S0 minus", "S1", "S1 minus"] {
        let [a, b] = [&solved, &ds]
            .map(|ds| number(named(ds, "VsConverter", name), "ACDCConverter.targetPpcc"));
        // The rest is what the lines lose.
        assert!((a - b).abs() < 0.02, "{name}: {a} {b}");
    }
    let told = |text: &str| model.notes.iter().any(|n| n.contains(text));
    assert!(told("balance their DC grid"), "{:?}", model.notes);
}

/// The parts of what became of a load or generator, by the class's name: phase, MW, Mvar.
fn parts(ds: &CimDataset, whole: &Element) -> Vec<(String, f64, f64)> {
    let of = whole.type_name();
    let class = format!("{of}Phase");
    let mut found: Vec<_> = of_type(ds, &class)
        .into_iter()
        .filter(|e| e.get_ref(&format!("{class}.{of}")) == Some(whole.mrid()))
        .map(|e| {
            let phase = e.get_ref(&format!("{class}.phase")).unwrap();
            let num = |a: &str| e.get_f64(&format!("{class}.{a}")).unwrap();
            (phase.replace("SinglePhaseKind.", ""), num("p"), num("q"))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// The files with parts by phase.
fn with_parts(files: &[CimDataset]) -> Vec<&CimDataset> {
    let part = |t: &String| t.ends_with("ConsumerPhase") || t.ends_with("ConnectionPhase");
    files
        .iter()
        .filter(|f| f.by_type.keys().any(part))
        .collect()
}

#[test]
fn what_differs_by_phase_has_its_phases_in_a_file_of_their_own() {
    let (model, files, ds) = convert(ELEMENTS);
    let load = named(&ds, "EnergyConsumer", "Asymmetric load 0");
    let a = |phase: &str, p, q| (phase.to_string(), p, q);
    let given = [a("A", 0.1, 0.03), a("B", 0.2, 0.05), a("C", 0.15, 0.02)];
    assert_eq!(parts(&ds, load), given);
    let connection = "EnergyConsumer.phaseConnection";
    assert_eq!(
        load.get_ref(connection),
        Some("PhaseShuntConnectionKind.Yn")
    );

    let ph = with_parts(&files);
    assert_eq!(ph.len(), 1);
    let (ph, eq) = (ph[0], &files[0]);
    assert_eq!(ph.by_type["EnergyConsumerPhase"].len(), 3);
    assert!(eq.by_type.keys().all(|t| !t.ends_with("Phase")));
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.starts_with("1 load(s) and generator(s) that differ"))
    );
    // The PH has all of it, and the source data no second copy.
    assert!(
        model
            .source
            .records
            .iter()
            .all(|r| r.table != "asymmetric_load")
    );
}

/// [`ELEMENTS`] with its load by phase as `row`, in `table`.
fn by_phase(table: &str, row: &str) -> String {
    let mut net: serde_json::Value = serde_json::from_str(ELEMENTS).unwrap();
    let tables = net["_object"].as_object_mut().unwrap();
    let mut of = tables.remove("asymmetric_load").unwrap();
    let mut inner: serde_json::Value =
        serde_json::from_str(of["_object"].as_str().unwrap()).unwrap();
    inner["data"] = serde_json::from_str(&format!("[{row}]")).unwrap();
    of["_object"] = inner.to_string().into();
    tables.remove("res_asymmetric_load");
    tables.insert(table.into(), of);
    net.to_string()
}

#[test]
fn a_phase_without_power_has_no_part_and_scaling_is_in_the_others() {
    let text = by_phase(
        "asymmetric_load",
        r#"[3,0.1,0.02,0,0,0,0,0.5,true,"delta"]"#,
    );
    let (_, _, ds) = convert(&text);
    let load = named(&ds, "EnergyConsumer", "Asymmetric load 0");
    assert_eq!(parts(&ds, load), [("A".to_string(), 0.05, 0.01)]);
    let connection = load.get_ref("EnergyConsumer.phaseConnection");
    assert_eq!(connection, Some("PhaseShuntConnectionKind.D"));
}

#[test]
fn a_generator_by_phase_is_a_converter() {
    let text = by_phase("asymmetric_sgen", r#"[3,0.1,0.02,0,0,0.3,0,1,true,"wye"]"#);
    let (model, _, ds) = convert(&text);
    let of = named(&ds, "PowerElectronicsConnection", "Asymmetric sgen 0");
    near(of, "PowerElectronicsConnection.p", -0.4);
    let given = [("A".to_string(), -0.1, -0.02), ("C".to_string(), -0.3, 0.0)];
    assert_eq!(parts(&ds, of), given);
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.contains("written as photovoltaic"))
    );
}

#[test]
fn equal_phases_need_no_parts() {
    for table in ["asymmetric_load", "asymmetric_sgen"] {
        let text = by_phase(table, r#"[3,0.1,0.02,0.1,0.02,0.1,0.02,1,true,"wye"]"#);
        let (_, files, _) = convert(&text);
        assert!(with_parts(&files).is_empty(), "{table}");
    }
}

/// CGMES has no load that gives, and an `EquivalentInjection` no phases.
#[test]
fn a_load_by_phase_that_gives_keeps_its_phases_in_the_source_data() {
    let text = by_phase("asymmetric_load", r#"[3,-0.1,0,0,0,0,0,1,true,"wye"]"#);
    let (model, files, _) = convert(&text);
    assert!(with_parts(&files).is_empty());
    let kept = model
        .source
        .records
        .iter()
        .find(|r| r.table == "asymmetric_load");
    let fields = &kept.unwrap().fields;
    assert!(fields.contains(&("p_a_mw".to_string(), Value::Number(-0.1))));
}
