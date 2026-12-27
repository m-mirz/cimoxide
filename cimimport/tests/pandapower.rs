//! pandapower networks converted to CGMES: `data/elements.json`, which
//! pandapower 3.5 wrote with its load flow's results, has every element of a
//! balanced network. Its values are checked, and variants of it.

mod objects;

use std::collections::BTreeMap;

use cimimport::source::Value;
use cimimport::{ConvertError, Format, Options, PandapowerError};
use cimmodel::{CimDataset, Element};

const ELEMENTS: &str = include_str!("data/elements.json");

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

    // What differs by phase is there as a whole, and by phase in the source data.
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
    assert_eq!(field("asymmetric_load", "p_b_mw"), Value::Number(0.2));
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
