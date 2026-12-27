//! What is at one bus: external grids, machines, loads, shunts.
//!
//! pandapower counts what a generator (`gen`, `sgen`, `ext_grid`) gives as
//! positive, and what anything else takes; CGMES counts what any equipment takes.
//! `scaling` is in the powers here.
//!
//! What holds a voltage has a reactive power only in the results of a load flow, and
//! what balances the grid an active one: SSH and SV have those where the file has
//! them.
//!
//! **Static generators** say what they are only in a free text. Those of a word for
//! sun, wind or a battery are power electronics; the others are synchronous machines
//! that control nothing. One that differs by phase is power electronics too, as the
//! CIM has no machine by phase.

use super::map::Map;
use super::parse::Row;
use crate::grid::{
    BY_PHASE, Machine, UNLIMITED, injection_values, linear_shunt, load, load_response,
    machine_values, parts_by_phase, shunt_sections,
};

/// What a static generator is, by the words in its type.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Sun,
    Wind,
    Water,
    Battery,
    Other,
}

fn source(text: Option<&str>) -> Source {
    let text = text.unwrap_or_default().to_lowercase();
    let of = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if of(&["pv", "photo", "solar"]) {
        Source::Sun
    } else if of(&["wind", "wka", "wea"]) || matches!(text.as_str(), "wp" | "wt") {
        Source::Wind
    } else if of(&["hydro", "wasser", "water"]) {
        Source::Water
    } else if of(&["batter", "bess", "storage"]) {
        Source::Battery
    } else {
        Source::Other
    }
}

/// Whether the unit of a generator of the type `text` says all that it does.
pub(super) fn is_told(text: &str) -> bool {
    source(Some(text)) != Source::Other || text == "wye"
}

/// A generator's powers, as pandapower counts them.
struct Output {
    p: f64,
    q: f64,
    source: Source,
}

impl Map<'_> {
    pub(super) fn injections(&mut self) {
        self.external();
        self.generators();
        self.static_generators();
        self.storages();
        self.loads();
        self.motors();
        self.shunts();
        self.wards();
    }

    /// The node of `row`, and whether it is in service there. Notes one of `what`
    /// without a bus.
    pub(super) fn at_bus(&mut self, row: Row, what: &str) -> Option<(usize, bool)> {
        let Some(bus) = self.bus_of(row, "bus") else {
            self.lose(row, &format!("{what} at a bus that is not there left out"));
            return None;
        };
        Some((bus, row.flag("in_service") != Some(false)))
    }

    /// The equipment of `class` that `row` becomes, with its terminal.
    pub(super) fn at_node(
        &mut self,
        row: Row,
        class: &str,
        bus: usize,
        on: bool,
    ) -> (String, String) {
        let vl = self.place(bus).vl.clone();
        let id = self.equipment(row, class, &vl, on);
        let key = format!("{}:{}", row.table.name, row.index());
        let connected = self.bus_on(bus);
        let t = self.connect(&id, &key, 1, bus, connected);
        (id, t)
    }

    /// What the terminal `t` takes, for the SV.
    pub(super) fn flow(&mut self, t: String, bus: usize, on: bool, (p, q): (f64, f64)) {
        let live = on && self.bus_on(bus);
        self.sv
            .flow
            .push(if live { (t, p, q) } else { (t, 0.0, 0.0) });
    }

    /// The control of the equipment `id` that holds `vm` per unit, on where `on`.
    pub(super) fn regulate(&mut self, id: &str, row: Row, bus: usize, vm: f64, on: bool) {
        let kv = vm * self.kv(bus);
        let control = self.holds(row, bus, kv);
        self.b
            .link(id, "RegulatingCondEq.RegulatingControl", &control);
        self.b.flag(id, "RegulatingCondEq.controlEnabled", on);
    }

    /// Whether `row` sets the angle of its grid, which is noted for it.
    pub(super) fn sets_angle(&mut self, bus: usize, on: bool) {
        if on && self.bus_on(bus) {
            self.references.push(self.root[bus]);
        }
    }

    fn external(&mut self) {
        for row in self.net.table("ext_grid").rows() {
            let Some((bus, on)) = self.at_bus(row, "external grid(s)") else {
                continue;
            };
            let (id, t) = self.at_node(row, "ExternalNetworkInjection", bus, on);
            self.regulate(&id, row, bus, row.or("vm_pu", 1.0), on);
            let result = self.results(row);
            let of = |column: &str| result.and_then(|r| r.num(column)).map(|v| -v);
            let (p, q) = (of("p_mw"), of("q_mvar"));
            let now = (p.unwrap_or(0.0), q.unwrap_or(0.0));
            injection_values(&mut self.b, &id, now, 0.0, on);
            self.grid_fault(row, &id, self.kv(bus));
            self.sets_angle(bus, on);
            if row.or("va_degree", 0.0) != 0.0 {
                self.lose(
                    row,
                    "external grid(s) at another angle than 0, which CGMES has only in the SV",
                );
            }
            if p.is_some() {
                self.flow(t, bus, on, now);
            }
        }
    }

    fn generators(&mut self) {
        for row in self.net.table("gen").rows() {
            let Some((bus, on)) = self.at_bus(row, "generator(s)") else {
                continue;
            };
            let (id, t) = self.at_node(row, "SynchronousMachine", bus, on);
            self.regulate(&id, row, bus, row.or("vm_pu", 1.0), on);
            let result = self.results(row);
            let of = |column: &str| result.and_then(|r| r.num(column));
            let scaling = row.or("scaling", 1.0);
            let slack = row.is("slack");
            let set = row.or("p_mw", 0.0) * scaling;
            // Only one that balances the grid has another power than it is set to.
            let p = of("p_mw").filter(|_| slack).unwrap_or(set);
            let output = Output {
                p,
                q: of("q_mvar").unwrap_or(0.0),
                source: source(row.text("type")),
            };
            self.machine(row, &id, bus, on, &output, slack);
            self.machine_fault(row, &id);
            if slack {
                self.sets_angle(bus, on);
            }
            if result.is_some() {
                self.flow(t, bus, on, (-output.p, -output.q));
            }
        }
    }

    /// The range of the active power of `row`, which has `p` now and may be of
    /// `mva`: what it says, or else from none to its rating.
    fn p_range(row: Row, p: f64, mva: f64) -> [f64; 2] {
        let most = if p < 0.0 { 0.0 } else { p.max(mva) };
        let low = row.num("min_p_mw").unwrap_or(p.min(0.0));
        let high = row.num("max_p_mw").unwrap_or(most);
        [low.min(high), low.max(high)]
    }

    fn q_range(row: Row) -> [f64; 2] {
        let of = |column: &str, or: f64| row.or(column, or).clamp(-UNLIMITED, UNLIMITED);
        let (low, high) = (of("min_q_mvar", -UNLIMITED), of("max_q_mvar", UNLIMITED));
        [low.min(high), low.max(high)]
    }

    /// The rating of `row`, or, where it says none, what it gives or may give.
    fn rating(row: Row, (p, q): (f64, f64)) -> f64 {
        row.positive("sn_mva").unwrap_or_else(|| {
            let of = |column: &str| row.or(column, 0.0).abs();
            let most = of("min_p_mw").max(of("max_p_mw"));
            p.hypot(q).max(most).max(1.0)
        })
    }

    /// The values of the `SynchronousMachine` `id`, with its unit.
    fn machine(
        &mut self,
        row: Row,
        id: &str,
        bus: usize,
        on: bool,
        output: &Output,
        reference: bool,
    ) {
        let unit = match output.source {
            Source::Sun => "SolarGeneratingUnit",
            Source::Wind => "WindGeneratingUnit",
            Source::Water => "HydroGeneratingUnit",
            _ => {
                self.note(
                    "generator(s) written with a ThermalGeneratingUnit, as the file does not say \
                     what drives them",
                );
                "ThermalGeneratingUnit"
            }
        };
        let mva = Self::rating(row, (output.p, output.q));
        let substation = self.place(bus).substation.clone();
        let machine = Machine {
            unit,
            substation: &substation,
            in_service: on,
            p_range: Self::p_range(row, output.p, mva),
            p: output.p,
            q_range: Self::q_range(row),
            q: output.q,
            rated: [mva, self.kv(bus)],
            reference: reference && on,
        };
        let key = format!("{}:{}", row.table.name, row.index());
        machine_values(&mut self.b, id, (&key, &row.name()), &machine);
    }

    fn static_generators(&mut self) {
        for table in ["sgen", "asymmetric_sgen"] {
            for row in self.net.table(table).rows() {
                let Some((bus, on)) = self.at_bus(row, "static generator(s)") else {
                    continue;
                };
                let (p, q) = self.power(row);
                let source = source(row.text("type"));
                let output = Output { p, q, source };
                let unit = match source {
                    Source::Sun => Some("PhotoVoltaicUnit"),
                    Source::Wind => Some("PowerElectronicsWindUnit"),
                    Source::Battery => Some("BatteryUnit"),
                    Source::Water | Source::Other => None,
                };
                let parts = Self::parts(row);
                let unit = unit.or_else(|| {
                    parts?;
                    self.note(
                        "static generator(s) that differ by phase written as photovoltaic: the CIM \
                         has phases of power electronics only, and the file does not say what they \
                         are",
                    );
                    Some("PhotoVoltaicUnit")
                });
                let mut unread = vec!["k", "rx", "lrc_pu", "kappa", "max_ik_ka", "generator_type"];
                let t = if row.text("generator_type") == Some("async") {
                    unread = vec!["k", "kappa", "max_ik_ka"];
                    self.asynchronous(row, bus, on, &output)
                } else if let Some(unit) = unit {
                    self.electronic(row, bus, on, &output, unit)
                } else {
                    let (id, t) = self.at_node(row, "SynchronousMachine", bus, on);
                    self.b.flag(&id, "RegulatingCondEq.controlEnabled", false);
                    self.machine(row, &id, bus, on, &output, false);
                    t
                };
                self.keep(
                    row,
                    &unread,
                    "static generator(s) whose part in a short circuit is left out",
                );
                if let Some(parts) = parts {
                    let taken = parts.map(|(p, q)| (-p, -q));
                    self.by_phase(row, taken, None);
                }
                self.flow(t, bus, on, (-p, -q));
            }
        }
    }

    /// An asynchronous generator. Returns its terminal.
    fn asynchronous(&mut self, row: Row, bus: usize, on: bool, output: &Output) -> String {
        let (id, t) = self.at_node(row, "AsynchronousMachine", bus, on);
        let (p, q, kv) = (output.p, output.q, self.kv(bus));
        let b = &mut self.b;
        b.num(&id, "RotatingMachine.ratedU", kv);
        b.num(&id, "RotatingMachine.ratedS", Self::rating(row, (p, q)));
        b.num(&id, "RotatingMachine.p", -p);
        b.num(&id, "RotatingMachine.q", -q);
        b.value(
            &id,
            "AsynchronousMachine.asynchronousMachineType",
            "AsynchronousMachineKind.generator",
        );
        b.flag(&id, "RegulatingCondEq.controlEnabled", false);
        self.starting(row, &id, None);
        t
    }

    /// The set powers of `row`, of its phases together where it has them.
    fn power(&self, row: Row) -> (f64, f64) {
        let scaling = row.or("scaling", 1.0);
        match Self::phases(row) {
            Some(phases) => {
                let sum = |of: fn(&(f64, f64)) -> f64| phases.iter().map(of).sum();
                (sum(|s| s.0), sum(|s| s.1))
            }
            None => (
                row.or("p_mw", 0.0) * scaling,
                row.or("q_mvar", 0.0) * scaling,
            ),
        }
    }

    /// The set powers of `row` at each phase, of a table that has them.
    fn phases(row: Row) -> Option<[(f64, f64); 3]> {
        if !row.table.name.starts_with("asymmetric") {
            return None;
        }
        let scaling = row.or("scaling", 1.0);
        let of = |column: String| row.or(&column, 0.0) * scaling;
        Some(["a", "b", "c"].map(|f| (of(format!("p_{f}_mw")), of(format!("q_{f}_mvar")))))
    }

    /// [`phases`](Self::phases) that are not alike.
    fn parts(row: Row) -> Option<[(f64, f64); 3]> {
        Self::phases(row).filter(|s| s[0] != s[1] || s[1] != s[2])
    }

    /// Writes what `row` takes at each phase beside what it became.
    fn by_phase(&mut self, row: Row, parts: [(f64, f64); 3], connection: Option<&str>) {
        let of = (row.table.name.clone(), row.index().to_string());
        let id = self.ids[&of].clone();
        let key = format!("{}:{}", of.0, of.1);
        if parts_by_phase(&mut self.b, &key, &row.name(), &id, parts, connection) {
            self.note(BY_PHASE);
            self.by_phase = true;
        } else {
            self.lose(
                row,
                "load(s) that differ by phase and have a negative power, written as an \
                 EquivalentInjection, balanced with their whole power",
            );
        }
    }

    /// A `PowerElectronicsConnection` with a unit of `class`. Returns its terminal.
    fn electronic(
        &mut self,
        row: Row,
        bus: usize,
        on: bool,
        output: &Output,
        class: &str,
    ) -> String {
        let (p, q) = (output.p, output.q);
        let (id, t) = self.at_node(row, "PowerElectronicsConnection", bus, on);
        let (vl, kv) = (self.place(bus).vl.clone(), self.kv(bus));
        let key = format!("{}:{}:unit", row.table.name, row.index());
        let unit = self.part(&key, &row.name(), class, &vl, on);
        let mva = Self::rating(row, (p, q));
        let [mut low, high] = Self::p_range(row, p, mva);
        let b = &mut self.b;
        if class == "BatteryUnit" {
            low = low.min(-high);
            let state = match p {
                p if p > 0.0 => "discharging",
                p if p < 0.0 => "charging",
                _ => "waiting",
            };
            let state = format!("BatteryStateKind.{state}");
            b.value(&unit, "BatteryUnit.batteryState", &state);
        }
        b.num(&unit, "PowerElectronicsUnit.minP", low);
        b.num(&unit, "PowerElectronicsUnit.maxP", high);
        b.link(
            &id,
            "PowerElectronicsConnection.PowerElectronicsUnit",
            &unit,
        );
        let [least, most] = Self::q_range(row);
        for (attr, v) in [
            ("ratedS", mva),
            ("ratedU", kv),
            ("minQ", least),
            ("maxQ", most),
            ("p", -p),
            ("q", -q),
        ] {
            b.num(&id, &format!("PowerElectronicsConnection.{attr}"), v);
        }
        b.flag(&id, "RegulatingCondEq.controlEnabled", false);
        t
    }

    /// Storages, whose powers are those of a load.
    fn storages(&mut self) {
        for row in self.net.table("storage").rows() {
            let Some((bus, on)) = self.at_bus(row, "storage(s)") else {
                continue;
            };
            let (p, q) = self.power(row);
            let output = Output {
                p: -p,
                q: -q,
                source: Source::Battery,
            };
            // Limits of a load too: the other way round for what gives.
            let t = self.electronic(row, bus, on, &output, "BatteryUnit");
            let key = format!("storage:{}:unit", row.index());
            let unit = self.b.id(&key);
            let b = &mut self.b;
            let (low, high) = (row.num("min_p_mw"), row.num("max_p_mw"));
            if let (Some(low), Some(high)) = (low, high) {
                b.set_num(&unit, "PowerElectronicsUnit.minP", -high);
                b.set_num(&unit, "PowerElectronicsUnit.maxP", -low);
            }
            let id = self.ids[&("storage".to_string(), row.index().to_string())].clone();
            let (low, high) = (row.num("min_q_mvar"), row.num("max_q_mvar"));
            if let (Some(low), Some(high)) = (low, high) {
                let b = &mut self.b;
                b.set_num(&id, "PowerElectronicsConnection.minQ", -high);
                b.set_num(&id, "PowerElectronicsConnection.maxQ", -low);
            }
            if let Some(mwh) = row.positive("max_e_mwh") {
                self.b.num(&unit, "BatteryUnit.ratedE", mwh);
                if let Some(part) = row.num("soc_percent") {
                    let stored = mwh * part / 100.0;
                    self.b.num(&unit, "BatteryUnit.storedE", stored);
                }
            }
            self.flow(t, bus, on, (p, q));
        }
    }

    /// A load of `p` and `q`; `part` names one that is not all of `row`.
    fn simple_load(
        &mut self,
        row: Row,
        bus: usize,
        on: bool,
        (p, q): (f64, f64),
    ) -> (String, String) {
        let (table, index) = (row.table.name.clone(), row.index());
        let key = format!("{table}:{index}");
        let vl = self.place(bus).vl.clone();
        let id = load(&mut self.b, &key, &row.name(), &vl, p, q);
        self.b.set_flag(&id, "Equipment.inService", on);
        let text = format!("{} {index}", table.replace('_', " "));
        self.b.text(&id, "IdentifiedObject.description", &text);
        self.sv.status.push((id.clone(), on));
        let connected = self.bus_on(bus);
        let t = self.connect(&id, &key, 1, bus, connected);
        self.ids.insert((table, index.to_string()), id.clone());
        (id, t)
    }

    fn loads(&mut self) {
        let mut responses: Vec<([[f64; 3]; 2], String)> = Vec::new();
        for table in ["load", "asymmetric_load"] {
            for row in self.net.table(table).rows() {
                let Some((bus, on)) = self.at_bus(row, "load(s)") else {
                    continue;
                };
                let (p, q) = self.power(row);
                let (id, t) = self.simple_load(row, bus, on, (p, q));
                // pandapower's star is between each phase and the earth.
                let delta = row.text("type") == Some("delta");
                if let Some(parts) = Self::parts(row) {
                    self.by_phase(row, parts, Some(if delta { "D" } else { "Yn" }));
                } else if delta {
                    self.in_delta(row, &id);
                }
                // The rest of each is constant power.
                let shares = ["p", "q"].map(|of| {
                    let share = |kind: &str| row.or(&format!("const_{kind}_{of}_percent"), 0.0);
                    let (z, i) = (share("z") / 100.0, share("i") / 100.0);
                    [((1.0 - z - i) * 1e9).round() / 1e9, i, z]
                });
                if shares.iter().any(|of| of[0] != 1.0) {
                    if p < 0.0 || q < 0.0 {
                        self.lose(
                            row,
                            "load(s) with a negative power, written as an EquivalentInjection, \
                             which does not follow the voltage as theirs does",
                        );
                    } else {
                        let known = responses.iter().find(|(of, _)| *of == shares);
                        let response = match known {
                            Some((_, id)) => id.clone(),
                            None => {
                                let key = format!("load response:{}", responses.len() + 1);
                                let [p, q] = shares;
                                let id = load_response(&mut self.b, &key, p, q);
                                responses.push((shares, id.clone()));
                                id
                            }
                        };
                        self.b.link(&id, "EnergyConsumer.LoadResponse", &response);
                    }
                }
                let result = self.results(row);
                let of = |column: &str, or: f64| result.map_or(or, |r| r.or(column, or));
                let now = (of("p_mw", p), of("q_mvar", q));
                self.flow(t, bus, on, now);
            }
        }
    }

    /// A load of equal phases, `id`, that is connected in delta: the same in a
    /// balanced grid as in star, and not in another.
    fn in_delta(&mut self, row: Row, id: &str) {
        if self.b.class_of(id) == "EnergyConsumer" {
            let delta = "PhaseShuntConnectionKind.D";
            self.b.value(id, "EnergyConsumer.phaseConnection", delta);
            self.by_phase = true;
        } else {
            self.lose(
                row,
                "load(s) in delta with a negative power, written without that",
            );
        }
    }

    fn motors(&mut self) {
        for row in self.net.table("motor").rows() {
            let Some((bus, on)) = self.at_bus(row, "motor(s)") else {
                continue;
            };
            let (id, t) = self.at_node(row, "AsynchronousMachine", bus, on);
            let mechanical = row.or("pn_mech_mw", 0.0);
            let efficiency = row.positive("efficiency_percent").unwrap_or(100.0) / 100.0;
            let cos = row.positive("cos_phi").unwrap_or(1.0).min(1.0);
            let loading = row.or("loading_percent", 100.0) / 100.0 * row.or("scaling", 1.0);
            let p = mechanical / efficiency * loading;
            let q = p * (1.0 - cos * cos).sqrt() / cos;
            // Those of the machine at its rating, where it says them.
            let cos_rated = row.positive("cos_phi_n").unwrap_or(cos).min(1.0);
            let rated = row
                .positive("efficiency_n_percent")
                .map_or(efficiency, |e| e / 100.0);
            let mva = mechanical / rated / cos_rated;
            let kv = row.positive("vn_kv").unwrap_or(self.kv(bus));
            let b = &mut self.b;
            b.num(&id, "RotatingMachine.ratedU", kv);
            b.num(&id, "RotatingMachine.ratedS", mva);
            b.num(&id, "RotatingMachine.ratedPowerFactor", cos_rated);
            b.num(&id, "RotatingMachine.p", p);
            b.num(&id, "RotatingMachine.q", q);
            b.value(
                &id,
                "AsynchronousMachine.asynchronousMachineType",
                "AsynchronousMachineKind.motor",
            );
            b.flag(&id, "RegulatingCondEq.controlEnabled", false);
            self.starting(row, &id, Some((mechanical, rated)));
            self.flow(t, bus, on, (p, q));
        }
    }

    /// Shunts of equal steps, or of a table of them.
    fn shunts(&mut self) {
        for row in self.net.table("shunt").rows() {
            let Some((bus, on)) = self.at_bus(row, "shunt(s)") else {
                continue;
            };
            let kv = row.positive("vn_kv").unwrap_or(self.kv(bus));
            let given = row.or("step", 1.0);
            let square = kv * kv;
            let y = |r: Row, by: f64| {
                let of = |column: &str| r.or(column, 0.0) * by / square;
                (of("p_mw"), -of("q_mvar"))
            };
            let mut table = None;
            if row.is("step_dependency_table") {
                table = self.shunt_table(row, &y);
                if table.is_none() {
                    self.lose(
                        row,
                        "shunt(s) whose table of steps is not there, or not from step 1 on without \
                         a gap: written as if all their steps were alike",
                    );
                }
            }
            let class = match table {
                Some(_) => "NonlinearShuntCompensator",
                None => "LinearShuntCompensator",
            };
            let (id, t) = self.at_node(row, class, bus, on);
            let key = format!("shunt:{}", row.index());
            if let Some(result) = self.results(row) {
                let now = (result.or("p_mw", 0.0), result.or("q_mvar", 0.0));
                self.flow(t, bus, on, now);
            }
            let whole = given >= 0.0 && given.fract() == 0.0;
            let most = row.or("max_step", 1.0).max(1.0) as i64;
            let sections = if let Some(points) = table {
                let most = points.len() as i64;
                let now = (given.max(0.0).round() as i64).min(most);
                let mut before = (0.0, 0.0);
                for (k, of) in points.into_iter().enumerate() {
                    // The file has what all steps up to one make together, CGMES what
                    // each adds.
                    let b = &mut self.b;
                    let class = "NonlinearShuntCompensatorPoint";
                    let point = b.add(class, &format!("{key}:point{}", k + 1), "");
                    b.link(&point, &format!("{class}.NonlinearShuntCompensator"), &id);
                    b.int(&point, &format!("{class}.sectionNumber"), k as i64 + 1);
                    b.num(&point, &format!("{class}.g"), of.0 - before.0);
                    b.num(&point, &format!("{class}.b"), of.1 - before.1);
                    before = of;
                }
                shunt_sections(&mut self.b, &id, kv, most, now);
                now
            } else {
                // Steps that are no number of sections make one of what they are now.
                let by = if whole { 1.0 } else { given };
                let now = if whole { given as i64 } else { 1 };
                if !whole {
                    self.lose(row, "shunt(s) at a part of a step, written as one step");
                }
                let (g, y) = y(row, by);
                let b = &mut self.b;
                b.num(&id, "LinearShuntCompensator.gPerSection", g);
                b.num(&id, "LinearShuntCompensator.bPerSection", y);
                shunt_sections(b, &id, kv, most.max(now), now);
                now
            };
            self.sv.sections.push((id, sections));
        }
    }

    /// The admittances of the steps 1, 2 and so on of the shunt `row`.
    fn shunt_table(
        &self,
        row: Row,
        y: &impl Fn(Row, f64) -> (f64, f64),
    ) -> Option<Vec<(f64, f64)>> {
        let id = row.refer("id_characteristic_table")?;
        let table = self.net.table("shunt_characteristic_table");
        let mut points: Vec<(i64, (f64, f64))> = table
            .rows()
            .filter(|r| r.refer("id_characteristic").as_ref() == Some(&id))
            .filter_map(|r| Some((r.num("step")?.round() as i64, y(r, 1.0))))
            .collect();
        points.sort_by_key(|(step, _)| *step);
        if points.first().is_some_and(|p| *p == (0, (0.0, 0.0))) {
            points.remove(0);
        }
        let now = row.or("step", 1.0);
        let full = points.iter().zip(1..).all(|((step, _), k)| *step == k);
        let there = (0.0..=points.len() as f64).contains(&now);
        (full && there && !points.is_empty()).then(|| points.into_iter().map(|(_, y)| y).collect())
    }

    /// A shunt of `y` siemens that is the part `part` of `row`.
    pub(super) fn shunt_beside(
        &mut self,
        row: Row,
        part: &str,
        bus: usize,
        y: (f64, f64),
        on: bool,
    ) {
        let key = format!("{}:{}:{part}", row.table.name, row.index());
        let name = format!("{} {part}", row.name());
        let (vl, kv) = (self.place(bus).vl.clone(), self.kv(bus));
        let id = linear_shunt(&mut self.b, &key, &name, &vl, kv, y, 1, 1);
        self.b.set_flag(&id, "Equipment.inService", on);
        let connected = self.bus_on(bus);
        let t = self.connect(&id, &key, 1, bus, connected);
        if let Some(&(kv, _)) = self.volts.get(&self.root[bus]) {
            self.flow(t, bus, on, (y.0 * kv * kv, -y.1 * kv * kv));
        }
        self.sv.status.push((id.clone(), on));
        self.sv.sections.push((id, 1));
    }

    /// Ward equivalents: a load, a shunt, and in an extended one a source behind
    /// an impedance, which holds its voltage and gives no active power.
    fn wards(&mut self) {
        for table in ["ward", "xward"] {
            for row in self.net.table(table).rows() {
                let Some((bus, on)) = self.at_bus(row, "ward equivalent(s)") else {
                    continue;
                };
                let set = (row.or("ps_mw", 0.0), row.or("qs_mvar", 0.0));
                let (_, t) = self.simple_load(row, bus, on, set);
                self.flow(t, bus, on, set);
                let square = self.kv(bus).powi(2);
                let y = (
                    row.or("pz_mw", 0.0) / square,
                    -row.or("qz_mvar", 0.0) / square,
                );
                if y != (0.0, 0.0) {
                    self.shunt_beside(row, "shunt", bus, y, on);
                }
                if table == "xward" {
                    self.source_behind(row, bus, on, row.or("vm_pu", 1.0), "SynchronousMachine");
                }
            }
        }
    }

    /// The resistance and reactance, in ohms, of the `SeriesCompensator` `id`.
    pub(super) fn series_values(&mut self, id: &str, bv: &str, (r, x): (f64, f64)) {
        let b = &mut self.b;
        b.link(id, "ConductingEquipment.BaseVoltage", bv);
        b.num(id, "SeriesCompensator.r", r);
        b.num(id, "SeriesCompensator.x", x);
        b.flag(id, "SeriesCompensator.varistorPresent", false);
    }

    /// The source of an extended ward equivalent, as a condenser, or a synchronous
    /// compensator, behind the impedance of `row`, where it holds `vm` per unit.
    /// `class` is what becomes of it. Returns it.
    pub(super) fn source_behind(
        &mut self,
        row: Row,
        bus: usize,
        on: bool,
        vm: f64,
        class: &str,
    ) -> String {
        let key = format!("{}:{}", row.table.name, row.index());
        let name = row.name();
        let place = self.place(bus).clone();
        let inner = self.inner(&format!("{key}:source"), &format!("{name} source"), bus);
        let branch = format!("{key}:impedance");
        let of = format!("{name} impedance");
        let id = self.part(&branch, &of, "SeriesCompensator", &place.vl, on);
        let (r, mut x) = (row.or("r_ohm", 0.0), row.or("x_ohm", 0.0));
        if r == 0.0 && x == 0.0 {
            x = Self::least_x(self.kv(bus));
        }
        self.series_values(&id, &place.bv, (r, x));
        self.unsaid += 1;
        let connected = self.bus_on(bus);
        self.connect(&id, &branch, 1, bus, connected);
        self.connect(&id, &branch, 2, inner, connected);

        let source = format!("{key}:condenser");
        let of = format!("{name} source");
        let id = self.part(&source, &of, class, &place.vl, on);
        let t = self.connect(&id, &source, 1, inner, connected);
        self.regulate(&id, row, inner, vm, on);
        let kv = self.kv(bus);
        // The results have the voltage inside, and what all of it takes.
        let result = self.results(row);
        let volts = result.and_then(|r| r.positive("vm_internal_pu"));
        let mut q = 0.0;
        if let Some((vm, result)) = volts.zip(result) {
            let angle = result.or("va_internal_degree", 0.0);
            self.volts.insert(self.root[inner], (vm * kv, angle));
            if let Some(&(outer, degrees)) = self.volts.get(&self.root[bus]) {
                q = given(vm * kv, angle, outer, degrees, (r, x));
            }
        }
        if class == "SynchronousMachine" {
            let machine = Machine {
                unit: "ThermalGeneratingUnit",
                substation: &place.substation,
                in_service: on,
                p_range: [0.0, 0.0],
                p: 0.0,
                q_range: [-UNLIMITED, UNLIMITED],
                q,
                rated: [1.0f64.max(q.abs()), kv],
                reference: false,
            };
            machine_values(&mut self.b, &id, (&source, &of), &machine);
        } else {
            self.electronic_values(&id, kv, -q);
        }
        if on && connected {
            self.joins(bus, inner, 0);
        }
        if result.is_some() {
            self.flow(t, bus, on, (0.0, -q));
        }
        id
    }
}

/// The reactive power that a source of `u` kV and `a` degrees gives into `r` and `x`
/// ohms, at whose other end are `v` kV and `b` degrees.
fn given(u: f64, a: f64, v: f64, b: f64, (r, x): (f64, f64)) -> f64 {
    let (sin, cos) = (a - b).to_radians().sin_cos();
    // S = U (U - V)* / Z*, with U at the angle 0.
    let (re, im) = (u * (u - v * cos), -u * v * sin);
    (im * r + re * x) / (r * r + x * x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_static_generator_is() {
        assert_eq!(source(Some("PV")), Source::Sun);
        assert_eq!(source(Some("WP")), Source::Wind);
        assert_eq!(source(Some("Wind turbine")), Source::Wind);
        assert_eq!(source(Some("Battery")), Source::Battery);
        assert_eq!(source(Some("CHP diesel")), Source::Other);
        assert_eq!(source(None), Source::Other);
    }

    #[test]
    fn a_source_gives_reactive_power_towards_the_lower_voltage() {
        let q = given(11.0, 0.0, 10.0, 0.0, (0.0, 2.0));
        assert!((q - 5.5).abs() < 1e-12, "{q}");
        assert_eq!(given(10.0, 5.0, 10.0, 5.0, (1.0, 1.0)), 0.0);
    }
}
