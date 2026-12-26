//! PSS/E dynamic data beside the power flow data they are of: machines and a
//! record of each control that is converted, on a small case.

use std::collections::{BTreeMap, HashMap};

use cimimport::{Model, Options, SourceRecord, source::Value};
use cimmodel::{CimDataset, Element};

/// Bus 1 has six machines. The first gives 100 MW at an MBASE of 50 MVA, the
/// second has a step-up transformer of its own, and the last no source impedance.
const RAW: &str = "0,100,33,0,0,50
T1
T2
1,'ONE',110,3,1,1,1,1.0,0
2,'TWO',110,1,1,1,1,1.0,0
0 / BUS
2,'1',1,1,1,30,10
0 / LOAD
0 / FIXED SHUNT
1,'1',10,1,99,-99,1.0,0,50,0.01,0.2,0,0,1,1,100,100,0
1,'2',10,1,99,-99,1.0,0,100,0,0.25,0.02,0.1,1,1,100,100,0
1,'3',10,1,99,-99,1.0,0,100,0,0.2,0,0,1,1,100,100,0
1,'4',10,1,99,-99,1.0,0,100,0,0.2,0,0,1,1,100,100,0
1,'5',10,1,99,-99,1.0,0,100,0,0.2,0,0,1,1,100,100,0
1,'6',10,1,99,-99,1.0,0,100,0,1,0,0,1,1,100,100,0
0 / GENERATOR
1,2,'1',0.01,0.1,0.02
0 / BRANCH
0
Q
";

/// Parameters of a round rotor.
const ROUND: &str = "8 0.03 0.4 0.05 5 1 1.8 1.7 0.3 0.55 0.2 0.15 0.1 0.3";

/// The machines, a stabilizer before its exciter, and two controls each.
const DYR: &str = "/ comment
1 'GENROU' '1 ' 8 0.03 0.4 0.05 5 1 1.8 1.7 0.3 0.55
   0.2 0.15 0.1 0.3 /
1 'IEEEST' '1' 3 0 0.06 0.002 0.05 0.001 0.04 0.003 0.3 0.03 0.4 0.04 5 10 6 0.1 -0.1 0 0 /
1 'SEXS' '1' 0.1 10 100 0.05 -4 5 /
1 'TGOV1' '1' 0.05 0.5 1.05 0.1 2 7 0 /
1 'GENSAL' '2' 6 0.05 0.06 4 0 1.1 0.7 0.35 0.25 0.12 0.1 0.4 /
1 'ESST4B' '2' 0.02 3 3 1 -0.8 0.01 1 0 1 -0.8 0 6 0 8 0.1 0 0 /
1 'ST2CUT' '2' 1 0 5 2 10 1 0.03 0 10 10 0.4 0.05 0.4 0.05 0 0 0.1 -0.1 0 0 /
1 'HYGOV' '2' 0.05 0.4 5 0.05 0.5 0.2 1 0 1.2 1.1 0.5 0.08 /
1 'GENROE' '3' 8 0.03 0.4 0.05 5 1 1.8 1.7 0.3 0.55 0.2 0.15 0 0 /
1 'ESAC1A' '3' 0 0 0 400 0.02 14 -13 0.8 0.03 1 0.2 0.4 1 0 0 0 0 6 -5 /
1 'STAB2A' '3' 1 4 0.25 2 0.075 2.5 4.5 0.5 /
1 'GGOV1' '3' -2 0 0.04 1 0.05 -0.05 10 2 0 1 1 0.15 0.5 1.5 0.2 0.1 0 0 3 2 0.67 1 0
   0.1 -0.1 0 0.01 10 0.1 80 0 4 5 99 -99 /
1 'GENSAE' '4' 6 0.05 0.06 4 0 1.1 0.7 0.35 0.25 0.12 0.1 0.4 /
1 'ESST1A' '4' 1 2 0.01 99 -98 1 10 0 0 200 0.01 7 -6 8 -5 0.1 0 1 4 5 /
1 'IEEEG1' '4' 0 0 20 0.1 0 0.3 0.5 -0.4 1 0 0.3 0.3 0 5 0.3 0 0.5 0.4 0 0 0 0 /
1 'GENROU' '5' 8 0.03 0.4 0.05 5 1 1.8 1.7 0.3 0.55 0.2 0.15 0.1 0.3 /
1 'ESDC1A' '5' 0.02 40 0.05 1 2 6 -5 1 0.9 0.03 1 0 2.3 0.1 3.1 0.4 /
1 'IEESGO' '5' 0.01 0 0.15 0.3 8 0.4 20 0.7 0.4 1 0 /
1 'GENCLS' '6' 0 0 /
1 'GAST' '6' 0.05 0.4 0.1 3 1 2 1 -0.05 0 /
";

fn convert(dyr: &str) -> Model {
    let added = [("t.dyr", dyr.as_bytes())];
    cimimport::read_with("t.raw", RAW.as_bytes(), &added, &Options::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

/// The one object of `class`.
fn only<'a>(model: &'a Model, class: &str) -> &'a Element {
    let ids = (model.ds.by_type.get(class)).unwrap_or_else(|| panic!("no {class}"));
    assert_eq!(ids.len(), 1, "{class}");
    &model.ds.entries[&ids[0]]
}

fn has(e: &Element, values: &[(&str, f64)]) {
    for (attr, expected) in values {
        let v = e.get_f64(attr).unwrap_or_else(|| panic!("no {attr}"));
        assert!((v - expected).abs() < 1e-9, "{attr} is {v}, not {expected}");
    }
}

fn machine_id(model: &Model, id: &str) -> String {
    let name = format!("PSS/E machine 1 {id}");
    let of = |e: &&Element| {
        let text = e.get_str("IdentifiedObject.description");
        text.is_some_and(|t| t.starts_with(&name))
    };
    let mut machines = model.ds.entries.values();
    machines.find(of).unwrap().mrid().to_string()
}

/// The dynamic model of machine `id`.
fn of_machine<'a>(model: &'a Model, id: &str) -> &'a Element {
    let machine = machine_id(model, id);
    let on = "SynchronousMachineDynamics.SynchronousMachine";
    let mut all = model.ds.entries.values();
    all.find(|e| e.get_ref(on) == Some(&machine)).unwrap()
}

fn kept(model: &Model) -> Vec<(&str, &str)> {
    let of = |r: &&SourceRecord| r.table != "generator";
    (model.source.records.iter().filter(of))
        .map(|r| (r.table.as_str(), r.key.as_str()))
        .collect()
}

/// What a validation finds of the objects of the dynamic data. An attribute the
/// class asks for and no parameter gives would be missing.
fn findings(model: &Model) -> Vec<String> {
    let written = model.clone().write().unwrap();
    assert!(written.files.last().unwrap().0.ends_with("t_DY.xml"));
    let decode = |(_, text): &(String, String)| CimDataset::decode_str(text).unwrap();
    let files: Vec<CimDataset> = written.files.iter().map(decode).collect();
    let config = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
    (cimvalidation::validate_files(files, &config).into_iter())
        .filter(|v| {
            let of = ["Exc", "Gov", "Pss", "SynchronousMachine", "VComp", "Remote"];
            of.iter().any(|c| v.class.starts_with(c)) && !v.rule_id.contains("shortCircuit")
        })
        // The power factor, which PSS/E does not have, and short-circuit data.
        .filter(|v| !v.rule_id.contains("mbaseEquation") && v.class != "SynchronousMachine")
        .map(|v| format!("{} {} {}", v.class, v.property, v.message))
        .collect()
}

#[test]
fn every_control_is_written_whole() {
    let model = convert(DYR);
    assert_eq!(model.profiles, ["EQ", "SSH", "TP", "SV", "SC", "DY"]);
    assert_eq!(kept(&model), []);
    assert_eq!(findings(&model), [""; 0]);
}

/// The other exciters, each with a stabilizer and another value for each
/// parameter.
#[test]
fn an_exciter_has_each_parameter_in_its_place() {
    let cases: [(&str, &str, &str, &str); 7] = [
        (
            "ESST3A",
            "0.02 0.3 -0.2 8 1 5 20 0.01 99 -98 1.5 3.67 0.435 6.48 0.011 0.0098 4.86 3.33 0.4 97 -0.5",
            "ExcIEEEST3A",
            "tr vimax vimin km tc tb ka ta vrmax vrmin kg kp ki vbmax kc xl vgmax thetap tm vmmax vmmin",
        ),
        (
            "EXST1",
            "0.02 0.3 -0.2 1 10 75 0.03 9 -8 0.05 0.01 1.5",
            "ExcST1A",
            "tr vimax vimin tc tb ka ta vrmax vrmin kc kf tf",
        ),
        (
            "ESAC6A",
            "0.05 536 0.086 0.18 9 3 75 -74 44 -36 1.1 19 92 73 0.08 0.02 0.173 1.91 1.6 7.4 0.214 5.55 0.044",
            "ExcIEEEAC6A",
            "tr ka ta tk tb tc vamax vamin vrmax vrmin te vfelim kh vhmax th tj kc kd ke ve1 seve1 ve2 seve2",
        ),
        (
            "ESDC2A",
            "0.02 300 0.01 2 1 4.95 -4.9 1.2 1.33 0.1 0.675 0 2.29 0.117 3.05 0.279",
            "ExcIEEEDC2A",
            "tr ka ta tb tc vrmax vrmin ke te kf tf - efd1 seefd1 efd2 seefd2",
        ),
        (
            "EXAC2",
            "0.03 2 1 400 0.02 8 -7 25 105 -95 0.6 10 1.1 0.031 1.2 0.28 0.35 1.3 4.4 4.5 0.037 3.3 0.012",
            "ExcAC2A",
            "tr tb tc ka ta vamax vamin kb1 vrmax vrmin te kl kh kf tf kc kd ke vlr ve1 seve1 ve2 seve2",
        ),
        (
            "IEEEX1",
            "0.02 50 0.06 2 1 1.1 -0.9 -0.02 0.5 0.08 1.2 0 2.3 0.0016 3.1 1.73",
            "ExcIEEEDC1A",
            "tr ka ta tb tc vrmax vrmin ke te kf tf - efd1 seefd1 efd2 seefd2",
        ),
        (
            "IEEET1",
            "0.01 20 0.02 10 -9 1 1.5 0.04 0.7 0 1.65 0.12 2.2 0.54",
            "ExcIEEEDC1A",
            "tr ka ta vrmax vrmin ke te kf tf - efd1 seefd1 efd2 seefd2",
        ),
    ];
    for (name, values, class, attrs) in cases {
        let pss = "1 'IEEEST' '3' 1 0 0.01 0.0001 0 0 0 0 0 0 0 0 5 6 7 0.1 -0.1 0 0 /";
        let dyr = format!("1 'GENROU' '3' {ROUND} /\n1 '{name}' '3' {values} /\n{pss}");
        let model = convert(&dyr);
        assert_eq!(kept(&model), [], "{name}");
        let exciter = only(&model, class);
        let mut given = 0;
        for (attr, value) in attrs.split(' ').zip(values.split(' ')) {
            given += 1;
            let value: f64 = value.parse().unwrap();
            match attr {
                "-" => {}
                "tr" => has(
                    only(&model, "VCompIEEEType1"),
                    &[("VCompIEEEType1.tr", value)],
                ),
                _ => has(exciter, &[(&format!("{class}.{attr}"), value)]),
            }
        }
        assert_eq!(given, values.split(' ').count(), "{name}");
        let on = "PowerSystemStabilizerDynamics.ExcitationSystemDynamics";
        assert_eq!(only(&model, "Pss1A").get_ref(on), Some(exciter.mrid()));
        assert_eq!(findings(&model), [""; 0], "{name}");
    }
}

/// The class asks for a second input, of another kind than the first.
#[test]
fn an_input_that_is_not_used_has_no_gain() {
    for first in [1, 3] {
        let model = convert(&format!(
            "1 'GENROU' '3' {ROUND} /\n1 'SEXS' '3' 0.1 10 100 0.05 -4 5 /\n\
             1 'ST2CUT' '3' {first} 0 0 0 10 4 0.03 0 10 10 0.4 0.05 0.4 0.05 0 0 0.1 -0.1 0 0 /"
        ));
        has(only(&model, "Pss2ST"), &[("Pss2ST.k2", 0.0)]);
        assert_eq!(findings(&model), [""; 0]);
    }
}

/// The gain is behind the current limiter, which is at the lower of two gates.
#[test]
fn the_current_limiter_of_exac2_is_before_the_gain() {
    let values = "0 0 0 400 0.02 8 -7 25 105 -95 0.6 10 1.1 0.03 1.2 0.28 0.35 1.3 4.4 0 0 0 0";
    let model = convert(&format!(
        "1 'GENROU' '3' {ROUND} /\n1 'EXAC2' '3' {values} /"
    ));
    let exciter = only(&model, "ExcAC2A");
    has(
        exciter,
        &[
            ("ExcAC2A.kb", 1.0),
            ("ExcAC2A.kb1", 25.0),
            ("ExcAC2A.vfemax", 0.0),
        ],
    );
    let gates = ["hvgate", "lvgate"].map(|g| exciter.get_bool(&format!("ExcAC2A.{g}")));
    assert_eq!(gates, [Some(false), Some(true)]);
}

/// PSS/E chooses what is 0: of the constant the class has it so too, of the limit
/// it has not.
#[test]
fn a_dc_exciter_may_leave_values_to_the_program() {
    let of = |vrmax: &str, ke: &str| {
        convert(&format!(
            "1 'GENROU' '3' {ROUND} /\n\
             1 'ESDC2A' '3' 0.02 50 0.05 0 0 {vrmax} -3 {ke} 0.5 0.07 1.3 0 4 0.5 5.3 1.05 /"
        ))
    };
    let notes = |model: &Model| model.notes.iter().filter(|n| n.contains("KE of 0")).count();
    let model = of("4", "0");
    has(only(&model, "ExcIEEEDC2A"), &[("ExcIEEEDC2A.ke", 0.0)]);
    assert_eq!(notes(&model), 1);
    assert_eq!(notes(&of("4", "1")), 0);
    // The output's lower limit is that of some models only.
    let dc1 = |name: &str, more: &str| {
        let values = format!("0.02 50 0.05 {more} 4 -3 1 0.5 0.07 1.3 0 4 0.5 5.3 1.05");
        let model = convert(&format!(
            "1 'GENROU' '3' {ROUND} /\n1 '{name}' '3' {values} /"
        ));
        only(&model, "ExcIEEEDC1A").get_bool("ExcIEEEDC1A.exclim")
    };
    assert_eq!(dc1("ESDC1A", "0 0"), Some(true));
    assert_eq!(dc1("IEEEX1", "0 0"), Some(false));
    assert_eq!(dc1("IEEET1", ""), Some(false));
    let model = of("0", "0");
    assert_eq!(kept(&model), [("ESDC2A", "1 3")]);
    assert_eq!(notes(&model), 0);
}

#[test]
fn a_machine_is_per_unit_of_its_rating() {
    let model = convert(DYR);
    // 100 MVA for an MBASE of 50: twice the impedance and half the inertia.
    let m = of_machine(&model, "1");
    let c = "SynchronousMachineTimeConstantReactance";
    let of = |attr: &str| m.get_f64(&format!("{c}.{attr}")).unwrap();
    let x = ["xDirectSync", "xQuadSync", "xDirectTrans", "xQuadTrans"].map(of);
    let expected = [3.6, 3.4, 0.6, 1.1];
    assert!(
        x.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-9),
        "{x:?}"
    );
    assert_eq!([of("xDirectSubtrans"), of("xQuadSubtrans")], [0.4, 0.4]);
    assert_eq!(
        [of("tpdo"), of("tppdo"), of("tpqo"), of("tppqo")],
        [8.0, 0.03, 0.4, 0.05]
    );
    has(
        m,
        &[
            ("RotatingMachineDynamics.inertia", 2.5),
            ("RotatingMachineDynamics.damping", 0.5),
            ("RotatingMachineDynamics.statorResistance", 0.02),
            ("RotatingMachineDynamics.statorLeakageReactance", 0.3),
            ("RotatingMachineDynamics.saturationFactor", 0.1),
            ("RotatingMachineDynamics.saturationFactor120", 0.3),
            ("SynchronousMachineDetailed.saturationFactorQAxis", 0.1),
            ("SynchronousMachineDetailed.saturationFactor120QAxis", 0.3),
        ],
    );
    // Its governor is on MBASE.
    has(
        only(&model, "GovSteam0"),
        &[("GovSteam0.mwbase", 50.0), ("GovSteam0.r", 0.05)],
    );

    // The step-up transformer is in every reactance.
    let m = of_machine(&model, "2");
    has(
        m,
        &[
            ("SynchronousMachineTimeConstantReactance.xDirectSync", 1.2),
            (
                "SynchronousMachineTimeConstantReactance.xDirectSubtrans",
                0.35,
            ),
            ("RotatingMachineDynamics.statorLeakageReactance", 0.22),
            ("RotatingMachineDynamics.statorResistance", 0.02),
            ("RotatingMachineDynamics.saturationFactor120", 0.4),
        ],
    );
    let rotor = "SynchronousMachineTimeConstantReactance.rotorType";
    assert!(m.get_ref(rotor).unwrap().ends_with("RotorKind.salientPole"));
    assert!(
        m.get("SynchronousMachineTimeConstantReactance.xQuadTrans")
            .is_none()
    );

    // The infinite bus, with PSS/E's reactance where the file gives none.
    let stiff = of_machine(&model, "6");
    assert_eq!(stiff.type_name(), "SynchronousMachineSimplified");
    has(
        stiff,
        &[
            ("RotatingMachineDynamics.inertia", 1e6),
            ("RotatingMachineDynamics.statorLeakageReactance", 1.0),
        ],
    );
}

#[test]
fn controls_are_on_their_machine() {
    let model = convert(DYR);
    let sexs = only(&model, "ExcSEXS");
    let on = sexs.get_ref("ExcitationSystemDynamics.SynchronousMachineDynamics");
    assert_eq!(on, Some(of_machine(&model, "1").mrid()));
    has(
        sexs,
        &[
            ("ExcSEXS.tatb", 0.1),
            ("ExcSEXS.tb", 10.0),
            ("ExcSEXS.k", 100.0),
            ("ExcSEXS.te", 0.05),
            ("ExcSEXS.emin", -4.0),
            ("ExcSEXS.efdmin", -4.0),
            ("ExcSEXS.efdmax", 5.0),
        ],
    );
    let gov = only(&model, "GovSteam0");
    has(
        gov,
        &[
            ("GovSteam0.vmax", 1.05),
            ("GovSteam0.vmin", 0.1),
            ("GovSteam0.t3", 7.0),
        ],
    );

    // The filter's coefficients as they are. The washout's two time constants as
    // one and a gain, and the input per unit of the rating. No cutoff.
    let pss = only(&model, "Pss1A");
    let on = pss.get_ref("PowerSystemStabilizerDynamics.ExcitationSystemDynamics");
    assert_eq!(on, Some(sexs.mrid()));
    has(
        pss,
        &[
            ("Pss1A.a1", 0.06),
            ("Pss1A.a2", 0.002),
            ("Pss1A.a3", 0.05),
            ("Pss1A.a4", 0.001),
            ("Pss1A.a5", 0.04),
            ("Pss1A.a6", 0.003),
            ("Pss1A.a7", 0.0),
            ("Pss1A.a8", 0.0),
            ("Pss1A.vcu", 999.0),
            ("Pss1A.vcl", 0.0),
            ("Pss1A.t5", 10.0),
            ("Pss1A.t6", 0.0),
            ("Pss1A.ks", 6.0 * 0.5 * 2.0),
        ],
    );
    let input = pss.get_ref("Pss1A.inputSignalType").unwrap();
    assert!(input.ends_with("InputSignalKind.generatorElectricalPower"));

    // The measured voltage's time constant, where there is one.
    let tr: Vec<f64> = (model.ds.by_type["VCompIEEEType1"].iter())
        .map(|id| model.ds.entries[id].get_f64("VCompIEEEType1.tr").unwrap())
        .collect();
    assert_eq!(tr.len(), 3);
    assert_eq!(tr.iter().sum::<f64>(), 0.02 + 0.01 + 0.02);

    let st1 = only(&model, "ExcIEEEST1A");
    assert_eq!(st1.get_bool("ExcIEEEST1A.pssin"), Some(false));
    has(
        st1,
        &[
            ("ExcIEEEST1A.tc", 1.0),
            ("ExcIEEEST1A.tb", 10.0),
            ("ExcIEEEST1A.vamin", -6.0),
            ("ExcIEEEST1A.vrmax", 8.0),
            ("ExcIEEEST1A.klr", 4.0),
        ],
    );
    let ac1 = only(&model, "ExcIEEEAC1A");
    has(
        ac1,
        &[
            ("ExcIEEEAC1A.vamin", -13.0),
            ("ExcIEEEAC1A.te", 0.8),
            ("ExcIEEEAC1A.vrmin", -5.0),
        ],
    );

    // On the turbine's rating.
    let ct = only(&model, "GovCT1");
    has(ct, &[("GovCT1.mwbase", 80.0), ("GovCT1.rdown", -99.0)]);
    assert_eq!(ct.get_bool("GovCT1.wfspd"), Some(false));
    let droop = ct.get_ref("GovCT1.rselect").unwrap();
    assert!(droop.ends_with("DroopSignalFeedbackKind.governorOutput"));
}

#[test]
fn a_signal_can_be_of_another_bus() {
    let model = convert(DYR);
    let signal = only(&model, "RemoteInputSignal");
    let kind = signal
        .get_ref("RemoteInputSignal.remoteSignalType")
        .unwrap();
    assert!(kind.ends_with("RemoteSignalKind.remoteBusVoltage"));
    let of = signal.get_ref("RemoteInputSignal.PowerSystemStabilizerDynamics");
    assert_eq!(of, Some(only(&model, "Pss2ST").mrid()));
    let terminal = &model.ds.entries[signal.get_ref("RemoteInputSignal.Terminal").unwrap()];
    let bar = terminal.get_ref("Terminal.ConductingEquipment").unwrap();
    let bar = &model.ds.entries[bar];
    assert_eq!(bar.type_name(), "BusbarSection");
    assert_eq!(bar.get_str("IdentifiedObject.name"), Some("TWO"));
}

#[test]
fn what_cgmes_cannot_say_is_kept() {
    let machine = format!("1 'GENROU' '3' {ROUND} /\n");
    let of = |more: &str| convert(&format!("{machine}{more}"));
    let sexs = "1 'SEXS' '3' 0.1 10 100 0.05 -4 5 /\n";
    let one = |more: &str, table: &str| {
        let model = of(more);
        assert_eq!(kept(&model), [(table, "1 3")], "{more}");
        let machine = machine_id(&model, "3");
        let mut records = model.source.records.iter();
        let record = records.find(|r| r.table == table).unwrap();
        assert_eq!(record.objects, [machine]);
        record.fields.clone()
    };
    // A washout without its lag, which the class's cannot be.
    let pss = "1 'IEEEST' '3' 1 0 0.01 0.0001 0 0 0.3 0.1 0 0 0 0 5 0 6 0.1 -0.1 0 0 /";
    let fields: HashMap<_, _> = one(&format!("{sexs}{pss}"), "IEEEST").into_iter().collect();
    assert_eq!(fields["A5"], Value::Number(0.3));
    // A model without a class, by the place of its parameters.
    let fields = one("1 'EXDC2' '3' 0.02 'B' /", "EXDC2");
    let expected = [
        ("1".to_string(), Value::Number(0.02)),
        ("2".to_string(), Value::Text("B".into())),
    ];
    assert_eq!(fields, expected);
    // Too few parameters, a gap among them, and a second shaft.
    one("1 'SEXS' '3' 0.1 10 100 0.05 -4 /", "SEXS");
    one("1 'SEXS' '3' 0.1,10,,0.05,-4,5 /", "SEXS");
    let shafts = "1 'IEEEG1' '3' 1 '2' 20 0.1 0 0.3 0.5 -0.4 1 0 0.3 1 0 0 0 0 0 0 0 0 0 0 /";
    one(shafts, "IEEEG1");
    // A stabilizer without its exciter, and a second exciter.
    one("1 'STAB2A' '3' 1 4 0.25 2 0.075 2.5 4.5 0.5 /", "STAB2A");
    one(&format!("{sexs}{sexs}"), "SEXS");

    // Neither the machine nor its controls.
    let model = of("7 'GENCLS' '1' 3 0 /\n7 'SEXS' '1' 0.1 10 100 0.05 -4 5 /");
    assert_eq!(kept(&model), [("GENCLS", "7 1"), ("SEXS", "7 1")]);
    // A classical machine has no field.
    let model = convert("1 'GENCLS' '3' 3 0 /\n1 'SEXS' '3' 0.1 10 100 0.05 -4 5 /");
    assert_eq!(kept(&model), [("SEXS", "1 3")]);
    // Another program's event.
    let model = of("Line 'Toggle' Line_1 1.0 /");
    assert_eq!(kept(&model), [("dyr", "2")]);
}

#[test]
fn the_other_profiles_stay_the_same() {
    let written = |model: Model| -> BTreeMap<String, String> {
        model.write().unwrap().files.into_iter().collect()
    };
    let alone = cimimport::read("t.raw", RAW.as_bytes(), &Options::default()).unwrap();
    let alone = written(alone);
    let with = written(convert(DYR));
    assert_eq!(with.len(), alone.len() + 1);
    for (name, text) in &alone {
        assert!(with[name] == *text, "{name}");
    }
    // Without a machine's model there is no profile for it.
    let none = convert("1 'EXDC2' '3' 1 /");
    assert!(!none.profiles.contains(&"DY"));
}

#[test]
fn sequence_and_dynamic_data_go_together() {
    let seq = "0 / IC\n1,'3',0,0.2,,,0,0.2,0,0.05\n0 / GENERATOR\n";
    let added = [("t.dyr", DYR.as_bytes()), ("t.seq", seq.as_bytes())];
    let read = |added: &[(&str, &[u8])]| {
        cimimport::read_with("t.raw", RAW.as_bytes(), added, &Options::default())
    };
    let model = read(&added).unwrap();
    assert!(model.notes[0].ends_with("t.seq") && model.notes[1].ends_with("t.dyr"));
    assert_eq!(model.profiles, ["EQ", "SSH", "TP", "SV", "SC", "DY"]);
    assert!(read(&[added[0], added[0]]).is_err());
    let e = read(&[("t.dyr", b"nothing here")])
        .err()
        .unwrap()
        .to_string();
    assert!(e.starts_with("t.dyr: not PSS/E dynamic data"), "{e}");

    let found = cimimport::beside("d/a.raw", |f| f == "d/a.seq" || f == "d/a.dyr");
    assert_eq!(found, ["d/a.seq", "d/a.dyr"]);
    let files = ["a.dyr", "a.raw", "a.seq"].map(String::from);
    let gathered = cimimport::gather(&files).unwrap();
    assert_eq!(
        gathered,
        [("a.raw".into(), vec!["a.dyr".into(), "a.seq".into()])]
    );
    let e = cimimport::gather(&files[..1]).unwrap_err().to_string();
    assert!(e.contains("dynamic data"), "{e}");
}
