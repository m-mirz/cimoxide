//! What is at one node: machines, external grids, loads, shunts.
//!
//! PowerFactory counts what a generator gives and what a load takes as
//! positive; CGMES counts what any equipment takes.
//!
//! A machine that holds its voltage has a reactive power only in the load
//! flow's results, and one that balances the grid an active one: the SV has
//! those where the file has them (`m:P:bus1`), and none otherwise.

use super::map::{BALANCED, End, Map};
use super::parse::Object;
use crate::grid::{
    BY_PHASE, Machine, UNLIMITED, band, capability_curve, injection_values, load, load_response,
    machine_values, parts_by_phase, positive, shunt_sections, terminal,
};
use crate::psse::{motor, parse::InductionMachine};

/// The least of a compensator's two ratings, Mvar: CGMES has them in ohms, where
/// nothing is without end.
const LEAST_RATING: f64 = 1e-3;

type Y = (f64, f64);

fn inverse((re, im): Y) -> Y {
    let square = re * re + im * im;
    (re / square, -im / square)
}

fn series(a: Y, b: Y) -> Y {
    (a.0 + b.0, a.1 + b.1)
}

/// The MW and Mvar of the two values `mode` says are given, of the columns
/// `p`, `q`, `s` and `cos` in this order. The rest of them may be out of date.
fn power(o: &Object, mode: &str, [p, q, s, cos]: [&str; 4]) -> (f64, f64) {
    let [p, q, s, cos] = [p, q, s, cos].map(|c| o.num(c));
    let sign = match q {
        Some(q) if q != 0.0 => q.signum(),
        _ if o.is("pf_recap") => -1.0,
        _ => 1.0,
    };
    let other = |whole: f64, part: f64| (whole * whole - part * part).max(0.0).sqrt();
    let computed = match (mode, p, q, s, cos) {
        ("PC", Some(p), _, _, Some(cos)) if cos > 0.0 => {
            Some((p, sign * p.abs() * other(1.0, cos) / cos))
        }
        ("SC", _, _, Some(s), Some(cos)) => Some((s * cos, sign * s.abs() * other(1.0, cos))),
        ("SP", Some(p), _, Some(s), _) => Some((p, sign * other(s, p))),
        ("SQ", _, Some(q), Some(s), _) => Some((other(s, q), q)),
        ("QC", _, Some(q), _, Some(cos)) if cos < 1.0 => Some((q.abs() * cos / other(1.0, cos), q)),
        _ => None,
    };
    computed.unwrap_or((p.unwrap_or(0.0), q.unwrap_or(0.0)))
}

/// What drives a machine, by its category, which is in PowerFactory's language.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Wind,
    Water,
    Sun,
    Nuclear,
    Fuel,
    Storage,
    Unknown,
}

fn source(o: &Object) -> Source {
    let category = o.text("cCategory").unwrap_or_default().to_lowercase();
    let words: [(Source, &[&str]); 6] = [
        (Source::Wind, &["wind", "eólic", "eolic"]),
        (
            Source::Water,
            &["hydro", "hidro", "wasser", "water", "pump"],
        ),
        (Source::Sun, &["photo", "foto", "solar", "pv"]),
        (Source::Nuclear, &["nucl", "kern"]),
        (
            Source::Fuel,
            &[
                "coal", "gas", "oil", "diesel", "therm", "term", "kohle", "öl", "lignite", "peat",
                "bio", "waste", "müll", "carb",
            ],
        ),
        (
            Source::Storage,
            &["storage", "batter", "speicher", "almacen"],
        ),
    ];
    let found = words
        .iter()
        .find(|(_, words)| words.iter().any(|w| category.contains(w)));
    found.map_or(Source::Unknown, |(source, _)| *source)
}

/// What a load that is not symmetric takes at each phase, where the file says.
fn load_phases(o: &Object, mode: &str, scale: f64) -> Option<[(f64, f64); 3]> {
    let there = |f: &str| o.num(&format!("plini{f}")).is_some();
    if !o.is("i_sym") || !["r", "s", "t"].into_iter().all(there) {
        return None;
    }
    Some(["r", "s", "t"].map(|f| {
        let columns = ["plini", "qlini", "slini", "coslini"].map(|c| format!("{c}{f}"));
        let (p, q) = power(o, mode, columns.each_ref().map(String::as_str));
        (p * scale, q * scale)
    }))
}

impl Map<'_> {
    /// Equipment of `class` at one node, with its terminal and whether it is on.
    fn at_node(
        &mut self,
        i: usize,
        class: &str,
        what: &str,
    ) -> Option<(String, String, End, bool)> {
        let [end] = self.sides::<1>(i, what)?;
        let on = self.on(i, &[end]);
        let vl = self.place(end.point).vl.clone();
        let id = self.equipment(i, class, &vl, on);
        let key = self.keys[i].clone();
        let t = self.connect((i, &id, &key), (0, 1), end, on);
        Some((id, t, end, on))
    }

    /// The flow at `terminal`: the load flow's, `sign` times what the file has,
    /// or `set`, where it is no result of one.
    fn flow(&mut self, i: usize, terminal: &str, on: bool, sign: f64, set: Option<(f64, f64)>) {
        let o = self.object(i);
        let result = o.num("m:P:bus1").zip(o.num("m:Q:bus1"));
        let result = result.map(|(p, q)| (sign * p, sign * q));
        if !on {
            self.sv.flow.push((terminal.to_string(), 0.0, 0.0));
        } else if let Some((p, q)) = result.or(set) {
            self.sv.flow.push((terminal.to_string(), p, q));
        } else if !self.volts.is_empty() {
            self.note(
                "machine(s) and external grid(s) whose power in the load flow the file does not \
                 have: none is in the SV",
            );
        }
    }

    pub(super) fn injections(&mut self) {
        self.synchronous();
        self.converters();
        self.asynchronous();
        self.external();
        self.sources();
        for i in self.of("ElmLod") {
            self.load(i, None);
        }
        for i in self.of("ElmLodmv") {
            self.load(i, Some(["pgini", "qgini", "sgini", "cosgini"]));
        }
        self.shunts();
        self.compensators();
    }

    /// The control of a machine that holds the voltage at `end`.
    fn regulate(&mut self, id: &str, end: End, set: Option<f64>, on: bool) {
        match set {
            Some(set) if positive(set) => {
                let kv = self.place(end.point).kv;
                let control = self.holds(end, set * kv);
                let b = &mut self.b;
                b.link(id, "RegulatingCondEq.RegulatingControl", &control);
                b.flag(id, "RegulatingCondEq.controlEnabled", on);
            }
            _ => self.b.flag(id, "RegulatingCondEq.controlEnabled", false),
        }
    }

    /// The active power limits of `n` machines of `mva` with output `p`.
    fn p_limits(&self, i: usize, n: f64, mva: f64, cos: f64, p: f64, motor: bool) -> [f64; 2] {
        let o = self.object(i);
        let limit = |column: &str| o.num(column).filter(|v| v.abs() < UNLIMITED).map(|v| v * n);
        let rated = mva * cos;
        let (low, high) = if motor { (-rated, 0.0) } else { (0.0, rated) };
        let low = limit("Pmin_uc").unwrap_or(low);
        let high = limit("Pmax_uc").filter(|h| *h > low).unwrap_or(high);
        [low.min(p), high.max(p)]
    }

    fn synchronous(&mut self) {
        for i in self.of("ElmSym") {
            let Some((id, t, end, on)) = self.at_node(i, "SynchronousMachine", "machine(s)") else {
                continue;
            };
            let o = self.object(i);
            let place = self.place(end.point).clone();
            let n = o.int("ngnum").unwrap_or(1).max(1) as f64;
            let motor = o.is("i_mot");
            let sign = if motor { -1.0 } else { 1.0 };
            let columns = ["pgini", "qgini", "sgini", "cosgini"];
            let (p, q) = power(o, o.text("mode_inp").unwrap_or("DEF"), columns);
            let (p, q) = (sign * p * n, sign * q * n);

            let plate = self.refer(i, "typ_id", "TypSym").map(|t| self.object(t));
            let mva = plate.and_then(|t| t.positive("sgn"));
            if mva.is_none() {
                self.note("machine(s) without a type, rated at their output");
            }
            let mva = mva.map_or(p.hypot(q).max(1.0), |mva| mva * n);
            let of = |column: &str| plate.and_then(|t| t.num(column));
            let cos = of("cosn").filter(|c| *c > 0.0).unwrap_or(1.0);
            let [pmin, pmax] = self.p_limits(i, n, mva, cos, p, motor);

            // Limits in Mvar or per unit of the rating, of the type or its own.
            let limit = |per_unit: &str, mvar: &str| {
                let own = o.num(per_unit).map(|q| q * mva);
                let typed = of(mvar).map(|q| q * n).or(of(per_unit).map(|q| q * mva));
                if o.is("iqtype") {
                    typed.or(own)
                } else {
                    own.or(typed)
                }
            };
            let low = limit("q_min", "Q_min").unwrap_or(-mva);
            let high = limit("q_max", "Q_max").unwrap_or(mva);
            if low > high {
                self.note("machine(s) with a least reactive power above the highest: swapped");
            }
            let holds = o.text("av_mode") == Some("constv") || o.is("iv_mode");
            let reference = o.is("ip_ctrl") || o.text("bustp") == Some("SL");
            let curve = self.capability(i, n);
            let (low, high) = match &curve {
                Some((_, low, high)) => (*low, *high),
                // No range at all is one never filled in, where the machine is to
                // hold a voltage with it.
                None if low == high && (holds || reference) => {
                    self.note("machine(s) without a range of reactive power given their rating's");
                    (-mva, mva)
                }
                None => (low.min(high), low.max(high)),
            };

            if o.text("av_mode") == Some("vdroop") {
                self.lose(
                    i,
                    "machine(s) with a voltage droop written with constant reactive power",
                );
            }
            let name = self.name(i);
            let class = match source(o) {
                Source::Wind => "WindGeneratingUnit",
                Source::Water => "HydroGeneratingUnit",
                Source::Sun => "SolarGeneratingUnit",
                Source::Nuclear => "NuclearGeneratingUnit",
                Source::Fuel => "ThermalGeneratingUnit",
                Source::Storage | Source::Unknown => {
                    self.note(
                        "machine(s) written as thermal: the file does not say what drives them",
                    );
                    "ThermalGeneratingUnit"
                }
            };
            self.regulate(&id, end, o.num("usetp").filter(|_| holds), on);
            let b = &mut self.b;
            // At least the highest output, which CGMES checks against it.
            let rated = mva.max(pmax.abs()).max(pmin.abs());
            let kv = of("ugn").filter(|u| *u > 0.0).unwrap_or(place.kv);
            let machine = Machine {
                unit: class,
                substation: &place.substation,
                in_service: on,
                p_range: [pmin, pmax],
                p,
                q_range: [low, high],
                q,
                rated: [rated, kv],
                reference: reference && on,
            };
            machine_values(b, &id, (&self.keys[i], &name), &machine);
            if cos <= 1.0 {
                b.num(&id, "RotatingMachine.ratedPowerFactor", cos);
            }
            if let Some((curve, ..)) = &curve {
                b.link(
                    &id,
                    "SynchronousMachine.InitialReactiveCapabilityCurve",
                    curve,
                );
            }
            // Reactances per unit of the rating the model has, not of the type's.
            let base = rated / mva;
            if let Some(x) = of("xdsss").filter(|x| *x > 0.0) {
                self.short_circuit = true;
                self.note(
                    "machine(s) with short-circuit data, which do not say how the star point is \
                     earthed: a validation misses it",
                );
                let b = &mut self.b;
                b.num(&id, "SynchronousMachine.satDirectSubtransX", x * base);
                let r = of("rstr").unwrap_or(0.0) * kv * kv / mva;
                b.num(&id, "SynchronousMachine.r", r);
                for (attr, column) in [
                    ("satDirectSyncX", "xdsat"),
                    ("x0", "x0sy"),
                    ("r0", "r0sy"),
                    ("x2", "x2sy"),
                    ("r2", "r2sy"),
                ] {
                    if let Some(v) = of(column) {
                        b.num(&id, &format!("SynchronousMachine.{attr}"), v * base);
                    }
                }
                let rotor = match of("nslty") {
                    Some(1.0) => "salientPole1",
                    _ => "turboSeries1",
                };
                let rotor = format!("ShortCircuitRotorKind.{rotor}");
                b.value(&id, "SynchronousMachine.shortCircuitRotorType", &rotor);
            }
            if on && reference {
                self.references.push(self.root[end.point]);
            }
            let set = (!holds && !reference).then_some((-p, -q));
            self.flow(i, &t, on, -sign, set);
        }
    }

    /// The reactive power a machine can give by its active power, where the file
    /// has a curve: that, and its least and highest.
    fn capability(&mut self, i: usize, n: f64) -> Option<(String, f64, f64)> {
        let of = self.refer(i, "pQlimType", "IntQlim")?;
        let c = self.object(of);
        let [p, low, high] = ["cap_P", "cap_Qmn", "cap_Qmx"].map(|v| c.vector(v));
        let count = p.len().min(low.len()).min(high.len());
        if count < 2 {
            return None;
        }
        let key = format!("{}:capability", self.keys[i]);
        let points: Vec<[f64; 3]> = (0..count)
            .map(|k| [p[k], low[k].min(high[k]), low[k].max(high[k])].map(|v| v * n))
            .collect();
        let range = points.iter().fold((f64::MAX, f64::MIN), |range, p| {
            (range.0.min(p[1]), range.1.max(p[2]))
        });
        let class = "ReactiveCapabilityCurve";
        let curve = capability_curve(&mut self.b, class, &key, c.name(), points);
        Some((curve, range.0, range.1))
    }

    /// Static generators: whatever feeds in through power electronics.
    fn converters(&mut self) {
        for i in self.of("ElmGenstat") {
            let what = "static generator(s)";
            let Some((id, t, end, on)) = self.at_node(i, "PowerElectronicsConnection", what) else {
                continue;
            };
            let o = self.object(i);
            let kv = self.place(end.point).kv;
            let n = o.int("ngnum").unwrap_or(1).max(1) as f64;
            let scale = n * o.num("scale0").unwrap_or(1.0);
            let columns = ["pgini", "qgini", "sgini", "cosgini"];
            let (p, q) = power(o, o.text("mode_inp").unwrap_or("DEF"), columns);
            let (p, q) = (p * scale, q * scale);
            let mva = o.positive("sgn").map_or(p.hypot(q).max(1.0), |s| s * n);
            let cos = o.positive("cosn").unwrap_or(1.0);
            let [low, high] = self.p_limits(i, n, mva, cos, p, false);
            let mvar = |column: &str, or: f64| o.num(column).map_or(or, |q| q * n);
            let limits = [mvar("cQ_min", -mva), mvar("cQ_max", mva)];

            let mode = o.text("av_mode").unwrap_or("constq");
            let holds = mode == "constv" || mode == "vdroop";
            if mode == "vdroop" {
                self.lose(
                    i,
                    "static generator(s) with a voltage droop written as holding the voltage",
                );
            }
            if mode == "qpchar" {
                self.lose(
                    i,
                    "static generator(s) whose Q follows their P written with their present Q",
                );
            }
            let reference = o.is("ip_ctrl");
            self.regulate(&id, end, o.num("usetp").filter(|_| holds), on);
            let class = match source(o) {
                Source::Wind => "PowerElectronicsWindUnit",
                Source::Storage => "BatteryUnit",
                Source::Sun => "PhotoVoltaicUnit",
                _ => {
                    self.lose(
                        i,
                        "static generator(s) written as photovoltaic: the file does not say what \
                         they are, or CGMES has no other",
                    );
                    "PhotoVoltaicUnit"
                }
            };
            let (key, name) = (format!("{}:unit", self.keys[i]), self.name(i));
            let b = &mut self.b;
            let unit = b.add(class, &key, &name);
            b.link(
                &id,
                "PowerElectronicsConnection.PowerElectronicsUnit",
                &unit,
            );
            let vl = &self.places[self.points[end.point].term].vl;
            b.link(&unit, "Equipment.EquipmentContainer", vl);
            b.flag(&unit, "Equipment.inService", on);
            let low = if class == "BatteryUnit" {
                low.min(-high)
            } else {
                low
            };
            b.num(&unit, "PowerElectronicsUnit.minP", low);
            b.num(&unit, "PowerElectronicsUnit.maxP", high);
            if class == "BatteryUnit" {
                let state = match p {
                    p if p > 0.0 => "discharging",
                    p if p < 0.0 => "charging",
                    _ => "waiting",
                };
                let state = format!("BatteryStateKind.{state}");
                b.value(&unit, "BatteryUnit.batteryState", &state);
            }
            b.num(&id, "PowerElectronicsConnection.ratedS", mva);
            b.num(&id, "PowerElectronicsConnection.ratedU", kv);
            let [least, most] = [limits[0].min(limits[1]), limits[0].max(limits[1])];
            b.num(&id, "PowerElectronicsConnection.minQ", least);
            b.num(&id, "PowerElectronicsConnection.maxQ", most);
            b.num(&id, "PowerElectronicsConnection.p", -p);
            b.num(&id, "PowerElectronicsConnection.q", -q);
            self.at_one_phase(i, &id, end, (-p, -q));
            if on && reference {
                self.references.push(self.root[end.point]);
            }
            let set = (!holds && !reference).then_some((-p, -q));
            self.flow(i, &t, on, -1.0, set);
        }
    }

    fn asynchronous(&mut self) {
        for i in self.of("ElmAsm") {
            let what = "asynchronous machine(s)";
            let Some((id, t, end, on)) = self.at_node(i, "AsynchronousMachine", what) else {
                continue;
            };
            let o = self.object(i);
            let place = self.place(end.point).clone();
            let n = o.int("ngnum").unwrap_or(1).max(1) as f64;
            let motor = o.is("i_mot");
            // What it takes.
            let sign = if motor { 1.0 } else { -1.0 };
            let p = sign * o.or("pgini", 0.0) * n;
            let plate = self.refer(i, "typ_id", "TypAsm").map(|t| self.object(t));
            let of = |column: &str| plate.and_then(|t| t.positive(column));
            // A type's powers are in kVA and kW.
            let mva = of("sgn").map(|kva| kva / 1e3 * n);
            let kv = of("ugn").unwrap_or(place.kv);
            // One with a converter in its rotor or a set Q has the one it is set
            // to, and any other the one its circuit takes.
            let circuit = o.text("bustp") != Some("PQ") && o.int("idfig").unwrap_or(0) == 0;
            let computed = plate.zip(mva).filter(|_| circuit).and_then(|(plate, mva)| {
                // A second cage only where the rotor has two.
                let b = |c: &str| {
                    if plate.is("i_cage") {
                        plate.or(c, 999.0)
                    } else {
                        999.0
                    }
                };
                let machine = InductionMachine {
                    bus: 0,
                    id: String::new(),
                    on,
                    apparent: true,
                    mbase: mva,
                    rated_kv: kv,
                    electrical: true,
                    set: p,
                    ra: plate.or("rstr", 0.0),
                    xa: plate.or("xstr", 0.0),
                    xm: plate.or("xm", 0.0),
                    r1: plate.or("rrtrA", 999.0),
                    x1: plate.or("xrtrA", 999.0),
                    r2: b("rrtrB"),
                    x2: b("xrtrB"),
                    x3: plate.or("xmrtr", 0.0),
                    row: Vec::new(),
                };
                motor::power(&machine, self.vm(end.point) * place.kv / kv)
            });
            if circuit && computed.is_none() {
                self.note(
                    "asynchronous machine(s) without a circuit that gives their reactive power: it \
                     is the file's",
                );
            }
            let q = computed.map_or(sign * o.or("qgini", 0.0) * n, |[_, q]| q);
            let b = &mut self.b;
            b.num(&id, "RotatingMachine.ratedU", kv);
            b.num(
                &id,
                "RotatingMachine.ratedS",
                mva.unwrap_or(p.hypot(q).max(1.0)),
            );
            if let Some(cos) = of("cosn").filter(|c| *c <= 1.0) {
                b.num(&id, "RotatingMachine.ratedPowerFactor", cos);
            }
            b.num(&id, "RotatingMachine.p", p);
            b.num(&id, "RotatingMachine.q", q);
            let kind = if motor { "motor" } else { "generator" };
            let kind = format!("AsynchronousMachineKind.{kind}");
            b.value(&id, "AsynchronousMachine.asynchronousMachineType", &kind);
            b.flag(&id, "RegulatingCondEq.controlEnabled", false);
            if let Some((ratio, mw)) = of("aiazn").zip(of("pgn")) {
                self.short_circuit = true;
                let b = &mut self.b;
                b.num(&id, "AsynchronousMachine.iaIrRatio", ratio);
                b.num(
                    &id,
                    "AsynchronousMachine.ratedMechanicalPower",
                    mw / 1e3 * n,
                );
                b.num(
                    &id,
                    "AsynchronousMachine.efficiency",
                    of("effic").unwrap_or(100.0),
                );
                let pairs = of("nppol").unwrap_or(1.0) as i64;
                b.int(&id, "AsynchronousMachine.polePairNumber", pairs);
                b.flag(
                    &id,
                    "AsynchronousMachine.converterFedDrive",
                    o.int("idfig") > Some(0),
                );
                b.flag(&id, "AsynchronousMachine.reversible", false);
            }
            self.flow(i, &t, on, sign, Some((p, q)));
        }
    }

    /// External grids.
    fn external(&mut self) {
        for i in self.of("ElmXnet") {
            let what = "external grid(s)";
            let Some((id, t, end, on)) = self.at_node(i, "ExternalNetworkInjection", what) else {
                continue;
            };
            let o = self.object(i);
            let kv = self.place(end.point).kv;
            let kind = o.text("bustp").unwrap_or("SL");
            let (p, q) = (-o.or("pgini", 0.0), -o.or("qgini", 0.0));
            let reference = kind == "SL";
            if o.or("phiini", 0.0) != 0.0 {
                self.lose(
                    i,
                    "external grid(s) at another angle than 0, which CGMES has only in the SV",
                );
            }
            self.regulate(&id, end, o.num("usetp").filter(|_| kind != "PQ"), on);
            injection_values(&mut self.b, &id, (p, q), o.or("Kpf", 0.0), reference && on);
            if let Some(mva) = o.positive("snss") {
                self.short_circuit = true;
                let b = &mut self.b;
                let amps = |mva: f64| mva * 1e3 / (3f64.sqrt() * kv);
                let or = |column: &str, or: &str| o.num(column).or(o.num(or));
                for (end, mva, r, x0, r0) in [
                    ("max", mva, o.num("rntxn"), o.num("x0tx1"), o.num("r0tx0")),
                    (
                        "min",
                        o.positive("snssmin").unwrap_or(mva),
                        or("rntxnmin", "rntxn"),
                        or("x0tx1min", "x0tx1"),
                        or("r0tx0min", "r0tx0"),
                    ),
                ] {
                    let attr = |a: &str| format!("ExternalNetworkInjection.{end}{a}");
                    b.num(&id, &attr("InitialSymShCCurrent"), amps(mva));
                    let r = r.unwrap_or(0.0);
                    b.num(&id, &attr("R1ToX1Ratio"), r);
                    if let Some(x0) = x0 {
                        let r0 = r0.unwrap_or(0.0);
                        b.num(&id, &attr("R0ToX0Ratio"), r0);
                        let ratio = x0 * r0.hypot(1.0) / r.hypot(1.0);
                        b.num(&id, &attr("Z0ToZ1Ratio"), ratio);
                    }
                }
                let factor = o.positive("cmax").unwrap_or(1.1);
                b.num(&id, "ExternalNetworkInjection.voltageFactor", factor);
            }
            if on && reference {
                self.references.push(self.root[end.point]);
            }
            let set = (kind == "PQ").then_some((p, q));
            self.flow(i, &t, on, -1.0, set);
        }
    }

    /// Voltage sources: external grids of a fixed voltage and angle, behind an
    /// impedance where they have one, or the loads of a Ward equivalent.
    fn sources(&mut self) {
        for i in self.of("ElmVac") {
            let o = self.object(i);
            if o.int("itype").is_some_and(|kind| kind >= 2) {
                self.ward(i);
                continue;
            }
            let what = "voltage source(s)";
            let Some([mut end]) = self.sides::<1>(i, what) else {
                continue;
            };
            let on = self.on(i, &[end]);
            let place = self.place(end.point).clone();
            let kv = o.positive("Unom").unwrap_or(place.kv) * o.or("usetp", 1.0);
            let degrees = o.or("phisetp", 0.0);
            if degrees != 0.0 {
                self.lose(
                    i,
                    "voltage source(s) at another angle than 0, which CGMES has only in the SV",
                );
            }
            let (key, name) = (self.keys[i].clone(), self.name(i));
            let (r, x) = (o.or("R1", 0.0), o.or("X1", 0.0));
            if r != 0.0 || x != 0.0 {
                // A node of its own, behind the impedance.
                let inner = self.points.len();
                let inside = format!("{name} source");
                let b = &mut self.b;
                let tn = b.add("TopologicalNode", &format!("{key}:tnode"), &inside);
                b.link(&tn, "TopologicalNode.BaseVoltage", &place.bv);
                b.link(&tn, "TopologicalNode.ConnectivityNodeContainer", &place.vl);
                let cn = b.add("ConnectivityNode", &format!("{key}:cn"), &inside);
                b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", &place.vl);
                b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);
                let branch_key = format!("{key}:impedance");
                let branch = b.add(
                    "SeriesCompensator",
                    &branch_key,
                    &format!("{name} impedance"),
                );
                b.link(&branch, "Equipment.EquipmentContainer", &place.vl);
                b.flag(&branch, "Equipment.inService", on);
                b.link(&branch, "ConductingEquipment.BaseVoltage", &place.bv);
                b.num(&branch, "SeriesCompensator.r", r);
                b.num(&branch, "SeriesCompensator.x", x);
                b.flag(&branch, "SeriesCompensator.varistorPresent", false);
                let [outer_cn, outer_tn] = &self.nodes[end.point];
                let outer = terminal(b, &branch, &branch_key, 1, outer_cn, outer_tn, on);
                terminal(b, &branch, &branch_key, 2, &cn, &tn, on);
                self.terminals.insert((i, 0), outer.clone());
                self.standing.entry(self.root[end.point]).or_insert(outer);
                self.sv.status.push((branch, on));
                self.points.push(super::map::Point {
                    term: self.points[end.point].term,
                    key: format!("{key}:source"),
                    name: inside,
                });
                self.root.push(inner);
                self.nodes.push([cn, tn]);
                if on && self.volts.contains_key(&self.root[end.point]) {
                    self.volts.insert(inner, (kv, degrees));
                    self.joins.push((self.root[end.point], inner, 0));
                }
                end.point = inner;
            }
            let id = self.equipment(i, "ExternalNetworkInjection", &place.vl, on);
            let t = self.connect((i, &id, &key), (0, 1), end, on);
            self.regulate(&id, end, Some(kv / place.kv), on);
            injection_values(&mut self.b, &id, (0.0, 0.0), 0.0, on);
            if on {
                self.references.push(self.root[end.point]);
            }
            // The file's power is at the outer end of the impedance.
            if r == 0.0 && x == 0.0 {
                self.flow(i, &t, on, -1.0, None);
            }
        }
    }

    /// A Ward equivalent: constant power, and constant impedance.
    fn ward(&mut self, i: usize) {
        let Some([end]) = self.sides::<1>(i, "Ward equivalent(s)") else {
            return;
        };
        let o = self.object(i);
        if o.int("itype") == Some(3) {
            self.lose(
                i,
                "extended Ward equivalent(s) written without their voltage source",
            );
        }
        let on = self.on(i, &[end]);
        let p = o.or("Pload", 0.0) - o.or("Pgen", 0.0);
        let q = o.or("Qload", 0.0) - o.or("Qgen", 0.0);
        self.simple_load(i, None, end, (p, q), on);
        let kv = self.place(end.point).kv;
        let y = [o.or("Pzload", 0.0), -o.or("Qzload", 0.0)].map(|v| v / (kv * kv));
        if y != [0.0; 2] {
            self.shunt_beside(i, 0, end, (y[0], y[1]), on);
        }
    }

    /// A load of `p` and `q`; `part` names one that is not all of `i`.
    fn simple_load(
        &mut self,
        i: usize,
        part: Option<&str>,
        end: End,
        (p, q): (f64, f64),
        on: bool,
    ) -> (String, String) {
        let (mut key, mut name) = (self.keys[i].clone(), self.name(i));
        if let Some(part) = part {
            key = format!("{key}:{part}");
            name = format!("{name} {part}");
        }
        let vl = self.place(end.point).vl.clone();
        let id = load(&mut self.b, &key, &name, &vl, p, q);
        let t = self.connect((i, &id, &key), (0, 1), end, on);
        self.ids.entry(i).or_insert(id.clone());
        self.sv.status.push((id.clone(), on));
        (id, t)
    }

    /// Writes what `i`, which became `id`, takes at each phase. `false` where it is
    /// nothing with phases.
    fn by_phase(
        &mut self,
        i: usize,
        id: &str,
        parts: [(f64, f64); 3],
        connection: Option<&str>,
    ) -> bool {
        let (key, name) = (self.keys[i].clone(), self.name(i));
        let done = parts_by_phase(&mut self.b, &key, &name, id, parts, connection);
        if done {
            self.note(BY_PHASE);
            self.by_phase = true;
        }
        done
    }

    /// Writes the power that `i`, which became `id`, takes at the only phase its
    /// cubicle connects, where it is one.
    fn at_one_phase(&mut self, i: usize, id: &str, end: End, taken: (f64, f64)) {
        let Some(phase) = self.phase_at(end.cubicle) else {
            return;
        };
        let mut parts = [(0.0, 0.0); 3];
        parts[phase] = taken;
        // From one phase, a load can only go to the neutral or the earth.
        if !self.by_phase(i, id, parts, Some("Yn")) {
            self.lose(end.cubicle, BALANCED);
        }
    }

    /// The load `i`, with the generation in the columns `generation`.
    fn load(&mut self, i: usize, generation: Option<[&str; 4]>) {
        let Some([end]) = self.sides::<1>(i, "load(s)") else {
            return;
        };
        let on = self.on(i, &[end]);
        let o = self.object(i);
        let mode = o.text("mode_inp").unwrap_or("DEF");
        let (p, q) = power(o, mode, ["plini", "qlini", "slini", "coslini"]);
        let scale = o.num("scale0").unwrap_or(1.0);
        let (mut p, mut q) = (p * scale, q * scale);
        let parts = load_phases(o, mode, scale);
        if let Some(parts) = parts {
            (p, q) = (
                parts.iter().map(|s| s.0).sum(),
                parts.iter().map(|s| s.1).sum(),
            );
        } else if o.is("i_sym") {
            self.lose(
                i,
                "load(s) that differ by phase, without the power of each: written as balanced with \
                 their whole power",
            );
        }
        let (id, t) = self.simple_load(i, None, end, (p, q), on);
        if let Some(parts) = parts {
            let text = if self.by_phase(i, &id, parts, None) {
                "load(s) by phase written without their connection, star or delta, whose code is \
                 not read"
            } else {
                "load(s) that differ by phase and have a negative power, written as an \
                 EquivalentInjection, balanced with their whole power"
            };
            self.lose(i, text);
        } else {
            self.at_one_phase(i, &id, end, (p, q));
        }
        if let Some(typed) = self.refer(i, "typ_id", "TypLod") {
            self.response(typed, &id, p < 0.0 || q < 0.0);
        }
        let made = generation.map(|columns| power(o, "DEF", columns));
        self.flow(i, &t, on, 1.0, Some((p, q)));
        if let Some((p, q)) = made.filter(|made| *made != (0.0, 0.0)) {
            let (_, t) = self.simple_load(i, Some("generation"), end, (-p, -q), on);
            if self.phase_at(end.cubicle).is_some() {
                self.lose(end.cubicle, BALANCED);
            }
            let flow = if on { (t, -p, -q) } else { (t, 0.0, 0.0) };
            self.sv.flow.push(flow);
        }
    }

    /// How loads of the type `of` follow their voltage: three shares with an
    /// exponent each.
    fn response(&mut self, of: usize, load: &str, injection: bool) {
        let t = self.object(of);
        let parts = |a: &str, b: &str, exponents: [&str; 3]| {
            let (a, b) = (t.or(a, 1.0), t.or(b, 0.0));
            let shares = [a, b, ((1.0 - a - b) * 1e9).round() / 1e9];
            let exponents = [0, 1, 2].map(|k| t.or(exponents[k], k as f64));
            [0, 1, 2].map(|k| (shares[k], exponents[k]))
        };
        let p = parts("aP", "bP", ["kpu0", "kpu1", "kpu"]);
        let q = parts("aQ", "bQ", ["kqu0", "kqu1", "kqu"]);
        let mean = |parts: [(f64, f64); 3]| parts.iter().map(|(a, k)| a * k).sum::<f64>();
        let used = |parts: [(f64, f64); 3]| parts.into_iter().filter(|(a, _)| *a != 0.0);
        if used(p).chain(used(q)).all(|(_, k)| k == 0.0) {
            return;
        }
        if injection {
            self.lose(
                of,
                "load(s) with a negative power, written as an EquivalentInjection, which does not \
                 follow the voltage as theirs does",
            );
            return;
        }
        let id = match self.ids.get(&of) {
            Some(id) => id.clone(),
            None => {
                let key = self.keys[of].clone();
                let whole = used(p)
                    .chain(used(q))
                    .all(|(_, k)| [0.0, 1.0, 2.0].contains(&k));
                let id = if whole {
                    let zip = |parts: [(f64, f64); 3]| {
                        [0.0, 1.0, 2.0].map(|k| {
                            let of = parts.iter().filter(|(_, own)| *own == k);
                            of.map(|(a, _)| a).sum::<f64>()
                        })
                    };
                    load_response(&mut self.b, &key, zip(p), zip(q))
                } else {
                    if used(p).count() > 1 || used(q).count() > 1 {
                        self.lose(
                            of,
                            "load type(s) of several exponents written with their mean one, which \
                             is as good near the nominal voltage",
                        );
                    }
                    let name = self.name(of);
                    let b = &mut self.b;
                    let id = b.add("LoadResponseCharacteristic", &key, &name);
                    b.flag(&id, "LoadResponseCharacteristic.exponentModel", true);
                    for (power, exponent) in [("p", mean(p)), ("q", mean(q))] {
                        let attr = format!("LoadResponseCharacteristic.{power}VoltageExponent");
                        b.num(&id, &attr, exponent);
                        let attr = format!("LoadResponseCharacteristic.{power}FrequencyExponent");
                        b.num(&id, &attr, 0.0);
                    }
                    id
                };
                self.ids.insert(of, id.clone());
                id
            }
        };
        self.b.link(load, "EnergyConsumer.LoadResponse", &id);
    }

    /// A shunt of `y` siemens that is part of `i`, at its side `side`.
    pub(super) fn shunt_beside(&mut self, i: usize, side: usize, end: End, y: Y, on: bool) {
        let key = format!("{}:shunt{}", self.keys[i], side + 1);
        let name = format!("{} shunt {}", self.name(i), side + 1);
        let place = self.place(end.point).clone();
        let b = &mut self.b;
        let id = b.add("LinearShuntCompensator", &key, &name);
        b.link(&id, "Equipment.EquipmentContainer", &place.vl);
        b.flag(&id, "Equipment.inService", on);
        b.num(&id, "LinearShuntCompensator.gPerSection", y.0);
        b.num(&id, "LinearShuntCompensator.bPerSection", y.1);
        shunt_sections(b, &id, place.kv, 1, 1);
        let [cn, tn] = &self.nodes[end.point];
        terminal(b, &id, &key, 1, cn, tn, on);
        self.sv.status.push((id.clone(), on));
        self.sv.sections.push((id, 1));
    }

    /// The admittance of a step of the shunt `o`, siemens.
    fn step(&self, o: &Object) -> Option<Y> {
        let kv = o.positive("ushnm")?;
        let square = kv * kv;
        let omega = std::f64::consts::TAU * self.frequency;
        let (r, x) = (o.or("rrea", 0.0), o.or("xrea", 0.0));
        let capacitor = o
            .positive("bcap")
            .map(|b| b * 1e-6)
            .or(o.positive("qcapn").map(|q| q / square));
        let coil = (r != 0.0 || x != 0.0).then_some((r, x));
        // A resistor across a part, which a file writes as 0 where there is none.
        let beside = |z: Y| match o.positive("rpara") {
            Some(rp) => inverse(series(inverse(z), (1.0 / rp, 0.0))),
            None => z,
        };
        let known = match o.int("shtype").unwrap_or(2) {
            0 => capacitor.map(|b| inverse(series((r, x), (0.0, -1.0 / b)))),
            1 => coil
                .map(inverse)
                .or(o.positive("qrean").map(|q| (0.0, -q / square))),
            2 => capacitor.map(|b| (o.or("gparac", 0.0) * 1e-6, b)),
            3 => capacitor.map(|b| inverse(series(beside((r, x)), (0.0, -1.0 / b)))),
            // A capacitor before a coil that a second one cancels at the grid's
            // frequency.
            4 => match o.positive("c1").zip(o.positive("c2")) {
                Some((c1, c2)) => {
                    let of = |uf: f64| (0.0, -1e6 / (omega * uf));
                    Some(inverse(series(beside(series((r, x), of(c1))), of(c2))))
                }
                None => capacitor.map(|b| inverse(series(beside((r, x)), (0.0, -1.0 / b)))),
            },
            _ => None,
        };
        known
            .or(o.num("qtotn").map(|q| (0.0, q / square)))
            .filter(|(g, b)| g.is_finite() && b.is_finite())
    }

    fn shunts(&mut self) {
        for i in self.of("ElmShnt") {
            if self.object(i).is("systp") {
                self.lose(i, "DC shunt(s) left out");
                continue;
            }
            let Some([end]) = self.sides::<1>(i, "shunt(s)") else {
                continue;
            };
            let o = self.object(i);
            let Some((g, b)) = self.step(o) else {
                self.lose(i, "shunt(s) without a value left out");
                continue;
            };
            let place = self.place(end.point).clone();
            let on = self.on(i, &[end]);
            let id = self.equipment(i, "LinearShuntCompensator", &place.vl, on);
            let key = self.keys[i].clone();
            let t = self.connect((i, &id, &key), (0, 1), end, on);
            let most = o.int("ncapx").unwrap_or(1).max(1);
            let now = o.int("ncapa").unwrap_or(most).clamp(0, most);
            let set = [o.positive("usetp_mx"), o.positive("usetp_mn")];
            let holds = o.is("iswitch") && o.text("imldc").unwrap_or("V") == "V";
            if o.is("iswitch") && !holds {
                self.lose(
                    i,
                    "shunt(s) that hold another quantity than the voltage: uncontrolled",
                );
            }
            let builder = &mut self.b;
            builder.num(&id, "LinearShuntCompensator.gPerSection", g);
            builder.num(&id, "LinearShuntCompensator.bPerSection", b);
            builder.int(&id, "ShuntCompensator.maximumSections", most);
            builder.int(&id, "ShuntCompensator.normalSections", now);
            let kv = o.positive("ushnm").unwrap_or(place.kv);
            builder.num(&id, "ShuntCompensator.nomU", kv);
            builder.num(&id, "ShuntCompensator.sections", now as f64);
            let set = match set {
                [Some(high), Some(low)] if holds && high >= low => Some([high, low]),
                _ => None,
            };
            if let Some(set) = set {
                let control = builder.add(
                    "RegulatingControl",
                    &format!("{key}:control"),
                    &format!("{} voltage", self.file.objects[i].name()),
                );
                let mode = "RegulatingControlModeKind.voltage";
                builder.value(&control, "RegulatingControl.mode", mode);
                builder.flag(&control, "RegulatingControl.enabled", true);
                let set = set.map(|u| u * place.kv);
                let steps = !o.is("i_cont");
                band(builder, &control, &t, set, "UnitMultiplier.k", steps);
                builder.link(&id, "RegulatingCondEq.RegulatingControl", &control);
            }
            let on = on && set.is_some();
            self.b.flag(&id, "RegulatingCondEq.controlEnabled", on);
            self.sv.sections.push((id, now));
        }
    }

    /// Static var systems.
    fn compensators(&mut self) {
        for i in self.of("ElmSvs") {
            let what = "static var system(s)";
            let Some((id, t, end, on)) = self.at_node(i, "StaticVarCompensator", what) else {
                continue;
            };
            let o = self.object(i);
            let kv = self.place(end.point).kv;
            // What it takes: a capacitor's are negative.
            let fixed = o.or("nfixcap", 0.0) * -o.or("Qfixcap", 0.0).abs();
            let step = -o.or("qmin", 0.0).abs();
            let inductive = o.num("tcrmax").or(o.num("qmax")).unwrap_or(0.0).max(0.0);
            let capacitive = -(o.or("nxcap", 0.0) * step + fixed);
            let control = o.int("i_ctrl").unwrap_or(0);
            let q = match control {
                2 => o.or("qsetp", 0.0),
                0 => o.or("tcrqact", 0.0) + o.or("nncap", 0.0) * step + fixed,
                _ => 0.0,
            };
            let mva = o.positive("Srated").unwrap_or(inductive.max(capacitive));
            let slope = if o.is("i_droop") && mva > 0.0 {
                o.or("ddroop", 0.0) / 100.0 * kv / mva
            } else {
                0.0
            };
            self.regulate(&id, end, o.num("usetp").filter(|_| control == 1), on);
            let b = &mut self.b;
            let ohm = |mvar: f64| kv * kv / mvar.max(LEAST_RATING);
            b.num(
                &id,
                "StaticVarCompensator.capacitiveRating",
                ohm(capacitive),
            );
            b.num(&id, "StaticVarCompensator.inductiveRating", -ohm(inductive));
            b.num(&id, "StaticVarCompensator.slope", slope);
            b.num(&id, "StaticVarCompensator.q", q);
            self.flow(i, &t, on, 1.0, (control != 1).then_some((0.0, q)));
        }
    }
}
