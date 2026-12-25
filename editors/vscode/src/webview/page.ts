// A diagram as drawn (`cimoxide/page`): the whole page at once, substations
// drawn out beside those that are a symbol, with the lines between them. On a
// canvas of its own, not in Cytoscape: a page is thousands of lines that join
// no two nodes, and stays smooth to pan and zoom only if they are stroked together.

import { drawnSymbol, Symbol, symbolSvg } from "../symbols";
import { Box, crowded, Label } from "./declutter";
import { follow, nearest, Piece, Point, together } from "./move";

export interface PageItem {
  /** None for a text or a line that stands for no object. */
  id?: string;
  /** The `DiagramObject` drawing it; none on a page laid out by the server. */
  object?: string;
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
  /** A line or wire: the items its first and last points are at, by index. */
  ends?: [number | null, number | null];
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
  /** Items were dragged elsewhere. */
  moved(): void;
}

function offLine(points: Point[], p: Point): number {
  const q = nearest(points, p);
  return Math.hypot(p.x - q.x, p.y - q.y);
}

type Kind = "frame" | "substation" | "line" | "wire" | "bar" | "node" | "switch" | "equipment" | "text";

interface Drawn {
  it: PageItem;
  kind: Kind;
  symbol: Symbol;
  points: Point[];
  box: Box;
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

/** The page's items as pieces to move, y downwards. */
export function pieces(page: Page): Piece[] {
  return page.items.map((it) => {
    const kind = kindOf(it);
    return {
      points: it.points.map(([x, y]) => ({ x, y: page.flipY ? -y : y })),
      bar: kind === "bar" || kind === "node",
      wire: /Terminal$/.test(it.class),
      node: it.node,
      ends: it.ends,
    };
  });
}

/** How far off level still is level, on a page. */
export const slack = (page: Page) => page.symbol / 50;

function boxOf(points: Point[]): Box {
  const b = { x1: Infinity, y1: Infinity, x2: -Infinity, y2: -Infinity };
  for (const { x, y } of points) {
    b.x1 = Math.min(b.x1, x);
    b.y1 = Math.min(b.y1, y);
    b.x2 = Math.max(b.x2, x);
    b.y2 = Math.max(b.y2, y);
  }
  return b;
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
  /** Whether items can be dragged. */
  private editing = false;
  /** What was moved and is not saved, by index: its new points. */
  private readonly moves = new Map<number, Point[]>();
  /** While dragging: the pieces as they were, those dragged, and where to now. */
  private drag: { pieces: Piece[]; grabbed: Set<number>; by: Point; to: Map<number, Point[]> } | undefined;
  /** While selecting what is in a rectangle: its corners, on the screen. */
  private frameFrom: Box | undefined;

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

  /** Shows `page`; the same one again (after a validation) where the view was, and with what was
   * moved but not saved where it was moved to. */
  show(page: Page): void {
    const same = this.page?.id === page.id;
    const unsaved = new Map<string, Point[]>();
    if (same && this.moves.size) {
      // Laid out anew, everything may be elsewhere: what is shown stays until it is saved.
      if (!this.page?.items.some((it) => it.object)) return;
      for (const [i, points] of this.moves) unsaved.set(this.page.items[i].object as string, points);
    }
    const picked = new Set([...this.selected].map((it) => it.id));
    this.page = page;
    this.moves.clear();
    this.drag = undefined;
    const placed = pieces(page);
    this.drawn = page.items.map((it, i) => {
      const { points } = placed[i];
      return { it, kind: kindOf(it), symbol: drawnSymbol(it.class, it.open, it.terminals), points, box: boxOf(points), colour: "" };
    });
    page.items.forEach((it, i) => {
      const points = it.object && unsaved.get(it.object);
      if (points) this.put(i, points);
    });
    this.selected.clear();
    this.hits = undefined;
    if (same) for (const it of page.items) if (it.id && picked.has(it.id)) this.selected.add(it);
    if (!same) this.fit();
    this.repaint();
  }

  /** Lets items be dragged, or no longer. */
  edit(on: boolean): void {
    this.editing = on;
    this.canvas.style.cursor = "";
  }

  /** Forgets what was moved: saved, or, with `back`, put back where it was. */
  settled(back = false): void {
    if (back && this.page) {
      const placed = pieces(this.page);
      for (const i of this.moves.keys()) this.put(i, placed[i].points);
    }
    this.moves.clear();
    this.repaint();
  }

  /** Every item, and those moved, with their points in the page's own coordinates. */
  items(): { it: PageItem; moved: boolean; points: [number, number][] }[] {
    const y = this.page?.flipY ? -1 : 1;
    return this.drawn.map((d, i) => ({ it: d.it, moved: this.moves.has(i), points: d.points.map((p): [number, number] => [p.x, y * p.y || 0]) }));
  }

  private put(i: number, points: Point[]): void {
    this.moves.set(i, points);
    Object.assign(this.drawn[i], { points, box: boxOf(points) });
  }

  /** Whether an item can be dragged: what lies between others follows them. */
  private movable(it: PageItem): boolean {
    const kind = kindOf(it);
    return kind !== "line" && kind !== "wire";
  }

  /** What to drag from `it`: all that is selected, if it is among it; of a frame, what it holds. */
  private grab(it: PageItem): NonNullable<PageView["drag"]> | undefined {
    if (!this.page || !this.movable(it)) return undefined;
    const now = pieces(this.page);
    for (const [i, points] of this.moves) now[i].points = points;
    // Drawn twice, an object is selected in both places, but one of them is dragged.
    const several = this.selected.has(it) && [...this.selected].some((o) => o.id !== it.id);
    const items = several ? [...this.selected].filter((o) => o.id !== it.id && this.movable(o)).concat(it) : [it];
    const subs = new Set(items.filter((o) => o.class === "Substation" && o.points.length > 1).map((o) => o.id));
    const picked = this.page.items.flatMap((o, i) => (items.includes(o) || (o.substation && subs.has(o.substation)) ? [i] : []));
    return { pieces: now, grabbed: together(now, this.page.items.map((o) => o.id), picked, this.page.symbol / 2), by: { x: 0, y: 0 }, to: new Map() };
  }

  /** What was grabbed, dragged so far on the screen. */
  private dragged(dx: number, dy: number): void {
    if (!this.drag || !this.page) return;
    const { zoom } = this.view;
    // A little aside is not: what is in a row stays in it.
    const by = { x: Math.abs(dx) < 6 ? 0 : dx / zoom, y: Math.abs(dy) < 6 ? 0 : dy / zoom };
    const whole = [...this.drag.grabbed].some((i) => this.drawn[i].kind === "frame");
    this.drag.by = by;
    const before = this.drag.to;
    this.drag.to = follow(this.drag.pieces, new Map([...this.drag.grabbed].map((i) => [i, by])), slack(this.page), { slide: !whole });
    const same = before.size === this.drag.to.size;
    for (const i of before.keys()) if (!this.drag.to.has(i)) Object.assign(this.drawn[i], { points: this.drag.pieces[i].points, box: boxOf(this.drag.pieces[i].points) });
    for (const [i, points] of this.drag.to) Object.assign(this.drawn[i], { points, box: boxOf(points) });
    // The lines at rest are stroked together, once; those that follow at every frame.
    if (!same) this.strokes = undefined;
    this.settle();
  }

  /** Let go of what is dragged: there, or, with `back`, where it was. */
  private dropped(back: boolean): void {
    const { drag } = this;
    if (!drag) return;
    this.drag = undefined;
    const there = !!(drag.by.x || drag.by.y);
    for (const [i, points] of drag.to) {
      if (back || !there) Object.assign(this.drawn[i], { points: drag.pieces[i].points, box: boxOf(drag.pieces[i].points) });
      else this.put(i, points);
    }
    this.strokes = undefined;
    this.settle(true);
    if (!back && there) this.hooks.moved();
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

  /** Selects `it`; with `add`, besides what is, or no longer. */
  private pick(it: PageItem | undefined, add = false): void {
    if (add) {
      if (!it) return;
      const on = !this.selected.has(it);
      for (const d of this.drawn) if (d.it === it || (it.id && d.it.id === it.id)) this.selected[on ? "add" : "delete"](d.it);
      this.hooks.select(this.current);
      this.settle(true);
      return;
    }
    this.selected.clear();
    // An object may be drawn more than once.
    if (it) for (const d of this.drawn) if (d.it === it || (it.id && d.it.id === it.id)) this.selected.add(d.it);
    this.hooks.select(it);
    this.settle(true);
  }

  private bounds(of: Drawn[]): Box {
    const b = { x1: Infinity, y1: Infinity, x2: -Infinity, y2: -Infinity };
    for (const { box } of of) {
      b.x1 = Math.min(b.x1, box.x1);
      b.y1 = Math.min(b.y1, box.y1);
      b.x2 = Math.max(b.x2, box.x2);
      b.y2 = Math.max(b.y2, box.y2);
    }
    return b;
  }

  private to(b: Box, most: number): void {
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

  private makeStrokes(of: Drawn[]): NonNullable<PageView["strokes"]> {
    const symbol = this.page?.symbol ?? 1;
    const by = new Map<string, NonNullable<PageView["strokes"]>[number]>();
    for (const d of of) {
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
  private inView(box: Box, by: number): boolean {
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
    const live = this.drag?.to;
    this.strokes ??= this.makeStrokes(live ? this.drawn.filter((_, i) => !live.has(i)) : this.drawn);
    const following = live ? this.makeStrokes([...live.keys()].map((i) => this.drawn[i])) : [];
    for (const s of [...this.strokes, ...following]) {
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
    if (this.frameFrom) {
      const { x1, y1, x2, y2 } = this.frameFrom;
      g.strokeStyle = theme.focus;
      g.lineWidth = 1;
      g.strokeRect(x1, y1, x2 - x1, y2 - y1);
    }
  }

  /** Whether an item is named to the right of its symbol. */
  private beside(d: Drawn): boolean {
    return !!this.page?.beside && d.points.length === 1 && d.kind !== "substation" && d.kind !== "text";
  }

  /** How far below its point, in pixels, an item's label has its first line. */
  private offset(d: Drawn): number {
    if (d.kind === "bar" || d.kind === "frame") return -5;
    if (this.beside(d) || d.kind === "line" || d.kind === "text") return FONT / 3;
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
      const priority = KIND_RANK[d.kind] * 10 + this.hooks.rank(d.it);
      // Symbols are in the way of the names that matter less.
      if (d.points.length === 1 && (d.kind === "substation" || (px >= 9 && (d.kind === "equipment" || d.kind === "switch"))) && this.inView(d.box, 0)) {
        const [r, cx, cy] = [(this.across(d) * zoom) / 2, d.points[0].x * zoom + x, d.points[0].y * zoom + y];
        boxes.push({ id: `${i}#shape`, priority, box: { x1: cx - r, y1: cy - r, x2: cx + r, y2: cy + r }, kept: true, owner: String(i), shape: true });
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
        at = { x: d.box.x1, y: d.box.y1 - ((lines.length - 1) * (FONT + 1)) / zoom };
        align = "left";
      }
      const [sx, sy] = [at.x * zoom + x, at.y * zoom + y + this.offset(d)];
      const left = align === "left" ? sx : sx - width / 2;
      const box = { x1: left, y1: sy - FONT, x2: left + width, y2: sy + (lines.length - 1) * (FONT + 1) + 2 };
      if (box.x2 < 0 || box.x1 > this.host.clientWidth || box.y2 < 0 || box.y1 > this.host.clientHeight) return;
      boxes.push({ id: String(i), priority, box, kept: chosen, owner: String(i) });
      named.push(String(i));
      found.push({ d, lines, x: at.x, y: at.y, align });
    });
    const hidden = crowded(boxes);
    this.labels = found.filter((_, i) => !hidden.has(named[i]));
  }

  /** Selects, besides what is, all that can be moved and is wholly in a rectangle of the screen. */
  private pickIn({ x1, y1, x2, y2 }: Box): void {
    const { zoom, x, y } = this.view;
    const [left, right] = [(Math.min(x1, x2) - x) / zoom, (Math.max(x1, x2) - x) / zoom];
    const [top, bottom] = [(Math.min(y1, y2) - y) / zoom, (Math.max(y1, y2) - y) / zoom];
    for (const d of this.drawn) {
      if (d.it.id && this.movable(d.it) && d.box.x1 >= left && d.box.x2 <= right && d.box.y1 >= top && d.box.y2 <= bottom) this.selected.add(d.it);
    }
    this.hooks.select(undefined);
    this.settle(true);
  }

  /** The item at a point of the screen: a symbol before a line, the nearest first; with
   * `movable`, of what can be dragged. */
  private at(sx: number, sy: number, movable = false): PageItem | undefined {
    const { zoom, x, y } = this.view;
    const p = { x: (sx - x) / zoom, y: (sy - y) / zoom };
    let best: { d: Drawn; off: number } | undefined;
    for (const d of this.drawn) {
      if (!d.it.id || (movable && !this.movable(d.it))) continue;
      const reach = d.points.length > 1 ? 5 / zoom : Math.max(this.across(d) / 2, 4 / zoom);
      if (p.x < d.box.x1 - reach || p.x > d.box.x2 + reach || p.y < d.box.y1 - reach || p.y > d.box.y2 + reach) continue;
      let off = Math.hypot(p.x - d.points[0].x, p.y - d.points[0].y);
      if (d.points.length > 1) {
        off = offLine(d.points, p);
        // Behind the symbols, and wires behind what they join; a frame holds all of it.
        if (d.kind === "frame") off = reach * 1000;
        else if (off <= reach) off += reach * (d.kind === "wire" ? 200 : 100);
        else off = Infinity;
      }
      if (off < (best?.off ?? Infinity)) best = { d, off };
    }
    return best?.d.it;
  }

  private listen(): void {
    let from: { x: number; y: number; moved: boolean; button: number; it?: PageItem } | undefined;
    const c = this.canvas;
    c.addEventListener("pointerdown", (e) => {
      from = { x: e.clientX, y: e.clientY, moved: false, button: e.button };
      // Editing, what is under the pointer is dragged, and with Shift held, a rectangle selects.
      if (this.editing && e.button === 0) {
        if (e.shiftKey) this.frameFrom = { x1: e.offsetX, y1: e.offsetY, x2: e.offsetX, y2: e.offsetY };
        else from.it = this.at(e.offsetX, e.offsetY, true);
      }
      c.setPointerCapture(e.pointerId);
      this.hooks.hover(undefined, 0, 0);
    });
    c.addEventListener("pointermove", (e) => {
      if (!from) {
        const it = this.at(e.offsetX, e.offsetY);
        if (this.editing) c.style.cursor = this.at(e.offsetX, e.offsetY, true) ? "move" : "";
        this.hooks.hover(it, e.clientX, e.clientY);
        return;
      }
      const [dx, dy] = [e.clientX - from.x, e.clientY - from.y];
      if (!from.moved && Math.hypot(dx, dy) < 4) return;
      if (this.frameFrom) {
        from.moved = true;
        Object.assign(this.frameFrom, { x2: e.offsetX, y2: e.offsetY });
        this.soon();
        return;
      }
      if (!from.moved && from.it) this.drag = this.grab(from.it);
      if (this.drag) {
        from.moved = true;
        this.dragged(dx, dy);
        return;
      }
      from = { ...from, x: e.clientX, y: e.clientY, moved: true };
      this.view.x += dx;
      this.view.y += dy;
      this.settle();
    });
    c.addEventListener("pointerup", (e) => {
      if (this.frameFrom && from?.moved) this.pickIn(this.frameFrom);
      else if (from && !from.moved && from.button === 0) this.pick(this.at(e.offsetX, e.offsetY), !!this.frameFrom);
      this.frameFrom = from = undefined;
      this.dropped(false);
      this.soon();
    });
    c.addEventListener("pointercancel", () => {
      this.frameFrom = from = undefined;
      this.dropped(true);
    });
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
