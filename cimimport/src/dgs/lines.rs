//! Lines, series elements and common impedances.
//!
//! A line's values come from its type per kilometre, from its sections, from
//! the tower that carries it, or from what PowerFactory computed for it, in
//! this order. Parallel circuits are one line of their joint impedance. The
//! coupling between the circuits of a tower has no place in the profile, so
//! each has its own values alone.

use std::collections::HashMap;

use super::map::{End, Map};
use super::parse::Object;
use crate::grid::{Impedance, branch_class, branch_values, positive};

/// From here on, in kA, a rated current is none.
const NO_LIMIT: f64 = 9999.0;

/// From here on, in ohms, an impedance is one that was not known.
const UNKNOWN: f64 = 99_999.0;

const NO_VALUES: &str = "line(s) whose type, sections or tower have no values left out";

/// A line's values: of a kilometre, or of all of it. Ohms and siemens.
#[derive(Clone, Copy, Debug, Default)]
struct Values {
    z: Impedance,
    /// Of the zero sequence.
    zero: Option<Impedance>,
    /// kA.
    current: Option<f64>,
    /// The highest temperature in a short circuit, °C.
    hot: Option<f64>,
}

impl Values {
    fn times(self, k: f64) -> Self {
        let scale = |z: Impedance| Impedance {
            r: z.r * k,
            x: z.x * k,
            g: z.g * k,
            b: z.b * k,
        };
        Self {
            z: scale(self.z),
            zero: self.zero.map(scale),
            ..self
        }
    }

    /// The two one after the other.
    fn then(self, o: Self) -> Self {
        let add = |a: Impedance, b: Impedance| Impedance {
            r: a.r + b.r,
            x: a.x + b.x,
            g: a.g + b.g,
            b: a.b + b.b,
        };
        let least = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Self {
            z: add(self.z, o.z),
            zero: self.zero.zip(o.zero).map(|(a, b)| add(a, b)),
            current: least(self.current, o.current),
            hot: least(self.hot, o.hot),
        }
    }
}

impl Map<'_> {
    /// A kilometre of the line type `t`. `air` where the line is a cable in it.
    fn per_km(&self, t: &Object, air: bool) -> Values {
        let omega = std::f64::consts::TAU * t.positive("frnom").unwrap_or(self.frequency);
        // µS, or µF.
        let susceptance = |b: &str, c: &str| {
            let b = t.num(b).or_else(|| t.num(c).map(|c| c * omega));
            b.unwrap_or(0.0) * 1e-6
        };
        let b = susceptance("bline", "cline");
        let g = match (t.num("gline"), t.num("tline")) {
            (Some(g), _) => g * 1e-6,
            (None, Some(loss)) => loss * b,
            (None, None) => 0.0,
        };
        let zero = Impedance {
            r: t.or("rline0", 0.0),
            x: t.or("xline0", 0.0),
            g: t.or("gline0", 0.0) * 1e-6,
            b: susceptance("bline0", "cline0"),
        };
        let current = if air { t.num("InomAir") } else { None };
        Values {
            z: Impedance {
                r: t.or("rline", 0.0),
                x: t.or("xline", 0.0),
                g,
                b,
            },
            zero: (positive(zero.x) && zero.x.max(zero.r) < UNKNOWN).then_some(zero),
            current: current
                .or(t.num("sline"))
                .filter(|a| (1e-9..NO_LIMIT).contains(a)),
            hot: t.positive("rtemp"),
        }
    }

    /// A kilometre of circuit `k` of a tower type, where the file has the
    /// matrices PowerFactory computes from its geometry.
    fn tower_km(&self, of: usize, k: usize) -> Option<Values> {
        let t = self.object(of);
        let own = |name: &str| {
            let m = self.file.matrix(t, name);
            m.get(k).and_then(|row| row.get(k)).copied()
        };
        let sequence = |s: &str, end: &str| {
            Some(Impedance {
                r: own(&format!("R_{s}{end}"))?,
                x: own(&format!("X_{s}{end}"))?,
                g: own(&format!("G_{s}{end}")).unwrap_or(0.0) * 1e-6,
                b: own(&format!("B_{s}{end}")).unwrap_or(0.0) * 1e-6,
            })
        };
        let z = sequence("c", "1").filter(|z| z.r != 0.0 || z.x != 0.0)?;
        Some(Values {
            z,
            zero: sequence("c", "0").filter(|z| positive(z.x)),
            current: self
                .named(t.texts("pcond_c").get(k)?, "TypCon")
                .and_then(|c| self.conductor(c)),
            hot: None,
        })
    }

    /// The rated current of a phase of `c`'s subconductors, kA.
    fn conductor(&self, c: usize) -> Option<f64> {
        let c = self.object(c);
        let bundle = c.positive("ncsub").unwrap_or(1.0);
        c.positive("sline")
            .filter(|a| *a < NO_LIMIT)
            .map(|a| a * bundle)
    }

    /// What the type `column` of `i` names says of a kilometre.
    fn typed(&self, i: usize) -> Option<Values> {
        let t = self.refer(i, "typ_id", "Typ")?;
        match self.object(t).class() {
            "TypLne" => Some(self.per_km(self.object(t), self.object(i).is("inAir"))),
            "TypTow" => self.tower_km(t, 0),
            _ => None,
        }
    }

    /// All of the line `i`. `sections` are its own, `tower` what carries it and
    /// its place there.
    fn line_values(
        &self,
        i: usize,
        sections: &[usize],
        tower: Option<(usize, usize)>,
    ) -> Option<Values> {
        let o = self.object(i);
        let length = |i: usize| self.object(i).or("dline", 0.0);
        let derated = |i: usize, v: Values| Values {
            current: v
                .current
                .map(|a| a * self.object(i).positive("fline").unwrap_or(1.0)),
            ..v
        };
        let parts: Option<Vec<Values>> = sections
            .iter()
            .map(|&s| Some(derated(s, self.typed(s)?.times(length(s)))))
            .collect();
        if let Some(all) = parts.and_then(|p| p.into_iter().reduce(Values::then)) {
            return Some(derated(i, all));
        }
        if let Some(v) = self.typed(i) {
            return Some(derated(i, v.times(length(i))));
        }
        if let Some(v) = tower.and_then(|(of, k)| {
            let geometry = self.object(of).texts("pGeo");
            self.tower_km(self.named(geometry.first()?, "TypTow")?, k)
        }) {
            return Some(derated(i, v.times(length(i))));
        }
        // PowerFactory's own, of the whole line.
        let own = |name: &str| o.num(name).or_else(|| o.num(&format!("c:{name}")));
        let sequence = |s: &str| {
            Some(Impedance {
                r: own(&format!("R{s}"))?,
                x: own(&format!("X{s}"))?,
                g: own(&format!("G{s}")).unwrap_or(0.0) * 1e-6,
                b: own(&format!("B{s}")).unwrap_or(0.0) * 1e-6,
            })
        };
        let z = sequence("1").filter(|z| positive(z.x))?;
        let conductor = tower.and_then(|(of, k)| {
            let of = self.object(of).texts("pCon_c");
            self.conductor(self.named(of.get(k)?, "TypCon")?)
        });
        let v = Values {
            z,
            zero: sequence("0").filter(|z| positive(z.x)),
            current: conductor,
            hot: None,
        };
        Some(derated(i, v))
    }

    pub(super) fn lines(&mut self) {
        let mut sections: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in self.of("ElmLnesec") {
            match self.refer(i, "fold_id", "ElmLne") {
                Some(line) => sections.entry(line).or_default().push(i),
                None => self.lose(
                    i,
                    "line section(s) of a line the file does not have left out",
                ),
            }
        }
        let mut towers: HashMap<usize, (usize, usize)> = HashMap::new();
        for i in self.of("ElmTow") {
            let lines = self.object(i).texts("plines");
            for (k, line) in lines.into_iter().enumerate() {
                if let Some(line) = self.named(line, "ElmLne") {
                    towers.entry(line).or_insert((i, k));
                }
            }
        }
        for i in self.of("ElmLne") {
            let own = sections.get(&i).map_or(&[][..], |s| s);
            let tower = towers.get(&i).copied();
            let both = self.ends.get(&i).filter(|sides| sides.len() >= 2);
            if both.is_some_and(|sides| sides.values().all(|end| self.dc(end.point))) {
                match self.line_values(i, own, tower) {
                    Some(v) => self.dc_lines.push((i, v.z.r)),
                    None => self.lose(i, NO_VALUES),
                }
                continue;
            }
            let Some(ends) = self.sides::<2>(i, "line(s)") else {
                continue;
            };
            let Some(values) = self.line_values(i, own, tower) else {
                self.lose(i, NO_VALUES);
                continue;
            };
            if let Some((of, _)) = tower
                && self.object(of).texts("plines").len() > 1
            {
                self.lose(
                    of,
                    "line(s) on a tower with others, without the coupling between them",
                );
            }
            let circuits = self.object(i).int("nlnum").unwrap_or(1).max(1) as f64;
            let km = self.object(i).or("dline", 0.0);
            self.line(i, ends, values, circuits, km);
        }
        self.series();
        self.common_impedances();
    }

    fn line(&mut self, i: usize, ends: [End; 2], v: Values, circuits: f64, km: f64) {
        // Side by side, the impedances share and the admittances add up.
        let joint = |z: Impedance| Impedance {
            r: z.r / circuits,
            x: z.x / circuits,
            g: z.g * circuits,
            b: z.b * circuits,
        };
        let z = joint(v.z);
        let (id, terminals) = self.branch(i, ends, z, km);
        if circuits > 1.0 {
            let text = format!("{circuits} parallel circuits");
            self.b.text(&id, "IdentifiedObject.description", &text);
        }
        if let Some(zero) = v.zero.map(joint)
            && branch_class(&z) == "ACLineSegment"
        {
            self.short_circuit = true;
            let b = &mut self.b;
            b.num(&id, "ACLineSegment.r0", zero.r);
            b.num(&id, "ACLineSegment.x0", zero.x);
            b.num(&id, "ACLineSegment.g0ch", zero.g);
            b.num(&id, "ACLineSegment.b0ch", zero.b);
            let hot = v.hot.unwrap_or(80.0);
            b.num(&id, "ACLineSegment.shortCircuitEndTemperature", hot);
        }
        if let Some(current) = v.current {
            for (k, t) in terminals.iter().enumerate() {
                self.limit(i, k + 1, t, current * circuits * 1e3);
            }
        }
    }

    /// A branch of `z` between two nodes, with its terminals.
    fn branch(
        &mut self,
        i: usize,
        ends: [End; 2],
        mut z: Impedance,
        km: f64,
    ) -> (String, [String; 2]) {
        let [from, to] = ends.map(|end| self.place(end.point).clone());
        if z.r == 0.0 && z.x == 0.0 {
            self.note("branch(es) without impedance given a reactance of 0.00001 pu");
            z.x = Self::least_x(from.kv);
        }
        if from.bv != to.bv {
            self.note("branch(es) between two nominal voltages, with the values of the first's");
        }
        let on = self.on(i, &ends);
        let (key, name) = (self.keys[i].clone(), self.name(i));
        let id = self.b.add(branch_class(&z), &key, &name);
        self.ids.insert(i, id.clone());
        self.b.flag(&id, "Equipment.inService", on);
        self.sv.status.push((id.clone(), on));
        let of = (key.as_str(), name.as_str());
        branch_values(&mut self.b, &id, of, &z, km, &from.bv, &from.region);
        let terminals =
            [0, 1].map(|k| self.connect((i, &id, &key), (k as i64, k + 1), ends[k], on));
        self.join(&ends, on);
        (id, terminals)
    }

    /// Marks the nodes at `ends` as joined, by something that is `on`.
    pub(super) fn join(&mut self, ends: &[End], on: bool) {
        if on {
            for pair in ends.windows(2) {
                let [a, b] = [pair[0], pair[1]].map(|end| self.root[end.point]);
                self.joins.push((a, b, 0));
            }
        }
    }

    /// Series reactors and capacitors.
    fn series(&mut self) {
        for class in ["ElmSind", "ElmScap"] {
            for i in self.of(class) {
                let Some(ends) = self.sides::<2>(i, "series reactor(s) or capacitor(s)") else {
                    continue;
                };
                let o = self.object(i);
                let kv = o.positive("ucn").unwrap_or(self.place(ends[0].point).kv);
                let (r, x) = if class == "ElmSind" {
                    let base = o.positive("Sn").map_or(0.0, |mva| kv * kv / mva);
                    let r = o.or("Pcu", 0.0) / 1e3 / o.positive("Sn").unwrap_or(1.0);
                    let z = o.or("uk", 0.0) / 100.0;
                    let of_plate = (r * base, (z * z - r * r).max(0.0).sqrt() * base);
                    (
                        o.num("rrea").unwrap_or(of_plate.0),
                        o.num("xrea").unwrap_or(of_plate.1),
                    )
                } else {
                    let omega = std::f64::consts::TAU * self.frequency;
                    let from_c = o.positive("ccap").map(|uf| 1e6 / (omega * uf));
                    // As a conductance beside the capacitance, in µS.
                    (0.0, -o.positive("xcap").or(from_c).unwrap_or(0.0))
                };
                let z = Impedance {
                    r,
                    x,
                    ..Impedance::default()
                };
                let (id, terminals) = self.compensator(i, ends, z);
                self.b.flag(&id, "SeriesCompensator.varistorPresent", false);
                if let Some(ka) = o.positive("Curn").filter(|a| *a < NO_LIMIT) {
                    for (k, t) in terminals.iter().enumerate() {
                        self.limit(i, k + 1, t, ka * 1e3);
                    }
                }
            }
        }
    }

    fn compensator(&mut self, i: usize, ends: [End; 2], mut z: Impedance) -> (String, [String; 2]) {
        let place = self.place(ends[0].point).clone();
        if z.r == 0.0 && z.x == 0.0 {
            self.note("branch(es) without impedance given a reactance of 0.00001 pu");
            z.x = Self::least_x(place.kv);
        }
        let on = self.on(i, &ends);
        let id = self.equipment(i, "SeriesCompensator", &place.vl, on);
        self.b
            .link(&id, "ConductingEquipment.BaseVoltage", &place.bv);
        self.b.num(&id, "SeriesCompensator.r", z.r);
        self.b.num(&id, "SeriesCompensator.x", z.x);
        let key = self.keys[i].clone();
        let terminals =
            [0, 1].map(|k| self.connect((i, &id, &key), (k as i64, k + 1), ends[k], on));
        self.join(&ends, on);
        (id, terminals)
    }

    /// Common impedances, per unit of the voltages at both ends: between two
    /// nominal voltages a transformer of their ratio.
    fn common_impedances(&mut self) {
        for i in self.of("ElmZpu") {
            let Some(ends) = self.sides::<2>(i, "common impedance(s)") else {
                continue;
            };
            let o = self.object(i);
            let mva = o.positive("Sn").unwrap_or(100.0);
            let there = [o.or("r_pu", 0.0), o.or("x_pu", 0.0)];
            let back = [o.or("r_pu_ji", there[0]), o.or("x_pu_ji", there[1])];
            if there != back {
                self.lose(
                    i,
                    "common impedance(s) that differ between the two directions: written as their \
                     mean",
                );
            }
            let [r, x] = [0, 1].map(|k| (there[k] + back[k]) / 2.0);
            let shunts = [["gi_pu", "bi_pu"], ["gj_pu", "bj_pu"]].map(|s| s.map(|c| o.or(c, 0.0)));
            let kv = ends.map(|end| self.place(end.point).kv);
            if kv[0] == kv[1] {
                let base = kv[0] * kv[0] / mva;
                let z = Impedance {
                    r: r * base,
                    x: x * base,
                    ..Impedance::default()
                };
                self.branch(i, ends, z, 0.0);
            } else {
                self.ideal(i, ends, [r / mva, x / mva]);
            }
            let on = self.on(i, &ends);
            for (k, y) in shunts.into_iter().enumerate() {
                if y != [0.0; 2] {
                    let per = mva / (kv[k] * kv[k]);
                    self.shunt_beside(i, k, ends[k], (y[0] * per, y[1] * per), on);
                }
            }
        }
    }
}
