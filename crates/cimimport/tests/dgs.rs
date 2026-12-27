//! A DGS file made up for these tests, converted to CGMES: every value here is
//! computed by hand from the types and elements below.

mod objects;

use cimimport::source::Value;
use cimimport::{Converted, DgsError, Options};
use cimmodel::{CimDataset, Element};

/// Two stations of a 110 kV line, the second with a transformer to 20 kV, and
/// a DC link. `B1` has a cubicle with a breaker that is open to the shunt.
const GRID: &str = r#"$$General;ID(a:40);Descr(a:40);Val(a:40)
1;Version;5.0
$$ElmNet;ID(a:40);loc_name(a:40);fold_id(p);frnom(r)
2;Net;;50
$$ElmSubstat;ID(a:40);loc_name(a:40);fold_id(p);GPSlat(r);GPSlon(r)
3;West;2;50,5;8,25
4;East;2;0;0
$$ElmTerm;ID(a:40);loc_name(a:40);fold_id(p);iUsage(i);uknom(r);systype(i);outserv(i);m:u(r);m:phiu(r)
10;B1;3;0;110;0;0;1,02;0
11;B2;4;0;110;0;0;1;-1
12;B3;4;0;20;0;0;0,99;-152
13;J1;3;1;110;0;0;1,02;0
14;DC1;2;0;320;1;0;1;0
15;DC2;2;0;320;1;0;1;0
$$StaCubic;ID(a:40);loc_name(a:40);fold_id(p);obj_bus(i);obj_id(p)
20;C1;10;0;30
21;C2;11;1;30
22;C3;11;0;31
23;C4;12;1;31
24;C5;10;0;32
25;C6;12;0;33
26;C7;10;0;34
27;C8;10;1;35
28;C9;13;0;35
29;C10;10;0;
40;D1;13;0;36
41;D2;14;1;36
42;D3;11;0;37
43;D4;15;1;37
44;D5;14;0;38
45;D6;15;1;38
46;C11;12;0;39
$$StaSwitch;ID(a:40);loc_name(a:40);fold_id(p);on_off(i);aUsage(a:4)
50;Switch;26;0;cbk
51;Switch;20;1;dct
$$ElmLne;ID(a:40);loc_name(a:40);fold_id(p);typ_id(p);dline(r);fline(r);nlnum(i);outserv(i);GPScoords:SIZEROW(i);GPScoords:SIZECOL(i);GPScoords:0:0(r);GPScoords:0:1(r);GPScoords:1:0(r);GPScoords:1:1(r)
30;L1;2;60;10;0,5;2;0;2;2;50,5;8,25;50,6;8,5
38;DCL;2;65;100;1;1;0;0;0;;;;
$$TypLne;ID(a:40);loc_name(a:40);sline(r);rline(r);xline(r);cline(r);rline0(r);xline0(r);cline0(r);rtemp(r)
60;AC;0,6;0,1;0,4;0,01;0,3;1,2;0,005;70
65;DC;1;0,02;0;0;0;0;0;80
$$ElmTr2;ID(a:40);loc_name(a:40);fold_id(p);typ_id(p);ntnum(i);nntap(i);outserv(i);ntrcn(i);imldc(a:3);t2ldc(i);usetp(r);usp_low(r);usp_up(r)
31;T1;4;61;1;2;0;1;V;1;1;0,98;1,02
$$TypTr2;ID(a:40);loc_name(a:40);strn(r);utrn_h(r);utrn_l(r);uktr(r);pcutr(r);curmg(r);pfe(r);tr2cn_h(a:2);tr2cn_l(a:2);nt2ag(r);tap_side(i);dutap(r);phitr(r);nntap0(i);ntpmn(i);ntpmx(i);uk0tr(r);ur0tr(r)
61;TT;40;110;20;10;240;0,5;40;YN;D;5;0;1,5;0;0;-9;9;9;0
$$ElmSym;ID(a:40);loc_name(a:40);fold_id(p);typ_id(p);ngnum(i);i_mot(i);pgini(r);qgini(r);usetp(r);q_min(r);q_max(r);av_mode(a:10);ip_ctrl(i);outserv(i);cCategory(a:40);m:P:bus1(r);m:Q:bus1(r)
32;G1;3;62;2;0;25;5;1,02;-0,4;0,6;constv;1;0;Hydro;48;7
$$TypSym;ID(a:40);loc_name(a:40);sgn(r);ugn(r);cosn(r);xdsss(r);rstr(r);xdsat(r);nslty(i)
62;TG;50;110;0,8;0,2;0,01;1,8;1
$$ElmLod;ID(a:40);loc_name(a:40);fold_id(p);typ_id(p);mode_inp(a:3);plini(r);qlini(r);slini(r);coslini(r);pf_recap(i);scale0(r);outserv(i)
33;D1;4;63;PC;16;0;99;0,8;0;0,5;0
39;D2;4;;DEF;3;1;0;0;0;1;1
$$TypLod;ID(a:40);loc_name(a:40);aP(r);bP(r);kpu0(r);kpu1(r);kpu(r);aQ(r);bQ(r);kqu0(r);kqu1(r);kqu(r)
63;ZIP;0,2;0,3;0;1;2;0;0;0;1;2
$$ElmShnt;ID(a:40);loc_name(a:40);fold_id(p);shtype(i);ushnm(r);qcapn(r);bcap(r);ncapx(i);ncapa(i);outserv(i)
34;S1;3;2;110;12,1;1000;3;2;0
$$ElmCoup;ID(a:40);loc_name(a:40);fold_id(p);on_off(i);aUsage(a:4)
35;K1;3;1;cbk
$$ElmVscmono;ID(a:40);loc_name(a:40);fold_id(p);i_acdc(i);psetp(r);qsetp(r);usetp(r);usetpdc(r);Unomdc(r);Pnold(r);P_max(r)
36;V1;3;3;0;5;1;1,01;320;1000;100
37;V2;4;5;30;-4;1;1;320;2000;100
$$ElmRelay;ID(a:40);loc_name(a:40);fold_id(p)
70;R1;20
$$IntGrfnet;ID(a:40);loc_name(a:40);fold_id(p)
80;Page;2
$$IntGrf;ID(a:40);loc_name(a:40);fold_id(p);iVis(i);rCenterX(r);rCenterY(r);sSymNam(a:40);pDataObj(p);iRot(i);rSizeX(r);rSizeY(r)
81;g1;80;1;50;100;TermStrip;10;0;2;1
82;g2;80;1;50;60;d_lin;30;0;1;1
83;g3;80;1;50;20;PointTerm;11;0;1;1
84;g4;80;0;0;0;d_load;33;0;1;1
$$IntGrfcon;ID(a:40);loc_name(a:40);fold_id(p);iDatConNr(i);rX:SIZEROW(i);rX:0(r);rX:1(r);rX:2(r);rY:SIZEROW(i);rY:0(r);rY:1(r);rY:2(r)
90;c1;82;0;3;50;40;40;3;60;60;100
91;c2;82;1;2;50;50;;2;60;20;
"#;

fn convert(text: &str) -> (Converted, CimDataset) {
    let model = cimimport::dgs("dir/grid.dgs", text.as_bytes(), &Options::default()).unwrap();
    let mut merged = CimDataset::new();
    for (name, xml) in &model.files {
        let file = CimDataset::decode_str(xml);
        merged.merge(file.unwrap_or_else(|e| panic!("{name} does not decode: {e}")));
    }
    (model, merged)
}

fn named<'a>(ds: &'a CimDataset, class: &str, name: &str) -> &'a Element {
    let mut found = ds.entries.values().filter(|e| {
        e.type_name() == class && e.get_str("IdentifiedObject.name").unwrap_or_default() == name
    });
    let one = found.next();
    one.unwrap_or_else(|| panic!("no {class} {name}"))
}

/// The objects of `class` that refer to `to` by `attr`.
fn at<'a>(ds: &'a CimDataset, class: &str, attr: &str, to: &str) -> Vec<&'a Element> {
    let all = ds.entries.values();
    let mut found: Vec<&Element> = all
        .filter(|e| e.type_name() == class && e.get_ref(attr) == Some(to))
        .collect();
    let order = ["ACDCTerminal", "DiagramObjectPoint", "PositionPoint"];
    found.sort_by_key(|e| {
        let of = |c: &str| e.get_f64(&format!("{c}.sequenceNumber"));
        order.iter().find_map(|c| of(c)).unwrap_or(0.0) as i64
    });
    found
}

fn id(e: &Element) -> String {
    e.mrid().to_string()
}

#[track_caller]
fn is(e: &Element, attr: &str, value: f64) {
    let found = e.get_f64(attr).unwrap_or_else(|| panic!("no {attr}"));
    assert!((found - value).abs() < 1e-6, "{attr}: {found}, not {value}");
}

#[track_caller]
fn says(e: &Element, attr: &str, value: &str) {
    let found = e.get_ref(attr).or(e.get_str(attr)).unwrap_or_default();
    assert!(found.ends_with(value), "{attr}: {found}, not {value}");
}

/// The SV's P and Q of an equipment's first terminal.
fn flow(ds: &CimDataset, equipment: &Element) -> Option<[f64; 2]> {
    let t = at(
        ds,
        "Terminal",
        "Terminal.ConductingEquipment",
        &id(equipment),
    );
    let flows = at(ds, "SvPowerFlow", "SvPowerFlow.Terminal", &id(t[0]));
    let f = flows.first()?;
    Some(["p", "q"].map(|a| f.get_f64(&format!("SvPowerFlow.{a}")).unwrap()))
}

#[test]
fn a_file_has_the_profiles_it_has_data_for() {
    let (model, _) = convert(GRID);
    let names: Vec<&str> = model.files.iter().map(|(n, _)| n.as_str()).collect();
    let codes = ["EQ", "SSH", "TP", "SV", "SC", "GL", "DL"];
    assert_eq!(names, codes.map(|c| format!("grid_{c}.xml")));
    // Again gives the same.
    assert_eq!(model.files, convert(GRID).0.files);

    let bare = "$$ElmTerm;ID(a:40);loc_name(a:40);uknom(r)\n1;A;10\n";
    let (model, _) = convert(bare);
    assert_eq!(model.files.len(), 3);
}

#[test]
fn files_without_a_grid_are_refused() {
    let of = |text: &str| cimimport::dgs("a.dgs", text.as_bytes(), &Options::default());
    assert!(matches!(of("mpc.bus = 1;"), Err(DgsError::NotDgs)));
    let empty = of("$$ElmNet;ID(a:40)\n1\n");
    assert!(matches!(empty, Err(DgsError::Unsupported(_))));
}

#[test]
fn switches_join_and_part_nodes() {
    let (_, ds) = convert(GRID);
    let tn = |name: &str| {
        let node = named(&ds, "ConnectivityNode", name);
        node.get_ref("ConnectivityNode.TopologicalNode").unwrap()
    };
    // The coupler is closed, the line's disconnector too, the shunt's breaker open.
    assert_eq!(tn("B1"), tn("J1"));
    assert_eq!(tn("B1"), tn("B1 C1"));
    assert_ne!(tn("B1"), tn("B1 C7"));
    says(named(&ds, "Breaker", "K1"), "Switch.open", "false");
    says(named(&ds, "Breaker", "B1 C7 Switch"), "Switch.open", "true");
    named(&ds, "Disconnector", "B1 C1 Switch");
    // The transformer is in the station both its voltages are in.
    let t1 = named(&ds, "PowerTransformer", "T1");
    let east = id(named(&ds, "Substation", "East"));
    says(t1, "Equipment.EquipmentContainer", &east);
    let level = named(&ds, "VoltageLevel", "East 20 kV");
    says(level, "VoltageLevel.Substation", &east);
}

#[test]
fn a_line_has_its_types_values_times_its_length() {
    let (_, ds) = convert(GRID);
    let line = named(&ds, "ACLineSegment", "L1");
    // 10 km, two circuits.
    is(line, "ACLineSegment.r", 0.5);
    is(line, "ACLineSegment.x", 2.0);
    let omega = 100.0 * std::f64::consts::PI;
    is(line, "ACLineSegment.bch", omega * 0.01e-6 * 20.0);
    is(line, "Conductor.length", 10.0);
    is(line, "ACLineSegment.x0", 6.0);
    is(line, "ACLineSegment.shortCircuitEndTemperature", 70.0);
    // 0.6 kA, derated by half.
    let limit = ds.entries.values().find(|e| {
        e.type_name() == "CurrentLimit" && e.get_f64("CurrentLimit.normalValue") == Some(600.0)
    });
    assert!(limit.is_some());
}

#[test]
fn a_transformers_tap_keeps_its_impedance_behind_it() {
    let (_, ds) = convert(GRID);
    let t1 = named(&ds, "PowerTransformer", "T1");
    let ends = at(
        &ds,
        "PowerTransformerEnd",
        "PowerTransformerEnd.PowerTransformer",
        &id(t1),
    );
    let high = ends
        .iter()
        .find(|e| e.get_f64("TransformerEnd.endNumber") == Some(1.0))
        .unwrap();
    let low = ends.iter().find(|e| e.mrid() != high.mrid()).unwrap();
    // 10 % and 240 kW of 40 MVA at 110 kV: the values of the neutral step.
    let base = 110.0 * 110.0 / 40.0;
    let r: f64 = 0.006;
    is(high, "PowerTransformerEnd.r", r * base);
    is(high, "PowerTransformerEnd.x", (0.01 - r * r).sqrt() * base);
    is(high, "PowerTransformerEnd.g", 0.001 / base);
    is(low, "PowerTransformerEnd.x", 0.0);
    says(high, "PowerTransformerEnd.connectionKind", ".Yn");
    says(low, "PowerTransformerEnd.connectionKind", ".D");
    is(low, "PowerTransformerEnd.phaseAngleClock", 5.0);
    is(high, "PowerTransformerEnd.x0", 0.09 * base);

    // Two steps of 1.5 % up: the ohms seen from the terminal are 1.03² those.
    let changer = ds
        .entries
        .values()
        .find(|e| e.type_name() == "RatioTapChanger")
        .unwrap();
    is(changer, "TapChanger.step", 2.0);
    is(changer, "RatioTapChanger.stepVoltageIncrement", 1.5);
    let table = changer
        .get_ref("RatioTapChanger.RatioTapChangerTable")
        .unwrap();
    let points = at(
        &ds,
        "RatioTapChangerTablePoint",
        "RatioTapChangerTablePoint.RatioTapChangerTable",
        table,
    );
    assert_eq!(points.len(), 19);
    let now = points
        .iter()
        .find(|p| p.get_f64("TapChangerTablePoint.step") == Some(2.0))
        .unwrap();
    is(now, "TapChangerTablePoint.ratio", 1.03);
    is(now, "TapChangerTablePoint.x", 6.09);

    // It holds the 20 kV side between 0.98 and 1.02.
    let control = changer.get_ref("TapChanger.TapChangerControl").unwrap();
    let control = &ds.entries[control];
    is(control, "RegulatingControl.targetValue", 20.0);
    is(control, "RegulatingControl.targetDeadband", 0.8);
}

#[test]
fn a_tap_changer_at_its_neutral_step_needs_no_table() {
    let (_, ds) = convert(&GRID.replace("31;T1;4;61;1;2;", "31;T1;4;61;1;0;"));
    let tables = |e: &&Element| e.type_name() == "RatioTapChangerTable";
    assert_eq!(ds.entries.values().filter(tables).count(), 0);
}

#[test]
fn a_step_across_the_voltage_shifts_the_phase() {
    let (_, ds) = convert(&GRID.replace(";0;1,5;0;0;-9;9;", ";0;1,5;90;0;-9;9;"));
    let point = ds.entries.values().find(|e| {
        e.type_name() == "PhaseTapChangerTablePoint"
            && e.get_f64("TapChangerTablePoint.step") == Some(2.0)
    });
    let point = point.unwrap();
    is(point, "TapChangerTablePoint.ratio", 1f64.hypot(0.03));
    let angle = 0.03f64.atan().to_degrees();
    is(point, "PhaseTapChangerTablePoint.angle", angle);
}

#[test]
fn machines_and_loads_take_what_they_are_set_to() {
    let (_, ds) = convert(GRID);
    // Two machines of 25 MW each.
    let g1 = named(&ds, "SynchronousMachine", "G1");
    is(g1, "RotatingMachine.p", -50.0);
    is(g1, "RotatingMachine.ratedS", 100.0);
    is(g1, "SynchronousMachine.minQ", -40.0);
    is(g1, "SynchronousMachine.maxQ", 60.0);
    is(g1, "SynchronousMachine.referencePriority", 1.0);
    is(g1, "SynchronousMachine.satDirectSubtransX", 0.2);
    is(g1, "SynchronousMachine.r", 0.01 * 110.0 * 110.0 / 100.0);
    let control = g1.get_ref("RegulatingCondEq.RegulatingControl").unwrap();
    is(&ds.entries[control], "RegulatingControl.targetValue", 112.2);
    let unit = named(&ds, "HydroGeneratingUnit", "G1");
    says(
        unit,
        "HydroGeneratingUnit.energyConversionCapability",
        "HydroEnergyConversionKind.generator",
    );
    assert_eq!(flow(&ds, g1), Some([-48.0, -7.0]));

    // 16 MW at a power factor of 0.8, half of it; the apparent power is stale.
    let d1 = named(&ds, "EnergyConsumer", "D1");
    is(d1, "EnergyConsumer.p", 8.0);
    is(d1, "EnergyConsumer.q", 6.0);
    let response = &ds.entries[d1.get_ref("EnergyConsumer.LoadResponse").unwrap()];
    for (attr, share) in [
        ("pConstantPower", 0.2),
        ("pConstantCurrent", 0.3),
        ("pConstantImpedance", 0.5),
        ("qConstantImpedance", 1.0),
    ] {
        is(
            response,
            &format!("LoadResponseCharacteristic.{attr}"),
            share,
        );
    }

    let d2 = named(&ds, "EnergyConsumer", "D2");
    let t = at(&ds, "Terminal", "Terminal.ConductingEquipment", &id(d2));
    says(t[0], "ACDCTerminal.connected", "false");
    assert_eq!(flow(&ds, d2), Some([0.0, 0.0]));

    let s1 = named(&ds, "LinearShuntCompensator", "S1");
    is(s1, "LinearShuntCompensator.bPerSection", 0.001);
    is(s1, "ShuntCompensator.maximumSections", 3.0);
    is(s1, "ShuntCompensator.sections", 2.0);
}

#[test]
fn converters_feed_a_dc_grid() {
    let (_, ds) = convert(GRID);
    // One gives 30 MW to the AC grid, and the other brings them and both losses.
    let v2 = named(&ds, "VsConverter", "V2");
    is(v2, "ACDCConverter.p", -30.0);
    is(v2, "ACDCConverter.q", 4.0);
    is(v2, "ACDCConverter.idleLoss", 2.0);
    says(v2, "VsConverter.pPccControl", ".pPcc");
    says(v2, "VsConverter.qPccControl", ".reactivePcc");
    let v1 = named(&ds, "VsConverter", "V1");
    is(v1, "ACDCConverter.p", 33.0);
    is(v1, "ACDCConverter.targetUdc", 323.2);
    says(v1, "VsConverter.pPccControl", ".udc");
    // One DC side each: the other is its ground.
    let ground = |e: &&Element| e.type_name() == "DCGround";
    assert_eq!(ds.entries.values().filter(ground).count(), 2);
    let line = named(&ds, "DCLineSegment", "DCL");
    is(line, "DCLineSegment.resistance", 2.0);
}

#[test]
fn a_converters_result_counts_what_it_gives() {
    let head = "P_max(r)\n36;V1;3;3;0;5;1;1,01;320;1000;100\n37;V2;4;5;30;-4;1;1;320;2000;100";
    let results = "P_max(r);m:P:busac(r);m:Q:busac(r)\n36;V1;3;3;0;5;1;1,01;320;1000;100;-32,5;1\n\
                   37;V2;4;5;30;-4;1;1;320;2000;100;29,9;2";
    assert!(GRID.contains(head));
    let (_, ds) = convert(&GRID.replace(head, results));
    let v1 = named(&ds, "VsConverter", "V1");
    is(v1, "ACDCConverter.p", 32.5);
    assert_eq!(flow(&ds, v1), Some([32.5, -1.0]));
}

#[test]
fn the_state_leaves_out_vector_groups() {
    let (_, ds) = convert(GRID);
    let voltage = |name: &str| {
        let tn = named(&ds, "TopologicalNode", name);
        at(&ds, "SvVoltage", "SvVoltage.TopologicalNode", &id(tn))[0]
    };
    is(voltage("B2"), "SvVoltage.v", 110.0);
    is(voltage("B2"), "SvVoltage.angle", -1.0);
    is(voltage("B3"), "SvVoltage.v", 19.8);
    // Five hours behind in the file.
    is(voltage("B3"), "SvVoltage.angle", -2.0);
}

#[test]
fn positions_are_longitude_and_latitude() {
    let (_, ds) = convert(GRID);
    let points = |e: &Element| -> Vec<[f64; 2]> {
        let place = "Location.PowerSystemResources";
        let of = at(&ds, "Location", place, &id(e));
        at(&ds, "PositionPoint", "PositionPoint.Location", &id(of[0]))
            .iter()
            .map(|p| ["x", "y"].map(|c| p.get_f64(&format!("PositionPoint.{c}Position")).unwrap()))
            .collect()
    };
    assert_eq!(points(named(&ds, "Substation", "West")), [[8.25, 50.5]]);
    let line = named(&ds, "ACLineSegment", "L1");
    assert_eq!(points(line), [[8.25, 50.5], [8.5, 50.6]]);
}

#[test]
fn a_diagram_has_busbars_as_lines_and_switches_beside_them() {
    let (_, ds) = convert(GRID);
    says(
        named(&ds, "Diagram", "Page"),
        "Diagram.orientation",
        ".positive",
    );
    let points = |of: &str| -> Vec<[f64; 2]> {
        let shown = "DiagramObject.IdentifiedObject";
        let object = at(&ds, "DiagramObject", shown, of);
        let points = "DiagramObjectPoint.DiagramObject";
        at(&ds, "DiagramObjectPoint", points, &id(object[0]))
            .iter()
            .map(|p| {
                ["x", "y"].map(|c| {
                    p.get_f64(&format!("DiagramObjectPoint.{c}Position"))
                        .unwrap()
                })
            })
            .collect()
    };
    let bar = points(&id(named(&ds, "ConnectivityNode", "B1")));
    assert_eq!(bar, [[23.75, 100.0], [76.25, 100.0]]);
    let switch = named(&ds, "Disconnector", "B1 C1 Switch");
    assert_eq!(points(&id(switch)), [[40.0, 98.0]]);
    let wires = at(&ds, "Terminal", "Terminal.ConductingEquipment", &id(switch));
    assert_eq!(points(&id(wires[0])), [[40.0, 98.0], [40.0, 100.0]]);
    assert_eq!(points(&id(wires[1])), [[40.0, 98.0], [40.0, 96.0]]);
    let line = points(&id(named(&ds, "ACLineSegment", "L1")));
    assert_eq!(
        line,
        [[40.0, 96.0], [40.0, 60.0], [50.0, 60.0], [50.0, 20.0]]
    );
    // An invisible symbol is not drawn.
    let load = id(named(&ds, "EnergyConsumer", "D1"));
    let shown = "DiagramObject.IdentifiedObject";
    assert!(at(&ds, "DiagramObject", shown, &load).is_empty());
}

#[test]
fn what_is_left_out_is_noted() {
    let (model, _) = convert(GRID);
    let has = |what: &str| model.notes.iter().any(|n| n.contains(what));
    assert!(
        has("1 cubicle(s) with nothing connected"),
        "{:?}",
        model.notes
    );
    assert!(has(
        "1 protection and measurement not converted: 1 ElmRelay"
    ));
}

/// The row of what was left out is there by the file's own column names, with
/// the object it became.
#[test]
fn the_rows_of_what_is_left_out_are_kept() {
    let (model, ds) = convert(&GRID.replace(";constv;1;0;Hydro", ";vdroop;1;0;Hydro"));
    assert!(model.notes.iter().any(|n| n.contains("voltage droop")));
    assert_eq!(model.source.format, "dgs");
    let of = |key: &str| model.source.records.iter().find(|r| r.key == key);
    let machine = of("32").unwrap();
    assert_eq!(machine.table, "ElmSym");
    assert_eq!(
        machine.objects,
        [named(&ds, "SynchronousMachine", "G1").mrid()]
    );
    let field = |name: &str| {
        let field = machine.fields.iter().find(|(n, _)| n == name);
        field.map(|(_, v)| v.clone())
    };
    assert_eq!(field("av_mode"), Some(Value::Text("vdroop".into())));
    assert_eq!(field("usetp"), Some(Value::Number(1.02)));
    // The cubicle that nothing is at.
    assert!(of("29").unwrap().objects.is_empty());
    assert!(of("30").is_none(), "nothing of the line is left out");
}

#[test]
fn the_objects_are_those_of_the_files() {
    objects::same("grid.dgs", GRID.as_bytes());
    objects::same("grid.dgs", battery().as_bytes());
}

/// [`GRID`] with a battery at `B1`.
fn battery() -> String {
    let grid = GRID.replace("29;C10;10;0;\n", "29;C10;10;0;48\n");
    grid + "$$ElmGenstat;ID(a:40);loc_name(a:40);fold_id(p);sgn(r);cosn(r);pgini(r);qgini(r);\
            cCategory(a:40);aCategory(a:40)\n48;Bat;3;10;1;4;1;Storage;stg\n"
}

#[test]
fn a_static_generator_refers_to_its_unit() {
    let (_, ds) = convert(&battery());
    let connection = named(&ds, "PowerElectronicsConnection", "Bat");
    let unit = connection.get_ref("PowerElectronicsConnection.PowerElectronicsUnit");
    assert_eq!(ds.entries[unit.unwrap()].type_name(), "BatteryUnit");
}

/// The phases, MW and Mvar of the parts in the PH.
fn parts(ds: &CimDataset, whole: &str) -> Vec<(String, f64, f64)> {
    let class = format!("{whole}Phase");
    let mut found: Vec<_> = ds
        .entries
        .values()
        .filter(|e| e.type_name() == class)
        .map(|e| {
            let phase = e.get_ref(&format!("{class}.phase")).unwrap();
            let num = |a: &str| e.get_f64(&format!("{class}.{a}")).unwrap();
            (phase.replace("SinglePhaseKind.", ""), num("p"), num("q"))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// [`GRID`] whose cubicle `C11`, of the load `D2`, connects `phases`.
fn at_phases(phases: &str) -> String {
    GRID.replace(
        "obj_bus(i);obj_id(p)\n",
        "obj_bus(i);obj_id(p);cPhInfo(a:8)\n",
    )
    .replace("46;C11;12;0;39", &format!("46;C11;12;0;39;{phases}"))
}

#[test]
fn a_load_at_one_phase_has_its_power_there() {
    for phases in ["b", "bN"] {
        let (model, ds) = convert(&at_phases(phases));
        assert_eq!(parts(&ds, "EnergyConsumer"), [("B".to_string(), 3.0, 1.0)]);
        let load = named(&ds, "EnergyConsumer", "D2");
        assert_eq!(load.get_f64("EnergyConsumer.p"), Some(3.0));
        assert!(
            !model
                .notes
                .iter()
                .any(|n| n.contains("one or two phases only"))
        );
    }
    // Between two phases, or from two to the neutral: the file's code is not read.
    let (model, ds) = convert(&at_phases("ab"));
    assert!(parts(&ds, "EnergyConsumer").is_empty());
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.contains("one or two phases only"))
    );
}

#[test]
fn a_static_generator_at_one_phase_gives_there() {
    let text = battery()
        .replace(
            "obj_bus(i);obj_id(p)\n",
            "obj_bus(i);obj_id(p);cPhInfo(a:8)\n",
        )
        .replace("29;C10;10;0;48", "29;C10;10;0;48;cN");
    let (_, ds) = convert(&text);
    let given = [("C".to_string(), -4.0, -1.0)];
    assert_eq!(parts(&ds, "PowerElectronicsConnection"), given);
}

#[test]
fn a_load_with_a_power_of_its_own_at_each_phase() {
    let text = GRID
        .replace("scale0(r);outserv(i)\n33;", "scale0(r);outserv(i);i_sym(i);plinir(r);qlinir(r);plinis(r);qlinis(r);plinit(r);qlinit(r)\n33;")
        .replace("39;D2;4;;DEF;3;1;0;0;0;1;1", "39;D2;4;;DEF;9;9;0;0;0;0,5;0;1;4;1;2;0;0;0");
    let (model, ds) = convert(&text);
    let given = [("A".to_string(), 2.0, 0.5), ("B".to_string(), 1.0, 0.0)];
    assert_eq!(parts(&ds, "EnergyConsumer"), given);
    let load = named(&ds, "EnergyConsumer", "D2");
    assert_eq!(
        load.get_f64("EnergyConsumer.p"),
        Some(3.0),
        "the sum of its phases"
    );
    assert_eq!(load.get_ref("EnergyConsumer.phaseConnection"), None);
    assert!(model.notes.iter().any(|n| n.contains("star or delta")));
}
