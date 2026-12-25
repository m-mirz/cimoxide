// The grid view's page: draws `cimoxide/grid` with Cytoscape.js, coloured by
// voltage or by the SV's state, in VS Code's theme colours; and,
// double-clicking a substation, what it holds (`cimoxide/substation`). A
// diagram that draws substations out is shown as drawn (`cimoxide/page`, page.ts).

import cytoscape, { Core, ElementDefinition, NodeSingular, EdgeSingular } from "cytoscape";
import { drawnSymbol, Symbol, symbolSvg } from "../symbols";
import { messageOf, plural } from "../text";
import { keepDecluttered } from "./declutter";
import { follow, Piece, together } from "./move";
import { Page, PageItem, PageView, pieces, slack } from "./page";
import { panFromNodes, panWithOtherButtons } from "./pan";
import { cytoscapeWheel, zoomOf, zoomSpeeds } from "./wheel";

type ValuesShown = "all" | "exceptions" | "off";
declare function acquireVsCodeApi(): { postMessage(msg: unknown): void; getState(): { valuesShown?: ValuesShown } | undefined; setState(state: { valuesShown?: ValuesShown }): void };
const vscode = acquireVsCodeApi();

interface Findings {
  violation: number;
  warning: number;
  info: number;
}

interface Location {
  uri: string;
  range: unknown;
}

interface GridNode {
  id: string;
  label: string;
  kind: string;
  region: string | null;
  kV: number[];
  equipment: Record<string, number>;
  findings: Findings;
  location: Location | null;
}

interface GridEdge {
  id: string;
  label: string;
  class: string;
  source: string;
  target: string;
  kV: number | null;
  findings: Findings;
  location: Location | null;
}

/** Positions from one DL diagram or one GL coordinate system, as written. */
interface Layout {
  id: string;
  name: string;
  kind: "diagram" | "geographic";
  flipY: boolean;
  nodes: Record<string, [number, number]>;
  /** Edge id → its route, from its source's end to its target's. */
  edges: Record<string, [number, number][]>;
  /** Node id → its width and height, where the layout sizes it (a busbar across its bays). */
  sizes?: Record<string, [number, number]>;
  /** Pixels per unit, for positions drawn as they are; else they are scaled to the scene's size. */
  unit?: number | null;
  /** Edge id → how many line spacings aside it runs from its route, left of its way (negative: right). */
  tracks?: Record<string, number>;
}

/** How far apart, in pixels, lines sharing a stretch run: the widest line and a gap. */
const TRACK = 5;

/**
 * `points` (on the screen) drawn `by` pixels to the left of their way (negative: right), corners
 * mitred so that each piece stays parallel to its own; the ends joined back to where they were.
 */
function aside(points: Point[], by: number): Point[] {
  if (!by || points.length < 2) return points;
  const normals = points.slice(1).map((p, i) => {
    const [dx, dy] = [p.x - points[i].x, p.y - points[i].y];
    const l = Math.hypot(dx, dy) || 1;
    return { x: -dy / l, y: dx / l };
  });
  const shifted = points.map((p, i) => {
    const [a, b] = [normals[Math.max(0, i - 1)], normals[Math.min(normals.length - 1, i)]];
    const k = by / (1 + a.x * b.x + a.y * b.y);
    return { x: p.x + (a.x + b.x) * k, y: p.y + (a.y + b.y) * k };
  });
  return [points[0], ...shifted, points[points.length - 1]];
}

interface Grid {
  files: string[];
  nodes: GridNode[];
  edges: GridEdge[];
  elsewhere: Findings;
  layouts: Layout[];
  /** The automatic layout, computed by the server. */
  auto: Layout | null;
  /** The state the set's SV publishes, over the grid; `null` without one. */
  state?: Overlay | null;
  /** The diagrams that can be shown as drawn, by layout id: how many substations each draws out. */
  pages?: Record<string, number>;
}

/** A state of the grid, by what the grid draws: as a power flow overlays it. */
interface Overlay {
  /** Each grid node's lowest and highest voltage, p.u. */
  nodes: Record<string, { min: number; max: number }>;
  /** By topological and connectivity node. */
  voltages: Record<string, { pu: number; kV: number; deg: number }>;
  /** By equipment: each terminal's flow into it (MW, Mvar), its current, and the highest loading against a PATL, %. */
  flows: Record<string, { ends: { terminal: string; p: number; q: number; amps: number | null; loading: number | null }[]; loading: number | null; towards?: string | null }>;
}

/** Equipment, or a connectivity node (`junction`), inside a substation. */
interface Item {
  id: string;
  label: string;
  class: string;
  junction: boolean;
  /** Its voltage level's id. */
  group: string | null;
  open: boolean | null;
  inService: boolean | null;
  /** The other grid nodes the equipment reaches. */
  far: { id: string; label: string; kind: string }[];
  findings: Findings;
  location: Location | null;
}

/** What a substation holds: its items by voltage level, and the terminals linking them. */
interface Inside {
  id: string;
  label: string;
  region: string | null;
  kV: number[];
  /** Findings on the substation that no item stands for. */
  findings: Findings;
  location: Location | null;
  groups: { id: string; label: string; kV: number | null }[];
  items: Item[];
  links: { id: string; source: string; target: string; connected: boolean | null }[];
  layouts: Layout[];
  /** The automatic layout, a single-line diagram, computed by the server. */
  auto: Layout | null;
}

type Point = { x: number; y: number };

/** The layout picked in this panel for the grid, and for substations: a layout id, or "auto". */
const chosen: { grid?: string; inside?: string } = {};
/** Whether what the diagram picked draws is laid out automatically, not as it has it. */
const relaid = { grid: false, inside: false };
/** The grid's diagrams so laid out, by layout id, once asked for. */
const schematics = new Map<string, Layout>();

let cy: Core | undefined;
let grid: Grid | undefined;
/** The substation shown, if any; else the grid. */
let inside: Inside | undefined;
/** What the scene is coloured by: voltage levels, or the SV's state where the set has one. */
let colourBy: "voltage" | "state" = "voltage";
/** The SV's values beside what they describe: all, only those that need attention (loaded from 80 %, 5 % off nominal), or none. */
let valuesShown: ValuesShown = vscode.getState()?.valuesShown ?? "exceptions";
/** The grid's viewport when a substation was opened, to return to. */
let gridView: { zoom: number; pan: Point; selected: string } | undefined;

const style = document.createElement("style");
style.textContent = `
  html, body { height: 100%; margin: 0; padding: 0; overflow: hidden; }
  body { display: flex; flex-direction: column; color: var(--vscode-foreground); background: var(--vscode-editor-background);
         font-family: var(--vscode-font-family); font-size: var(--vscode-font-size); }
  #bar { display: flex; flex-wrap: wrap; gap: 6px 12px; align-items: center; padding: 6px 10px; border-bottom: 1px solid var(--vscode-panel-border); }
  #hover { position: fixed; z-index: 5; max-width: 280px; padding: 4px 8px; pointer-events: none; display: none;
           color: var(--vscode-editorHoverWidget-foreground); background: var(--vscode-editorHoverWidget-background);
           border: 1px solid var(--vscode-editorHoverWidget-border); }
  #hover div { color: var(--vscode-descriptionForeground); }
  #layout, #colour, #values { color: var(--vscode-dropdown-foreground); background: var(--vscode-dropdown-background);
            border: 1px solid var(--vscode-dropdown-border, transparent); padding: 2px 4px; }
  #search { flex: 0 1 220px; min-width: 80px; box-sizing: border-box; color: var(--vscode-input-foreground); background: var(--vscode-input-background);
            border: 1px solid var(--vscode-input-border, transparent); padding: 3px 6px; }
  #back { display: none; color: var(--vscode-button-secondaryForeground); background: var(--vscode-button-secondaryBackground);
          border: none; padding: 3px 10px; cursor: pointer; }
  #back:hover { background: var(--vscode-button-secondaryHoverBackground); }
  /* One line, however narrow: the key first, the summary cut short. */
  #foot { display: flex; gap: 16px; align-items: center; padding: 3px 10px; white-space: nowrap; overflow: hidden;
          border-top: 1px solid var(--vscode-panel-border); color: var(--vscode-descriptionForeground); font-size: 0.9em; }
  #legend { display: flex; gap: 12px; flex: 0 1 auto; min-width: 0; overflow: hidden; }
  #legend span { flex: none; }
  #legend i { display: inline-block; width: 14px; height: 3px; margin: 0 5px 3px 0; }
  #legend i.dot { width: 9px; height: 9px; border-radius: 5px; margin-bottom: -1px; }
  #summary { flex: 1 1 0; min-width: 0; overflow: hidden; text-overflow: ellipsis; text-align: right; }
  #summary button { padding: 0; border: none; background: none; font: inherit; cursor: pointer; color: var(--vscode-textLink-foreground); }
  #help { flex: none; cursor: help; }
  #stage { flex: 1; min-height: 0; position: relative; }
  #graph, #page { position: absolute; inset: 0; }
  #page { display: none; background: var(--vscode-editor-background); }
  #drawn, #relaid { white-space: nowrap; }
  /* Over the drawing, and only for what is selected. */
  #info { display: none; position: absolute; z-index: 4; top: 8px; right: 8px; box-sizing: border-box; width: 260px;
          max-width: calc(100% - 16px); max-height: calc(100% - 16px); overflow: auto; padding: 6px 10px 10px;
          color: var(--vscode-editorWidget-foreground); background: var(--vscode-editorWidget-background, var(--vscode-editor-background));
          border: 1px solid var(--vscode-editorWidget-border, var(--vscode-panel-border)); }
  #info h3 { margin: 2px 20px 2px 0; overflow-wrap: anywhere; font-size: 1.1em; }
  #info .sub { color: var(--vscode-descriptionForeground); margin-bottom: 8px; }
  #info table { border-collapse: collapse; width: 100%; }
  #info td { padding: 1px 4px 1px 0; vertical-align: top; }
  #info td.n { text-align: right; }
  #info button { margin: 10px 6px 0 0; color: var(--vscode-button-foreground); background: var(--vscode-button-background);
                 border: none; padding: 4px 10px; cursor: pointer; }
  #info button:hover { background: var(--vscode-button-hoverBackground); }
  #info button.close { position: absolute; top: 4px; right: 4px; margin: 0; padding: 2px 7px; color: inherit; background: none; }
  #info button.close:hover { background: var(--vscode-toolbar-hoverBackground); }
  #edit { display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }
  #edit button { color: var(--vscode-button-secondaryForeground); background: var(--vscode-button-secondaryBackground);
          border: none; padding: 3px 10px; cursor: pointer; flex: none; }
  #edit button:hover { background: var(--vscode-button-secondaryHoverBackground); }
  #edit .hint { color: var(--vscode-descriptionForeground); }
  #edit .failed { color: var(--vscode-errorForeground); }
  .violation { color: var(--vscode-errorForeground); }
  .warning { color: var(--vscode-editorWarning-foreground); }
  .info { color: var(--vscode-editorInfo-foreground); }
`;
document.head.appendChild(style);

/** A theme colour, read from VS Code's CSS variables. */
function colour(name: string, fallback: string): string {
  return getComputedStyle(document.body).getPropertyValue(name).trim() || fallback;
}

function worst(f: Findings): string {
  return f.violation ? "violation" : f.warning ? "warning" : f.info ? "info" : "none";
}

function total(f: Findings): number {
  return f.violation + f.warning + f.info;
}

/** The theme's colours the drawing uses. */
const theme = () => ({
  text: colour("--vscode-foreground", "#cccccc"),
  background: colour("--vscode-editor-background", "#1e1e1e"),
  focus: colour("--vscode-focusBorder", "#007fd4"),
  /** What has no voltage or state to colour it by. */
  grey: colour("--vscode-descriptionForeground", "#8b8b8b"),
});

/** Voltage bands, coloured as grid maps colour them (in the theme's chart colours). */
const BANDS: [string, number, string, string][] = [
  ["v300", 300, "--vscode-charts-red", "#e5534b"],
  ["v200", 200, "--vscode-charts-green", "#57ab5a"],
  ["v100", 100, "--vscode-charts-blue", "#539bf5"],
  ["v30", 30, "--vscode-charts-purple", "#b083f0"],
];

function band(kV: number | null | undefined): string {
  return kV == null ? "none" : BANDS.find(([, min]) => kV >= min)?.[0] ?? "none";
}

/** The colour of a band; grey for `none`. */
function bandColour(name: string): string {
  const b = BANDS.find(([n]) => n === name);
  return b ? colour(b[2], b[3]) : theme().grey;
}

/** A voltage's band: within 5 % of nominal, within 10 %, or beyond. */
function voltageBand(min: number, max: number): "ok" | "warn" | "bad" {
  const off = Math.max(Math.abs(min - 1), Math.abs(max - 1));
  return off <= 0.05 ? "ok" : off <= 0.1 ? "warn" : "bad";
}

/** A loading's band: below 80 % of its PATL, up to it, or past it; `unknown` without a limit. */
function loadingBand(loading: number | null): "ok" | "warn" | "bad" | "unknown" {
  return loading === null ? "unknown" : loading < 80 ? "ok" : loading <= 100 ? "warn" : "bad";
}

const STATE_COLOURS: Record<string, [string, string]> = {
  ok: ["--vscode-testing-iconPassed", "#73c991"],
  warn: ["--vscode-editorWarning-foreground", "#cca700"],
  bad: ["--vscode-errorForeground", "#f14c4c"],
};

/** How the state colours the scene: by `pf`, which only a state sets. */
function stateBands(): cytoscape.StylesheetJson {
  const { text, background, grey } = theme();
  return [
    ...Object.entries(STATE_COLOURS).flatMap(([b, [v, fb]]) => {
      const c = colour(v, fb);
      return [
        { selector: `node[kind != "symbol"][kind != "group"][pf = "${b}"]`, style: { "background-color": c } },
        { selector: `node[kind = "symbol"][pf = "${b}"]`, style: { "underlay-color": c, "underlay-opacity": 0.45, "underlay-padding": 4, "underlay-shape": "ellipse" } },
        { selector: `edge[pf = "${b}"]`, style: { "line-color": c, "mid-target-arrow-color": c, "mid-source-arrow-color": c } },
      ];
    }),
    { selector: '[pf = "none"], [pf = "unknown"]', style: { "background-color": grey, "line-color": grey } },
    { selector: '[pf = "none"]', style: { opacity: 0.5 } },
    {
      selector: "edge[flowLabel]",
      style: {
        label: "data(flowLabel)", "font-size": 7, color: text, "text-rotation": "autorotate",
        "text-outline-color": background, "text-outline-width": 2, "min-zoomed-font-size": 6,
      },
    },
  ] as cytoscape.StylesheetJson;
}

/** What a scene's element shows of a state: its band, and a line of text. `null` if nothing. */
function stateOf(id: string, kind: string | undefined, o: Overlay): { band: string; text: string } | null {
  const pu = (x: number) => x.toFixed(3);
  const flow = (f: Overlay["flows"][string] | undefined) => {
    if (!f) return null;
    const p = Math.max(...f.ends.map((e) => Math.abs(e.p)));
    return { band: loadingBand(f.loading), text: f.loading === null ? `${p.toFixed(0)} MW` : `${f.loading.toFixed(0)} %` };
  };
  if (id.startsWith("e:")) return flow(o.flows[objectOf(id)]);
  if (kind === "substation" || kind === "boundary") {
    const v = o.nodes[id];
    return v ? { band: voltageBand(v.min, v.max), text: v.min === v.max ? `${pu(v.min)} pu` : `${pu(v.min)}–${pu(v.max)} pu` } : null;
  }
  if (kind === "junction" || kind === "busbar") {
    const v = o.voltages[id];
    return v ? { band: voltageBand(v.pu, v.pu), text: `${pu(v.pu)} pu` } : null;
  }
  if (kind === "symbol") return flow(o.flows[id]);
  return null;
}

/** The object an element of the scene stands for: an edge's id is marked, and numbered past two ends. */
const objectOf = (id: string) => id.replace(/^e:/, "").split("#")[0];

/** An element's state, for the details. */
function stateHtml(id: string): string {
  const lines = stateLines(id);
  return lines.length ? `<div class="sub" style="margin-top:8px">From the SV:</div>${lines.map((l) => `<div>${escape(l)}</div>`).join("")}` : "";
}

/** An element's state, as lines of text. */
function stateLines(id: string): string[] {
  const o = grid?.state;
  if (!o) return [];
  const lines: string[] = [];
  const v = o.nodes[id] ?? (o.voltages[id] ? { min: o.voltages[id].pu, max: o.voltages[id].pu } : undefined);
  if (v) lines.push(v.min === v.max ? `Voltage ${v.min.toFixed(4)} p.u.` : `Voltage ${v.min.toFixed(4)} to ${v.max.toFixed(4)} p.u.`);
  const kv = o.voltages[id];
  if (kv) lines.push(`${kv.kV.toFixed(2)} kV, ${kv.deg.toFixed(2)}°`);
  for (const [i, e] of (o.flows[id]?.ends ?? []).entries()) {
    const amps = e.amps === null ? "" : `, ${e.amps.toFixed(0)} A`;
    const loading = e.loading === null ? "" : `, ${e.loading.toFixed(1)} % of its PATL`;
    lines.push(`End ${i + 1}: ${e.p.toFixed(1)} MW, ${e.q.toFixed(1)} Mvar into it${amps}${loading}`);
  }
  return lines;
}

/** The state shown: the SV's, if the set has one and it is chosen. */
function shownState(): Overlay | null {
  return colourBy === "state" ? grid?.state ?? null : null;
}

/** The value to write beside something, by what is asked for: all, or only what needs attention. */
function shownValue(of: (o: Overlay) => { band: string; text: string } | null): string | null {
  const v = grid?.state && valuesShown !== "off" ? of(grid.state) : null;
  return v && (valuesShown === "all" || v.band === "warn" || v.band === "bad") ? v.text : null;
}

/**
 * Colours the scene by the SV's state, or as drawn; and, apart from that, adds its values to the
 * labels: each element keeps its own label as `base`, a value adds a line to it; on an edge, a
 * label of its own.
 */
function paintState(): void {
  if (!cy) return;
  const on = shownState();
  cy.batch(() => {
    cy?.elements().forEach((el) => {
      if (el.data("base") === undefined) el.data("base", el.data("label") ?? "");
      const base = el.data("base") as string;
      const kind = el.data("kind") as string | undefined;
      const band = on ? stateOf(el.id(), kind, on) : null;
      if (on && kind !== "group" && !el.id().startsWith("t:")) el.data("pf", band?.band ?? "none");
      else el.removeData("pf");
      const value = shownValue((o) => stateOf(el.id(), kind, o));
      if (el.group() === "edges") {
        if (value) el.data("flowLabel", value);
        else el.removeData("flowLabel");
        // With its value, which way its power flows.
        const arrow = value && grid?.state && el.id().startsWith("e:") ? arrowOf(el.id(), el.data("source"), el.data("target"), grid.state) : null;
        if (arrow) el.data("arrow", arrow);
        else el.removeData("arrow");
      } else el.data("label", value ? (base ? `${base}\n${value}` : value) : base);
    });
  });
  // Data removed does not restyle what was matched on it (`edge[flowLabel]`, `[pf]`).
  cy.style().update();
  pageView.repaint();
  paintLegend();
  const pick = document.getElementById("colour") as HTMLSelectElement;
  pick.style.display = grid?.state ? "" : "none";
  pick.value = colourBy;
  const shown = document.getElementById("values") as HTMLSelectElement;
  shown.style.display = grid?.state ? "" : "none";
  shown.value = valuesShown;
}

/** The key to the colours, below the drawing: the voltage bands, or the state's. */
function paintLegend(): void {
  const entry = (c: string, text: string, title = "", dot = "") => `<span title="${title}"><i${dot} style="background:${c}"></i>${text}</span>`;
  const { grey } = theme();
  const state = (b: string, text: string, title: string) => entry(colour(...STATE_COLOURS[b]), text, title, ' class="dot"');
  (document.getElementById("legend") as HTMLElement).innerHTML = (shownState()
    ? [
        state("ok", "normal", "Voltage within 5 % of nominal, loaded below 80 % of its PATL"),
        state("warn", "near a limit", "Voltage within 10 % of nominal, loaded up to its PATL"),
        state("bad", "beyond", "Voltage more than 10 % off nominal, loaded above its PATL"),
        entry(grey, "unknown", "Not in the SV, or no limit", ' class="dot"'),
      ]
    : [
        ...BANDS.map(([b, min], i) => entry(bandColour(b), `${i ? `${min}–${BANDS[i - 1][1]}` : `≥ ${min}`} kV`)),
        entry(grey, "other", "Lower, or unknown"),
      ]
  ).join("");
}

/** A line's width by its voltage band: the backbone stands out, the distribution recedes. */
const LINE_WIDTH: Record<string, number> = { v300: 3.2, v200: 2.2, v100: 1.4, v30: 0.9, none: 0.8 };

/** Where a state's arrow on grid edge `id` (`e:…`) points: to its `target`, its `source`, or nowhere. */
function arrowOf(id: string, source: string, target: string, o: Overlay): "source" | "target" | null {
  const towards = o.flows[objectOf(id)]?.towards;
  return towards === target ? "target" : towards === source ? "source" : null;
}

function gridElements(g: Grid): ElementDefinition[] {
  const nodes = g.nodes.map((n) => {
    const size = Object.values(n.equipment).reduce((a, b) => a + b, 0);
    // A substation as a box, as tall as it holds, a little wider for each voltage level more.
    const height = Math.min(16, 7 + 1.1 * Math.sqrt(size));
    return {
      group: "nodes" as const,
      data: {
        id: n.id, label: n.label, kind: n.kind === "Substation" ? "substation" : "boundary", sev: worst(n.findings),
        size: height, width: height + 5 * Math.max(0, Math.min(3, n.kV.length - 1)), band: band(n.kV[0]),
      },
    };
  });
  const edges = g.edges.map((e) => ({
    group: "edges" as const,
    data: {
      id: `e:${e.id}`, source: e.source, target: e.target, label: e.label, sev: worst(e.findings), band: band(e.kV),
      width: LINE_WIDTH[band(e.kV)],
    },
  }));
  return [...nodes, ...edges];
}

/**
 * How much an item's name matters inside its substation, so that the more it does, the sooner it
 * is named as one zooms in: a busbar, a line or a transformer (`main`), other equipment, a switch,
 * a connectivity node.
 */
function roleOf(it: Item, symbol: string): "main" | "equipment" | "switch" | "node" {
  if (it.junction) return "node";
  if (it.class === "BusbarSection" || it.far.length || /^transformer/.test(symbol)) return "main";
  return it.open !== null ? "switch" : "equipment";
}

/** How an item is drawn: a connectivity node as a dot, a busbar as a bar, the rest as a symbol. */
function kindOf(it: Item): string {
  if (it.junction) return "junction";
  if (!it.far.length && it.class === "BusbarSection") return "busbar";
  return "symbol";
}

/** An item's symbol: by its class, and a switch by its state; equipment reaching another node, a line. */
function insideElements(s: Inside): ElementDefinition[] {
  const kV = new Map(s.groups.map((g) => [g.id, g.kV]));
  const bandOf = new Map(s.items.map((it) => [it.id, it.group ? band(kV.get(it.group)) : "none"]));
  const terminals = new Map<string, number>();
  for (const l of s.links) terminals.set(l.source, (terminals.get(l.source) ?? 0) + 1);
  // Equipment in no voltage level (a line, in its Line): the level of the node it ends at.
  for (const l of s.links) {
    if (bandOf.get(l.source) === "none" && bandOf.get(l.target) !== "none") bandOf.set(l.source, bandOf.get(l.target) as string);
  }
  const groups = s.groups.map((g) => ({
    group: "nodes" as const,
    data: {
      id: `g:${g.id}`, kind: "group", sev: "none", band: band(g.kV),
      // A level is often named by its voltage: "400.0".
      label: g.kV === null ? g.label : Number(g.label) === g.kV ? `${g.kV} kV` : `${g.label} · ${g.kV} kV`,
    },
  }));
  const items = s.items.map((it) => {
    // Equipment reaching another node: a line.
    const symbol = it.far.length ? "line" : drawnSymbol(it.class, it.open, terminals.get(it.id) ?? 0);
    return {
      group: "nodes" as const,
      data: {
        id: it.id, label: it.label, kind: kindOf(it), symbol, role: roleOf(it, symbol),
        sev: worst(it.findings), parent: it.group ? `g:${it.group}` : undefined,
        // A transformer joins levels: no one level's colour.
        band: /^transformer/.test(symbol) ? "none" : bandOf.get(it.id),
      },
      classes: it.inService === false ? "out" : "",
    };
  });
  const links = s.links.map((l) => ({
    group: "edges" as const,
    data: { id: `t:${l.id}`, source: l.source, target: l.target, sev: "none", width: 1, band: bandOf.get(l.target) },
    classes: l.connected === false ? "disconnected" : "",
  }));
  return [...groups, ...items, ...links];
}

function stylesheet(): cytoscape.StylesheetJson {
  const { text: fg, background: bg, grey: fill, focus } = theme();
  // Each voltage band's colour, on what `prop` paints of `selector`.
  const byBand = (selector: string, ...props: string[]) =>
    BANDS.map(([b]) => ({
      selector: `${selector}[band = "${b}"]`,
      style: Object.fromEntries(props.map((p) => [p, bandColour(b)])),
    }));
  const shape = (kind: string, shape: string, width: number, height = width) =>
    ({ selector: `node[kind = "${kind}"]`, style: { shape, width, height, "font-size": 7 } });
  return [
    {
      selector: "node",
      style: {
        label: "data(label)", color: fg, "font-size": 9, "text-valign": "bottom", "text-margin-y": 2, "text-wrap": "wrap",
        // Legible over the lines it sits on.
        "text-outline-color": bg, "text-outline-width": 2, "text-outline-opacity": 0.85,
        width: "data(size)", height: "data(size)", "background-color": fill, "border-width": 0,
        "min-zoomed-font-size": 7,
      },
    },
    // The grid: a substation as a rounded box in its highest voltage's colour; its name the larger
    // the higher its voltage, a lower one's quieter.
    {
      selector: 'node[kind = "substation"]',
      style: { shape: "round-rectangle", width: "data(width)", "font-size": 7, "text-opacity": 0.75 },
    },
    { selector: 'node[kind = "substation"][band = "v300"]', style: { "font-size": 10, "font-weight": "bold", "text-opacity": 1 } },
    { selector: 'node[kind = "substation"][band = "v200"]', style: { "font-size": 9, "text-opacity": 1 } },
    { selector: 'node[kind = "substation"][band = "v100"]', style: { "font-size": 8, "text-opacity": 0.9 } },
    ...byBand('node[kind = "substation"]', "background-color"),
    { selector: 'node[kind = "boundary"]', style: { shape: "diamond", width: 7, height: 7, "font-size": 6, "text-opacity": 0.7 } },
    // Inside a substation: voltage levels as boxes, and a shape for each kind of equipment.
    {
      selector: 'node[kind = "group"]',
      style: {
        shape: "round-rectangle", "background-color": fill, "background-opacity": 0.05, "border-width": 1, "border-color": fill,
        "border-opacity": 0.6, "text-valign": "top", "text-margin-y": -3, "font-size": 10, padding: "12px",
      },
    },
    ...byBand('node[kind = "group"]', "border-color", "background-color", "color"),
    shape("junction", "ellipse", 4),
    shape("busbar", "rectangle", 36, 4),
    { selector: 'node[kind = "junction"]', style: { "font-size": 6, "text-opacity": 0.7 } },
    // Named as one zooms in, what matters most first: a busbar, line or transformer from the
    // start, other equipment soon, a switch or a node close up.
    { selector: 'node[role = "main"]', style: { "font-size": 8, "min-zoomed-font-size": 6 } },
    { selector: 'node[role = "switch"]', style: { "font-size": 6.5, "min-zoomed-font-size": 9 } },
    { selector: 'node[role = "node"]', style: { "min-zoomed-font-size": 10 } },
    ...byBand('node[kind = "junction"]', "background-color"),
    ...byBand('node[kind = "busbar"]', "background-color"),
    // Equipment: its symbol, in its voltage's colour, on a transparent disc
    // (which carries the selection).
    {
      selector: 'node[kind = "symbol"]',
      style: {
        shape: "ellipse", width: 16, height: 16, "font-size": 7, "background-opacity": 0, "background-fit": "contain",
        "background-clip": "none",
        "background-image": (ele: cytoscape.NodeSingular) =>
          `data:image/svg+xml;utf8,${encodeURIComponent(symbolSvg(ele.data("symbol") as Symbol, bandColour(ele.data("band")), 32))}`,
      },
    },
    { selector: 'node[symbol ^= "transformer"]', style: { width: 18, height: 18 } },
    // Drawn as a single-line diagram: labels beside the bays' columns, a busbar's above it.
    {
      selector: 'node.drawn[kind = "symbol"], node.drawn[kind = "junction"]',
      style: { "text-halign": "right", "text-valign": "center", "text-margin-x": 3, "text-margin-y": 0 },
    },
    { selector: 'node.drawn[kind = "busbar"]', style: { "text-valign": "top", "text-margin-y": -2 } },
    // Bays in rows beside upright busbars: names below, clear of the next one in the row.
    {
      selector: 'node.drawn.across[kind = "symbol"], node.drawn.across[kind = "junction"]',
      style: { "text-halign": "center", "text-valign": "bottom", "text-margin-x": 0, "text-margin-y": 2 },
    },
    { selector: 'node.drawn.across[kind = "busbar"]', style: { "text-valign": "top", "text-halign": "center" } },
    { selector: "node.onbar", style: { "text-opacity": 0 } },
    // Set off from the lines it joins. Findings are the CIM Model view's to show, not the grid's.
    { selector: 'node[kind = "substation"]', style: { "border-width": 1.5, "border-color": bg } },
    { selector: "node.out", style: { opacity: 0.45, "border-style": "dashed" } },
    {
      selector: "edge",
      style: { width: "data(width)", "curve-style": "bezier", "line-color": fill, opacity: 0.9 },
    },
    ...byBand("edge", "line-color", "mid-target-arrow-color", "mid-source-arrow-color"),
    // Distribution recedes behind the backbone.
    { selector: 'edge[band = "v30"], edge[band = "none"]', style: { opacity: 0.6 } },
    // Which way active power flows, where its values are shown.
    { selector: 'edge[arrow = "target"]', style: { "mid-target-arrow-shape": "triangle", "arrow-scale": 1.1 } },
    { selector: 'edge[arrow = "source"]', style: { "mid-source-arrow-shape": "triangle", "arrow-scale": 1.1 } },
    { selector: "edge.disconnected", style: { "line-style": "dashed" } },
    { selector: "node:selected", style: { "background-color": focus, "background-opacity": 1 } },
    { selector: 'node[kind = "group"]:selected', style: { "background-opacity": 0.15 } },
    { selector: 'node[kind = "symbol"]:selected', style: { "background-opacity": 0.3 } },
    { selector: "edge:selected", style: { "line-color": focus, opacity: 1 } },
    ...stateBands(),
    // A label that would crowd one that matters more (declutter.ts).
    { selector: ".crowded", style: { "text-opacity": 0 } },
    { selector: ".dim", style: { opacity: 0.15 } },
    { selector: ".away", style: { display: "none" } },
  ] as cytoscape.StylesheetJson;
}

/** The findings there are, by severity, each count as `write` has it. */
function counts(f: Findings, write = (text: string, _severity: string) => text): string {
  const texts = { violation: plural(f.violation, "violation"), warning: plural(f.warning, "warning"), info: `${f.info} info` };
  return (["violation", "warning", "info"] as const).filter((s) => f[s]).map((s) => write(texts[s], s)).join(", ") || "no findings";
}

function sum(fs: Findings[], start: Findings): Findings {
  return fs.reduce((a, x) => ({ violation: a.violation + x.violation, warning: a.warning + x.warning, info: a.info + x.info }), { ...start });
}

const NONE: Findings = { violation: 0, warning: 0, info: 0 };

function gridSummary(g: Grid): string {
  const subs = g.nodes.filter((n) => n.kind === "Substation").length;
  const all = sum([...g.nodes, ...g.edges].map((x) => x.findings), g.elsewhere);
  const points = g.nodes.length - subs;
  const elsewhere = total(g.elsewhere);
  return `${plural(subs, "substation")}, ${points ? `${plural(points, "boundary point")}, ` : ""}${plural(g.edges.length, "connection")} · ` +
    `${counts(all)}${elsewhere ? ` (${elsewhere} not on the grid)` : ""}`;
}

function insideSummary(s: Inside): string {
  const equipment = s.items.filter((it) => !it.junction);
  const switches = equipment.filter((it) => it.open !== null);
  const open = switches.filter((it) => it.open).length;
  const all = sum(s.items.map((it) => it.findings), s.findings);
  return `${equipment.length} equipment, ${plural(s.items.length - equipment.length, "node")}, ` +
    `${plural(switches.length, "switch", "switches")}${open ? ` (${open} open)` : ""} · ${counts(all)}`;
}

/** The line below the drawing: what is drawn, and on hover how to use it. */
function paintSummary(): void {
  const box = document.getElementById("summary") as HTMLElement;
  const s = inside;
  const text = s ? insideSummary(s) : gridSummary(grid as Grid);
  box.title = s ? `${s.label}: ${text}` : text;
  box.textContent = text;
  if (s) {
    const name = document.createElement("button");
    name.textContent = s.label || s.id;
    name.title = "The substation's own details";
    name.addEventListener("click", () => {
      deselect();
      // After the selection's own change has closed the details.
      setTimeout(() => showSubstation(s));
    });
    box.prepend(name, ": ");
  }
  (document.getElementById("help") as HTMLElement).title = s
    ? "Select equipment or a node for its details. Double-click it to open where it is written, a line to go to its other end.\n" +
      "An open switch is drawn open (a hollow breaker, a raised blade). Faded: out of service. Dashed: a disconnected terminal."
    : "Select anything for its details. Double-click a substation to see inside it, anything else to open where it is written.";
}

function escape(s: string): string {
  return s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c] as string);
}

function findingsHtml(f: Findings): string {
  return total(f) ? `<div>${counts(f, (text, severity) => `<span class="${severity}">${text}</span>`)}</div>` : "<div>No findings</div>";
}

/** The top of an object's details: its name, and what is known `about` it, without what is not. */
function heading(label: string, ...about: (string | null | undefined | false)[]): string {
  return `<h3>${escape(label)}</h3><div class="sub">${about.filter((x): x is string => !!x).map(escape).join(" · ")}</div>`;
}

/** Voltages, for a heading. */
const inKV = (kV: number[]) => kV.length > 0 && `${kV.join(" / ")} kV`;
/** Whether a switch is open, and equipment out of service, for a heading. */
const stateNames = (it: { open?: boolean | null; inService?: boolean | null }) =>
  [it.open === true ? "open" : it.open === false && "closed", it.inService === false && "out of service"];

/** The details of what is selected, over the drawing, with an *Open definition* button for `location` and then `buttons`. */
function panel(html: string, location: Location | null | undefined, buttons: [string, () => void][] = []): void {
  const info = document.getElementById("info") as HTMLElement;
  if (location) {
    buttons = [["Open definition", () => vscode.postMessage({ type: "open", location })], ...buttons];
  }
  info.innerHTML = html;
  const add = (label: string, run: () => void) => {
    const b = document.createElement("button");
    b.textContent = label;
    b.addEventListener("click", run);
    info.append(b);
    return b;
  };
  for (const [label, run] of buttons) add(label, run);
  const close = add("×", () => {
    deselect();
    closePanel();
  });
  close.className = "close";
  close.title = "Close";
  close.setAttribute("aria-label", "Close");
  info.style.display = "block";
}

function closePanel(): void {
  (document.getElementById("info") as HTMLElement).style.display = "none";
}

function deselect(): void {
  cy?.$(":selected").unselect();
  pageView.clear();
}

function showGrid(g: Grid, target: NodeSingular | EdgeSingular | undefined): void {
  if (!target) {
    closePanel();
    return;
  }
  if (target.isNode()) {
    const n = g.nodes.find((x) => x.id === target.id());
    if (!n) return;
    const equipment = Object.entries(n.equipment)
      .sort((a, b) => b[1] - a[1])
      .map(([k, v]) => `<tr><td>${escape(k)}</td><td class="n">${v}</td></tr>`)
      .join("");
    panel(
      heading(n.label || n.id, n.kind, n.region, inKV(n.kV)) +
        findingsHtml(n.findings) + stateHtml(n.id) + (equipment ? `<table>${equipment}</table>` : ""),
      n.location,
      n.kind === "Substation" ? [["Show inside", () => enter(n.id)]] : [],
    );
  } else {
    const e = g.edges.find((x) => `e:${x.id}` === target.id());
    if (!e) return;
    const end = (id: string) => escape(g.nodes.find((x) => x.id === id)?.label || id);
    panel(
      heading(e.label, e.class, e.kV !== null && `${e.kV} kV`) +
        `<div>${end(e.source)} — ${end(e.target)}</div>` + findingsHtml(e.findings) + stateHtml(objectOf(e.id)),
      e.location,
    );
  }
}

/** A substation's own details: what no equipment in it has. */
function showSubstation(s: Inside): void {
  panel(
    heading(s.label, "Substation", s.region, inKV(s.kV)) +
      `<div class="sub">On the substation, its voltage levels and bays:</div>` + findingsHtml(s.findings),
    s.location,
  );
}

function showInside(s: Inside, target: NodeSingular | EdgeSingular | undefined): void {
  const id = target?.isNode() ? target.id() : undefined;
  const group = s.groups.find((g) => `g:${g.id}` === id);
  if (group) {
    const held = s.items.filter((x) => x.group === group.id);
    panel(
      heading(group.label, "VoltageLevel", group.kV !== null && `${group.kV} kV`) +
        findingsHtml(sum(held.map((x) => x.findings), NONE)) +
        `<div>${held.filter((x) => !x.junction).length} equipment, ${plural(held.filter((x) => x.junction).length, "node")}</div>`,
      null,
    );
    return;
  }
  const it = s.items.find((x) => x.id === id);
  if (!it) {
    closePanel();
    return;
  }
  const level = s.groups.find((g) => g.id === it.group)?.label;
  const far = it.far.length ? `<div>To ${it.far.map((f) => escape(f.label || f.id)).join(", ")}</div>` : "";
  panel(
    heading(it.label, it.class, level, ...stateNames(it)) +
      far + findingsHtml(it.findings) + stateHtml(it.id),
    it.location,
    it.far.filter((f) => f.kind === "Substation").map((f): [string, () => void] => [`Show ${f.label || f.id}`, () => enter(f.id)]),
  );
}

/** The details of what is selected, as it now is. */
function showSelected(): void {
  const selected = cy?.$(":selected").first();
  show(selected?.nonempty() ? (selected as NodeSingular | EdgeSingular) : undefined);
}

function show(target: NodeSingular | EdgeSingular | undefined): void {
  if (inside) showInside(inside, target);
  else if (shownPage) showPageItem(pageView.current);
  else if (grid) showGrid(grid, target);
}

function open(target: NodeSingular | EdgeSingular): void {
  if (inside) {
    const it = inside.items.find((x) => x.id === target.id());
    const far = it?.far.filter((f) => f.kind === "Substation") ?? [];
    if (far.length === 1) {
      enter(far[0].id);
    } else if (it?.location) {
      vscode.postMessage({ type: "open", location: it.location });
    }
    return;
  }
  if (target.isNode() && target.data("kind") === "substation") {
    enter(target.id());
    return;
  }
  const location = target.isNode()
    ? grid?.nodes.find((x) => x.id === target.id())?.location
    : grid?.edges.find((x) => `e:${x.id}` === target.id())?.location;
  if (location) {
    vscode.postMessage({ type: "open", location });
  }
}

/** Show what substation `id` holds; the extension answers with an `inside` message. */
function enter(id: string): void {
  if (unsaved()) return;
  if (!inside && cy) {
    gridView = { zoom: cy.zoom(), pan: { ...cy.pan() }, selected: id };
  }
  vscode.postMessage({ type: "enter", id });
}

function leave(): void {
  if (!inside || unsaved()) return;
  vscode.postMessage({ type: "leave" });
  left();
}

/** Back to the grid from the substation shown. */
function left(): void {
  inside = undefined;
  stopEditing(false);
  if (grid) draw();
}

/** The scene drawn: its layouts, its nodes' ids, the pairs of nodes its edges join, and its routed edges. */
function scene(): { layouts: Layout[]; auto?: Layout; ids: string[]; pairs: [string, string][]; routed: { id: string; key: string }[] } {
  if (inside) {
    return {
      layouts: inside.layouts,
      auto: inside.auto ?? undefined,
      ids: inside.items.map((it) => it.id),
      pairs: inside.links.map((l): [string, string] => [l.source, l.target]),
      routed: inside.links.map((l) => ({ id: `t:${l.id}`, key: l.id })),
    };
  }
  const g = grid as Grid;
  return {
    layouts: g.layouts,
    auto: g.auto ?? undefined,
    ids: g.nodes.map((n) => n.id),
    pairs: g.edges.map((e): [string, string] => [e.source, e.target]),
    routed: g.edges.map((e) => ({ id: `e:${e.id}`, key: e.id })),
  };
}

/** Diagrams, then maps, each by name, numbers in it as numbers: a set may have hundreds. */
function byName(layouts: Layout[]): Layout[] {
  return [...layouts].sort((a, b) => a.kind.localeCompare(b.kind) || a.name.localeCompare(b.name, undefined, { numeric: true }));
}

/** What is picked for the grid and for substations apart: the one of the scene drawn. */
const sceneKey = () => (inside ? "inside" : "grid");

/** The layout to draw: the one picked, else the TSO's diagram that places the most, else the map, else automatic. */
function choice(layouts: Layout[]): string {
  const picked = chosen[sceneKey()];
  if (picked && (picked === "auto" || layouts.some((l) => l.id === picked))) {
    return picked;
  }
  const placed = (l: Layout) => Object.keys(l.nodes).length;
  const diagrams = byName(layouts.filter((l) => l.kind === "diagram"));
  const most = diagrams.length ? diagrams.reduce((a, b) => (placed(b) > placed(a) ? b : a)) : layouts[0];
  return most?.id ?? "auto";
}

/** Screen coordinates of a layout's positions and routes, scaled to the scene's size. */
function place(
  ids: string[],
  pairs: [string, string][],
  l: Layout,
): { nodes: Map<string, Point>; routes: Map<string, Point[]>; scale: number; back: (p: Point) => [number, number]; to: (p: [number, number]) => Point } {
  const raw = Object.values(l.nodes);
  let project = (p: [number, number]): Point => ({ x: p[0], y: l.flipY ? -p[1] : p[1] });
  if (l.kind === "geographic") {
    // Longitude shrinks with latitude; north is up.
    const lat = raw.reduce((a, p) => a + p[1], 0) / raw.length;
    const k = Math.cos((lat * Math.PI) / 180);
    project = (p) => ({ x: p[0] * k, y: -p[1] });
  }
  const points = raw.map(project);
  const minX = Math.min(...points.map((p) => p.x));
  const minY = Math.min(...points.map((p) => p.y));
  const span = Math.max(Math.max(...points.map((p) => p.x)) - minX, Math.max(...points.map((p) => p.y)) - minY, 1e-9);
  const scale = l.unit ?? Math.max(900, 70 * Math.sqrt(ids.length)) / span;
  const screen = (p: [number, number]): Point => {
    const q = project(p);
    return { x: (q.x - minX) * scale, y: (q.y - minY) * scale };
  };
  const nodes = new Map(Object.entries(l.nodes).map(([id, p]) => [id, screen(p)]));
  // Lines sharing a stretch, each on its own track: a line width and a gap apart, whatever the scale.
  const routes = new Map(Object.entries(l.edges).map(([id, ps]) => [id, aside(ps.map(screen), (l.tracks?.[id] ?? 0) * TRACK)]));

  // A node the layout does not place goes among its placed neighbours, else below the rest.
  const neighbours = new Map<string, string[]>();
  for (const [a, b] of pairs) {
    neighbours.set(a, [...(neighbours.get(a) ?? []), b]);
    neighbours.set(b, [...(neighbours.get(b) ?? []), a]);
  }
  let missing = ids.filter((id) => !nodes.has(id));
  for (let round = 0; round < 5 && missing.length; round++) {
    missing.forEach((id, i) => {
      const known = (neighbours.get(id) ?? []).map((n) => nodes.get(n)).filter((p): p is Point => !!p);
      if (known.length) {
        const angle = (i * 2.4) % (2 * Math.PI);
        nodes.set(id, {
          x: known.reduce((a, p) => a + p.x, 0) / known.length + 25 * Math.cos(angle),
          y: known.reduce((a, p) => a + p.y, 0) / known.length + 25 * Math.sin(angle),
        });
      }
    });
    missing = missing.filter((id) => !nodes.has(id));
  }
  const bottom = Math.max(0, ...[...nodes.values()].map((p) => p.y)) + 80;
  missing.forEach((id, i) => nodes.set(id, { x: (i % 20) * 50, y: bottom + Math.floor(i / 20) * 50 }));
  const [east, down] = [project([1, 0]).x, project([0, 1]).y];
  const back = (p: Point): [number, number] => [(p.x / scale + minX) / east, (p.y / scale + minY) / down];
  return { nodes, routes, scale, back, to: screen };
}

/**
 * Bend an edge along its route: Cytoscape's segment points, relative to the line between its nodes.
 * At a node of `bars` (a busbar), the edge ends where the route does, on the bar, not at its centre.
 */
function route(edge: EdgeSingular, points: Point[], bars: Set<string> = new Set()): void {
  const s = edge.source().position();
  const t = edge.target().position();
  const dx = t.x - s.x;
  const dy = t.y - s.y;
  const length = Math.hypot(dx, dy);
  const d = (a: Point, b: Point) => Math.hypot(a.x - b.x, a.y - b.y);
  edge.removeStyle();
  if (points.length < 2) return;
  // The route may run from the target's end.
  const ordered = d(points[0], t) < d(points[0], s) ? [...points].reverse() : points;
  const style: Record<string, string> = {};
  let [first, last] = [ordered[0], ordered[ordered.length - 1]];
  let inner = ordered.slice(1, -1);
  // A bend within its node's shape (parallel lines stepping aside as they leave it) is where the
  // line starts: Cytoscape draws no edge with a bend inside its end.
  const within = (p: Point, n: NodeSingular) => Math.abs(p.x - n.position().x) <= n.width() / 2 + 1 && Math.abs(p.y - n.position().y) <= n.height() / 2 + 1;
  while (inner.length && within(inner[0], edge.source())) [first, inner] = [inner[0], inner.slice(1)];
  while (inner.length && within(inner[inner.length - 1], edge.target())) [last, inner] = [inner[inner.length - 1], inner.slice(0, -1)];
  const moved = (p: Point, end: Point) => p !== end;
  if ((bars.has(edge.source().id()) || moved(first, ordered[0])) && d(first, s) > 0.5) style["source-endpoint"] = `${first.x - s.x}px ${first.y - s.y}px`;
  if ((bars.has(edge.target().id()) || moved(last, ordered[ordered.length - 1])) && d(last, t) > 0.5) style["target-endpoint"] = `${last.x - t.x}px ${last.y - t.y}px`;
  if (!inner.length || length < 1e-6) {
    if (Object.keys(style).length) edge.style({ ...style, "curve-style": "straight" });
    return;
  }
  const weights = inner.map((p) => ((p.x - s.x) * dx + (p.y - s.y) * dy) / (length * length));
  const distances = inner.map((p) => ((p.y - s.y) * dx - (p.x - s.x) * dy) / length);
  edge.style({
    ...style,
    "curve-style": "segments",
    "edge-distances": "node-position",
    "segment-weights": weights.join(" "),
    "segment-distances": distances.join(" "),
  });
}

function arrange(): void {
  if (!cy) return;
  const { layouts, auto, ids, pairs, routed } = scene();
  const picked = choice(layouts);
  // Automatic: the server's layout, for the grid and inside a substation (a single-line diagram);
  // Cytoscape's where it has none.
  let layout = picked === "auto" || (inside && relaid.inside) ? auto : layouts.find((l) => l.id === picked);
  cy.nodes().removeClass("away");
  if (picked !== "auto" && !inside && relaid.grid) {
    const schematic = schematics.get(picked);
    if (schematic) {
      layout = schematic;
      // Only what the diagram draws, as with its substations drawn out.
      cy.nodes().filter((n) => !schematic.nodes[n.id()]).addClass("away");
    } else {
      void ask<Layout | null>("cimoxide/schematic", { id: picked }).then((l) => {
        if (!l) return;
        schematics.set(picked, l);
        if (!inside && relaid.grid && choice(scene().layouts) === picked) arrange();
      });
    }
  }
  cy.elements().removeStyle();
  cy.nodes().removeClass("drawn onbar across");
  if (!layout) {
    // `cose` is quadratic per iteration: past a few hundred nodes, a plain grid rather than a hang.
    cy.layout(ids.length > 1000 ? { name: "grid", animate: false } : {
      name: "cose", animate: false, nodeRepulsion: () => 8000, idealEdgeLength: () => (inside ? 30 : 60),
      numIter: ids.length > 500 ? 400 : 1000,
    }).run();
    return;
  }
  const { nodes, routes, scale, back, to } = place(ids, pairs, layout);
  cy.layout({ name: "preset", positions: Object.fromEntries(nodes), fit: true, padding: 30 }).run();
  const pair = (p: Point): [number, number] => [p.x, p.y];
  const screen: Layout = {
    ...layout,
    flipY: false,
    nodes: Object.fromEntries([...nodes].map(([id, p]) => [id, pair(p)])),
    edges: Object.fromEntries([...routes].map(([id, ps]) => [id, ps.map(pair)])),
    sizes: Object.fromEntries(Object.entries(layout.sizes ?? {}).map(([id, [w, h]]) => [id, [w * scale, h * scale]])),
  };
  current = inside && layout.kind !== "diagram" ? undefined : { screen, from: layout, back, to, scale };
  base = screen;
  // Drawn as laid out: busbars as long as the layout makes them, labels beside the bays' columns.
  paint(screen, routed, !!layout.unit);
  if (layout.unit) cy.fit(undefined, 30);
}

/**
 * Draw `l` (on the screen): busbars as long as it makes them, routes as it runs them, and, drawn
 * as laid out, labels beside the bays' columns. With `move`, its items moved to it too.
 */
function paint(l: Layout, routed: { id: string; key: string }[], drawn: boolean, move = false): void {
  if (!cy) return;
  const core = cy;
  core.batch(() => {
    if (move) for (const [id, [x, y]] of Object.entries(l.nodes)) core.getElementById(id).position({ x, y });
    // The busbars, and the nodes they are drawn for: where routes end on a bar.
    const bars = new Set<string>();
    if (drawn) {
      core.nodes().addClass("drawn");
      // Upright busbars: bays in rows.
      const sizes = Object.values(l.sizes ?? {});
      if (sizes.filter(([w, h]) => h > w).length * 2 > sizes.length) core.nodes().addClass("across");
      for (const [id, [width, height]] of Object.entries(l.sizes ?? {})) {
        const bar = core.getElementById(id);
        bar.style({ shape: "rectangle", width, height });
        bars.add(id);
        // A busbar section's node is the bar drawn: its own name would only cross the next one.
        if (bar.data("kind") === "busbar") {
          bar.connectedEdges().connectedNodes('[kind = "junction"]').forEach((j) => {
            j.addClass("onbar");
            bars.add(j.id());
          });
        }
      }
    }
    for (const e of routed) {
      const points = l.edges[e.key];
      if (points) route(core.getElementById(e.id) as EdgeSingular, points.map(([x, y]) => ({ x, y })), bars);
    }
  });
}

/** The layout picker: shown when the scene has a diagram or locations. */
function picker(layouts: Layout[]): void {
  const select = document.getElementById("layout") as HTMLSelectElement;
  const options = [...byName(layouts).map((l) => [l.id, l.name]), ["auto", "Automatic"]];
  select.innerHTML = options.map(([v, n]) => `<option value="${escape(v)}">${escape(n)}</option>`).join("");
  select.value = choice(layouts);
  select.style.display = layouts.length ? "" : "none";
}

/** What is drawn: the substation shown, else the grid; and its size, to tell a refresh from a new scene. */
type Shown = { kind: string; id: string; nodes: number; edges: number };

function shown(): Shown {
  return inside
    ? { kind: "inside", id: inside.id, nodes: inside.items.length + inside.groups.length, edges: inside.links.length }
    : { kind: "grid", id: "", nodes: grid?.nodes.length ?? 0, edges: grid?.edges.length ?? 0 };
}

/** Draw the substation shown, else the grid. A refresh of what `previous` drew keeps its layout. */
function draw(previous?: Shown): void {
  const els = inside ? insideElements(inside) : gridElements(grid as Grid);
  paintSummary();
  (document.getElementById("back") as HTMLElement).style.display = inside ? "inline-block" : "none";
  (document.getElementById("search") as HTMLInputElement).placeholder = inside ? "Find equipment" : "Find a substation";
  const now = shown();
  const same = cy && previous && previous.kind === now.kind && previous.id === now.id &&
    previous.nodes === now.nodes && previous.edges === now.edges && els.every((el) => cy?.getElementById(el.data.id as string).nonempty());
  if (cy && same) {
    // Only findings and states changed: keep the layout.
    for (const el of els) {
      const at = cy.getElementById(el.data.id as string);
      at.data(el.data);
      if (typeof el.classes === "string") at.classes(el.classes);
      // Its own label, which the state adds to.
      at.removeData("base");
    }
    paintState();
    showSelected();
    void showPage();
    return;
  }
  cy?.destroy();
  cy = cytoscape({
    container: document.getElementById("graph"),
    elements: els,
    style: stylesheet(),
    layout: { name: "preset" },
    // Large grids: draw a snapshot while panning and zooming.
    textureOnViewport: els.length > 3000,
    hideEdgesOnViewport: els.length > 3000,
    minZoom: 0.05,
    maxZoom: 4,
  });
  picker(scene().layouts);
  arrange();
  // Only editing moves things: else a drag that starts on one pans, as on the background.
  cy.autoungrabify(!editing);
  panFromNodes(cy, () => !editing);
  keepDecluttered(cy);
  hover(undefined);
  cy.on("mouseover", "node, edge", (e) => hover(e.target as NodeSingular | EdgeSingular));
  // Only its own: leaving the voltage level around it comes after entering it.
  cy.on("mouseout", "node, edge", (e) => {
    if (hovered === (e.target as NodeSingular).id()) hover(undefined);
  });
  // The view moved under it: beside it still.
  cy.on("viewport", () => {
    const el = hovered ? cy?.getElementById(hovered) : undefined;
    if (el?.nonempty()) hoverAt(el as NodeSingular | EdgeSingular);
  });
  cy.on("grab tapstart", () => hover(undefined));
  if (!inside && gridView) {
    // Back from a substation: the grid as it was, with that substation selected.
    cy.zoom(gridView.zoom);
    cy.pan(gridView.pan);
    cy.getElementById(gridView.selected).select();
    gridView = undefined;
  }
  cy.on("select", "node, edge", (e) => {
    const t = e.target as NodeSingular | EdgeSingular;
    show(t);
  });
  cy.on("unselect", () => {
    queueMicrotask(() => {
      if (cy?.$(":selected").empty()) show(undefined);
    });
  });
  cy.on("dbltap", "node, edge", (e) => open(e.target));
  cy.on("dragfree", "node", (e) => {
    if (editing) void moved(e.target as NodeSingular);
  });
  toolbar();
  paintState();
  showSelected();
  void showPage();
}

// A diagram as drawn: over the grid, which stays as it is underneath.

/** Whether the user wants diagrams as drawn; until they say, those that draw out several substations. */
let asDrawn: boolean | undefined;
/** The page shown, and what to select on it once it is there. */
let shownPage: string | undefined;
let pageSelect: string | undefined;

const pageBox = document.getElementById("page") as HTMLElement;
const drawnBox = document.getElementById("drawn") as HTMLElement;
const relaidBox = document.getElementById("relaid") as HTMLElement;
const pageView = new PageView(pageBox, {
  colour(it) {
    const o = shownState();
    if (o) {
      const own = pageState(it, o)?.band;
      // A switch has no flow of its own, a load no limit: their node's voltage.
      const b = it.node && it.points.length === 1 && (!own || own === "unknown") ? stateOf(it.node, "junction", o)?.band : own;
      return b && STATE_COLOURS[b] ? { colour: colour(...STATE_COLOURS[b]) } : { colour: theme().grey, faint: true };
    }
    return { colour: bandColour(band(it.kV)) };
  },
  width: (it) => LINE_WIDTH[band(it.kV)],
  value(it) {
    // A wire's are its node's.
    const text = /Terminal$/.test(it.class) ? null : shownValue((o) => pageState(it, o));
    if (!text) return null;
    const p = it.start ? grid?.state?.flows[it.id as string]?.ends.find((e) => e.terminal === it.start)?.p : undefined;
    return { text, along: p === undefined || Math.abs(p) < 1e-3 ? null : p > 0 };
  },
  rank: (it) => Math.min(9, (it.kV ?? 0) / 100),
  theme: () => ({ ...theme(), font: colour("--vscode-font-family", "sans-serif") }),
  select: showPageItem,
  open(it) {
    if (it.class === "Substation" && it.substation) enter(it.substation);
    else if (it.location) vscode.postMessage({ type: "open", location: it.location });
  },
  moved() {
    changed = true;
    failed = "";
    toolbar();
  },
  hover(it, x, y) {
    if (!it?.label) {
      hoverBox.style.display = "none";
      return;
    }
    fillHover(it.label, it.id as string, `${it.class}${it.kV === undefined ? "" : ` · ${it.kV} kV`}`);
    placeHover(x, y);
  },
});

/** What a page's item shows of a state. */
function pageState(it: PageItem, o: Overlay): { band: string; text: string } | null {
  if (it.node && /Terminal$/.test(it.class)) return stateOf(it.node, "junction", o);
  if (!it.id) return null;
  if (/Node$/.test(it.class) || it.class === "BusbarSection") return stateOf(it.id, "junction", o);
  return stateOf(it.id, it.class === "Substation" ? "substation" : "symbol", o);
}

/** The diagram to show as drawn, if any. */
function wantedPage(): string | undefined {
  if (inside || !grid) return undefined;
  const id = choice(grid.layouts);
  const substations = grid.pages?.[id];
  if (!substations || !(asDrawn ?? (id !== "auto" && substations > 1))) return undefined;
  return relaid.grid && id !== "auto" ? `auto:${id}` : id;
}

/** Shows the diagram picked as drawn, or the grid; as it now is, after a validation. */
async function showPage(): Promise<void> {
  const id = wantedPage();
  drawnBox.style.display = !inside && grid?.pages?.[choice(grid.layouts)] ? "" : "none";
  (drawnBox.firstElementChild as HTMLInputElement).checked = !!id;
  // Nothing to lay out anew without a diagram; "Automatic" is so already.
  const { layouts } = scene();
  const automatic = choice(layouts) === "auto";
  const relay = relaidBox.firstElementChild as HTMLInputElement;
  relaidBox.style.display = layouts.length ? "" : "none";
  relay.checked = automatic || relaid[sceneKey()];
  relay.disabled = automatic || editing;
  pageBox.style.display = id ? "block" : "none";
  shownPage = id;
  toolbar();
  if (!inside) (document.getElementById("search") as HTMLInputElement).placeholder = id ? "Find anything drawn" : "Find a substation";
  if (!id) return;
  const page = await ask<Page | null>("cimoxide/page", { id });
  // Another picked meanwhile.
  if (!page || shownPage !== id) return;
  pageView.show(page);
  if (pageSelect) {
    const select = pageSelect;
    pageSelect = undefined;
    selectOnPage(select);
  } else showPageItem(pageView.current);
}

/** Selects `id` on the page; on the grid instead if the page does not draw it. */
function selectOnPage(id: string): void {
  if (pageView.select(objectOf(id))) return;
  asDrawn = false;
  void showPage();
  select(id);
}

function showPageItem(it: PageItem | undefined): void {
  if (!it) {
    closePanel();
    return;
  }
  const sub = it.substation ? grid?.nodes.find((n) => n.id === it.substation) : undefined;
  panel(
    heading(it.label, it.class, it.kV !== undefined && `${it.kV} kV`, it.class !== "Substation" && sub?.label, ...stateNames(it), it.connected === false && "disconnected") +
      stateHtml(/Terminal$/.test(it.class) && it.node ? it.node : (it.id as string)),
    it.location,
    sub ? [[`Show inside ${sub.label}`, () => enter(sub.id)]] : [],
  );
}

drawnBox.addEventListener("change", () => {
  asDrawn = (drawnBox.firstElementChild as HTMLInputElement).checked;
  void showPage();
  if (!shownPage) show(undefined);
});

relaidBox.addEventListener("change", () => {
  relaid[sceneKey()] = (relaidBox.firstElementChild as HTMLInputElement).checked;
  arrange();
  void showPage();
});

// Restyle when the colour theme changes.
new MutationObserver(() => {
  cy?.style(stylesheet());
  pageView.repaint();
  paintLegend();
}).observe(document.body, { attributes: true, attributeFilter: ["class"] });

(document.getElementById("layout") as HTMLSelectElement).addEventListener("change", (e) => {
  chosen[sceneKey()] = (e.target as HTMLSelectElement).value;
  arrange();
  void showPage();
});

(document.getElementById("colour") as HTMLSelectElement).addEventListener("change", (e) => {
  colourBy = (e.target as HTMLSelectElement).value as typeof colourBy;
  paintState();
  showSelected();
});

(document.getElementById("values") as HTMLSelectElement).addEventListener("change", (e) => {
  valuesShown = (e.target as HTMLSelectElement).value as ValuesShown;
  vscode.setState({ ...(vscode.getState() ?? {}), valuesShown });
  paintState();
});

/** Hovered: what it is and its state, beside the pointer. */
const hoverBox = document.createElement("div");
hoverBox.id = "hover";
hoverBox.setAttribute("role", "tooltip");
document.body.append(hoverBox);
let hovered: string | undefined;

/** Shows the name of object `id`, what else is known `about` it, and its state. */
function fillHover(name: string, id: string, ...about: string[]): void {
  const lines = [...about, ...stateLines(id).slice(0, 4)];
  hoverBox.innerHTML = `<strong>${escape(name)}</strong>` + lines.map((l) => `<div>${escape(l)}</div>`).join("");
  hoverBox.style.display = "block";
}

/** Beside a point of the window. */
function placeHover(x: number, y: number): void {
  hoverBox.style.left = `${x + 14}px`;
  hoverBox.style.top = `${y + 14}px`;
}

function hoverAt(el: NodeSingular | EdgeSingular): void {
  const box = (document.getElementById("graph") as HTMLElement).getBoundingClientRect();
  const p = el.isNode() ? el.renderedPosition() : el.renderedMidpoint();
  placeHover(box.left + p.x, box.top + p.y);
}

function hover(el: NodeSingular | EdgeSingular | undefined): void {
  const id = el && objectOf(el.id());
  const name = el ? String(el.data("base") ?? el.data("label") ?? "") : "";
  if (!el || !id || !name || el.data("kind") === "group" || el.id().startsWith("t:")) {
    hovered = undefined;
    hoverBox.style.display = "none";
    return;
  }
  hovered = el.id();
  fillHover(name, id);
  hoverAt(el);
}

(document.getElementById("back") as HTMLButtonElement).addEventListener("click", leave);
window.addEventListener("keydown", (e) => {
  const typing = document.activeElement instanceof HTMLElement && document.activeElement.closest("input, select, textarea");
  if (e.key === "Escape" && !typing) {
    if (editing) {
      if (!unsaved()) stopEditing(true);
    }
    else leave();
  }
});

(document.getElementById("search") as HTMLInputElement).addEventListener("input", (e) => {
  if (!cy) return;
  const q = (e.target as HTMLInputElement).value.trim().toLowerCase();
  if (shownPage) {
    pageView.search(q);
    return;
  }
  cy.elements().removeClass("dim");
  if (!q) return;
  const hits = cy.nodes().filter((n) => !n.hasClass("away") && String(n.data("label")).toLowerCase().includes(q));
  cy.elements().not(hits).not(hits.ancestors()).addClass("dim");
  if (hits.nonempty()) {
    cy.animate({ fit: { eles: hits, padding: 80 } }, { duration: 200 });
  }
});

window.addEventListener("message", (e) => {
  if (e.data?.type === "reply") {
    const waiting = asked.get(e.data.n as number);
    asked.delete(e.data.n as number);
    if (e.data.error) waiting?.reject(new Error(String(e.data.error)));
    else waiting?.resolve(e.data.value);
    return;
  }
  const previous = cy ? shown() : undefined;
  if (e.data?.type === "grid") {
    grid = e.data.grid as Grid;
    // Behind a substation, the grid is drawn on the way back.
    if (!inside) {
      // Saved as a new diagram, which the set now has: that one.
      const saved = redraw && grid.layouts.some((l) => l.id === chosen.grid);
      if (saved) redraw = false;
      const kept = changed && !shownPage && current ? placed() : undefined;
      if (!kept) schematics.clear();
      const before = cy;
      draw(saved ? undefined : previous);
      if (kept && cy !== before) void keep(kept);
    } else schematics.clear();
  } else if (e.data?.type === "inside") {
    // `null`: the substation is gone from the set.
    inside = (e.data.inside as Inside | null) ?? undefined;
    if (previous?.kind !== "inside" || previous.id !== inside?.id) stopEditing(false);
    // Saved, drawn anew: on the diagram it was saved as.
    const saved = redraw;
    redraw = false;
    const kept = inside && changed ? placed() : undefined;
    const before = cy;
    if (inside || grid) draw(saved ? undefined : previous);
    // Something added or deleted while items are moved, and not saved yet: what was moved stays so.
    if (kept && cy !== before) void keep(kept);
  } else if (e.data?.type === "leave" && inside) {
    left();
  } else if (e.data?.type === "select") {
    if (shownPage) {
      pageSelect = String(e.data.id);
      void showPage();
    } else select(String(e.data.id));
  }
});

/** Select `id` and bring it into view with what it joins. */
function select(id: string): void {
  const el = cy?.getElementById(id);
  if (!cy || !el || el.empty()) return;
  // Not on the diagram laid out: the diagram itself has every object of the grid.
  if (el.hasClass("away") || (el.isEdge() && el.connectedNodes(".away").nonempty())) {
    relaid.grid = false;
    arrange();
    void showPage();
  }
  cy.$(":selected").unselect();
  el.select();
  const near = el.isEdge() ? el.union(el.connectedNodes()) : (el as NodeSingular).closedNeighborhood();
  cy.animate({ fit: { eles: near, padding: 80 } }, { duration: 200 });
}
// Editing the layout: items moved, the wires and lines following, and saved as a DL diagram. Inside
// a substation laid out automatically the language server routes the wires anew; elsewhere they only
// follow what was moved (move.ts), so that a diagram stays as drawn but for that.
// What the grid holds is edited in the CIM Model view.

/** The layout shown, on the screen; the one it came from; and the way there and back. */
let current: { screen: Layout; from: Layout; back: (p: Point) => [number, number]; to: (p: [number, number]) => Point; scale: number } | undefined;
/** The same as it was before anything was moved. */
let base: Layout | undefined;
let editing = false;
/** An item moved since editing began. */
let changed = false;
/** Draw anew with the next substation, or grid, the extension sends. */
let redraw = false;
let busy = false;
let failed = "";

/** Requests to the extension waiting for its reply, by number. */
const asked = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();
let asking = 0;

/** Ask the language server `method` with `params`, through the extension. */
function ask<T>(method: string, params: Record<string, unknown>): Promise<T> {
  const n = ++asking;
  return new Promise<T>((resolve, reject) => {
    asked.set(n, { resolve: resolve as (v: unknown) => void, reject });
    vscode.postMessage({ type: "ask", n, method, params });
  });
}

const links = () => inside?.links.map((l) => ({ id: `t:${l.id}`, key: l.id })) ?? [];
function button(label: string, run: () => void, title = ""): HTMLButtonElement {
  const b = document.createElement("button");
  b.textContent = label;
  b.title = title;
  b.disabled = busy;
  b.addEventListener("click", run);
  return b;
}

/** Whether saving changes the diagram shown, or makes a new one. */
const savesInto = () => (shownPage ? shownPage.startsWith("dl:") : !!diagramOf(current?.from));

/** The editing controls in the bar, as things are now; what is drawn is not switched while editing. */
function toolbar(): void {
  const bar = document.getElementById("edit") as HTMLElement;
  bar.replaceChildren();
  (document.getElementById("layout") as HTMLSelectElement).disabled = editing;
  (drawnBox.firstElementChild as HTMLInputElement).disabled = editing;
  if (!inside && !grid) return;
  (relaidBox.firstElementChild as HTMLInputElement).disabled = editing || choice(scene().layouts) === "auto";
  if (!editing) {
    const edit = button("Edit layout", () => void startEditing(), "Move items, and save the layout as a diagram");
    edit.disabled = !current && !shownPage;
    bar.append(edit);
    return;
  }
  const into = savesInto();
  const save = button(into ? "Save" : "Save as diagram", () => void saveLayout(), into ? "Write what was moved into this diagram" : "Write the layout as a new diagram");
  save.disabled = busy || (into && !changed && !(inside && undrawn(inside).length));
  bar.append(save, button(changed ? "Discard" : "Done", () => stopEditing(true)));
  const hint = document.createElement("span");
  hint.className = failed ? "failed" : "hint";
  hint.textContent = failed || (shownPage ? "Drag to move; Shift and drag to select several." : "Drag to move.");
  bar.append(hint);
}

async function startEditing(): Promise<void> {
  editing = true;
  failed = "";
  toolbar();
  if (shownPage) {
    pageView.edit(true);
    return;
  }
  const core = cy;
  // Only what the diagram draws can be moved in it; a line, only on the page that has all of it.
  const page = savesInto() ? await ask<Page | null>("cimoxide/page", { id: current?.from.id }).catch(() => null) : null;
  if (cy !== core || !editing) return;
  const drawn = page && new Set(page.items.flatMap((it) => [it.substation, it.id]));
  const still = new Set(inside?.items.filter((it) => it.far.length).map((it) => it.id));
  core?.nodes().forEach((n) => void (!drawn || inside || drawn.has(n.id()) ? n.grabify() : n.ungrabify()));
  if (drawn) core?.nodes().filter((n) => still.has(n.id())).ungrabify();
  core?.autoungrabify(false);
}

function stopEditing(rearrange: boolean): void {
  const moved = changed;
  done();
  if (moved) pageView.settled(true);
  if (rearrange && moved) {
    if (shownPage) void showPage();
    else arrange();
  }
}

/** Editing is over: saved, or given up. */
function done(): void {
  editing = false;
  changed = false;
  failed = "";
  cy?.autoungrabify(true);
  pageView.edit(false);
  toolbar();
}

/** Whether something is moved and not saved, which leaving what is drawn would lose; says so. */
function unsaved(): boolean {
  if (!editing || !changed) return false;
  failed = "Save or discard the moves first.";
  toolbar();
  return true;
}

/** The scene as pieces to move, by the layout as it was: its items, then its wires or lines. */
function scenePieces(was: Layout): { ids: string[]; pieces: Piece[] } {
  const point = ([x, y]: [number, number]): Point => ({ x, y });
  const { ids, pairs, routed } = scene();
  const placed = ids.filter((id) => was.nodes[id]);
  const at = new Map(placed.map((id, i) => [id, i]));
  const bus = new Map(inside?.links.map((l) => [l.source, l.target]));
  const items = new Map(inside?.items.map((it) => [it.id, it]));
  const out = placed.map((id): Piece => {
    const [x, y] = was.nodes[id];
    const [w, h] = was.sizes?.[id] ?? [0, 0];
    const it = items.get(id);
    const points = !w && !h ? [{ x, y }] : h > w ? [{ x, y: y - h / 2 }, { x, y: y + h / 2 }] : [{ x: x - w / 2, y }, { x: x + w / 2, y }];
    const section = it?.class === "BusbarSection";
    return { points, bar: section || !!it?.junction, wire: false, node: section ? bus.get(id) : undefined };
  });
  const lines: string[] = [];
  routed.forEach(({ key }, k) => {
    const points = was.edges[key]?.map(point) ?? [];
    const ends = pairs[k].map((id) => at.get(id));
    if (points.length < 2 || ends[0] === undefined || ends[1] === undefined) return;
    // The route may run from the target's end.
    const far = (p: Point, i: number) => Math.min(...out[i].points.map((q) => Math.hypot(p.x - q.x, p.y - q.y)));
    const [first, last] = [points[0], points[points.length - 1]];
    const along = far(first, ends[0]) + far(last, ends[1]) <= far(last, ends[0]) + far(first, ends[1]);
    lines.push(key);
    out.push({ points, bar: false, wire: !!inside, ends: along ? [ends[0], ends[1]] : [ends[1], ends[0]] });
  });
  return { ids: [...placed, ...lines], pieces: out };
}

/** How far each item is from where the layout had it. */
function shifts(was: Layout): Map<string, Point> {
  const out = new Map<string, Point>();
  const core = cy as Core;
  for (const [id, [x, y]] of Object.entries(was.nodes)) {
    const n = core.getElementById(id);
    if (n.empty()) continue;
    const p = n.position();
    // A little aside is not: what is in a row stays in it.
    const d = [p.x - x, p.y - y].map((v) => (Math.abs(v) * core.zoom() < 6 ? 0 : v));
    if (d[0] || d[1]) out.set(id, { x: d[0], y: d[1] });
  }
  return out;
}

/** Items moved: what ends at them follows, from where it was. */
function followed(): void {
  if (!cy || !current || !base) return;
  const was = base;
  const { ids, pieces: all } = scenePieces(was);
  const moved = shifts(was);
  const by = new Map<number, Point>();
  ids.forEach((id, i) => {
    const d = moved.get(id);
    // A busbar and its node are one.
    if (d) for (const k of inside ? together(all, ids, [i], Infinity) : [i]) by.set(k, d);
  });
  const nodes = { ...was.nodes };
  for (const [i, d] of by) nodes[ids[i]] = [was.nodes[ids[i]][0] + d.x, was.nodes[ids[i]][1] + d.y];
  const edges = { ...was.edges };
  for (const [i, points] of follow(all, by, 0.5, { slide: !!inside, bend: !!inside || !savesInto() })) {
    if (all[i].ends) edges[ids[i]] = points.map((p) => [p.x, p.y]);
  }
  current = { ...current, screen: { ...was, nodes, edges } };
  changed = by.size > 0;
  failed = "";
  paint(current.screen, scene().routed, !!was.unit, true);
  toolbar();
}

/** The equipment of a substation that the diagram shown does not draw yet: added since. */
function undrawn(s: Inside): Inside["items"] {
  const { from } = current ?? {};
  return from ? s.items.filter((it) => !from.nodes[it.id] && !it.junction && !it.far.length && it.class !== "BusbarSection") : [];
}

/** An item moved: the wires and lines follow; in an automatic layout, snapped to its grid. */
async function moved(node: NodeSingular): Promise<void> {
  if (!inside || savesInto()) {
    followed();
    return;
  }
  const snap = (v: number, step: number) => Math.round(v / step) * step;
  node.union(node.descendants()).forEach((n) => {
    if (n.data("kind") === "group") return;
    const p = n.position();
    n.position({ x: snap(p.x, 4), y: snap(p.y, 14) });
  });
  await reroute();
}

/** Where everything is, in the layout's own coordinates. */
function placed(): Map<string, [number, number]> {
  const { screen, back } = current as NonNullable<typeof current>;
  return new Map(Object.entries(screen.nodes).map(([id, [x, y]]) => [id, back({ x, y })]));
}

/** Puts the items still there back where they were, after the scene was drawn anew. */
async function keep(was: Map<string, [number, number]>): Promise<void> {
  if (!cy || !current) return;
  for (const [id, p] of was) {
    const n = cy.getElementById(id);
    if (n.nonempty()) n.position(current.to(p));
  }
  if (inside && !savesInto()) await reroute();
  else followed();
}

/** The routes anew, for where the items are now. */
async function reroute(): Promise<void> {
  if (!cy || !inside || !current) return;
  const core = cy;
  const nodes = Object.fromEntries(inside.items.map((it) => {
    const p = core.getElementById(it.id).position();
    return [it.id, [p.x, p.y]];
  }));
  try {
    const again = await ask<Layout | null>("cimoxide/reroute", { id: inside.id, layout: { ...current.screen, nodes, edges: {} } });
    // Drawn anew meanwhile: these are for what is gone.
    if (!again || !current || cy !== core) return;
    current = { ...current, screen: { ...again, flipY: false } };
    changed = true;
    paint(current.screen, links(), true, true);
    toolbar();
  } catch (e) {
    failed = `Not moved: ${messageOf(e)}`;
    toolbar();
  }
}

/** The DL diagram a layout is, by its mRID. */
const diagramOf = (l: Layout | undefined) => (l?.id.startsWith("dl:") ? l.id.slice(3) : null);

/** Saves the layout edited. */
async function saveLayout(): Promise<void> {
  busy = true;
  failed = "";
  toolbar();
  try {
    if (inside) await saveInside();
    else if (shownPage) await savePage();
    else await saveBoxes();
    busy = false;
    done();
  } catch (e) {
    failed = `Not saved: ${messageOf(e)}`;
  } finally {
    busy = false;
    toolbar();
  }
}

/** A substation's layout: into the diagram shown, else as a new one. */
async function saveInside(): Promise<void> {
  if (!inside || !current) return;
  const { screen, from, back, scale } = current;
  if (savesInto()) {
    // With what was added to the substation since the diagram was drawn, its wires and its nodes.
    const drawn = new Set(Object.keys(from.nodes));
    const at = (id: string) => back({ x: screen.nodes[id][0], y: screen.nodes[id][1] });
    const added: Drawing[] = [];
    for (const it of undrawn(inside)) {
      added.push([it.id, it.label, [at(it.id)]]);
      for (const l of inside.links.filter((l) => l.source === it.id)) {
        const node = inside.items.find((x) => x.id === l.target);
        if (node && !drawn.has(node.id)) added.push([node.id, node.label, [at(node.id)]]);
        drawn.add(l.target);
        added.push([l.id, "", [at(it.id), at(l.target)]]);
      }
    }
    await changeDiagram(from.id, (it) => it.id, { slide: true }, added);
    chosen.inside = from.id;
  } else {
    const layout = {
      ...from,
      nodes: Object.fromEntries(Object.entries(screen.nodes).map(([id, [x, y]]) => [id, back({ x, y })])),
      edges: Object.fromEntries(Object.entries(screen.edges).map(([id, ps]) => [id, ps.map(([x, y]) => back({ x, y }))])),
      sizes: Object.fromEntries(Object.entries(screen.sizes ?? {}).map(([id, [w, h]]) => [id, [w / scale, h / scale]])),
    };
    const { id } = await ask<{ id: string }>("cimoxide/diagram", { substation: inside.id, layout, name: `${inside.label} single-line` });
    chosen.inside = `dl:${id}`;
  }
  relaid.inside = false;
  redraw = true;
}

/** Writes into diagram `id` what was moved in the scene: what it draws of `of` an item goes along,
 * and what ends there follows as it does here; and `added`. */
async function changeDiagram(id: string, of: (it: PageItem) => string | undefined, how: { slide?: boolean; bend?: boolean }, added: Drawing[] = []): Promise<void> {
  const page = await ask<Page | null>("cimoxide/page", { id });
  if (!page || !current || !base) throw new Error("the diagram is gone");
  const { screen, scale } = current;
  const by = new Map<number, Point>();
  page.items.forEach((it, i) => {
    const item = of(it) ?? "";
    const [was, now] = [base?.nodes[item], screen.nodes[item]];
    if (was && now && (was[0] !== now[0] || was[1] !== now[1])) by.set(i, { x: (now[0] - was[0]) / scale, y: (now[1] - was[1]) / scale });
  });
  const y = page.flipY ? -1 : 1;
  const moved = [...follow(pieces(page), by, slack(page), how)].map(([i, points]) => [page.items[i].object, points.map((p) => [p.x, y * p.y])]);
  await ask("cimoxide/changeDiagram", { diagram: id.slice(3), moved, added });
}

/** The page shown: what was moved into its diagram, or all of one laid out here as a new diagram. */
async function savePage(): Promise<void> {
  const items = pageView.items();
  if (savesInto()) {
    await ask("cimoxide/changeDiagram", { diagram: shownPage?.slice(3), added: [], moved: items.filter((i) => i.moved).map((i) => [i.it.object, i.points]) });
    // The boxes behind it are drawn anew where they now are.
    chosen.grid = choice(grid?.layouts ?? []);
    redraw = true;
  } else {
    // A wire is named by its equipment, which has the name.
    await newDiagram(items.filter((i) => i.it.id).map((i) => [i.it.id as string, /Terminal$/.test(i.it.class) ? "" : i.it.label, i.points]));
    asDrawn = true;
  }
  pageView.settled();
}

/** The grid's boxes: what the diagram shown draws of those moved goes along; or a new diagram of boxes. */
async function saveBoxes(): Promise<void> {
  if (!grid || !cy || !current || !base) return;
  const { screen, from } = current;
  if (savesInto()) {
    await changeDiagram(from.id, (it) => it.substation ?? it.id, { bend: false });
    base = screen;
    return;
  }
  const there = (id: string) => !cy?.getElementById(id).hasClass("away") && !!screen.nodes[id];
  const lines = grid.edges.filter((e) => there(e.source) && there(e.target));
  await newDiagram([
    ...grid.nodes.filter((n) => there(n.id)).map((n): Drawing => [n.id, n.label, [screen.nodes[n.id]]]),
    ...lines.map((e): Drawing => [objectOf(`e:${e.id}`), e.label, screen.edges[e.id] ?? [screen.nodes[e.source], screen.nodes[e.target]]]),
  ]);
}

/** An object as a new diagram has it: its mRID, its name there, and its points, y downwards. */
type Drawing = [string, string, [number, number][]];

/** Writes a new diagram of the grid, named after the layout it was made from, and picks it. */
async function newDiagram(objects: Drawing[]): Promise<void> {
  const layouts = grid?.layouts ?? [];
  const from = layouts.find((l) => l.id === choice(layouts))?.name.replace(/^Diagram: /, "") ?? "Grid";
  const taken = new Set(layouts.map((l) => l.name.replace(/^Diagram: /, "")));
  let name = from;
  for (let n = 2; taken.has(name); n++) name = `${from} ${n}`;
  const { id } = await ask<{ id: string }>("cimoxide/newDiagram", { name, objects });
  chosen.grid = `dl:${id}`;
  relaid.grid = false;
  redraw = true;
}

const graphBox = document.getElementById("graph") as HTMLElement;
// The middle or right button pans, over anything.
panWithOtherButtons(graphBox, () => cy);
// Not by Cytoscape's own measure, which depends on how the wheel was first turned.
cytoscapeWheel(graphBox, () => cy);
zoomSpeeds(pageBox, (factor, e) => {
  e.preventDefault();
  const decades = zoomOf(e, factor);
  if (decades) pageView.zoomBy(10 ** decades, e.clientX, e.clientY);
});
vscode.postMessage({ type: "ready" });
