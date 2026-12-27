//! What an induction machine draws. The file has the active power it is set to
//! and its equivalent circuit, but not its reactive power, which follows from
//! the two and the voltage at its bus.
//!
//! The circuit is the usual one: the stator's resistance and leakage reactance
//! in series with the magnetising reactance, which is in parallel to the
//! rotor. A rotor has one or two cages in parallel, each with its resistance
//! over the slip, behind a reactance the two share. Saturation is left out, and
//! the set power is taken as the same at any voltage and speed.

use super::parse::InductionMachine;

/// A complex number.
type Z = (f64, f64);

fn add(a: Z, b: Z) -> Z {
    (a.0 + b.0, a.1 + b.1)
}

fn inverse(a: Z) -> Z {
    let d = a.0 * a.0 + a.1 * a.1;
    (a.0 / d, -a.1 / d)
}

fn parallel(a: Z, b: Z) -> Z {
    inverse(add(inverse(a), inverse(b)))
}

/// PSS/E writes 999 for an impedance that is not given.
fn given(v: f64) -> bool {
    v != 0.0 && v < 999.0
}

/// The power it draws at the slip `s` and `v` per unit of its rated voltage,
/// and its mechanical power, all per unit of its base.
fn at_slip(m: &InductionMachine, cages: &[Z], v: f64, s: f64) -> (Z, f64) {
    let cage = |&(r, x): &Z| (r / s, x);
    let rotor = cages
        .iter()
        .map(cage)
        .reduce(parallel)
        .unwrap_or((0.0, 0.0));
    let inner = parallel((0.0, m.xm), add(rotor, (0.0, m.x3)));
    let z = add((m.ra, m.xa), inner);
    let i2 = v * v / (z.0 * z.0 + z.1 * z.1);
    ((i2 * z.0, i2 * z.1), (1.0 - s) * i2 * inner.0)
}

/// The MW and Mvar it draws at `v` per unit of its rated voltage. `None` if the
/// file has no circuit, but only a design class, or if the machine cannot give
/// its set power at this voltage.
pub fn power(m: &InductionMachine, v: f64) -> Option<[f64; 2]> {
    let cages: Vec<Z> = [(m.r1, m.x1), (m.r2, m.x2)]
        .into_iter()
        .filter(|&(r, x)| given(r) && x < 999.0)
        .collect();
    let sound = [m.mbase, m.xm, v].iter().all(|v| *v > 0.0);
    if cages.is_empty() || !sound {
        return None;
    }
    let set = m.set / m.mbase;
    // A generator runs faster than its field: at a negative slip.
    let sign = if set < 0.0 { -1.0 } else { 1.0 };
    // What the set power is of, counted in its direction.
    let of = |s: f64| {
        let (drawn, mechanical) = at_slip(m, &cages, v, sign * s);
        sign * if m.electrical { drawn.0 } else { mechanical }
    };
    let wanted = set.abs();
    // From no load the power rises with the slip, up to the pull-out.
    let (mut low, mut high) = (1e-9, 1e-9);
    while of(high) < wanted {
        let next = high * 1.05;
        if next >= 1.0 || of(next) <= of(high) {
            return None;
        }
        (low, high) = (high, next);
    }
    for _ in 0..60 {
        let middle = 0.5 * (low + high);
        if of(middle) < wanted {
            low = middle;
        } else {
            high = middle;
        }
    }
    let ((p, q), _) = at_slip(m, &cages, v, sign * high);
    Some([p * m.mbase, q * m.mbase])
}
