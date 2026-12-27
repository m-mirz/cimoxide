//! Lines, impedances and transformers.
//!
//! **Parallel circuits** are one line, and parallel transformers one, of their
//! joint impedance and rating.
//!
//! **Transformers** are T circuits in pandapower unless it is told otherwise,
//! with the magnetising admittance halfway through the leakage impedance. CGMES
//! has it at end 1. That moves a voltage by less than 0.001 per unit, and mostly by
//! far less.
//!
//! **The phase shift** of a transformer is its phase angle clock where it is a
//! multiple of 30 degrees, which a balanced load flow leaves out. Where the clocks
//! around a loop do not add up, leaving them out would leave out a current too: the
//! transformer that closes the loop has the clock that would add up, and the rest as
//! a phase tap changer at a fixed step. So does one whose shift is no multiple of 30.
//!
//! **A tap changer** is one only with a `tap_changer_type`; without, pandapower
//! ignores the tap position. [`crate::windings`] has what the steps do.

use super::map::{Map, wrap};
use super::parse::Row;
use super::sequence::Zero;
use crate::grid::{
    Impedance, STAR, Steps, branch_class, branch_values, end_values, fixed_shift, phase_changer,
    transformer_end,
};
use crate::windings::{Tap, Z, leakage, magnetising, star};

/// The columns of a tap changer.
struct Columns {
    side: &'static str,
    kind: &'static str,
    at: &'static str,
    neutral: &'static str,
    lowest: &'static str,
    highest: &'static str,
    percent: &'static str,
    degrees: &'static str,
}

const FIRST: Columns = Columns {
    side: "tap_side",
    kind: "tap_changer_type",
    at: "tap_pos",
    neutral: "tap_neutral",
    lowest: "tap_min",
    highest: "tap_max",
    percent: "tap_step_percent",
    degrees: "tap_step_degree",
};

const SECOND: Columns = Columns {
    side: "tap2_side",
    kind: "tap2_changer_type",
    at: "tap2_pos",
    neutral: "tap2_neutral",
    lowest: "tap2_min",
    highest: "tap2_max",
    percent: "tap2_step_percent",
    degrees: "tap2_step_degree",
};

/// A winding. The first is the one the others' angles are against.
struct Winding {
    point: usize,
    kv: f64,
    mva: f64,
    /// Degrees it lags the first.
    lag: f64,
    connection: &'static str,
    tap: Option<Tap>,
}

struct Unit {
    windings: Vec<Winding>,
    /// Of two windings, the one that becomes end 1 has all of it.
    z: Vec<Z>,
    /// The impedances at each step of one winding's tap changer.
    varying: Option<(usize, Vec<Vec<Z>>)>,
    /// The magnetising admittance, and the winding it is at.
    y: (usize, Z),
    zero: Option<Zero>,
    parallel: f64,
}

/// The windings' connections that a vector group names, `Dyn5` or `YNyn`.
fn connections<const N: usize>(group: Option<&str>) -> [&'static str; N] {
    let group = group.unwrap_or_default().to_ascii_lowercase();
    let mut letters = group.chars().peekable();
    std::array::from_fn(|_| {
        let kind = letters.next();
        let neutral = letters.next_if_eq(&'n').is_some();
        // The clock's digits, where they stand between two windings.
        while letters.next_if(char::is_ascii_digit).is_some() {}
        match (kind, neutral) {
            (Some('d'), _) => "D",
            (Some('y'), true) => "Yn",
            (Some('z'), true) => "Zn",
            (Some('z'), false) => "Z",
            _ => STAR.0,
        }
    })
}

/// The hours of a clock that `degrees` are, where they are any.
fn hours(degrees: f64) -> Option<i64> {
    let hours = degrees / 30.0;
    ((hours - hours.round()).abs() < 1e-6).then(|| (hours.round() as i64).rem_euclid(12))
}

impl Map<'_> {
    pub(super) fn lines(&mut self) {
        for row in self.net.table("line").rows() {
            let columns = ["from_bus", "to_bus"];
            let Some(ends) = self.ends(row, columns, "line", "line(s)") else {
                continue;
            };
            let n = row.or("parallel", 1.0).max(1.0);
            let km = row.or("length_km", 1.0);
            let of = |column: &str| row.or(column, 0.0) * km;
            let omega = std::f64::consts::TAU * self.net.frequency;
            let kv = self.kv(ends[0]);
            let mut z = Impedance {
                r: of("r_ohm_per_km") / n,
                x: of("x_ohm_per_km") / n,
                g: of("g_us_per_km") * 1e-6 * n,
                b: omega * of("c_nf_per_km") * 1e-9 * n,
            };
            if z.r == 0.0 && z.x == 0.0 {
                self.note("line(s) without an impedance given a reactance of 0.00001 pu");
                z.x = Self::least_x(kv);
            }
            let id = self.branch(row, ends, &z, km);
            self.line_sequence(row, &id, km, n);
            if n > 1.0 {
                let text = format!("line {}, {n} parallel circuits", row.index());
                self.b.clear(&id, "IdentifiedObject.description");
                self.b.text(&id, "IdentifiedObject.description", &text);
            }
        }
    }

    /// A branch that is no transformer.
    fn branch(&mut self, row: Row, ends: [usize; 2], z: &Impedance, km: f64) -> String {
        let on = row.flag("in_service") != Some(false);
        let [a, b] = ends.map(|p| self.kv(p));
        if a != b {
            self.lose(
                row,
                "branch(es) between buses of different nominal voltages: pandapower counts a side \
                 per unit of its own bus, CGMES both in the first one's ohms",
            );
        }
        let id = self.equipment(row, branch_class(z), "", on);
        let (key, name) = (format!("{}:{}", row.table.name, row.index()), row.name());
        let bv = self.place(ends[0]).bv.clone();
        let of = (key.as_str(), name.as_str());
        branch_values(&mut self.b, &id, of, z, km, &bv, &self.region);
        let amps = row.or("max_i_ka", 0.0) * 1e3;
        let amps = amps * row.or("df", 1.0) * row.or("parallel", 1.0).max(1.0);
        for (k, point) in ends.into_iter().enumerate() {
            let connected = self.bus_on(point);
            let t = self.connect(&id, &key, k + 1, point, connected);
            self.limit(of, k + 1, &t, amps);
        }
        if on && ends.iter().all(|&p| self.bus_on(p)) {
            self.joins(ends[0], ends[1], 0);
        }
        id
    }

    /// Branches given per unit of a rating of their own.
    pub(super) fn impedances(&mut self) {
        for row in self.net.table("impedance").rows() {
            let columns = ["from_bus", "to_bus"];
            let Some(ends) = self.ends(row, columns, "impedance", "impedance(s)") else {
                continue;
            };
            let kv = self.kv(ends[0]);
            let ohm = kv * kv / row.positive("sn_mva").unwrap_or(self.net.base_mva);
            let z = |r: &str, x: &str| [row.or(r, 0.0) * ohm, row.or(x, 0.0) * ohm];
            let [forth, back] = [z("rft_pu", "xft_pu"), z("rtf_pu", "xtf_pu")];
            let y = |g: &str, b: &str| (row.or(g, 0.0) / ohm, row.or(b, 0.0) / ohm);
            let shunts = [y("gf_pu", "bf_pu"), y("gt_pu", "bt_pu")];
            let [r, mut x] = forth;
            if r == 0.0 && x == 0.0 {
                self.note("impedance(s) of none given a reactance of 0.00001 pu");
                x = Self::least_x(kv);
            }
            // Only a line has shunt admittances, the same at both ends.
            let alike = forth == back && shunts[0] == shunts[1];
            let whole = |v: f64| if alike { 2.0 * v } else { 0.0 };
            let z = Impedance {
                r,
                x,
                g: whole(shunts[0].0),
                b: whole(shunts[0].1),
            };
            let id = match forth == back {
                true => self.branch(row, ends, &z, 0.0),
                false => self.unlike(row, ends, forth, back),
            };
            self.impedance_sequence(row, &id, ohm);
            if !alike {
                let on = row.flag("in_service") != Some(false);
                for (k, y) in shunts.into_iter().enumerate() {
                    if y != (0.0, 0.0) {
                        let part = format!("shunt{}", k + 1);
                        self.shunt_beside(row, &part, ends[k], y, on);
                    }
                }
            }
        }
    }

    /// A branch whose impedance differs by the direction.
    fn unlike(&mut self, row: Row, ends: [usize; 2], forth: Z, back: Z) -> String {
        let on = row.flag("in_service") != Some(false);
        let place = self.place(ends[0]).clone();
        let id = self.equipment(row, "EquivalentBranch", &place.vl, on);
        let b = &mut self.b;
        b.link(&id, "ConductingEquipment.BaseVoltage", &place.bv);
        for (attr, v) in [
            ("r", forth[0]),
            ("x", forth[1]),
            ("r21", back[0]),
            ("x21", back[1]),
        ] {
            b.num(&id, &format!("EquivalentBranch.{attr}"), v);
        }
        let key = format!("impedance:{}", row.index());
        for (k, point) in ends.into_iter().enumerate() {
            let connected = self.bus_on(point);
            self.connect(&id, &key, k + 1, point, connected);
        }
        if on && ends.iter().all(|&p| self.bus_on(p)) {
            self.joins(ends[0], ends[1], 0);
        }
        id
    }

    // --- Transformers ---

    pub(super) fn transformers(&mut self) {
        for row in self.net.table("trafo").rows() {
            self.two_windings(row);
        }
        for row in self.net.table("trafo3w").rows() {
            self.three_windings(row);
        }
    }

    /// The steps of the tap changer `c`, around the position it is at.
    fn steps(&mut self, row: Row, c: &Columns) -> Steps {
        let whole = |v: f64| v.round() as i64;
        let neutral = whole(row.or(c.neutral, 0.0));
        let given = row.or(c.at, neutral as f64);
        let at = whole(given);
        if (given - at as f64).abs() > 1e-9 {
            self.lose(row, "tap(s) between two steps moved to the nearer one");
        }
        let mut low = row.num(c.lowest).map_or(neutral.min(at), whole);
        let mut high = row.num(c.highest).map_or(neutral.max(at), whole);
        if at < low || at > high {
            self.lose(row, "tap(s) beyond their range, which is widened to them");
        }
        (low, high) = (low.min(at).min(neutral), high.max(at).max(neutral));
        // One step at least, as the standard wants it.
        if low == high {
            high += 1;
        }
        Steps {
            low,
            high,
            neutral,
            at,
        }
    }

    /// The tap changer `c`, and the winding of `sides` it is of.
    fn tap(
        &mut self,
        row: Row,
        c: &Columns,
        sides: &[&str],
        at_terminal: bool,
    ) -> Option<(usize, Tap)> {
        let side = row.text(c.side);
        let Some(kind) = row.text(c.kind) else {
            let moved = row.num(c.at).is_some_and(|at| at != row.or(c.neutral, 0.0));
            if moved {
                self.lose(
                    row,
                    "transformer(s) with a tap position but no type of tap changer, which \
                     pandapower ignores: so here",
                );
            }
            return None;
        };
        let winding = sides.iter().position(|s| Some(*s) == side)?;
        let steps = self.steps(row, c);
        let (percent, degrees) = (row.or(c.percent, 0.0), row.or(c.degrees, 0.0));
        let tap = if kind == "Ideal" && percent != 0.0 {
            // A voltage across two equal ones, which turns and does not lengthen.
            let points = (steps.low..=steps.high)
                .map(|step| {
                    let n = (step - steps.neutral) as f64;
                    let half = (n * percent / 200.0).clamp(-1.0, 1.0);
                    (1.0, 2.0 * half.asin().to_degrees())
                })
                .collect();
            Some(Tap {
                steps,
                points,
                percent: None,
                at_terminal,
            })
        } else {
            let du = if kind == "Ideal" {
                0.0
            } else {
                percent / 100.0
            };
            // Without a voltage added there is nothing to turn, but in an ideal one.
            let phi = if kind == "Ideal" || du != 0.0 {
                degrees
            } else {
                0.0
            };
            Tap::even(steps, du, phi, at_terminal)
        };
        tap.map(|tap| (winding, tap))
    }

    /// The tap changer that a table has step by step, and the rows of its steps.
    fn tabled(
        &mut self,
        row: Row,
        sides: &[&str],
        at_terminal: bool,
    ) -> Option<(usize, Tap, Vec<usize>)> {
        if !row.is("tap_dependency_table") {
            return None;
        }
        let net = self.net;
        let table = net.table("trafo_characteristic_table");
        let id = row.refer("id_characteristic_table");
        let mut rows: Vec<(i64, usize)> = table
            .rows()
            .filter(|r| id.is_some() && r.refer("id_characteristic") == id)
            .filter_map(|r| Some((r.num("step")?.round() as i64, r.at)))
            .collect();
        rows.sort_unstable();
        rows.dedup_by_key(|(step, _)| *step);
        let side = row.text("tap_side");
        let winding = sides.iter().position(|s| Some(*s) == side);
        let (Some(winding), Some(&(low, _)), Some(&(high, _))) =
            (winding, rows.first(), rows.last())
        else {
            self.lose(
                row,
                "transformer(s) whose table of steps is not there: as without a tap changer",
            );
            return None;
        };
        let neutral = row.or("tap_neutral", 0.0).round() as i64;
        let at = row.or("tap_pos", neutral as f64).round() as i64;
        if high == low || rows.len() as i64 != high - low + 1 || !(low..=high).contains(&at) {
            self.lose(
                row,
                "transformer(s) whose table of steps has gaps, or not the present one: as without \
                 a tap changer",
            );
            return None;
        }
        let steps = Steps {
            low,
            high,
            neutral: neutral.clamp(low, high),
            at,
        };
        let rows: Vec<usize> = rows.into_iter().map(|(_, at)| at).collect();
        let points = rows.iter().map(|&at| {
            let r = Row { table, at };
            (
                r.positive("voltage_ratio").unwrap_or(1.0),
                r.or("angle_deg", 0.0),
            )
        });
        let tap = Tap {
            steps,
            points: points.collect(),
            percent: None,
            at_terminal,
        };
        Some((winding, tap, rows))
    }

    fn two_windings(&mut self, row: Row) {
        const SIDES: [&str; 2] = ["hv", "lv"];
        let columns = ["hv_bus", "lv_bus"];
        let Some(ends) = self.ends(row, columns, "trafo", "transformer(s)") else {
            return;
        };
        let Some(mva) = row.positive("sn_mva") else {
            self.lose(row, "transformer(s) without a rating left out");
            return;
        };
        let of = |r: Row| {
            let loss = r.or("vkr_percent", 0.0) * 10.0 * mva;
            leakage(r.or("vk_percent", 0.0), loss, mva)
        };
        let mut taps = [None, None];
        let mut varying = None;
        if let Some((k, tap, rows)) = self.tabled(row, &SIDES, true) {
            let table = self.net.table("trafo_characteristic_table");
            let z: Vec<Vec<Z>> = rows
                .into_iter()
                .map(|at| vec![of(Row { table, at }), [0.0; 2]])
                .collect();
            varying = Some((k, z));
            taps[k] = Some(tap);
        } else if !row.is("tap_dependency_table")
            && let Some((k, tap)) = self.tap(row, &FIRST, &SIDES, true)
        {
            taps[k] = Some(tap);
        }
        if let Some((k, tap)) = self.tap(row, &SECOND, &SIDES, true) {
            if taps[k].is_some() {
                self.lose(row, "second tap changer(s) of a winding left out");
            } else {
                taps[k] = Some(tap);
            }
        }
        let [high, low] = connections::<2>(row.text("vector_group"));
        let kv = [("vn_hv_kv", 0), ("vn_lv_kv", 1)]
            .map(|(column, k)| row.positive(column).unwrap_or_else(|| self.kv(ends[k])));
        let [of_high, of_low] = taps;
        let unit = Unit {
            windings: vec![
                Winding {
                    point: ends[0],
                    kv: kv[0],
                    mva,
                    lag: 0.0,
                    connection: high,
                    tap: of_high,
                },
                Winding {
                    point: ends[1],
                    kv: kv[1],
                    mva,
                    lag: row.or("shift_degree", 0.0),
                    connection: low,
                    tap: of_low,
                },
            ],
            z: vec![of(row), [0.0; 2]],
            varying,
            y: (
                0,
                magnetising(row.or("i0_percent", 0.0), row.or("pfe_kw", 0.0), mva),
            ),
            zero: Zero::of_two(row, mva),
            parallel: row.or("parallel", 1.0).max(1.0),
        };
        let on = row.flag("in_service") != Some(false) && ends.iter().all(|&p| self.bus_on(p));
        self.write(row, unit, on);
    }

    fn three_windings(&mut self, row: Row) {
        const SIDES: [&str; 3] = ["hv", "mv", "lv"];
        let columns = ["hv_bus", "mv_bus", "lv_bus"];
        let what = "three-winding transformer(s)";
        let Some(ends) = self.ends(row, columns, "trafo3w", what) else {
            return;
        };
        let ratings = SIDES.map(|s| row.positive(&format!("sn_{s}_mva")));
        let [Some(high), Some(medium), Some(low)] = ratings else {
            self.lose(
                row,
                "three-winding transformer(s) without a rating left out",
            );
            return;
        };
        let mva = [high, medium, low];
        // A pair's short-circuit voltage is at the smaller rating of the two.
        let pairs = [high.min(medium), medium.min(low), low.min(high)];
        let of = |r: Row| {
            star([0, 1, 2].map(|k| {
                let (s, mva) = (SIDES[k], pairs[k]);
                let loss = r.or(&format!("vkr_{s}_percent"), 0.0) * 10.0 * mva;
                leakage(r.or(&format!("vk_{s}_percent"), 0.0), loss, mva)
            }))
        };
        let at_terminal = !row.is("tap_at_star_point");
        let mut taps = [None, None, None];
        let mut varying = None;
        if let Some((k, tap, rows)) = self.tabled(row, &SIDES, at_terminal) {
            let table = self.net.table("trafo_characteristic_table");
            let z = rows.into_iter().map(|at| of(Row { table, at }));
            varying = Some((k, z.collect()));
            taps[k] = Some(tap);
        } else if !row.is("tap_dependency_table")
            && let Some((k, tap)) = self.tap(row, &FIRST, &SIDES, at_terminal)
        {
            // It turns the step by this angle and drops the step where there is none.
            if !at_terminal && row.num("tap_step_degree").is_none() {
                self.note(
                    "three-winding transformer(s) with a tap at the star point and no \
                     tap_step_degree: the tap is in the model, but pandapower's load flow \
                     leaves it out",
                );
            }
            taps[k] = Some(tap);
        }
        let connection = connections::<3>(row.text("vector_group"));
        let windings = (0..3).map(|k| {
            let s = SIDES[k];
            let lag = match k {
                0 => 0.0,
                _ => row.or(&format!("shift_{s}_degree"), 0.0),
            };
            Winding {
                point: ends[k],
                kv: row
                    .positive(&format!("vn_{s}_kv"))
                    .unwrap_or_else(|| self.kv(ends[k])),
                mva: mva[k],
                lag,
                connection: connection[k],
                tap: taps[k].take(),
            }
        });
        let windings = windings.collect();
        let at = SIDES.iter().position(|s| Some(*s) == row.text("loss_side"));
        let y = magnetising(row.or("i0_percent", 0.0), row.or("pfe_kw", 0.0), high);
        let unit = Unit {
            windings,
            z: of(row),
            varying,
            y: (at.unwrap_or(0), y),
            zero: Zero::of_three(row, pairs),
            parallel: 1.0,
        };
        let on = row.flag("in_service") != Some(false);
        self.write(row, unit, on);
    }

    fn write(&mut self, row: Row, mut unit: Unit, on: bool) {
        let points: Vec<usize> = unit.windings.iter().map(|w| w.point).collect();
        let substation = self.place(points[0]).substation.clone();
        let id = self.equipment(row, "PowerTransformer", &substation, on);
        let key = format!("{}:{}", row.table.name, row.index());
        let name = row.name();
        let of = (key.as_str(), name.as_str());
        if unit.z.iter().all(|z| z[1] == 0.0) {
            self.note("transformer(s) without reactance given one of 0.00001 pu");
            unit.z[0][1] = 1e-5 / 100.0;
        }
        // End 1 is the winding rated highest.
        let mut order: Vec<usize> = (0..unit.windings.len()).collect();
        order.sort_by(|&a, &b| unit.windings[b].kv.total_cmp(&unit.windings[a].kv));
        let two = order.len() == 2;
        if two && order[0] != 0 {
            unit.z.swap(0, 1);
            for z in unit.varying.iter_mut().flat_map(|(_, z)| z) {
                z.swap(0, 1);
            }
            unit.y.0 = 1;
            if let Some(zero) = &mut unit.zero {
                zero.z.swap(0, 1);
            }
        }

        // The present impedances; the winding with a tap changer that changes
        // them has a table, from the neutral step on.
        let mut table_of = None;
        if let Some((k, z)) = &unit.varying
            && let Some(tap) = &unit.windings[*k].tap
        {
            let at = |step: i64| &z[(step - tap.steps.low) as usize];
            let alike = z.iter().all(|z| *z == unit.z);
            unit.z = at(tap.steps.at).clone();
            if alike {
                // Nothing to say of the impedance.
            } else if !two || *k == order[0] {
                unit.z[*k] = at(tap.steps.neutral)[*k];
                table_of = Some(*k);
            } else {
                self.lose(
                    row,
                    "tap changer(s) that change the impedance of the other end: it is that of the \
                     present step",
                );
            }
        }

        // The clocks of the windings, and the shifts that are none.
        let mut clocks = vec![0; unit.windings.len()];
        let mut fixed = vec![0.0; unit.windings.len()];
        for k in 1..unit.windings.len() {
            let lag = unit.windings[k].lag;
            let live = on && self.bus_on(points[0]) && self.bus_on(points[k]);
            let whole = hours(lag);
            if let Some(hours) = whole
                && (!live || self.joins(points[0], points[k], hours))
            {
                clocks[k] = hours;
                continue;
            }
            if whole.is_some() {
                self.note(
                    "transformer(s) whose phase angle clock does not close a loop with the others': \
                     the difference is written as a fixed phase shift",
                );
            }
            // What the clocks between the two buses make already, and the rest.
            clocks[k] = match self.lag(points[0], points[k]) {
                Some(hours) => hours,
                None => {
                    if live {
                        self.joins(points[0], points[k], 0);
                    }
                    0
                }
            };
            fixed[k] = wrap(lag - 30.0 * clocks[k] as f64);
        }

        // A generator may name the transformer of its unit instead.
        let named = |machine: Row| machine.refer("power_station_trafo");
        let of_unit = row.table.name == "trafo"
            && (self.net.table("gen").rows()).any(|m| named(m).as_deref() == Some(row.index()));
        if of_unit || row.is("power_station_unit") {
            self.short_circuit = true;
            self.b
                .flag(&id, "PowerTransformer.isPartOfGeneratorUnit", true);
        }
        // Without a vector group nothing is known of the star points. The first one
        // that is earthed has the impedance to earth.
        let known = row.text("vector_group").is_some();
        let earthed = |w: &Winding| w.connection.ends_with('n');
        let neutral = unit.windings.iter().position(earthed);
        let earth = ["rn_ohm", "xn_ohm"].map(|c| row.or(c, 0.0));
        if neutral.is_none() && earth != [0.0; 2] {
            self.keep(
                row,
                &["rn_ohm", "xn_ohm"],
                "transformer(s) with an impedance to earth and no star point that has one",
            );
        }
        match &unit.zero {
            Some(_) => {
                self.short_circuit = true;
                self.keep(
                    row,
                    &["si0_hv_partial"],
                    "transformer(s) whose zero sequence leakage the file divides between the \
                     windings: CGMES has it at one end",
                );
            }
            None => self.unsaid += 1,
        }

        for (n, &k) in order.iter().enumerate() {
            let w = &unit.windings[k];
            let place = self.place(w.point).clone();
            let connected = self.bus_on(w.point);
            let t = self.connect(&id, &key, n + 1, w.point, connected);
            let ohm = w.kv * w.kv / unit.parallel;
            // End 1 has the clock 0.
            let clock = (clocks[k] - clocks[order[0]]).rem_euclid(12);
            // CGMES has it in the SC.
            self.short_circuit |= clock != 0;
            let connection = (w.connection, clock);
            let b = &mut self.b;
            let pte = transformer_end(b, of, &id, n + 1, &t, &place.bv, w.kv, connection);
            b.num(&pte, "PowerTransformerEnd.ratedS", w.mva * unit.parallel);
            let y = if unit.y.0 == k { unit.y.1 } else { [0.0; 2] };
            let z = Impedance {
                r: unit.z[k][0] * ohm,
                x: unit.z[k][1] * ohm,
                g: y[0] / ohm,
                b: y[1] / ohm,
            };
            end_values(b, &pte, &z);
            if known {
                b.flag(&pte, "TransformerEnd.grounded", earthed(w));
            }
            if earthed(w) {
                let own = if neutral == Some(k) { earth } else { [0.0; 2] };
                self.short_circuit |= own != [0.0; 2];
                b.num(&pte, "TransformerEnd.rground", own[0]);
                b.num(&pte, "TransformerEnd.xground", own[1]);
            }
            if let Some(zero) = &unit.zero {
                let y = if n == 0 { zero.y } else { [0.0; 2] };
                for (attr, v) in [
                    ("r0", zero.z[k][0] * ohm),
                    ("x0", zero.z[k][1] * ohm),
                    ("g0", y[0] / ohm),
                    ("b0", y[1] / ohm),
                ] {
                    b.num(&pte, &format!("PowerTransformerEnd.{attr}"), v);
                }
            }
            // A changer's key, of a winding but the first with its number.
            let own = match k {
                0 => key.clone(),
                k => format!("{key}:winding{}", k + 1),
            };
            let changer = (own.as_str(), name.as_str());
            let tap = w.tap.clone();
            // The winding's own shift, or, of two windings where the first has the tap
            // changer, that of the second the other way round: both at one end.
            let shift = if two && unit.windings[0].tap.is_some() && unit.windings[1].tap.is_none() {
                if k == 0 { fixed[1] } else { 0.0 }
            } else {
                -fixed[k]
            };
            if let Some(mut tap) = tap {
                // One table has both: of two tap changers at an end CGMES does not
                // say whose table is that of the impedance.
                if shift != 0.0 {
                    tap.points.iter_mut().for_each(|(_, angle)| *angle += shift);
                    tap.percent = None;
                }
                // Whether the ohms of this end are seen through the tap.
                let through = tap.at_terminal && (!two || n == 0);
                let rows = unit.varying.as_ref().filter(|_| table_of == Some(k));
                let rows: Option<Vec<Z>> = rows.map(|(_, z)| z.iter().map(|z| z[k]).collect());
                let magnetised = y != [0.0; 2];
                let points = tap.table(unit.z[k], rows.as_deref(), magnetised, through);
                tap.write(b, changer, &pte, w.kv, points, false, &mut self.sv);
            } else if shift != 0.0 {
                let (steps, degrees) = fixed_shift(shift);
                phase_changer(
                    b,
                    changer,
                    &pte,
                    w.kv,
                    z.x,
                    steps,
                    degrees,
                    false,
                    false,
                    &mut self.sv,
                );
            }
            // Its rating is what a winding may carry.
            let mva = w.mva * unit.parallel * row.or("df", 1.0);
            let amps = mva * 1e3 / (3f64.sqrt() * w.kv);
            self.limit(of, n + 1, &t, amps);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_groups() {
        assert_eq!(connections::<2>(Some("Dyn5")), ["D", "Yn"]);
        assert_eq!(connections::<2>(Some("YNyn")), ["Yn", "Yn"]);
        assert_eq!(connections::<2>(Some("Yzn")), ["Y", "Zn"]);
        assert_eq!(connections::<3>(Some("YNyn0d5")), ["Yn", "Yn", "D"]);
        assert_eq!(connections::<2>(None), ["Y", "Y"]);
    }

    #[test]
    fn a_shift_is_a_clock_only_in_steps_of_thirty_degrees() {
        assert_eq!(hours(150.0), Some(5));
        assert_eq!(hours(-30.0), Some(11));
        assert_eq!(hours(0.0), Some(0));
        assert_eq!(hours(1.4), None);
    }
}
