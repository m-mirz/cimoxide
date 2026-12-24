//! PSS/E files from benchmark-grids (`powsybl-psse/`, a submodule) converted to
//! CGMES: read back, validated, and checked against the voltages each file
//! stores and against the network powsybl makes of it.

use std::collections::{BTreeMap, HashMap};
use std::ops::{Add, Div, Mul, Neg, Sub};
use std::path::PathBuf;

use cimimport::psse::map::{dc_powers, normalise};
use cimimport::psse::parse::{self, Case};
use cimimport::{Converted, Options, PsseError};
use cimmodel::{CimDataset, Element};

const FILES: [&str; 10] = [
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
];

fn read(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../benchmark-grids/powsybl-psse")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; benchmark-grids is a submodule: git submodule update --init benchmark-grids",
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
    let bus_of: HashMap<String, u64> = of_type(ds, "TopologicalNode")
        .into_iter()
        .filter_map(|tn| {
            let n = tn
                .get_str("IdentifiedObject.description")?
                .strip_prefix("PSS/E bus ")?;
            Some((tn.mrid().to_string(), n.parse().unwrap()))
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

/// The largest mismatch in P at any bus, and in Q at the buses of type 1.
fn worst(case: &Case, off: &BTreeMap<u64, C>, except: &[u64]) -> f64 {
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
        .fold(0.0, f64::max)
}

// --- The files ---

/// The SHACL violations by rule, warnings and advisories left out.
fn violations(files: Vec<CimDataset>) -> BTreeMap<String, usize> {
    let cfg = cimvalidation::combined_config(&files, None, None, false, false, Vec::new());
    let mut by_rule = BTreeMap::new();
    for v in cimvalidation::validate_files(files, &cfg) {
        if v.severity.ends_with("Violation") {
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
        assert_eq!(model.files.len(), 4, "{name}");
        let case = parse::parse(&read(name)).unwrap();
        let (files, ds) = decode(&model);
        let count = |c: &str| of_type(&ds, c).len();
        assert_eq!(count("BusbarSection"), case.buses.len(), "{name}");
        assert_eq!(count("SynchronousMachine"), case.machines.len(), "{name}");
        let dc = if name.contains("completed") || name.contains("300") {
            2
        } else {
            0
        };
        assert_eq!(
            count("EnergyConsumer") + count("EquivalentInjection"),
            case.loads.len() + dc,
            "{name}"
        );
        assert_eq!(
            count("ACLineSegment") + count("SeriesCompensator") + count("PowerTransformer"),
            case.branches.len() + case.transformers.len(),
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
        ("IEEE_14_bus_completed_rev35.raw", 0.02, &[12, 14]),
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
    switched: &'static str,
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
            "", // VSC
            "", // impedance correction
            "", // multi-terminal
            "", // multi-section
            "", // zone
            "", // transfer
            "", // owner
            "", // FACTS
            self.switched,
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
