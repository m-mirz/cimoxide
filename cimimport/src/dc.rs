//! Building blocks of DC grids that the converters share, as [`crate::grid`]
//! has those of AC grids.

use crate::build::Builder;

/// The least a converter loses, MW: CGMES has none without losses.
const LEAST_LOSS: f64 = 1e-6;

/// A `DCNode` with its topological node, at converter unit or line `container`.
pub fn node(b: &mut Builder, key: &str, name: &str, container: &str) -> [String; 2] {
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
pub fn terminal(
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

/// The `DCConverterUnit` of a converter in `substation`. `metallic` where its
/// current returns through a conductor and not through the ground.
pub fn unit(
    b: &mut Builder,
    (key, name): (&str, &str),
    substation: &str,
    metallic: bool,
) -> String {
    let id = b.add("DCConverterUnit", key, name);
    b.link(&id, "DCConverterUnit.Substation", substation);
    let mode = if metallic { "Metallic" } else { "Ground" };
    let mode = format!("DCConverterOperatingModeKind.monopolar{mode}Return");
    b.value(&id, "DCConverterUnit.operationMode", &mode);
    id
}

/// A `DCLineSegment` of `ohms` on the line `container`, rated `kv`.
pub fn segment(
    b: &mut Builder,
    (key, name): (&str, &str),
    container: &str,
    ohms: f64,
    kv: f64,
    on: bool,
) -> String {
    let id = b.add("DCLineSegment", key, name);
    b.link(&id, "Equipment.EquipmentContainer", container);
    b.flag(&id, "Equipment.inService", on);
    b.num(&id, "DCLineSegment.resistance", ohms);
    // Only transients need them.
    b.num(&id, "DCLineSegment.inductance", 0.0);
    b.num(&id, "DCLineSegment.capacitance", 0.0);
    b.num(&id, "DCConductingEquipment.ratedUdc", kv);
    id
}

/// A `DCGround` without resistance.
pub fn ground(
    b: &mut Builder,
    (key, name): (&str, &str),
    container: &str,
    kv: f64,
    on: bool,
) -> String {
    let id = b.add("DCGround", key, name);
    b.link(&id, "Equipment.EquipmentContainer", container);
    b.flag(&id, "Equipment.inService", on);
    b.num(&id, "DCGround.r", 0.0);
    b.num(&id, "DCConductingEquipment.ratedUdc", kv);
    id
}

/// The node a converter returns its current to, with the ground at it.
pub fn grounded_node(
    b: &mut Builder,
    (key, name): (&str, &str),
    container: &str,
    kv: f64,
    on: bool,
) -> [String; 2] {
    let node = node(b, &format!("{key}:node"), name, container);
    let id = ground(b, (key, name), container, kv, on);
    terminal(b, "DCTerminal", (key, 1), (&id, name), &node, on);
    node
}

/// Which pole of its converter an `ACDCConverterDCTerminal` is: `positive` or
/// `negative`.
pub fn polarity(b: &mut Builder, terminal: &str, pole: &str) {
    let pole = format!("DCPolarityKind.{pole}");
    b.value(terminal, "ACDCConverterDCTerminal.polarity", &pole);
}

/// The nodes that DC lines join, by their topological ones.
pub fn island<'a>(
    b: &mut Builder,
    (key, name): (&str, &str),
    nodes: impl IntoIterator<Item = &'a String>,
) {
    let id = b.add("DCTopologicalIsland", key, name);
    for node in nodes {
        b.link(&id, "DCTopologicalIsland.DCTopologicalNodes", node);
    }
}

/// Where a converter works. Power is what it takes from the AC grid, in MW and
/// Mvar.
pub struct Operation {
    pub p: f64,
    pub q: f64,
    /// Volts of the DC side, kV: rated, and now.
    pub rated: f64,
    pub volts: f64,
    pub amps: f64,
    /// Volts of the AC side, kV.
    pub ac_volts: f64,
    /// MVA.
    pub base: f64,
    /// MW: without a current, and now.
    pub idle_loss: f64,
    pub loss: f64,
}

/// What every converter has. One that is not `on` keeps its targets, and has no
/// power or current.
pub fn converter_values(b: &mut Builder, id: &str, o: &Operation, on: bool) {
    let now = |v: f64| if on { v } else { 0.0 };
    for (attr, value) in [
        ("baseS", o.base),
        ("ratedUdc", o.rated),
        ("idleLoss", o.idle_loss.max(LEAST_LOSS)),
        ("poleLossP", now(o.loss).max(LEAST_LOSS)),
        ("p", now(o.p)),
        ("q", now(o.q)),
        ("targetPpcc", o.p),
        ("targetUdc", o.volts),
        ("idc", now(o.amps)),
        ("udc", o.volts),
        ("uc", o.ac_volts),
    ] {
        b.num(id, &format!("ACDCConverter.{attr}"), value);
    }
}

/// What a `VsConverter` has besides: the kinds of its control of the active and
/// of the reactive power.
pub fn source_values(b: &mut Builder, id: &str, o: &Operation, active: &str, reactive: &str) {
    b.num(id, "VsConverter.uv", o.ac_volts);
    b.num(id, "VsConverter.delta", 0.0);
    b.num(id, "VsConverter.targetQpcc", o.q);
    let active = format!("VsPpccControlKind.{active}");
    b.value(id, "VsConverter.pPccControl", &active);
    let reactive = format!("VsQpccControlKind.{reactive}");
    b.value(id, "VsConverter.qPccControl", &reactive);
}
