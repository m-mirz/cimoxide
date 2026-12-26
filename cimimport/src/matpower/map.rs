//! A parsed MATPOWER case as a CGMES model: EQ, SSH, TP and SV.
//!
//! The rules follow what MATPOWER's `runpf` reads, as gridoxide's own MATPOWER
//! importer does, so that solving the converted model gives what solving the
//! case gives:
//!
//! - **Buses**: one `BusbarSection` with its `ConnectivityNode` and one
//!   `TopologicalNode` each, in a `VoltageLevel` of its base voltage. A bus
//!   without one (`baseKV` 0, as in `case14`) gets 1 kV: per unit, any base
//!   gives the same network. `Vmax` and `Vmin` are the voltage level's limits
//!   where all of its buses share them, and otherwise `VoltageLimit`s on each
//!   bus's busbar.
//! - **Substations**: buses joined by a transformer share one, and so do buses
//!   whose names differ only in a trailing section number (`MASON CITY 3`)
//!   where a branch joins them.
//! - **Branches**: a branch without a ratio (0 or 1), without a shift and
//!   between equal base voltages is an `ACLineSegment` in a `Line` of its own;
//!   without charging, one with a negative reactance is a `SeriesCompensator`
//!   and one with a negative resistance an `EquivalentBranch`, as CGMES has
//!   no negative line impedances. Any other branch is a two-winding
//!   `PowerTransformer`, built as MATPOWER's model is: on the from side an
//!   ideal transformer of ratio `tap` (end 2's `ratedU`) and shift (a fixed
//!   `PhaseTapChangerLinear`), then the series impedance and the charging
//!   (end 1, on the to side's base). CGMES's end 1 is the winding of the
//!   highest `ratedU`; where that is the from side, the transformer is built
//!   mirrored, the ideal transformer on the to side and the impedance it
//!   moved across scaled by `tap²`, which is the same two-port. A breaker
//!   sits at each end of each branch; an out-of-service branch has both open,
//!   its ends on topological nodes of their own.
//! - **Generators**: `SynchronousMachine`s, of the kind their `Pmin`/`Pmax`
//!   make them (generator, motor, both, or condenser). A PV or reference bus
//!   keeps its type only with an online generator, and holds the `Vg` of the
//!   last one in file order, through one `RegulatingControl` its generators
//!   share. If no reference bus remains, the first PV bus becomes the
//!   reference, as `bustypes` does; its machines are the only ones with a
//!   participation factor (`normalPF`), MATPOWER's slack being one bus.
//! - **Loads**: an `EnergyConsumer` per bus with `Pd` or `Qd`, or an
//!   `EquivalentInjection` where either is negative, which CGMES does not let
//!   a load be. `Gs`/`Bs` are a one-section `LinearShuntCompensator`.
//! - **Isolated buses** (type 4) are kept, with everything on them
//!   disconnected and the branches touching them switched out.
//! - **State**: the SV holds the case's `Vm`/`Va`, its flows where it has
//!   them, and its topological islands with their angle references.
//!
//! What the case gives that CGMES's value checks reject, a transformer with a
//! positive `b` (MATPOWER's charging) or a negative impedance, or a voltage
//! outside its bus's limits, is kept as given, and noted: changing it would
//! convert a different network.

use std::collections::{BTreeMap, HashMap};

use super::parse::*;
use crate::build::{Builder, Finished, Header};
pub use crate::grid::station_name;
use crate::grid::{
    Bus, End, Impedance, Layout, Machine, STAR, SvState, UnionFind, branch_class, branch_end,
    branch_values, end_values, fixed_shift, islands, limit_type, linear_shunt, load,
    machine_values, phase_changer, positive, ratings, terminal, transformer_end, voltage_control,
};
use crate::source::Value;
use crate::{Converted, Options, SourceData, SourceRecord};

/// A row of `mpc.branch`, resolved.
struct Branch {
    row: usize,
    from: usize,
    to: usize,
    transformer: bool,
    out: bool,
    key: String,
    name: String,
}

/// A column that a short row does not have reads as `default`.
fn col(row: &[f64], i: usize, default: f64) -> f64 {
    row.get(i).copied().unwrap_or(default)
}

pub fn convert(
    case: &MatpowerCase,
    stem: &str,
    options: &Options,
) -> Result<Converted, MatpowerError> {
    let n = case.bus.len();
    let base_mva = case.base_mva;
    let seed = case.name.as_deref().unwrap_or(stem);
    let mut notes: Vec<String> = Vec::new();

    // --- Buses: numbers, names, types ---
    let mut index: HashMap<u64, usize> = HashMap::with_capacity(n);
    let mut numbers = Vec::with_capacity(n);
    for (row, b) in case.bus.iter().enumerate() {
        let number = bus_number(b[BUS_I]).ok_or_else(|| MatpowerError::Parse {
            line: 0,
            message: format!("mpc.bus row {} has bus number {}", row + 1, b[BUS_I]),
        })?;
        if index.insert(number, row).is_some() {
            return Err(MatpowerError::Unsupported(format!(
                "mpc.bus defines bus {number} twice"
            )));
        }
        numbers.push(number);
    }
    let resolve = |matrix: &'static str, row: usize, value: f64| {
        bus_number(value)
            .and_then(|b| index.get(&b).copied())
            .ok_or(MatpowerError::UnknownBus {
                matrix,
                row: row + 1,
                bus: value,
            })
    };
    let names: Vec<String> = match &case.bus_name {
        Some(names) => names
            .iter()
            .zip(&numbers)
            .map(|(name, number)| match name.trim() {
                "" => format!("Bus {number}"),
                // Names padded into columns (`Bus 4     HV`) read with one blank.
                name => name.split_whitespace().collect::<Vec<_>>().join(" "),
            })
            .collect(),
        None => numbers.iter().map(|n| format!("Bus {n}")).collect(),
    };
    // A case without base voltages (`case14` has 0 throughout) is per unit
    // all the same; any base keeps its per-unit values, and 1 kV reads as the
    // placeholder it is.
    let kv: Vec<f64> = case
        .bus
        .iter()
        .map(|b| if b[BASE_KV] > 0.0 { b[BASE_KV] } else { 1.0 })
        .collect();
    let no_base = case.bus.iter().filter(|b| !positive(b[BASE_KV])).count();
    if no_base > 0 {
        notes.push(format!(
            "{no_base} bus(es) without a base voltage (baseKV 0) given 1 kV; \
             their per-unit values are kept"
        ));
    }
    let isolated: Vec<bool> = case.bus.iter().map(|b| b[BUS_TYPE] == NONE).collect();

    let gen_bus: Vec<usize> = case
        .gens
        .iter()
        .enumerate()
        .map(|(row, g)| resolve("gen", row, g[GEN_BUS]))
        .collect::<Result<_, _>>()?;
    let gen_online: Vec<bool> = case
        .gens
        .iter()
        .zip(&gen_bus)
        .map(|(g, &at)| g[GEN_STATUS] > 0.0 && !isolated[at])
        .collect();
    // The setpoint of a regulated bus: the last online generator's Vg, as
    // MATPOWER's `V0(gbus) = gen(on, VG)` assigns it.
    let mut vg: Vec<Option<f64>> = vec![None; n];
    let mut vg_conflict = 0usize;
    for (k, g) in case.gens.iter().enumerate() {
        if gen_online[k] {
            let at = gen_bus[k];
            if vg[at].is_some_and(|v| v != g[VG]) {
                vg_conflict += 1;
            }
            vg[at] = Some(g[VG]);
        }
    }
    if vg_conflict > 0 {
        notes.push(format!(
            "{vg_conflict} generator(s) share a bus with another of a different Vg; \
             the bus holds the last one's, as MATPOWER does"
        ));
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Pq,
        Pv,
        Slack,
    }
    let mut kinds: Vec<Kind> = case
        .bus
        .iter()
        .zip(&vg)
        .map(|(b, vg)| match (b[BUS_TYPE], vg) {
            (t, Some(_)) if t == REF => Kind::Slack,
            (t, Some(_)) if t == PV => Kind::Pv,
            _ => Kind::Pq,
        })
        .collect();
    let demoted = case
        .bus
        .iter()
        .zip(&vg)
        .filter(|(b, vg)| (b[BUS_TYPE] == PV || b[BUS_TYPE] == REF) && vg.is_none())
        .count();
    if demoted > 0 {
        notes.push(format!(
            "{demoted} PV or reference bus(es) without an online generator hold no voltage"
        ));
    }
    if !kinds.contains(&Kind::Slack)
        && let Some(first_pv) = kinds.iter().position(|k| *k == Kind::Pv)
    {
        kinds[first_pv] = Kind::Slack;
        notes.push(format!(
            "no reference bus with an online generator; bus {} (the first PV bus) is the reference",
            numbers[first_pv]
        ));
    }
    let unknown_types = case
        .bus
        .iter()
        .filter(|b| ![PQ, PV, REF, NONE].contains(&b[BUS_TYPE]))
        .count();
    if unknown_types > 0 {
        notes.push(format!(
            "{unknown_types} bus(es) of an unknown type read as PQ"
        ));
    }
    let isolated_count = isolated.iter().filter(|&&i| i).count();
    if isolated_count > 0 {
        notes.push(format!(
            "{isolated_count} isolated bus(es) kept, with their equipment disconnected and \
             their branches switched out"
        ));
    }

    // --- Branches: ends, kind, status ---
    let mut parallel: HashMap<(usize, usize), usize> = HashMap::new();
    let mut ends = Vec::with_capacity(case.branch.len());
    for (row, br) in case.branch.iter().enumerate() {
        let from = resolve("branch", row, br[F_BUS])?;
        let to = resolve("branch", row, br[T_BUS])?;
        *parallel.entry((from, to)).or_default() += 1;
        ends.push((from, to));
    }
    let mut seen: HashMap<(usize, usize), usize> = HashMap::new();
    let branches: Vec<Branch> = case
        .branch
        .iter()
        .zip(&ends)
        .enumerate()
        .map(|(row, (br, &(from, to)))| {
            let k = {
                let k = seen.entry((from, to)).or_default();
                *k += 1;
                *k
            };
            let mut name = format!("{} - {}", names[from], names[to]);
            if parallel[&(from, to)] > 1 {
                name.push_str(&format!(" ({k})"));
            }
            Branch {
                row,
                from,
                to,
                // A ratio of 1 is no ratio, as 0 is (RTE's cases write 1 on
                // every line).
                transformer: (br[TAP] != 0.0 && br[TAP] != 1.0)
                    || br[SHIFT] != 0.0
                    || kv[from] != kv[to],
                out: br[BR_STATUS] == 0.0 || isolated[from] || isolated[to],
                key: format!("branch:{}-{}:{k}", numbers[from], numbers[to]),
                name,
            }
        })
        .collect();

    // --- Substations ---
    let mut groups = UnionFind::new(n);
    for b in branches.iter().filter(|b| b.transformer) {
        groups.union(b.from, b.to);
    }
    let by_transformer = (0..n).filter(|&i| groups.find(i) == i).count();
    if options.name_grouping && case.bus_name.is_some() {
        for b in &branches {
            if b.from != b.to && station_name(&names[b.from]) == station_name(&names[b.to]) {
                groups.union(b.from, b.to);
            }
        }
    }
    let group: Vec<usize> = (0..n).map(|i| groups.find(i)).collect();
    let substations = (0..n).filter(|&i| group[i] == i).count();
    if substations < by_transformer {
        notes.push(format!(
            "{n} buses in {substations} substations: grouped by transformer \
             ({by_transformer} substations), then by name where a branch joins buses"
        ));
    } else {
        notes.push(format!(
            "{n} buses in {substations} substations, grouped by transformer"
        ));
    }

    let mut b = Builder::new(seed);

    let buses: Vec<Bus> = (0..n)
        .map(|i| {
            let row = &case.bus[i];
            let limit = |column| Some(col(row, column, 0.0) * kv[i]).filter(|v| *v > 0.0);
            Bus {
                number: numbers[i],
                name: names[i].clone(),
                description: format!("MATPOWER bus {}", numbers[i]),
                kv: kv[i],
                area: row[BUS_AREA] as i64,
                limits: (limit(VMAX), limit(VMIN)),
            }
        })
        .collect();
    let station = |i: usize| {
        if case.bus_name.is_some() {
            station_name(&names[i]).to_string()
        } else {
            format!("Substation {}", numbers[i])
        }
    };
    let layout = Layout::build(&mut b, seed, &buses, &group, station, |area| {
        format!("Area {area}")
    });
    let (node, tnode) = (&layout.node, &layout.tnode);

    let (levels, own_limits) = &layout.own_limits;
    if !own_limits.is_empty() {
        notes.push(format!(
            "{levels} voltage level(s) whose buses differ in Vmax or Vmin: the limits written \
             as VoltageLimits on their {} buses",
            own_limits.len()
        ));
        // Validation checks the state against a bus's own limits.
        let outside = own_limits
            .iter()
            .filter(|&&i| {
                let v = case.bus[i][VM] * kv[i];
                let (high, low) = buses[i].limits;
                high.is_some_and(|high| v > high) || low.is_some_and(|low| v < low)
            })
            .count();
        if outside > 0 {
            notes.push(format!(
                "{outside} of these buses with a Vm outside Vmin to Vmax, \
                 kept as the case gives it"
            ));
        }
    }

    let mut sv = SvState::default();
    for i in 0..n {
        sv.voltage
            .push((tnode[i].clone(), case.bus[i][VM] * kv[i], case.bus[i][VA]));
    }

    // --- Branches ---
    let patl = limit_type(&mut b, "PATL", None);
    let (rate_b, rate_c) = (
        case.branch
            .iter()
            .any(|r| col(r, RATE_B, 0.0) > col(r, RATE_A, 0.0)),
        case.branch
            .iter()
            .any(|r| col(r, RATE_C, 0.0) > col(r, RATE_B, 0.0).max(col(r, RATE_A, 0.0))),
    );
    let tatl_b = rate_b.then(|| limit_type(&mut b, "TATL 1200", Some(1200.0)));
    let tatl_c = rate_c.then(|| limit_type(&mut b, "TATL 60", Some(60.0)));
    if rate_b || rate_c {
        notes.push(
            "rateB and rateC written as temporary limits of 20 and 1 minutes; \
             MATPOWER gives no durations"
                .to_string(),
        );
    }
    let has_flows = case.branch.iter().all(|r| r.len() > QT);
    let mut inside: BTreeMap<usize, usize> = BTreeMap::new();

    let (mut compensators, mut equivalent_branches) = (0usize, 0usize);
    let (mut charged, mut odd_impedance) = (0usize, 0usize);
    // By row: whether terminal 1 is at the to side.
    let mut reversed = Vec::with_capacity(branches.len());
    for br in &branches {
        let row = &case.branch[br.row];
        let (r, x, bch) = (row[BR_R], row[BR_X], row[BR_B]);
        let tap = if row[TAP] == 0.0 { 1.0 } else { row[TAP] };
        // A transformer's end 1 has the highest ratedU, and carries its
        // impedance. That is MATPOWER's to side unless the from side's
        // (tap·baseKV) is higher, when the transformer is built mirrored.
        let mirrored = br.transformer && tap * kv[br.from] > kv[br.to];
        reversed.push(br.transformer && !mirrored);
        let z_base = kv[br.from] * kv[br.from] / base_mva;
        let z = Impedance {
            r: r * z_base,
            x: x * z_base,
            g: 0.0,
            b: bch / z_base,
        };
        let class = if br.transformer {
            "PowerTransformer"
        } else {
            branch_class(&z)
        };
        match class {
            "EquivalentBranch" => equivalent_branches += 1,
            "SeriesCompensator" => compensators += 1,
            _ => {}
        }
        let eq = b.add(class, &br.key, &br.name);
        b.text(
            &eq,
            "IdentifiedObject.description",
            &format!("MATPOWER branch {}", br.row + 1),
        );
        // MATPOWER's from side, then its to side.
        let sides = [(br.from, 1usize), (br.to, 2usize)];
        let mut terminals = Vec::new();
        for (bus, side) in sides {
            let seq = if br.transformer && !mirrored {
                3 - side
            } else {
                side
            };
            let (cn, tn) = if options.breakers {
                let label = numbers[bus].to_string();
                let end = End {
                    key: &br.key,
                    name: &br.name,
                    bus: &label,
                    side,
                    out: br.out,
                    node: &node[bus],
                    tnode: &tnode[bus],
                    vl: layout.vl(bus),
                    bv: layout.bv(bus),
                };
                branch_end(&mut b, &end, &mut sv)
            } else {
                (node[bus].clone(), tnode[bus].clone())
            };
            let connected = options.breakers || !br.out;
            let t = terminal(&mut b, &eq, &br.key, seq, &cn, &tn, connected);
            terminals.push((bus, t));
        }
        b.flag(&eq, "Equipment.inService", !br.out);
        sv.status.push((eq.clone(), !br.out));

        if br.transformer {
            b.link(
                &eq,
                "Equipment.EquipmentContainer",
                layout.substation(br.from),
            );
            // MATPOWER's model is an ideal transformer of ratio tap·e^{jθ} on
            // the from side, then the series impedance and the charging. Built
            // as it is, end 1 is the to side, and end 2's ratedU carries the
            // ratio. Mirrored, end 1 is the from side, the ideal transformer
            // moves to the to side, and the impedance it moves across scales
            // by tap² (the charging by 1/tap²).
            let (e1, e2, u1, u2, scale) = if mirrored {
                (0, 1, kv[br.from], kv[br.to] / tap, tap * tap)
            } else {
                (1, 0, kv[br.to], tap * kv[br.from], 1.0)
            };
            let z_base = u1 * u1 / base_mva;
            if bch > 0.0 {
                charged += 1;
            }
            if !positive(x) || r < 0.0 {
                odd_impedance += 1;
            }
            let of = (br.key.as_str(), br.name.as_str());
            let mut end = |n: usize, at: usize, u: f64| {
                let (bus, t) = &terminals[at];
                transformer_end(&mut b, of, &eq, n, t, layout.bv(*bus), u, STAR)
            };
            let end1 = end(1, e1, u1);
            let end2 = end(2, e2, u2);
            let z = Impedance {
                r: r * scale * z_base,
                x: x * scale * z_base,
                g: 0.0,
                b: bch / scale / z_base,
            };
            end_values(&mut b, &end1, &z);
            end_values(&mut b, &end2, &Impedance::default());
            if row[SHIFT] != 0.0 {
                // On the end the ideal transformer is at: end 2 as built, end 1
                // mirrored.
                let (on, neutral_u, x_on) = if mirrored {
                    (&end1, u1, z.x)
                } else {
                    (&end2, u2, 0.0)
                };
                let (steps, degrees) = fixed_shift(row[SHIFT]);
                phase_changer(
                    &mut b, of, on, neutral_u, x_on, steps, degrees, false, false, &mut sv,
                );
            }
        } else {
            branch_values(
                &mut b,
                &eq,
                (&br.key, &br.name),
                &z,
                0.0,
                layout.bv(br.from),
                layout.area(br.from),
            );
            if group[br.from] == group[br.to] {
                *inside.entry(group[br.from]).or_default() += 1;
            }
        }

        // Limits at both ends, in amperes at each end's base voltage.
        for (k, (bus, t)) in terminals.iter().enumerate() {
            ratings(
                &mut b,
                (&br.key, &br.name),
                k + 1,
                t,
                kv[*bus],
                [
                    (col(row, RATE_A, 0.0), Some(&patl), "PATL"),
                    (col(row, RATE_B, 0.0), tatl_b.as_ref(), "TATL 1200"),
                    (col(row, RATE_C, 0.0), tatl_c.as_ref(), "TATL 60"),
                ],
            );
        }

        if has_flows {
            let on = !br.out;
            let (pf, qf, pt, qt) = (row[PF], row[QF], row[PT], row[QT]);
            let at = |v: f64| if on { v } else { 0.0 };
            // A transformer's terminals were made to side first.
            let (t_from, t_to) = (&terminals[0].1, &terminals[1].1);
            sv.flow.push((t_from.clone(), at(pf), at(qf)));
            sv.flow.push((t_to.clone(), at(pt), at(qt)));
        }
    }
    if compensators > 0 {
        notes.push(format!(
            "{compensators} branch(es) with a negative reactance written as SeriesCompensators"
        ));
    }
    if equivalent_branches > 0 {
        notes.push(format!(
            "{equivalent_branches} branch(es) with a negative resistance written as \
             EquivalentBranches"
        ));
    }
    if charged > 0 {
        notes.push(format!(
            "{charged} transformer(s) with a positive b (MATPOWER's charging) kept as the case \
             gives it, though CGMES expects a transformer's b to be inductive"
        ));
    }
    if odd_impedance > 0 {
        notes.push(format!(
            "{odd_impedance} transformer(s) with a negative resistance or a reactance not above \
             zero kept as the case gives them"
        ));
    }
    for (root, count) in &inside {
        notes.push(format!(
            "{count} line(s) inside substation {}",
            station(*root)
        ));
    }

    // --- Generators ---
    let slack: Vec<bool> = kinds.iter().map(|k| *k == Kind::Slack).collect();
    let mut control: HashMap<usize, String> = HashMap::new();
    for i in (0..n).filter(|&i| kinds[i] != Kind::Pq) {
        let id = voltage_control(
            &mut b,
            &format!("bus:{}:control", numbers[i]),
            &format!("{} voltage", names[i]),
            &layout.busbar_terminal[i],
            vg[i].expect("a regulated bus has an online generator") * kv[i],
        );
        control.insert(i, id);
    }
    let mut raised = 0usize;
    for (k, g) in case.gens.iter().enumerate() {
        let at = gen_bus[k];
        let key = format!("gen:{}", k + 1);
        let fuel = case
            .genfuel
            .as_ref()
            .map(|f| f[k].trim().to_ascii_lowercase());
        let name = format!("{} G{}", names[at], k + 1);
        let unit_class = match fuel.as_deref() {
            Some("hydro") => "HydroGeneratingUnit",
            Some("wind") => "WindGeneratingUnit",
            Some("solar") => "SolarGeneratingUnit",
            Some("nuclear") => "NuclearGeneratingUnit",
            _ => "ThermalGeneratingUnit",
        };
        let (pmax, pmin) = (col(g, PMAX, g[PG].max(0.0)), col(g, PMIN, 0.0));
        let mbase = col(g, MBASE, 0.0);
        // At least the unit's maximum output, which CGMES checks against it.
        let rated = if mbase > 0.0 { mbase } else { base_mva };
        if rated < pmax {
            raised += 1;
        }
        // MATPOWER's slack is one bus: its machines take the whole imbalance.
        let reference = gen_online[k] && slack[at];

        let sm = b.add("SynchronousMachine", &key, &name);
        let machine = Machine {
            unit: unit_class,
            substation: layout.substation(at),
            in_service: g[GEN_STATUS] > 0.0,
            p_range: [pmin.min(pmax), pmax],
            p: g[PG],
            q_range: [g[QMIN], g[QMAX]],
            q: g[QG],
            rated: [rated.max(pmax), kv[at]],
            reference,
        };
        let unit = machine_values(&mut b, &sm, (&key, &name), &machine);
        if let Some(fuel) = &fuel {
            b.text(&unit, "IdentifiedObject.description", fuel);
        }

        b.text(
            &sm,
            "IdentifiedObject.description",
            &format!("MATPOWER gen {}", k + 1),
        );
        b.link(&sm, "Equipment.EquipmentContainer", layout.vl(at));
        b.flag(&sm, "Equipment.inService", g[GEN_STATUS] > 0.0);
        let regulating = gen_online[k] && control.contains_key(&at);
        if let Some(rc) = control.get(&at) {
            b.link(&sm, "RegulatingCondEq.RegulatingControl", rc);
        }
        b.flag(&sm, "RegulatingCondEq.controlEnabled", regulating);
        let t = terminal(&mut b, &sm, &key, 1, &node[at], &tnode[at], gen_online[k]);
        sv.status.push((sm.clone(), gen_online[k]));
        let on = |v: f64| if gen_online[k] { v } else { 0.0 };
        sv.flow.push((t, on(-g[PG]), on(-g[QG])));
    }

    if raised > 0 {
        notes.push(format!(
            "{raised} generator(s) with an mBase below their Pmax rated at Pmax"
        ));
    }

    // --- Loads and shunts ---
    let mut injections = 0usize;
    for i in 0..n {
        let bus = &case.bus[i];
        let on = !isolated[i];
        let vm = bus[VM];
        if bus[PD] != 0.0 || bus[QD] != 0.0 {
            let key = format!("load:{}", numbers[i]);
            injections += usize::from(bus[PD] < 0.0 || bus[QD] < 0.0);
            let name = format!("{} load", names[i]);
            let id = load(&mut b, &key, &name, layout.vl(i), bus[PD], bus[QD]);
            let t = terminal(&mut b, &id, &key, 1, &node[i], &tnode[i], on);
            sv.status.push((id, on));
            sv.flow.push((
                t,
                if on { bus[PD] } else { 0.0 },
                if on { bus[QD] } else { 0.0 },
            ));
        }
        if bus[GS] != 0.0 || bus[BS] != 0.0 {
            let key = format!("shunt:{}", numbers[i]);
            let v2 = kv[i] * kv[i];
            let id = linear_shunt(
                &mut b,
                &key,
                &format!("{} shunt", names[i]),
                layout.vl(i),
                kv[i],
                (bus[GS] / v2, bus[BS] / v2),
                1,
                1,
            );
            let t = terminal(&mut b, &id, &key, 1, &node[i], &tnode[i], on);
            sv.status.push((id.clone(), on));
            sv.sections.push((id, 1));
            // Consumed at the case's voltage: Gs·Vm² and, a capacitor
            // producing, −Bs·Vm².
            let (p, q) = if on {
                (bus[GS] * vm * vm, -bus[BS] * vm * vm)
            } else {
                (0.0, 0.0)
            };
            sv.flow.push((t, p, q));
        }
    }

    if injections > 0 {
        notes.push(format!(
            "{injections} load(s) with a negative P or Q written as EquivalentInjections, \
             as CGMES has no negative loads"
        ));
    }

    // --- Islands and their angle references ---
    let joins = branches.iter().filter(|b| !b.out).map(|b| (b.from, b.to));
    let (extra_slack, unreferenced) = islands(&mut b, &numbers, tnode, joins, &isolated, &slack);
    if extra_slack > 0 {
        notes.push(format!(
            "{extra_slack} reference bus(es) share an island with another; \
             the island's angle reference is its first"
        ));
    }
    if unreferenced > 0 {
        notes.push(format!(
            "{unreferenced} island(s) without a reference bus: no angle reference"
        ));
    }

    // --- SV ---
    let flat = case.bus.iter().all(|b| b[VM] == 1.0 && b[VA] == 0.0);
    if flat {
        notes.push("the SV is a flat start (every Vm 1, every Va 0), not a solved state".into());
    }
    sv.write(&mut b);

    let objects = Objects {
        bus: (0..n)
            .map(|i| vec![node[i].clone(), tnode[i].clone()])
            .collect(),
        gens: (1..=case.gens.len())
            .map(|k| b.id(&format!("gen:{k}")))
            .collect(),
        branch: branches.iter().map(|br| b.id(&br.key)).collect(),
        reversed,
    };
    let mut source = SourceData::of("matpower");
    source
        .values
        .push(("baseMVA".into(), Value::Number(base_mva)));
    for field in &case.unmapped {
        left_out_field(field, &objects, &mut source, &mut notes);
    }
    left_out_columns(case, &objects, &mut source, &mut notes);

    let description = format!("Converted from the MATPOWER case {seed} by cimoxide-import");
    let header = Header::new("matpower", description, options);
    let Finished { files, models } = b
        .finish(stem, &header, &crate::build::PROFILES)
        .map_err(|e| MatpowerError::Unsupported(format!("writing the model: {e}")))?;
    Ok(Converted {
        files,
        notes,
        models,
        source,
    })
}

/// What the case's rows became, by row.
struct Objects {
    /// Its connectivity and its topological node.
    bus: Vec<Vec<String>>,
    gens: Vec<String>,
    branch: Vec<String>,
    /// Whether the branch's terminal 1 is at its to bus.
    reversed: Vec<bool>,
}

const GENCOST: [&str; 4] = ["MODEL", "STARTUP", "SHUTDOWN", "NCOST"];

/// Keeps a field of the case that the conversion does not map: `gencost` by its
/// columns and generators, any other row by row.
fn left_out_field(
    field: &Unmapped,
    objects: &Objects,
    source: &mut SourceData,
    notes: &mut Vec<String>,
) {
    let name = &field.name;
    let record = |k: usize, fields| SourceRecord {
        table: name.clone(),
        key: (k + 1).to_string(),
        fields,
        ..SourceRecord::default()
    };
    let gens = objects.gens.len();
    let records: Vec<SourceRecord> = match &field.data {
        Data::Rows(rows) if name == "gencost" => rows
            .iter()
            .enumerate()
            .map(|(k, row)| {
                let mut fields: Vec<(String, Value)> = GENCOST
                    .iter()
                    .zip(row)
                    .map(|(name, v)| (name.to_string(), Value::Number(*v)))
                    .collect();
                if let Some(cost) = row.get(GENCOST.len()..) {
                    fields.push(("COST".into(), Value::Numbers(cost.to_vec())));
                }
                // A row per generator, or a second one for its reactive power. Any
                // other number of rows does not say whose they are.
                let whole = rows.len() == gens || rows.len() == 2 * gens;
                let mut record = record(k, fields);
                if whole {
                    record.objects.push(objects.gens[k % gens].clone());
                }
                if whole && k >= gens {
                    record.table = "gencost_q".into();
                    record.key = (k - gens + 1).to_string();
                }
                record
            })
            .collect(),
        Data::Rows(rows) => rows
            .iter()
            .enumerate()
            .map(|(k, row)| record(k, vec![("row".into(), Value::Numbers(row.clone()))]))
            .collect(),
        Data::Cells(cells) => cells
            .iter()
            .enumerate()
            .map(|(k, text)| record(k, vec![("row".into(), Value::Text(text.clone()))]))
            .collect(),
        Data::Unread(why) => {
            notes.push(format!(
                "mpc.{name} not converted, and its values not kept: {why}"
            ));
            return;
        }
    };
    if records.is_empty() {
        notes.push(format!("mpc.{name} not converted"));
    }
    source.leave_out(notes, records, |_| format!("mpc.{name} not converted"));
}

/// Keeps the columns that carry data CGMES has no place for, or that the conversion doesn't
/// map, of the rows that give it. The results of an OPF are only noted: they are no data of the
/// grid.
fn left_out_columns(
    case: &MatpowerCase,
    objects: &Objects,
    source: &mut SourceData,
    notes: &mut Vec<String>,
) {
    let record = |table: &str, k: usize, row: &[f64], first: usize, names: &[&str]| SourceRecord {
        table: table.to_string(),
        key: (k + 1).to_string(),
        fields: names
            .iter()
            .zip(row.get(first..).unwrap_or_default())
            .map(|(name, v)| (name.to_string(), Value::Number(*v)))
            .collect(),
        ..SourceRecord::default()
    };
    let given =
        |row: &[f64], first: usize, last: usize| (first..=last).any(|i| col(row, i, 0.0) != 0.0);

    let zones: std::collections::BTreeSet<i64> = case
        .bus
        .iter()
        .filter_map(|row| row.get(ZONE).map(|z| *z as i64))
        .collect();
    if zones.len() > 1 {
        let rows = case.bus.iter().enumerate();
        let records = rows
            .filter(|(_, row)| row.len() > ZONE)
            .map(|(k, row)| SourceRecord {
                objects: objects.bus[k].clone(),
                ..record("bus", k, row, ZONE, &["ZONE"])
            })
            .collect();
        source.leave_out(notes, records, |_| {
            format!("bus ZONE not converted ({} zones)", zones.len())
        });
    }

    let of_rows =
        |what: &'static str| move |n: usize| format!("{what} of {n} row(s) not converted");
    let gen_columns: [(usize, &[&str], &str); 3] = [
        (
            PC1,
            &["PC1", "PC2", "QC1MIN", "QC1MAX", "QC2MIN", "QC2MAX"],
            "gen capability curve (PC1 to QC2MAX)",
        ),
        (
            RAMP_AGC,
            &["RAMP_AGC", "RAMP_10", "RAMP_30", "RAMP_Q"],
            "gen ramp rates (RAMP_AGC to RAMP_Q)",
        ),
        (APF, &["APF"], "gen APF"),
    ];
    for (first, names, what) in gen_columns {
        let rows = case.gens.iter().enumerate();
        let records = rows
            .filter(|(_, row)| given(row, first, first + names.len() - 1))
            .map(|(k, row)| SourceRecord {
                objects: vec![objects.gens[k].clone()],
                ..record("gen", k, row, first, names)
            })
            .collect();
        source.leave_out(notes, records, of_rows(what));
    }
    // A side limits only when it is non-zero and inside ±360 degrees, as MATPOWER reads it.
    let limiting = |a: f64| a != 0.0 && a.abs() < 360.0;
    let rows = case.branch.iter().enumerate();
    let records = rows
        .filter(|(_, row)| limiting(col(row, ANGMIN, 0.0)) || limiting(col(row, ANGMAX, 0.0)))
        .map(|(k, row)| SourceRecord {
            objects: vec![objects.branch[k].clone()],
            reversed: objects.reversed[k],
            ..record("branch", k, row, ANGMIN, &["ANGMIN", "ANGMAX"])
        })
        .collect();
    source.leave_out(
        notes,
        records,
        of_rows("branch angle limits (ANGMIN, ANGMAX)"),
    );

    let results = |table: &[Vec<f64>], first: usize, last: usize| {
        table.iter().filter(|row| given(row, first, last)).count()
    };
    let results = results(&case.bus, LAM_P, MU_VMIN)
        + results(&case.gens, MU_PMAX, MU_QMIN)
        + results(&case.branch, MU_SF, MU_ANGMAX);
    if results > 0 {
        notes.push(of_rows("OPF results (LAM_P to MU_ANGMAX)")(results));
    }
}
