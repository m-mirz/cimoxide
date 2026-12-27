//! Direct current: links (`dcline`), and grids of DC buses, lines and voltage
//! source converters (`bus_dc`, `line_dc`, `vsc`, `vsc_stacked`).
//!
//! **A link** is only two powers in pandapower, with a share and an amount lost
//! between them, and it has no DC voltage. CGMES has two converters with a line
//! between: the voltage taken for it is the nominal one of its first bus, the line
//! has next to no resistance, and all that is lost is so in the inverter. The rectifier
//! holds the power and the inverter the DC voltage.
//!
//! **In a grid** a converter's power is what it takes from its DC bus, and CGMES's
//! what it takes from the AC grid: the losses are between. Those of its resistances
//! go with the square of the current, and its reactance, behind the bus whose
//! voltage or reactive power it holds, has no place.
//!
//! DC voltages are against the ground, where a converter has its other pole. A
//! stacked converter is two of those, one for each pole of the grid; pandapower
//! counts the voltage of the negative one as positive.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::map::Map;
use super::parse::Row;
use crate::dc::{self, Operation};
use crate::grid::{UnionFind, capability_curve};

/// The least resistance of a DC line, ohms: CGMES has none without.
const LEAST_OHMS: f64 = 1e-6;

/// A converter of a DC grid: a row of `vsc`, or half of one of `vsc_stacked`.
struct Converter<'a> {
    row: Row<'a>,
    /// Its AC and its DC bus, by their places.
    bus: usize,
    dc: usize,
    on: bool,
    /// Whether it is at the negative pole.
    negative: bool,
    /// How many of these its row is.
    parts: f64,
}

/// Where a converter of a grid works.
struct Work {
    state: Operation,
    /// What it loses with the square of the DC current, ohms.
    ohms: f64,
    /// Whether the results say so.
    solved: bool,
}

/// What a converter holds of the reactive power or the voltage at its AC bus.
#[derive(Clone, Copy)]
struct Holds {
    /// kV, where it holds the voltage.
    kv: Option<f64>,
    /// Mvar that it gives, at least and at most.
    range: Option<[f64; 2]>,
}

impl<'a> Map<'a> {
    pub(super) fn direct_current(&mut self) {
        for row in self.net.table("dcline").rows() {
            self.link(row);
        }
        self.dc_grids();
    }

    fn link(&mut self, row: Row) {
        let Some(ends) = self.ends(row, ["from_bus", "to_bus"], "dcline", "DC link(s)") else {
            return;
        };
        let (name, key) = (row.name(), format!("dcline:{}", row.index()));
        let on = row.flag("in_service") != Some(false);
        let power = row.or("p_mw", 0.0);
        // The place of the rectifier and of the inverter.
        let order = if power > 0.0 { [0, 1] } else { [1, 0] };
        let power = power.abs();
        let (share, fixed) = (row.or("loss_percent", 0.0) / 100.0, row.or("loss_mw", 0.0));
        let kv = self.kv(ends[0]);
        self.note(
            "DC link(s) without a DC voltage in the file, given the nominal one of their first bus",
        );

        let line = self.b.add("DCLine", &format!("{key}:line"), &name);
        self.b.link(&line, "DCLine.Region", &self.region);
        let mut units = Vec::new();
        for (k, &end) in ends.iter().enumerate() {
            let substation = self.place(end).substation.clone();
            let (key, name) = (format!("{key}:{}", k + 1), format!("{name} {}", k + 1));
            let b = &mut self.b;
            let of = (format!("{key}:unit"), format!("{name} unit"));
            let unit = dc::unit(b, (&of.0, &of.1), &substation, false);
            let node = dc::node(b, &format!("{key}:dc"), &format!("{name} DC"), &unit);
            units.push((unit, node));
        }
        let segment = dc::segment(&mut self.b, (&key, &name), &line, LEAST_OHMS, kv, on);
        let of = ("dcline".to_string(), row.index().to_string());
        self.ids.insert(of, segment.clone());
        for (k, (_, node)) in units.iter().enumerate() {
            let of = (segment.as_str(), name.as_str());
            dc::terminal(&mut self.b, "DCTerminal", (&key, k + 1), of, node, on);
        }

        let result = self.results(row);
        for (place, k) in order.into_iter().enumerate() {
            let side = ["from", "to"][k];
            let of = |first: &str, unit: &str| row.num(&format!("{first}_{side}_{unit}"));
            let inverts = place == 1;
            let lost = if inverts { power * share + fixed } else { 0.0 };
            let p = if inverts { lost - power } else { power };
            let q = result.and_then(|r| r.num(&format!("q_{side}_mvar")));
            let bus = ends[k];
            let most = row.positive("max_p_mw");
            let range = of("min_q", "mvar").zip(of("max_q", "mvar"));
            let state = Operation {
                p,
                q: q.unwrap_or(0.0),
                rated: kv,
                volts: kv,
                amps: power / kv * 1e3,
                ac_volts: self.volts_at(bus),
                base: most.unwrap_or(power).max(1.0),
                idle_loss: if inverts { fixed } else { 0.0 },
                loss: lost,
            };
            let part = (
                format!("{key}:{}", k + 1),
                format!("{name} converter {}", k + 1),
            );
            let (unit, node) = &units[k];
            let vm = of("vm", "pu").unwrap_or(1.0);
            let holds = Holds {
                kv: Some(vm * self.kv(bus)),
                range: range.map(|(low, high)| [low, high]),
            };
            let active = if inverts { "udc" } else { "pPcc" };
            let id = self.converter((&part.0, &part.1), bus, (unit, node, kv), on, false);
            self.converter_state(&id, &part, bus, &state, (active, holds), on, q.is_some());
            if inverts && share > 0.0 {
                // A share of the power is so much for each ampere.
                let each = share * kv / 1e3;
                self.b.num(&id, "ACDCConverter.switchingLoss", each);
            }
            if let Some(most) = most {
                self.b.num(&id, "ACDCConverter.maxP", most);
                self.b.num(&id, "ACDCConverter.minP", -most);
            }
        }
        if on && !self.volts.is_empty() {
            let of = (format!("{key}:island"), name);
            let tops = units.iter().map(|(_, node)| &node[1]);
            dc::island(&mut self.b, (&of.0, &of.1), tops);
        }
    }

    // --- Grids ---

    /// The converters of `vsc` and `vsc_stacked`, with their DC bus by its place in
    /// `at`.
    fn converters(&mut self, at: &HashMap<&str, usize>) -> Vec<Converter<'a>> {
        let mut found = Vec::new();
        let net = self.net;
        for (table, columns) in [
            ("vsc", &["bus_dc"][..]),
            ("vsc_stacked", &["bus_dc_plus", "bus_dc_minus"]),
        ] {
            for row in net.table(table).rows() {
                let dc = |c: &&str| at.get(row.refer(c)?.as_str()).copied();
                let dc: Option<Vec<usize>> = columns.iter().map(dc).collect();
                let mode = row.text("control_mode_dc").unwrap_or("p_mw");
                let (Some(dc), Some(bus)) = (dc, self.bus_of(row, "bus")) else {
                    self.lose(row, "converter(s) at a bus that is not there left out");
                    continue;
                };
                if !["p_mw", "vm_pu"].contains(&mode) {
                    self.lose(
                        row,
                        "converter(s) that hold a difference of DC voltages left out",
                    );
                    continue;
                }
                let parts = dc.len() as f64;
                for (k, dc) in dc.into_iter().enumerate() {
                    found.push(Converter {
                        row,
                        bus,
                        dc,
                        on: row.flag("in_service") != Some(false),
                        negative: k == 1,
                        parts,
                    });
                }
            }
        }
        found
    }

    fn dc_grids(&mut self) {
        let net = self.net;
        let buses: Vec<Row> = net.table("bus_dc").rows().collect();
        if buses.is_empty() {
            return;
        }
        let at: HashMap<&str, usize> = (buses.iter().enumerate())
            .map(|(i, row)| (row.index(), i))
            .collect();
        let live: Vec<bool> = (buses.iter())
            .map(|row| row.flag("in_service") != Some(false))
            .collect();
        let kv: Vec<f64> = (buses.iter())
            .map(|row| row.positive("vn_kv").unwrap_or(1.0))
            .collect();
        let mut converters = self.converters(&at);

        let mut lines: Vec<(Row, [usize; 2])> = Vec::new();
        for row in net.table("line_dc").rows() {
            let end = |c: &str| at.get(row.refer(c)?.as_str()).copied();
            match (end("from_bus_dc"), end("to_bus_dc")) {
                (Some(a), Some(b)) => lines.push((row, [a, b])),
                _ => self.lose(row, "DC line(s) at a bus that is not there left out"),
            }
        }
        // What only takes or gives power at a DC bus has no class.
        for (table, text) in [
            (
                "load_dc",
                "load(s) at a DC bus left out, so that the converters there have other flows",
            ),
            (
                "source_dc",
                "source(s) at a DC bus left out, so that nothing holds the voltage there",
            ),
        ] {
            self.note_of(net.table(table).len(), text);
        }

        let mut grids = UnionFind::new(buses.len());
        for (_, [a, b]) in &lines {
            grids.union(*a, *b);
        }
        let grid: Vec<usize> = (0..buses.len()).map(|i| grids.find(i)).collect();
        // A grid of a stacked converter's negative pole is that for the others at it.
        let negative: HashSet<usize> = (converters.iter())
            .filter(|c| c.negative)
            .map(|c| grid[c.dc])
            .collect();
        for c in &mut converters {
            c.negative = negative.contains(&grid[c.dc]);
        }

        // A node is with the converter at it, or else on the line.
        let mut container: Vec<Option<String>> = vec![None; buses.len()];
        let mut units: Vec<String> = Vec::new();
        let mut known: HashMap<String, String> = HashMap::new();
        for c in &converters {
            let key = format!("{}:{}:unit", c.row.table.name, c.row.index());
            if !known.contains_key(&key) {
                let substation = self.place(c.bus).substation.clone();
                let name = format!("{} unit", c.row.name());
                let unit = dc::unit(&mut self.b, (&key, &name), &substation, false);
                if c.parts > 1.0 {
                    let mode = "DCConverterOperatingModeKind.bipolar";
                    self.b
                        .set_value(&unit, "DCConverterUnit.operationMode", mode);
                }
                known.insert(key.clone(), unit);
            }
            let unit = &known[&key];
            container[c.dc].get_or_insert_with(|| unit.clone());
            units.push(unit.clone());
        }
        let mut line_of: BTreeMap<usize, String> = BTreeMap::new();
        for &g in &grid {
            line_of.entry(g).or_insert_with(|| {
                let (key, name) = (buses[g].index(), buses[g].name());
                let (key, name) = (format!("bus_dc:{key}:grid"), format!("DC grid {name}"));
                let id = self.b.add("DCLine", &key, &name);
                self.b.link(&id, "DCLine.Region", &self.region);
                id
            });
        }

        let mut nodes: Vec<[String; 2]> = Vec::new();
        let mut islands: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for (i, row) in buses.iter().enumerate() {
            let own = container[i].as_ref().unwrap_or(&line_of[&grid[i]]);
            let key = format!("bus_dc:{}", row.index());
            let node = dc::node(&mut self.b, &key, &row.name(), own);
            let of = ("bus_dc".to_string(), row.index().to_string());
            self.ids.insert(of, node[0].clone());
            if live[i] {
                islands.entry(grid[i]).or_default().push(node[1].clone());
            }
            nodes.push(node);
        }

        for (row, ends) in lines {
            let (key, name) = (format!("line_dc:{}", row.index()), row.name());
            let on = row.flag("in_service") != Some(false);
            let n = row.or("parallel", 1.0).max(1.0);
            let ohms = row.or("r_ohm_per_km", 0.0) * row.or("length_km", 0.0) / n;
            let own = &line_of[&grid[ends[0]]];
            let id = dc::segment(
                &mut self.b,
                (&key, &name),
                own,
                ohms.max(LEAST_OHMS),
                kv[ends[0]],
                on,
            );
            for (k, end) in ends.into_iter().enumerate() {
                let of = (id.as_str(), name.as_str());
                let on = on && live[end];
                dc::terminal(
                    &mut self.b,
                    "DCTerminal",
                    (&key, k + 1),
                    of,
                    &nodes[end],
                    on,
                );
            }
            self.ids
                .insert(("line_dc".to_string(), row.index().to_string()), id);
            self.keep(
                row,
                &["g_us_per_km"],
                "conductance(s) of a DC line to the ground left out",
            );
        }

        let states = self.operations(&converters, &grid, &kv);
        for ((c, unit), work) in converters.iter().zip(&units).zip(states) {
            let row = c.row;
            let mut key = format!("{}:{}", row.table.name, row.index());
            let mut name = row.name();
            // The place in its row, not the pole that its grid makes of it.
            let second =
                c.parts > 1.0 && row.refer("bus_dc_minus").as_deref() == Some(buses[c.dc].index());
            if second {
                (key, name) = (format!("{key}:minus"), format!("{name} minus"));
            }
            let on = c.on && live[c.dc];
            let at = (unit.as_str(), &nodes[c.dc], kv[c.dc]);
            let id = self.converter((&key, &name), c.bus, at, on, c.negative);
            if !second {
                let of = (row.table.name.clone(), row.index().to_string());
                self.ids.insert(of, id.clone());
            }
            let mode = row.text("control_mode_ac").unwrap_or("vm_pu");
            let value = row.or("control_value_ac", 1.0);
            let controlled = row.flag("controllable") != Some(false);
            let holds = Holds {
                kv: (mode != "q_mvar" && controlled).then(|| value * self.kv(c.bus)),
                range: None,
            };
            let volts = row.text("control_mode_dc") == Some("vm_pu") && controlled;
            if mode == "slack" && controlled {
                self.sets_angle(c.bus, on);
                self.keep(
                    row,
                    &["control_mode_ac"],
                    "converter(s) that set the angle of their AC grid: written as holding its \
                     voltage, and their power",
                );
            }
            if !controlled {
                self.keep(
                    row,
                    &[
                        "controllable",
                        "control_mode_ac",
                        "control_value_ac",
                        "control_mode_dc",
                        "control_value_dc",
                    ],
                    "converter(s) without a control, written as holding the power they have now",
                );
            }
            self.keep(
                row,
                &["x_ohm"],
                "converter(s) whose reactance is left out: what they hold is beyond it",
            );
            let active = if volts && mode != "slack" {
                "udc"
            } else {
                "pPcc"
            };
            let part = (key, name);
            self.converter_state(
                &id,
                &part,
                c.bus,
                &work.state,
                (active, holds),
                on,
                work.solved,
            );
            if work.ohms > 0.0 {
                self.b.num(&id, "ACDCConverter.resistiveLoss", work.ohms);
            }
        }
        if !self.volts.is_empty() {
            for (g, tops) in islands {
                let key = format!("bus_dc:{}:island", buses[g].index());
                let name = format!("DC grid {}", buses[g].name());
                dc::island(&mut self.b, (&key, &name), &tops);
            }
        }
    }

    /// Where each converter works: as in the results, or else as what it holds. One
    /// that holds the DC voltage then takes what the others of its grid leave.
    fn operations(&mut self, all: &[Converter], grid: &[usize], kv: &[f64]) -> Vec<Work> {
        let holds = |c: &Converter| c.row.text("control_mode_dc") == Some("vm_pu");
        let set = |c: &Converter| c.row.or("control_value_dc", 0.0);
        let mut works = Vec::new();
        for c in all {
            let row = c.row;
            let result = self.converter_results(row).filter(|_| c.on);
            let of = |column: &str| result.and_then(|r| r.num(column));
            let sum = match c.parts > 1.0 {
                true => of("p_dc_mw_p").zip(of("p_dc_mw_m")).map(|(a, b)| a + b),
                false => of("p_dc_mw"),
            };
            let solved = sum.zip(of("p_mw")).zip(of("q_mvar"));
            let dc_bus = (self.net.table("bus_dc").rows().nth(c.dc)).and_then(|r| self.results(r));
            let vm = dc_bus
                .filter(|_| solved.is_some())
                .and_then(|r| r.positive("vm_pu"));
            let vm = vm.unwrap_or(if holds(c) { set(c) } else { 1.0 });
            let volts = vm.abs() * kv[c.dc];

            let taken = match solved {
                Some(((dc, _), _)) => dc / c.parts,
                None if !c.on => 0.0,
                None if !holds(c) => set(c),
                None => {
                    self.note(
                        "converter(s) that balance their DC grid, with the power the others \
                         leave, without the lines' losses",
                    );
                    let others =
                        (all.iter()).filter(|o| grid[o.dc] == grid[c.dc] && o.on && !holds(o));
                    -others.map(set).sum::<f64>()
                }
            };
            let ac = self.volts_at(c.bus);
            let ka = taken / volts;
            // The resistance of the AC side, as if it had the DC side's current.
            let ohms = row.or("r_dc_ohm", 0.0) + row.or("r_ohm", 0.0) * (volts / ac).powi(2);
            let mut ohms = ohms / c.parts;
            let loss = match solved {
                Some(((dc, p), _)) => ((dc + p) / c.parts).max(0.0),
                None => row.or("pl_dc_mw", 0.0) * vm * vm + ohms * ka * ka,
            };
            if ohms * ka * ka > loss {
                ohms = 0.0;
            }
            let fixed = row.text("control_mode_ac") == Some("q_mvar");
            let q = match solved {
                Some((_, q)) => q / c.parts,
                None if fixed => row.or("control_value_ac", 0.0),
                None => 0.0,
            };
            let p = loss - taken;
            works.push(Work {
                state: Operation {
                    p,
                    q,
                    rated: kv[c.dc],
                    volts,
                    amps: ka.abs() * 1e3,
                    ac_volts: ac,
                    base: p.hypot(q).max(1.0),
                    idle_loss: loss - ohms * ka * ka,
                    loss,
                },
                ohms,
                solved: solved.is_some(),
            });
        }
        works
    }

    /// The results of a converter. pandapower counts a stacked one's among all
    /// converters, so that they have another index than it where there are others,
    /// but the same order.
    fn converter_results(&self, row: Row) -> Option<Row<'a>> {
        if row.table.name != "vsc_stacked" {
            return self.results(row);
        }
        let results = self.net.table("res_vsc_stacked");
        let same = self.net.converged && results.len() == row.table.len();
        results.rows().nth(row.at).filter(|_| same)
    }

    // --- What both have ---

    /// kV at `bus`: the results', or the nominal.
    fn volts_at(&self, bus: usize) -> f64 {
        let known = self.volts.get(&self.root[bus]);
        known.map_or(self.kv(bus), |(v, _)| *v)
    }

    /// A `VsConverter` in a unit, between `bus` and a DC node, with its other pole at
    /// a ground of its own.
    fn converter(
        &mut self,
        (key, name): (&str, &str),
        bus: usize,
        (unit, node, kv): (&str, &[String; 2], f64),
        on: bool,
        negative: bool,
    ) -> String {
        let id = self.part(key, name, "VsConverter", unit, on);
        let connected = self.bus_on(bus);
        self.connect(&id, key, 1, bus, connected);
        let b = &mut self.b;
        let of = (format!("{key}:ground"), format!("{name} ground"));
        let ground = dc::grounded_node(b, (&of.0, &of.1), unit, kv, on);
        let at = if negative {
            [&ground, node]
        } else {
            [node, &ground]
        };
        for (k, pole) in ["positive", "negative"].into_iter().enumerate() {
            let class = "ACDCConverterDCTerminal";
            let t = dc::terminal(b, class, (key, k + 2), (&id, name), at[k], on);
            dc::polarity(b, &t, pole);
        }
        id
    }

    /// Where a converter works, and what it holds. Its reactive power goes to the SV
    /// if that is `known`.
    #[allow(clippy::too_many_arguments)]
    fn converter_state(
        &mut self,
        id: &str,
        (key, name): &(String, String),
        bus: usize,
        of: &Operation,
        (active, holds): (&str, Holds),
        on: bool,
        known: bool,
    ) {
        let live = on && self.bus_on(bus);
        let b = &mut self.b;
        dc::converter_values(b, id, of, live);
        let reactive = ["reactivePcc", "voltagePcc"][usize::from(holds.kv.is_some())];
        dc::source_values(b, id, of, active, reactive);
        if let Some(kv) = holds.kv {
            b.num(id, "VsConverter.targetUpcc", kv);
        }
        if let Some([low, high]) = holds.range.filter(|[low, high]| low < high) {
            let points = [-of.base, of.base].map(|p| [p, low, high]);
            let of = (format!("{key}:capability"), format!("{name} capability"));
            let curve = capability_curve(b, "VsCapabilityCurve", &of.0, &of.1, points);
            b.link(id, "VsConverter.CapabilityCurve", &curve);
        }
        if known {
            let t = b.id(&format!("{key}:t1"));
            self.flow(t, bus, on, (of.p, of.q));
        }
    }
}
