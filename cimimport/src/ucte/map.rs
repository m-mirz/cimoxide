//! A UCTE-DEF file's records as a CGMES model: EQ, SSH and TP. UCTE holds no
//! solved state, so there is no SV.
//!
//! UCTE states its values in Ω, µS, kV, MW and A, as CGMES does, so nothing
//! is converted from per unit:
//!
//! - **Nodes**: a node code is 8 characters, country, node, voltage class and
//!   busbar (`B BE1AA 1 1`). Each node is a `BusbarSection` with its
//!   `ConnectivityNode` and `TopologicalNode`, named by its code, in a
//!   `VoltageLevel` of its class's nominal voltage.
//! - **Substations**: nodes whose codes share their first six characters, and
//!   nodes a transformer or a busbar coupler joins, as PowSyBl's UCTE importer
//!   groups them; each substation is named after its first code's six.
//! - **Regions**: a `GeographicalRegion` per `##Z<country>` sub-header.
//! - **Lines**: `ACLineSegment`s, with a breaker at each end in the node's
//!   voltage level; a line out of operation has both open. As for MATPOWER, a
//!   line without susceptance and with a negative reactance is a
//!   `SeriesCompensator`, with a negative resistance an `EquivalentBranch`.
//! - **Busbar couplers** (status 2 and 7) are `Breaker`s between the two
//!   nodes, `retained`, so each node keeps its topological node.
//! - **Transformers**: two `PowerTransformerEnd`s. r, x, b and g are node 1's
//!   winding's, and the `##R` tap changers sit on node 2's, the regulated one.
//!   End 1 is the winding of the higher rated voltage: where that is node 2's
//!   and no tap changer moves the ratio, the impedance is referred to node 2's
//!   winding, which is the same two-port.
//! - **Tap changers**: a ratio regulation is a `RatioTapChanger`; an angle
//!   regulation a `PhaseTapChangerSymmetrical` (`SYMM` at 90°), a
//!   `PhaseTapChangerAsymmetrical` (`ASYM`), or a `PhaseTapChangerTabular`
//!   with each step's angle (`SYMM` at another angle, which CGMES's
//!   symmetrical changer, a quadrature one, can't say).
//! - **Generation and load**: a node's generation is a `SynchronousMachine`
//!   with its `GeneratingUnit`, its load an `EnergyConsumer` (or an
//!   `EquivalentInjection` where negative). UCTE writes generation negative,
//!   which is CGMES's load sign, so the values go across as they are. A node
//!   of type 2 or 3 holds its voltage through a `RegulatingControl`; type 3 is
//!   the slack, `referencePriority` 1.
//! - **X-nodes**, points on a border, that only lines reach: a
//!   `ConnectivityNode` and `TopologicalNode` in a `Line` container with the
//!   lines that meet there, and a `BoundaryPoint` naming the countries. Their
//!   mRIDs are keyed by the X-node's code alone, so that neighbours' files
//!   converted apart meet at the same boundary nodes. An X-node's own load or
//!   generation, the flow to a neighbour the file doesn't hold, is an
//!   `EquivalentInjection`.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::parse::*;
use crate::build::{Builder, Finished, Header, NO_STATE};
use crate::grid::{
    End, Machine, Point, SvState, UnionFind, branch_end, bus, current_limit, limit_set, limit_type,
    machine_values, positive, tap_table, voltage_control,
};
use crate::source::{Fields, Report, Value, named};
use crate::{Converted, Options, SourceRecord};

/// A generator's reactive limit where the file gives none, MVAr: as good as
/// unlimited, as UCTE's own `9000` is.
const UNLIMITED_Q: f64 = 9999.0;

/// The seed of X-nodes' mRIDs, the same for every file.
const XNODE_SEED: &str = "ucte-xnode";

/// The code without the blank a 7-character code is padded with.
fn code(c: &str) -> &str {
    c.trim_end()
}

/// The first six characters of a node code: its substation in UCTE's naming.
fn prefix(c: &str) -> String {
    c.chars().take(6).collect()
}

/// `20170322_1844_SN3_FR2` → `2017-03-22T18:44:00Z`, UCTE's file naming.
fn time_of(stem: &str) -> Option<String> {
    let b = stem.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    if !(digits(0..8) && b.get(8) == Some(&b'_') && digits(9..13)) {
        return None;
    }
    let s = |r: std::ops::Range<usize>| &stem[r];
    let (month, day, hour, minute) = (s(4..6), s(6..8), s(9..11), s(11..13));
    let ok = |v: &str, lo: u32, hi: u32| v.parse::<u32>().is_ok_and(|v| (lo..=hi).contains(&v));
    (ok(month, 1, 12) && ok(day, 1, 31) && ok(hour, 0, 23) && ok(minute, 0, 59))
        .then(|| format!("{}-{month}-{day}T{hour}:{minute}:00Z", s(0..4)))
}

/// What a branch end connects to.
enum At {
    /// A node in a voltage level, by index.
    Node(usize),
    /// A boundary X-node, by index.
    Boundary(usize),
}

/// What a `##R` record says, by the names the format's description has: the
/// ratio's columns, then the angle's.
fn regulation_fields(reg: &Regulation) -> Fields {
    let mut fields = Fields::new();
    if let Some(r) = reg.ratio {
        fields.extend(named(
            ["du", "n", "n'"],
            [r.du, r.n.into(), r.position.into()],
        ));
        fields.extend(r.target_kv.map(|v| ("U".into(), Value::Number(v))));
    }
    if let Some(a) = reg.angle {
        fields.extend(named(
            ["angle du", "theta", "angle n", "angle n'"],
            [a.du, a.theta, a.n.into(), a.position.into()],
        ));
        fields.extend(a.target_mw.map(|v| ("P".into(), Value::Number(v))));
        let kind = if a.symmetrical { "SYMM" } else { "ASYM" };
        fields.push(("angle type".into(), Value::Text(kind.into())));
    }
    fields
}

pub fn convert(file: &UcteFile, stem: &str, options: &Options) -> Result<Converted, UcteError> {
    let nodes = &file.nodes;
    let n = nodes.len();
    let mut report = Report::of("ucte");
    let index: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.code.as_str(), i))
        .collect();
    let at = |c: &str| index[c];
    let kv: Vec<f64> = nodes
        .iter()
        .map(|node| class_kv(node.class()).expect("checked by the parser"))
        .collect();

    // --- X-nodes: a boundary where only lines reach them ---
    let mut boundary: Vec<bool> = nodes.iter().map(Node::is_x).collect();
    for br in file
        .lines
        .iter()
        .filter(|l| l.coupler())
        .chain(&file.transformers)
    {
        boundary[at(&br.node1)] = false;
        boundary[at(&br.node2)] = false;
    }
    let mut reaching: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (k, l) in file.lines.iter().enumerate().filter(|(_, l)| !l.coupler()) {
        for c in [&l.node1, &l.node2] {
            if boundary[at(c)] {
                reaching[at(c)].push(k);
            }
        }
    }
    let x_inside = nodes
        .iter()
        .zip(&boundary)
        .filter(|(node, b)| node.is_x() && !**b)
        .count();
    if x_inside > 0 {
        report.notes.push(format!(
            "{x_inside} X-node(s) reached by a transformer or a coupler kept as ordinary nodes"
        ));
    }

    // --- Substations ---
    let mut groups = UnionFind::new(n);
    let mut by_prefix: HashMap<String, usize> = HashMap::new();
    for i in (0..n).filter(|&i| !boundary[i]) {
        let first = *by_prefix.entry(prefix(&nodes[i].code)).or_insert(i);
        groups.union(first, i);
    }
    let by_code = (0..n)
        .filter(|&i| !boundary[i] && groups.find(i) == i)
        .count();
    for br in file
        .lines
        .iter()
        .filter(|l| l.coupler())
        .chain(&file.transformers)
    {
        groups.union(at(&br.node1), at(&br.node2));
    }
    let group: Vec<usize> = (0..n).map(|i| groups.find(i)).collect();
    // A substation is named after its smallest code's first six characters.
    let mut station: HashMap<usize, String> = HashMap::new();
    for i in (0..n).filter(|&i| !boundary[i]) {
        let name = prefix(&nodes[i].code);
        let e = station.entry(group[i]).or_insert_with(|| name.clone());
        if name < *e {
            *e = name;
        }
    }
    let substations = station.len();
    let inner = n - boundary.iter().filter(|&&b| b).count();
    report.notes.push(if substations < by_code {
        format!(
            "{inner} nodes in {substations} substations: grouped by code ({by_code}), then by \
             transformer and coupler"
        )
    } else {
        format!("{inner} nodes in {substations} substations, grouped by code")
    });

    let mut b = Builder::new(stem);

    // --- Regions: the file, and a subregion per country ---
    let region = b.add("GeographicalRegion", "region", stem);
    let mut regions: BTreeMap<String, String> = BTreeMap::new();
    let country = |i: usize| nodes[i].country.clone().unwrap_or_default();
    for i in (0..n).filter(|&i| !boundary[i]) {
        let cc = country(i);
        if regions.contains_key(&cc) {
            continue;
        }
        let name = if cc.is_empty() {
            stem.to_string()
        } else {
            cc.clone()
        };
        let sub = b.add("SubGeographicalRegion", &format!("subregion:{cc}"), &name);
        b.link(&sub, "SubGeographicalRegion.Region", &region);
        regions.insert(cc, sub);
    }

    let mut base_voltage: BTreeMap<char, String> = BTreeMap::new();
    for (i, node) in nodes.iter().enumerate() {
        base_voltage.entry(node.class()).or_insert_with(|| {
            let id = b.add(
                "BaseVoltage",
                &format!("bv:{}", kv[i]),
                &format!("{} kV", kv[i]),
            );
            b.num(&id, "BaseVoltage.nominalVoltage", kv[i]);
            id
        });
    }
    let bv = |i: usize| base_voltage[&nodes[i].class()].clone();

    let mut substation: HashMap<usize, String> = HashMap::new();
    for i in (0..n).filter(|&i| !boundary[i] && group[i] == i) {
        let name = &station[&i];
        let id = b.add("Substation", &format!("substation:{name}"), name);
        b.link(&id, "Substation.Region", &regions[&country(i)]);
        substation.insert(i, id);
    }
    // One voltage level per substation and class, named as PowSyBl does: the
    // substation's six characters and the class (`BBE1AA1`).
    let mut level: HashMap<(usize, char), String> = HashMap::new();
    for i in (0..n).filter(|&i| !boundary[i]) {
        let key = (group[i], nodes[i].class());
        if level.contains_key(&key) {
            continue;
        }
        let name = format!("{}{}", station[&group[i]], key.1);
        let id = b.add("VoltageLevel", &format!("level:{name}"), &name);
        b.link(&id, "VoltageLevel.Substation", &substation[&group[i]]);
        b.link(&id, "VoltageLevel.BaseVoltage", &bv(i));
        level.insert(key, id);
    }
    let vl = |i: usize| level[&(group[i], nodes[i].class())].clone();

    // --- Nodes ---
    let mut node_id = vec![String::new(); n]; // ConnectivityNode
    let mut tnode = vec![String::new(); n]; // TopologicalNode
    let mut busbar_terminal = vec![String::new(); n];
    let mut x_line: HashMap<usize, String> = HashMap::new();
    let (mut ties, mut dangling, mut far_unknown) = (0usize, 0usize, 0usize);
    for (i, node) in nodes.iter().enumerate() {
        let name = code(&node.code);
        let description = (!node.name.is_empty()).then_some(node.name.as_str());
        if !boundary[i] {
            let (cn, tn, t) = bus(
                &mut b,
                &format!("node:{name}"),
                name,
                description,
                &vl(i),
                &bv(i),
            );
            node_id[i] = cn;
            tnode[i] = tn;
            busbar_terminal[i] = t;
            continue;
        }
        // The countries the lines reaching the X-node come from.
        let ends: Vec<(String, String)> = reaching[i]
            .iter()
            .map(|&k| {
                let l = &file.lines[k];
                let other = if at(&l.node1) == i {
                    &l.node2
                } else {
                    &l.node1
                };
                (country(at(other)), code(other).to_string())
            })
            .collect();
        let key = format!("xnode:{name}");
        let line = b.add_shared(XNODE_SEED, "Line", &format!("{key}:line"), name);
        if let Some((cc, _)) = ends.first().filter(|(cc, _)| regions.contains_key(cc)) {
            b.link(&line, "Line.Region", &regions[cc]);
        }
        let cn = b.add_shared(XNODE_SEED, "ConnectivityNode", &format!("{key}:node"), name);
        let tn = b.add_shared(XNODE_SEED, "TopologicalNode", &format!("{key}:tnode"), name);
        for id in [&cn, &tn] {
            if let Some(d) = description {
                b.text(id, "IdentifiedObject.description", d);
            }
        }
        b.link(&cn, "ConnectivityNode.ConnectivityNodeContainer", &line);
        b.link(&tn, "TopologicalNode.BaseVoltage", &bv(i));
        b.link(&tn, "TopologicalNode.ConnectivityNodeContainer", &line);
        b.link(&cn, "ConnectivityNode.TopologicalNode", &tn);
        let bp = b.add_shared(
            XNODE_SEED,
            "BoundaryPoint",
            &format!("{key}:boundary"),
            name,
        );
        b.link(&bp, "BoundaryPoint.ConnectivityNode", &cn);
        b.flag(&bp, "BoundaryPoint.isDirectCurrent", false);
        b.flag(&bp, "BoundaryPoint.isExcludedFromAreaInterchange", false);
        // Each side by the node the line from it starts at, and its country.
        // A single line's far side is the neighbour's, which the file doesn't
        // hold: its country is the other of the two an X-node's code names
        // (`XBEFR11`, Belgium and France), and its name the X-node's code.
        let far: (String, String) = ends.get(1).cloned().unwrap_or_else(|| {
            let near = ends.first().map(|(cc, _)| cc.as_str()).unwrap_or("");
            (neighbour(name, near).unwrap_or_default(), name.to_string())
        });
        let far_cc_unknown = far.0.is_empty();
        for (side, (cc, end)) in [
            ("from", ends.first().cloned().unwrap_or_default()),
            ("to", far),
        ] {
            b.text(&bp, &format!("BoundaryPoint.{side}EndName"), &end);
            // UCTE names no TSOs: the country stands in.
            if !cc.is_empty() {
                b.text(&bp, &format!("BoundaryPoint.{side}EndIsoCode"), &cc);
                b.text(&bp, &format!("BoundaryPoint.{side}EndNameTso"), &cc);
            }
        }
        match ends.len() {
            2 => ties += 1,
            _ => dangling += 1,
        }
        far_unknown += usize::from(far_cc_unknown);
        node_id[i] = cn;
        tnode[i] = tn;
        x_line.insert(i, line);
    }
    if ties > 0 {
        report.notes.push(format!(
            "{ties} X-node(s) joining two lines written as boundary points inside the merged \
             model, each with an EquivalentInjection of 0"
        ));
    }
    if dangling > 0 {
        report.notes.push(format!(
            "{dangling} X-node(s) at the end of a single line written as boundary points; \
             their load and generation, the flow to the neighbour, as EquivalentInjections"
        ));
    }

    if far_unknown > 0 {
        report.notes.push(format!(
            "{far_unknown} boundary point(s) without the far side's country: the file holds one \
             side, and the X-node's code names no second country"
        ));
    }

    let mut sv = SvState::default(); // breakers' state, unused: there is no SV.
    let patl = limit_type(&mut b, "PATL", None);
    let limits = |b: &mut Builder,
                  key: &str,
                  name: &str,
                  terminals: &[(usize, String)],
                  amps: Option<f64>| {
        let Some(amps) = amps.filter(|a| *a > 0.0) else {
            return;
        };
        for (side, t) in terminals {
            let set = limit_set(
                b,
                &format!("{key}:limits{side}"),
                &format!("{name} limits"),
                t,
            );
            current_limit(
                b,
                &format!("{key}:limits{side}:PATL"),
                "PATL",
                &set,
                &patl,
                amps,
            );
        }
    };
    let describe = |br: &Branch| {
        let mut parts: Vec<&str> = Vec::new();
        if !br.name.is_empty() {
            parts.push(&br.name);
        }
        if br.equivalent() {
            parts.push("UCTE equivalent element");
        }
        parts.join(", ")
    };

    // One end of a branch: through a breaker at a node, straight to an X-node.
    let connect = |b: &mut Builder,
                   sv: &mut SvState,
                   br: &Branch,
                   key: &str,
                   name: &str,
                   end: At,
                   side: usize,
                   seq: usize,
                   equipment: &str|
     -> String {
        let (cn, tn, connected) = match end {
            At::Boundary(i) => (
                node_id[i].clone(),
                tnode[i].clone(),
                options.breakers || !br.out(),
            ),
            At::Node(i) if options.breakers => {
                let label = code(&nodes[i].code).to_string();
                let end = End {
                    key,
                    name,
                    bus: &label,
                    side,
                    out: br.out(),
                    node: &node_id[i],
                    tnode: &tnode[i],
                    vl: &vl(i),
                    bv: &bv(i),
                };
                let (cn, tn) = branch_end(b, &end, sv);
                (cn, tn, true)
            }
            At::Node(i) => (node_id[i].clone(), tnode[i].clone(), !br.out()),
        };
        crate::grid::terminal(b, equipment, key, seq, &cn, &tn, connected)
    };
    let end_of = |c: &str| {
        let i = at(c);
        if boundary[i] {
            At::Boundary(i)
        } else {
            At::Node(i)
        }
    };

    // --- Lines and couplers ---
    let (mut compensators, mut equivalent_branches, mut couplers, mut out) = (0, 0, 0, 0);
    let mut coupler_impedance = Vec::new();
    for l in &file.lines {
        let key = format!("line:{}", l.id);
        let name = l.id.trim_end().to_string();
        let description = describe(l);
        let (i1, i2) = (at(&l.node1), at(&l.node2));
        if l.out() {
            out += 1;
        }
        if l.coupler() {
            couplers += 1;
            if l.r != 0.0 || l.x != 0.0 || l.b != 0.0 {
                let fields = named(["r", "x", "b"], [l.r, l.x, l.b]);
                let record = SourceRecord::new("L", l.id.trim_end(), fields);
                coupler_impedance.push(record.at([b.id(&key)]));
            }
            let sw = b.add("Breaker", &key, &name);
            if !description.is_empty() {
                b.text(&sw, "IdentifiedObject.description", &description);
            }
            b.link(&sw, "Equipment.EquipmentContainer", &vl(i1));
            b.flag(&sw, "Equipment.inService", true);
            b.flag(&sw, "Switch.normalOpen", l.out());
            b.flag(&sw, "Switch.open", l.out());
            b.flag(&sw, "Switch.locked", false);
            // Each node keeps its topological node, as the file has them.
            b.flag(&sw, "Switch.retained", true);
            if let Some(a) = l.i_max.filter(|a| *a > 0.0) {
                b.num(&sw, "Switch.ratedCurrent", a);
            }
            crate::grid::terminal(&mut b, &sw, &key, 1, &node_id[i1], &tnode[i1], true);
            crate::grid::terminal(&mut b, &sw, &key, 2, &node_id[i2], &tnode[i2], true);
            continue;
        }
        let class = if l.b == 0.0 && l.r < 0.0 {
            equivalent_branches += 1;
            "EquivalentBranch"
        } else if l.b == 0.0 && l.x < 0.0 {
            compensators += 1;
            "SeriesCompensator"
        } else {
            "ACLineSegment"
        };
        let eq = b.add(class, &key, &name);
        if !description.is_empty() {
            b.text(&eq, "IdentifiedObject.description", &description);
        }
        let t1 = connect(&mut b, &mut sv, l, &key, &name, end_of(&l.node1), 1, 1, &eq);
        let t2 = connect(&mut b, &mut sv, l, &key, &name, end_of(&l.node2), 2, 2, &eq);
        b.flag(&eq, "Equipment.inService", !l.out());
        b.link(&eq, "ConductingEquipment.BaseVoltage", &bv(i1));
        match class {
            "EquivalentBranch" => {
                b.num(&eq, "EquivalentBranch.r", l.r);
                b.num(&eq, "EquivalentBranch.x", l.x);
            }
            "SeriesCompensator" => {
                b.num(&eq, "SeriesCompensator.r", l.r);
                b.num(&eq, "SeriesCompensator.x", l.x);
            }
            _ => {
                b.num(&eq, "ACLineSegment.r", l.r);
                b.num(&eq, "ACLineSegment.x", l.x);
                b.num(&eq, "ACLineSegment.bch", l.b * 1e-6);
                b.num(&eq, "ACLineSegment.gch", 0.0);
                b.num(&eq, "Conductor.length", 0.0);
            }
        }
        // A line reaching an X-node is in the X-node's `Line`, with the line
        // from the other side; any other has a `Line` of its own.
        let container = match [i1, i2].into_iter().find_map(|i| x_line.get(&i)) {
            Some(line) => line.clone(),
            None => {
                let line = b.add("Line", &format!("{key}:line"), &name);
                b.link(&line, "Line.Region", &regions[&country(i1)]);
                line
            }
        };
        b.link(&eq, "Equipment.EquipmentContainer", &container);
        limits(&mut b, &key, &name, &[(1, t1), (2, t2)], l.i_max);
    }
    if couplers > 0 {
        report.notes.push(format!(
            "{couplers} busbar coupler(s) written as retained Breakers between their nodes"
        ));
    }
    report.lose(
        coupler_impedance,
        "coupler(s) give an impedance, which a switch has no place for",
    );
    if compensators > 0 {
        report.notes.push(format!(
            "{compensators} line(s) with a negative reactance written as SeriesCompensators"
        ));
    }
    if equivalent_branches > 0 {
        report.notes.push(format!(
            "{equivalent_branches} line(s) with a negative resistance written as \
             EquivalentBranches"
        ));
    }
    let equivalent = file.lines.iter().filter(|l| l.equivalent()).count();
    if equivalent > 0 {
        report.notes.push(format!(
            "{equivalent} equivalent line(s) (status 1 or 9) written as lines, described as \
             equivalent"
        ));
    }

    // --- Transformers ---
    let regulation: HashMap<&str, &Regulation> = file
        .regulations
        .iter()
        .map(|(id, r)| (id.as_str(), r))
        .collect();
    let mut not_highest = 0;
    // Those with terminal 1 at node 2.
    let mut turned: HashSet<&str> = HashSet::new();
    let (mut clamped, mut no_steps, mut targets) = (Vec::new(), Vec::new(), Vec::new());
    let mut odd_impedance = 0usize;
    for t in &file.transformers {
        let tf = t.transformer.as_ref().expect("a ##T record");
        let key = format!("transformer:{}", t.id);
        let name = t.id.trim_end().to_string();
        let (i1, i2) = (at(&t.node1), at(&t.node2));
        if t.out() {
            out += 1;
        }
        let u1 = if tf.u1 > 0.0 { tf.u1 } else { kv[i1] };
        let u2 = if tf.u2 > 0.0 { tf.u2 } else { kv[i2] };
        let reg = regulation.get(t.id.as_str()).copied();
        let steps = |n: i32, du: f64| n > 0 && du != 0.0;
        let ratio = reg.and_then(|r| r.ratio).filter(|r| steps(r.n, r.du));
        let angle = reg.and_then(|r| r.angle).filter(|a| steps(a.n, a.du));
        if reg.is_some_and(|r| {
            r.ratio.is_some_and(|x| !steps(x.n, x.du)) || r.angle.is_some_and(|x| !steps(x.n, x.du))
        }) {
            no_steps.push(t);
        }
        if reg.is_some_and(|r| {
            r.ratio.is_some_and(|x| x.target_kv.is_some())
                || r.angle.is_some_and(|x| x.target_mw.is_some())
        }) {
            targets.push(t);
        }
        // End 1 is the higher winding. Node 1's carries the impedance, so
        // where node 2's is higher, the impedance moves across to it, scaled
        // by the squared ratio: exact unless a tap changer moves the ratio.
        let tapped = ratio.is_some() || angle.is_some();
        let mirrored = u2 > u1 && !tapped;
        if mirrored {
            turned.insert(t.id.as_str());
        }
        if u2 > u1 && tapped {
            not_highest += 1;
        }
        if !positive(t.x) || t.r < 0.0 {
            odd_impedance += 1;
        }
        let eq = b.add("PowerTransformer", &key, &name);
        let description = describe(t);
        if !description.is_empty() {
            b.text(&eq, "IdentifiedObject.description", &description);
        }
        // UCTE node 1, then node 2, as (node, UCTE side, CGMES end).
        let sides = if mirrored {
            [(i1, 1, 2), (i2, 2, 1)]
        } else {
            [(i1, 1, 1), (i2, 2, 2)]
        };
        let mut terminals: Vec<(usize, String)> = Vec::new();
        for &(i, side, end) in &sides {
            let tt = connect(&mut b, &mut sv, t, &key, &name, At::Node(i), side, end, &eq);
            terminals.push((side, tt));
        }
        b.flag(&eq, "Equipment.inService", !t.out());
        b.link(&eq, "Equipment.EquipmentContainer", &substation[&group[i1]]);
        let mut ends: Vec<String> = Vec::new();
        for (k, &(i, side, end)) in sides.iter().enumerate() {
            let id = b.add(
                "PowerTransformerEnd",
                &format!("{key}:end{side}"),
                &format!("{name} {end}"),
            );
            b.link(&id, "PowerTransformerEnd.PowerTransformer", &eq);
            b.link(&id, "TransformerEnd.Terminal", &terminals[k].1);
            b.link(&id, "TransformerEnd.BaseVoltage", &bv(i));
            b.int(&id, "TransformerEnd.endNumber", end as i64);
            b.num(
                &id,
                "PowerTransformerEnd.ratedU",
                if side == 1 { u1 } else { u2 },
            );
            if let Some(s) = tf.s.filter(|s| *s > 0.0) {
                b.num(&id, "PowerTransformerEnd.ratedS", s);
            }
            b.value(
                &id,
                "PowerTransformerEnd.connectionKind",
                "WindingConnection.Y",
            );
            b.int(&id, "PowerTransformerEnd.phaseAngleClock", 0);
            let carries = (side == 1) != mirrored;
            let scale = if mirrored { (u2 / u1).powi(2) } else { 1.0 };
            let (r, x, bb, g) = if carries {
                (
                    t.r * scale,
                    t.x * scale,
                    t.b * 1e-6 / scale,
                    tf.g * 1e-6 / scale,
                )
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            b.num(&id, "PowerTransformerEnd.r", r);
            b.num(&id, "PowerTransformerEnd.x", x);
            b.num(&id, "PowerTransformerEnd.b", bb);
            b.num(&id, "PowerTransformerEnd.g", g);
            ends.push(id);
        }
        // Node 2's end: the regulated winding.
        let regulated = &ends[1];
        let changer =
            |b: &mut Builder, class: &str, suffix: &str, n: i32, position: i32, ltc: bool| {
                let id = b.add(class, &format!("{key}:{suffix}"), &name);
                let position = position.clamp(-n, n);
                b.int(&id, "TapChanger.lowStep", -(n as i64));
                b.int(&id, "TapChanger.highStep", n as i64);
                b.int(&id, "TapChanger.neutralStep", 0);
                b.int(&id, "TapChanger.normalStep", position as i64);
                b.num(&id, "TapChanger.neutralU", u2);
                b.flag(&id, "TapChanger.ltcFlag", ltc);
                b.num(&id, "TapChanger.step", position as f64);
                b.flag(&id, "TapChanger.controlEnabled", false);
                id
            };
        if let Some(r) = ratio {
            if r.position.abs() > r.n {
                clamped.push((t, named(["n'"], [r.position.into()])));
            }
            let id = changer(&mut b, "RatioTapChanger", "ratio", r.n, r.position, true);
            b.link(&id, "RatioTapChanger.TransformerEnd", regulated);
            b.num(&id, "RatioTapChanger.stepVoltageIncrement", r.du);
        }
        if let Some(a) = angle {
            if a.position.abs() > a.n {
                clamped.push((t, named(["angle n'"], [a.position.into()])));
            }
            let quadrature = (a.theta - 90.0).abs() < 1e-9;
            let class = match (a.symmetrical, quadrature) {
                (true, true) => "PhaseTapChangerSymmetrical",
                (false, _) => "PhaseTapChangerAsymmetrical",
                (true, false) => "PhaseTapChangerTabular",
            };
            let id = changer(&mut b, class, "angle", a.n, a.position, false);
            b.link(&id, "PhaseTapChanger.TransformerEnd", regulated);
            match class {
                "PhaseTapChangerSymmetrical" | "PhaseTapChangerAsymmetrical" => {
                    b.num(&id, "PhaseTapChangerNonLinear.voltageStepIncrement", a.du);
                    // The reactance of its end, which carries none: UCTE's
                    // is the same at every step, and on node 1's winding.
                    b.num(&id, "PhaseTapChangerNonLinear.xMin", 0.0);
                    b.num(&id, "PhaseTapChangerNonLinear.xMax", 0.0);
                    if class == "PhaseTapChangerAsymmetrical" {
                        b.num(
                            &id,
                            "PhaseTapChangerAsymmetrical.windingConnectionAngle",
                            a.theta,
                        );
                    }
                }
                _ => {
                    let table = format!("{key}:angle:table");
                    let points = (-a.n..=a.n).map(|step| Point {
                        ratio: 1.0,
                        angle: symmetrical_angle(&a, step),
                        change: [0.0; 4],
                    });
                    let low = -i64::from(a.n);
                    let table = tap_table(&mut b, (&table, &name), true, low, points);
                    b.link(&id, "PhaseTapChangerTabular.PhaseTapChangerTable", &table);
                }
            }
        }
        // UCTE's current limit is node 1's winding's, as PowSyBl reads it.
        let node1 = terminals.iter().find(|(side, _)| *side == 1).cloned();
        limits(
            &mut b,
            &key,
            &name,
            &node1.into_iter().collect::<Vec<_>>(),
            t.i_max,
        );
    }
    let of_transformer = |id: &str, fields| {
        let mut record = SourceRecord::new("R", id.trim_end(), fields);
        record.reversed = turned.contains(id);
        record.at([b.id(&format!("transformer:{id}"))])
    };
    let clamped: Vec<_> = (clamped.into_iter())
        .map(|(t, fields)| of_transformer(&t.id, fields))
        .collect();
    let no_steps: Vec<_> = (no_steps.into_iter())
        .map(|t| of_transformer(&t.id, regulation_fields(regulation[t.id.as_str()])))
        .collect();
    let targets: Vec<_> = (targets.into_iter())
        .map(|t| {
            let mut fields = regulation_fields(regulation[t.id.as_str()]);
            fields.retain(|(name, _)| name == "U" || name == "P");
            of_transformer(&t.id, fields)
        })
        .collect();
    if odd_impedance > 0 {
        report.notes.push(format!(
            "{odd_impedance} transformer(s) with a negative resistance or a reactance not above \
             zero kept as the file gives them"
        ));
    }
    if not_highest > 0 {
        report.notes.push(format!(
            "{not_highest} transformer(s) whose node 2 winding is the higher kept with end 1 at \
             node 1: their tap changer moves the ratio, so the impedance can't move across"
        ));
    }
    report.lose(
        clamped,
        "tap position(s) outside their range set to its end",
    );
    report.lose(
        no_steps,
        "regulation(s) without steps (n or δu 0) not converted",
    );
    (report.source).leave_out(&mut report.notes, targets, |targets| {
        format!(
            "the targets of {targets} regulation(s) not converted: the tap changers stay at \
             their positions"
        )
    });
    let unmatched = file
        .regulations
        .iter()
        .filter(|(id, _)| !file.transformers.iter().any(|t| &t.id == id))
        .map(|(id, reg)| SourceRecord::new("R", id.trim_end(), regulation_fields(reg)))
        .collect();
    report.lose(unmatched, "##R record(s) match no transformer");
    if out > 0 {
        report.notes.push(format!(
            "{out} branch(es) out of operation kept, with their breakers open"
        ));
    }

    // --- Generation ---
    // The slack: the nodes of type 3, or else the one gridoxide's UCTE reader
    // chooses, the largest producer among the nodes holding their voltage
    // (then among all), the smallest code first. Its machine has
    // `referencePriority` 1 and takes the whole imbalance (`normalPF` 1).
    let producing = |i: usize| (-nodes[i].p_gen.unwrap_or(0.0)).max(0.0);
    let named: Vec<usize> = (0..n)
        .filter(|&i| !boundary[i] && nodes[i].kind == 3)
        .collect();
    let chosen = |holding: bool| {
        (0..n)
            .filter(|&i| !boundary[i] && producing(i) > 0.0)
            .filter(|&i| !holding || matches!(nodes[i].kind, 2 | 3))
            .max_by(|&a, &b| {
                producing(a)
                    .total_cmp(&producing(b))
                    .then_with(|| nodes[b].code.cmp(&nodes[a].code))
            })
    };
    // A node with a machine: generating, or holding its voltage.
    let has_machine = |i: usize| {
        let node = &nodes[i];
        !boundary[i]
            && (node.p_gen.unwrap_or(0.0) != 0.0
                || node.q_gen.unwrap_or(0.0) != 0.0
                || matches!(node.kind, 2 | 3))
    };
    let slack: Vec<usize> = if named.is_empty() {
        // Where nothing produces, the first machine, as gridoxide falls back
        // to its first node.
        chosen(true)
            .or_else(|| chosen(false))
            .or_else(|| (0..n).find(|&i| has_machine(i)))
            .into_iter()
            .collect()
    } else {
        named.clone()
    };
    match (named.is_empty(), slack.first()) {
        (false, _) => {}
        (true, Some(&i)) => report.notes.push(format!(
            "the file names no slack (no node of type 3): {} is, the largest generator holding \
             its voltage (or else the first), as gridoxide's UCTE reader chooses",
            code(&nodes[i].code)
        )),
        (true, None) => report
            .notes
            .push("the file names no slack, and has no generator".to_string()),
    }
    let (mut q_theta, mut equivalent_nodes, mut unlimited) = (Vec::new(), Vec::new(), 0);
    let mut dynamic = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let of_node =
            |fields| SourceRecord::new("N", code(&node.code), fields).at([&node_id[i], &tnode[i]]);
        if node.status == 1 && !node.is_x() {
            equivalent_nodes.push(of_node(crate::source::named(["status"], [1.0])));
        }
        if !node.dynamic.is_empty() {
            let mut record = of_node(node.dynamic.clone());
            if has_machine(i) {
                record
                    .objects
                    .push(b.id(&format!("gen:{}", code(&node.code))));
            }
            dynamic.push(record);
        }
        if boundary[i] {
            continue;
        }
        let name = code(&node.code);
        let (p, q) = (node.p_gen.unwrap_or(0.0), node.q_gen.unwrap_or(0.0));
        let holds = matches!(node.kind, 2 | 3);
        if node.kind == 1 {
            q_theta.push(of_node(crate::source::named(["type"], [1.0])));
        }
        if !has_machine(i) {
            continue;
        }
        let key = format!("gen:{name}");
        let class = match node.plant {
            Some('H') => "HydroGeneratingUnit",
            Some('N') => "NuclearGeneratingUnit",
            Some('W') => "WindGeneratingUnit",
            Some('L' | 'C' | 'G' | 'O') => "ThermalGeneratingUnit",
            _ => "GeneratingUnit",
        };
        // Producing positive, and the pair sorted: the file negates both.
        let sorted = |lo: Option<f64>, hi: Option<f64>| match (lo, hi) {
            (Some(a), Some(b)) => Some(((-a).min(-b), (-a).max(-b))),
            _ => None,
        };
        let (pmin, pmax) = sorted(node.p_min, node.p_max).unwrap_or((0.0, (-p).max(0.0)));
        let is_slack = slack.contains(&i);

        let sm = b.add("SynchronousMachine", &key, name);
        b.link(&sm, "Equipment.EquipmentContainer", &vl(i));
        let rated = pmax.abs().max(pmin.abs()).max(p.hypot(q));
        let (qmin, qmax) = sorted(node.q_min, node.q_max).unwrap_or_else(|| {
            unlimited += 1;
            (-UNLIMITED_Q, UNLIMITED_Q)
        });
        // UCTE's generation is negative, as CGMES's load sign has it.
        let machine = Machine {
            unit: class,
            substation: &substation[&group[i]],
            in_service: true,
            p_range: [pmin, pmax],
            p: -p,
            q_range: [qmin, qmax],
            q: -q,
            rated: [if rated > 0.0 { rated } else { 1.0 }, kv[i]],
            reference: is_slack,
        };
        machine_values(&mut b, &sm, (&key, name), &machine);
        b.flag(&sm, "Equipment.inService", true);
        if holds {
            // The voltage held, in kV: 400 on a 380 kV class is 1.0526 pu.
            let target = node.voltage.filter(|v| *v > 0.0).unwrap_or(kv[i]);
            let rc = voltage_control(
                &mut b,
                &format!("node:{name}:control"),
                &format!("{name} voltage"),
                &busbar_terminal[i],
                target,
            );
            b.link(&sm, "RegulatingCondEq.RegulatingControl", &rc);
        }
        b.flag(&sm, "RegulatingCondEq.controlEnabled", holds);
        crate::grid::terminal(&mut b, &sm, &key, 1, &node_id[i], &tnode[i], true);
    }
    if unlimited > 0 {
        report.notes.push(format!(
            "{unlimited} generator(s) without reactive limits given ±{UNLIMITED_Q} MVAr"
        ));
    }
    report.lose(
        q_theta,
        "node(s) of type 1 (Q and θ constant) read as P and Q constant",
    );
    report.lose(
        equivalent_nodes,
        "equivalent node(s) (status 1) written as ordinary nodes",
    );
    (report.source).leave_out(&mut report.notes, dynamic, |dynamic| {
        format!(
            "the primary control, short-circuit power and X/R of {dynamic} node(s) not converted"
        )
    });

    // --- Loads, and X-nodes' flows to their neighbours ---
    let mut injections = 0usize;
    for (i, node) in nodes.iter().enumerate() {
        let name = code(&node.code);
        let (pl, ql) = (node.p_load.unwrap_or(0.0), node.q_load.unwrap_or(0.0));
        let (p, q, key, label) = if boundary[i] {
            // Load and generation together, in load sign.
            let p = pl + node.p_gen.unwrap_or(0.0);
            let q = ql + node.q_gen.unwrap_or(0.0);
            (
                p,
                q,
                format!("injection:{name}"),
                format!("{name} injection"),
            )
        } else {
            (pl, ql, format!("load:{name}"), format!("{name} load"))
        };
        // Every boundary point has an injection, as an IGM's does: the flow
        // to the neighbour, 0 where the file holds both sides.
        if p == 0.0 && q == 0.0 && !boundary[i] {
            continue;
        }
        let id = if boundary[i] || p < 0.0 || q < 0.0 {
            injections += usize::from(!boundary[i]);
            let id = b.add("EquivalentInjection", &key, &label);
            b.num(&id, "EquivalentInjection.p", p);
            b.num(&id, "EquivalentInjection.q", q);
            b.flag(&id, "EquivalentInjection.regulationCapability", false);
            id
        } else {
            let id = b.add("EnergyConsumer", &key, &label);
            b.num(&id, "EnergyConsumer.p", p);
            b.num(&id, "EnergyConsumer.q", q);
            id
        };
        let container = if boundary[i] {
            x_line[&i].clone()
        } else {
            vl(i)
        };
        b.link(&id, "Equipment.EquipmentContainer", &container);
        b.flag(&id, "Equipment.inService", true);
        crate::grid::terminal(&mut b, &id, &key, 1, &node_id[i], &tnode[i], true);
    }
    if injections > 0 {
        report.notes.push(format!(
            "{injections} load(s) with a negative P or Q written as EquivalentInjections, as \
             CGMES has no negative loads"
        ));
    }
    for (block, lines) in &file.skipped {
        report.notes.push(format!("##{block} block not converted"));
        report.source.records.extend(lines.iter().cloned());
    }

    let mut description = format!("Converted from the UCTE file {stem} by cimoxide-import");
    if !file.comments.is_empty() {
        description.push_str(": ");
        description.push_str(&file.comments.join(" / "));
    }
    let header = Header {
        scenario_time: time_of(stem),
        ..Header::new("ucte", description, options)
    };
    let Finished { files, models } = b
        .finish(stem, &header, &NO_STATE)
        .map_err(|e| UcteError::Write(e.to_string()))?;
    Ok(Converted {
        files,
        notes: report.notes,
        models,
        source: report.source,
    })
}

/// The country on the far side of X-node `x` from `near`, where its code names
/// two (`XBEFR11`: BE and FR).
fn neighbour(x: &str, near: &str) -> Option<String> {
    let c: Vec<char> = x.chars().collect();
    let pair = |a: usize| -> Option<String> {
        let s: String = c.get(a..a + 2)?.iter().collect();
        s.chars().all(|ch| ch.is_ascii_uppercase()).then_some(s)
    };
    let (one, two) = (pair(1)?, pair(3)?);
    if one == near {
        Some(two)
    } else if two == near {
        Some(one)
    } else {
        None
    }
}

/// The angle of a symmetrical regulation at `step`, degrees, for a winding
/// angle other than 90°: the step adds `step·δu` % at `θ` to the voltage, half
/// on each side, so the magnitude cancels and the angle doubles, as gridoxide
/// and PowSyBl compute it.
fn symmetrical_angle(a: &AngleRegulation, step: i32) -> f64 {
    let du = step as f64 * a.du / 100.0;
    let theta = a.theta.to_radians();
    let (dx, dy) = (du * theta.cos(), du * theta.sin());
    (2.0 * (dy / 2.0).atan2(1.0 + dx)).to_degrees()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_time_from_ucte_file_names() {
        assert_eq!(
            time_of("20170322_1844_SN3_FR2").as_deref(),
            Some("2017-03-22T18:44:00Z")
        );
        assert_eq!(time_of("TestCase12Nodes"), None);
        assert_eq!(time_of("20171322_1844_SN3_FR2"), None);
    }

    #[test]
    fn a_symmetrical_angle_at_ninety_degrees_is_two_atan_of_half_the_step() {
        let a = AngleRegulation {
            du: -0.68,
            theta: 90.0,
            n: 16,
            position: 0,
            target_mw: None,
            symmetrical: true,
        };
        let want = (2.0 * (16.0 * -0.68 / 200.0f64).atan()).to_degrees();
        assert!((symmetrical_angle(&a, 16) - want).abs() < 1e-12);
    }
}
