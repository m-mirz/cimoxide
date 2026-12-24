//! Transformers with two and three windings, and their tap changers.
//!
//! A type gives short-circuit voltages and losses. Of two windings the leakage
//! impedance is all at the one rated highest, which is end 1; of three, the
//! impedances between the pairs become a star.
//!
//! The magnetising admittance is at end 1, where CGMES wants all of a
//! two-winding transformer; PowerFactory has it halfway through the leakage
//! impedance.
//!
//! **Where a tap changer is** decides what its steps do to the impedance. A
//! PowerFactory tap is at the winding's terminals, or, of three windings and by
//! choice, at the star point, and the leakage impedance keeps its ohms on the
//! other side of it. CGMES states an end's ohms as seen from its terminal, so
//! they move with the square of the ratio where a tap at the terminals is on
//! the end that has them. The end then has the ohms of the neutral step, which
//! are the nameplate's and what a short-circuit calculation starts from, and a
//! table has how far each step's are from there. While such a tap changer is
//! at its neutral step it gets none, as it would say nothing about the present
//! state and is as large as all the rest of the transformer.
//!
//! **What a step does** is an added voltage of `dutap` percent at an angle of
//! `phitr` degrees: along the winding's own, against it (180), or across, which
//! shifts the phase. A step without added voltage turns by `phitr` alone. A
//! table of the transformer's own (`mTaps`) has the voltage and the angle of
//! each step, and may have its impedance.

use super::map::{End, Map};
use super::parse::Object;
use crate::grid::{
    Impedance, Steps, SvState, band, end_values, phase_table, ratio_changer, transformer_end,
};

/// Resistance and reactance, or their like: per unit of 1 MVA and the rated
/// voltage.
type Z = [f64; 2];

/// A tap changer, and where it stands.
struct Tap {
    steps: Steps,
    /// The voltage of each step against the rated one, and its angle, degrees.
    points: Vec<(f64, f64)>,
    /// Percent a step, where all are alike and shift no phase.
    percent: Option<f64>,
    /// Whether it is at the winding's terminals and not at the star point.
    at_terminal: bool,
}

impl Tap {
    fn at(&self, step: i64) -> (f64, f64) {
        self.points[(step - self.steps.low) as usize]
    }

    fn shifts(&self) -> bool {
        self.points.iter().any(|(_, angle)| *angle != 0.0)
    }
}

/// A winding.
struct Winding {
    side: usize,
    kv: f64,
    mva: f64,
    connection: (&'static str, i64),
    earthed: bool,
    tap: Option<Tap>,
}

/// The impedances of the windings at each step of one's tap changer.
struct Varying {
    winding: usize,
    z: Vec<Vec<Z>>,
}

/// A transformer, whatever its type.
struct Unit {
    windings: Vec<Winding>,
    /// Of two windings, the first has all of it.
    z: Vec<Z>,
    varying: Option<Varying>,
    /// The magnetising admittance, and the winding it is at.
    y: (usize, Z),
    zero: Option<Vec<Z>>,
    parallel: f64,
}

/// A tap changer to be controlled, once every node has a terminal.
pub(super) struct TapControl {
    changer: String,
    key: String,
    name: String,
    /// `voltage`, `reactivePower` or `activePower`.
    mode: &'static str,
    /// The node whose voltage it is of, or the terminal whose power.
    at: Result<usize, String>,
    /// Highest and lowest, in kV or MW.
    band: [f64; 2],
}

/// `Yn` for `YN`.
fn connection(text: Option<&str>) -> (&'static str, bool) {
    match text.map(str::to_ascii_uppercase).as_deref() {
        Some("D") => ("D", false),
        Some("YN") => ("Yn", true),
        Some("Z") => ("Z", false),
        Some("ZN") => ("Zn", true),
        _ => ("Y", false),
    }
}

/// The impedance per unit of 1 MVA of `uk` percent and `loss` kW, both at `mva`.
fn leakage(uk: f64, loss: f64, mva: f64) -> Z {
    let z = uk / 100.0;
    let r = loss / 1e3 / mva;
    [r / mva, (z * z - r * r).max(0.0).sqrt().copysign(z) / mva]
}

/// The admittance per unit of 1 MVA of a no-load current of `percent` and `loss`
/// kW, both at `mva`.
fn magnetising(percent: f64, loss: f64, mva: f64) -> Z {
    let y = percent / 100.0;
    let g = loss / 1e3 / mva;
    [g * mva, -(y * y - g * g).max(0.0).sqrt() * mva]
}

/// Three pairs' impedances, high to medium, medium to low and low to high, as a
/// star's.
fn star([hm, ml, lh]: [Z; 3]) -> Vec<Z> {
    let arm = |a: Z, b: Z, c: Z| [0, 1].map(|i| (a[i] + b[i] - c[i]) / 2.0);
    vec![arm(hm, lh, ml), arm(hm, ml, lh), arm(ml, lh, hm)]
}

/// The order of the windings that fits the voltages `kv` at sides 0, 1 and 2
/// best: a file may connect them in another than high, medium, low.
fn fit<const N: usize>(kv: [f64; N], rated: [f64; N], orders: &[[usize; N]]) -> [usize; N] {
    let misfit = |order: &[usize; N]| -> f64 {
        let apart = |k: usize| (kv[k] / rated[order[k]]).ln().abs();
        (0..N).map(apart).sum()
    };
    let mut best = orders[0];
    for order in orders {
        if misfit(order) < misfit(&best) - 1e-6 {
            best = *order;
        }
    }
    best
}

/// The names of a tap changer's columns in an element and its type.
struct Columns<'a> {
    at: &'a str,
    neutral: &'a str,
    lowest: &'a str,
    highest: &'a str,
    voltage: &'a str,
    angle: &'a str,
}

impl Map<'_> {
    /// The tap changer of a winding rated `kv`. `own` is the element's table of
    /// steps, if it is of this winding.
    fn tap(
        &mut self,
        (o, t): (&Object, &Object),
        c: &Columns,
        kv: f64,
        own: Option<&[Vec<f64>]>,
        at_terminal: bool,
    ) -> Option<Tap> {
        let (low, high) = (t.int(c.lowest)?, t.int(c.highest)?);
        if high <= low || high - low > 1000 {
            return None;
        }
        let neutral = t.int(c.neutral).unwrap_or(0).clamp(low, high);
        let given = o.int(c.at).unwrap_or(neutral);
        let at = given.clamp(low, high);
        if at != given {
            self.note("tap(s) beyond the type's range moved to its end");
        }
        let steps = Steps {
            low,
            high,
            neutral,
            at,
        };
        let count = (high - low + 1) as usize;
        if let Some(rows) = own.filter(|rows| rows.len() == count) {
            // Voltages that cannot be the winding's are a table never filled in.
            let sound = rows.iter().all(|r| {
                let ratio = r.first().map_or(0.0, |u| u / kv);
                (0.5..2.0).contains(&ratio)
            });
            if !sound {
                self.note(
                    "tap changer table(s) whose voltages are not the winding's: only their angles \
                     are used",
                );
            }
            let points: Vec<(f64, f64)> = rows
                .iter()
                .map(|r| {
                    let angle = r.get(1).copied().unwrap_or(0.0);
                    (if sound { r[0] / kv } else { 1.0 }, angle)
                })
                .collect();
            return points.iter().any(|p| *p != (1.0, 0.0)).then_some(Tap {
                steps,
                points,
                percent: None,
                at_terminal,
            });
        }
        let (du, phi) = (t.or(c.voltage, 0.0) / 100.0, t.or(c.angle, 0.0));
        if du == 0.0 && phi == 0.0 {
            return None;
        }
        let (sin, cos) = phi.to_radians().sin_cos();
        let along = sin.abs() < 1e-9;
        let points = (low..=high)
            .map(|step| {
                let n = (step - neutral) as f64;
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
        Some(Tap {
            steps,
            points,
            percent: (du != 0.0 && along).then_some(100.0 * du * cos),
            at_terminal,
        })
    }

    pub(super) fn transformers(&mut self) {
        for i in self.of("ElmTr2") {
            self.two_windings(i);
        }
        for i in self.of("ElmTr3") {
            self.three_windings(i);
        }
    }

    fn two_windings(&mut self, i: usize) {
        let Some(ends) = self.sides::<2>(i, "two-winding transformer(s)") else {
            return;
        };
        let o = self.object(i);
        let typed = self.refer(i, "typ_id", "TypTr2").map(|t| self.object(t));
        let Some((t, mva)) = typed.and_then(|t| Some((t, t.positive("strn")?))) else {
            self.note("two-winding transformer(s) without a type or its rating left out");
            return;
        };
        let kv = ends.map(|end| self.place(end.point).kv);
        let rated = [("utrn_h", kv[0]), ("utrn_l", kv[1])]
            .map(|(column, or)| t.positive(column).unwrap_or(or));
        let order = fit(kv, rated, &[[0, 1], [1, 0]]);
        let side = |k: usize| order.iter().position(|&w| w == k).expect("a winding");

        let tapped = usize::from(t.is("tap_side"));
        let rows = self.file.matrix(o, "mTaps");
        let columns = Columns {
            at: "nntap",
            neutral: "nntap0",
            lowest: "ntpmn",
            highest: "ntpmx",
            voltage: "dutap",
            angle: "phitr",
        };
        let tap = self.tap((o, t), &columns, rated[tapped], Some(&rows), true);
        if t.is("itapch2") {
            self.note("second tap changer(s) of a winding left out");
        }
        let (uk, loss) = (t.or("uktr", 0.0), t.or("pcutr", 0.0));
        let z = leakage(uk, loss, mva);
        let varying = tap.as_ref().and_then(|tap| {
            let steps = tap.steps;
            let z: Vec<Z> = if rows.len() == tap.points.len() {
                let of = |r: &Vec<f64>| Some(leakage(*r.get(2)?, *r.get(3)?, mva));
                rows.iter().map(of).collect::<Option<_>>()?
            } else if t.is("itapzdep") && t.positive("uktmn").or(t.positive("uktmx")).is_some() {
                // The type has the impedance at both ends of the range; between
                // them and the neutral step it is taken to change evenly.
                let between = |mid: f64, ends: [&str; 2], step: i64| {
                    let (column, whole) = if step < steps.neutral {
                        (ends[0], steps.neutral - steps.low)
                    } else {
                        (ends[1], steps.high - steps.neutral)
                    };
                    let far = t.positive(column).unwrap_or(mid);
                    let part = (step - steps.neutral).abs() as f64 / whole.max(1) as f64;
                    mid + (far - mid) * part
                };
                (steps.low..=steps.high)
                    .map(|step| {
                        let uk = between(uk, ["uktmn", "uktmx"], step);
                        leakage(uk, between(loss, ["pcutmn", "pcutmx"], step), mva)
                    })
                    .collect()
            } else {
                return None;
            };
            let same = |a: &Z| (0..2).all(|k| (a[k] - z[0][k]).abs() <= 1e-9 * z[0][k].abs());
            // Alike at every step, but maybe not the type's.
            let z: Vec<Vec<Z>> = z.iter().map(|z| vec![*z, [0.0; 2]]).collect();
            let all = z.iter().all(|z| same(&z[0]));
            (!all || !same(&leakage(uk, loss, mva))).then_some(Varying { winding: tapped, z })
        });
        let clock = t.int("nt2ag").unwrap_or(0).rem_euclid(12);
        let mut tap = tap;
        let windings = [("tr2cn_h", "cgnd_h"), ("tr2cn_l", "cgnd_l")];
        let windings = windings.into_iter().enumerate().map(|(k, (cn, ground))| {
            let (kind, neutral) = connection(t.text(cn));
            Winding {
                side: side(k),
                kv: rated[k],
                mva,
                connection: (kind, if k == 0 { 0 } else { clock }),
                earthed: neutral && !o.is(ground),
                tap: if k == tapped { tap.take() } else { None },
            }
        });
        let windings = windings.collect();
        let zero = t.positive("uk0tr").map(|uk| {
            let r = t.or("ur0tr", 0.0) / 100.0;
            let z = uk / 100.0;
            vec![[r / mva, (z * z - r * r).max(0.0).sqrt() / mva], [0.0; 2]]
        });
        let unit = Unit {
            windings,
            z: vec![z, [0.0; 2]],
            varying,
            y: (0, magnetising(t.or("curmg", 0.0), t.or("pfe", 0.0), mva)),
            zero,
            parallel: o.int("ntnum").unwrap_or(1).max(1) as f64,
        };
        let controlled = (0, &[0, 1][..], "t2ldc");
        self.write(i, &ends, unit, (tapped, controlled));
    }

    fn three_windings(&mut self, i: usize) {
        let Some(ends) = self.sides::<3>(i, "three-winding transformer(s)") else {
            return;
        };
        let o = self.object(i);
        let what = "three-winding transformer(s) without a type or its ratings left out";
        let Some(t) = self.refer(i, "typ_id", "TypTr3").map(|t| self.object(t)) else {
            self.note(what);
            return;
        };
        const WINDINGS: [&str; 3] = ["h", "m", "l"];
        let ratings = WINDINGS.map(|w| t.positive(&format!("strn3_{w}")));
        let [Some(sh), Some(sm), Some(sl)] = ratings else {
            self.note(what);
            return;
        };
        let mva = [sh, sm, sl];
        let kv = ends.map(|end| self.place(end.point).kv);
        let rated = [0, 1, 2].map(|k| {
            let u = t.positive(&format!("utrn3_{}", WINDINGS[k]));
            u.unwrap_or(kv[k])
        });
        let order = fit(
            kv,
            rated,
            &[
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ],
        );

        // Each pair is at the smaller rating of its two.
        let pairs = [sh.min(sm), sm.min(sl), sl.min(sh)];
        let given = |k: usize| {
            let w = WINDINGS[k];
            [
                t.or(&format!("uktr3_{w}"), 0.0),
                t.or(&format!("pcut3_{w}"), 0.0),
            ]
        };
        let plain: [Z; 3] = [0, 1, 2].map(|k| {
            let [uk, loss] = given(k);
            leakage(uk, loss, pairs[k])
        });
        let rows = self.file.matrix(o, "mTaps");
        let measured = o.int("iMeasTap").unwrap_or(0).clamp(0, 2) as usize;
        let at_terminal = t.is("itapos");
        let mut taps: Vec<Option<Tap>> = Vec::new();
        for (k, w) in WINDINGS.into_iter().enumerate() {
            let [at, neutral, lowest, highest, voltage, angle] =
                ["n3tap", "n3tp0", "n3tmn", "n3tmx", "du3tp", "ph3tr"].map(|c| format!("{c}_{w}"));
            let columns = Columns {
                at: &at,
                neutral: &neutral,
                lowest: &lowest,
                highest: &highest,
                voltage: &voltage,
                angle: &angle,
            };
            let own = (k == measured).then_some(&rows[..]);
            taps.push(self.tap((o, t), &columns, rated[k], own, at_terminal));
        }
        // The table's columns after the voltage and the angle are the pairs'
        // short-circuit voltages and losses. Exports differ in what rating those
        // are at and in the losses' order, so only a column that changes with the
        // step is used, against its value at the step where it is the type's, or
        // else at the neutral one.
        let varying = taps[measured].as_ref().and_then(|tap| {
            if rows.len() != tap.points.len() || rows.iter().any(|r| r.len() < 8) {
                return None;
            }
            let neutral = (tap.steps.neutral - tap.steps.low) as usize;
            let close = |a: f64, b: f64| (a - b).abs() <= 2e-3 * b.abs();
            let scaled = |column: usize, typed: f64, row: usize| {
                let of = |r: usize| rows[r][column];
                if rows.iter().all(|r| close(r[column], of(0))) {
                    return typed;
                }
                let own = (0..rows.len()).any(|r| close(of(r), typed));
                if own || of(neutral) == 0.0 {
                    of(row)
                } else {
                    typed * of(row) / of(neutral)
                }
            };
            let z: Vec<Vec<Z>> = (0..rows.len())
                .map(|row| {
                    star([0, 1, 2].map(|k| {
                        let [uk, loss] = given(k);
                        let uk = scaled(2 + k, uk, row);
                        leakage(uk, scaled(5 + k, loss, row), pairs[k])
                    }))
                })
                .collect();
            let first = star(plain);
            let same = z.iter().flatten().zip(first.iter().cycle());
            let same = same.into_iter().all(|(a, b)| a == b);
            (!same).then_some(Varying {
                winding: measured,
                z,
            })
        });
        let zero = {
            let pair = |k: usize, w: &str| {
                let uk = t.positive(&format!("uk0{w}"))? / 100.0;
                let r = t.or(&format!("ur0{w}"), 0.0) / 100.0;
                Some([r / pairs[k], (uk * uk - r * r).max(0.0).sqrt() / pairs[k]])
            };
            (pair(0, "hm").zip(pair(1, "ml")).zip(pair(2, "hl")))
                .map(|((hm, ml), lh)| star([hm, ml, lh]))
        };
        let windings = WINDINGS.into_iter().enumerate().map(|(k, w)| {
            let (kind, neutral) = connection(t.text(&format!("tr3cn_{w}")));
            let clock = t.int(&format!("nt3ag_{w}")).unwrap_or(0).rem_euclid(12);
            Winding {
                side: order.iter().position(|&of| of == k).expect("a winding"),
                kv: rated[k],
                mva: mva[k],
                connection: (kind, clock),
                earthed: neutral && !o.is(&format!("cgnd_{w}")),
                tap: taps[k].take(),
            }
        });
        let windings = windings.collect();
        // At a winding, or 3, the star point: the losses are the same there but
        // for the drop up to it.
        let at = t.int("i3loc").filter(|k| (0..3).contains(k)).unwrap_or(0) as usize;
        let unit = Unit {
            windings,
            z: star(plain),
            varying,
            y: (at, magnetising(t.or("curm3", 0.0), t.or("pfe", 0.0), sh)),
            zero,
            parallel: o.int("nt3nm").unwrap_or(1).max(1) as f64,
        };
        let controls = o.int("ictrlside").unwrap_or(0).clamp(0, 2) as usize;
        self.write(i, &ends, unit, (controls, (0, &[0, 1, 2][..], "t3ldc")));
    }

    /// An ideal transformer of the nominal ratio, but for `z` per unit of 1 MVA.
    pub(super) fn ideal(&mut self, i: usize, ends: [End; 2], z: Z) {
        let windings = ends.iter().enumerate().map(|(side, end)| Winding {
            side,
            kv: self.place(end.point).kv,
            mva: self.object(i).positive("Sn").unwrap_or(100.0),
            connection: ("Yn", 0),
            earthed: false,
            tap: None,
        });
        let unit = Unit {
            windings: windings.collect(),
            z: vec![z, [0.0; 2]],
            varying: None,
            y: (0, [0.0; 2]),
            zero: None,
            parallel: 1.0,
        };
        self.write(i, &ends, unit, (0, (0, &[][..], "")));
    }

    /// Writes a transformer. `control` has the winding whose tap changer is
    /// controlled, and which windings the column named last chooses between for
    /// the voltage.
    fn write(
        &mut self,
        i: usize,
        ends: &[End],
        mut unit: Unit,
        (controlled, (_, choice, column)): (usize, (usize, &[usize], &str)),
    ) {
        let on = self.on(i, ends);
        let substation = self.place(ends[0].point).substation.clone();
        let id = self.equipment(i, "PowerTransformer", &substation, on);
        let (key, name) = (self.keys[i].clone(), self.name(i));
        let of = (key.as_str(), name.as_str());
        if unit.parallel > 1.0 {
            let text = format!("{} parallel transformers", unit.parallel);
            self.b.text(&id, "IdentifiedObject.description", &text);
        }
        if unit.z.iter().all(|z| z[1] == 0.0) {
            self.note("transformer(s) without reactance given one of 0.00001 pu");
            unit.z[0][1] = 1e-5 / 100.0;
        }
        // End 1 is the winding rated highest.
        let mut order: Vec<usize> = (0..unit.windings.len()).collect();
        order.sort_by(|&a, &b| unit.windings[b].kv.total_cmp(&unit.windings[a].kv));
        let two = order.len() == 2;
        if two && order[0] != 0 {
            for z in [Some(&mut unit.z), unit.zero.as_mut()]
                .into_iter()
                .flatten()
            {
                z.swap(0, 1);
            }
            for z in unit.varying.iter_mut().flat_map(|v| &mut v.z) {
                z.swap(0, 1);
            }
            unit.y.0 = 1;
        }
        // The present impedances; the winding with a tap changer that changes
        // them has a table, from the neutral step on.
        let mut table_of = None;
        if let Some(varying) = &unit.varying
            && let Some(tap) = &unit.windings[varying.winding].tap
        {
            let row = |step: i64| &varying.z[(step - tap.steps.low) as usize];
            unit.z = row(tap.steps.at).clone();
            if !two || varying.winding == order[0] {
                unit.z[varying.winding] = row(tap.steps.neutral)[varying.winding];
                table_of = Some(varying.winding);
            } else {
                self.note(
                    "tap changer(s) that change the impedance of the other end: it is that of the \
                     present step",
                );
            }
        }
        let mut changers: Vec<Option<(String, bool)>> = Vec::new();
        changers.resize_with(order.len(), || None);
        let mut terminals: Vec<String> = vec![String::new(); order.len()];
        for (n, &k) in order.iter().enumerate() {
            let w = &unit.windings[k];
            let end = ends[w.side];
            let bv = self.place(end.point).bv.clone();
            let t = self.connect((i, &id, &key), (w.side as i64, n + 1), end, on);
            let ohm = w.kv * w.kv / unit.parallel;
            let b = &mut self.b;
            let pte = transformer_end(b, of, &id, n + 1, &t, &bv, w.kv, w.connection);
            b.num(&pte, "PowerTransformerEnd.ratedS", w.mva * unit.parallel);
            let z = Impedance {
                r: unit.z[k][0] * ohm,
                x: unit.z[k][1] * ohm,
                g: if unit.y.0 == k {
                    unit.y.1[0] / ohm
                } else {
                    0.0
                },
                b: if unit.y.0 == k {
                    unit.y.1[1] / ohm
                } else {
                    0.0
                },
            };
            end_values(b, &pte, &z);
            if let Some(zero) = &unit.zero {
                self.short_circuit = true;
                b.num(&pte, "PowerTransformerEnd.r0", zero[k][0] * ohm);
                b.num(&pte, "PowerTransformerEnd.x0", zero[k][1] * ohm);
                b.num(&pte, "PowerTransformerEnd.b0", 0.0);
                b.num(&pte, "PowerTransformerEnd.g0", 0.0);
                b.flag(&pte, "TransformerEnd.grounded", w.earthed);
                if w.earthed {
                    let o = &self.file.objects[i];
                    let suffix = if two {
                        ["h", "l"][k]
                    } else {
                        ["h", "m", "l"][k]
                    };
                    let own = |s: &str| {
                        let kind = if two { "tr" } else { "tr3" };
                        o.or(&format!("{s}0{kind}_{suffix}"), 0.0)
                    };
                    b.num(&pte, "TransformerEnd.rground", own("re"));
                    b.num(&pte, "TransformerEnd.xground", own("xe"));
                }
            }
            if let Some(tap) = &w.tap {
                // Whether the ohms of this end are seen through the tap.
                let through = tap.at_terminal && (!two || n == 0);
                let rows = table_of.filter(|&of| of == k).and(unit.varying.as_ref());
                let points = tap.steps.low..=tap.steps.high;
                let points: Vec<[f64; 6]> = points
                    .enumerate()
                    .map(|(row, step)| {
                        let (ratio, angle) = tap.at(step);
                        let seen = if through { ratio * ratio } else { 1.0 };
                        let of = |c: usize| {
                            let (base, own) =
                                (unit.z[k][c], rows.map_or(unit.z[k][c], |v| v.z[row][k][c]));
                            if base == 0.0 {
                                0.0
                            } else {
                                percent(own / base * seen)
                            }
                        };
                        let y = if unit.y.0 == k && unit.y.1 != [0.0; 2] {
                            percent(1.0 / seen)
                        } else {
                            0.0
                        };
                        [ratio, angle, of(0), of(1), y, y]
                    })
                    .collect();
                // A tap changer's key, of a winding but the first with its number.
                let own = match k {
                    0 => key.clone(),
                    k => format!("{key}:winding{}", k + 1),
                };
                let now = tap.at(tap.steps.at);
                let moves = |p: &[f64; 6]| p[2..].iter().any(|v| *v != 0.0);
                let needed = rows.is_some()
                    || tap.percent.is_none()
                    || (now != (1.0, 0.0) && points.iter().any(moves));
                let table = needed.then(|| table(b, &own, &name, tap, &points));
                let control = on_load(&self.file.objects[i], k == controlled);
                let of = (own.as_str(), name.as_str());
                let changer = changer(b, of, &pte, w.kv, tap, table, control, &mut self.sv);
                changers[k] = Some((changer, tap.shifts()));
            }
            terminals[k] = t.clone();
            // Its rating is what a winding may carry.
            let amps = w.mva * unit.parallel * 1e3 / (3f64.sqrt() * w.kv);
            self.limit(i, n + 1, &t, amps);
        }
        if on {
            let root = |w: &Winding| self.root[ends[w.side].point];
            let (first, others) = unit.windings.split_first().expect("a winding");
            for w in others {
                let hours = w.connection.1 - first.connection.1;
                self.joins.push((root(first), root(w), hours));
            }
        }

        if !self.object(i).is("ntrcn") {
            return;
        }
        let Some((changer, shifts)) = changers.get(controlled).cloned().flatten() else {
            self.note("tap control(s) of a winding without a tap changer left out");
            return;
        };
        let own = (0..unit.windings.len())
            .map(|k| (ends[unit.windings[k].side], terminals[k].clone()))
            .collect::<Vec<_>>();
        match self.control_of(i, changer, shifts, choice, column, &own) {
            Some(control) => self.controls_of_taps.push(control),
            None => self.note(
                "tap control(s) not converted: of what the file does not have, or of a voltage by \
                 a phase shifter or a power by a ratio",
            ),
        }
    }

    /// What controls the tap changer of `i`. `own` has the windings' sides and
    /// terminals.
    fn control_of(
        &self,
        i: usize,
        changer: String,
        shifts: bool,
        choice: &[usize],
        column: &str,
        own: &[(End, String)],
    ) -> Option<TapControl> {
        let o = self.object(i);
        let remote = o.is("i_rem");
        let kind = o.text("imldc").unwrap_or("V").trim_matches('\'');
        let at = choice.get(usize::try_from(o.int(column).unwrap_or(0)).ok()?);
        let range = |low: &str, high: &str, set: &str, o: &Object| match (o.num(low), o.num(high)) {
            (Some(low), Some(high)) if high > low => Some([high, low]),
            _ => o.num(set).map(|v| [v, v]),
        };
        let (mode, at, band) = match kind {
            "P" | "Q" => {
                let terminal = if remote {
                    let cubicle = self.refer(i, "p_cub", "StaCubic")?;
                    let of = self.ends.iter().find_map(|(&of, sides)| {
                        let side = sides.iter().find(|(_, end)| end.cubicle == cubicle)?;
                        Some((of, *side.0))
                    });
                    self.terminals.get(&of?)?.clone()
                } else {
                    own.get(*at?)?.1.clone()
                };
                if kind == "P" {
                    let band = range("psp_low", "psp_up", "psetp", o)?;
                    ("activePower", Err(terminal), band)
                } else {
                    let band = range("qsp_low", "qsp_up", "qsetp", o)?;
                    ("reactivePower", Err(terminal), band)
                }
            }
            _ => {
                let own_node = || at.and_then(|&k| own.get(k)).map(|(end, _)| end.point);
                let node = |i: usize, column: &str| {
                    let term = self.refer(i, column, "ElmTerm")?;
                    self.terms.iter().position(|t| t.object == term)
                };
                let (point, band) = match self.refer(i, "tapctrl", "ElmTapctrl") {
                    Some(c) => {
                        let shared = self.object(c);
                        let band = range("usetp_mn", "usetp_mx", "usetp", shared)?;
                        (node(c, "rembar")?, band)
                    }
                    None if remote => {
                        let band = range("usp_low", "usp_up", "usetp", o)?;
                        (node(i, "p_rem")?, band)
                    }
                    None => (own_node()?, range("usp_low", "usp_up", "usetp", o)?),
                };
                if self.dc(point) {
                    return None;
                }
                if band[1] <= 0.0 {
                    return None;
                }
                let kv = self.terms[self.points[point].term].kv;
                ("voltage", Ok(point), band.map(|u| u * kv))
            }
        };
        ((mode == "activePower") == shifts).then(|| TapControl {
            changer,
            key: format!("{}:tap control", self.keys[i]),
            name: self.name(i),
            mode,
            at,
            band,
        })
    }

    /// Writes the controls, now that every node has its terminals.
    pub(super) fn tap_controls(&mut self) {
        for c in std::mem::take(&mut self.controls_of_taps) {
            let terminal = match c.at {
                Err(terminal) => terminal,
                Ok(point) => match self.standing.get(&self.root[point]) {
                    Some(terminal) => terminal.clone(),
                    None => {
                        self.note("tap control(s) of a node with nothing at it left out");
                        continue;
                    }
                },
            };
            let b = &mut self.b;
            let id = b.add("TapChangerControl", &c.key, &c.name);
            let mode = format!("RegulatingControlModeKind.{}", c.mode);
            b.value(&id, "RegulatingControl.mode", &mode);
            let unit = match c.mode {
                "voltage" => "UnitMultiplier.k",
                _ => "UnitMultiplier.M",
            };
            band(b, &id, &terminal, c.band, unit, true);
            b.flag(&id, "RegulatingControl.enabled", true);
            b.link(&c.changer, "TapChanger.TapChangerControl", &id);
        }
    }
}

/// Whether a tap changer has a control that is on.
fn on_load(o: &Object, controlled: bool) -> bool {
    controlled && o.is("ntrcn")
}

/// How far `factor` is from 1, percent, without the rounding of what is 1.
fn percent(factor: f64) -> f64 {
    ((factor - 1.0) * 1e11).round() / 1e9
}

/// The table of a tap changer: ratio, angle, and the percent its steps change r,
/// x, g and b by.
fn table(
    b: &mut crate::build::Builder,
    key: &str,
    name: &str,
    tap: &Tap,
    points: &[[f64; 6]],
) -> String {
    let class = if tap.shifts() {
        "PhaseTapChangerTable"
    } else {
        "RatioTapChangerTable"
    };
    let key = format!("{key}:tap table");
    let owner = b.add(class, &key, name);
    for (step, [ratio, angle, values @ ..]) in (tap.steps.low..).zip(points) {
        let id = b.add(&format!("{class}Point"), &format!("{key}:step{step}"), "");
        b.int(&id, "TapChangerTablePoint.step", step);
        b.num(&id, "TapChangerTablePoint.ratio", *ratio);
        if tap.shifts() {
            b.num(&id, "PhaseTapChangerTablePoint.angle", *angle);
        }
        for (attr, value) in ["r", "x", "g", "b"].into_iter().zip(values) {
            b.num(&id, &format!("TapChangerTablePoint.{attr}"), *value);
        }
        b.link(&id, &format!("{class}Point.{class}"), &owner);
    }
    owner
}

/// The tap changer itself, of an end rated `kv`.
#[allow(clippy::too_many_arguments)]
fn changer(
    b: &mut crate::build::Builder,
    of: (&str, &str),
    end: &str,
    kv: f64,
    tap: &Tap,
    table: Option<String>,
    controlled: bool,
    sv: &mut SvState,
) -> String {
    if tap.shifts() {
        let table = table.expect("a phase shifter has a table");
        return phase_table(
            b, of, end, kv, tap.steps, &table, controlled, controlled, sv,
        );
    }
    // Where steps differ, their mean.
    let even = tap.percent.unwrap_or_else(|| {
        let [first, last] = [tap.points[0], tap.points[tap.points.len() - 1]];
        100.0 * (last.0 - first.0) / (tap.points.len() - 1) as f64
    });
    let id = ratio_changer(b, of, end, kv, tap.steps, even, controlled, controlled, sv);
    if let Some(table) = table {
        b.link(&id, "RatioTapChanger.RatioTapChangerTable", &table);
    }
    id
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

    #[test]
    fn windings_go_where_their_voltage_is() {
        let orders = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        let rated = [230.0, 115.0, 34.5];
        assert_eq!(fit([220.0, 110.0, 33.0], rated, &orders), [0, 1, 2]);
        assert_eq!(fit([33.0, 220.0, 110.0], rated, &orders), [2, 0, 1]);
        // Equal voltages leave the file's order.
        assert_eq!(fit([400.0; 2], [400.0; 2], &[[0, 1], [1, 0]]), [0, 1]);
    }
}
