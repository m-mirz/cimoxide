//! PSS/E sequence data beside the power flow data they are of: a small case with
//! a value of each kind, worked out by hand.

use cimimport::psse::sequence;
use cimimport::{Model, Options};
use cimmodel::Element;

const RAW: &str = "0,100,33,0,0,50
T1
T2
1,'ONE',110,3,1,1,1,1.0,0
2,'TWO',110,1,1,1,1,1.0,0
3,'LOW',10,1,1,1,1,1.0,0
4,'HIGH',220,1,1,1,1,1.0,0
5,'THIRD',10,1,1,1,1,1.0,0
0 / BUS
2,'1',1,1,1,30,10
0 / LOAD
2,'F',1,0,10
0 / FIXED SHUNT
1,'1',50,10,99,-99,1.0,0,200,0,0.2,0,0,1,1,100,150,10
0 / GENERATOR
1,2,'1',0.01,0.1,0.02
1,2,'2',0.01,0.1,0.02
0 / BRANCH
2,3,0,'1',1,1,1
0.01,0.1,100
1
1
3,2,0,'2',1,1,1
0.01,0.1,100
1
1
4,2,5,'1',1,1,1
0,0.1,100,0,0.1,100,0,0.1,100
1
1
1
0 / TRANSFORMER
0 / AREA
0 / TWO-TERMINAL DC
0 / VSC DC
0 / IMPEDANCE CORRECTION
0 / MULTI-TERMINAL DC
0 / MULTI-SECTION LINE
0 / ZONE
0 / INTER-AREA TRANSFER
0 / OWNER
0 / FACTS
2,1,0,1,1.1,0.9,0,100,'',20,2,10
0 / SWITCHED SHUNT
Q
";

const SEQ: &str = "0 / IC
@! I, ID, ZRPOS, ZXPPDV, ZXPDV, ZXSDV, ZRNEG, ZXNEGDV, ZR0, ZX0DV, CZG, ZRG, ZXG
1,1,0.004,0.18,0.3,,0.02,0.22,0.01,0.08,3,1.5,2.5
9,1,,0.2,,,,,,999
0 / GENERATOR
2,1,,,,0.1,-0.2
0 / LOAD
1,2,1,0.03,0.3,0.01,0,0.001,0,0.001
2,1,2,0.03,0.4,0.01
0 / LINE
1,2,1,2,1,2,0.01,0.1,0,1,0,1
0 / MUTUAL
2,3,,'1',1,1,2,,,0.002,0.09
3,2,,'2',1,1,3,,,,0.08,,,,,,,,
4,2,5,'1',1,1,2,0,0.01,0,0.06,,,0,-0.005,,,0,0.07
0 / TRANSFORMER
2,4
0 / SWITCHED SHUNT
2,'F',0.5,5
0 / FIXED SHUNT
0 / INDUCTION MACHINE
";

fn convert(raw: &str, seq: &str) -> Model {
    let added = [("t.seq", seq.as_bytes())];
    cimimport::read_with("t.raw", raw.as_bytes(), &added, &Options::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

fn element<'a>(model: &'a Model, class: &str, description: &str) -> &'a Element {
    let of_class = model.ds.by_type[class]
        .iter()
        .map(|id| &model.ds.entries[id]);
    let mut found = of_class.filter(|e| {
        let text = e.get_str("IdentifiedObject.description");
        text == Some(description) || e.get_str("IdentifiedObject.name") == Some(description)
    });
    found
        .next()
        .unwrap_or_else(|| panic!("no {class} {description}"))
}

fn has(e: &Element, values: &[(&str, f64)]) {
    for (attr, expected) in values {
        let v = e.get_f64(&format!("{}.{attr}", e.type_name()));
        let v = v.unwrap_or_else(|| panic!("no {attr}"));
        assert!((v - expected).abs() < 1e-9, "{attr} is {v}, not {expected}");
    }
}

/// The ends of a transformer in their order: kind, `r0`, `x0`, in ohms.
fn ends(model: &Model, description: &str) -> Vec<(String, f64, f64)> {
    let of = element(model, "PowerTransformer", description).mrid();
    let ends = model.ds.by_type["PowerTransformerEnd"].iter();
    let mut ends: Vec<_> = (ends.map(|id| &model.ds.entries[id]))
        .filter(|e| e.get_ref("PowerTransformerEnd.PowerTransformer") == Some(of))
        .map(|e| {
            let kind = e.get_ref("PowerTransformerEnd.connectionKind").unwrap();
            let kind = kind.rsplit('.').next().unwrap().to_string();
            let earthed = e.get_bool("TransformerEnd.grounded").unwrap();
            assert_eq!(earthed, kind == "Yn", "{description}");
            let of = |attr: &str| e.get_f64(attr).unwrap();
            let [r, x] = ["r0", "x0"].map(|a| of(&format!("PowerTransformerEnd.{a}")));
            (of("TransformerEnd.endNumber") as i64, (kind, r, x))
        })
        .collect();
    ends.sort_by_key(|(n, _)| *n);
    ends.into_iter().map(|(_, end)| end).collect()
}

fn close(ends: &[(String, f64, f64)], expected: &[(&str, f64, f64)]) {
    assert_eq!(ends.len(), expected.len());
    for ((kind, r, x), (kind_, r_, x_)) in ends.iter().zip(expected) {
        assert_eq!(kind, kind_);
        assert!((r - r_).abs() < 1e-9 && (x - x_).abs() < 1e-9, "{ends:?}");
    }
}

#[test]
fn the_machines_are_those_of_the_sequence_data() {
    let model = convert(RAW, SEQ);
    assert_eq!(model.profiles, ["EQ", "SSH", "TP", "SV", "SC"]);
    // The reactances are per unit of the rating, which is MBASE here; `r` and what
    // the star point is earthed through are ohms.
    has(
        element(&model, "SynchronousMachine", "PSS/E machine 1 1"),
        &[
            ("r", 0.004 * 110.0 * 110.0 / 200.0),
            ("satDirectSubtransX", 0.18),
            ("satDirectTransX", 0.3),
            ("r2", 0.02),
            ("x2", 0.22),
            ("r0", 0.01),
            ("x0", 0.08),
            ("earthingStarPointR", 1.5),
            ("earthingStarPointX", 2.5),
        ],
    );
    let earthed = |seq: &str| {
        let model = convert(RAW, seq);
        let m = element(&model, "SynchronousMachine", "PSS/E machine 1 1");
        m.get_bool("SynchronousMachine.earthing")
    };
    assert_eq!(earthed(SEQ), Some(true));
    assert_eq!(earthed(&SEQ.replace("0.01,0.08,3", "0,999,3")), Some(false));
}

#[test]
fn lines_have_a_zero_sequence_and_a_coupling() {
    let model = convert(RAW, SEQ);
    let one = element(&model, "ACLineSegment", "PSS/E branch 1-2 1");
    // The two shunts at the ends, alike, are the line's.
    let zero = [("r0", 3.63), ("x0", 36.3), ("b0ch", 0.012 / 121.0)];
    has(one, &zero);
    let two = element(&model, "ACLineSegment", "PSS/E branch 1-2 2");
    has(two, &[("x0", 48.4)]);
    let mutual = &model.ds.entries[&model.ds.by_type["MutualCoupling"][0]];
    has(mutual, &[("r0", 1.21), ("x0", 12.1)]);
    // The second line is counted from bus 2, where the power flow data have its end.
    let at = |end: &str| {
        let id = mutual.get_ref(&format!("MutualCoupling.{end}_Terminal"));
        let terminal = &model.ds.entries[id.unwrap()];
        let of = terminal.get_ref("Terminal.ConductingEquipment").unwrap();
        let n = terminal.get_f64("ACDCTerminal.sequenceNumber").unwrap();
        (of.to_string(), n)
    };
    assert_eq!(at("First"), (one.mrid().to_string(), 1.0));
    assert_eq!(at("Second"), (two.mrid().to_string(), 2.0));
}

#[test]
fn windings_are_connected_by_their_code() {
    let model = convert(RAW, SEQ);
    // Code 2: to earth at winding 1, which is the 110 kV one.
    let first = ends(&model, "PSS/E transformer 2-3 1");
    close(&first, &[("Yn", 0.242, 10.89), ("D", 0.0, 0.0)]);
    // Code 3: at winding 2, which is that again.
    let second = ends(&model, "PSS/E transformer 3-2 2");
    close(&second, &[("Yn", 0.0, 9.68), ("D", 0.0, 0.0)]);
    let third = [("Yn", 0.0, 29.04), ("Yn", 0.0, -0.605), ("D", 0.0, 0.07)];
    close(&ends(&model, "PSS/E transformer 4-2-5 1"), &third);
    let earthing: Vec<f64> = (model.ds.by_type["PowerTransformerEnd"].iter())
        .filter_map(|id| model.ds.entries[id].get_f64("TransformerEnd.xground"))
        .filter(|&x| x != 0.0)
        .collect();
    assert_eq!(earthing, [4.84]);

    // One that is not read leaves the windings as they are without the data.
    let model = convert(RAW, &SEQ.replace("'1',1,1,2,,,0.002", "'1',1,1,12,,,0.002"));
    let of = element(&model, "PowerTransformer", "PSS/E transformer 2-3 1");
    let record = model
        .source
        .records
        .iter()
        .find(|r| r.table == "seqtransformer");
    assert_eq!(record.unwrap().objects, [of.mrid()]);
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.contains("connection code is not converted"))
    );
}

#[test]
fn shunts_have_their_susceptance_of_a_step() {
    let model = convert(RAW, SEQ);
    let kv2 = 110.0 * 110.0;
    let fixed = element(&model, "LinearShuntCompensator", "TWO shunt F");
    has(
        fixed,
        &[("g0PerSection", 0.5 / kv2), ("b0PerSection", 5.0 / kv2)],
    );
    let switched = element(&model, "LinearShuntCompensator", "TWO switched shunt 1");
    has(switched, &[("b0PerSection", 4.0 / kv2)]);
}

#[test]
fn what_has_no_place_is_kept() {
    let model = convert(RAW, SEQ);
    let kept: Vec<(&str, &str)> = (model.source.records.iter())
        .map(|r| (r.table.as_str(), r.key.as_str()))
        .filter(|(table, _)| table.starts_with("seq"))
        .collect();
    assert_eq!(kept, [("seqmachine", "9 1"), ("seqload", "2 1")]);
    assert!(
        model.notes[0].contains("those of t.seq"),
        "{}",
        model.notes[0]
    );
}

/// The power flow data give the same objects with and without them, so that what
/// was made for the one still fits the other.
#[test]
fn the_objects_stay_the_same() {
    let alone = cimimport::read("t.raw", RAW.as_bytes(), &Options::default()).unwrap();
    let with = convert(RAW, SEQ);
    let missing: Vec<&String> = (alone.ds.entries.keys())
        .filter(|id| !with.ds.entries.contains_key(*id))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
    let more = with.ds.entries.len() - alone.ds.entries.len();
    assert_eq!(more, 1, "the mutual impedance");
}

#[test]
fn version_35_names_its_switched_shunts() {
    let settings = "0, 35,/, IC, REV\nMOV , ITERATIONS = 20\n0 / SYSTEM-WIDE\n";
    let text = SEQ
        .replace("0 / IC\n", settings)
        .replace("\n2,4\n", "\n2,'1',4\n");
    let new = sequence::parse(text.as_bytes(), 33).unwrap();
    let old = sequence::parse(SEQ.as_bytes(), 33).unwrap();
    assert_eq!(new.switched_shunts[0].values, [4.0]);
    assert_eq!(new.switched_shunts[0].id, old.switched_shunts[0].id);
    assert_eq!(new.machines, old.machines);
}

#[test]
fn files_are_put_together_by_name_or_as_the_only_ones() {
    let gather = |files: &[&str]| {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        cimimport::gather(&files).map_err(|e| e.to_string())
    };
    let of = |file: &str, added: &[&str]| {
        (
            file.to_string(),
            added.iter().map(|a| a.to_string()).collect(),
        )
    };
    let found = gather(&["b.seq", "a.raw", "b.RAW", "c.m"]).unwrap();
    assert_eq!(
        found,
        [of("a.raw", &[]), of("b.RAW", &["b.seq"]), of("c.m", &[])]
    );
    let found = gather(&["grid.raw", "faults.seq", "c.m"]).unwrap();
    assert_eq!(found, [of("grid.raw", &["faults.seq"]), of("c.m", &[])]);
    assert!(
        gather(&["a.raw", "b.raw", "c.seq"])
            .unwrap_err()
            .contains("c.seq")
    );
    assert!(gather(&["c.seq", "c.m"]).unwrap_err().contains("c.seq"));

    assert_eq!(
        cimimport::beside("d/a.raw", |f| f == "d/a.SEQ"),
        ["d/a.SEQ"]
    );
    assert!(cimimport::beside("d/a.m", |_| true).is_empty());
}

#[test]
fn files_that_are_none_are_refused() {
    let refused = |seq: &str| {
        let added = [("t.seq", seq.as_bytes())];
        match cimimport::read_with("t.raw", RAW.as_bytes(), &added, &Options::default()) {
            Ok(_) => panic!("converted"),
            Err(e) => e.to_string(),
        }
    };
    // Its author's program puts a type and a count between the two.
    let other = SEQ.replace("1,1,0.004", "1,1,1,2,0.004");
    assert!(
        refused(&other).contains("of another program"),
        "{}",
        refused(&other)
    );
    assert!(refused("1,33 / adds").contains("IC is not 0"));
    assert!(refused("").starts_with("t.seq: not PSS/E sequence data"));
    let both = [("a.seq", SEQ.as_bytes()), ("b.seq", SEQ.as_bytes())];
    assert!(cimimport::read_with("t.raw", RAW.as_bytes(), &both, &Options::default()).is_err());
    let one = &both[..1];
    assert!(cimimport::read_with("t.dgs", b"", one, &Options::default()).is_err());
}
