//! Lines, boundary and tie lines, transformers and the limits of all of them.
//!
//! - **Lines** have shunt admittances at each end, `ACLineSegment` one for both.
//!   What the ends have in common is the line's, the rest a shunt compensator at
//!   its end.
//! - **Lines between two nominal voltages** come from data in per unit, which
//!   have a branch there without saying a ratio. IIDM writes the π of the
//!   transformer that was meant, whose shunt admittances are of the size of the
//!   series one and of opposite signs. Such a line is written as the transformer.
//! - **Transformers** have their impedance at side 2 and their taps at side 1, a
//!   tap of ratio ρ and angle α giving V₀ = V₁·ρ·e^{jα} over the rated ratio. A
//!   tap changer at an end in CGMES multiplies the end's own voltage: its ratio
//!   is 1/ρ and its angle -α. Each leg of three is such a transformer to a star
//!   point.
//! - **End 1** has the higher voltage and, of two windings, the impedance. Where
//!   steps change that, it stays at the end with the taps, which are percent of
//!   the values of their own end.
//! - **Boundary lines** end at a `BoundaryPoint`; the two that a tie line has are
//!   at the same one.

use std::collections::HashMap;

use super::map::{End, Hold, Item, Map, Point, describe, key_of, name_of, named};
use super::parse::{Element, value_of};
use crate::grid::{
    self, Impedance, Point as Step, Steps, branch_class, branch_values, end_values, linear_shunt,
    percent, phase_table, positive, ratio_changer, tap_table, terminal, transformer_end,
};
use crate::source::Fields;
use crate::ucte::map::XNODE_SEED;

type Complex = (f64, f64);

fn times(a: Complex, b: Complex) -> Complex {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn minus(a: Complex, b: Complex) -> Complex {
    (a.0 - b.0, a.1 - b.1)
}

fn over(a: Complex, by: f64) -> Complex {
    (a.0 / by, a.1 / by)
}

fn inverse(a: Complex) -> Complex {
    over((a.0, -a.1), a.0 * a.0 + a.1 * a.1)
}

fn size(a: Complex) -> f64 {
    a.0.hypot(a.1)
}

/// The transformer a line of the series impedance `z` and the shunt admittances
/// `ends` is, between nominal voltages of the ratio `a`: its impedance and
/// admittance at side 1.
///
/// With the series admittance y, the ends of the transformer have y(1/a - 1) and
/// y(a - 1), and its own admittance h in halves, at side 2's voltage.
fn ratio_of_nominal(z: Complex, ends: [Complex; 2], a: f64) -> Option<(Complex, Complex)> {
    let y = inverse(z);
    let at = |k: usize, by: f64| minus(ends[k], times(y, (by - 1.0, 0.0)));
    let (from, to) = (at(0, 1.0 / a), at(1, a));
    let same = size(minus(times(from, (a * a, 0.0)), to)) < 1e-6 * size(y);
    (a != 1.0 && same).then(|| (times(z, (a, 0.0)), times(from, (2.0, 0.0))))
}

/// What the numbers `a` and `b` have in common, which both have on one side of 0.
fn common(a: f64, b: f64) -> f64 {
    if a * b <= 0.0 {
        0.0
    } else {
        a.abs().min(b.abs()).copysign(a)
    }
}

/// A winding or a leg: its side in the file and the values at its own voltage.
struct Winding {
    side: usize,
    rated: f64,
    mva: Option<f64>,
    z: Impedance,
    /// What turns ohms of the file into those at this winding: 0 where another
    /// has the impedance.
    scale: f64,
}

/// A tap changer's steps, the lowest first.
struct Tap {
    steps: Steps,
    /// Where the load flow has it.
    solved: i64,
    points: Vec<Step>,
}

impl Tap {
    fn of(element: &Element) -> Option<Self> {
        let points: Vec<Step> = element
            .all("step")
            .map(|s| Step {
                ratio: 1.0 / s.num("rho").filter(|rho| positive(*rho)).unwrap_or(1.0),
                angle: -s.or("alpha", 0.0),
                change: ["r", "x", "g", "b"].map(|name| s.or(name, 0.0)),
            })
            .collect();
        if points.is_empty() {
            return None;
        }
        let low = element.int("lowTapPosition").unwrap_or(0);
        let high = low + points.len() as i64 - 1;
        let off = |p: &Step| (p.angle.abs(), (p.ratio - 1.0).abs());
        let nearest = (0..points.len()).min_by(|&a, &b| {
            let (a, b) = (off(&points[a]), off(&points[b]));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        });
        let neutral = low + nearest.unwrap_or(0) as i64;
        let at = element.int("tapPosition").unwrap_or(neutral);
        let solved = element.int("solvedTapPosition").unwrap_or(at);
        Some(Self {
            steps: Steps {
                low,
                high,
                neutral,
                at: at.clamp(low, high),
            },
            solved: solved.clamp(low, high),
            points,
        })
    }

    /// Whether a step has other impedances.
    fn changes(&self) -> bool {
        self.points.iter().any(|p| p.change != [0.0; 4])
    }

    /// The percent of a step, and whether all are alike with one that is neutral.
    fn even(&self) -> (f64, bool) {
        let n = self.points.len();
        if n < 2 {
            return (0.0, false);
        }
        let first = self.points[0].ratio;
        let step = (self.points[n - 1].ratio - first) / (n - 1) as f64;
        let nth = self.steps.neutral - self.steps.low;
        // Files have ρ with nine digits and more, and the ratio is its inverse.
        let alike =
            |(k, p): (usize, &Step)| (p.ratio - 1.0 - (k as i64 - nth) as f64 * step).abs() < 1e-8;
        let even = step != 0.0 && !self.changes() && self.points.iter().enumerate().all(alike);
        (percent(1.0 + step), even)
    }
}

impl Map<'_> {
    pub(super) fn branches(&mut self) {
        for item in self.take("line") {
            self.line(&item);
            self.general(item.element);
        }
        for item in self.take("twoWindingsTransformer") {
            self.two_windings(&item);
            self.general(item.element);
        }
        for item in self.take("threeWindingsTransformer") {
            self.three_windings(&item);
            self.general(item.element);
        }
        self.boundary_lines();
    }

    fn join(&mut self, ends: [End; 2]) {
        if ends.iter().all(|end| end.on) {
            self.joins
                .push((self.root[ends[0].point], self.root[ends[1].point]));
        }
    }

    /// `z` or the least a branch at `kv` gets.
    fn some_impedance(&mut self, (r, x): Complex, kv: f64) -> Complex {
        if r != 0.0 || x != 0.0 {
            return (r, x);
        }
        self.note("branch(es) without impedance given a reactance of 0.00001 pu");
        (0.0, Self::least_x(kv))
    }

    fn line(&mut self, item: &Item) {
        let e = item.element;
        let Some(ends) = self.ends::<2>(item, "line(s)") else {
            return;
        };
        let [from, to] = ends.map(|end| self.level_at(end).kv);
        let mut shunts = ["1", "2"].map(|k| {
            let of = |name: &str| e.or(&format!("{name}{k}"), 0.0);
            (of("g"), of("b"))
        });
        let z = self.some_impedance((e.or("r", 0.0), e.or("x", 0.0)), from.max(to));
        if from != to {
            if let Some((z, y)) = ratio_of_nominal(z, shunts, from / to) {
                self.note(
                    "line(s) between two nominal voltages, with the shunt admittances of a \
                     transformer of their ratio: written as that",
                );
                let ratio = (from / to).powi(2);
                let z = Impedance {
                    r: z.0,
                    x: z.1,
                    g: y.0,
                    b: y.1,
                };
                let at_two = Impedance {
                    r: z.r / ratio,
                    x: z.x / ratio,
                    g: z.g * ratio,
                    b: z.b * ratio,
                };
                self.transformer(item, ends, [from, to], None, [z, at_two]);
                return;
            }
            self.note("line(s) between two nominal voltages, written at the higher one");
        }
        let both = (
            common(shunts[0].0, shunts[1].0),
            common(shunts[0].1, shunts[1].1),
        );
        shunts = shunts.map(|y| minus(y, both));
        let z = Impedance {
            r: z.0,
            x: z.1,
            g: 2.0 * both.0,
            b: 2.0 * both.1,
        };
        let higher = self.level_at(ends[usize::from(to > from)]);
        let (bv, region) = (higher.bv.clone(), higher.region.clone());
        let (key, name) = (item.key.as_str(), name_of(e));
        let id = self.b.add(branch_class(&z), key, name);
        describe(&mut self.b, &id, e);
        self.ids.insert(e.id().into(), id.clone());
        self.service(&id, ends.iter().any(|end| end.on));
        branch_values(&mut self.b, &id, (key, name), &z, 0.0, &bv, &region);
        self.line_sequence(&id, e);
        for (k, end) in ends.into_iter().enumerate() {
            let side = k + 1;
            self.call(
                e,
                &format!("CGMES.Terminal{side}"),
                &format!("{key}:t{side}"),
            );
            let t = self.connect((&id, key), (e.id(), side), end);
            self.limits(e, key, &side.to_string(), &t);
        }
        self.join(ends);
        if shunts != [(0.0, 0.0); 2] {
            self.note(
                "line(s) with other shunt admittances at one end than at the other: the \
                 difference is written as a shunt there",
            );
        }
        for (k, y) in shunts.into_iter().enumerate() {
            if y == (0.0, 0.0) {
                continue;
            }
            let key = format!("{key}:shunt{}", k + 1);
            let name = format!("{name} shunt {}", k + 1);
            let level = self.level_at(ends[k]);
            let (vl, kv) = (level.vl.clone(), level.kv);
            let id = linear_shunt(&mut self.b, &key, &name, &vl, kv, y, 1, 1);
            let [cn, tn] = &self.nodes[ends[k].point];
            terminal(&mut self.b, &id, &key, 1, cn, tn, ends[k].on);
            self.sv.status.push((id.clone(), ends[k].on));
            self.sv.sections.push((id, 1));
        }
    }

    // --- Transformers ---

    fn two_windings(&mut self, item: &Item) {
        let e = item.element;
        let Some(ends) = self.ends::<2>(item, "transformer(s)") else {
            return;
        };
        let nominal = ends.map(|end| self.level_at(end).kv);
        let rated = [0, 1].map(|k| {
            let u = e.num(&format!("ratedU{}", k + 1));
            u.filter(|u| positive(*u)).unwrap_or(nominal[k])
        });
        let z = self.some_impedance((e.or("r", 0.0), e.or("x", 0.0)), rated[1]);
        let at_two = Impedance {
            r: z.0,
            x: z.1,
            g: e.or("g", 0.0),
            b: e.or("b", 0.0),
        };
        let ratio = (rated[0] / rated[1]).powi(2);
        let at_one = Impedance {
            r: z.0 * ratio,
            x: z.1 * ratio,
            g: at_two.g / ratio,
            b: at_two.b / ratio,
        };
        self.transformer(item, ends, rated, e.num("ratedS"), [at_one, at_two]);
    }

    /// A transformer of two windings, its values given at either side.
    fn transformer(
        &mut self,
        item: &Item,
        ends: [End; 2],
        rated: [f64; 2],
        mva: Option<f64>,
        z: [Impedance; 2],
    ) {
        let taps = ["ratioTapChanger", "phaseTapChanger"].map(|n| item.element.child(n));
        let tied = taps
            .iter()
            .flatten()
            .any(|t| Tap::of(t).is_some_and(|t| t.changes()));
        let first = usize::from(rated[1] > rated[0]);
        let holder = if tied { 0 } else { first };
        let windings = [0, 1].map(|k| Winding {
            side: k + 1,
            rated: rated[k],
            mva,
            z: if k == holder {
                z[k]
            } else {
                Impedance::default()
            },
            scale: match (k == holder, k) {
                (true, 0) => (rated[0] / rated[1]).powi(2),
                (true, _) => 1.0,
                (false, _) => 0.0,
            },
        });
        self.wind(item, &ends, &windings);
        self.join(ends);
    }

    fn three_windings(&mut self, item: &Item) {
        let e = item.element;
        let Some(ends) = self.ends::<3>(item, "transformer(s)") else {
            return;
        };
        let nominal = ends.map(|end| self.level_at(end).kv);
        let of = |name: &str| e.num(name).filter(|v| positive(*v));
        let rated = [0, 1, 2].map(|k| of(&format!("ratedU{}", k + 1)).unwrap_or(nominal[k]));
        // Before version 1.1 the star point has side 1's voltage.
        let star = of("ratedU0").unwrap_or(rated[0]);
        let windings = [0, 1, 2].map(|k| {
            let side = k + 1;
            let value = |name: &str| e.or(&format!("{name}{side}"), 0.0);
            let ratio = (rated[k] / star).powi(2);
            Winding {
                side,
                rated: rated[k],
                mva: of(&format!("ratedS{side}")),
                z: Impedance {
                    r: value("r") * ratio,
                    x: value("x") * ratio,
                    g: value("g") / ratio,
                    b: value("b") / ratio,
                },
                scale: ratio,
            }
        });
        self.wind(item, &ends, &windings);
        let on: Vec<End> = ends.into_iter().filter(|end| end.on).collect();
        for pair in on.windows(2) {
            self.join([pair[0], pair[1]]);
        }
    }

    /// The `PowerTransformer` of `item`, with its ends, taps and limits.
    fn wind(&mut self, item: &Item, ends: &[End], windings: &[Winding]) {
        let e = item.element;
        let (key, name) = (item.key.as_str(), name_of(e));
        let mut order: Vec<usize> = (0..windings.len()).collect();
        order.sort_by(|&a, &b| windings[b].rated.total_cmp(&windings[a].rated));
        let substation = self.level_at(ends[0]).substation.clone();
        if ends
            .iter()
            .any(|end| self.level_at(*end).substation != substation)
        {
            self.note("transformer(s) between two substations, written in the one of side 1");
        }
        let id = self.b.add("PowerTransformer", key, name);
        describe(&mut self.b, &id, e);
        self.ids.insert(e.id().into(), id.clone());
        self.b
            .link(&id, "Equipment.EquipmentContainer", &substation);
        self.service(&id, ends.iter().filter(|end| end.on).count() > 0);
        let two = windings.len() == 2;
        let clocks = self.clocks(e, windings.len());
        for (place, &k) in order.iter().enumerate() {
            let (w, n) = (&windings[k], place + 1);
            let side = w.side;
            self.call(e, &format!("CGMES.Terminal{side}"), &format!("{key}:t{n}"));
            self.call(
                e,
                &format!("CGMES.TransformerEnd{side}"),
                &format!("{key}:end{n}"),
            );
            let t = self.connect_as((&id, key), (e.id(), side), n, ends[k]);
            let bv = self.level_at(ends[k]).bv.clone();
            let b = &mut self.b;
            let end = transformer_end(b, (key, name), &id, n, &t, &bv, w.rated, grid::STAR);
            end_values(b, &end, &w.z);
            if let Some(mva) = w.mva.filter(|s| positive(*s)) {
                b.num(&end, "PowerTransformerEnd.ratedS", mva);
            }
            if let Some(clocks) = &clocks {
                // End 1 has the clock 0.
                let clock = (clocks[k] - clocks[order[0]]).rem_euclid(12);
                b.clear(&end, "PowerTransformerEnd.phaseAngleClock");
                b.int(&end, "PowerTransformerEnd.phaseAngleClock", clock);
            }
            self.end_sequence(&end, e, (side, windings.len()), w.scale);
            self.limits(e, key, &side.to_string(), &t);
            if !two || side == 1 {
                let suffix = if two { String::new() } else { side.to_string() };
                self.taps(e, key, &suffix, &end, w);
            }
        }
    }

    /// The tap changers `suffix` of `e`, at the end `end`.
    fn taps(&mut self, e: &Element, key: &str, suffix: &str, end: &str, w: &Winding) {
        let name = name_of(e);
        let own = match suffix {
            "" => key.to_string(),
            side => format!("{key}:winding{side}"),
        };
        let of = (own.as_str(), name);
        for (kind, made) in [("ratio", "tap"), ("phase", "shift")] {
            let Some(changer) = e.child(&format!("{kind}TapChanger{suffix}")) else {
                continue;
            };
            let Some(tap) = Tap::of(changer) else {
                continue;
            };
            let class = match kind {
                "ratio" => "RatioTapChanger",
                _ => "PhaseTapChanger",
            };
            // IIDM has one at side 1 for either winding of two.
            let sides = if suffix.is_empty() { "12" } else { suffix };
            for side in sides.chars() {
                self.call(e, &format!("CGMES.{class}{side}"), &format!("{own}:{made}"));
            }
            let on_load = changer.is("loadTapChangingCapabilities");
            let (step, even) = tap.even();
            let table = (kind == "phase" || !even).then(|| {
                let key = format!("{own}:{made} table");
                let points = tap.points.iter().copied();
                let shifts = kind == "phase";
                tap_table(&mut self.b, (&key, name), shifts, tap.steps.low, points)
            });
            let (b, sv) = (&mut self.b, &mut self.sv);
            let id = match (kind, table) {
                ("phase", Some(table)) => {
                    phase_table(b, of, end, w.rated, tap.steps, &table, on_load, false, sv)
                }
                (_, table) => {
                    let id =
                        ratio_changer(b, of, end, w.rated, tap.steps, step, on_load, false, sv);
                    if let Some(table) = table {
                        b.link(&id, "RatioTapChanger.RatioTapChangerTable", &table);
                    }
                    id
                }
            };
            if let Some(last) = self.sv.taps.last_mut() {
                last.1 = tap.solved;
            }
            self.tap_control(e, changer, (&format!("{own}:{made}"), name), id);
        }
    }

    /// What the tap changer `id` is to hold.
    fn tap_control(
        &mut self,
        e: &Element,
        changer: &Element,
        (key, name): (&str, &str),
        id: String,
    ) {
        // From version 1.18 on, an element of its own.
        let of = changer.child("voltageRegulation").unwrap_or(changer);
        let phase = changer.name.starts_with("phase");
        let mode = of.first(&["mode", "regulationMode"]);
        let on = of.is("regulating") && mode != Some("FIXED_TAP");
        let target = of.first_num(&["targetValue", "regulationValue", "targetV"]);
        let at = of.child("terminalRef").and_then(terminal_of);
        let rows = || {
            let mut fields = Map::some(
                of,
                &[
                    "mode",
                    "regulationMode",
                    "targetValue",
                    "regulationValue",
                    "targetV",
                    "targetDeadband",
                    "regulating",
                ],
            );
            if let Some((id, side)) = &at {
                fields.push(("terminalRef.id".into(), value_of(id)));
                fields.push(("terminalRef.side".into(), value_of(&side.to_string())));
            }
            fields
        };
        let mode = match (phase, mode) {
            (true, Some("ACTIVE_POWER_CONTROL")) => Some("activePower"),
            (false, None | Some("VOLTAGE")) => Some("voltage"),
            (false, Some("REACTIVE_POWER")) => Some("reactivePower"),
            _ => None,
        };
        let (Some(mode), Some(target), Some(at)) = (mode, target, at.clone()) else {
            if on {
                let fields = rows();
                self.records_of(changer, e, fields);
                self.note(match phase && mode.is_none() {
                    true => "phase tap changer(s) that limit a current: written without a control",
                    false => {
                        "tap changer(s) that regulate without a set point or a terminal, or \
                         another quantity: written without a control"
                    }
                });
            }
            return;
        };
        self.holds.push(Hold {
            equipment: id,
            tap: true,
            key: key.to_string(),
            name: name.to_string(),
            id: e.id().to_string(),
            mode,
            on,
            target,
            deadband: of.num("targetDeadband"),
            discrete: true,
            at,
            called: None,
        });
    }

    fn records_of(&mut self, child: &Element, of: &Element, fields: Fields) {
        self.records
            .push(crate::SourceRecord::new(&child.name, of.id(), fields));
    }

    // --- Limits ---

    /// The limits that `e` has for its side `side`, `""` for a boundary line, at
    /// `terminal`.
    pub(super) fn limits(&mut self, e: &Element, key: &str, side: &str, terminal: &str) {
        let groups: Vec<&Element> = e
            .children
            .iter()
            .filter(|c| c.name == format!("operationalLimitsGroup{side}"))
            .collect();
        for (k, group) in groups.iter().enumerate() {
            let name = named(group, "CGMES.OperationalLimitSetName").unwrap_or(group.id());
            let key = format!("{key}:limits{side}:{}", k + 1);
            if let Some(uuid) = named(group, "CGMES.OperationalLimitSetRdfID") {
                self.call_as(uuid, &key);
            }
            self.limit_set(e, group, "", (&key, name), terminal);
        }
        self.limit_set(
            e,
            e,
            side,
            (&format!("{key}:limits{side}"), "limits"),
            terminal,
        );
        if groups.len() > 1 {
            let selected = [
                format!("selectedOperationalLimitsGroupId{side}"),
                format!("selectedOperationalLimitsGroupIds{side}"),
            ];
            let fields = Self::some(e, &[&selected[0], &selected[1]]);
            let which = fields.first().and_then(|(name, _)| e.get(name));
            let which = which.unwrap_or("none").to_string();
            self.lose(
                e,
                fields,
                &format!(
                    "side(s) of branches with several groups of limits, of which {which} is \
                     selected: all are written, as CGMES has no selection"
                ),
            );
        }
    }

    /// The limits in `of`, called `currentLimits` and `side`, as one set.
    fn limit_set(
        &mut self,
        e: &Element,
        of: &Element,
        side: &str,
        (key, name): (&str, &str),
        terminal: &str,
    ) {
        let mut first = true;
        for (kind, class) in [
            ("current", "CurrentLimit"),
            ("activePower", "ActivePowerLimit"),
            ("apparentPower", "ApparentPowerLimit"),
        ] {
            // A set has one permanent limit, so each kind has a set of its own. The
            // first has the group's own id.
            let mut set: Option<String> = None;
            for limits in of.all(&format!("{kind}Limits{side}")) {
                if limits.get("detectionKind") == Some("LOW") {
                    let fields = limits.row();
                    self.records_of(limits, e, fields);
                    self.note("set(s) of limits from below left out");
                    continue;
                }
                let mut all: Vec<(String, Option<f64>, f64, String)> = Vec::new();
                if let Some(value) = limits.num("permanentLimit") {
                    let called = format!("CGMES.OperationalLimit_{class}_patl");
                    all.push(("PATL".into(), None, value, called));
                }
                for t in limits.all("temporaryLimit") {
                    // Without a value it is only a name for what is above the others.
                    let value = t.num("value").filter(|v| *v < 1e300);
                    let duration = t.num("acceptableDuration").filter(|d| *d < 2147483647.0);
                    let (Some(value), Some(duration)) = (value, duration) else {
                        let fields = t.row();
                        self.records_of(t, e, fields);
                        self.note("temporary limit(s) without a value or a duration left out");
                        continue;
                    };
                    let name = t.get("name").unwrap_or("TATL").to_string();
                    let called = format!("CGMES.OperationalLimit_{class}_tatl_{duration}");
                    all.push((name, Some(duration), value, called));
                }
                for (n, (label, duration, value, called)) in all.into_iter().enumerate() {
                    let set = set
                        .get_or_insert_with(|| {
                            let more = format!("{key}:{class}");
                            let key = if first { key } else { more.as_str() };
                            grid::limit_set(&mut self.b, key, name, terminal)
                        })
                        .clone();
                    first = false;
                    let kind = self.limit_type(duration);
                    let key = format!("{key}:{class}:{n}");
                    if let Some(uuid) = named(of, &called) {
                        self.call_as(uuid, &key);
                    }
                    let b = &mut self.b;
                    let id = b.add(class, &key, &label);
                    b.link(&id, "OperationalLimit.OperationalLimitSet", &set);
                    b.link(&id, "OperationalLimit.OperationalLimitType", &kind);
                    let normal = called.replace("OperationalLimit_", "normalValue_");
                    let normal = named(of, &normal).and_then(super::parse::number);
                    b.num(
                        &id,
                        &format!("{class}.normalValue"),
                        normal.unwrap_or(value),
                    );
                    b.num(&id, &format!("{class}.value"), value);
                }
            }
        }
    }

    fn limit_type(&mut self, duration: Option<f64>) -> String {
        let name = duration.map_or("PATL".to_string(), |d| format!("TATL {d}"));
        let b = &mut self.b;
        let types = self.limit_types.entry(name);
        let of = types.key().clone();
        types
            .or_insert_with(|| grid::limit_type(b, &of, duration))
            .clone()
    }

    // --- Boundary lines ---

    fn boundary_lines(&mut self) {
        let items = self.take("boundaryLine");
        let index: HashMap<&str, usize> = (items.iter().enumerate())
            .map(|(i, item)| (item.element.id(), i))
            .collect();
        let mut single = vec![true; items.len()];
        let mut groups: Vec<(Option<&Element>, Vec<usize>)> = Vec::new();
        for tie in self.others.remove("tieLine").unwrap_or_default() {
            let halves = ["1", "2"].map(|k| {
                let id = tie.get(&format!("boundaryLineId{k}"))?;
                index.get(id).copied().filter(|&i| single[i])
            });
            let [Some(a), Some(b)] = halves else {
                self.lose(
                    tie,
                    tie.row(),
                    "tie line(s) without two boundary lines left out",
                );
                continue;
            };
            (single[a], single[b]) = (false, false);
            groups.push((Some(tie), vec![a, b]));
        }
        groups.extend(
            (0..items.len())
                .filter(|&i| single[i])
                .map(|i| (None, vec![i])),
        );
        let pairing = |i: usize| {
            let key = items[i].element.get("pairingKey").map(str::trim);
            key.filter(|k| !k.is_empty())
        };
        let mut uses: HashMap<&str, usize> = HashMap::new();
        for (_, of) in &groups {
            if let Some(key) = pairing(of[0]) {
                *uses.entry(key).or_default() += 1;
            }
        }
        for (tie, of) in &groups {
            let halves: Vec<&Item> = of.iter().map(|&i| &items[i]).collect();
            let shared = pairing(of[0]).filter(|key| uses[key] == 1);
            self.boundary(*tie, &halves, pairing(of[0]), shared.is_some());
        }
    }

    /// The boundary lines `halves` with the point where they end. `shared` is of
    /// a pairing key that the file has once: the point is then the one that
    /// another file with this key has.
    fn boundary(
        &mut self,
        tie: Option<&Element>,
        halves: &[&Item],
        key: Option<&str>,
        shared: bool,
    ) {
        let mut near = Vec::new();
        for half in halves {
            let Some([end]) = self.ends(half, "boundary line(s)") else {
                continue;
            };
            near.push((*half, end));
        }
        let Some(&(first, at)) = near.first() else {
            return;
        };
        let of = tie.unwrap_or(first.element);
        let name = key.unwrap_or_else(|| name_of(of)).to_string();
        let own = format!("{}:boundary", key_of(of.id()));
        let (level, kv) = (self.points[at.point].level, self.level_at(at).kv);
        let (bv, region) = {
            let level = self.level_at(at);
            (level.bv.clone(), level.region.clone())
        };
        for (class, made) in [("ConnectivityNode", "node"), ("TopologicalNode", "tnode")] {
            let name = format!("CGMES.{class}_Boundary");
            for (half, _) in &near {
                self.call(half.element, &name, &format!("{own}:{made}"));
            }
        }
        let xnode = format!("xnode:{name}");
        let mut add = |class: &str, made: &str| {
            let b = &mut self.b;
            let kept = b.is_called(&format!("{own}:{made}"));
            match shared && !kept {
                true => b.add_shared(XNODE_SEED, class, &format!("{xnode}:{made}"), &name),
                false => b.add(class, &format!("{own}:{made}"), &name),
            }
        };
        let line = add("Line", "line");
        let cn = add("ConnectivityNode", "node");
        let tn = add("TopologicalNode", "tnode");
        let point = add("BoundaryPoint", "boundary");
        let b = &mut self.b;
        b.link(&line, "Line.Region", &region);
        b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", &line);
        b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);
        b.link(&tn, "TopologicalNode.BaseVoltage", &bv);
        b.link(&tn, "TopologicalNode.ConnectivityNodeContainer", &line);
        b.link(&point, "BoundaryPoint.ConnectivityNode", &cn);
        b.flag(&point, "BoundaryPoint.isDirectCurrent", false);
        b.flag(&point, "BoundaryPoint.isExcludedFromAreaInterchange", false);
        let sides = [Some(near[0]), near.get(1).copied()];
        for (side, half) in ["from", "to"].into_iter().zip(sides) {
            let country = half.and_then(|(_, end)| self.country(end));
            let end = half.map_or(name.clone(), |(_, end)| self.points[end.point].name.clone());
            let b = &mut self.b;
            b.text(&point, &format!("BoundaryPoint.{side}EndName"), &end);
            if let Some(country) = country {
                b.text(&point, &format!("BoundaryPoint.{side}EndIsoCode"), &country);
                b.text(&point, &format!("BoundaryPoint.{side}EndNameTso"), &country);
            }
        }
        // A node like the others from here on.
        let far = self.points.len();
        self.points.push(Point {
            level,
            key: own.clone(),
            name: name.clone(),
        });
        self.root.push(far);
        self.nodes.push([cn, tn]);

        for &(half, end) in &near {
            self.half(half, end, far, kv);
        }
        if let Some(tie) = tie {
            self.note("tie line(s) written as two lines that meet at a boundary point");
            self.general(tie);
            self.uses(first.element, "CGMES.EquivalentInjection");
        }
        self.boundary_injection(tie.is_some(), &near, far, (&own, &name), &line);
    }

    /// The country that the substation at `end` is in.
    fn country(&self, end: End) -> Option<String> {
        self.station_of(end)?.get("country").map(str::to_string)
    }

    /// One boundary line, from `end` to the node `far`.
    fn half(&mut self, item: &Item, end: End, far: usize, kv: f64) {
        let e = item.element;
        let (key, name) = (item.key.as_str(), name_of(e));
        let z = self.some_impedance((e.or("r", 0.0), e.or("x", 0.0)), kv);
        let z = Impedance {
            r: z.0,
            x: z.1,
            g: e.or("g", 0.0),
            b: e.or("b", 0.0),
        };
        let level = self.level_at(end);
        let (bv, region) = (level.bv.clone(), level.region.clone());
        let id = self.b.add(branch_class(&z), key, name);
        describe(&mut self.b, &id, e);
        self.ids.insert(e.id().into(), id.clone());
        self.service(&id, true);
        branch_values(&mut self.b, &id, (key, name), &z, 0.0, &bv, &region);
        for name in ["CGMES.Terminal1", "CGMES.Terminal"] {
            self.call(e, name, &format!("{key}:t1"));
        }
        self.call(e, "CGMES.Terminal_Boundary", &format!("{key}:t2"));
        let t = self.connect((&id, key), (e.id(), 1), end);
        let there = End {
            point: far,
            on: true,
        };
        self.connect((&id, key), (e.id(), 2), there);
        self.limits(e, key, "", &t);
        self.join([end, there]);
        self.general(e);

        let known = named(e, "v").zip(named(e, "angle"));
        let known =
            known.and_then(|(v, a)| Some((super::parse::number(v)?, super::parse::number(a)?)));
        if known.is_some() {
            self.uses(e, "v");
            self.uses(e, "angle");
        }
        let volts = known.or_else(|| {
            let near = *self.volts.get(&self.root[end.point])?;
            across(near, (e.num("p")?, e.num("q")?), &z).filter(|_| end.on)
        });
        if let Some(volts) = volts {
            self.volts.entry(far).or_insert(volts);
        }
    }

    /// What flows beyond the boundary: the load there, less a generation. The two
    /// halves of a tie line have none.
    fn boundary_injection(
        &mut self,
        tied: bool,
        near: &[(&Item, End)],
        far: usize,
        (own, name): (&str, &str),
        line: &str,
    ) {
        let e = near[0].0.element;
        let key = format!("{own}:injection");
        self.call(e, "CGMES.EquivalentInjection", &key);
        self.call(e, "CGMES.EquivalentInjectionTerminal", &format!("{key}:t1"));
        let (mut p, mut q) = (e.or("p0", 0.0), e.or("q0", 0.0));
        if tied {
            for (half, _) in near {
                let e = half.element;
                if e.or("p0", 0.0) != 0.0 || e.or("q0", 0.0) != 0.0 {
                    self.lose(
                        e,
                        Self::some(e, &["p0", "q0"]),
                        "boundary line(s) with a load for when they are not part of a tie line: \
                         left out",
                    );
                }
            }
            (p, q) = (0.0, 0.0);
        }
        let hold = e.child("voltageRegulation");
        let on = e.is("generationVoltageRegulationOn") || hold.is_some_and(|h| h.is("regulating"));
        let target = e.first_num(&["generationTargetV", "generationLocalTargetV"]);
        let generation = e.num("generationTargetP").is_some() && !tied;
        if generation {
            p -= e.or("generationTargetP", 0.0);
            q -= e
                .first_num(&["generationTargetQ", "generationLocalTargetQ"])
                .unwrap_or(0.0);
            let of = |(name, _): &(String, _)| {
                name.starts_with("generation") || name.contains("eactive") || name.ends_with('0')
            };
            let fields = e.row().into_iter().filter(of).collect();
            self.lose(
                e,
                fields,
                "boundary line(s) with a generation, written together with their load",
            );
        }
        let b = &mut self.b;
        let id = b.add("EquivalentInjection", &key, &format!("{name} injection"));
        b.link(&id, "Equipment.EquipmentContainer", line);
        b.flag(&id, "Equipment.inService", true);
        b.num(&id, "EquivalentInjection.p", p);
        b.num(&id, "EquivalentInjection.q", q);
        let holds = target.filter(|_| generation);
        b.flag(
            &id,
            "EquivalentInjection.regulationCapability",
            holds.is_some(),
        );
        if let Some(target) = holds {
            b.flag(&id, "EquivalentInjection.regulationStatus", on);
            b.num(&id, "EquivalentInjection.regulationTarget", target);
        }
        let [cn, tn] = &self.nodes[far];
        let t = terminal(b, &id, &key, 1, cn, tn, true);
        if !(holds.is_some() && on) {
            self.sv.flow.push((t, p, q));
        }
    }
}

/// The voltage (kV, degrees) at the far end of a line of `z`, from the one at
/// the near end and the power (MW, Mvar) that goes in there.
fn across((v, degrees): Complex, (p, q): Complex, z: &Impedance) -> Option<Complex> {
    let half = (z.g / 2.0, z.b / 2.0);
    let current = minus((p / v, -q / v), times((v, 0.0), half));
    let far = minus((v, 0.0), times((z.r, z.x), current));
    let there = (size(far), degrees + far.1.atan2(far.0).to_degrees());
    (there.0.is_finite() && positive(there.0)).then_some(there)
}

/// The element and side a reference to a terminal names.
pub(super) fn terminal_of(e: &Element) -> Option<(String, usize)> {
    let side = match e.first(&["side", "number"]) {
        Some("TWO") => 2,
        Some("THREE") => 3,
        _ => 1,
    };
    Some((e.get("id")?.to_string(), side))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_voltage_beyond_a_line_gives_its_flow_back() {
        let z = Impedance {
            r: 1.0,
            x: 10.0,
            g: 1e-5,
            b: 2e-4,
        };
        let (v, s) = ((400.0, 5.0), (300.0, -50.0));
        let far = across(v, s, &z).unwrap();
        // The power out of the far end, seen as going in there, leads back.
        let phasor = |(v, a): Complex| (v * a.to_radians().cos(), v * a.to_radians().sin());
        let (near, there) = (phasor(v), phasor(far));
        let y = inverse((z.r, z.x));
        let half = (z.g / 2.0, z.b / 2.0);
        let current = times(minus(there, near), y);
        let shunt = times(there, half);
        let current = (current.0 + shunt.0, current.1 + shunt.1);
        let back = across(far, times(there, (current.0, -current.1)), &z).unwrap();
        assert!(
            (back.0 - v.0).abs() < 1e-9 && (back.1 - v.1).abs() < 1e-9,
            "{back:?}"
        );
    }

    #[test]
    fn a_line_with_a_transformers_admittances_is_one() {
        let (a, z2, h): (f64, Complex, Complex) = (138.0 / 69.0, (0.5, 5.0), (1e-6, 2e-5));
        // The π of a transformer with z2 and h at side 2.
        let y2 = inverse(z2);
        let series = over(y2, a);
        let own = |by: f64| over((y2.0 + h.0 / 2.0, y2.1 + h.1 / 2.0), by);
        let ends = [minus(own(a * a), series), minus(own(1.0), series)];
        let (z, y) = ratio_of_nominal(inverse(series), ends, a).unwrap();
        assert!(size(minus(z, times(z2, (a * a, 0.0)))) < 1e-9);
        assert!(size(minus(y, over(h, a * a))) < 1e-12);
        assert!(ratio_of_nominal((1.0, 10.0), [(0.0, 1e-4); 2], a).is_none());
    }
}
