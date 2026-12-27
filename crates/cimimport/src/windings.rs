//! What the nameplate of a transformer says, as impedances, and its tap changers
//! step by step: for the formats that give a transformer by its short-circuit
//! voltages and losses.
//!
//! **Where a tap changer is** decides what its steps do to the impedance. It is
//! at the winding's terminals, or, of three windings and by choice, at the star
//! point, and the leakage impedance keeps its ohms on the other side of it.
//! CGMES states an end's ohms as seen from its terminal, so they move with the
//! square of the ratio where a tap at the terminals is on the end that has them.
//! The end then has the ohms of the neutral step, which are the nameplate's and
//! what a short-circuit calculation starts from, and a table has how far each
//! step's are from there. While such a tap changer is at its neutral step it
//! gets none, as it would say nothing about the present state and is as large as
//! all the rest of the transformer.

use crate::build::Builder;
use crate::grid::{Point, Steps, SvState, percent, phase_table, ratio_changer, tap_table};

/// Resistance and reactance, or their like: per unit of 1 MVA and the rated
/// voltage.
pub type Z = [f64; 2];

/// The impedance per unit of 1 MVA of `uk` percent and `loss` kW, both at `mva`.
pub fn leakage(uk: f64, loss: f64, mva: f64) -> Z {
    let z = uk / 100.0;
    let r = loss / 1e3 / mva;
    [r / mva, (z * z - r * r).max(0.0).sqrt().copysign(z) / mva]
}

/// The admittance per unit of 1 MVA of a no-load current of `percent` and `loss`
/// kW, both at `mva`.
pub fn magnetising(percent: f64, loss: f64, mva: f64) -> Z {
    let y = percent / 100.0;
    let g = loss / 1e3 / mva;
    [g * mva, -(y * y - g * g).max(0.0).sqrt() * mva]
}

/// Three pairs' impedances, high to medium, medium to low and low to high, as a
/// star's.
pub fn star([hm, ml, lh]: [Z; 3]) -> Vec<Z> {
    let arm = |a: Z, b: Z, c: Z| [0, 1].map(|i| (a[i] + b[i] - c[i]) / 2.0);
    vec![arm(hm, lh, ml), arm(hm, ml, lh), arm(ml, lh, hm)]
}

/// A tap changer, and where it stands.
#[derive(Clone, Debug)]
pub struct Tap {
    pub steps: Steps,
    /// The voltage of each step against the rated one, and its angle, degrees.
    pub points: Vec<(f64, f64)>,
    /// Percent a step, where all are alike and shift no phase.
    pub percent: Option<f64>,
    /// Whether it is at the winding's terminals and not at the star point.
    pub at_terminal: bool,
}

impl Tap {
    /// Steps that are all alike: each adds the part `du` of the rated voltage at
    /// an angle of `phi` degrees, or, without one, turns by `phi`. None where they
    /// do nothing.
    pub fn even(steps: Steps, du: f64, phi: f64, at_terminal: bool) -> Option<Self> {
        if du == 0.0 && phi == 0.0 {
            return None;
        }
        let (sin, cos) = phi.to_radians().sin_cos();
        let along = sin.abs() < 1e-9;
        let points = (steps.low..=steps.high)
            .map(|step| {
                let n = (step - steps.neutral) as f64;
                if du == 0.0 {
                    (1.0, n * phi)
                } else if along {
                    (1.0 + n * du * cos, 0.0)
                } else {
                    let (re, im) = (1.0 + n * du * cos, n * du * sin);
                    (re.hypot(im), im.atan2(re).to_degrees())
                }
            })
            .collect();
        Some(Self {
            steps,
            points,
            percent: (du != 0.0 && along).then_some(100.0 * du * cos),
            at_terminal,
        })
    }

    pub fn at(&self, step: i64) -> (f64, f64) {
        self.points[(step - self.steps.low) as usize]
    }

    pub fn shifts(&self) -> bool {
        self.points.iter().any(|(_, angle)| *angle != 0.0)
    }

    /// The points of the table it needs, on an end of impedance `z`, which has
    /// that of each step in `own` where they differ. `magnetised` where the end has
    /// the magnetising admittance, `through` where its ohms are seen through the
    /// tap. None where the steps' percent says all.
    pub fn table(
        &self,
        z: Z,
        own: Option<&[Z]>,
        magnetised: bool,
        through: bool,
    ) -> Option<Vec<Point>> {
        let points: Vec<Point> = (self.points.iter().enumerate())
            .map(|(row, &(ratio, angle))| {
                let seen = if through { ratio * ratio } else { 1.0 };
                let of = |c: usize| match z[c] {
                    0.0 => 0.0,
                    base => percent(own.map_or(base, |own| own[row][c]) / base * seen),
                };
                let y = if magnetised { percent(1.0 / seen) } else { 0.0 };
                Point {
                    ratio,
                    angle,
                    change: [of(0), of(1), y, y],
                }
            })
            .collect();
        let moves = |p: &Point| p.change.iter().any(|v| *v != 0.0);
        let needed = own.is_some()
            || self.percent.is_none()
            || (self.at(self.steps.at) != (1.0, 0.0) && points.iter().any(moves));
        needed.then_some(points)
    }

    /// The tap changer itself, on `end` rated `kv`, with the table of `points` if
    /// it has any. `controlled` where a control moves it.
    #[allow(clippy::too_many_arguments)]
    pub fn write(
        &self,
        b: &mut Builder,
        (key, name): (&str, &str),
        end: &str,
        kv: f64,
        points: Option<Vec<Point>>,
        controlled: bool,
        sv: &mut SvState,
    ) -> String {
        let (of, steps) = ((key, name), self.steps);
        let table = points.map(|points| {
            let key = format!("{key}:tap table");
            tap_table(b, (&key, name), self.shifts(), steps.low, points)
        });
        if self.shifts() {
            let table = table.expect("a phase shifter has a table");
            return phase_table(b, of, end, kv, steps, &table, controlled, controlled, sv);
        }
        // Where steps differ, their mean.
        let even = self.percent.unwrap_or_else(|| {
            let [first, last] = [self.points[0], self.points[self.points.len() - 1]];
            100.0 * (last.0 - first.0) / (self.points.len() - 1) as f64
        });
        let id = ratio_changer(b, of, end, kv, steps, even, controlled, controlled, sv);
        if let Some(table) = table {
            b.link(&id, "RatioTapChanger.RatioTapChangerTable", &table);
        }
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_gives_its_pairs_back() {
        let pairs = [[0.1, 1.0], [0.2, 3.0], [0.3, 2.0]];
        let s = star(pairs);
        for (pair, (a, b)) in pairs.iter().zip([(0, 1), (1, 2), (2, 0)]) {
            for k in 0..2 {
                assert!((s[a][k] + s[b][k] - pair[k]).abs() < 1e-12);
            }
        }
    }
}
