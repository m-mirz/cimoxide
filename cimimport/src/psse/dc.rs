//! PSS/E's DC lines as CGMES converters and DC lines.
//!
//! The three kinds of record, two-terminal lines, lines between voltage source
//! converters and multi-terminal lines, become one thing: converters in
//! `DCConverterUnit`s, `DCNode`s, and `DCLineSegment`s between them. Each
//! converter returns its current through the ground, as the file's resistance
//! is that of the whole loop.
//!
//! CGMES wants the transformer of a line-commutated converter, which PSS/E has
//! as part of the converter: it gets one, with the commutating reactance, and a
//! bus between the two.
//!
//! PSS/E stores no state of a DC line, so it is computed here, from the
//! settings and the AC voltages the file stores.

use std::collections::HashMap;
use std::f64::consts::PI;

use super::parse::{Converter, DcLine, MultiTerminal, VoltageSourceConverter, VscLine};
use crate::build::Builder;
use crate::grid::{
    Impedance, Layout, STAR, Steps, SvState, UnionFind, end_values, kv_text, positive,
    ratio_changer, terminal, transformer_end,
};

/// What a converter holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hold {
    /// The voltage of its DC bus, kV.
    Voltage(f64),
    /// What it draws from the AC network, MW; negative where it feeds it.
    Power(f64),
    /// What it feeds into the DC network, kA.
    Current(f64),
}

/// A converter's losses in MW at a current in kA, from PSS/E's constant part in
/// kW, its part in kW per A, and its least in kW.
fn loss([constant, linear, least]: [f64; 3], current: f64) -> f64 {
    (constant + linear * current.abs() * 1e3).max(least) / 1e3
}

/// The voltage of each DC bus in kV, and what each converter feeds into the DC
/// network in kA. `links` have their ends and ohms, `converters` their bus,
/// what they hold and their losses. `None` where there is no such state.
pub fn solve(
    buses: usize,
    links: &[(usize, usize, f64)],
    converters: &[(usize, Hold, [f64; 3])],
) -> Option<(Vec<f64>, Vec<f64>)> {
    let mut held = converters.iter().filter_map(|c| match c.1 {
        Hold::Voltage(kv) => Some((c.0, kv)),
        _ => None,
    });
    let (Some((at, kv)), None) = (held.next(), held.next()) else {
        return None;
    };
    // No link is without resistance in the equations.
    let conductance = |ohms: f64| 1.0 / ohms.max(1e-6);
    let mut volts = vec![kv; buses];
    let feeds = |(bus, hold, losses): &(usize, Hold, [f64; 3]), volts: &[f64], now: f64| match hold
    {
        Hold::Power(p) => (p - loss(*losses, now)) / volts[*bus],
        Hold::Current(i) => *i,
        Hold::Voltage(_) => 0.0,
    };
    let mut currents = vec![0.0; converters.len()];
    for _ in 0..200 {
        for (current, converter) in currents.iter_mut().zip(converters) {
            *current = feeds(converter, &volts, *current);
        }
        // The nodal equations, with the held voltage for the holder's.
        let mut a = vec![vec![0.0; buses + 1]; buses];
        for &(i, j, ohms) in links {
            let g = conductance(ohms);
            for (i, j) in [(i, j), (j, i)] {
                a[i][i] += g;
                a[i][j] -= g;
            }
        }
        for (converter, current) in converters.iter().zip(&currents) {
            a[converter.0][buses] += current;
        }
        a[at] = vec![0.0; buses + 1];
        (a[at][at], a[at][buses]) = (1.0, kv);
        let next = eliminate(a)?;
        let moved = (volts.iter().zip(&next))
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        volts = next;
        if volts.iter().any(|v| !positive(*v)) {
            return None;
        }
        if moved > 1e-10 * kv {
            continue;
        }
        // The holder takes up what the links leave at its bus.
        let mut left = 0.0;
        for &(i, j, ohms) in links {
            let flow = (volts[i] - volts[j]) * conductance(ohms);
            left += if i == at { flow } else { 0.0 } - if j == at { flow } else { 0.0 };
        }
        for (current, converter) in currents.iter_mut().zip(converters) {
            match converter.1 {
                Hold::Voltage(_) => {}
                _ if converter.0 == at => left -= *current,
                _ => {}
            }
        }
        for (current, converter) in currents.iter_mut().zip(converters) {
            if matches!(converter.1, Hold::Voltage(_)) {
                *current = left;
            }
        }
        return Some((volts, currents));
    }
    None
}

/// Solves linear equations, each row with its right-hand side at the end.
fn eliminate(mut a: Vec<Vec<f64>>) -> Option<Vec<f64>> {
    let n = a.len();
    for k in 0..n {
        let pivot = (k..n).max_by(|&i, &j| a[i][k].abs().total_cmp(&a[j][k].abs()))?;
        a.swap(k, pivot);
        if !positive(a[k][k].abs()) {
            return None;
        }
        let row = a[k].clone();
        for (i, other) in a.iter_mut().enumerate() {
            let factor = other[k] / row[k];
            if i != k && factor != 0.0 {
                for (v, own) in other.iter_mut().zip(&row) {
                    *v -= factor * own;
                }
            }
        }
    }
    Some((0..n).map(|k| a[k][n] / a[k][k]).collect())
}

/// The voltage between the phases behind a converter's transformer, kV, where
/// the AC bus is at `vm` per unit.
fn behind(c: &Converter, vm: f64) -> f64 {
    vm * c.base_kv * c.ratio / c.tap
}

/// The reactive power a line-commutated converter takes with `p` MW at a DC
/// voltage of `volts` kV, and the cosines of its firing and its margin angle.
///
/// The power factor is the DC voltage against what the bridges would give
/// without firing delay and commutation.
fn commutated(c: &Converter, vm: f64, volts: f64, p: f64, current: f64) -> (f64, [f64; 2]) {
    let ideal = c.bridges * 3.0 * 2f64.sqrt() / PI * behind(c, vm);
    let factor = (volts / ideal).clamp(0.0, 1.0);
    let q = if positive(factor) {
        p.abs() * (1.0 - factor * factor).sqrt() / factor
    } else {
        0.0
    };
    // The drops over the commutating reactance and over the resistance of the two
    // valves that conduct, the latter against the current. The angle the valves
    // are not set by, an inverter's firing angle or a rectifier's margin, is
    // what the voltage on their other side leaves.
    let [r, x] = c.commutating;
    let side = if p < 0.0 { -1.0 } else { 1.0 };
    let over_x = c.bridges * current.abs() * 3.0 * x / PI;
    let over_r = c.bridges * current.abs() * 2.0 * r * side;
    let cosine = |v: f64| (v / ideal).clamp(-1.0, 1.0);
    let set = cosine(volts + over_x + over_r);
    let other = cosine(over_x - over_r - volts);
    (
        q,
        if side > 0.0 {
            [set, other]
        } else {
            [other, set]
        },
    )
}

/// Whether a two-terminal line is on, by its mode and set point.
fn runs(line: &DcLine) -> bool {
    matches!(line.mode, 1 | 2) && line.setting != 0.0
}

/// The current of a two-terminal line in kA, and the DC voltage of its
/// rectifier and of its inverter in kV. For a blocked line, what they would be.
fn two_terminal_state(line: &DcLine) -> Option<(f64, [f64; 2])> {
    if line.setting == 0.0 || !positive(line.voltage) {
        return None;
    }
    // The scheduled voltage is the inverter's, plus the drop over the
    // compounding resistance.
    let volts = |i: f64| {
        let inverter = line.voltage - line.compounding * i;
        [inverter + line.resistance * i, inverter]
    };
    let mut current = if line.mode == 2 {
        line.setting.abs() / 1e3
    } else {
        line.setting.abs() / line.voltage
    };
    if line.mode != 2 {
        let end = usize::from(line.setting < 0.0);
        for _ in 0..50 {
            current = line.setting.abs() / volts(current)[end];
        }
    }
    let dc = volts(current);
    (current.is_finite() && dc.iter().all(|v| positive(*v))).then_some((current, dc))
}

/// What the converters of a DC line take from their buses: P and Q of the
/// rectifier and of the inverter, in MW and Mvar. `vm` has the voltages at
/// both, per unit.
pub fn dc_powers(line: &DcLine, vm: [f64; 2]) -> Option<[[f64; 2]; 2]> {
    let (current, dc) = two_terminal_state(line).filter(|_| runs(line))?;
    let p = [dc[0] * current, -dc[1] * current];
    let of = [&line.rectifier, &line.inverter];
    Some([0, 1].map(|k| [p[k], commutated(of[k], vm[k], dc[k], p[k], current).0]))
}

/// A converter as CGMES has it.
struct Unit {
    /// The AC bus.
    bus: usize,
    /// Its place among the line's DC buses.
    at: usize,
    name: String,
    hold: Hold,
    kind: Kind,
    /// Its state while it is on: MW and Mvar from the AC network, kA into the DC
    /// network and kV. No reactive power where the file does not tell it.
    p: f64,
    q: Option<f64>,
    current: f64,
    volts: f64,
    losses: [f64; 3],
}

enum Kind {
    /// With the cosines of its firing and its margin angle.
    Commutated(Converter, [f64; 2]),
    /// With the kV it holds, if it does, and the terminal where that is if it is
    /// not at its own bus.
    Source(VoltageSourceConverter, Option<(Option<String>, f64)>),
}

/// The network of one DC line. A bus has its name.
struct Network {
    key: String,
    name: String,
    on: bool,
    buses: Vec<String>,
    /// Ends, name and ohms.
    links: Vec<(usize, usize, String, f64)>,
    units: Vec<Unit>,
}

/// The AC side the converters are at.
pub struct Ac<'a> {
    pub index: &'a HashMap<u64, usize>,
    pub layout: &'a Layout,
    pub isolated: &'a [bool],
    /// Base voltages in kV, and the stored voltages per unit.
    pub kv: &'a [f64],
    pub vm: Vec<f64>,
    /// Degrees.
    pub va: Vec<f64>,
    pub base_mva: f64,
    /// `BaseVoltage`s, by their kV as text.
    pub base_voltages: HashMap<String, String>,
    /// The buses between converters and their transformers: the topological
    /// node, the bus at the transformer's other side, and whether it is on.
    pub behind: Vec<(String, usize, bool)>,
}

/// The least a converter loses, MW: CGMES has none without losses.
pub const LEAST_LOSS: f64 = 1e-6;

/// How many lines of which kind were written, and what was decided for them.
#[derive(Default)]
pub struct Told {
    pub lines: usize,
    pub off: usize,
    /// Without a DC voltage to be at, or, of several terminals, with converters
    /// that are at no AC bus or between two DC buses.
    pub left_out: usize,
    /// Converters that hold a voltage, whose reactive power is not known.
    pub without_q: usize,
    /// Converters with a power factor that is not 1.
    pub factors: usize,
}

/// A two-terminal line. The converter whose power or current is set holds that,
/// and the other the DC voltage.
pub fn two_terminal(
    b: &mut Builder,
    sv: &mut SvState,
    ac: &mut Ac,
    key: String,
    d: &DcLine,
    told: &mut Told,
) {
    if !positive(d.voltage) {
        told.left_out += 1;
        return;
    }
    let ends = [&d.rectifier, &d.inverter].map(|c| ac.index[&c.bus]);
    let state = two_terminal_state(d);
    let on = runs(d) && state.is_some() && !ends.iter().any(|&i| ac.isolated[i]);
    let (current, volts) = state.unwrap_or((0.0, [d.voltage; 2]));
    let set = usize::from(d.mode != 2 && d.setting < 0.0);
    let units = [
        (&d.rectifier, "rectifier", 1.0),
        (&d.inverter, "inverter", -1.0),
    ]
    .into_iter()
    .enumerate()
    .map(|(k, (c, side, sign))| {
        let p = sign * volts[k] * current;
        let vm = ac.vm[ends[k]];
        let (q, cosines) = commutated(c, vm, volts[k], p, current);
        Unit {
            bus: ends[k],
            at: k,
            name: side.to_string(),
            hold: match k == set {
                true if d.mode == 2 => Hold::Current(sign * current),
                true => Hold::Power(p),
                false => Hold::Voltage(volts[k]),
            },
            kind: Kind::Commutated(c.clone(), cosines),
            p,
            q: Some(q),
            current: sign * current,
            volts: volts[k],
            losses: [0.0; 3],
        }
    })
    .collect();
    let network = Network {
        key,
        name: d.name.clone(),
        on,
        buses: vec!["rectifier".into(), "inverter".into()],
        links: vec![(0, 1, String::new(), d.resistance)],
        units,
    };
    write(b, sv, ac, network, told);
}

/// A line between two voltage source converters.
pub fn vsc(
    b: &mut Builder,
    sv: &mut SvState,
    ac: &mut Ac,
    key: String,
    d: &VscLine,
    told: &mut Told,
) {
    let holds = |c: &VoltageSourceConverter| match c.kind {
        1 => Hold::Voltage(c.dc_setting),
        // It is positive where the converter feeds the AC network.
        _ => Hold::Power(-c.dc_setting),
    };
    let volts = d.converters.iter().find(|c| c.kind == 1);
    let Some(volts) = volts.map(|c| c.dc_setting).filter(|v| positive(*v)) else {
        told.left_out += 1;
        return;
    };
    let ends = [0, 1].map(|k| ac.index[&d.converters[k].bus]);
    let converters = [0, 1].map(|k| (k, holds(&d.converters[k]), d.converters[k].losses));
    let state = solve(2, &[(0, 1, d.resistance)], &converters);
    let on = d.on
        && state.is_some()
        && d.converters.iter().all(|c| c.kind != 0)
        && !ends.iter().any(|&i| ac.isolated[i]);
    let (volts, currents) = state.unwrap_or((vec![volts; 2], vec![0.0; 2]));
    let units = (d.converters.iter().enumerate())
        .map(|(k, c)| {
            let p = match converters[k].1 {
                Hold::Power(p) => p,
                _ => volts[k] * currents[k] + loss(c.losses, currents[k]),
            };
            let holds_ac = c.mode == 1 && positive(c.ac_setting);
            let factor = c.ac_setting;
            let q = if holds_ac {
                None
            } else if positive(factor.abs()) && factor.abs() < 1.0 {
                told.factors += 1;
                Some(-p.abs() * (1.0 - factor * factor).sqrt() / factor)
            } else {
                Some(0.0)
            };
            let of = match c.controlled {
                0 => ends[k],
                bus => *ac.index.get(&bus).unwrap_or(&ends[k]),
            };
            let held = holds_ac.then(|| {
                let other = (of != ends[k]).then(|| ac.layout.busbar_terminal[of].clone());
                (other, factor * ac.kv[of])
            });
            Unit {
                bus: ends[k],
                at: k,
                name: format!("converter {}", k + 1),
                hold: converters[k].1,
                kind: Kind::Source(c.clone(), held),
                p,
                q,
                current: currents[k],
                volts: volts[k],
                losses: c.losses,
            }
        })
        .collect();
    let network = Network {
        key,
        name: d.name.clone(),
        on,
        buses: vec!["1".into(), "2".into()],
        links: vec![(0, 1, String::new(), d.resistance)],
        units,
    };
    write(b, sv, ac, network, told);
}

/// A line of several converters. One that names an AC bus the file does not
/// have, or no converter that holds the DC voltage, is left out, and so is one
/// with a converter between two DC buses, whose ground PSS/E tells elsewhere.
pub fn multi_terminal(
    b: &mut Builder,
    sv: &mut SvState,
    ac: &mut Ac,
    key: String,
    d: &MultiTerminal,
    told: &mut Told,
) {
    let place = |number: i64| d.buses.iter().position(|b| b.number == number);
    let resolved = || {
        let mut at = Vec::new();
        for (c, setting) in &d.converters {
            let k = d.buses.iter().position(|b| b.bus == c.bus)?;
            let hold = if c.bus == d.holder {
                Hold::Voltage(*setting)
            } else if d.mode == 2 {
                Hold::Current(setting / 1e3)
            } else {
                Hold::Power(*setting)
            };
            at.push((*ac.index.get(&c.bus)?, (k, hold, [0.0; 3])));
        }
        let links = (d.links.iter())
            .map(|l| Some((place(l.from)?, place(l.to)?, l.resistance)))
            .collect::<Option<Vec<_>>>()?;
        let volts = at.iter().find_map(|(_, (_, hold, _))| match hold {
            Hold::Voltage(kv) => positive(*kv).then_some(*kv),
            _ => None,
        })?;
        d.buses
            .iter()
            .all(|b| b.second == 0)
            .then_some((at, links, volts))
    };
    let Some((at, links, volts)) = resolved() else {
        told.left_out += 1;
        return;
    };
    let converters: Vec<_> = at.iter().map(|(_, c)| *c).collect();
    let state = solve(d.buses.len(), &links, &converters);
    let on = d.mode != 0 && state.is_some() && !at.iter().any(|(i, _)| ac.isolated[*i]);
    let (volts, currents) =
        state.unwrap_or_else(|| (vec![volts; d.buses.len()], vec![0.0; at.len()]));
    let units = (d.converters.iter().zip(&at).zip(&currents))
        .map(|(((c, _), &(bus, (k, hold, _))), &current)| {
            let p = volts[k] * current;
            let (q, cosines) = commutated(c, ac.vm[bus], volts[k], p, current);
            Unit {
                bus,
                at: k,
                name: format!("converter {}", c.bus),
                hold,
                kind: Kind::Commutated(c.clone(), cosines),
                p,
                q: Some(q),
                current,
                volts: volts[k],
                losses: [0.0; 3],
            }
        })
        .collect();
    let named = |b: &super::parse::DcBus| match b.name.as_str() {
        "" => b.number.to_string(),
        name => name.to_string(),
    };
    let network = Network {
        key,
        name: d.name.clone(),
        on,
        buses: d.buses.iter().map(named).collect(),
        links: (links.into_iter().zip(&d.links))
            .map(|((i, j, r), l)| (i, j, format!("{}-{} {}", l.from, l.to, l.id), r))
            .collect(),
        units,
    };
    write(b, sv, ac, network, told);
}

/// A `DCNode` with its topological node, at voltage level or line `container`.
pub fn dc_node(b: &mut Builder, key: &str, name: &str, container: &str) -> [String; 2] {
    let node = b.add("DCNode", key, name);
    b.link(&node, "DCNode.DCEquipmentContainer", container);
    let topological = b.add("DCTopologicalNode", &format!("{key}:tnode"), name);
    b.link(
        &topological,
        "DCTopologicalNode.DCEquipmentContainer",
        container,
    );
    b.link(&node, "DCNode.DCTopologicalNode", &topological);
    [node, topological]
}

/// A terminal of `class` between DC `equipment` and a node.
pub fn dc_terminal(
    b: &mut Builder,
    class: &str,
    (key, seq): (&str, usize),
    (equipment, name): (&str, &str),
    [node, topological]: &[String; 2],
    on: bool,
) -> String {
    let t = b.add(class, &format!("{key}:t{seq}"), &format!("{name} T{seq}"));
    b.link(&t, &format!("{class}.DCConductingEquipment"), equipment);
    b.link(&t, "DCBaseTerminal.DCNode", node);
    b.link(&t, "DCBaseTerminal.DCTopologicalNode", topological);
    b.int(&t, "ACDCTerminal.sequenceNumber", seq as i64);
    b.flag(&t, "ACDCTerminal.connected", on);
    t
}

fn write(b: &mut Builder, sv: &mut SvState, ac: &mut Ac, network: Network, told: &mut Told) {
    let Network {
        key,
        name,
        on,
        buses,
        links,
        units,
    } = network;
    told.lines += 1;
    told.off += usize::from(!on);
    let title = format!("DC {name}");
    // The highest voltage stands for the rated one, which the file has not.
    let rated = units.iter().map(|u| u.volts).fold(0.0, f64::max);

    let line = b.add("DCLine", &key, &title);
    b.link(&line, "DCLine.Region", ac.layout.area(units[0].bus));

    let containers: Vec<String> = (units.iter().enumerate())
        .map(|(k, u)| {
            let id = b.add(
                "DCConverterUnit",
                &format!("{key}:unit{}", k + 1),
                &format!("{title} {} unit", u.name),
            );
            b.link(
                &id,
                "DCConverterUnit.Substation",
                ac.layout.substation(u.bus),
            );
            b.value(
                &id,
                "DCConverterUnit.operationMode",
                "DCConverterOperatingModeKind.monopolarGroundReturn",
            );
            id
        })
        .collect();
    // A bus is where its converter is, or else on the line.
    let nodes: Vec<[String; 2]> = (buses.iter().enumerate())
        .map(|(i, bus)| {
            let unit = units.iter().position(|u| u.at == i);
            let container = unit.map_or(&line, |k| &containers[k]);
            let key = format!("{key}:bus{}", i + 1);
            dc_node(b, &key, &format!("{title} {bus}"), container)
        })
        .collect();

    let mut islands = UnionFind::new(buses.len());
    for (k, (from, to, own, ohms)) in links.iter().enumerate() {
        islands.union(*from, *to);
        let key = format!("{key}:segment{}", k + 1);
        let name = match own.as_str() {
            "" => title.clone(),
            own => format!("{title} {own}"),
        };
        let id = b.add("DCLineSegment", &key, &name);
        b.link(&id, "Equipment.EquipmentContainer", &line);
        b.flag(&id, "Equipment.inService", on);
        b.num(&id, "DCLineSegment.resistance", *ohms);
        // Only transients need them.
        b.num(&id, "DCLineSegment.inductance", 0.0);
        b.num(&id, "DCLineSegment.capacitance", 0.0);
        b.num(&id, "DCConductingEquipment.ratedUdc", rated);
        for (seq, at) in [(1, from), (2, to)] {
            let of = (id.as_str(), name.as_str());
            dc_terminal(b, "DCTerminal", (&key, seq), of, &nodes[*at], on);
        }
    }

    for (k, u) in units.iter().enumerate() {
        let (key, name) = (format!("{key}:converter{}", k + 1), &u.name);
        let name = format!("{title} {name}");
        let ground_name = format!("{name} ground");
        let ground_key = format!("{key}:ground");
        let ground = dc_node(
            b,
            &format!("{ground_key}:node"),
            &ground_name,
            &containers[k],
        );
        let id = b.add("DCGround", &ground_key, &ground_name);
        b.link(&id, "Equipment.EquipmentContainer", &containers[k]);
        b.flag(&id, "Equipment.inService", on);
        b.num(&id, "DCGround.r", 0.0);
        b.num(&id, "DCConductingEquipment.ratedUdc", rated);
        let of = (id.as_str(), ground_name.as_str());
        dc_terminal(b, "DCTerminal", (&ground_key, 1), of, &ground, on);

        let class = match u.kind {
            Kind::Commutated(..) => "CsConverter",
            Kind::Source(..) => "VsConverter",
        };
        let id = b.add(class, &key, &name);
        b.link(&id, "Equipment.EquipmentContainer", &containers[k]);
        b.flag(&id, "Equipment.inService", on);
        // What it takes at the bus it is at, which is behind the transformer if
        // it has one, and the voltage there.
        let (mut q, mut valves) = (u.q.unwrap_or(0.0), ac.vm[u.bus] * ac.kv[u.bus]);
        let mut node = [&ac.layout.node[u.bus], &ac.layout.tnode[u.bus]].map(String::clone);
        if let Kind::Commutated(c, _) = &u.kind {
            let of = (key.as_str(), name.as_str());
            (node, valves, q) = transformer(b, sv, ac, of, &containers[k], (u, c), on);
        }
        let t = terminal(b, &id, &key, 1, &node[0], &node[1], on);
        for (seq, node, polarity) in [(2, &nodes[u.at], "positive"), (3, &ground, "negative")] {
            let of = (id.as_str(), name.as_str());
            let t = dc_terminal(b, "ACDCConverterDCTerminal", (&key, seq), of, node, on);
            b.value(
                &t,
                "ACDCConverterDCTerminal.polarity",
                &format!("DCPolarityKind.{polarity}"),
            );
        }

        let now = |v: f64| if on { v } else { 0.0 };
        // Losses are in MW, MW per A and ohms. The least one counts where the
        // others stay below it now.
        let [constant, linear, least] = u.losses;
        let below = constant + linear * u.current.abs() * 1e3 < least;
        let (idle, switching) = if below {
            (least, 0.0)
        } else {
            (constant, linear)
        };
        b.num(&id, "ACDCConverter.idleLoss", (idle / 1e3).max(LEAST_LOSS));
        if positive(switching) {
            b.num(&id, "ACDCConverter.switchingLoss", switching / 1e3);
        }
        b.num(&id, "ACDCConverter.ratedUdc", rated);
        b.num(&id, "ACDCConverter.p", now(u.p));
        b.num(&id, "ACDCConverter.q", now(q));
        b.num(&id, "ACDCConverter.targetPpcc", u.p);
        b.num(&id, "ACDCConverter.targetUdc", u.volts);
        b.num(&id, "ACDCConverter.idc", now(u.current * 1e3));
        b.num(&id, "ACDCConverter.udc", u.volts);
        b.num(&id, "ACDCConverter.uc", valves);
        let losses = now(loss(u.losses, u.current)).max(LEAST_LOSS);
        b.num(&id, "ACDCConverter.poleLossP", losses);

        match &u.kind {
            Kind::Commutated(c, cosines) => {
                b.num(&id, "ACDCConverter.baseS", u.p.hypot(q).max(1.0));
                let rectifies = u.current > 0.0 || (u.current == 0.0 && k == 0);
                let (mode, limits) = if rectifies {
                    ("rectifier", ["maxAlpha", "minAlpha"])
                } else {
                    ("inverter", ["maxGamma", "minGamma"])
                };
                b.value(
                    &id,
                    "CsConverter.operatingMode",
                    &format!("CsOperatingModeKind.{mode}"),
                );
                let holds = match u.hold {
                    Hold::Voltage(_) => "dcVoltage",
                    Hold::Power(_) => "activePower",
                    Hold::Current(_) => "dcCurrent",
                };
                b.value(
                    &id,
                    "CsConverter.pPccControl",
                    &format!("CsPpccControlKind.{holds}"),
                );
                // Not what a line without a set point holds, but CGMES has no 0.
                b.num(
                    &id,
                    "CsConverter.targetIdc",
                    (u.current.abs() * 1e3).max(1.0),
                );
                b.num(
                    &id,
                    "CsConverter.ratedIdc",
                    (u.current.abs() * 1e3).max(1.0),
                );
                for (attr, value) in limits.into_iter().zip(c.angles) {
                    b.num(&id, &format!("CsConverter.{attr}"), value);
                }
                let [alpha, gamma] = cosines.map(|v| v.acos().to_degrees());
                b.num(&id, "CsConverter.alpha", alpha);
                b.num(&id, "CsConverter.gamma", gamma);
                b.num(&id, "CsConverter.targetAlpha", alpha);
                b.num(&id, "CsConverter.targetGamma", gamma);
            }
            Kind::Source(c, held) => {
                b.num(&id, "VsConverter.uv", valves);
                b.num(&id, "VsConverter.delta", 0.0);
                let rating = if positive(c.rating) {
                    c.rating
                } else {
                    u.p.abs().max(1.0)
                };
                b.num(&id, "ACDCConverter.baseS", rating);
                let holds = match u.hold {
                    Hold::Voltage(_) => "udc",
                    _ => "pPcc",
                };
                b.value(
                    &id,
                    "VsConverter.pPccControl",
                    &format!("VsPpccControlKind.{holds}"),
                );
                let control = if let Some((other, kv)) = held {
                    if let Some(other) = other {
                        b.link(&id, "ACDCConverter.PccTerminal", other);
                    }
                    told.without_q += usize::from(on);
                    b.num(&id, "VsConverter.targetUpcc", *kv);
                    b.num(&id, "VsConverter.qShare", c.share);
                    "voltagePcc"
                } else {
                    // CGMES's power factor does not say which way the reactive
                    // power goes, so the power itself is held.
                    "reactivePcc"
                };
                b.num(&id, "VsConverter.targetQpcc", q);
                b.value(
                    &id,
                    "VsConverter.qPccControl",
                    &format!("VsQpccControlKind.{control}"),
                );
                let [highest, lowest] = c.q_limits;
                if held.is_some() && highest < 9999.0 && lowest > -9999.0 && highest >= lowest {
                    capability(b, &key, &name, &id, rating, [highest, lowest]);
                }
            }
        }
        sv.status.push((id, on));
        if on && u.q.is_some() {
            sv.flow.push((t, u.p, q));
        }
    }

    // The buses that the links join; the grounds are no part of it.
    if on {
        let mut members: Vec<(usize, usize)> =
            (0..buses.len()).map(|i| (islands.find(i), i)).collect();
        members.sort_unstable();
        for (n, island) in members.chunk_by(|a, b| a.0 == b.0).enumerate() {
            let id = b.add(
                "DCTopologicalIsland",
                &format!("{key}:island{}", n + 1),
                &title,
            );
            for (_, i) in island {
                b.link(&id, "DCTopologicalIsland.DCTopologicalNodes", &nodes[*i][1]);
            }
        }
    }
}

/// The transformer of a line-commutated converter, and the bus between the two.
/// Returns that bus's node and topological node, its voltage in kV, and the
/// reactive power the converter takes there: without what the transformer does.
fn transformer(
    b: &mut Builder,
    sv: &mut SvState,
    ac: &mut Ac,
    (key, name): (&str, &str),
    container: &str,
    (u, c): (&Unit, &Converter),
    on: bool,
) -> ([String; 2], f64, f64) {
    let or = |v: f64, other: f64| if positive(v) { v } else { other };
    // The converter's base voltage should be its bus's. Where it is not, the per
    // unit of the bus's voltage counts, as in `behind`.
    let primary = ac.kv[u.bus];
    let secondary = or(c.base_kv, primary) * or(c.ratio, 1.0);
    let tap = or(c.tap, 1.0);
    // Ohms on the converter's side, where the bridges are parallel. A
    // transformer has some reactance.
    let least = 1e-5 * secondary * secondary / ac.base_mva;
    let x = (c.commutating[1] / c.bridges.max(1.0)).max(least);

    let text = kv_text(secondary);
    let bv = ac.base_voltages.entry(text.clone()).or_insert_with(|| {
        let id = b.add("BaseVoltage", &format!("bv:{text}"), &format!("{text} kV"));
        b.num(&id, "BaseVoltage.nominalVoltage", secondary);
        id
    });
    let bus = format!("{name} bus");
    let cn = b.add("ConnectivityNode", &format!("{key}:node"), &bus);
    b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", container);
    let tn = b.add("TopologicalNode", &format!("{key}:tnode"), &bus);
    b.link(&tn, "TopologicalNode.BaseVoltage", bv);
    b.link(&tn, "TopologicalNode.ConnectivityNodeContainer", container);
    b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);

    // PSS/E moves the tap, which is on the AC network's side, between its limits.
    // Where it is at a step of them, it is a tap changer.
    let [high, low, step] = c.steps;
    let place = (tap - low) / step;
    let last = ((high - low) / step).round();
    let steps = (positive(step) && positive(low) && last >= 1.0)
        .then(|| place.round())
        .filter(|k| (place - k).abs() < 0.02 && (0.0..=last).contains(k))
        .map(|k| {
            let neutral = ((1.0 - low) / step).round().clamp(0.0, last);
            let steps = Steps {
                low: -neutral as i64,
                high: (last - neutral) as i64,
                neutral: 0,
                at: (k - neutral) as i64,
            };
            (steps, tap - (k - neutral) * step)
        });
    let nominal = primary * steps.map_or(tap, |(_, neutral)| neutral);

    let (key, name) = (format!("{key}:transformer"), format!("{name} transformer"));
    let of = (key.as_str(), name.as_str());
    let eq = b.add("PowerTransformer", &key, &name);
    b.link(&eq, "Equipment.EquipmentContainer", container);
    b.flag(&eq, "Equipment.inService", on);
    // End 1 is the one with the highest voltage, and has the reactance.
    let ends = [(true, nominal), (false, secondary)];
    let order = if nominal >= secondary { [0, 1] } else { [1, 0] };
    for (n, (outside, rated)) in order.map(|k| ends[k]).into_iter().enumerate() {
        let (node, tnode, base) = if outside {
            let of = &ac.layout;
            (&of.node[u.bus], &of.tnode[u.bus], of.bv(u.bus))
        } else {
            (&cn, &tn, bv.as_str())
        };
        let t = terminal(b, &eq, &key, n + 1, node, tnode, on);
        let end = transformer_end(b, of, &eq, n + 1, &t, base, rated, STAR);
        let seen = if outside {
            primary * tap / secondary
        } else {
            1.0
        };
        let z = Impedance {
            x: if n == 0 { x * seen * seen } else { 0.0 },
            ..Impedance::default()
        };
        end_values(b, &end, &z);
        if let Some((steps, neutral)) = steps.filter(|_| outside) {
            let percent = 100.0 * step / neutral;
            ratio_changer(b, of, &end, nominal, steps, percent, true, false, sv);
        }
    }
    sv.status.push((eq, on));

    // The voltage behind the ratio, and the drop over the reactance.
    let ideal = ac.vm[u.bus] * ac.kv[u.bus] * secondary / (primary * tap);
    let (p, q) = (u.p, u.q.unwrap_or(0.0));
    let (along, across) = (ideal - x * q / ideal, -x * p / ideal);
    let volts = along.hypot(across);
    if on {
        let angle = ac.va[u.bus] + across.atan2(along).to_degrees();
        sv.voltage.push((tn.clone(), volts, angle));
    }
    ac.behind.push((tn.clone(), u.bus, on));
    let taken = x * (p * p + q * q) / (ideal * ideal);
    ([cn, tn], volts, q - taken)
}

/// Limits on the reactive power that do not depend on the active one, as a
/// curve. PSS/E's are of what feeds the AC network, and so are a curve's.
fn capability(
    b: &mut Builder,
    key: &str,
    name: &str,
    converter: &str,
    rating: f64,
    [highest, lowest]: [f64; 2],
) {
    let key = format!("{key}:capability");
    let curve = b.add("VsCapabilityCurve", &key, name);
    b.value(&curve, "Curve.curveStyle", "CurveStyle.straightLineYValues");
    b.value(&curve, "Curve.xUnit", "UnitSymbol.W");
    b.value(&curve, "Curve.y1Unit", "UnitSymbol.VAr");
    b.value(&curve, "Curve.y2Unit", "UnitSymbol.VAr");
    b.link(converter, "VsConverter.CapabilityCurve", &curve);
    for (k, x) in [-rating, rating].into_iter().enumerate() {
        let point = b.add("CurveData", &format!("{key}:{}", k + 1), "");
        b.link(&point, "CurveData.Curve", &curve);
        b.num(&point, "CurveData.xvalue", x);
        b.num(&point, "CurveData.y1value", lowest);
        b.num(&point, "CurveData.y2value", highest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dc_network_balances() {
        // A voltage of 500 kV at one end, 300 MW fed in at the other two.
        let links = [(0, 1, 5.0), (1, 2, 10.0), (0, 2, 20.0)];
        let losses = [100.0, 2.0, 50.0];
        let (v, i) = solve(
            3,
            &links,
            &[
                (0, Hold::Voltage(500.0), losses),
                (1, Hold::Power(100.0), losses),
                (2, Hold::Power(200.0), losses),
            ],
        )
        .unwrap();
        for (k, p) in [(1, 100.0), (2, 200.0)] {
            assert!((v[k] * i[k] + loss(losses, i[k]) - p).abs() < 1e-6);
        }
        assert!(i.iter().sum::<f64>().abs() < 1e-9);
        let lost: f64 = links
            .iter()
            .map(|&(a, b, r)| (v[a] - v[b]).powi(2) / r)
            .sum();
        let into: f64 = v.iter().zip(&i).map(|(v, i)| v * i).sum();
        assert!((into - lost).abs() < 1e-6);
        // Nothing to hold the voltage, or a bus that nothing joins.
        assert!(solve(2, &[(0, 1, 1.0)], &[(0, Hold::Power(1.0), [0.0; 3])]).is_none());
        assert!(solve(2, &[], &[(0, Hold::Voltage(1.0), [0.0; 3])]).is_none());
    }
}
