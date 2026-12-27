//! PSS/E files from benchmark-grids (`powsybl-psse/`, a submodule) converted to
//! CGMES: read back, validated, and checked against the voltages each file
//! stores and against the network powsybl makes of it.

use std::collections::{BTreeMap, HashMap};
use std::ops::{Add, Div, Mul, Neg, Sub};
use std::path::PathBuf;

use cimimport::psse::dc::dc_powers;
use cimimport::psse::map::normalise;
use cimimport::psse::parse::{self, Case};
use cimimport::source::Value;
use cimimport::{Converted, Options, PsseError, SourceRecord};
use cimmodel::{CimDataset, Element};

const FILES: [&str; 11] = [
    "IEEE_30_bus.raw",
    "illinois/literature-based/IEEE 39 bus.RAW",
    "illinois/literature-based/IEEE300Bus.raw",
    "illinois/synthetic/Illinois200.RAW",
    "IEEE_14_bus_completed_rev35.raw",
    "IEEE_14_bus_nodeBreaker_rev35.raw",
    "twoSubstations_rev35.raw",
    "ThreeMIB_T3W_phase.raw",
    "SwitchedShunt.raw",
    "remoteControl.raw",
    "IEEE_14_bus_rev35.rawx",
];

fn read(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/benchmark-grids/powsybl-psse")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; benchmark-grids is a submodule: git submodule update --init testdata/benchmark-grids",
            path.display()
        )
    })
}

fn convert(name: &str) -> Converted {
    cimimport::psse(name, &read(name), &Options::default())
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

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

fn int(e: &Element, attr: &str) -> i64 {
    e.get_f64(attr).unwrap() as i64
}

fn only<'a>(ds: &'a CimDataset, class: &str) -> &'a Element {
    let all = of_type(ds, class);
    assert_eq!(all.len(), 1, "{class}");
    all[0]
}

// --- Complex numbers and the network of a converted model ---

#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct C(f64, f64);

impl C {
    fn polar(r: f64, degrees: f64) -> Self {
        let a = degrees.to_radians();
        Self(r * a.cos(), r * a.sin())
    }
    fn conj(self) -> Self {
        Self(self.0, -self.1)
    }
    fn abs(self) -> f64 {
        self.0.hypot(self.1)
    }
}
impl Add for C {
    type Output = C;
    fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }
}
impl Sub for C {
    type Output = C;
    fn sub(self, o: C) -> C {
        C(self.0 - o.0, self.1 - o.1)
    }
}
impl Neg for C {
    type Output = C;
    fn neg(self) -> C {
        C(-self.0, -self.1)
    }
}
impl Mul for C {
    type Output = C;
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
}
impl Div for C {
    type Output = C;
    fn div(self, o: C) -> C {
        let d = o.0 * o.0 + o.1 * o.1;
        let n = self * o.conj();
        C(n.0 / d, n.1 / d)
    }
}

const ONE: C = C(1.0, 0.0);

/// Admittances in siemens between buses, by number. Multiplied with voltages in
/// kV they give MVA.
type Y = BTreeMap<(u64, u64), C>;

fn add(y: &mut Y, i: u64, j: u64, v: C) {
    let at = y.entry((i, j)).or_default();
    *at = *at + v;
}

/// Branches that meet at a star point, taken out: `legs` has each one's bus,
/// ratio (the voltage at the bus over the one behind the ratio), series
/// impedance, and shunts at its bus's side and at the star's.
fn star(y: &mut Y, legs: &[(u64, C, C, C, C)]) {
    let own: C = legs
        .iter()
        .fold(C::default(), |sum, l| sum + ONE / l.2 + l.4);
    for a in legs {
        let ya = ONE / a.2;
        add(y, a.0, a.0, (ya + a.3) / (a.1 * a.1.conj()));
        for b in legs {
            let yb = ONE / b.2;
            add(y, a.0, b.0, -(ya * yb / own) / (a.1.conj() * b.1));
        }
    }
}

/// The admittances of a converted model, from its CGMES alone, and the number
/// of each topological node's bus.
fn network(ds: &CimDataset) -> (Y, HashMap<String, u64>) {
    let get = |id: &str| &ds.entries[id];
    // The buses between converters and their transformers have none, and are
    // counted from a million.
    let mut others = 1_000_000..;
    let bus_of: HashMap<String, u64> = of_type(ds, "TopologicalNode")
        .into_iter()
        .map(|tn| {
            let n = tn
                .get_str("IdentifiedObject.description")
                .and_then(|d| d.strip_prefix("PSS/E bus "));
            let n = n.map_or_else(|| others.next().unwrap(), |n| n.parse().unwrap());
            (tn.mrid().to_string(), n)
        })
        .collect();
    let mut terminals: HashMap<&str, Vec<&Element>> = HashMap::new();
    for t in of_type(ds, "Terminal") {
        terminals
            .entry(t.get_ref("Terminal.ConductingEquipment").unwrap())
            .or_default()
            .push(t);
    }
    for t in terminals.values_mut() {
        t.sort_by_key(|t| int(t, "ACDCTerminal.sequenceNumber"));
    }
    // The bus of a terminal; none where a breaker is open.
    let bus = |t: &Element| {
        (t.get_bool("ACDCTerminal.connected") == Some(true))
            .then(|| bus_of.get(t.get_ref("Terminal.TopologicalNode").unwrap()))
            .flatten()
            .copied()
    };
    let mut y = Y::new();
    for class in ["ACLineSegment", "SeriesCompensator", "EquivalentBranch"] {
        for l in of_type(ds, class) {
            let ends: Vec<_> = terminals[l.mrid()].iter().filter_map(|t| bus(t)).collect();
            let [i, j] = ends[..] else { continue };
            let v = |attr: &str| l.get_f64(&format!("{class}.{attr}")).unwrap_or(0.0);
            let shunt = C(v("gch") / 2.0, v("bch") / 2.0);
            let series = ONE / C(v("r"), v("x"));
            for (a, b) in [(i, j), (j, i)] {
                add(&mut y, a, a, series + shunt);
                add(&mut y, a, b, -series);
            }
        }
    }
    let mut ratio: HashMap<&str, C> = HashMap::new();
    let mut turn = |tc: &Element, end: &str, by: C| {
        let end = ds.entries[tc.get_ref(end).unwrap()].mrid();
        let at = ratio.entry(end).or_insert(ONE);
        *at = *at * by;
    };
    let steps = |tc: &Element| {
        let v = |a: &str| tc.get_f64(&format!("TapChanger.{a}")).unwrap();
        assert!(v("lowStep") <= v("step") && v("step") <= v("highStep"));
        v("step") - v("neutralStep")
    };
    for tc in of_type(ds, "RatioTapChanger") {
        let percent = tc.get_f64("RatioTapChanger.stepVoltageIncrement").unwrap();
        let by = C(1.0 + steps(tc) * percent / 100.0, 0.0);
        turn(tc, "RatioTapChanger.TransformerEnd", by);
    }
    for tc in of_type(ds, "PhaseTapChangerLinear") {
        let degrees = tc
            .get_f64("PhaseTapChangerLinear.stepPhaseShiftIncrement")
            .unwrap();
        let by = C::polar(1.0, steps(tc) * degrees);
        turn(tc, "PhaseTapChanger.TransformerEnd", by);
    }
    let mut ends: BTreeMap<&str, Vec<&Element>> = BTreeMap::new();
    for e in of_type(ds, "PowerTransformerEnd") {
        ends.entry(e.get_ref("PowerTransformerEnd.PowerTransformer").unwrap())
            .or_default()
            .push(e);
    }
    for (_, mut ends) in ends {
        ends.sort_by_key(|e| int(e, "TransformerEnd.endNumber"));
        let value = |e: &Element, a: &str| e.get_f64(&format!("PowerTransformerEnd.{a}")).unwrap();
        let rated: Vec<f64> = ends.iter().map(|e| value(e, "ratedU")).collect();
        assert!(rated.is_sorted_by(|a, b| a >= b), "end 1 is rated highest");
        // An end's impedance is in ohms outside its ratio, so both sides of it
        // are seen from the bus.
        let mut legs = Vec::new();
        for (e, rated) in ends.iter().zip(&rated) {
            let t = get(e.get_ref("TransformerEnd.Terminal").unwrap());
            let Some(bus) = bus(t) else { continue };
            let full = C(*rated, 0.0) * ratio.get(e.mrid()).copied().unwrap_or(ONE);
            let z = C(value(e, "r"), value(e, "x"));
            let half = C(value(e, "g") / 2.0, value(e, "b") / 2.0);
            let u2 = C(full.abs().powi(2), 0.0);
            legs.push((bus, full, z / u2, half * u2, half * u2));
        }
        if ends.len() == 2 {
            let [one, two] = legs[..] else { continue };
            assert_eq!(two.2, C::default(), "the impedance is on end 1");
            let series = ONE / one.2;
            let shunt = one.3;
            for (a, b) in [(one, two), (two, one)] {
                add(&mut y, a.0, a.0, (series + shunt) / (a.1 * a.1.conj()));
                add(&mut y, a.0, b.0, -series / (a.1.conj() * b.1));
            }
        } else {
            star(&mut y, &legs);
        }
    }
    let mut points: HashMap<(&str, i64), f64> = HashMap::new();
    for p in of_type(ds, "NonlinearShuntCompensatorPoint") {
        let v = |a: &str| format!("NonlinearShuntCompensatorPoint.{a}");
        points.insert(
            (
                p.get_ref(&v("NonlinearShuntCompensator")).unwrap(),
                int(p, &v("sectionNumber")),
            ),
            p.get_f64(&v("b")).unwrap(),
        );
    }
    for class in ["LinearShuntCompensator", "NonlinearShuntCompensator"] {
        for s in of_type(ds, class) {
            let Some(at) = bus(terminals[s.mrid()][0]) else {
                continue;
            };
            let sections = s.get_f64("ShuntCompensator.sections").unwrap();
            let v = if class.starts_with("Linear") {
                let v = |a: &str| s.get_f64(&format!("{class}.{a}PerSection")).unwrap();
                C(v("g") * sections, v("b") * sections)
            } else if sections == 0.0 {
                C::default()
            } else {
                C(0.0, points[&(s.mrid(), sections as i64)])
            };
            add(&mut y, at, at, v);
        }
    }
    (y, bus_of)
}

/// Each bus's voltage in the SV.
fn voltages(ds: &CimDataset, bus_of: &HashMap<String, u64>) -> HashMap<u64, C> {
    of_type(ds, "SvVoltage")
        .into_iter()
        .filter_map(|v| {
            let bus = bus_of.get(v.get_ref("SvVoltage.TopologicalNode").unwrap())?;
            let (u, angle) = (
                v.get_f64("SvVoltage.v").unwrap(),
                v.get_f64("SvVoltage.angle").unwrap(),
            );
            Some((*bus, C::polar(u, angle)))
        })
        .collect()
}

/// MVA that do not add up at each bus: what flows into the network at the SV's
/// voltages, and what machines, loads and injections take there by the SV.
fn mismatch(ds: &CimDataset) -> BTreeMap<u64, C> {
    let (y, bus_of) = network(ds);
    let v = voltages(ds, &bus_of);
    let mut out: BTreeMap<u64, C> = v.keys().map(|b| (*b, C::default())).collect();
    for ((i, j), y) in &y {
        let s = v[i] * (*y * v[j]).conj();
        let at = out.get_mut(i).unwrap();
        *at = *at + s;
    }
    for f in of_type(ds, "SvPowerFlow") {
        let t = &ds.entries[f.get_ref("SvPowerFlow.Terminal").unwrap()];
        let eq = &ds.entries[t.get_ref("Terminal.ConductingEquipment").unwrap()];
        // The shunts are in the network already.
        if eq.type_name().ends_with("ShuntCompensator") {
            continue;
        }
        let bus = bus_of[t.get_ref("Terminal.TopologicalNode").unwrap()];
        let at = out.get_mut(&bus).unwrap();
        *at = *at
            + C(
                f.get_f64("SvPowerFlow.p").unwrap(),
                f.get_f64("SvPowerFlow.q").unwrap(),
            );
    }
    out
}

/// The largest mismatch in P at any bus, and in Q at the buses of type 1 and
/// those between converters and their transformers.
fn worst(case: &Case, off: &BTreeMap<u64, C>, except: &[u64]) -> f64 {
    let between = off.range(1_000_000..).map(|(_, s)| s.abs());
    case.buses
        .iter()
        .filter(|b| !except.contains(&b.number))
        .map(|b| {
            let s = off[&b.number];
            if b.kind == 1 {
                s.0.abs().max(s.1.abs())
            } else {
                s.0.abs()
            }
        })
        .chain(between)
        .fold(0.0, f64::max)
}

// --- The files ---

/// The SHACL violations by rule, warnings and advisories left out.
fn violations(files: Vec<CimDataset>) -> BTreeMap<String, usize> {
    let cfg = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
    // What the short-circuit profile requires for the negative and the zero
    // sequence, which a power flow file does not have.
    let sequence = |rule: &str| {
        let of = rule
            .strip_prefix("sc:")
            .and_then(|r| r.strip_suffix("-cardinality"));
        let attribute = of.and_then(|r| r.split('.').nth(1));
        attribute.is_some_and(|a| {
            ["r0", "x0", "g0", "b0", "r2", "x2", "earthing", "grounded"].contains(&a)
        })
    };
    let mut by_rule = BTreeMap::new();
    for v in cimvalidation::validate_files(files, &cfg) {
        if v.severity.ends_with("Violation") && !sequence(&v.rule_id) {
            *by_rule.entry(v.rule_id.clone()).or_default() += 1;
        }
    }
    by_rule
}

#[test]
fn every_file_converts_and_validates() {
    // What CGMES's value checks reject in what the files give, kept on purpose.
    let kept = [
        // A branch's charging, between two base voltages.
        "PowerTransformerEnd.b-valueRange",
        // A negative resistance in the star of three windings.
        "PowerTransformerEnd.r-valueRange",
    ];
    let mut wrong = Vec::new();
    for name in FILES {
        let model = convert(name);
        let case = parse::parse(&read(name)).unwrap();
        let short_circuit = case.machines.iter().any(|m| m.source.is_some());
        assert_eq!(model.files.len(), 4 + usize::from(short_circuit), "{name}");
        let (files, ds) = decode(&model);
        let count = |c: &str| of_type(&ds, c).len();
        assert_eq!(count("BusbarSection"), case.buses.len(), "{name}");
        assert_eq!(count("SynchronousMachine"), case.machines.len(), "{name}");
        assert_eq!(
            count("EnergyConsumer") + count("EquivalentInjection"),
            case.loads.len(),
            "{name}"
        );
        // The one multi-terminal line is at buses the file does not have.
        assert_eq!(
            count("DCLine"),
            case.dc_lines.len() + case.vsc_lines.len(),
            "{name}"
        );
        assert_eq!(
            count("ACLineSegment") + count("SeriesCompensator") + count("PowerTransformer"),
            // The line-commutated converters have transformers of their own.
            case.branches.len() + case.transformers.len() + 2 * case.dc_lines.len(),
            "{name}"
        );
        assert_eq!(
            count("LinearShuntCompensator") + count("NonlinearShuntCompensator"),
            case.fixed_shunts.len() + case.switched_shunts.len(),
            "{name}"
        );
        for (rule, n) in violations(files) {
            if !kept.iter().any(|k| rule.ends_with(k)) {
                wrong.push(format!("{name}: {n} of {rule}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_case_converts_alike_from_raw_and_rawx() {
    for name in [
        "IEEE_14_bus_completed_rev35",
        "IEEE_14_bus_nodeBreaker_rev35",
        "twoSubstations_rev35",
    ] {
        let raw = convert(&format!("{name}.raw"));
        let rawx = convert(&format!("{name}.rawx"));
        for ((file, a), (_, b)) in raw.files.iter().zip(&rawx.files) {
            assert!(a == b, "{file} differs");
        }
        assert_eq!(raw.files.len(), rawx.files.len(), "{name}");
        assert_eq!(raw.notes, rawx.notes, "{name}");
    }
}

#[test]
fn converting_twice_gives_the_same_files() {
    for name in FILES {
        let (a, b) = (convert(name), convert(name));
        assert_eq!(a.files, b.files, "{name}");
        assert_eq!(a.notes, b.notes, "{name}");
    }
}

/// At the voltages a solved file stores, the converted network takes at each bus
/// what the file's machines and loads give. The bounds are the files' own
/// rounding, as benchmark-grids' `PROVENANCE.md` gives it.
#[test]
fn the_stored_voltages_solve_the_converted_network() {
    for (name, bound, except) in [
        ("IEEE_30_bus.raw", 0.03, &[][..]),
        ("illinois/literature-based/IEEE 39 bus.RAW", 0.25, &[]),
        ("illinois/literature-based/IEEE300Bus.raw", 0.6, &[]),
        ("illinois/synthetic/Illinois200.RAW", 0.004, &[]),
        // The DC lines were added to the solved case.
        (
            "IEEE_14_bus_completed_rev35.raw",
            0.02,
            &[7, 9, 11, 12, 13, 14],
        ),
        ("IEEE_14_bus_nodeBreaker_rev35.raw", 0.02, &[]),
        // Its swing bus has no machine in service.
        ("twoSubstations_rev35.raw", 0.07, &[1]),
    ] {
        let (_, ds) = decode(&convert(name));
        let case = parse::parse(&read(name)).unwrap();
        let off = worst(&case, &mismatch(&ds), except);
        println!("{name}: {off:.4} MVA");
        assert!(off < bound, "{name}: {off} MVA");
    }
}

/// The admittances of a powsybl network with buses and breakers.
fn powsybl(xml: &str) -> Y {
    let mut y = Y::new();
    let mut kv: HashMap<String, f64> = HashMap::new();
    let mut level = 0.0;
    // A transformer's attributes, then the ratio of each winding's changers.
    type Attrs = HashMap<String, String>;
    let mut open: Option<(bool, Attrs, [C; 3])> = None;
    let mut changer: Option<(usize, i64)> = None;
    let number = |bus: &str| -> u64 { bus.trim_start_matches('B').parse().unwrap() };
    let mut shunt: Option<(u64, i64)> = None;
    for tag in xml.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap();
        let name = tag
            .split([' ', '/'])
            .find(|s| !s.is_empty())
            .unwrap()
            .trim_start_matches("iidm:")
            .to_string();
        let mut at: Attrs = HashMap::new();
        let parts: Vec<&str> = tag.split('"').collect();
        for pair in parts.chunks(2).filter(|p| p.len() == 2) {
            let key = pair[0].trim().trim_end_matches('=');
            let key = key.rsplit(' ').next().unwrap();
            at.insert(key.to_string(), pair[1].to_string());
        }
        let num = |at: &Attrs, k: &str| at.get(k).map_or(0.0, |v| v.parse::<f64>().unwrap());
        let closing = tag.starts_with('/');
        match name.as_str() {
            "voltageLevel" if !closing => level = num(&at, "nominalV"),
            "bus" => {
                kv.insert(at["id"].clone(), level);
            }
            "shuntCompensator" if !closing => {
                shunt = at
                    .get("bus")
                    .map(|b| (number(b), num(&at, "sectionCount") as i64));
            }
            "shuntLinearModel" => {
                let (bus, n) = shunt.unwrap();
                let v = C(num(&at, "gPerSection"), num(&at, "bPerSection"));
                add(&mut y, bus, bus, v * C(n as f64, 0.0));
            }
            // Its sections add up in a table of their own.
            "section" => {
                let (bus, n) = shunt.unwrap();
                shunt = Some((bus, n - 1));
                if n == 1 {
                    add(&mut y, bus, bus, C(num(&at, "g"), num(&at, "b")));
                }
            }
            "line" if !closing => {
                let (i, j) = (number(&at["bus1"]), number(&at["bus2"]));
                let z = C(num(&at, "r"), num(&at, "x"));
                for (a, b, k) in [(i, j, "1"), (j, i, "2")] {
                    let shunt = C(num(&at, &format!("g{k}")), num(&at, &format!("b{k}")));
                    add(&mut y, a, a, ONE / z + shunt);
                    add(&mut y, a, b, -(ONE / z));
                }
            }
            "twoWindingsTransformer" | "threeWindingsTransformer" if !closing => {
                open = Some((name.starts_with("two"), at, [ONE; 3]));
            }
            _ if name.starts_with("ratioTapChanger") || name.starts_with("phaseTapChanger") => {
                changer = (!closing).then(|| {
                    let winding = name.chars().last().unwrap().to_digit(10).unwrap_or(1);
                    (winding as usize - 1, num(&at, "tapPosition") as i64)
                });
            }
            "step" => {
                let (winding, left) = changer.unwrap();
                changer = Some((winding, left - 1));
                if left == 0 {
                    let by = C::polar(num(&at, "rho"), num(&at, "alpha"));
                    let ratio = &mut open.as_mut().unwrap().2[winding];
                    *ratio = *ratio * by;
                }
            }
            _ => {}
        }
        let ends = tag.ends_with('/') || closing;
        if !(ends && name.ends_with("WindingsTransformer")) {
            continue;
        }
        let (two, at, ratio) = open.take().unwrap();
        if two {
            // A ratio at side 1, the shunt behind it, then the impedance.
            let (i, j) = (number(&at["bus1"]), number(&at["bus2"]));
            let rho = ratio[0] * C(num(&at, "ratedU2") / num(&at, "ratedU1"), 0.0);
            let series = ONE / C(num(&at, "r"), num(&at, "x"));
            let shunt = C(num(&at, "g"), num(&at, "b"));
            add(&mut y, i, i, (series + shunt) * rho * rho.conj());
            add(&mut y, i, j, -(series * rho.conj()));
            add(&mut y, j, i, -(series * rho));
            add(&mut y, j, j, series);
        } else {
            let u0 = num(&at, "ratedU0");
            let legs: Vec<_> = (1..=3)
                .filter(|k| at.contains_key(&format!("bus{k}")))
                .map(|k| {
                    let v = |a: &str| num(&at, &format!("{a}{k}"));
                    let rho = ratio[k - 1] * C(u0 / v("ratedU"), 0.0);
                    let shunt = C(v("g"), v("b"));
                    let bus = number(&at[&format!("bus{k}")]);
                    (bus, ONE / rho, C(v("r"), v("x")), shunt, C::default())
                })
                .collect();
            star(&mut y, &legs);
        }
    }
    y
}

/// The network powsybl reads from the same file has the same admittances.
#[test]
fn the_network_is_the_one_powsybl_reads() {
    for (name, bound) in [
        ("IEEE_30_bus", 1e-9),
        ("remoteControl", 1e-9),
        // The magnetising admittance is half at each end of its leg here, and
        // all at the winding in powsybl.
        ("SwitchedShunt", 1e-4),
        ("ThreeMIB_T3W_phase", 1e-4),
    ] {
        let raw = format!("{name}.raw");
        let (_, ds) = decode(&convert(&raw));
        let kv: HashMap<u64, f64> = (parse::parse(&read(&raw)).unwrap().buses.iter())
            .map(|b| (b.number, b.base_kv))
            .collect();
        let (ours, _) = network(&ds);
        let theirs = powsybl(&String::from_utf8(read(&format!("{name}.xiidm"))).unwrap());
        assert!(theirs.len() > kv.len(), "{name}");
        let mut keys: Vec<_> = ours.keys().chain(theirs.keys()).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            let of = |y: &Y| y.get(key).copied().unwrap_or_default();
            // Per unit on 100 MVA.
            let base = C(kv[&key.0] * kv[&key.1] / 100.0, 0.0);
            let (a, b) = (of(&ours) * base, of(&theirs) * base);
            assert!(
                (a - b).abs() <= bound * b.abs().max(1.0),
                "{name} {key:?}: {a:?} here, {b:?} in powsybl"
            );
        }
    }
}

// --- Cases written here ---

/// A case of version 33 from its records, by section.
#[derive(Clone, Default)]
struct Raw {
    bus: &'static str,
    load: &'static str,
    shunt: &'static str,
    machine: &'static str,
    branch: &'static str,
    transformer: String,
    area: &'static str,
    dc: &'static str,
    vsc: &'static str,
    correction: &'static str,
    multi_terminal: &'static str,
    facts: &'static str,
    switched: &'static str,
    induction: &'static str,
}

const TWO_BUSES: &str = "1,'ONE',110,3,1,1,1,1.02,0\n2,'TWO',110,1,1,1,1,0.98,-3";
const SWING: &str = "1,'1',50,10,99,-99,1.02,0,100,0,1,0,0,1,1,100,80,10";

impl Raw {
    fn text(&self) -> String {
        let sections = [
            self.bus,
            self.load,
            self.shunt,
            self.machine,
            self.branch,
            &self.transformer,
            self.area,
            self.dc,
            self.vsc,
            self.correction,
            self.multi_terminal,
            "", // multi-section
            "", // zone
            "", // transfer
            "", // owner
            self.facts,
            self.switched,
            "", // GNE
            self.induction,
        ];
        let mut out = "0, 100.0, 33, 0, 0, 50.0 / a comment\nTITLE\n\n".to_string();
        for s in sections {
            if !s.is_empty() {
                out.push_str(s);
                out.push('\n');
            }
            out.push_str("0 / END\n");
        }
        out + "Q\n"
    }

    fn convert(&self) -> (Converted, CimDataset) {
        let model = cimimport::psse("t.raw", self.text().as_bytes(), &Options::default())
            .unwrap_or_else(|e| panic!("{e}\n{}", self.text()));
        let (files, ds) = decode(&model);
        let mut found = violations(files);
        // A bus cut off from the swing bus has no angle reference, as noted.
        if model.notes.iter().any(|n| n.contains("no angle reference")) {
            found.remove("sv:TopologicalIsland.AngleRefTopologicalNode-cardinality");
        }
        assert!(found.is_empty(), "{found:?}");
        (model, ds)
    }
}

/// One transformer, its values written in each combination of units.
#[test]
fn a_transformer_is_the_same_in_every_unit() {
    let (sbase, mva, u1, u2) = (100.0, 40.0, 110.0f64, 20.0f64);
    // On the system base and at nominal turns.
    let (r, x): (f64, f64) = (0.01, 0.25);
    let (t1, t2) = (1.05, 0.98);
    let (g, b) = (0.0004, -0.003f64);
    // The windings are rated differently from the buses.
    let (n1, n2) = (115.0, 21.0);
    let mut seen: Option<Y> = None;
    for cw in 1..=3 {
        for cz in 1..=3 {
            for cm in 1..=2 {
                let (w1, w2) = match cw {
                    1 => (t1, t2),
                    2 => (t1 * u1, t2 * u2),
                    _ => (t1 * u1 / n1, t2 * u2 / n2),
                };
                let (r, x) = match cz {
                    1 => (r, x),
                    2 => (r * mva / sbase, x * mva / sbase),
                    _ => {
                        let (r, x) = (r * mva / sbase, x * mva / sbase);
                        (r * mva * 1e6, r.hypot(x))
                    }
                };
                let (m1, m2) = if cm == 1 {
                    (g, b)
                } else {
                    // Losses and current at the winding's nominal voltage.
                    let up = (n1 / u1).powi(2);
                    (g * sbase * 1e6 * up, g.hypot(b) * sbase * up / mva)
                };
                let raw = Raw {
                    bus: "1,'ONE',110,3,1,1,1,1.02,0\n2,'TWO',20,1,1,1,1,0.98,-3",
                    machine: SWING,
                    transformer: format!(
                        "1,2,0,'1',{cw},{cz},{cm},{m1:.15},{m2:.15},2,'T',1\n\
                         {r:.15},{x:.15},{mva}\n\
                         {w1:.15},{n1},5,60,0,0,0,0\n{w2:.15},{n2}"
                    ),
                    ..Raw::default()
                };
                let (_, ds) = raw.convert();
                let (y, _) = network(&ds);
                let Some(first) = &seen else {
                    // The first, against the formula itself.
                    let z = C(x * 0.0 + 0.01, 0.25);
                    let transfer = -(ONE / z) / (C::polar(t1 * u1, 5.0).conj() * C(t2 * u2, 0.0));
                    let transfer = transfer * C(sbase, 0.0);
                    assert!((y[&(1, 2)] - transfer).abs() < 1e-9 * transfer.abs());
                    seen = Some(y);
                    continue;
                };
                for (key, v) in first {
                    assert!(
                        (y[key] - *v).abs() < 1e-9 * v.abs(),
                        "CW {cw}, CZ {cz}, CM {cm}, {key:?}: {:?} for {v:?}",
                        y[key]
                    );
                }
            }
        }
    }
}

/// Three buses and a transformer between them, with this status.
fn three_windings(status: u32) -> Raw {
    Raw {
        bus: "1,'ONE',220,3,1,1,1,1,0\n2,'TWO',110,1,1,1,1,1,0\n3,'THREE',20,1,1,1,1,1,0",
        machine: SWING,
        transformer: format!(
            "1,2,3,'1',1,1,1,0.001,-0.02,2,'T3',{status}\n\
             0.002,0.1,100,0.004,0.06,100,0.003,0.14,100,1,0\n\
             1.05,0,0,100,0,0\n1,0,0,100\n0.95,0,30,50"
        ),
        ..Raw::default()
    }
}

#[test]
fn three_windings_have_the_impedances_between_their_pairs() {
    let (_, ds) = three_windings(1).convert();
    assert_eq!(of_type(&ds, "PowerTransformerEnd").len(), 3);
    let case = parse::parse(three_windings(1).text().as_bytes()).unwrap();
    let t = normalise(&case.transformers[0], &[220.0, 110.0, 20.0], 100.0);
    for ((i, j), want) in [
        ((0, 1), [0.002, 0.1]),
        ((1, 2), [0.004, 0.06]),
        ((2, 0), [0.003, 0.14]),
    ] {
        for (k, want) in want.into_iter().enumerate() {
            assert!((t.z[i][k] + t.z[j][k] - want).abs() < 1e-12);
        }
    }
    // The ends hold them in ohms at each winding's voltage: r1 is half of
    // 0.002 + 0.003 - 0.004, on (1.05 · 220)² / 100.
    let end = |n: i64| {
        of_type(&ds, "PowerTransformerEnd")
            .into_iter()
            .find(|e| int(e, "TransformerEnd.endNumber") == n)
            .unwrap()
    };
    let r1 = end(1).get_f64("PowerTransformerEnd.r").unwrap();
    assert!((r1 - 0.0005 * 231.0f64.powi(2) / 100.0).abs() < 1e-9);
    assert_eq!(end(1).get_f64("PowerTransformerEnd.ratedU"), Some(231.0));
    assert_eq!(end(3).get_f64("PowerTransformerEnd.ratedU"), Some(19.0));
}

#[test]
fn a_winding_out_of_service_has_its_breaker_open() {
    // Winding 1 is out at a 4, not at a 1.
    for (status, out) in [(1, None), (2, Some(2)), (3, Some(3)), (4, Some(1))] {
        let (_, ds) = three_windings(status).convert();
        let open: Vec<&str> = of_type(&ds, "Breaker")
            .into_iter()
            .filter(|b| b.get_bool("Switch.open") == Some(true))
            .map(|b| b.get_str("IdentifiedObject.name").unwrap())
            .collect();
        let want: Vec<String> = out.iter().map(|k| format!("T3 CB {k}")).collect();
        assert_eq!(open, want, "status {status}");
        let t = only(&ds, "PowerTransformer");
        assert_eq!(t.get_bool("Equipment.inService"), Some(true));
        // What is left still joins the other two buses.
        assert_eq!(
            of_type(&ds, "TopologicalIsland").len(),
            1 + out.iter().len()
        );
    }
    let (_, ds) = three_windings(0).convert();
    let t = only(&ds, "PowerTransformer");
    assert_eq!(t.get_bool("Equipment.inService"), Some(false));
}

fn tapped(winding: &str) -> Raw {
    Raw {
        bus: "1,'ONE',110,3,1,1,1,1.02,0\n2,'TWO',20,1,1,1,1,0.98,-3",
        machine: SWING,
        transformer: format!("1,2,0,'1',1,1,1,0,0,2,'T',1\n0.01,0.1,100\n{winding}\n1,0"),
        ..Raw::default()
    }
}

#[test]
fn a_controlled_tap_keeps_its_ratio_and_its_steps() {
    // 0.9 to 1.1 in 21 steps of 0.01, on a step and between two.
    for ratio in [1.03, 1.0342] {
        let raw = tapped(&format!("{ratio},0,0,60,0,0,1,2,1.1,0.9,1.01,0.99,21"));
        let (_, ds) = raw.convert();
        let tc = only(&ds, "RatioTapChanger");
        let v = |a: &str| tc.get_f64(a).unwrap();
        assert_eq!(v("TapChanger.step"), 3.0);
        assert_eq!(v("TapChanger.lowStep"), -10.0);
        assert_eq!(v("TapChanger.highStep"), 10.0);
        let u = v("TapChanger.neutralU")
            * (1.0 + 3.0 * v("RatioTapChanger.stepVoltageIncrement") / 100.0);
        assert!((u - ratio * 110.0).abs() < 1e-9, "{u}");
        assert_eq!(tc.get_bool("TapChanger.controlEnabled"), Some(true));
        let control = only(&ds, "TapChangerControl");
        let v = |a: &str| control.get_f64(&format!("RegulatingControl.{a}")).unwrap();
        assert!((v("targetValue") - 20.0).abs() < 1e-9);
        assert!((v("targetDeadband") - 0.4).abs() < 1e-9);
    }
    // Switched off: there, but not enabled.
    let (_, ds) = tapped("1.03,0,0,60,0,0,-1,2,1.1,0.9,1.01,0.99,21").convert();
    let tc = only(&ds, "RatioTapChanger");
    assert_eq!(tc.get_bool("TapChanger.controlEnabled"), Some(false));
    let control = only(&ds, "TapChangerControl");
    assert_eq!(control.get_bool("RegulatingControl.enabled"), Some(false));
    // PSS/E's default range without control is no tap changer.
    let (_, ds) = tapped("1.0,0,0,60,0,0").convert();
    assert!(of_type(&ds, "RatioTapChanger").is_empty());
}

#[test]
fn a_phase_shifter_controls_active_power() {
    let (_, ds) = tapped("1,0,-6,60,0,0,3,0,30,-30,50,40,31").convert();
    let tc = only(&ds, "PhaseTapChangerLinear");
    let v = |a: &str| tc.get_f64(a).unwrap();
    assert_eq!(v("PhaseTapChangerLinear.stepPhaseShiftIncrement"), 2.0);
    assert_eq!(v("TapChanger.step"), -3.0);
    assert_eq!(
        (v("TapChanger.lowStep"), v("TapChanger.highStep")),
        (-15.0, 15.0)
    );
    let control = only(&ds, "TapChangerControl");
    assert_eq!(
        control.get_ref("RegulatingControl.mode"),
        Some("RegulatingControlModeKind.activePower")
    );
    assert_eq!(control.get_f64("RegulatingControl.targetValue"), Some(45.0));
    // Without control, a shift that stays.
    let (_, ds) = tapped("1,0,-30,60,0,0").convert();
    let tc = only(&ds, "PhaseTapChangerLinear");
    assert_eq!(tc.get_f64("TapChanger.step"), Some(-1.0));
    assert!(of_type(&ds, "TapChangerControl").is_empty());
}

#[test]
fn loads_that_follow_the_voltage_keep_their_shares() {
    let raw = Raw {
        bus: TWO_BUSES,
        machine: SWING,
        // The constant admittance's Q is negative for a reactor.
        load: "2,'1',1,1,1,30,8,15,4,5,-8",
        branch: "1,2,'1',0.01,0.1,0.02",
        ..Raw::default()
    };
    let (model, ds) = raw.convert();
    let load = only(&ds, "EnergyConsumer");
    assert_eq!(load.get_f64("EnergyConsumer.p"), Some(50.0));
    assert_eq!(load.get_f64("EnergyConsumer.q"), Some(20.0));
    let response = only(&ds, "LoadResponseCharacteristic");
    assert_eq!(
        load.get_ref("EnergyConsumer.LoadResponse"),
        Some(response.mrid())
    );
    let share = |a: &str| {
        response
            .get_f64(&format!("LoadResponseCharacteristic.{a}"))
            .unwrap()
    };
    assert_eq!(
        ["pConstantPower", "pConstantCurrent", "pConstantImpedance"].map(share),
        [0.6, 0.3, 0.1]
    );
    assert_eq!(
        ["qConstantPower", "qConstantCurrent", "qConstantImpedance"].map(share),
        [0.4, 0.2, 0.4]
    );
    // The SV has the power at the bus's 0.98 pu.
    let p = 30.0 + 15.0 * 0.98 + 5.0 * 0.98 * 0.98;
    assert!(
        of_type(&ds, "SvPowerFlow")
            .iter()
            .any(|f| (f.get_f64("SvPowerFlow.p").unwrap() - p).abs() < 1e-9)
    );
    assert!(model.notes.iter().any(|n| n.contains("constant current")));
}

#[test]
fn switched_shunts_have_a_section_per_step() {
    let shunt = |record: &'static str| {
        let raw = Raw {
            bus: TWO_BUSES,
            machine: SWING,
            branch: "1,2,'1',0.01,0.1,0.02",
            switched: record,
            ..Raw::default()
        };
        raw.convert()
    };
    // Two reactors of 10 and 5, two capacitors of 20: -15, -10, 0, 20, 40.
    let (_, ds) = shunt("2,1,0,1,1.05,0.95,0,100,'',20,1,-10,1,-5,2,20");
    let s = only(&ds, "NonlinearShuntCompensator");
    assert_eq!(s.get_f64("ShuntCompensator.sections"), Some(4.0));
    let mut points: Vec<(i64, f64)> = of_type(&ds, "NonlinearShuntCompensatorPoint")
        .into_iter()
        .map(|p| {
            let b = p.get_f64("NonlinearShuntCompensatorPoint.b").unwrap();
            (
                int(p, "NonlinearShuntCompensatorPoint.sectionNumber"),
                (b * 110.0 * 110.0 * 1e6).round() / 1e6,
            )
        })
        .collect();
    points.sort_by_key(|p| p.0);
    assert_eq!(
        points,
        [(1, -15.0), (2, -10.0), (3, 0.0), (4, 20.0), (5, 40.0)]
    );
    let mode = |ds: &CimDataset| {
        of_type(ds, "RegulatingControl")
            .iter()
            .filter(|c| c.get_f64("RegulatingControl.targetDeadband").is_some())
            .count()
    };
    assert_eq!(mode(&ds), 1);

    // Equal steps are a linear one, and none of them may be in.
    for (record, sections) in [
        ("2,0,0,1,1.05,0.95,0,100,'',30,3,15", 2.0),
        ("2,0,0,1,1.05,0.95,0,100,'',0,3,15", 0.0),
    ] {
        let (_, ds) = shunt(record);
        let s = only(&ds, "LinearShuntCompensator");
        assert_eq!(s.get_f64("ShuntCompensator.sections"), Some(sections));
        assert_eq!(int(s, "ShuntCompensator.maximumSections"), 3);
        assert_eq!(mode(&ds), 0);
    }

    // Between two steps: what the stored voltages were solved with.
    let (model, ds) = shunt("2,0,0,1,1.05,0.95,0,100,'',20,3,15");
    let s = only(&ds, "LinearShuntCompensator");
    let b = s.get_f64("LinearShuntCompensator.bPerSection").unwrap();
    assert!((b * 110.0 * 110.0 - 20.0).abs() < 1e-9);
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.contains("none of their steps"))
    );
}

#[test]
fn a_branch_without_impedance_is_a_switch() {
    let raw = Raw {
        bus: "1,'ONE',110,3,1,1,1,1,0\n2,'TWO',110,1,1,1,1,1,0\n3,'THREE',110,1,1,1,1,1,0",
        machine: SWING,
        branch: "1,2,'@1',0,0.0001,0\n2,3,'*1',0,0.0001,0,0,0,0,0,0,0,0,0\n1,3,'1',0,0,0",
        ..Raw::default()
    };
    let (_, ds) = raw.convert();
    let retained = |class: &str| -> Vec<bool> {
        of_type(&ds, class)
            .into_iter()
            .filter(|s| s.get_bool("Switch.retained") == Some(true))
            .map(|s| s.get_bool("Switch.open").unwrap())
            .collect()
    };
    assert_eq!(retained("Breaker"), [false, false]);
    assert_eq!(retained("Disconnector"), [true]);
    assert_eq!(of_type(&ds, "Substation").len(), 1);
    assert!(of_type(&ds, "ACLineSegment").is_empty());
}

#[test]
fn shunts_at_a_lines_ends_stay_there() {
    let line = |record: &'static str| Raw {
        bus: TWO_BUSES,
        machine: SWING,
        branch: record,
        ..Raw::default()
    };
    let zb = 121.0;
    let (_, ds) = line("1,2,'1',0.01,0.1,0.02,0,0,0,0.001,0.01,0.001,0.01").convert();
    let l = only(&ds, "ACLineSegment");
    assert!((l.get_f64("ACLineSegment.bch").unwrap() * zb - 0.04).abs() < 1e-12);
    assert!((l.get_f64("ACLineSegment.gch").unwrap() * zb - 0.002).abs() < 1e-12);
    let (_, ds) = line("1,2,'1',0.01,0.1,0.02,0,0,0,0,0,0,-0.3").convert();
    let l = only(&ds, "ACLineSegment");
    assert!((l.get_f64("ACLineSegment.bch").unwrap() * zb - 0.02).abs() < 1e-12);
    let s = only(&ds, "LinearShuntCompensator");
    let b = s.get_f64("LinearShuntCompensator.bPerSection").unwrap();
    assert!((b * zb + 0.3).abs() < 1e-12);
}

#[test]
fn a_machine_may_hold_another_bus() {
    let (_, ds) = decode(&convert("remoteControl.raw"));
    let held: Vec<String> = of_type(&ds, "SynchronousMachine")
        .into_iter()
        .filter(|m| m.get_str("IdentifiedObject.description") == Some("PSS/E machine 6 1"))
        .map(|m| {
            let rc = &ds.entries[m.get_ref("RegulatingCondEq.RegulatingControl").unwrap()];
            let t = &ds.entries[rc.get_ref("RegulatingControl.Terminal").unwrap()];
            let bus = &ds.entries[t.get_ref("Terminal.ConductingEquipment").unwrap()];
            // 1.01 pu of the 230 kV there, not of its own 110 kV.
            let kv = rc.get_f64("RegulatingControl.targetValue").unwrap();
            assert!((kv - 232.3).abs() < 1e-9);
            bus.get_str("IdentifiedObject.name").unwrap().to_string()
        })
        .collect();
    assert_eq!(held, ["Bus 5"]);
}

/// IEEE 39 leaves out a comma in its machines, and with it reads as machines
/// without a transformer of their own.
#[test]
fn a_missing_comma_shifts_no_column() {
    let case = parse::parse(&read("illinois/literature-based/IEEE 39 bus.RAW")).unwrap();
    assert!(case.machines.iter().all(|m| m.xtran == [0.0, 0.0] && m.on));
    assert_eq!(case.machines[0].pt, 9999.9);
}

#[test]
fn a_machines_own_transformer_is_noted() {
    let raw = Raw {
        bus: TWO_BUSES,
        machine: "1,'1',50,10,99,-99,1.02,0,100,0,1,0.01,0.12,1.05,1,100,80,10",
        branch: "1,2,'1',0.01,0.1,0.02",
        ..Raw::default()
    };
    let (model, ds) = raw.convert();
    assert!(of_type(&ds, "PowerTransformer").is_empty());
    assert!(model.notes.iter().any(|n| n.contains("XTRAN")));
}

#[test]
fn areas_have_their_interchange_at_their_ties() {
    let (_, ds) = decode(&convert("illinois/literature-based/IEEE300Bus.raw"));
    let mut net: Vec<f64> = of_type(&ds, "ControlArea")
        .into_iter()
        .map(|a| a.get_f64("ControlArea.netInterchange").unwrap())
        .collect();
    net.sort_by(f64::total_cmp);
    // What each exports, with the sign turned.
    assert_eq!(net, [-100.0, 40.0, 60.0]);
    let ties = of_type(&ds, "TieFlow");
    assert!(!ties.is_empty() && ties.len().is_multiple_of(2));
}

#[test]
fn a_dc_line_takes_and_gives_its_power() {
    let case = parse::parse(&read("illinois/literature-based/IEEE300Bus.raw")).unwrap();
    let vm = |bus: u64| case.buses.iter().find(|b| b.number == bus).unwrap().vm;
    let [r, i] = dc_powers(&case.dc_lines[0], [vm(119), vm(120)]).unwrap();
    // 100 MW at the inverter and 460 kV: 217 A over 6.2 ohm lose 0.29 MW.
    assert!((i[0] + 100.0).abs() < 1e-9);
    assert!((r[0] - 100.293).abs() < 1e-3, "{r:?}");
    assert!(r[1] > 0.0 && i[1] > 0.0, "both take reactive power");
}

const THREE_BUSES: &str = "1,'ONE',230,3,1,1,1,1.02,0\n2,'TWO',230,1,1,1,1,0.98,-3\n\
    3,'THREE',110,1,1,1,1,1.0,-5";
const THREE_JOINED: &str = "1,2,'1',0.01,0.1,0.02";
const JOINED_AT_3: &str = "2,3,0,'1',1,1,1\n0.01,0.1,100\n1\n1";
const DC_LINE: &str = "'LINK',1,5.0,200,300,0,0,0.1,'R',0,20,1\n\
    1,2,20,8,0,6,230,0.8,1.05,1.2,0.9,0.0125\n2,2,22,17,0,6,230,0.75,1.0,1.2,0.9,0.0125";

/// A case with DC lines, next to a small AC network.
fn with_dc() -> Raw {
    Raw {
        bus: THREE_BUSES,
        machine: SWING,
        branch: THREE_JOINED,
        transformer: JOINED_AT_3.into(),
        ..Raw::default()
    }
}

fn value(e: &Element, attr: &str) -> f64 {
    e.get_f64(attr)
        .unwrap_or_else(|| panic!("{} has no {attr}", e.type_name()))
}

fn named<'a>(ds: &'a CimDataset, class: &str, part: &str) -> &'a Element {
    of_type(ds, class)
        .into_iter()
        .find(|e| {
            e.get_str("IdentifiedObject.name")
                .is_some_and(|n| n.contains(part))
        })
        .unwrap_or_else(|| panic!("no {class} {part}"))
}

/// The state of a DC line's converters is one: each one's power is that of its
/// DC side and its losses, and all of it is lost in the resistances.
fn balanced(ds: &CimDataset) {
    let mut into = 0.0;
    let mut currents = 0.0;
    for class in ["CsConverter", "VsConverter"] {
        for c in of_type(ds, class) {
            let v = |a: &str| value(c, &format!("ACDCConverter.{a}"));
            let (kv, ka) = (v("udc"), v("idc") / 1e3);
            assert!((v("p") - v("poleLossP") - kv * ka).abs() < 1e-5, "{class}");
            into += kv * ka;
            currents += ka;
        }
    }
    let volts: HashMap<&str, f64> = of_type(ds, "ACDCConverterDCTerminal")
        .into_iter()
        .filter(|t| {
            t.get_ref("ACDCConverterDCTerminal.polarity")
                .is_some_and(|p| p.ends_with("positive"))
        })
        .map(|t| {
            let c = &ds.entries[t
                .get_ref("ACDCConverterDCTerminal.DCConductingEquipment")
                .unwrap()];
            (
                t.get_ref("DCBaseTerminal.DCNode").unwrap(),
                value(c, "ACDCConverter.udc"),
            )
        })
        .collect();
    let mut lost = 0.0;
    for s in of_type(ds, "DCLineSegment") {
        let ends: Vec<f64> = of_type(ds, "DCTerminal")
            .into_iter()
            .filter(|t| t.get_ref("DCTerminal.DCConductingEquipment") == Some(s.mrid()))
            .map(|t| volts[t.get_ref("DCBaseTerminal.DCNode").unwrap()])
            .collect();
        lost += (ends[0] - ends[1]).powi(2) / value(s, "DCLineSegment.resistance");
    }
    assert!(
        (into - lost).abs() < 1e-4,
        "{into} MW into {lost} MW of losses"
    );
    assert!(currents.abs() < 1e-6);
}

#[test]
fn a_dc_line_is_two_converters_and_what_is_between() {
    let (model, ds) = Raw {
        dc: DC_LINE,
        ..with_dc()
    }
    .convert();
    assert!(!model.notes.iter().any(|n| n.contains("out of service")));
    balanced(&ds);
    let (r, i) = (
        named(&ds, "CsConverter", "rectifier"),
        named(&ds, "CsConverter", "inverter"),
    );
    // The set point is the rectifier's power, the inverter holds the voltage.
    assert!((value(r, "ACDCConverter.p") - 200.0).abs() < 1e-6);
    assert!(
        r.get_ref("CsConverter.pPccControl")
            .unwrap()
            .ends_with("activePower")
    );
    assert!(
        i.get_ref("CsConverter.pPccControl")
            .unwrap()
            .ends_with("dcVoltage")
    );
    assert!((value(i, "ACDCConverter.targetUdc") - 300.0).abs() < 1e-9);
    assert_eq!(
        value(only(&ds, "DCLineSegment"), "DCLineSegment.resistance"),
        5.0
    );
    // Firing angle, and the margin angle beyond it and the commutation.
    let (alpha, gamma) = (value(r, "CsConverter.alpha"), value(r, "CsConverter.gamma"));
    assert!(alpha > 0.0 && alpha < 60.0 && gamma > 90.0 && alpha + gamma < 180.0);
    let (alpha, gamma) = (value(i, "CsConverter.alpha"), value(i, "CsConverter.gamma"));
    assert!(gamma > 0.0 && gamma < 60.0 && alpha > 90.0 && alpha + gamma < 180.0);

    // Each has its transformer. With what that takes, its bus gives what the
    // line's formulas say.
    let off = mismatch(&ds);
    let between: Vec<f64> = off.range(1_000_000..).map(|(_, s)| s.abs()).collect();
    assert_eq!(between.len(), 2);
    assert!(between.iter().all(|s| *s < 1e-6), "{between:?}");
    let (_, without) = with_dc().convert();
    let before = mismatch(&without);
    let line = &parse::parse(
        Raw {
            dc: DC_LINE,
            ..with_dc()
        }
        .text()
        .as_bytes(),
    )
    .unwrap()
    .dc_lines[0];
    for (bus, power) in [1, 2]
        .into_iter()
        .zip(dc_powers(line, [1.02, 0.98]).unwrap())
    {
        let took = off[&bus] - before[&bus];
        assert!(
            (took - C(power[0], power[1])).abs() < 1e-6,
            "{took:?} {power:?}"
        );
    }

    // The tap of the rectifier's is at a step, 12 up from 0.9.
    let tap = of_type(&ds, "RatioTapChanger")
        .into_iter()
        .find(|t| {
            t.get_str("IdentifiedObject.name")
                .unwrap()
                .contains("rectifier")
        })
        .unwrap();
    assert_eq!(int(tap, "TapChanger.step"), 4);
    assert_eq!(int(tap, "TapChanger.lowStep"), -8);
}

#[test]
fn the_other_set_points_of_a_dc_line() {
    // Negative: the inverter's power.
    let raw = |dc| Raw { dc, ..with_dc() }.convert().1;
    let ds =
        raw("'L',1,5.0,-200,300,0,0,0.1\n1,2,20,8,0,6,230,0.8,1.05\n2,2,22,17,0,6,230,0.75,1.0");
    balanced(&ds);
    let i = named(&ds, "CsConverter", "inverter");
    assert!((value(i, "ACDCConverter.targetPpcc") + 200.0).abs() < 1e-6);
    assert!(
        i.get_ref("CsConverter.pPccControl")
            .unwrap()
            .ends_with("activePower")
    );
    let r = named(&ds, "CsConverter", "rectifier");
    assert!(
        r.get_ref("CsConverter.pPccControl")
            .unwrap()
            .ends_with("dcVoltage")
    );
    // A current.
    let ds =
        raw("'L',2,5.0,600,300,0,0,0.1\n1,2,20,8,0,6,230,0.8,1.05\n2,2,22,17,0,6,230,0.75,1.0");
    balanced(&ds);
    let r = named(&ds, "CsConverter", "rectifier");
    assert!(
        r.get_ref("CsConverter.pPccControl")
            .unwrap()
            .ends_with("dcCurrent")
    );
    assert!((value(r, "CsConverter.targetIdc") - 600.0).abs() < 1e-9);
    // Blocked: out of service, with its set point.
    let (model, ds) = Raw {
        dc: "'L',0,5.0,200,300,0,0,0.1\n1,2,20,8,0,6,230,0.8,1.05\n2,2,22,17,0,6,230,0.75,1.0",
        ..with_dc()
    }
    .convert();
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.starts_with("1 of these blocked"))
    );
    let r = named(&ds, "CsConverter", "rectifier");
    assert_eq!(r.get_bool("Equipment.inService"), Some(false));
    assert_eq!(value(r, "ACDCConverter.p"), 0.0);
    assert!((value(r, "ACDCConverter.targetPpcc") - 200.0).abs() < 1e-6);
    assert!(of_type(&ds, "DCTopologicalIsland").is_empty());
    let off = mismatch(&with_dc().convert().1);
    for (bus, s) in mismatch(&ds) {
        assert!((s - off[&bus]).abs() < 1e-9);
    }
}

#[test]
fn a_line_between_voltage_source_converters() {
    let (model, ds) = Raw {
        // The first holds 150 kV and a power factor, the second feeds in 80 MW
        // and holds the voltage of bus 3.
        vsc: "'V',1,2.0\n1,1,2,150,0.95,100,0.5,50,200,1200,0.1,60,-50,0,100\n\
              2,2,1,80,1.01,100,0.5,400,150,1200,0.1,40,-30,3,70",
        ..with_dc()
    }
    .convert();
    balanced(&ds);
    let (one, two) = (
        named(&ds, "VsConverter", "converter 1"),
        named(&ds, "VsConverter", "converter 2"),
    );
    assert!(
        one.get_ref("VsConverter.pPccControl")
            .unwrap()
            .ends_with("udc")
    );
    assert_eq!(value(one, "ACDCConverter.targetUdc"), 150.0);
    assert!(
        two.get_ref("VsConverter.pPccControl")
            .unwrap()
            .ends_with("pPcc")
    );
    assert_eq!(value(two, "ACDCConverter.targetPpcc"), -80.0);
    // 100 kW and 0.5 kW per A, but at least 400 kW.
    let amps = value(two, "ACDCConverter.idc").abs();
    let lost = value(two, "ACDCConverter.poleLossP");
    assert!((lost - (100.0 + 0.5 * amps).max(400.0) / 1e3).abs() < 1e-9);
    // The power factor feeds reactive power in.
    let (p, q) = (value(one, "ACDCConverter.p"), value(one, "ACDCConverter.q"));
    assert!(q < 0.0 && (p / p.hypot(q) - 0.95).abs() < 1e-9);
    assert!(
        two.get_ref("VsConverter.qPccControl")
            .unwrap()
            .ends_with("voltagePcc")
    );
    assert!((value(two, "VsConverter.targetUpcc") - 1.01 * 110.0).abs() < 1e-9);
    assert_eq!(value(two, "VsConverter.qShare"), 70.0);
    let held = &ds.entries[two.get_ref("ACDCConverter.PccTerminal").unwrap()];
    let bus = &ds.entries[held.get_ref("Terminal.TopologicalNode").unwrap()];
    assert_eq!(
        bus.get_str("IdentifiedObject.description"),
        Some("PSS/E bus 3")
    );
    let curve = only(&ds, "VsCapabilityCurve");
    assert_eq!(
        two.get_ref("VsConverter.CapabilityCurve"),
        Some(curve.mrid())
    );
    for point in of_type(&ds, "CurveData") {
        assert_eq!(value(point, "CurveData.y1value"), -30.0);
        assert_eq!(value(point, "CurveData.y2value"), 40.0);
    }
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.starts_with("1 voltage source converter(s) holding"))
    );
}

const MULTI_TERMINAL: &str = "'M',3,4,3,1,2,400,0\n\
    1,4,20,8,0,6,230,0.4,1.0,1.2,0.9,0.0125,150\n\
    2,4,22,17,0,6,230,0.42,1.0,1.2,0.9,0.0125,400\n\
    3,4,22,17,0,6,110,0.9,1.0,1.2,0.9,0.0125,-60\n\
    1,1,1,1,'WEST',0,0,1\n2,2,1,1,'EAST',0,0,1\n3,3,1,1,'NORTH',0,0,1\n4,0,1,1,'MID',0,0,1\n\
    1,4,'1',1,8,0\n2,4,'1',1,4,0\n3,4,'1',1,6,0";

#[test]
fn a_dc_line_of_several_terminals() {
    let raw = Raw {
        multi_terminal: MULTI_TERMINAL,
        ..with_dc()
    };
    let (_, ds) = raw.convert();
    let at = |bus: &str| named(&ds, "CsConverter", &format!("converter {bus}"));
    assert!((value(at("1"), "ACDCConverter.p") - 150.0).abs() < 1e-6);
    assert!((value(at("3"), "ACDCConverter.p") + 60.0).abs() < 1e-6);
    // The one that holds the voltage takes the rest, but for what is lost.
    assert_eq!(value(at("2"), "ACDCConverter.udc"), 400.0);
    let rest = value(at("2"), "ACDCConverter.p");
    assert!(rest < -87.0 && rest > -90.0, "{rest}");
    let amps = |bus| value(at(bus), "ACDCConverter.idc");
    assert!((amps("1") + amps("2") + amps("3")).abs() < 1e-6);
    // The bus in the middle: 400 kV and the drop on the way there.
    let middle = 400.0 - amps("2") / 1e3 * 4.0;
    let west = value(at("1"), "ACDCConverter.udc");
    assert!((west - middle - amps("1") / 1e3 * 8.0).abs() < 1e-6);
    assert_eq!(of_type(&ds, "DCLineSegment").len(), 3);
    assert_eq!(
        only(&ds, "DCTopologicalIsland")
            .get_refs("DCTopologicalIsland.DCTopologicalNodes")
            .len(),
        4
    );
    // One at a bus the file does not have.
    let text = raw.text().replace("\n3,4,22,17", "\n7,4,22,17");
    let model = cimimport::psse("t.raw", text.as_bytes(), &Options::default()).unwrap();
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.starts_with("1 DC line(s) left out"))
    );
}

// --- Impedance correction ---

/// What a tap changer's table makes of the impedance of `end` at each step,
/// with the ratio or the angle there.
fn by_step(ds: &CimDataset, class: &str) -> Vec<(i64, f64, C)> {
    let end = of_type(ds, "PowerTransformerEnd")
        .into_iter()
        .find(|e| value(e, "PowerTransformerEnd.x") != 0.0)
        .unwrap();
    let z = |a: &str| value(end, &format!("PowerTransformerEnd.{a}"));
    let mut out: Vec<_> = of_type(ds, class)
        .into_iter()
        .map(|p| {
            let v = |a: &str| value(p, &format!("TapChangerTablePoint.{a}"));
            let at = if class.starts_with("Phase") {
                value(p, "PhaseTapChangerTablePoint.angle")
            } else {
                v("ratio")
            };
            let of = |a: &str| z(a) * (1.0 + v(a) / 100.0);
            (int(p, "TapChangerTablePoint.step"), at, C(of("r"), of("x")))
        })
        .collect();
    out.sort_by_key(|p| p.0);
    out
}

#[test]
fn a_ratio_corrects_the_impedance_at_every_step() {
    // Five steps from 0.9 to 1.1, now at 1.05. The impedance is in ohms on the
    // side of the higher voltage, or between equals on that without the tap.
    let other = "1,'ONE',110,3,1,1,1,1.02,0\n2,'TWO',20,1,1,1,1,0.98,-3";
    for (bus, tapped) in [(TWO_BUSES, false), (other, true)] {
        let (_, ds) = Raw {
            bus,
            machine: SWING,
            transformer: "1,2,0,'1',1,1,1\n0.01,0.1,100\n\
                1.05,0,0,0,0,0,1,2,1.1,0.9,1.02,0.98,5,1\n1"
                .into(),
            correction: "1,0.9,1.2,1.0,1.0,1.1,0.8,0,0,0,0",
            ..Raw::default()
        }
        .convert();
        let steps = by_step(&ds, "RatioTapChangerTablePoint");
        assert_eq!(steps.len(), 5);
        for ((step, ratio, z), (t, factor)) in
            steps
                .iter()
                .zip([(0.9, 1.2), (0.95, 1.1), (1.0, 1.0), (1.05, 0.9), (1.1, 0.8)])
        {
            assert!((ratio - t).abs() < 1e-9);
            let kv = if tapped { t * 110.0 } else { 110.0 };
            let ohms = |v: f64| v * factor * kv * kv / 100.0;
            assert!((*z - C(ohms(0.01), ohms(0.1))).abs() < 1e-8, "{t}: {z:?}");
            // At the present step, the end has it itself.
            let same = of_type(&ds, "RatioTapChangerTablePoint")
                .into_iter()
                .filter(|p| int(p, "TapChangerTablePoint.step") == *step)
                .all(|p| value(p, "TapChangerTablePoint.x") == 0.0);
            assert_eq!(same, t == 1.05);
        }
    }
}

#[test]
fn an_angle_corrects_the_impedance_at_every_step() {
    let (_, ds) = Raw {
        bus: TWO_BUSES,
        machine: SWING,
        transformer: "1,2,0,'1',1,1,1\n0,0.1,100\n1,0,10,0,0,0,3,0,20,-20,5,-5,5,4\n1".into(),
        correction: "4,-20,1.4,0,1.0,20,1.6",
        ..Raw::default()
    }
    .convert();
    only(&ds, "PhaseTapChangerTabular");
    let steps = by_step(&ds, "PhaseTapChangerTablePoint");
    for ((_, angle, z), (a, factor)) in steps.iter().zip([
        (-20.0, 1.4),
        (-10.0, 1.2),
        (0.0, 1.0),
        (10.0, 1.3),
        (20.0, 1.6),
    ]) {
        assert!((angle.abs() - f64::abs(a)).abs() < 1e-9);
        assert!((z.1 - 0.1 * factor * 121.0).abs() < 1e-8, "{a}: {z:?}");
    }
    assert_eq!(steps.len(), 5);
}

#[test]
fn a_winding_without_a_tap_changer_has_the_corrected_impedance() {
    let of = |transformer: &str, correction| {
        Raw {
            bus: THREE_BUSES,
            machine: SWING,
            branch: THREE_JOINED,
            transformer: transformer.into(),
            correction,
            ..Raw::default()
        }
        .convert()
    };
    let x = |ds: &CimDataset| -> Vec<f64> {
        let mut out: Vec<_> = of_type(ds, "PowerTransformerEnd")
            .into_iter()
            .map(|e| {
                let n = int(e, "TransformerEnd.endNumber");
                (
                    n,
                    value(e, "PowerTransformerEnd.x")
                        / value(e, "PowerTransformerEnd.ratedU").powi(2),
                )
            })
            .collect();
        out.sort_by_key(|e| e.0);
        out.into_iter().map(|e| e.1 * 100.0).collect()
    };
    let shifted = "2,3,0,'1',1,1,1\n0,0.1,100\n1,0,30,0,0,0,0,0,1.1,0.9,1.1,0.9,33,1\n1";
    let (_, ds) = of(shifted, "1,-60,2,0,1,60,2");
    assert!((x(&ds)[0] - 0.15).abs() < 1e-9);
    // Beyond the last point as at it.
    let (_, ds) = of(shifted, "1,-10,1.2,0,1,10,1.2");
    assert!((x(&ds)[0] - 0.12).abs() < 1e-9);
    let (model, ds) = of(shifted, "2,-10,1.2,0,1,10,1.2");
    assert!((x(&ds)[0] - 0.1).abs() < 1e-9);
    assert!(
        model
            .notes
            .iter()
            .any(|n| n.contains("the file does not have"))
    );
    // Of three windings each corrects its own.
    let (_, ds) = of(
        "1,2,3,'1',1,1,1\n0,0.2,100,0,0.2,100,0,0.2,100\n\
         1,0,30,0,0,0,0,0,1.1,0.9,1.1,0.9,33,1\n1\n1",
        "1,-60,2,0,1,60,2",
    );
    let mut all = x(&ds);
    all.sort_by(f64::total_cmp);
    for (x, expected) in all.iter().zip([0.1, 0.1, 0.15]) {
        assert!((x - expected).abs() < 1e-9, "{all:?}");
    }
}

#[test]
fn correction_tables_of_version_35_are_complex_and_go_on() {
    let head = "0,100,35,0,1,50\nT1\nT2\n0\n1,'A',110,3\n0\n0\n0\n0\n0\n0\n0\n0\n0\n0\n";
    let text = format!(
        "{head}1,-30,1.3,0,-20,1.2,0,-10,1.1,0,0,1,0,10,1.1,0.1,20,1.2,0.2\n30,1.3,0.3,0,0,0\n\
         2,0.9,1.1,0,1.1,1,0,0,0,0\n0\n"
    );
    let case = parse::parse(text.as_bytes()).unwrap();
    assert_eq!(case.corrections[&1].len(), 7);
    assert_eq!(case.corrections[&1][6], (30.0, [1.3, 0.3]));
    assert_eq!(case.corrections[&2], [(0.9, [1.1, 0.0]), (1.1, [1.0, 0.0])]);
    let text = text.replace("2,0.9,1.1,0,1.1", "2,1.1,1.1,0,0.9");
    let message = parse::parse(text.as_bytes()).unwrap_err().to_string();
    assert!(message.contains("ascending"), "{message}");
}

/// Per unit of MBASE in the file, of the rating in CGMES, with the resistance
/// in ohms.
#[test]
fn a_source_impedance_is_short_circuit_data() {
    let of = |machine| {
        Raw {
            bus: TWO_BUSES,
            machine,
            branch: "1,2,'1',0.01,0.1,0.02",
            ..Raw::default()
        }
        .convert()
    };
    // Rated at 50 MVA, but giving up to 80 MW, and with a step-up transformer.
    let (model, ds) = of("1,'1',50,10,99,-99,1.02,0,50,0.01,0.2,0.005,0.1,1,1,100,80,10");
    let (name, text) = &model.files[4];
    assert!(name.ends_with("_SC.xml") && text.contains("ShortCircuit-EU/3.0"));
    let m = only(&ds, "SynchronousMachine");
    assert_eq!(value(m, "RotatingMachine.ratedS"), 80.0);
    assert!((value(m, "SynchronousMachine.satDirectSubtransX") - 0.3 * 80.0 / 50.0).abs() < 1e-9);
    assert!((value(m, "SynchronousMachine.r") - 0.015 * 110.0 * 110.0 / 50.0).abs() < 1e-9);
    // It is on the equipment, not on the state.
    let header = |part: &str| {
        of_type(&ds, "FullModel")
            .into_iter()
            .find(|h| h.get_str("Model.profile").is_some_and(|p| p.contains(part)))
            .unwrap()
    };
    assert_eq!(
        header("ShortCircuit").get_ref("Model.DependentOn"),
        Some(header("CoreEquipment").mrid())
    );
    // PSS/E's default says nothing.
    for machine in [SWING, "1,'1',50,10,99,-99,1.02,0,50,0,1,0,0,1,1,100,80,10"] {
        let (model, ds) = of(machine);
        assert_eq!(model.files.len(), 4);
        let m = only(&ds, "SynchronousMachine");
        assert!(m.get_f64("SynchronousMachine.satDirectSubtransX").is_none());
    }
}

/// Version 35 has generation in a load's record, running or not.
#[test]
fn distributed_generation_is_an_injection() {
    let text = "0,100,35,0,1,50\nT1\nT2\n0 / SYSTEM\n1,'A',110,3\n2,'B',110,1\n0 /BUS\n\
        2,'1',1,1,1,100,25,0,0,0,0,1,1,0,20,5,1,'V'\n\
        2,'2',1,1,1,50,10,0,0,0,0,1,1,0,15,3,0,'V'\n\
        2,'3',0,1,1,50,10,0,0,0,0,1,1,0,15,3,1,'V'\n0 /LOAD\n0\n0\n\
        1,2,'1',0.01,0.1,0,'L'\n0 /BRANCH\n0\n";
    let model = cimimport::psse("t.raw", text.as_bytes(), &Options::default()).unwrap();
    let (files, ds) = decode(&model);
    assert!(violations(files).is_empty());
    assert_eq!(
        value(named(&ds, "EnergyConsumer", "load 1"), "EnergyConsumer.p"),
        100.0
    );
    let flow = |part: &str| {
        let g = named(&ds, "EquivalentInjection", part);
        assert!(value(g, "EquivalentInjection.p") < 0.0);
        flow_of(&ds, g).unwrap()
    };
    assert_eq!(flow("load 1 generation"), (-20.0, -5.0));
    assert_eq!(flow("load 2 generation"), (0.0, 0.0));
    assert_eq!(flow("load 3 generation"), (0.0, 0.0));
}

/// The state's flow into a device with one terminal, if it has one.
fn flow_of(ds: &CimDataset, e: &Element) -> Option<(f64, f64)> {
    let t = of_type(ds, "Terminal")
        .into_iter()
        .find(|t| t.get_ref("Terminal.ConductingEquipment") == Some(e.mrid()))?;
    let f = of_type(ds, "SvPowerFlow")
        .into_iter()
        .find(|f| f.get_ref("SvPowerFlow.Terminal") == Some(t.mrid()))?;
    Some((value(f, "SvPowerFlow.p"), value(f, "SvPowerFlow.q")))
}

#[test]
fn a_facts_devices_shunt_part_is_a_compensator() {
    let (model, ds) = Raw {
        bus: TWO_BUSES,
        machine: SWING,
        branch: "1,2,'1',0.01,0.1,0.02",
        facts: "'OFF',2,0,0,0,0,0.9,40\n'SVC',2,0,1,0,0,0.98,50,9999,0.9,1.1,1,0,0.05,100,1,0,0,0,0\n\
                'UPFC',2,1,1,10,5,1.02,25,9999,0.9,1.1,1,0,0.05,100,1,0,0,0,1\n\
                'SSSC',2,1,1,10,5,1,0\n'GONE',7,0,1",
        ..Raw::default()
    }
    .convert();
    assert_eq!(of_type(&ds, "StaticVarCompensator").len(), 3);
    let svc = named(&ds, "StaticVarCompensator", "SVC");
    let ohm = 110.0 * 110.0 / 50.0;
    assert_eq!(value(svc, "StaticVarCompensator.capacitiveRating"), ohm);
    assert_eq!(value(svc, "StaticVarCompensator.inductiveRating"), -ohm);
    let control = |e: &Element| {
        let rc = e.get_ref("RegulatingCondEq.RegulatingControl").unwrap();
        value(&ds.entries[rc], "RegulatingControl.targetValue")
    };
    assert!((control(svc) - 0.98 * 110.0).abs() < 1e-9);
    // The one out of service does not decide the set point.
    let off = named(&ds, "StaticVarCompensator", "OFF");
    assert_eq!(off.get_bool("RegulatingCondEq.controlEnabled"), Some(false));
    assert_eq!(flow_of(&ds, off), Some((0.0, 0.0)));
    assert_eq!(control(off), control(svc));
    // Bus 1 is the swing bus, whose voltage no other bus's device holds.
    assert_eq!(
        control(named(&ds, "StaticVarCompensator", "UPFC")),
        control(svc)
    );
    for what in [
        "3 FACTS device(s) with a shunt part",
        "1 of these hold a voltage together",
        "2 FACTS device(s) with a series part",
        "1 FACTS device(s) or induction machine(s) at no bus",
    ] {
        assert!(
            model.notes.iter().any(|n| n.starts_with(what)),
            "{what}: {:?}",
            model.notes
        );
    }
    // What CGMES has no series part for is kept by the names of `.rawx`, with the
    // compensator the shunt part became, if there is one.
    let kept = |key: &str| kept(&model, "facts", key);
    let [set_point, upfc] = kept("UPFC")[..] else {
        panic!("{:?}", kept("UPFC"));
    };
    let compensator = named(&ds, "StaticVarCompensator", "UPFC").mrid();
    assert_eq!(set_point.objects, [compensator]);
    assert_eq!(upfc.objects, [compensator]);
    assert_eq!(
        set_point.fields,
        [("vset".to_string(), Value::Number(1.02))]
    );
    for (column, value) in [("ibus", 2.0), ("jbus", 1.0), ("pdes", 10.0), ("linx", 0.05)] {
        assert_eq!(number(upfc, column), Some(value), "{column}");
    }
    let [sssc] = kept("SSSC")[..] else {
        panic!("{:?}", kept("SSSC"));
    };
    assert!(sssc.objects.is_empty());
    assert_eq!(number(sssc, "qdes"), Some(5.0));
    assert_eq!(number(sssc, "linx"), None, "the file does not give it");
    assert_eq!(kept("GONE").len(), 1);
    assert_eq!(kept("SVC").len(), 0);
}

/// The three rows of a line that has no place, whose columns are fewer before
/// version 35 than `.rawx` has.
#[test]
fn a_dc_line_left_out_is_kept() {
    let (model, _) = Raw {
        bus: TWO_BUSES,
        machine: SWING,
        branch: "1,2,'1',0.01,0.1,0.02",
        dc: "'D',1,5,100,0\n1,2,20,10,0,3,230,0.5,1,1.1,0.9,0.01,0,1,2,'1',0.25\n\
             2,2,20,15,0,3,230,0.5,1,1.1,0.9,0.01,0,1,2,'1',0.75",
        vsc: "'V',1,2.0\n1,2,2,150,0.95,100,0.5,50,200,1200,0.1,60,-50,0,80\n\
              2,2,1,300,1.01,90,0.4,40,300,1000,0.2,70,-60,2,90",
        ..Raw::default()
    }
    .convert();
    assert!(
        (model.notes.iter()).any(|n| n.starts_with("2 DC line(s) left out")),
        "{:?}",
        model.notes
    );
    let [line, one, two] = kept(&model, "vscdc", "V")[..] else {
        panic!("{:?}", model.source.records);
    };
    assert_eq!(number(line, "rdc"), Some(2.0));
    assert_eq!(number(one, "vsreg1"), Some(0.0));
    assert_eq!(number(one, "nreg1"), None);
    assert_eq!(number(one, "rmpct1"), Some(80.0));
    assert_eq!(number(two, "rmpct2"), Some(90.0));
    let [_, rectifier, inverter] = kept(&model, "twotermdc", "D")[..] else {
        panic!("{:?}", model.source.records);
    };
    assert_eq!(number(rectifier, "ndr"), None);
    assert_eq!(number(rectifier, "xcapr"), Some(0.25));
    assert_eq!(number(inverter, "xcapi"), Some(0.75));
}

/// The records of the row `key` of `table`.
fn kept<'a>(model: &'a Converted, table: &str, key: &str) -> Vec<&'a SourceRecord> {
    let all = model.source.records.iter();
    all.filter(|r| r.table == table && r.key == key).collect()
}

fn number(record: &SourceRecord, column: &str) -> Option<f64> {
    record.fields.iter().find_map(|(name, v)| match v {
        Value::Number(v) if name == column => Some(*v),
        _ => None,
    })
}

/// A `.raw` file has no names for its columns: they are those of the same
/// file's `.rawx`, and so are the values.
#[test]
fn both_forms_of_version_35_keep_the_same() {
    for stem in [
        "IEEE_14_bus_completed_rev35",
        "IEEE_14_bus_nodeBreaker_rev35",
    ] {
        let of = |ending: &str| convert(&format!("{stem}.{ending}")).source.records;
        let (raw, rawx) = (of("raw"), of("rawx"));
        assert_eq!(raw.len(), rawx.len(), "{stem}");
        for (a, b) in raw.iter().zip(&rawx) {
            assert_eq!(
                (&a.table, &a.key, &a.objects),
                (&b.table, &b.key, &b.objects)
            );
            for (name, value) in &a.fields {
                let other = b.fields.iter().find(|(n, _)| n == name);
                // A GNE device's values are lines in one and columns in the other.
                if a.table != "gne" {
                    assert_eq!(
                        other.map(|(_, v)| v),
                        Some(value),
                        "{stem} {} {name}",
                        a.key
                    );
                }
            }
        }
    }
}

/// The power drawn is that of the machine's circuit at the bus's voltage.
#[test]
fn an_induction_machine_draws_what_its_circuit_says() {
    let of = |induction| {
        Raw {
            bus: TWO_BUSES,
            machine: SWING,
            branch: "1,2,'1',0.01,0.1,0.02",
            induction,
            ..Raw::default()
        }
        .convert()
    };
    let drawn = |ds: &CimDataset| {
        let m = only(ds, "AsynchronousMachine");
        let [p, q] = ["p", "q"].map(|a| value(m, &format!("RotatingMachine.{a}")));
        assert_eq!(flow_of(ds, m), Some((p, q)));
        (p, q)
    };
    // At no load only the stator and the magnetising reactance carry current.
    let (_, ds) = of("2,'1',1,1,0,1,1,1,1,2,15,0,1,0,1,1,1,1,1,0,0.076,3.124,0.0085,0.0915");
    let (p, q) = drawn(&ds);
    assert!(
        p.abs() < 1e-4 && (q - 15.0 * 0.98 * 0.98 / 3.2).abs() < 1e-4,
        "{p} {q}"
    );
    let m = only(&ds, "AsynchronousMachine");
    assert_eq!(value(m, "RotatingMachine.ratedS"), 15.0);

    // Without losses in the stator, the air gap has all of P, and the shaft
    // that without the slip: the slip follows, and the circuit's current.
    for set in [12.0, -12.0] {
        let text =
            format!("2,'1',1,1,0,1,1,1,1,1,15,100,1,{set},1,1,1,1,1,0,0.076,3.124,0.0085,0.0915");
        let (_, ds) = of(text.leak());
        let (p, q) = drawn(&ds);
        let s = 1.0 - set / p;
        assert!(s * set > 0.0 && s.abs() < 0.02, "{s}");
        let rotor = C(0.0085 / s, 0.0915);
        let magnetising = C(0.0, 3.124);
        let z = C(0.0, 0.076) + rotor * magnetising / (rotor + magnetising);
        let v = 0.98 * 110.0 / 100.0;
        let drawn = C(15.0 * v * v, 0.0) / C(z.0, -z.1);
        assert!((drawn.0 - p).abs() < 1e-5 && (drawn.1 - q).abs() < 1e-5);
    }
    // The set power is the electrical one here.
    let (_, ds) = of("2,'1',1,1,0,1,1,1,1,1,15,0,2,12,1,1,1,1,1,0.01,0.076,3.124,0.0085,0.0915");
    assert!((drawn(&ds).0 - 12.0).abs() < 1e-6);

    // A design class alone, and more than the machine can pull.
    for induction in [
        "2,'1',1,1,2,1,1,1,1,1,15,0,1,10",
        "2,'1',1,1,0,1,1,1,1,1,15,0,1,100,1,1,1,1,1,0,0.076,3.124,0.0085,0.0915",
    ] {
        let (model, ds) = of(induction);
        assert_eq!(drawn(&ds).1, 0.0);
        assert!(model.notes.iter().any(|n| n.contains("Q is unknown")));
    }
}

#[test]
fn what_has_no_place_is_counted() {
    let (model, _) = Raw {
        bus: TWO_BUSES,
        machine: "1,'1',50,10,99,-99,1.02,0,100,0.01,0.3,0,0,1,1,100,80,10,1,0.6,2,0.4",
        branch: "1,2,'1',0.01,0.1,0.02",
        switched: "2,2,1,1,1.05,0.95,0,100,'',10,2,10,1,5",
        ..Raw::default()
    }
    .convert();
    for what in [
        "1 set(s) of owners' shares",
        "1 switched shunt(s) whose blocks switch in any combination",
    ] {
        assert!(
            model.notes.iter().any(|n| n.starts_with(what)),
            "{what}: {:?}",
            model.notes
        );
    }
}

#[test]
fn substations_of_version_35_keep_their_names() {
    let (_, ds) = decode(&convert("twoSubstations_rev35.raw"));
    let mut names: Vec<&str> = of_type(&ds, "Substation")
        .into_iter()
        .map(|s| s.get_str("IdentifiedObject.name").unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["S1", "S2"]);
}

#[test]
fn version_35_has_switches_between_buses() {
    let text = "@!IC,SBASE,REV\n0,100,35,0,1,50\nT1\nT2\nGENERAL, THRSHZ=0.0001\n0 / SYSTEM\n\
        1,'A',110,3\n@! a comment\n2,'B',110,1\n0 /BUS\n0\n0\n0\n0 /BRANCH\n\
        1,2,'1',0.0001,0,0,0,0,0,0,0,0,0,0,0,0,0,1,1,3,'Q1'\n0 / SWITCHES\n";
    let model = cimimport::psse("t.raw", text.as_bytes(), &Options::default()).unwrap();
    let (_, ds) = decode(&model);
    let q = only(&ds, "Disconnector");
    assert_eq!(q.get_str("IdentifiedObject.name"), Some("Q1"));
    assert_eq!(q.get_bool("Switch.open"), Some(true));
    assert_eq!(q.get_bool("Switch.normalOpen"), Some(false));
}

/// The same grid in both formats, with every kind of table that is read.
#[test]
fn rawx_is_version_35_as_json() {
    let raw = "0,100,35,0,1,50\nTWICE\nTHE SAME\nGENERAL, THRSHZ=0.0001\n0 / SYSTEM\n\
        1,'A',110,3,1,1,1,1.02,0,1.1,0.9,1.15,0.85\n2,'B',110,1,1,1,1,0.98,-3\n\
        3,'C',20,2,1,1,1,1.01,-2\n4,'D',110,1,2,1,1,0.99,-4\n5,'E',110,1,2,1,1,0.99,-4\n0 /BUS\n\
        2,'1',1,1,1,30,10,1,2,3,4,1,1,0,5,1,1,'V'\n0 /LOAD\n\
        4,'1',1,0.5,-12\n0 /FIXED SHUNT\n\
        1,'1',50,10,99,-99,1.02,0,0,100,0.01,0.2,0,0,1,1,100,80,10,0,1,0.5,2,0.5\n\
        3,'G',10,1,9,-9,1.01,0,0,20,0,1,0,0,1,1,100,15,0,0,1,1\n0 /GENERATOR\n\
        1,2,'1',0.01,0.1,0.02,'L12',100,110,120,0,0,0,0,0,0,0,0,0,0,0,0,0,1\n\
        2,4,'1',0.01,0.1,0.02,'',90\n0 /BRANCH\n\
        4,5,'1',0.0001,0,0,0,0,0,0,0,0,0,0,0,0,1,1,1,3,'Q45'\n0 / SWITCHES\n\
        2,3,0,'1',1,1,1,0,0,2,'T23',1,1,1\n0.005,0.12,100\n\
        1.01,110,0,40,45,50,0,0,0,0,0,0,0,0,0,1,2,0,1.1,0.9,1.02,0.98,17,1\n1,20\n\
        1,2,3,'3',1,1,1,0,0,2,'T123',1,1,1\n0,0.1,100,0,0.2,100,0,0.15,100,1,0\n\
        1,110,0,30\n1,110,0,31\n1,20,0,32\n0 /TRANSFORMER\n\
        1,1,-5,1,'NORTH'\n2,0,5,1,'SOUTH'\n0 /AREA\n\
        'LCC',1,5,20,100,0,0,0.1,'I'\n1,1,20,10,0,5,110,0.4,1,1.1,0.9,0.0125\n\
        4,1,20,15,0,5,110,0.4,1,1.1,0.9,0.0125\n0 /LCC\n\
        'VSC',1,0.5,1,1\n1,1,1,100,1,10,0.1,5,50,0,1,30,-30,0,0,100\n\
        4,2,2,-10,0.99,10,0.1,5,50,0,1,30,-30,0,0,90\n0 /VSC\n\
        1,0.9,1.1,0,1,1,0,1.1,1.2,0,0,0,0\n0 /CORRECTION\n\
        'MT',2,2,1,1,1,0,0\n1,1,20,10,0,5,110,0.4,1,1.1,0.9,0.0125,100\n\
        4,1,20,15,0,5,110,0.4,1,1.1,0.9,0.0125,-10\n1,1,1,1,'N1',0,0,1\n2,4,1,1,'N2',0,0,1\n\
        1,2,'1',1,4,0\n0 /MULTI-TERMINAL\n\
        1,4,'&1',1,2\n0 /MULTI-SECTION\n1,'Z'\n0 /ZONE\n1,2,'1',5\n0 /TRANSFER\n1,'O'\n0 /OWNER\n\
        'SVC',2,0,1,0,0,0.98,40,9999,0.9,1.1,1,0,0.05,100,1,0,0,0,0,0,''\n0 /FACTS\n\
        5,'1',1,0,1,1.05,0.95,0,0,100,'',10,1,2,10\n0 /SWITCHED SHUNT\n0 /GNE\n\
        4,'1',1,1,0,2,1,1,1,2,15,0,1,12,1,1,1,1,1,0,0.076,3.124,0.0085,0.0915\n0 /INDUCTION\n\
        1,'NORTH',50.5,8.5,0.1\n1,'N1',1,1,1,0\n2,'N2',2,1,1,0\n0 /NODE\n1,2,'1','CB',2,1,1\n0 /SWITCH\n\
        1,1,'M','1'\n0 /TERMINAL\n0 /SUBSTATION\nQ\n";
    let rawx = r#"{"general": {"version": "35.5"}, "network": {
        "caseid": {"fields": ["title1", "title2", "ic", "sbase", "rev"], "data": ["TWICE", "THE SAME", 0, 1.0E+02, 35]},
        "rating": {"fields": ["irate", "name", "desc"], "data": [[1, "RATE1", "A"]]},
        "bus": {"fields": ["ibus", "name", "baskv", "ide", "area", "zone", "owner", "vm", "va", "nvhi", "nvlo", "evhi", "evlo"], "data": [
            [1, "A", 110, 3, 1, 1, 1, 1.02, 0, 1.1, 0.9, 1.15, 0.85], [2, "B", 110, 1, 1, 1, 1, 0.98, -3, null, null, null, null],
            [3, "C", 20, 2, 1, 1, 1, 1.01, -2], [4, "D", 110, 1, 2, 1, 1, 0.99, -4], [5, "E", 110, 1, 2, 1, 1, 0.99, -4]]},
        "load": {"fields": ["ibus", "loadid", "pl", "ql", "ip", "iq", "yp", "yq", "dgenm", "dgenp", "dgenq", "name"], "data": [[2, "1", 30, 10, 1, 2, 3, 4, 1, 5, 1, "x"]]},
        "fixshunt": {"fields": ["ibus", "shntid", "gl", "bl"], "data": [[4, "1", 0.5, -12]]},
        "generator": {"fields": ["ibus", "machid", "pg", "qg", "qt", "qb", "vs", "mbase", "zr", "zx", "pt", "pb", "o1", "f1", "o2", "f2"], "data": [
            [1, "1", 50, 10, 99, -99, 1.02, 100, 0.01, 0.2, 80, 10, 1, 0.5, 2, 0.5], [3, "G", 10, 1, 9, -9, 1.01, 20, 0, 1, 15, 0, 1, 1, 0, 1]]},
        "acline": {"fields": ["ibus", "jbus", "ckt", "rpu", "xpu", "bpu", "name", "rate1", "rate2", "rate3", "stat"], "data": [
            [1, 2, "1", 0.01, 0.1, 0.02, "L12", 100, 110, 120, 1], [2, 4, "1", 0.01, 0.1, 0.02, "", 90, null, null, 1]]},
        "sysswd": {"fields": ["ibus", "jbus", "ckt", "xpu", "stat", "nstat", "stype", "name"], "data": [[4, 5, "1", 0.0001, 1, 1, 3, "Q45"]]},
        "transformer": {"fields": ["ibus", "jbus", "kbus", "ckt", "cw", "cz", "cm", "name", "stat", "r1_2", "x1_2", "sbase1_2", "r2_3", "x2_3", "sbase2_3", "r3_1", "x3_1", "sbase3_1",
            "windv1", "nomv1", "ang1", "wdg1rate1", "wdg1rate2", "wdg1rate3", "cod1", "cont1", "rma1", "rmi1", "vma1", "vmi1", "ntp1", "tab1", "windv2", "nomv2", "wdg2rate1", "windv3", "nomv3", "wdg3rate1"], "data": [
            [2, 3, 0, "1", 1, 1, 1, "T23", 1, 0.005, 0.12, 100, null, null, null, null, null, null, 1.01, 110, 0, 40, 45, 50, 1, 2, 1.1, 0.9, 1.02, 0.98, 17, 1, 1, 20],
            [1, 2, 3, "3", 1, 1, 1, "T123", 1, 0, 0.1, 100, 0, 0.2, 100, 0, 0.15, 100, 1, 110, 0, 30, null, null, null, null, null, null, null, null, null, null, 1, 110, 31, 1, 20, 32]]},
        "area": {"fields": ["iarea", "isw", "pdes", "ptol", "arname"], "data": [[1, 1, -5, 1, "NORTH"], [2, 0, 5, 1, "SOUTH"]]},
        "twotermdc": {"fields": ["name", "mdc", "rdc", "setvl", "vschd", "ipr", "nbr", "anmxr", "anmnr", "rcr", "xcr", "ebasr", "trr", "tapr", "tmxr", "tmnr", "stpr", "ipi", "nbi", "anmxi", "anmni", "rci", "xci", "ebasi", "tri", "tapi", "tmxi", "tmni", "stpi"],
            "data": [["LCC", 1, 5, 20, 100, 1, 1, 20, 10, 0, 5, 110, 0.4, 1, 1.1, 0.9, 0.0125, 4, 1, 20, 15, 0, 5, 110, 0.4, 1, 1.1, 0.9, 0.0125]]},
        "vscdc": {"fields": ["name", "mdc", "rdc", "ibus1", "type1", "mode1", "dcset1", "acset1", "aloss1", "bloss1", "minloss1", "smax1", "maxq1", "minq1", "rmpct1", "ibus2", "type2", "mode2", "dcset2", "acset2", "aloss2", "bloss2", "minloss2", "smax2", "maxq2", "minq2", "rmpct2"],
            "data": [["VSC", 1, 0.5, 1, 1, 1, 100, 1, 10, 0.1, 5, 50, 30, -30, 100, 4, 2, 2, -10, 0.99, 10, 0.1, 5, 50, 30, -30, 90]]},
        "impcor": {"fields": ["itable", "tap", "refact", "imfact"], "data": [[1, 0.9, 1.1, 0], [1, 1, 1, 0], [1, 1.1, 1.2, 0]]},
        "ntermdc": {"fields": ["name", "nconv", "ndcbs", "ndcln", "mdc", "vconv"], "data": [["MT", 2, 2, 1, 1, 1]]},
        "ntermdcconv": {"fields": ["name", "ib", "n", "angmx", "angmn", "rc", "xc", "ebas", "tr", "tap", "tpmx", "tpmn", "tstp", "setvl"], "data": [
            ["MT", 1, 1, 20, 10, 0, 5, 110, 0.4, 1, 1.1, 0.9, 0.0125, 100], ["MT", 4, 1, 20, 15, 0, 5, 110, 0.4, 1, 1.1, 0.9, 0.0125, -10]]},
        "ntermdcbus": {"fields": ["name", "idc", "ib", "area", "zone", "dcname", "idc2"], "data": [["MT", 1, 1, 1, 1, "N1", 0], ["MT", 2, 4, 1, 1, "N2", 0]]},
        "ntermdclink": {"fields": ["name", "idc", "jdc", "dcckt", "met", "rdc", "ldc"], "data": [["MT", 1, 2, "1", 1, 4, 0]]},
        "msline": {"fields": ["ibus", "jbus", "mslid", "met", "dum1"], "data": [[1, 4, "&1", 1, 2]]},
        "zone": {"fields": ["izone", "zoname"], "data": [[1, "Z"]]},
        "iatrans": {"fields": ["arfrom", "arto", "trid", "ptran"], "data": [[1, 2, "1", 5]]},
        "owner": {"fields": ["iowner", "owname"], "data": [[1, "O"]]},
        "facts": {"fields": ["name", "ibus", "jbus", "mode", "vset", "shmx", "fcreg"], "data": [["SVC", 2, 0, 1, 0.98, 40, 0]]},
        "swshunt": {"fields": ["ibus", "shntid", "modsw", "adjm", "stat", "vswhi", "vswlo", "swreg", "binit", "name", "s1", "n1", "b1"], "data": [[5, "1", 1, 0, 1, 1.05, 0.95, 0, 10, "S", 1, 2, 10]]},
        "gne": {"fields": ["name", "model", "nterm"], "data": []},
        "indmach": {"fields": ["ibus", "imid", "name", "bc", "mbase", "ratekv", "pcode", "pset", "xa", "xm", "r1", "x1"], "data": [[4, "1", "M", 2, 15, 0, 1, 12, 0.076, 3.124, 0.0085, 0.0915]]},
        "sub": {"fields": ["isub", "name", "lati", "long", "srg"], "data": [[1, "NORTH", 50.5, 8.5, 0.1]]},
        "subnode": {"fields": ["isub", "inode", "name", "ibus"], "data": [[1, 1, "N1", 1], [1, 2, "N2", 2]]},
        "subswd": {"fields": ["isub", "inode", "jnode", "swdid"], "data": [[1, 1, 2, "1"]]}
    }}"#;
    let [a, b] = [raw, rawx].map(|text| {
        let case = parse::parse(text.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        let model = cimimport::psse("t", text.as_bytes(), &Options::default()).unwrap();
        (case, model)
    });
    // Every kind of record is there, so that none is the same for being lost.
    assert!(a.0.dc_lines.len() == 1 && a.0.vsc_lines.len() == 1);
    assert!(a.0.multi_terminals.len() == 1 && a.0.corrections[&1].len() == 3);
    assert!(a.0.facts.len() == 1 && a.0.induction.len() == 1 && a.0.substations.len() == 1);
    assert!(a.0.switched_shunts.len() == 1 && a.0.switches.len() == 1);
    assert_eq!(a.1.notes, b.1.notes);
    assert_eq!(a.1.files, b.1.files);
}

#[test]
fn what_rawx_cannot_say_is_an_error() {
    let of = |network: &str| {
        let text = format!(
            r#"{{"network": {{"caseid": {{"fields": ["ic", "sbase", "rev"], "data": [0, 100, 35]}}, {network}}}}}"#
        );
        parse::parse(text.as_bytes())
    };
    let error = |network: &str| of(network).expect_err("it is read").to_string();
    let bus = |columns: &str, row: &str| {
        error(&format!(
            r#""bus": {{"fields": [{columns}], "data": [[1], [{row}]]}}"#
        ))
    };
    assert_eq!(
        bus(r#""ibus", "vm""#, r#"2, "high""#),
        "row 2, bus data: column vm is no number: high"
    );
    assert!(bus(r#""ibus", "vm""#, "null, 1").contains("column ibus has no bus number"));
    assert!(bus(r#""ibus""#, "2, 1").contains("2 value(s) in row 2 and 1 column(s)"));
    assert!(bus(r#""ibus", "vm""#, "2, [1]").contains("column vm is no value"));
    // What is not known is counted.
    let case = of(
        r#""bus": {"fields": ["ibus"], "data": [[1]]}, "new": {"fields": ["a"], "data": [[1], [2]]}"#,
    );
    assert_eq!(
        case.unwrap()
            .unread
            .iter()
            .map(|(what, rows)| (*what, rows.len()))
            .collect::<Vec<_>>(),
        [("row(s) of tables that are not known", 2)]
    );

    // One column may stand for all ratings, with others after it.
    let case = of(
        r#""bus": {"fields": ["ibus"], "data": [[1], [2]]}, "acline":
        {"fields": ["ibus", "jbus", "ckt", "rsetnam", "stat"], "data": [[1, 2, "1", 70, 80, 90, 0]]}"#,
    );
    let branch = &case.unwrap().branches[0];
    assert!(branch.rates == [70.0, 80.0, 90.0] && !branch.on);
    // The header needs no more than the version.
    let least = r#"{"network": {"caseid": {"fields": ["rev"], "data": [35]},
        "bus": {"fields": ["ibus"], "data": [[1]]}}}"#;
    assert_eq!(parse::parse(least.as_bytes()).unwrap().base_mva, 100.0);

    let error = |text: &str| parse::parse(text.as_bytes()).unwrap_err().to_string();
    assert!(error("{").contains("no JSON"));
    assert!(error("{}").contains("without a network"));
    let version =
        r#"{"network": {"caseid": {"fields": ["ic", "sbase", "rev"], "data": [0, 100, 36]}}}"#;
    assert!(error(version).contains("version 36"));
}

#[test]
fn names_need_not_be_utf_8() {
    let raw = Raw {
        bus: "1,'KOELN',110,3\n2,'BONN',110,1",
        machine: SWING,
        branch: "1,2,'1',0.01,0.1,0.02",
        ..Raw::default()
    };
    let mut bytes = raw.text().into_bytes();
    let at = bytes.windows(5).position(|w| w == b"KOELN").unwrap();
    bytes.splice(at..at + 5, *b"K\xd6LN");
    let model = cimimport::psse("t.raw", &bytes, &Options::default()).unwrap();
    assert!(model.files[0].1.contains("KÖLN"));
}

#[test]
fn what_cannot_be_read_says_why() {
    let error = |bytes: &[u8]| {
        cimimport::psse("t.raw", bytes, &Options::default())
            .expect_err("it converts")
            .to_string()
    };
    assert!(error(b"").contains("not a PSS/E"));
    assert!(error(&[0xff, 0xd8, 0x00, 0x12, 0x80]).contains("camera"));
    assert!(error(b"0,100,34,0,0,50\n\n\n1,'A',110,3\n").contains("version 34"));
    assert!(error(b"0,100 / 1987\n\n\n1,'A',110,3\n").contains("version 30 or older"));
    assert!(error(b"1,100,33\n\n\n1,'A',110,3\n").contains("IC"));
    assert!(error(b"0,100,33\n\n\n0\n").contains("no buses"));
    let raw = Raw {
        bus: "1,'A',110,3\n2,'B',11O,1",
        ..Raw::default()
    };
    assert_eq!(
        error(raw.text().as_bytes()),
        "line 5, bus data: column 3 is no number: 11O"
    );
    let raw = Raw {
        bus: TWO_BUSES,
        load: "7,'1',1,1,1,30,8",
        ..Raw::default()
    };
    assert!(error(raw.text().as_bytes()).contains("load data name bus 7"));
    let raw = Raw {
        bus: TWO_BUSES,
        transformer: "1,2,0,'1',1,1,1\n0.01,0.1,100\n1,0".into(),
        ..Raw::default()
    };
    let message = error(raw.text().as_bytes());
    assert!(
        message.contains("transformer data: 2 more line(s)"),
        "{message}"
    );
    let raw = Raw {
        bus: TWO_BUSES,
        transformer: "1,2,0,'1',4,1,1\n0.01,0.1,100\n1,0\n1,0".into(),
        ..Raw::default()
    };
    assert!(error(raw.text().as_bytes()).contains("CW is 4"));
    assert!(matches!(
        cimimport::psse("t.raw", b"0,100,29,0,0,50\n", &Options::default()),
        Err(PsseError::Version(_))
    ));
}
