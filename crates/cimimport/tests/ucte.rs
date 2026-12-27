//! UCTE-DEF files from benchmark-grids (OpenRAO's, in the `testdata/benchmark-grids/`
//! submodule) converted to CGMES: read back, validated, and checked against
//! the files and against pypowsybl's conversion of three of them to IIDM
//! (`powsybl-open-rao/converted/`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use cimimport::source::Value;
use cimimport::ucte::parse::{self, UcteFile};
use cimimport::{Converted, Options};
use cimmodel::{CimDataset, Element};

fn root() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/benchmark-grids/powsybl-open-rao");
    assert!(
        dir.is_dir(),
        "benchmark-grids is a submodule: git submodule update --init testdata/benchmark-grids"
    );
    dir
}

/// Every `.uct` file, sorted.
fn files() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut dirs = vec![root()];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|e| e == "uct") {
                found.push(p);
            }
        }
    }
    found.sort();
    found
}

/// OpenRAO's deliberately malformed file.
fn malformed(p: &Path) -> bool {
    p.ends_with("TestCase12Nodes_wrong.uct")
}

fn read(file: &str) -> Vec<u8> {
    std::fs::read(root().join(file)).unwrap()
}

fn parsed(file: &str) -> UcteFile {
    parse::parse(&read(file)).unwrap()
}

fn convert_with(file: &str, options: &Options) -> Converted {
    cimimport::ucte(file, &read(file), options).unwrap()
}

fn convert(file: &str) -> Converted {
    convert_with(file, &Options::default())
}

/// The files decoded, each on its own (as validation reads them) and merged.
fn decode(model: &Converted) -> (Vec<CimDataset>, CimDataset) {
    let files: Vec<CimDataset> = model
        .files
        .iter()
        .map(|(name, xml)| {
            CimDataset::decode_str(xml).unwrap_or_else(|e| panic!("{name} does not decode: {e}"))
        })
        .collect();
    let mut merged = CimDataset::new();
    for f in &files {
        merged.merge(f.clone());
    }
    (files, merged)
}

fn of_type<'a>(ds: &'a CimDataset, class: &str) -> Vec<&'a Element> {
    let mut out: Vec<_> = ds
        .entries
        .values()
        .filter(|e| e.type_name() == class)
        .collect();
    out.sort_by_key(|e| e.mrid().to_string());
    out
}

fn named<'a>(ds: &'a CimDataset, class: &str, name: &str) -> &'a Element {
    of_type(ds, class)
        .into_iter()
        .find(|e| e.get_str("IdentifiedObject.name") == Some(name))
        .unwrap_or_else(|| panic!("no {class} {name}"))
}

fn name_of(ds: &CimDataset, id: &str) -> String {
    ds.entries[id]
        .get_str("IdentifiedObject.name")
        .unwrap_or_default()
        .to_string()
}

/// The SHACL violations by rule, warnings and advisories left out.
fn violations(files: Vec<CimDataset>) -> HashMap<String, usize> {
    let cfg = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
    let mut by_rule = HashMap::new();
    for v in cimvalidation::validate_files(files, &cfg) {
        if v.severity.ends_with("Violation") {
            *by_rule.entry(v.rule_id.clone()).or_default() += 1;
        }
    }
    by_rule
}

/// What the value checks reject in what a file gives, kept on purpose, each
/// with the note that says so: a transformer without reactance
/// (`3nodes_pst.uct`), and a boundary point whose far side the file doesn't
/// name.
const KEPT: [(&str, &str); 3] = [
    ("PowerTransformerEnd.x-value", "kept as the file gives"),
    (
        "BoundaryPoint.toEndIsoCode-cardinality",
        "without the far side's country",
    ),
    (
        "BoundaryPoint.toEndNameTso-cardinality",
        "without the far side's country",
    ),
];

#[test]
fn every_file_converts_and_validates() {
    let mut count = 0;
    for path in files() {
        let name = path
            .strip_prefix(root())
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let bytes = std::fs::read(&path).unwrap();
        let result = cimimport::ucte(&name, &bytes, &Options::default());
        if malformed(&path) {
            let e = result.unwrap_err().to_string();
            assert!(e.contains("before any `##`"), "{name}: {e}");
            continue;
        }
        let model = result.unwrap_or_else(|e| panic!("{name}: {e}"));
        count += 1;
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let names: Vec<&str> = model.files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                format!("{stem}_EQ.xml"),
                format!("{stem}_SSH.xml"),
                format!("{stem}_TP.xml")
            ],
            "{name}: no SV, as UCTE holds no state"
        );
        let file = parse::parse(&bytes).unwrap();
        let (files, ds) = decode(&model);
        // One topological node per node, and one of its own at each end of
        // each branch out of operation.
        let out = file
            .lines
            .iter()
            .chain(&file.transformers)
            .filter(|b| b.out() && !b.coupler())
            .count();
        let x_ends = file
            .lines
            .iter()
            .filter(|l| l.out() && !l.coupler())
            .flat_map(|l| [&l.node1, &l.node2])
            .filter(|c| c.starts_with('X'))
            .count();
        assert_eq!(
            of_type(&ds, "TopologicalNode").len(),
            file.nodes.len() + 2 * out - x_ends,
            "{name}"
        );
        for (rule, n) in violations(files) {
            let Some((_, note)) = KEPT.iter().find(|(r, _)| rule.ends_with(r)) else {
                panic!("{name}: {n} × {rule}");
            };
            assert!(
                model.notes.iter().any(|m| m.contains(note)),
                "{name}: {rule} without a note: {:?}",
                model.notes
            );
        }
    }
    assert_eq!(count, 113);
}

#[test]
fn converting_twice_gives_the_same_files() {
    for file in [
        "files/cases/common/TestCase12Nodes.uct",
        "modules/data/crac/crac-io/crac-io-commons/src/test/resources/TestCase_severalVoltageLevels_Xnodes.uct",
    ] {
        let (a, b) = (convert(file), convert(file));
        assert_eq!(a.files, b.files, "{file}");
        assert_eq!(a.notes, b.notes, "{file}");
    }
}

const XNODES: &str = "modules/data/crac/crac-io/crac-io-commons/src/test/resources/TestCase_severalVoltageLevels_Xnodes.uct";

#[test]
fn every_record_becomes_its_objects() {
    let file = parsed(XNODES);
    let (_, ds) = decode(&convert(XNODES));
    let count = |c: &str| of_type(&ds, c).len();
    let xs = file.nodes.iter().filter(|n| n.is_x()).count();
    assert_eq!(xs, 8);
    assert_eq!(count("BusbarSection"), file.nodes.len() - xs);
    assert_eq!(count("BoundaryPoint"), xs);
    assert_eq!(count("ACLineSegment"), file.lines.len());
    assert_eq!(count("PowerTransformer"), file.transformers.len());
    assert_eq!(count("PowerTransformerEnd"), 2 * file.transformers.len());
    assert_eq!(count("PhaseTapChangerSymmetrical"), 1);
    // A breaker at each end of a line that doesn't reach an X-node, and at
    // the other end of one that does; two at each transformer.
    let x_ends = file
        .lines
        .iter()
        .flat_map(|l| [&l.node1, &l.node2])
        .filter(|c| c.starts_with('X'))
        .count();
    assert_eq!(
        count("Breaker"),
        2 * (file.lines.len() + file.transformers.len()) - x_ends
    );
    // Countries as subregions of one region, the file.
    assert_eq!(count("GeographicalRegion"), 1);
    let countries: BTreeSet<String> = of_type(&ds, "SubGeographicalRegion")
        .iter()
        .map(|e| e.get_str("IdentifiedObject.name").unwrap().to_string())
        .collect();
    assert_eq!(countries, ["BE", "DE", "FR", "NL"].map(String::from).into());
}

#[test]
fn values_go_across_as_the_file_gives_them() {
    let (_, ds) = decode(&convert("files/cases/common/TestCase12Nodes.uct"));
    // `BBE1AA1  BBE2AA1  1 0 0.0000 10.000 0.000000   5000`
    let line = named(&ds, "ACLineSegment", "BBE1AA1  BBE2AA1  1");
    assert_eq!(line.get_f64("ACLineSegment.r"), Some(0.0));
    assert_eq!(line.get_f64("ACLineSegment.x"), Some(10.0));
    assert_eq!(line.get_f64("ACLineSegment.bch"), Some(0.0));
    let amps: Vec<f64> = of_type(&ds, "CurrentLimit")
        .iter()
        .filter(|l| {
            let set = l.get_ref("OperationalLimit.OperationalLimitSet").unwrap();
            name_of(&ds, set).starts_with("BBE1AA1  BBE2AA1  1")
        })
        .map(|l| l.get_f64("CurrentLimit.value").unwrap())
        .collect();
    assert_eq!(amps, [5000.0, 5000.0], "a permanent limit at each end");
    // `BBE1AA1  BE1 0 2 400.00 2500.00 0.00000 -1500.0 0.00000 9000.00 -9000.0 …`:
    // generation in load sign, as the file writes it, a load, and the 400 kV
    // the node holds on its 380 kV class.
    let sm = named(&ds, "SynchronousMachine", "BBE1AA1");
    assert_eq!(sm.get_f64("RotatingMachine.p"), Some(-1500.0));
    let load = named(&ds, "EnergyConsumer", "BBE1AA1 load");
    assert_eq!(load.get_f64("EnergyConsumer.p"), Some(2500.0));
    let rc = &ds.entries[sm.get_ref("RegulatingCondEq.RegulatingControl").unwrap()];
    assert_eq!(rc.get_f64("RegulatingControl.targetValue"), Some(400.0));
    let unit = &ds.entries[sm.get_ref("RotatingMachine.GeneratingUnit").unwrap()];
    assert_eq!(unit.get_f64("GeneratingUnit.minOperatingP"), Some(-9000.0));
    assert_eq!(unit.get_f64("GeneratingUnit.maxOperatingP"), Some(9000.0));
    let bv = &ds.entries[named(&ds, "TopologicalNode", "BBE1AA1")
        .get_ref("TopologicalNode.BaseVoltage")
        .unwrap()];
    assert_eq!(bv.get_f64("BaseVoltage.nominalVoltage"), Some(380.0));
}

#[test]
fn the_slack_is_the_one_gridoxide_chooses() {
    // No node of type 3. The largest generation holding its voltage is
    // 3000 MW, at BBE2AA1 and at FFR3AA1: the smallest code first, BBE2AA1.
    let file = parsed("files/cases/common/TestCase12Nodes.uct");
    assert!(file.nodes.iter().all(|n| n.kind != 3));
    let largest = file
        .nodes
        .iter()
        .map(|n| -n.p_gen.unwrap_or(0.0))
        .fold(0.0, f64::max);
    let first = file
        .nodes
        .iter()
        .filter(|n| -n.p_gen.unwrap_or(0.0) == largest)
        .map(|n| n.code.trim_end().to_string())
        .min()
        .unwrap();
    let model = convert("files/cases/common/TestCase12Nodes.uct");
    let (_, ds) = decode(&model);
    let slack: Vec<String> = of_type(&ds, "SynchronousMachine")
        .iter()
        .filter(|m| m.get_str("SynchronousMachine.referencePriority") == Some("1"))
        .map(|m| m.get_str("IdentifiedObject.name").unwrap().to_string())
        .collect();
    assert_eq!(first, "BBE2AA1");
    assert_eq!(slack, std::slice::from_ref(&first));
    let pf: Vec<f64> = of_type(&ds, "GeneratingUnit")
        .iter()
        .map(|u| u.get_f64("GeneratingUnit.normalPF").unwrap())
        .collect();
    assert_eq!(pf.iter().filter(|&&f| f == 1.0).count(), 1);
    assert_eq!(pf.iter().filter(|&&f| f == 0.0).count(), pf.len() - 1);
    assert!(
        model.notes.iter().any(|n| n.contains(&first)),
        "{:?}",
        model.notes
    );
}

#[test]
fn couplers_are_retained_breakers() {
    let mut seen = 0;
    for path in files().into_iter().filter(|p| !malformed(p)) {
        let name = path
            .strip_prefix(root())
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let file = parsed(&name);
        let couplers: Vec<_> = file.lines.iter().filter(|l| l.coupler()).collect();
        if couplers.is_empty() {
            continue;
        }
        seen += 1;
        let (_, ds) = decode(&convert(&name));
        for c in couplers {
            let sw = named(&ds, "Breaker", c.id.trim_end());
            assert_eq!(sw.get_str("Switch.retained"), Some("true"), "{name}");
            let open = if c.status == 7 { "true" } else { "false" };
            assert_eq!(sw.get_str("Switch.open"), Some(open), "{name}: {}", c.id);
            // Between the two nodes' own topological nodes.
            let tns: BTreeSet<String> = of_type(&ds, "Terminal")
                .iter()
                .filter(|t| t.get_ref("Terminal.ConductingEquipment") == Some(sw.mrid()))
                .map(|t| name_of(&ds, t.get_ref("Terminal.TopologicalNode").unwrap()))
                .collect();
            let want: BTreeSet<String> = [&c.node1, &c.node2]
                .iter()
                .map(|c| c.trim_end().to_string())
                .collect();
            assert_eq!(tns, want, "{name}");
        }
    }
    assert!(seen > 10, "{seen} files with couplers");
}

#[test]
fn a_branch_out_of_operation_has_its_breakers_open() {
    let name = "files/cases/epic15/TestCase8Nodes_15_11_6_1.uct";
    let file = parsed(name);
    let (_, ds) = decode(&convert(name));
    let out: Vec<_> = file
        .lines
        .iter()
        .chain(&file.transformers)
        .filter(|b| b.out() && !b.coupler())
        .collect();
    assert!(!out.is_empty());
    for br in out {
        let id = br.id.trim_end();
        for side in [1, 2] {
            let breaker = named(
                &ds,
                "Breaker",
                &format!("{id} CB {}", [&br.node1, &br.node2][side - 1].trim_end()),
            );
            assert_eq!(breaker.get_str("Switch.open"), Some("true"), "{id}");
        }
    }
}

#[test]
fn without_breakers_the_branches_connect_to_the_nodes() {
    let options = Options {
        breakers: false,
        ..Options::default()
    };
    let name = "files/cases/common/TestCase12Nodes.uct";
    let file = parsed(name);
    let (_, ds) = decode(&convert_with(name, &options));
    let couplers = file.lines.iter().filter(|l| l.coupler()).count();
    assert_eq!(of_type(&ds, "Breaker").len(), couplers);
    assert_eq!(of_type(&ds, "TopologicalNode").len(), file.nodes.len());
}

#[test]
fn x_nodes_are_boundary_points() {
    let (_, ds) = decode(&convert(XNODES));
    let bp = |x: &str| {
        let bp = named(&ds, "BoundaryPoint", x);
        let iso = |side: &str| {
            bp.get_str(&format!("BoundaryPoint.{side}EndIsoCode"))
                .map(String::from)
        };
        (iso("from"), iso("to"))
    };
    // A tie line: `FFR3AA1  XBEFR11  1` and `XBEFR11  BBE2AA1  1`, in one
    // `Line` that holds the X-node.
    assert_eq!(bp("XBEFR11"), (Some("FR".into()), Some("BE".into())));
    let xnode = named(&ds, "ConnectivityNode", "XBEFR11");
    let line = xnode
        .get_ref("ConnectivityNode.ConnectivityNodeContainer")
        .unwrap();
    assert_eq!(ds.entries[line].type_name(), "Line");
    let held: BTreeSet<String> = of_type(&ds, "ACLineSegment")
        .iter()
        .filter(|s| s.get_ref("Equipment.EquipmentContainer") == Some(line))
        .map(|s| s.get_str("IdentifiedObject.name").unwrap().to_string())
        .collect();
    assert_eq!(
        held,
        ["FFR3AA1  XBEFR11  1", "XBEFR11  BBE2AA1  1"]
            .map(String::from)
            .into()
    );
    // A single line to `XBE2AL1`, whose 123 MW load is the flow to the
    // neighbour; its code names no second country.
    assert_eq!(bp("XBE2AL1"), (Some("BE".into()), None));
    let injection = named(&ds, "EquivalentInjection", "XBE2AL1 injection");
    assert_eq!(injection.get_f64("EquivalentInjection.p"), Some(123.0));
    // A tie line's X-node has one too, of 0.
    let tie = named(&ds, "EquivalentInjection", "XBEFR11 injection");
    assert_eq!(tie.get_f64("EquivalentInjection.p"), Some(0.0));
}

#[test]
fn x_nodes_share_their_mrids_across_files() {
    let bytes = read(XNODES);
    let options = Options::default();
    let a = cimimport::ucte("be.uct", &bytes, &options).unwrap();
    let b = cimimport::ucte("fr.uct", &bytes, &options).unwrap();
    let (_, a) = decode(&a);
    let (_, b) = decode(&b);
    let id = |ds: &CimDataset, class: &str, name: &str| named(ds, class, name).mrid().to_string();
    for class in ["ConnectivityNode", "TopologicalNode", "BoundaryPoint"] {
        assert_eq!(
            id(&a, class, "XBEFR11"),
            id(&b, class, "XBEFR11"),
            "{class}"
        );
    }
    assert_ne!(
        id(&a, "BusbarSection", "BBE2AA1"),
        id(&b, "BusbarSection", "BBE2AA1"),
        "a file's own objects are its own"
    );
}

// --- Against pypowsybl's conversion to IIDM ---

/// An element of an XIIDM file: its tag, its attributes, and the tags of the
/// elements around it, outermost first.
struct Tag {
    name: String,
    attrs: HashMap<String, String>,
    within: Vec<(String, HashMap<String, String>)>,
}

/// The elements of an XIIDM file, in order: enough XML for pypowsybl's
/// output, which writes one element per tag and escapes nothing we read.
fn xiidm(name: &str) -> Vec<Tag> {
    let text =
        std::fs::read_to_string(root().join("converted").join(format!("{name}.xiidm"))).unwrap();
    let mut out = Vec::new();
    let mut open: Vec<(String, HashMap<String, String>)> = Vec::new();
    for chunk in text.split('<').skip(1) {
        let body = chunk.split('>').next().unwrap();
        if body.starts_with('?') || body.starts_with('!') {
            continue;
        }
        if let Some(closing) = body.strip_prefix('/') {
            let closing = closing.trim();
            if let Some(i) = open.iter().rposition(|(n, _)| n == closing) {
                open.truncate(i);
            }
            continue;
        }
        let selfclosing = body.ends_with('/');
        let body = body.trim_end_matches('/');
        let name = body.split_whitespace().next().unwrap().to_string();
        let mut attrs = HashMap::new();
        let mut rest = &body[name.len()..];
        while let Some(eq) = rest.find("=\"") {
            let key = rest[..eq].trim().to_string();
            let after = &rest[eq + 2..];
            let end = after.find('"').unwrap();
            attrs.insert(key, after[..end].to_string());
            rest = &after[end + 1..];
        }
        out.push(Tag {
            name: name.clone(),
            attrs: attrs.clone(),
            within: open.clone(),
        });
        if !selfclosing {
            open.push((name, attrs));
        }
    }
    out
}

/// The source of each of pypowsybl's conversions.
const CONVERTED: [(&str, &str); 3] = [
    ("TestCase12Nodes", "files/cases/common/TestCase12Nodes.uct"),
    (
        "TestCase12NodesDifferentPstTap",
        "files/cases/epic13/TestCase12NodesDifferentPstTap.uct",
    ),
    ("TestCase_severalVoltageLevels_Xnodes", XNODES),
];

/// Substation → voltage level → buses, by name.
type Layout = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

#[test]
fn substations_and_voltage_levels_match_pypowsybl() {
    for (reference, source) in CONVERTED {
        let mut want: Layout = BTreeMap::new();
        for tag in xiidm(reference).iter().filter(|t| t.name == "iidm:bus") {
            let sub = tag
                .within
                .iter()
                .find(|(n, _)| n == "iidm:substation")
                .map(|(_, a)| a["id"].clone())
                .unwrap();
            let vl = tag
                .within
                .iter()
                .find(|(n, _)| n == "iidm:voltageLevel")
                .map(|(_, a)| a["id"].clone())
                .unwrap();
            want.entry(sub)
                .or_default()
                .entry(vl)
                .or_default()
                .insert(tag.attrs["id"].trim_end().to_string());
        }

        let (_, ds) = decode(&convert(source));
        let mut got: Layout = BTreeMap::new();
        for bbs in of_type(&ds, "BusbarSection") {
            let vl = &ds.entries[bbs.get_ref("Equipment.EquipmentContainer").unwrap()];
            let sub = vl.get_ref("VoltageLevel.Substation").unwrap();
            got.entry(name_of(&ds, sub))
                .or_default()
                .entry(vl.get_str("IdentifiedObject.name").unwrap().to_string())
                .or_default()
                .insert(bbs.get_str("IdentifiedObject.name").unwrap().to_string());
        }
        assert_eq!(got, want, "{reference}");
    }
}

#[test]
fn transformers_match_pypowsybl() {
    for (reference, source) in CONVERTED {
        let tags = xiidm(reference);
        let (_, ds) = decode(&convert(source));
        let mut checked = 0;
        for t in tags
            .iter()
            .filter(|t| t.name == "iidm:twoWindingsTransformer")
        {
            let a = &t.attrs;
            let f = |k: &str| a.get(k).map_or(0.0, |v| v.parse::<f64>().unwrap());
            let eq = named(&ds, "PowerTransformer", a["id"].trim_end());
            let ends: Vec<&Element> = of_type(&ds, "PowerTransformerEnd")
                .into_iter()
                .filter(|e| e.get_ref("PowerTransformerEnd.PowerTransformer") == Some(eq.mrid()))
                .collect();
            // IIDM's side 1 is UCTE's node 2 and its side 2 node 1, where r
            // and x are referred; each end's node by its terminal's.
            let node_of = |e: &Element| {
                let t = &ds.entries[e.get_ref("TransformerEnd.Terminal").unwrap()];
                let breaker_node = t.get_ref("Terminal.TopologicalNode").unwrap();
                name_of(&ds, breaker_node)
            };
            let side = |iidm_bus: &str| {
                ends.iter()
                    .copied()
                    .find(|e| node_of(e) == a[iidm_bus].trim_end())
                    .unwrap()
            };
            let (side1, side2) = (side("bus1"), side("bus2"));
            let u = |e: &Element| e.get_f64("PowerTransformerEnd.ratedU").unwrap();
            assert_eq!(u(side1), f("ratedU1"), "{reference} {}", a["id"]);
            assert_eq!(u(side2), f("ratedU2"), "{reference} {}", a["id"]);
            // The impedance, wherever it sits, referred to side 2's winding.
            let carrier = ends
                .iter()
                .copied()
                .find(|e| e.get_f64("PowerTransformerEnd.x").unwrap() != 0.0)
                .unwrap();
            let k = (u(side2) / u(carrier)).powi(2);
            for (attr, want) in [("r", f("r")), ("x", f("x")), ("b", f("b")), ("g", f("g"))] {
                let mut got = carrier
                    .get_f64(&format!("PowerTransformerEnd.{attr}"))
                    .unwrap();
                got = if matches!(attr, "r" | "x") {
                    got * k
                } else {
                    got / k
                };
                assert!(
                    (got - want).abs() <= 1e-9 * want.abs().max(1e-9),
                    "{reference} {} {attr}: {got} vs {want}",
                    a["id"]
                );
            }
            // End 1 is the higher winding.
            let end1 = ends
                .iter()
                .find(|e| e.get_str("TransformerEnd.endNumber") == Some("1"))
                .unwrap();
            assert!(
                ends.iter().all(|e| u(e) <= u(end1)),
                "{reference} {}",
                a["id"]
            );
            checked += 1;
        }
        assert!(checked > 0, "{reference}");
    }
}

#[test]
fn phase_shifter_steps_match_pypowsybl() {
    for (reference, source) in CONVERTED {
        let tags = xiidm(reference);
        let file = parsed(source);
        let (_, ds) = decode(&convert(source));
        let changer = tags
            .iter()
            .find(|t| t.name == "iidm:phaseTapChanger")
            .unwrap();
        let transformer = &changer.within.last().unwrap().1["id"];
        let alphas: Vec<f64> = tags
            .iter()
            .filter(|t| {
                t.name == "iidm:step"
                    && t.within
                        .last()
                        .is_some_and(|(n, _)| n == "iidm:phaseTapChanger")
                    && t.within
                        .iter()
                        .any(|(_, a)| a.get("id") == Some(transformer))
            })
            .map(|t| t.attrs["alpha"].parse().unwrap())
            .collect();
        let low: i32 = changer.attrs["lowTapPosition"].parse().unwrap();
        let position: f64 = changer.attrs["tapPosition"].parse().unwrap();

        let eq = named(&ds, "PowerTransformer", transformer.trim_end());
        let ptc = of_type(&ds, "PhaseTapChangerSymmetrical")
            .into_iter()
            .find(|p| {
                let end = &ds.entries[p.get_ref("PhaseTapChanger.TransformerEnd").unwrap()];
                end.get_ref("PowerTransformerEnd.PowerTransformer") == Some(eq.mrid())
            })
            .unwrap();
        let step = |k: &str| ptc.get_f64(k).unwrap();
        assert_eq!(step("TapChanger.lowStep"), f64::from(low), "{reference}");
        assert_eq!(
            step("TapChanger.highStep"),
            f64::from(low) + alphas.len() as f64 - 1.0,
            "{reference}"
        );
        assert_eq!(step("TapChanger.step"), position, "{reference}");
        let du = step("PhaseTapChangerNonLinear.voltageStepIncrement");
        let reg = file
            .regulations
            .iter()
            .find(|(id, _)| id == transformer)
            .unwrap()
            .1
            .angle
            .unwrap();
        assert_eq!(du, reg.du);
        // A symmetrical changer's angle at each step, 2·atan(step·δu/200), is
        // pypowsybl's α at that step with the sign turned: IIDM states the
        // shift of its side 1 (UCTE node 2) against side 2, CGMES the
        // changer's at its own end. Which sign a solver reads is gridoxide's
        // cross-check's to settle.
        for (k, alpha) in alphas.iter().enumerate() {
            let s = f64::from(low) + k as f64;
            let angle = (2.0 * (s * du / 200.0).atan()).to_degrees();
            assert!(
                (angle + alpha).abs() < 1e-9,
                "{reference} step {s}: {angle} vs {alpha}"
            );
        }
    }
}

/// Primary control and short-circuit data of a node, a regulation's target and
/// a block that is not read.
#[test]
fn what_is_left_out_is_kept() {
    let node = |code: &str, kind: u8, rest: &str| {
        format!(
            "{:<97}{rest}",
            format!(
                "{code:<9}{:<13} 0 {kind} 400.00 0.00000 0.00000 -100.00 0.00000",
                ""
            )
        )
    };
    let text = format!(
        "##C 2007.05.01\n##N\n##ZBE\n{}\n{}\n##T\n\
         BBE1AA11 BBE2AA11 1 0 400.0 400.0 1000. 0.5000 10.000 0.000000 0.000000 5000\n\
         ##R\nBBE1AA11 BBE2AA11 1  1.00 10   0 400.0\n##TT\nBBE1AA11 BBE2AA11 1 0 0 1\n",
        node("BBE1AA11", 3, " 5.00 100.000 2500.00 10.0000"),
        node("BBE2AA11", 0, ""),
    );
    let model = cimimport::ucte("x.uct", text.as_bytes(), &Options::default()).unwrap();
    let (_, ds) = decode(&model);
    let of = |table: &str| {
        let mut all = model.source.records.iter().filter(|r| r.table == table);
        let first = all
            .next()
            .unwrap_or_else(|| panic!("{table}: {:?}", model.source));
        assert!(all.next().is_none(), "{table}");
        first
    };
    let fields = |table: &str| -> Vec<(&str, f64)> {
        let fields = of(table).fields.iter();
        fields
            .map(|(name, v)| match v {
                Value::Number(v) => (name.as_str(), *v),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(
        fields("N"),
        [
            ("primary control static", 5.0),
            ("primary control power", 100.0),
            ("short-circuit power", 2500.0),
            ("X/R", 10.0)
        ]
    );
    assert_eq!(fields("R"), [("U", 400.0)]);
    for table in ["N", "R"] {
        for id in &of(table).objects {
            assert!(ds.entries.contains_key(id), "{table}: {id}");
        }
        assert!(!of(table).objects.is_empty(), "{table}");
    }
    assert!(!of("R").reversed);
    let line = Value::Text("BBE1AA11 BBE2AA11 1 0 0 1".into());
    assert_eq!(of("TT").fields, [("line".to_string(), line)]);

    // A regulation without steps does not keep the higher voltage at node 2.
    let text = text
        .replace("1 0 400.0 400.0", "1 0 220.0 400.0")
        .replace("  1.00 10   0 400.0", " 0.00  0   0 400.0");
    let model = cimimport::ucte("x.uct", text.as_bytes(), &Options::default()).unwrap();
    let mut regulations = (model.source.records.iter()).filter(|r| r.table == "R");
    assert!(regulations.all(|r| r.reversed), "{:?}", model.source);
}
