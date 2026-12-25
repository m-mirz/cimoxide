// A diagram as drawn (`cimoxide/page`): the whole page at once, substations
// drawn out beside those that are a symbol, with the lines between them. On a
// canvas of its own, not in Cytoscape: a page is thousands of lines that join
// no two nodes, and stays smooth to pan and zoom only if they are stroked together.

import { Symbol, symbolOf, symbolSvg } from "../symbols";
import { crowded, Label } from "./declutter";

export interface PageItem {
  /** None for a text or a line that stands for no object. */
  id?: string;
  class: string;
  label: string;
  kV?: number;
  substation?: string;
  open?: boolean;
  inService?: boolean;
  /** The node a terminal joins, or equipment's first one does; and whether a terminal is connected. */
  node?: string;
  connected?: boolean;
  terminals: number;
  /** Quarter turns clockwise from its symbol's first terminal on top. */
  turn: number;
  /** How wide its symbol is, where that is more than the page's `symbol`. */
  size?: number;
  /** A line: the terminal its first point is at. */
  start?: string;
  points: [number, number][];
  location?: { uri: string; range: unknown };
}

export interface Page {
  id: string;
  name: string;
  flipY: boolean;
  /** The room a symbol has, in the diagram's units. */
  symbol: number;
  /** Names go beside symbols, not below. */
  beside?: boolean;
  items: PageItem[];
}

/** What the view around the page decides: colours, values, and what a click does. */
export interface Hooks {
  /** An item's colour, and whether it stands back (no state, where the state colours). */
  colour(it: PageItem): { colour: string; faint?: boolean };
  /** A line's width in pixels, by its voltage. */
  width(it: PageItem): number;
  /** The value to write beside an item, and for a line which way its power flows along its points. */
  value(it: PageItem): { text: string; along?: boolean | null } | null;
  /** The larger, the sooner an item is named. */
  rank(it: PageItem): number;
  theme(): { text: string; background: string; focus: string; font: string };
  select(it: PageItem | undefined): void;
  open(it: PageItem): void;
  hover(it: PageItem | undefined, x: number, y: number): void;
}

type Kind = "frame" | "substation" | "line" | "wire" | "bar" | "node" | "switch" | "equipment" | "text";

interface Drawn {
  it: PageItem;
  kind: Kind;
  symbol: Symbol;
  points: { x: number; y: number }[];
  box: { x1: number; y1: number; x2: number; y2: number };
  /** As the hooks last coloured it: asked once, not at every frame. */
  colour: string;
  faint?: boolean;
}

function kindOf(it: PageItem): Kind {
  const line = it.points.length > 1;
  if (!it.id) return line ? "wire" : "text";
  if (/Terminal$/.test(it.class)) return "wire";
  if (it.class === "Substation") return line ? "frame" : "substation";
  if (/Node$/.test(it.class) || it.class === "BusbarSection") return line ? "bar" : "node";
  if (line) return "line";
  return it.open !== undefined ? "switch" : "equipment";
}

function symbolFor(it: PageItem): Symbol {
  const s = symbolOf(it.class) ?? (it.open !== undefined ? "breaker" : "other");
  if (s === "breaker") return it.open ? "breakerOpen" : "breaker";
  if (s === "disconnector") return it.open ? "disconnectorOpen" : "disconnector";
  if (s === "transformer" && it.terminals >= 3) return "transformer3";
  return s;
}

/** Symbols that look the same whichever way their terminals are: drawn upright. */
const UPRIGHT = new Set<Symbol>(["machine", "network", "converter", "breaker", "breakerOpen", "other", "transformer3"]);
/** How wide a symbol must be on the screen for an item of the kind to be named. */
const NAMED_AT: Record<Kind, number> = { frame: 0, substation: 0, bar: 0, text: 5, line: 9, equipment: 13, switch: 26, node: 36, wire: Infinity };
const KIND_RANK: Record<Kind, number> = { frame: 7, substation: 6, bar: 5, line: 4, equipment: 3, text: 2, switch: 1, node: 0, wire: 0 };
const FONT = 10;

export class PageView {
  private readonly canvas = document.createElement("canvas");
  private page: Page | undefined;
  private drawn: Drawn[] = [];
  /** Screen pixels = page × zoom + pan. */
  private view = { zoom: 1, x: 0, y: 0 };
  private fitted = 1;
  /** The page did not have a size to be fitted into yet. */
  private unfitted = false;
  private readonly selected = new Set<PageItem>();
  private hits: Set<PageItem> | undefined;
  /** The lines, stroked by style; made anew when a colour may have changed. */
  private strokes: { path: Path2D; colour: string; alpha: number; width: (px: number) => number; dash: boolean }[] | undefined;
  /** The items named, chosen when the view comes to rest. */
  private labels: { d: Drawn; lines: string[]; x: number; y: number; align: CanvasTextAlign }[] = [];
  private readonly images = new Map<string, HTMLImageElement>();
  private frame = 0;
  private rest: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private readonly host: HTMLElement,
    private readonly hooks: Hooks,
  ) {
    this.canvas.style.cssText = "position:absolute;inset:0;width:100%;height:100%";
    host.append(this.canvas);
    new ResizeObserver(() => {
      if (this.unfitted) this.fit();
      this.settle(true);
    }).observe(host);
    this.listen();
  }

  /** Shows `page`; the same one again (after a validation) where the view was. */
  show(page: Page): void {
    const same = this.page?.id === page.id;
    const picked = new Set([...this.selected].map((it) => it.id));
    this.page = page;
    this.drawn = page.items.map((it) => {
      const points = it.points.map(([x, y]) => ({ x, y: page.flipY ? -y : y }));
      const [xs, ys] = [points.map((p) => p.x), points.map((p) => p.y)];
      return { it, kind: kindOf(it), symbol: symbolFor(it), points, box: { x1: Math.min(...xs), y1: Math.min(...ys), x2: Math.max(...xs), y2: Math.max(...ys) }, colour: "" };
    });
    this.selected.clear();
    this.hits = undefined;
    if (same) for (const it of page.items) if (it.id && picked.has(it.id)) this.selected.add(it);
    if (!same) this.fit();
    this.repaint();
  }

  /** Colours, values or the theme changed. */
  repaint(): void {
    for (const d of this.drawn) Object.assign(d, { faint: false }, this.hooks.colour(d.it));
    this.strokes = undefined;
    this.settle(true);
  }

  /** What is selected. */
  get current(): PageItem | undefined {
    return this.selected.values().next().value;
  }

  /** Selects object `id` and brings it into view; `false` if the page does not draw it. */
  select(id: string): boolean {
    const found = this.drawn.filter((d) => d.it.id === id);
    if (!found.length) return false;
    this.pick(found[0].it);
    this.zoomTo(found);
    return true;
  }

  /** Selects nothing. */
  clear(): void {
    if (this.selected.size) this.pick(undefined);
  }

  /** Fades all but the objects whose name has `q`, and brings those into view. */
  search(q: string): void {
    const found = q ? this.drawn.filter((d) => d.it.id && d.kind !== "wire" && d.it.label.toLowerCase().includes(q)) : [];
    this.hits = q ? new Set(found.map((d) => d.it)) : undefined;
    if (found.length) this.zoomTo(found);
    this.repaint();
  }

  private pick(it: PageItem | undefined): void {
    this.selected.clear();
    // An object may be drawn more than once.
    if (it) for (const d of this.drawn) if (d.it === it || (it.id && d.it.id === it.id)) this.selected.add(d.it);
    this.hooks.select(it);
    this.settle(true);
  }

  private bounds(of: Drawn[]): Drawn["box"] {
    const b = { x1: Infinity, y1: Infinity, x2: -Infinity, y2: -Infinity };
    for (const { box } of of) {
      b.x1 = Math.min(b.x1, box.x1);
      b.y1 = Math.min(b.y1, box.y1);
      b.x2 = Math.max(b.x2, box.x2);
      b.y2 = Math.max(b.y2, box.y2);
    }
    return b;
  }

  private to(b: Drawn["box"], most: number): void {
    const [w, h] = [this.host.clientWidth, this.host.clientHeight];
    const zoom = Math.min(most, Math.max(1, w - 60) / Math.max(b.x2 - b.x1, 1e-9), Math.max(1, h - 60) / Math.max(b.y2 - b.y1, 1e-9));
    this.view = { zoom, x: w / 2 - ((b.x1 + b.x2) / 2) * zoom, y: h / 2 - ((b.y1 + b.y2) / 2) * zoom };
  }

  private fit(): void {
    this.unfitted = !this.host.clientWidth;
    if (this.unfitted || !this.drawn.length || !this.page) return;
    // A small diagram is not blown up past its symbols' size inside a substation.
    this.to(this.bounds(this.drawn), 28 / this.page.symbol);
    this.fitted = this.view.zoom;
  }

  private zoomTo(found: Drawn[]): void {
    if (!this.page) return;
    this.to(this.bounds(found), Math.max(this.fitted, 20 / this.page.symbol));
    this.settle(true);
  }

  /** Zooms by `k` about a point of the window. */
  zoomBy(k: number, clientX: number, clientY: number): void {
    if (!this.page) return;
    const box = this.host.getBoundingClientRect();
    const [x, y] = [clientX - box.left, clientY - box.top];
    const zoom = Math.min(Math.max(this.view.zoom * k, this.fitted / 3), Math.max(this.fitted * 2, 72 / this.page.symbol));
    const by = zoom / this.view.zoom;
    this.view = { zoom, x: x - (x - this.view.x) * by, y: y - (y - this.view.y) * by };
    this.settle();
  }

  /** Draws soon, and names anew what is in view: at once if `now`, else when the view rests. */
  private settle(now = false): void {
    clearTimeout(this.rest);
    const name = () => {
      this.name();
      this.soon();
    };
    if (now) name();
    else {
      this.rest = setTimeout(name, 120);
      this.soon();
    }
  }

  private soon(): void {
    this.frame ||= requestAnimationFrame(() => {
      this.frame = 0;
      this.draw();
    });
  }

  /** What an item's symbol measures across on the page. */
  private across(d: Drawn): number {
    const symbol = this.page?.symbol ?? 1;
    // Substations stay in sight however far one zooms out.
    if (d.kind === "substation") return Math.max(symbol, 8 / this.view.zoom);
    if (d.kind === "node") return symbol / 4;
    return d.it.size ?? symbol;
  }

  private alpha(d: Drawn): number {
    if (this.hits && !this.hits.has(d.it)) return 0.15;
    if (d.kind === "frame") return 0.35;
    return d.it.inService === false ? 0.45 : d.faint ? 0.5 : 1;
  }

  /** A line's width: on a page laid out here, so thin that those side by side stay apart. */
  private thickness(width: number, zoom: number): number {
    return this.page?.beside ? Math.max(width / 2, Math.min(width, 5 * zoom)) : width;
  }

  private makeStrokes(): NonNullable<PageView["strokes"]> {
    const symbol = this.page?.symbol ?? 1;
    const by = new Map<string, NonNullable<PageView["strokes"]>[number]>();
    for (const d of this.drawn) {
      if (d.points.length < 2) continue;
      const { colour } = d;
      const alpha = this.alpha(d);
      const dash = d.it.connected === false;
      const thick = d.kind === "line" ? this.hooks.width(d.it) : 1;
      const key = [d.kind === "bar", colour, alpha, dash, thick].join();
      let s = by.get(key);
      if (!s) {
        s = { path: new Path2D(), colour, alpha, dash, width: d.kind === "bar" ? (zoom) => Math.max(2.5, symbol * zoom * 0.3) : (zoom) => this.thickness(thick, zoom) };
        by.set(key, s);
      }
      d.points.forEach((p, i) => (i ? s.path.lineTo(p.x, p.y) : s.path.moveTo(p.x, p.y)));
    }
    return [...by.values()].sort((a, b) => a.alpha - b.alpha);
  }

  private image(symbol: Symbol, colour: string): HTMLImageElement | undefined {
    const key = `${symbol} ${colour}`;
    let image = this.images.get(key);
    if (!image) {
      image = new Image();
      image.onload = () => this.soon();
      image.src = `data:image/svg+xml;utf8,${encodeURIComponent(symbolSvg(symbol, colour, 96))}`;
      this.images.set(key, image);
    }
    return image.complete && image.naturalWidth ? image : undefined;
  }

  /** Whether `box`, `by` wider on each side, is in view. */
  private inView(box: Drawn["box"], by: number): boolean {
    const { zoom, x, y } = this.view;
    return (box.x2 + by) * zoom + x >= 0 && (box.x1 - by) * zoom + x <= this.host.clientWidth && (box.y2 + by) * zoom + y >= 0 && (box.y1 - by) * zoom + y <= this.host.clientHeight;
  }

  private draw(): void {
    const [w, h, dpr] = [this.host.clientWidth, this.host.clientHeight, window.devicePixelRatio || 1];
    if (this.canvas.width !== Math.round(w * dpr) || this.canvas.height !== Math.round(h * dpr)) {
      this.canvas.width = Math.round(w * dpr);
      this.canvas.height = Math.round(h * dpr);
    }
    const g = this.canvas.getContext("2d");
    if (!g || !this.page) return;
    const theme = this.hooks.theme();
    const { zoom, x, y } = this.view;
    const onPage = () => g.setTransform(dpr * zoom, 0, 0, dpr * zoom, dpr * x, dpr * y);
    const onScreen = () => g.setTransform(dpr, 0, 0, dpr, 0, 0);
    onScreen();
    g.globalAlpha = 1;
    g.fillStyle = theme.background;
    g.fillRect(0, 0, w, h);

    onPage();
    g.lineJoin = "round";
    this.strokes ??= this.makeStrokes();
    for (const s of this.strokes) {
      g.globalAlpha = s.alpha;
      g.strokeStyle = s.colour;
      g.lineWidth = s.width(zoom) / zoom;
      g.setLineDash(s.dash ? [5 / zoom, 4 / zoom] : []);
      g.stroke(s.path);
    }
    g.setLineDash([]);

    // What is selected: a halo around it, under the symbols.
    g.globalAlpha = 0.45;
    g.strokeStyle = g.fillStyle = theme.focus;
    for (const d of this.drawn) {
      if (!this.selected.has(d.it)) continue;
      g.beginPath();
      if (d.points.length > 1) {
        d.points.forEach((p, i) => (i ? g.lineTo(p.x, p.y) : g.moveTo(p.x, p.y)));
        g.lineWidth = 9 / zoom;
        g.stroke();
      } else {
        g.arc(d.points[0].x, d.points[0].y, Math.max(this.across(d) * 0.75, 8 / zoom), 0, 2 * Math.PI);
        g.fill();
      }
    }

    for (const d of this.drawn) {
      if (d.points.length > 1 || d.kind === "text" || d.kind === "wire") continue;
      const size = this.across(d);
      if (!this.inView(d.box, size)) continue;
      const px = size * zoom;
      const [p] = d.points;
      const { colour } = d;
      g.globalAlpha = this.alpha(d);
      g.fillStyle = colour;
      if (d.kind === "node") {
        if (px < 1) continue;
        g.beginPath();
        g.arc(p.x, p.y, size / 2, 0, 2 * Math.PI);
        g.fill();
      } else if (d.kind === "substation") {
        g.beginPath();
        g.roundRect(p.x - size / 2, p.y - size / 2, size, size, size / 4);
        g.fill();
        g.strokeStyle = theme.background;
        g.lineWidth = 1.5 / zoom;
        g.stroke();
      } else if (px < 5) {
        // Too small to tell a symbol: a dot.
        const s = size * 0.6;
        g.fillRect(p.x - s / 2, p.y - s / 2, s, s);
      } else {
        const image = this.image(d.symbol, colour);
        if (!image) continue;
        const turn = UPRIGHT.has(d.symbol) ? 0 : d.it.turn;
        g.translate(p.x, p.y);
        if (turn) g.rotate((turn * Math.PI) / 2);
        g.drawImage(image, -size / 2, -size / 2, size, size);
        onPage();
      }
    }

    onScreen();
    this.arrows(g);
    g.font = `${FONT}px ${theme.font}`;
    g.lineWidth = 3;
    g.lineJoin = "round";
    g.strokeStyle = theme.background;
    for (const l of this.labels) {
      // A frame is faint, its name is not.
      g.globalAlpha = l.d.kind === "frame" && !this.hits ? 1 : this.alpha(l.d);
      g.fillStyle = theme.text;
      g.textAlign = l.align;
      l.lines.forEach((text, i) => {
        const [tx, ty] = [l.x * zoom + x, l.y * zoom + y + this.offset(l.d) + i * (FONT + 1)];
        g.strokeText(text, tx, ty);
        g.fillText(text, tx, ty);
      });
    }
    g.globalAlpha = 1;
  }

  /** Whether an item is named to the right of its symbol. */
  private beside(d: Drawn): boolean {
    return !!this.page?.beside && d.points.length === 1 && d.kind !== "substation" && d.kind !== "text";
  }

  /** How far below its point, in pixels, an item's label has its first line. */
  private offset(d: Drawn): number {
    if (d.kind === "bar" || d.kind === "frame") return -5;
    if (this.beside(d)) return FONT / 3;
    if (d.kind === "line" || d.kind === "text") return FONT / 3;
    return (this.across(d) * this.view.zoom) / 2 + FONT + 1;
  }

  /** The middle of a line's longest stretch, and its direction there. */
  private middle(d: Drawn): { x: number; y: number; angle: number; length: number } {
    let [best, at] = [-1, 1];
    for (let i = 1; i < d.points.length; i++) {
      const l = Math.hypot(d.points[i].x - d.points[i - 1].x, d.points[i].y - d.points[i - 1].y);
      if (l > best) [best, at] = [l, i];
    }
    const [a, b] = [d.points[at - 1], d.points[at]];
    return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, angle: Math.atan2(b.y - a.y, b.x - a.x), length: best };
  }

  /** Which way power flows, beside each value shown on a line. */
  private arrows(g: CanvasRenderingContext2D): void {
    const { zoom, x, y } = this.view;
    for (const { d } of this.labels) {
      if (d.kind !== "line") continue;
      const along = this.hooks.value(d.it)?.along;
      if (along === undefined || along === null) continue;
      const m = this.middle(d);
      if (m.length * zoom < 60) continue;
      g.save();
      // Off the middle, where the value is written.
      const by = (m.length * zoom) / 4;
      g.translate(m.x * zoom + x + Math.cos(m.angle) * by, m.y * zoom + y + Math.sin(m.angle) * by);
      g.rotate(m.angle + (along ? 0 : Math.PI));
      g.fillStyle = d.colour;
      g.beginPath();
      g.moveTo(6, 0);
      g.lineTo(-4, 4.5);
      g.lineTo(-4, -4.5);
      g.fill();
      g.restore();
    }
  }

  /** Chooses the names and values to write: what is in view and large enough, the higher ranks first. */
  private name(): void {
    this.labels = [];
    const g = this.canvas.getContext("2d");
    if (!g || !this.page) return;
    g.font = `${FONT}px ${this.hooks.theme().font}`;
    const { zoom, x, y } = this.view;
    const px = this.page.symbol * zoom;
    const boxes: Label[] = [];
    const found: PageView["labels"] = [];
    const named: string[] = [];
    this.drawn.forEach((d, i) => {
      // Symbols are in the way of the names that matter less.
      if (d.points.length === 1 && (d.kind === "substation" || (px >= 9 && (d.kind === "equipment" || d.kind === "switch"))) && this.inView(d.box, 0)) {
        const [r, cx, cy] = [(this.across(d) * zoom) / 2, d.points[0].x * zoom + x, d.points[0].y * zoom + y];
        boxes.push({ id: `${i}#shape`, priority: KIND_RANK[d.kind] * 10 + this.hooks.rank(d.it), box: { x1: cx - r, y1: cy - r, x2: cx + r, y2: cy + r }, kept: true, owner: String(i), shape: true });
      }
      const chosen = this.selected.has(d.it);
      const value = d.it.id ? this.hooks.value(d.it) : null;
      const own = !!d.it.label && d.kind !== "wire" && (chosen || (d.points.length > 1 || d.kind === "node" ? px : this.across(d) * zoom) >= (d.kind === "bar" && this.page?.beside ? 6 : NAMED_AT[d.kind]));
      if ((!own && !value) || (value && !own && px < 4) || !this.inView(d.box, 60 / zoom)) return;
      const lines = [...(own ? [d.it.label] : []), ...(value ? [value.text] : [])];
      const width = Math.max(...lines.map((l) => g.measureText(l).width));
      let at = d.points[0];
      let align: CanvasTextAlign = d.kind === "text" ? "left" : "center";
      if (d.kind === "line") {
        at = this.middle(d);
      } else if (this.beside(d)) {
        at = { x: at.x + this.across(d) / 2 + 3 / zoom, y: at.y };
        align = "left";
      } else if (d.kind === "bar" || d.kind === "frame") {
        // Above it, from its left end; an upright one's upper end.
        at = { x: d.box.x1, y: d.box.y1 };
        align = "left";
      }
      const [sx, sy] = [at.x * zoom + x, at.y * zoom + y + this.offset(d) - (d.kind === "bar" || d.kind === "frame" ? (lines.length - 1) * (FONT + 1) : 0)];
      const left = align === "left" ? sx : sx - width / 2;
      const box = { x1: left, y1: sy - FONT, x2: left + width, y2: sy + (lines.length - 1) * (FONT + 1) + 2 };
      if (box.x2 < 0 || box.x1 > this.host.clientWidth || box.y2 < 0 || box.y1 > this.host.clientHeight) return;
      boxes.push({ id: String(i), priority: KIND_RANK[d.kind] * 10 + this.hooks.rank(d.it), box, kept: chosen, owner: String(i) });
      named.push(String(i));
      found.push({ d, lines, x: at.x, y: at.y - (d.kind === "bar" || d.kind === "frame" ? ((lines.length - 1) * (FONT + 1)) / zoom : 0), align });
    });
    const hidden = crowded(boxes);
    this.labels = found.filter((_, i) => !hidden.has(named[i]));
  }

  /** The item at a point of the screen: a symbol before a line, the nearest first. */
  private at(sx: number, sy: number): PageItem | undefined {
    const { zoom, x, y } = this.view;
    const p = { x: (sx - x) / zoom, y: (sy - y) / zoom };
    let best: { d: Drawn; off: number } | undefined;
    for (const d of this.drawn) {
      if (!d.it.id) continue;
      const reach = d.points.length > 1 ? 5 / zoom : Math.max(this.across(d) / 2, 4 / zoom);
      if (p.x < d.box.x1 - reach || p.x > d.box.x2 + reach || p.y < d.box.y1 - reach || p.y > d.box.y2 + reach) continue;
      let off = Infinity;
      if (d.points.length > 1) {
        for (let i = 1; i < d.points.length; i++) {
          const [a, b] = [d.points[i - 1], d.points[i]];
          const [dx, dy] = [b.x - a.x, b.y - a.y];
          const t = dx || dy ? Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / (dx * dx + dy * dy))) : 0;
          off = Math.min(off, Math.hypot(p.x - a.x - t * dx, p.y - a.y - t * dy));
        }
        // Behind the symbols, and wires behind what they join; a frame holds all of it.
        if (d.kind === "frame") off = reach * 1000;
        else if (off <= reach) off += reach * (d.kind === "wire" ? 200 : 100);
        else off = Infinity;
      } else off = Math.hypot(p.x - d.points[0].x, p.y - d.points[0].y);
      if (off < (best?.off ?? Infinity)) best = { d, off };
    }
    return best?.d.it;
  }

  private listen(): void {
    let from: { x: number; y: number; moved: boolean; button: number } | undefined;
    const c = this.canvas;
    c.addEventListener("pointerdown", (e) => {
      from = { x: e.clientX, y: e.clientY, moved: false, button: e.button };
      c.setPointerCapture(e.pointerId);
      this.hooks.hover(undefined, 0, 0);
    });
    c.addEventListener("pointermove", (e) => {
      if (!from) {
        this.hooks.hover(this.at(e.offsetX, e.offsetY), e.clientX, e.clientY);
        return;
      }
      const [dx, dy] = [e.clientX - from.x, e.clientY - from.y];
      if (!from.moved && Math.hypot(dx, dy) < 4) return;
      from = { ...from, x: e.clientX, y: e.clientY, moved: true };
      this.view.x += dx;
      this.view.y += dy;
      this.settle();
    });
    c.addEventListener("pointerup", (e) => {
      if (from && !from.moved && from.button === 0) this.pick(this.at(e.offsetX, e.offsetY));
      from = undefined;
    });
    c.addEventListener("pointercancel", () => (from = undefined));
    c.addEventListener("pointerleave", () => this.hooks.hover(undefined, 0, 0));
    c.addEventListener("contextmenu", (e) => e.preventDefault());
    // Middle-button autoscroll.
    c.addEventListener("mousedown", (e) => {
      if (e.button === 1) e.preventDefault();
    });
    c.addEventListener("dblclick", (e) => {
      const it = this.at(e.offsetX, e.offsetY);
      if (it) this.hooks.open(it);
    });
  }
}
