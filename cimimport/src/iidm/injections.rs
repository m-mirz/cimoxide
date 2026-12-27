//! What is at one node: machines, batteries, loads and compensators, and the
//! controls and control areas.
//!
//! IIDM has the set points of machines as what they give (`targetP`), and the
//! flows at all terminals (`p`, `q`) as what goes in, as CGMES has both.

use std::collections::HashMap;

use super::branches::terminal_of;
use super::extensions::MachineAt;
use super::map::{End, Hold, Item, Map, describe, key_of, name_of, named};
use super::parse::Element;
use crate::grid::{
    self, Machine, UNLIMITED, capability_curve, linear_shunt, load_response, machine_values,
    positive, shunt_sections,
};

/// The least of a compensator's two ratings, siemens: CGMES has them in ohms,
/// where nothing is without end.
const LEAST_SUSCEPTANCE: f64 = 1e-9;

/// What an element says about its regulation, whatever the version calls it.
pub(super) struct Regulation {
    pub mode: String,
    pub on: bool,
    pub target: Option<f64>,
    pub deadband: Option<f64>,
    pub slope: Option<f64>,
    /// The terminal it looks at, if another than its own.
    pub at: Option<(String, usize)>,
}

/// The active and the reactive power of a load that are fixed and that vary, of
/// a `detail`.
fn parts(x: &Element) -> [[f64; 2]; 2] {
    [("fixed", "subLoad1"), ("variable", "subLoad2")].map(|(new, old)| {
        ["ActivePower", "ReactivePower"].map(|power| {
            let names = [new, old].map(|part| format!("{part}{power}"));
            x.first_num(&names.each_ref().map(String::as_str))
                .unwrap_or(0.0)
        })
    })
}

impl Regulation {
    pub fn of(e: &Element) -> Self {
        let local = e.first_num(&[
            "localTargetV",
            "targetV",
            "voltageSetpoint",
            "voltageSetPoint",
        ]);
        let reactive = e.first_num(&["reactivePowerSetpoint", "reactivePowerSetPoint"]);
        // From version 1.18 on, an element of its own.
        if let Some(r) = e.child("voltageRegulation") {
            let mode = r.get("mode").unwrap_or("VOLTAGE").to_string();
            let own = if mode == "VOLTAGE" {
                local
            } else {
                e.num("localTargetQ")
            };
            return Self {
                on: r.is("regulating"),
                target: r.num("targetValue").or(own),
                deadband: r.num("targetDeadband"),
                slope: r.num("slope"),
                at: r.child("terminalRef").and_then(terminal_of),
                mode,
            };
        }
        let mode = e.get("regulationMode").unwrap_or("VOLTAGE").to_string();
        // A compensator that regulates before version 1.14 has no other mark.
        let on = match e.first(&["regulating", "voltageRegulatorOn"]) {
            Some(on) => on == "true",
            None => e.get("regulationMode").is_some_and(|m| m != "OFF"),
        };
        Self {
            on,
            target: if mode == "REACTIVE_POWER" {
                reactive
            } else {
                local
            },
            deadband: e.num("targetDeadband"),
            slope: None,
            at: e.child("regulatingTerminal").and_then(terminal_of),
            mode,
        }
    }
}

/// The lowest and highest reactive power, and the points of a curve.
pub(super) type Range = ([f64; 2], Vec<[f64; 3]>);

impl Map<'_> {
    pub(super) fn injections(&mut self) {
        for item in self.take("generator") {
            self.generator(&item);
        }
        for item in self.take("battery") {
            self.battery(&item);
        }
        for item in self.take("load") {
            self.load(&item);
        }
        for item in self.take("shuntCompensator") {
            self.shunt(&item);
        }
        for item in self.take("staticVarCompensator") {
            self.compensator(&item);
        }
        self.fictitious();
    }

    /// The equipment of `class` that `item` becomes, with its terminal.
    fn at_node(&mut self, item: &Item, class: &str, what: &str) -> Option<(String, String, End)> {
        let [end] = self.ends::<1>(item, what)?;
        let e = item.element;
        let id = self.equipment(class, &item.key, e, end);
        self.service(&id, end.on);
        self.call(e, "CGMES.Terminal1", &format!("{}:t1", item.key));
        let t = self.connect((&id, &item.key), (e.id(), 1), end);
        self.general(e);
        Some((id, t, end))
    }

    /// What flows at `t` in the file's load flow, or else `set`.
    fn flow(&mut self, e: &Element, t: &str, end: End, set: Option<(f64, f64)>) {
        let found = e.num("p").zip(e.num("q"));
        if !end.on {
            self.sv.flow.push((t.to_string(), 0.0, 0.0));
        } else if let Some((p, q)) = found.or(set) {
            self.sv.flow.push((t.to_string(), p, q));
        }
    }

    /// `value`, or the largest a limit is written with. Java's largest number
    /// stands for none.
    fn limited(&mut self, value: f64) -> f64 {
        if value.abs() > 1e9 {
            self.note("limit(s) of power without end written as 9999 MW or Mvar");
            return UNLIMITED.copysign(value);
        }
        value
    }

    pub(super) fn reactive(&mut self, e: &Element) -> Range {
        if let Some(limits) = e.child("minMaxReactiveLimits") {
            let [low, high] = ["minQ", "maxQ"].map(|name| limits.or(name, 0.0));
            return ([self.limited(low), self.limited(high)], Vec::new());
        }
        let points = e.child("reactiveCapabilityCurve").into_iter();
        let points = points.flat_map(|c| c.all("point").collect::<Vec<_>>());
        let mut points: Vec<[f64; 3]> = points
            .map(|p| ["p", "minQ", "maxQ"].map(|name| p.or(name, 0.0)))
            .collect();
        for point in &mut points {
            point[1] = self.limited(point[1]);
            point[2] = self.limited(point[2]);
        }
        points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        if points.is_empty() {
            if let Some(shape) = e.child("reactiveCapabilityShape") {
                self.lose(
                    e,
                    shape.row(),
                    "machine(s) whose reactive power is limited by planes: given ±9999 Mvar",
                );
            } else {
                self.note("machine(s) without limits of reactive power given ±9999 Mvar");
            }
            return ([-UNLIMITED, UNLIMITED], points);
        }
        let low = points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        let high = points
            .iter()
            .map(|p| p[2])
            .fold(f64::NEG_INFINITY, f64::max);
        ([low, high], points)
    }

    /// Active power's lowest and highest value, with `p` between them.
    fn active(&mut self, e: &Element, p: f64) -> [f64; 2] {
        let [low, high] = [("minP", p.min(0.0)), ("maxP", p.max(0.0))]
            .map(|(name, or)| e.num(name).unwrap_or(or));
        [self.limited(low), self.limited(high)]
    }

    /// The rating of a machine: the file's, or what its limits need.
    fn rating(&mut self, e: &Element, p: [f64; 2], q: [f64; 2]) -> f64 {
        if let Some(mva) = e.num("ratedS").filter(|s| positive(*s)) {
            return mva;
        }
        self.note("machine(s) without a rated power: given their highest active power as that");
        let most = |of: [f64; 2]| of[0].abs().max(of[1].abs());
        match most(p) {
            active if positive(active) => active,
            _ => most(q).max(1.0),
        }
    }

    /// What `e` is to hold, and how much reactive power it gives where it holds
    /// nothing.
    fn regulate(&mut self, item: &Item, id: &str, regulation: Regulation, discrete: bool) {
        let e = item.element;
        self.b.flag(id, "RegulatingCondEq.controlEnabled", false);
        let mode = match regulation.mode.as_str() {
            "VOLTAGE" => "voltage",
            "REACTIVE_POWER" => "reactivePower",
            _ => {
                if regulation.on {
                    let fields = e.child("voltageRegulation").map(Element::row);
                    self.lose(
                        e,
                        fields.unwrap_or_default(),
                        "machine(s) and compensator(s) whose set point moves with their power: \
                         written without a control",
                    );
                }
                return;
            }
        };
        if let Some(slope) = regulation.slope.filter(|s| *s != 0.0) {
            self.lose(
                e,
                vec![("slope".into(), crate::source::Value::Number(slope))],
                "machine(s) and compensator(s) that hold a voltage with a slope: written \
                 without it",
            );
        }
        let target = regulation.target;
        let Some(target) = target.filter(|t| mode != "voltage" || positive(*t)) else {
            return;
        };
        let remote = regulation.at.is_some();
        // To give a reactive power of its own is no control.
        if mode == "reactivePower" && !remote {
            return;
        }
        let called = named(e, "CGMES.RegulatingControl").map(str::to_string);
        if called.is_some() {
            self.uses(e, "CGMES.RegulatingControl");
        }
        self.holds.push(Hold {
            equipment: id.to_string(),
            tap: false,
            key: item.key.clone(),
            name: name_of(e).to_string(),
            id: e.id().to_string(),
            mode,
            on: regulation.on,
            target,
            deadband: regulation.deadband,
            discrete,
            at: regulation.at.unwrap_or_else(|| (e.id().to_string(), 1)),
            called,
        });
    }

    fn generator(&mut self, item: &Item) {
        let Some((id, t, end)) = self.at_node(item, "SynchronousMachine", "generator(s)") else {
            return;
        };
        let (e, key) = (item.element, item.key.as_str());
        let set = e.num("targetP");
        if set.is_none() {
            self.note("generator(s) without a set point of active power, written with 0");
        }
        let p = set.unwrap_or(0.0);
        let q = e.first_num(&["targetQ", "localTargetQ"]).unwrap_or(0.0);
        let range = self.active(e, p);
        let (reactive, curve) = self.reactive(e);
        let rated = self.rating(e, range, reactive);
        let (kv, substation) = {
            let level = self.level_at(end);
            (level.kv, level.substation.clone())
        };
        self.call(e, "CGMES.GeneratingUnit", &format!("{key}:unit"));
        let name = name_of(e);
        let unit = match e.get("energySource") {
            Some("HYDRO") => "HydroGeneratingUnit",
            Some("NUCLEAR") => "NuclearGeneratingUnit",
            Some("WIND") => "WindGeneratingUnit",
            Some("THERMAL") => "ThermalGeneratingUnit",
            Some("SOLAR") => "SolarGeneratingUnit",
            _ => "GeneratingUnit",
        };
        let machine = Machine {
            unit,
            substation: &substation,
            in_service: end.on,
            p_range: range,
            p,
            q_range: reactive,
            q,
            rated: [rated, kv],
            reference: false,
        };
        let unit = machine_values(&mut self.b, &id, (key, name), &machine);
        self.machines.push(MachineAt {
            element: e.id().into(),
            id: id.clone(),
            unit,
            root: self.root[end.point],
            on: end.on,
            most: range[1].max(0.0),
            rated: [rated, kv],
        });
        if let Some(x) = self.extension(e.id(), "coordinatedReactiveControl") {
            let share = x.or("qPercent", 0.0);
            self.b.num(&id, "SynchronousMachine.qPercent", share);
        }
        if e.is("isCondenser") || e.is("hasCondenserCapability") {
            let kind = match (range[0] < 0.0, range[1] > 0.0) {
                (false, true) => "generatorOrCondenser",
                (true, true) => "generatorOrCondenserOrMotor",
                (true, false) => "motorOrCondenser",
                (false, false) => "condenser",
            };
            let kind = format!("SynchronousMachineKind.{kind}");
            self.b.set_value(&id, "SynchronousMachine.type", &kind);
        }
        // One point is a range, which the machine has.
        if curve.len() > 1 {
            let b = &mut self.b;
            let key = format!("{key}:curve");
            let name = format!("{name} capability");
            let curve = capability_curve(b, "ReactiveCapabilityCurve", &key, &name, curve);
            let attr = "SynchronousMachine.InitialReactiveCapabilityCurve";
            b.link(&id, attr, &curve);
        }
        let mut regulation = Regulation::of(e);
        // A machine holds one thing, the voltage first.
        let name = "generatorRemoteReactivePowerControl";
        if let Some(x) = self.extended(e.id(), name)
            && x.is("enabled")
            && !regulation.on
        {
            self.extension(e.id(), name);
            regulation = Regulation {
                on: true,
                mode: "REACTIVE_POWER".into(),
                target: x.num("targetQ"),
                deadband: None,
                slope: None,
                at: terminal_of(x),
            };
        }
        let set = (!regulation.on).then_some((-p, -q));
        self.regulate(item, &id, regulation, false);
        self.flow(e, &t, end, set);
        if e.num("equivalentLocalTargetV").is_some() {
            self.lose(
                e,
                Self::some(e, &["equivalentLocalTargetV"]),
                "generator(s) with a second set point for their own node left out",
            );
        }
    }

    fn battery(&mut self, item: &Item) {
        let what = "battery(s)";
        let Some((id, t, end)) = self.at_node(item, "PowerElectronicsConnection", what) else {
            return;
        };
        let e = item.element;
        let p = e.first_num(&["targetP", "p0"]).unwrap_or(0.0);
        let q = e
            .first_num(&["targetQ", "localTargetQ", "q0"])
            .unwrap_or(0.0);
        let range = self.active(e, p);
        let (reactive, curve) = self.reactive(e);
        let rated = self.rating(e, range, reactive);
        if !curve.is_empty() {
            let fields = e.child("reactiveCapabilityCurve").map(Element::row);
            self.lose(
                e,
                fields.unwrap_or_default(),
                "battery(s) with a capability curve, of which the widest limits are written",
            );
        }
        let (kv, vl) = {
            let level = self.level_at(end);
            (level.kv, level.vl.clone())
        };
        self.note(
            "battery(s) without the energy they store and can store, which IIDM does not say",
        );
        let b = &mut self.b;
        let unit = b.add("BatteryUnit", &format!("{}:unit", item.key), name_of(e));
        b.link(
            &id,
            "PowerElectronicsConnection.PowerElectronicsUnit",
            &unit,
        );
        b.link(&unit, "Equipment.EquipmentContainer", &vl);
        b.flag(&unit, "Equipment.inService", end.on);
        b.num(&unit, "PowerElectronicsUnit.minP", range[0]);
        b.num(&unit, "PowerElectronicsUnit.maxP", range[1]);
        let state = match p {
            p if p > 0.0 => "discharging",
            p if p < 0.0 => "charging",
            _ => "waiting",
        };
        let state = format!("BatteryStateKind.{state}");
        b.value(&unit, "BatteryUnit.batteryState", &state);
        for (attr, value) in [
            ("ratedS", rated),
            ("ratedU", kv),
            ("minQ", reactive[0]),
            ("maxQ", reactive[1]),
            ("p", -p),
            ("q", -q),
        ] {
            b.num(&id, &format!("PowerElectronicsConnection.{attr}"), value);
        }
        // Before version 1.18 a battery holds nothing.
        let mut regulation = Regulation::of(e);
        regulation.on &= e.child("voltageRegulation").is_some();
        let set = (!regulation.on).then_some((-p, -q));
        self.regulate(item, &id, regulation, false);
        self.flow(e, &t, end, set);
    }

    /// The group of all loads of `class`, which CGMES requires of those that have
    /// one and IIDM does not have.
    fn load_group(&mut self, class: &str) -> Option<String> {
        if class == "StationSupply" {
            return None;
        }
        if let Some(group) = self.load_groups.get(class) {
            return Some(group.clone());
        }
        let b = &mut self.b;
        if self.load_groups.is_empty() {
            let area = b.add("LoadArea", "load area", "Loads");
            let part = b.add("SubLoadArea", "sub load area", "Loads");
            b.link(&part, "SubLoadArea.LoadArea", &area);
            self.load_groups.insert(String::new(), part);
        }
        let group = b.add(&format!("{class}Group"), &format!("group:{class}"), class);
        b.link(&group, "LoadGroup.SubLoadArea", &self.load_groups[""]);
        self.load_groups.insert(class.to_string(), group.clone());
        Some(group)
    }

    fn load(&mut self, item: &Item) {
        let Some([end]) = self.ends::<1>(item, "load(s)") else {
            return;
        };
        let (e, key, name) = (item.element, item.key.as_str(), name_of(item.element));
        let (p, q) = (e.or("p0", 0.0), e.or("q0", 0.0));
        let vl = self.level_at(end).vl.clone();
        let class = match named(e, "CGMES.originalClass") {
            Some(class @ ("ConformLoad" | "NonConformLoad" | "StationSupply")) => class,
            _ if e.get("loadType") == Some("AUXILIARY") => "StationSupply",
            Some("EnergyConsumer") => "EnergyConsumer",
            _ => match self.extended(e.id(), "detail").map(parts) {
                Some([fixed, varies]) if varies == [0.0; 2] && fixed != [0.0; 2] => {
                    "NonConformLoad"
                }
                Some(_) => "ConformLoad",
                None => "EnergyConsumer",
            },
        };
        let negative = p < 0.0 || q < 0.0;
        let id = match (negative, class) {
            (true, _) => {
                self.note(
                    "load(s) with a negative P or Q written as EquivalentInjections, as CGMES \
                     has no negative loads",
                );
                grid::load(&mut self.b, key, name, &vl, p, q)
            }
            (_, "EnergyConsumer") => grid::load(&mut self.b, key, name, &vl, p, q),
            _ => {
                let group = self.load_group(class);
                let b = &mut self.b;
                let id = b.add(class, key, name);
                b.num(&id, "EnergyConsumer.p", p);
                b.num(&id, "EnergyConsumer.q", q);
                b.link(&id, "Equipment.EquipmentContainer", &vl);
                b.flag(&id, "Equipment.inService", true);
                if let Some(group) = group {
                    b.link(&id, &format!("{class}.LoadGroup"), &group);
                }
                id
            }
        };
        if !negative {
            self.uses(e, "CGMES.originalClass");
            if let Some(x) = self.extension(e.id(), "detail") {
                let [[p, q], _] = parts(x);
                self.b.num(&id, "EnergyConsumer.pfixed", p);
                self.b.num(&id, "EnergyConsumer.qfixed", q);
            }
        }
        describe(&mut self.b, &id, e);
        self.ids.insert(e.id().into(), id.clone());
        self.b.set_flag(&id, "Equipment.inService", end.on);
        self.sv.status.push((id.clone(), end.on));
        self.call(e, "CGMES.Terminal1", &format!("{key}:t1"));
        let t = self.connect((&id, key), (e.id(), 1), end);
        self.flow(e, &t, end, Some((p, q)));
        self.general(e);
        if e.get("loadType") == Some("FICTITIOUS") {
            self.lose(
                e,
                Self::some(e, &["loadType"]),
                "load(s) of the type FICTITIOUS, which CGMES does not have",
            );
        }

        let (zip, power) = (e.child("zipModel"), e.child("exponentialModel"));
        let Some(model) = zip.or(power) else {
            return;
        };
        if negative {
            self.lose(
                e,
                model.row(),
                "load(s) that follow their voltage and have a negative P or Q: written as \
                 constant",
            );
            return;
        }
        let key = format!("{key}:response");
        let b = &mut self.b;
        let response = if zip.is_some() {
            // c0 is constant power, c1 current, c2 impedance.
            let of = |p: &str| [0, 1, 2].map(|k| model.or(&format!("c{k}{p}"), 0.0));
            load_response(b, &key, of("p"), of("q"))
        } else {
            let [np, nq] = ["np", "nq"].map(|name| model.or(name, 0.0));
            let id = b.add(
                "LoadResponseCharacteristic",
                &key,
                &format!("P {np} Q {nq}"),
            );
            b.flag(&id, "LoadResponseCharacteristic.exponentModel", true);
            b.num(&id, "LoadResponseCharacteristic.pVoltageExponent", np);
            b.num(&id, "LoadResponseCharacteristic.qVoltageExponent", nq);
            id
        };
        b.link(&id, "EnergyConsumer.LoadResponse", &response);
    }

    fn shunt(&mut self, item: &Item) {
        let Some([end]) = self.ends::<1>(item, "shunt compensator(s)") else {
            return;
        };
        let (e, key, name) = (item.element, item.key.as_str(), name_of(item.element));
        let (kv, vl) = {
            let level = self.level_at(end);
            (level.kv, level.vl.clone())
        };
        let linear = e.child("shuntLinearModel");
        let model = e.child("shuntNonLinearModel").map(|m| {
            let of = |s: &Element| (s.or("g", 0.0), s.or("b", 0.0));
            m.all("section").map(of).collect::<Vec<_>>()
        });
        let most = match (linear, &model) {
            (Some(m), _) => m.int("maximumSectionCount").unwrap_or(1).max(1),
            (None, Some(sections)) if !sections.is_empty() => sections.len() as i64,
            _ => {
                self.lose(
                    e,
                    e.row(),
                    "shunt compensator(s) without a section left out",
                );
                return;
            }
        };
        let count = e.int("sectionCount").unwrap_or(0).clamp(0, most);
        // All its sections in service in the file's load flow, in siemens.
        let solved = e.int("solvedSectionCount").unwrap_or(count).clamp(0, most);
        let whole = match (linear, &model) {
            (Some(m), _) => ["gPerSection", "bPerSection"].map(|y| m.or(y, 0.0) * solved as f64),
            (None, sections) => sections
                .as_ref()
                .filter(|_| solved > 0)
                .map_or([0.0; 2], |s| {
                    [s[solved as usize - 1].0, s[solved as usize - 1].1]
                }),
        };
        let id = match (linear, model) {
            (Some(m), _) => {
                let y = (m.or("gPerSection", 0.0), m.or("bPerSection", 0.0));
                linear_shunt(&mut self.b, key, name, &vl, kv, y, most, count)
            }
            (None, sections) => {
                let b = &mut self.b;
                let id = b.add("NonlinearShuntCompensator", key, name);
                b.link(&id, "Equipment.EquipmentContainer", &vl);
                b.flag(&id, "Equipment.inService", true);
                shunt_sections(b, &id, kv, most, count);
                // IIDM has what all sections up to one make together, CGMES what
                // each adds.
                let mut before = (0.0, 0.0);
                for (k, (g, y)) in sections.into_iter().flatten().enumerate() {
                    let class = "NonlinearShuntCompensatorPoint";
                    let point = b.add(class, &format!("{key}:point{}", k + 1), "");
                    b.link(&point, &format!("{class}.NonlinearShuntCompensator"), &id);
                    b.int(&point, &format!("{class}.sectionNumber"), k as i64 + 1);
                    b.num(&point, &format!("{class}.b"), y - before.1);
                    b.num(&point, &format!("{class}.g"), g - before.0);
                    before = (g, y);
                }
                id
            }
        };
        if let Some(normal) = named(e, "CGMES.normalSections").and_then(|n| n.parse::<i64>().ok()) {
            self.uses(e, "CGMES.normalSections");
            let normal = normal.clamp(0, most) as f64;
            self.b
                .set_num(&id, "ShuntCompensator.normalSections", normal);
        }
        describe(&mut self.b, &id, e);
        self.ids.insert(e.id().into(), id.clone());
        self.b.set_flag(&id, "Equipment.inService", end.on);
        self.sv.status.push((id.clone(), end.on));
        self.sv.sections.push((id.clone(), solved));
        self.call(e, "CGMES.Terminal1", &format!("{key}:t1"));
        let t = self.connect((&id, key), (e.id(), 1), end);
        self.general(e);
        // PowSyBl gives no active power for one, and often neither.
        let made = self.volts.get(&self.root[end.point]);
        let made = made.map(|(v, _)| (whole[0] * v * v, -whole[1] * v * v));
        self.flow(e, &t, end, made.map(|(p, q)| (p, e.num("q").unwrap_or(q))));
        // `controlEnabled` is written with what it holds.
        self.b.clear(&id, "RegulatingCondEq.controlEnabled");
        self.regulate(item, &id, Regulation::of(e), true);
    }

    fn compensator(&mut self, item: &Item) {
        let what = "static var compensator(s)";
        let Some((id, t, end)) = self.at_node(item, "StaticVarCompensator", what) else {
            return;
        };
        let e = item.element;
        let regulation = Regulation::of(e);
        let q = match regulation.mode.as_str() {
            "REACTIVE_POWER" if regulation.on => regulation.target.unwrap_or(0.0),
            _ => 0.0,
        };
        let [low, high] = [e.or("bMin", 0.0), e.or("bMax", 0.0)];
        if low > 0.0 || high < 0.0 {
            self.lose(
                e,
                Self::some(e, &["bMin", "bMax"]),
                "static var compensator(s) that are never without susceptance: written as able \
                 to be",
            );
        }
        let b = &mut self.b;
        let capacitive = 1.0 / high.max(LEAST_SUSCEPTANCE);
        let inductive = 1.0 / low.min(-LEAST_SUSCEPTANCE);
        b.num(&id, "StaticVarCompensator.capacitiveRating", capacitive);
        b.num(&id, "StaticVarCompensator.inductiveRating", inductive);
        let slope = regulation.slope.or_else(|| {
            let x = self.extension(e.id(), "voltagePerReactivePowerControl")?;
            x.num("slope")
        });
        let b = &mut self.b;
        b.num(&id, "StaticVarCompensator.slope", slope.unwrap_or(0.0));
        b.num(&id, "StaticVarCompensator.q", q);
        let regulation = Regulation {
            slope: None,
            ..regulation
        };
        let holds = regulation.on && regulation.mode == "VOLTAGE";
        self.regulate(item, &id, regulation, false);
        let q = e.num("q").or((!holds).then_some(q));
        self.flow(e, &t, end, q.map(|q| (0.0, q)));
    }

    /// Injections that are no element: values of a bus or a node.
    fn fictitious(&mut self) {
        let mut found: Vec<(usize, f64, f64)> = Vec::new();
        for (point, e) in self.injected() {
            let (p, q) = (e.or("fictitiousP0", 0.0), e.or("fictitiousQ0", 0.0));
            if p != 0.0 || q != 0.0 {
                found.push((point, p, q));
            }
        }
        for (point, p, q) in found {
            let end = End { point, on: true };
            let key = format!("{}:fictitious", self.points[point].key);
            let name = format!("{} fictitious", self.points[point].name);
            let vl = self.level_at(end).vl.clone();
            let id = grid::load(&mut self.b, &key, &name, &vl, p, q);
            let [cn, tn] = &self.nodes[point];
            let t = grid::terminal(&mut self.b, &id, &key, 1, cn, tn, true);
            self.sv.flow.push((t, p, q));
            self.note("fictitious injection(s) at nodes written as loads");
        }
    }

    // --- Controls and areas ---

    /// Writes the controls, now that every node has its terminals, and the
    /// control areas.
    pub(super) fn controls(&mut self) {
        let mut holds = std::mem::take(&mut self.holds);
        // What is on comes first: it has the say on what is shared.
        holds.sort_by_key(|h| !h.on);
        let mut known: HashMap<(usize, &str), (String, f64)> = HashMap::new();
        for h in &holds {
            let Some((terminal, point)) = self.terminals.get(&h.at).cloned() else {
                self.note("control(s) of a terminal that is not in the model left out");
                self.records.push(crate::SourceRecord::new(
                    "regulatingTerminal",
                    &h.id,
                    vec![
                        ("id".into(), crate::source::Value::Text(h.at.0.clone())),
                        ("target".into(), crate::source::Value::Number(h.target)),
                    ],
                ));
                continue;
            };
            let key = format!("{}:control", h.key);
            if h.tap {
                if let Some(called) = &h.called {
                    self.call_as(called, &key);
                }
                let half = h.deadband.unwrap_or(0.0).abs() / 2.0;
                let b = &mut self.b;
                let limits = [h.target + half, h.target - half];
                let name = format!("{} control", h.name);
                let id = grid::tap_control(b, (&key, &name), h.mode, &terminal, limits, h.on);
                b.link(&h.equipment, "TapChanger.TapChangerControl", &id);
                b.set_flag(&h.equipment, "TapChanger.controlEnabled", h.on);
                continue;
            }
            let node = (self.root[point], h.mode);
            let shared = known.get(&node).cloned();
            let same = |held: f64| (held - h.target).abs() <= 1e-6 * h.target.abs();
            let id = match shared {
                Some((id, held)) if same(held) => id,
                Some((id, _)) if h.on => {
                    self.note(
                        "machine(s) and compensator(s) that hold a node's voltage together with \
                         another of a different set point: the first one's is used",
                    );
                    self.records.push(crate::SourceRecord::new(
                        "voltageRegulation",
                        &h.id,
                        vec![("target".into(), crate::source::Value::Number(h.target))],
                    ));
                    id
                }
                _ => {
                    if let Some(called) = &h.called {
                        self.call_as(called, &key);
                    }
                    let id = self.control(h, &key, &terminal);
                    known.entry(node).or_insert((id.clone(), h.target));
                    id
                }
            };
            let b = &mut self.b;
            b.link(&h.equipment, "RegulatingCondEq.RegulatingControl", &id);
            b.set_flag(&h.equipment, "RegulatingCondEq.controlEnabled", h.on);
        }
        self.areas();
    }

    fn control(&mut self, h: &Hold, key: &str, terminal: &str) -> String {
        let b = &mut self.b;
        let name = format!("{} control", h.name);
        let id = grid::voltage_control(b, key, &name, terminal, h.target);
        b.set_flag(&id, "RegulatingControl.enabled", h.on);
        b.set_flag(&id, "RegulatingControl.discrete", h.discrete);
        if h.discrete {
            let width = h.deadband.unwrap_or(0.0);
            b.num(&id, "RegulatingControl.targetDeadband", width);
        }
        if h.mode != "voltage" {
            let mode = format!("RegulatingControlModeKind.{}", h.mode);
            b.set_value(&id, "RegulatingControl.mode", &mode);
            let unit = "RegulatingControl.targetValueUnitMultiplier";
            b.set_value(&id, unit, "UnitMultiplier.M");
        }
        id
    }

    /// Control areas. What a boundary has as its power goes into the area, as
    /// `TieFlow` has it.
    fn areas(&mut self) {
        let areas = self.others.remove("area").unwrap_or_default();
        for e in areas {
            if e.get("areaType") != Some("ControlArea") {
                self.others.entry("area").or_default().push(e);
                continue;
            }
            let (key, name) = (key_of(e.id()), name_of(e));
            let b = &mut self.b;
            let id = b.add("ControlArea", &key, name);
            describe(b, &id, e);
            b.value(&id, "ControlArea.type", "ControlAreaTypeKind.Interchange");
            b.num(
                &id,
                "ControlArea.netInterchange",
                e.or("interchangeTarget", 0.0),
            );
            // CGMES has each control area with an energy area.
            let energy = b.add("LoadArea", &format!("{key}:load"), name);
            b.link(&id, "ControlArea.EnergyArea", &energy);
            let tolerance = named(e, "pTolerance").and_then(super::parse::number);
            b.num(&id, "ControlArea.pTolerance", tolerance.unwrap_or(0.0));
            if tolerance.is_some() {
                self.uses(e, "pTolerance");
            }
            self.ids.insert(e.id().into(), id.clone());
            for (k, boundary) in e.all("areaBoundary").enumerate() {
                let line = matches!(boundary.get("type"), Some("boundaryLine" | "danglingLine"));
                let at = match line {
                    true => Some((boundary.id().to_string(), 2)),
                    false => terminal_of(boundary),
                };
                let found = at.and_then(|at| self.terminals.get(&at)).cloned();
                let Some((terminal, _)) = found else {
                    self.note("boundary(s) of areas that are not in the model left out");
                    let record = crate::SourceRecord::new("areaBoundary", e.id(), boundary.row());
                    self.records.push(record);
                    continue;
                };
                let b = &mut self.b;
                let name = format!("{name} at {}", boundary.id());
                let flow = b.add("TieFlow", &format!("{key}:flow{}", k + 1), &name);
                b.link(&flow, "TieFlow.ControlArea", &id);
                b.link(&flow, "TieFlow.Terminal", &terminal);
                b.flag(&flow, "TieFlow.positiveFlowIn", true);
            }
            let levels: Vec<&Element> = e.all("voltageLevelRef").collect();
            if !levels.is_empty() {
                self.note(
                    "control area(s) whose voltage levels the file lists: CGMES has only their \
                     tie flows",
                );
            }
            for level in levels {
                let record = crate::SourceRecord::new("voltageLevelRef", e.id(), level.row());
                self.records.push(record);
            }
        }
    }
}
