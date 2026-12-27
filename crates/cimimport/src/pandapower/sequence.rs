//! What short-circuit calculations need besides: the zero sequence of branches
//! and what a source gives into a fault, for the SC.
//!
//! **A transformer** of two windings is a T in the zero sequence too:
//! `si0_hv_partial` of its leakage at the higher voltage and the rest at the lower,
//! with the magnetising impedance between them, `mag0_percent` of the leakage. CGMES
//! has all of it at end 1, as it has the positive sequence, so the split goes to
//! the source data. What the windings let through follows from the vector group.
//!
//! **What the file does not have** stays missing: a value of zero would be one.

use super::map::Map;
use super::parse::Row;
use crate::grid::zero_sequence;
use crate::windings::{Z, leakage, star};

/// The zero sequence of a transformer.
pub(super) struct Zero {
    /// Per unit of 1 MVA. Of two windings, the one that becomes end 1 has all of it.
    pub z: Vec<Z>,
    /// The magnetising admittance, at end 1.
    pub y: Z,
}

impl Zero {
    pub fn of_two(row: Row, mva: f64) -> Option<Self> {
        let vk = row.num("vk0_percent")?;
        // pandapower takes the positive sequence's where it is none.
        let or = |v: f64, column: &str| match v.abs() > 1e-8 {
            true => v,
            false => row.or(column, 0.0),
        };
        let vk = or(vk, "vk_percent");
        let loss = or(row.or("vkr0_percent", 0.0), "vkr_percent") * 10.0 * mva;
        let z = leakage(vk, loss, mva);
        let magnetising = z[0].hypot(z[1]) * row.or("mag0_percent", 0.0) / 100.0;
        let y = match magnetising > 0.0 {
            true => {
                let ratio = row.or("mag0_rx", 0.0);
                let x = magnetising / ratio.hypot(1.0);
                let square = magnetising * magnetising;
                [ratio * x / square, -x / square]
            }
            false => [0.0; 2],
        };
        Some(Self {
            z: vec![z, [0.0; 2]],
            y,
        })
    }

    /// Of three windings; `pairs` has the ratings of `hv` and `mv`, `mv` and `lv`,
    /// `lv` and `hv`.
    pub fn of_three(row: Row, pairs: [f64; 3]) -> Option<Self> {
        let sides = ["hv", "mv", "lv"];
        let vk = sides.map(|s| row.num(&format!("vk0_{s}_percent")));
        let [Some(a), Some(b), Some(c)] = vk else {
            return None;
        };
        let vk = [a, b, c];
        let of = [0, 1, 2].map(|k| {
            let loss = row.or(&format!("vkr0_{}_percent", sides[k]), 0.0);
            leakage(vk[k], loss * 10.0 * pairs[k], pairs[k])
        });
        Some(Self {
            z: star(of),
            y: [0.0; 2],
        })
    }
}

impl Map<'_> {
    /// The zero sequence of the line `id`, of `km` and `n` circuits.
    pub(super) fn line_sequence(&mut self, row: Row, id: &str, km: f64, n: f64) {
        let temperature = row.num("endtemp_degree");
        let is_line = self.b.class_of(id) == "ACLineSegment";
        if let Some(t) = temperature.filter(|_| is_line) {
            self.short_circuit = true;
            self.b
                .num(id, "ACLineSegment.shortCircuitEndTemperature", t);
        }
        let of = |column: &str| row.num(column).map(|v| v * km);
        let (Some(r), Some(x)) = (of("r0_ohm_per_km"), of("x0_ohm_per_km")) else {
            self.unsaid += 1;
            return;
        };
        let omega = std::f64::consts::TAU * self.net.frequency;
        let y = of("c0_nf_per_km").map(|c| {
            let g = of("g0_us_per_km").unwrap_or(0.0) * 1e-6;
            [g * n, omega * c * 1e-9 * n]
        });
        if y.is_none() {
            self.unsaid += 1;
        }
        zero_sequence(&mut self.b, id, [r / n, x / n], y);
        self.short_circuit = true;
        if !is_line {
            self.keep(
                row,
                &["c0_nf_per_km", "g0_us_per_km", "endtemp_degree"],
                "line(s) without a positive sequence admittance, whose zero sequence one is left \
                 out",
            );
        }
    }

    /// That of the impedance `id`, whose per unit are of `ohm`.
    pub(super) fn impedance_sequence(&mut self, row: Row, id: &str, ohm: f64) {
        const ALL: [&str; 8] = [
            "rft0_pu", "xft0_pu", "rtf0_pu", "xtf0_pu", "gf0_pu", "bf0_pu", "gt0_pu", "bt0_pu",
        ];
        let of = |column: &str| row.num(column).map(|v| v * ohm);
        let (Some(r), Some(x)) = (of("rft0_pu"), of("xft0_pu")) else {
            self.unsaid += 1;
            return;
        };
        let back = [of("rtf0_pu").unwrap_or(r), of("xtf0_pu").unwrap_or(x)];
        let class = self.b.class_of(id).to_string();
        if class == "EquivalentBranch" {
            for (attr, v) in [
                ("zeroR12", r),
                ("zeroX12", x),
                ("zeroR21", back[0]),
                ("zeroX21", back[1]),
            ] {
                self.b.set_num(id, &format!("EquivalentBranch.{attr}"), v);
            }
        } else {
            let y = |g: &str, b: &str| [row.or(g, 0.0) / ohm, row.or(b, 0.0) / ohm];
            let [from, to] = [y("gf0_pu", "bf0_pu"), y("gt0_pu", "bt0_pu")];
            let whole = [from[0] + to[0], from[1] + to[1]];
            zero_sequence(&mut self.b, id, [r, x], Some(whole));
            if back != [r, x] || from != to {
                self.keep(
                    row,
                    &ALL,
                    "impedance(s) whose zero sequence differs by the direction, and has that of \
                     the first one",
                );
            }
        }
        self.short_circuit = true;
        if class != "ACLineSegment" && ALL[4..].iter().any(|c| row.or(c, 0.0) != 0.0) {
            self.keep(
                row,
                &ALL[4..],
                "zero sequence admittance(s) of an impedance left out",
            );
        }
    }

    /// What an external grid gives into a fault.
    pub(super) fn grid_fault(&mut self, row: Row, id: &str, kv: f64) {
        for side in ["max", "min"] {
            let of = |what: &str| row.num(&format!("{what}_{side}"));
            let Some(mva) = row.positive(&format!("s_sc_{side}_mva")) else {
                continue;
            };
            self.short_circuit = true;
            let mut set = |attr: &str, v: f64| {
                let attr = format!("ExternalNetworkInjection.{side}{attr}");
                self.b.num(id, &attr, v);
            };
            set("InitialSymShCCurrent", mva * 1e3 / (3f64.sqrt() * kv));
            let rx = of("rx");
            if let Some(rx) = rx {
                set("R1ToX1Ratio", rx);
            }
            let (x0x, r0x0) = (of("x0x"), of("r0x0"));
            if let Some(ratio) = r0x0 {
                set("R0ToX0Ratio", ratio);
            }
            // The file has the ratio of the reactances, CGMES that of the impedances.
            if let (Some(x0x), Some(r0x0), Some(rx)) = (x0x, r0x0, rx) {
                set("Z0ToZ1Ratio", x0x * r0x0.hypot(1.0) / rx.hypot(1.0));
            }
        }
    }

    /// The subtransient impedance of the machine `id`.
    pub(super) fn machine_fault(&mut self, row: Row, id: &str) {
        if let Some(kv) = row.positive("vn_kv") {
            self.b.set_num(id, "RotatingMachine.ratedU", kv);
        }
        if let Some(cos) = row.positive("cos_phi").filter(|c| *c <= 1.0) {
            self.b.num(id, "RotatingMachine.ratedPowerFactor", cos);
        }
        let Some(x) = row
            .positive("xdss_pu")
            .filter(|_| row.positive("sn_mva").is_some())
        else {
            self.keep(
                row,
                &["xdss_pu", "rdss_ohm", "pg_percent"],
                "generator(s) with a part of their short-circuit data, which is left out",
            );
            return;
        };
        self.short_circuit = true;
        self.note(
            "machine(s) with short-circuit data, which do not say how the star point is earthed: a \
             validation misses it",
        );
        let b = &mut self.b;
        b.num(id, "SynchronousMachine.satDirectSubtransX", x);
        b.num(id, "SynchronousMachine.r", row.or("rdss_ohm", 0.0));
        if let Some(range) = row.num("pg_percent") {
            b.num(id, "SynchronousMachine.voltageRegulationRange", range);
        }
    }

    /// The starting current of the asynchronous machine `id`, in rated ones, and
    /// what it takes at its rating.
    pub(super) fn starting(&mut self, row: Row, id: &str, rated: Option<(f64, f64)>) {
        let Some(ratio) = row.positive("lrc_pu") else {
            return;
        };
        self.short_circuit = true;
        self.note(
            "asynchronous machine(s) with a starting current, which do not say how many poles they \
             have or whether they are reversible: a validation misses it",
        );
        let b = &mut self.b;
        b.num(id, "AsynchronousMachine.iaIrRatio", ratio);
        if let Some(rx) = row.num("rx") {
            b.num(id, "AsynchronousMachine.rxLockedRotorRatio", rx);
        }
        if let Some((mw, efficiency)) = rated {
            b.num(id, "AsynchronousMachine.ratedMechanicalPower", mw);
            b.num(id, "AsynchronousMachine.efficiency", efficiency * 100.0);
        }
        b.flag(id, "AsynchronousMachine.converterFedDrive", false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use super::super::parse::parse;

    #[test]
    fn a_zero_sequence_t() {
        let frame = json!({
            "columns": ["vk_percent", "vkr_percent", "vk0_percent", "vkr0_percent",
                "mag0_percent", "mag0_rx", "si0_hv_partial"],
            "index": [0],
            "data": [[10.0, 0.0, 5.0, 3.0, 1000.0, 0.75, 0.9]],
        });
        let net = json!({"_class": "pandapowerNet", "_object": {
            "format_version": "3.3.0",
            "trafo": {"_class": "DataFrame", "orient": "split", "_object": frame.to_string()},
        }});
        let net = parse(net.to_string().as_bytes()).unwrap();
        let zero = Zero::of_two(net.table("trafo").rows().next().unwrap(), 100.0).unwrap();
        // 5 % of 100 MVA are 0.0005 per unit of 1 MVA: 3 and 4 of it.
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-12 * b.abs().max(1.0), "{a} {b}");
        near(zero.z[0][0], 0.0003);
        near(zero.z[0][1], 0.0004);
        // Ten times that, at a ratio of 3 to 4.
        near(zero.y[0], 0.6 / 0.005);
        near(zero.y[1], -0.8 / 0.005);
    }
}
