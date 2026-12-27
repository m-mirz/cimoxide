//! FACTS devices: static var compensators (`svc`), static synchronous ones (`ssc`)
//! and thyristor controlled series capacitors (`tcsc`).
//!
//! A thyristor's firing angle, 90 degrees where it always conducts and 180 where it
//! never does, makes one susceptance of its coil and the capacitor beside it. A
//! compensator's ratings are those at the two ends of its range of angles. The coil,
//! the capacitor and the angles themselves have no place in CGMES.

use std::f64::consts::PI;

use super::map::Map;
use super::parse::Row;
use crate::grid::UNLIMITED;

/// The susceptance of a coil of `coil` ohms at `degrees`, beside `capacitor` ohms,
/// siemens: positive where it takes reactive power.
fn susceptance(coil: f64, capacitor: f64, degrees: f64) -> f64 {
    let a = degrees.to_radians();
    (2.0 * (PI - a) + (2.0 * a).sin() + PI * coil / capacitor) / (PI * coil)
}

/// The coil and the capacitor of `row`, where it has both.
fn parts(row: Row) -> Option<(f64, f64)> {
    let of = |column: &str| row.num(column).filter(|x| *x != 0.0);
    Some((of("x_l_ohm")?, of("x_cvar_ohm")?))
}

/// What is unread of a device with thyristors.
const DESIGN: [&str; 5] = [
    "x_l_ohm",
    "x_cvar_ohm",
    "thyristor_firing_angle_degree",
    "min_angle_degree",
    "max_angle_degree",
];

impl Map<'_> {
    /// The firing angle in the results, or else what it is set to.
    fn angle(&self, row: Row) -> f64 {
        let column = "thyristor_firing_angle_degree";
        let found = self.results(row).and_then(|r| r.num(column));
        found.unwrap_or_else(|| row.or(column, 180.0))
    }

    pub(super) fn compensators(&mut self) {
        for row in self.net.table("svc").rows() {
            let Some((bus, on)) = self.at_bus(row, "static var compensator(s)") else {
                continue;
            };
            let Some((coil, capacitor)) = parts(row) else {
                self.lose(
                    row,
                    "static var compensator(s) without a coil or a capacitor left out",
                );
                continue;
            };
            let (id, t) = self.at_node(row, "StaticVarCompensator", bus, on);
            let kv = self.kv(bus);
            let at = |degrees: f64| susceptance(coil, capacitor, degrees);
            // The lowest angle takes the most.
            let most = at(row.or("min_angle_degree", 90.0));
            let least = at(row.or("max_angle_degree", 180.0));
            let holds = row.flag("controllable") != Some(false);
            let result = self.results(row).and_then(|r| r.num("q_mvar"));
            let q = result.unwrap_or_else(|| match holds {
                true => 0.0,
                false => at(self.angle(row)) * kv * kv,
            });
            let b = &mut self.b;
            // One that only takes, or only gives, is able to do neither as well.
            let capacitive = 1.0 / (-least).max(1e-9);
            let inductive = -1.0 / most.max(1e-9);
            b.num(&id, "StaticVarCompensator.capacitiveRating", capacitive);
            b.num(&id, "StaticVarCompensator.inductiveRating", inductive);
            b.num(&id, "StaticVarCompensator.slope", 0.0);
            b.num(&id, "StaticVarCompensator.q", q);
            if holds {
                self.regulate(&id, row, bus, row.or("set_vm_pu", 1.0), on);
            } else {
                self.b.flag(&id, "RegulatingCondEq.controlEnabled", false);
            }
            self.keep(
                row,
                &DESIGN,
                "static var compensator(s) with a coil, a capacitor and firing angles, of which \
                 the model has only the range they give",
            );
            self.flow(t, bus, on, (0.0, q));
        }

        for row in self.net.table("ssc").rows() {
            let Some((bus, on)) = self.at_bus(row, "static synchronous compensator(s)") else {
                continue;
            };
            let class = "PowerElectronicsConnection";
            if row.flag("controllable") == Some(false) {
                // It holds the voltage behind its impedance.
                let id = self.source_behind(row, bus, on, row.or("vm_internal_pu", 1.0), class);
                let of = ("ssc".to_string(), row.index().to_string());
                self.ids.insert(of, id);
                self.keep(
                    row,
                    &["set_vm_pu"],
                    "static synchronous compensator(s) that do not hold the voltage they are set \
                     to",
                );
                continue;
            }
            let (id, t) = self.at_node(row, class, bus, on);
            self.regulate(&id, row, bus, row.or("set_vm_pu", 1.0), on);
            let q = self.results(row).map_or(0.0, |r| r.or("q_mvar", 0.0));
            self.electronic_values(&id, self.kv(bus), q);
            self.keep(
                row,
                &["r_ohm", "x_ohm", "vm_internal_pu", "va_internal_degree"],
                "static synchronous compensator(s) whose impedance and inner voltage are left out: \
                 what they hold is the voltage of their bus",
            );
            self.flow(t, bus, on, (0.0, q));
        }
    }

    /// The values of a `PowerElectronicsConnection` that only takes `q`.
    pub(super) fn electronic_values(&mut self, id: &str, kv: f64, q: f64) {
        for (attr, v) in [
            ("ratedS", q.abs().max(1.0)),
            ("ratedU", kv),
            ("minQ", -UNLIMITED),
            ("maxQ", UNLIMITED),
            ("p", 0.0),
            ("q", q),
        ] {
            self.b
                .num(id, &format!("PowerElectronicsConnection.{attr}"), v);
        }
    }

    pub(super) fn series_capacitors(&mut self) {
        for row in self.net.table("tcsc").rows() {
            let columns = ["from_bus", "to_bus"];
            let what = "series capacitor(s)";
            let Some(ends) = self.ends(row, columns, "tcsc", what) else {
                continue;
            };
            let y = parts(row).map(|(coil, c)| susceptance(coil, c, self.angle(row)));
            let Some(y) = y.filter(|y| *y != 0.0) else {
                self.lose(row, "series capacitor(s) without a reactance left out");
                continue;
            };
            let on = row.flag("in_service") != Some(false);
            let place = self.place(ends[0]).clone();
            let id = self.equipment(row, "SeriesCompensator", &place.vl, on);
            self.series_values(&id, &place.bv, (0.0, 1.0 / y));
            self.unsaid += 1;
            let key = format!("tcsc:{}", row.index());
            for (k, point) in ends.into_iter().enumerate() {
                let connected = self.bus_on(point);
                self.connect(&id, &key, k + 1, point, connected);
            }
            if on && ends.iter().all(|&p| self.bus_on(p)) {
                self.joins(ends[0], ends[1], 0);
            }
            let mut all = DESIGN.to_vec();
            if row.flag("controllable") != Some(false) {
                all.push("set_p_to_mw");
            }
            self.keep(
                row,
                &all,
                "series capacitor(s) with thyristors, written with the reactance they have now: \
                 the model does not have the power they are set to hold",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thyristor_adds_the_coil_as_far_as_it_conducts() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-12, "{a} {b}");
        near(susceptance(1.0, -10.0, 90.0), 1.0 - 0.1);
        near(susceptance(1.0, -10.0, 180.0), -0.1);
    }
}
