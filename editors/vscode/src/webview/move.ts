// Moving what a diagram draws: the items picked go where they are dragged, and the wires and lines
// that end at them follow, keeping their level and upright stretches so.

export interface Point {
  x: number;
  y: number;
}

/** Something drawn, as far as moving it goes. */
export interface Piece {
  points: Point[];
  /** Wires end on it anywhere along it. */
  bar: boolean;
  /** A terminal's wire, and the node that joins it to others. */
  wire: boolean;
  node?: string;
  /** A line or wire: the pieces its first and last points are at. */
  ends?: [number | null, number | null];
}

const near = (a: number, b: number, eps: number) => Math.abs(a - b) <= eps;

/** The point of the line along `points` nearest to `p`. */
export function nearest(points: Point[], p: Point): Point {
  let [best, off] = [points[0], Math.hypot(p.x - points[0].x, p.y - points[0].y)];
  for (let i = 1; i < points.length; i++) {
    const [a, b] = [points[i - 1], points[i]];
    const [dx, dy] = [b.x - a.x, b.y - a.y];
    const t = dx || dy ? Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / (dx * dx + dy * dy))) : 0;
    const q = { x: a.x + t * dx, y: a.y + t * dy };
    const d = Math.hypot(p.x - q.x, p.y - q.y);
    if (d < off) [best, off] = [q, d];
  }
  return best;
}

/** `points` without those that repeat one or lie on a level or upright stretch. */
function plain(points: Point[], eps: number): Point[] {
  const out: Point[] = [];
  for (const p of points) {
    const [a, b] = [out[out.length - 2], out[out.length - 1]];
    if (b && near(b.x, p.x, eps) && near(b.y, p.y, eps)) {
      if (points[points.length - 1] === p && out.length > 1) out[out.length - 1] = p;
      else if (points[points.length - 1] === p) out.push(p);
      continue;
    }
    if (a && ((near(a.x, b.x, eps) && near(b.x, p.x, eps)) || (near(a.y, b.y, eps) && near(b.y, p.y, eps)))) out.pop();
    out.push(p);
  }
  return out;
}

/** The line along `points` with its ends at `a` and `b` now: its bends go along, and, with `bend`, one
 * that was straight gets two of them where it no longer can be. `eps`: how far off level still is
 * level. */
function stretch(points: Point[], a: Point, b: Point, eps: number, bend: boolean): Point[] {
  const p = plain(points, eps);
  const n = p.length;
  const level = (i: number) => near(p[i].y, p[i + 1].y, eps);
  const upright = (i: number) => near(p[i].x, p[i + 1].x, eps);
  if (n < 2) return [a];
  if (n === 2) {
    if (!bend || near(a.x, b.x, eps) || near(a.y, b.y, eps) || level(0) === upright(0)) return [a, b];
    const [x, y] = [(a.x + b.x) / 2, (a.y + b.y) / 2];
    return level(0) ? [a, { x, y: a.y }, { x, y: b.y }, b] : [a, { x: a.x, y }, { x: b.x, y }, b];
  }
  const out = p.map((q) => ({ ...q }));
  [out[0], out[n - 1]] = [a, b];
  if (level(0)) out[1].y = a.y;
  else if (upright(0)) out[1].x = a.x;
  if (level(n - 2)) out[n - 2].y = b.y;
  else if (upright(n - 2)) out[n - 2].x = b.x;
  return plain(out, eps);
}

/** The pieces that move with `picked`, by index: a bar is drawn for its node and for its busbar
 * sections, and any of these brings the others. */
export function together(pieces: Piece[], ids: (string | undefined)[], picked: Iterable<number>, eps: number): Set<number> {
  const out = new Set(picked);
  for (const i of [...out]) {
    const { bar, node, points } = pieces[i];
    if (!bar) continue;
    const bus = node ?? ids[i];
    pieces.forEach((o, k) => {
      if (!o.bar || (o.node ?? ids[k]) !== bus) return;
      const off = Math.min(...o.points.map((p) => distance(points, p)), ...points.map((p) => distance(o.points, p)));
      if (off <= eps) out.add(k);
    });
  }
  return out;
}

const distance = (points: Point[], p: Point) => {
  const q = nearest(points, p);
  return Math.hypot(p.x - q.x, p.y - q.y);
};

/**
 * Where pieces are after some moved, each of `by` by so much: the new points of these and of all
 * that ends at them. With `slide`, wires keep straight where they can by ending elsewhere on a
 * busbar; with `bend`, they get bends where they cannot, rather than run aslant. `eps`: how far off
 * level still is level.
 */
export function follow(pieces: Piece[], by: Map<number, Point>, eps: number, { slide = false, bend = true } = {}): Map<number, Point[]> {
  by = new Map(by);
  // Wires joined where no node is drawn go along whole if what they come from all does.
  const joints = new Map<string, number[]>();
  pieces.forEach((p, i) => {
    if (p.wire && p.node && p.ends && (p.ends[0] === null) !== (p.ends[1] === null)) joints.set(p.node, [...(joints.get(p.node) ?? []), i]);
  });
  for (const wires of joints.values()) {
    const shifts = wires.map((i) => by.get(pieces[i].ends?.find((e) => e !== null) as number));
    if (shifts.every((s) => s && s.x === shifts[0]?.x && s.y === shifts[0]?.y)) wires.forEach((i) => by.set(i, shifts[0] as Point));
  }
  const shifted = (p: Point, d: Point) => ({ x: p.x + d.x, y: p.y + d.y });
  const out = new Map<number, Point[]>();
  for (const [i, d] of by) out.set(i, pieces[i].points.map((p) => shifted(p, d)));
  pieces.forEach((piece, i) => {
    if (by.has(i) || !piece.ends) return;
    const [da, db] = piece.ends.map((e) => (e === null ? undefined : by.get(e)));
    if (!da && !db) return;
    const { points, ends } = piece;
    if (points.length === 1 || (da && db && da.x === db.x && da.y === db.y)) {
      out.set(i, points.map((p) => shifted(p, (da ?? db) as Point)));
      return;
    }
    const was = [points[0], points[points.length - 1]];
    const now = [da, db].map((d, k) => (d ? shifted(was[k], d) : was[k]));
    if (slide) {
      const straight = plain(points, eps).length === 2 && near(was[0].x, was[1].x, eps) !== near(was[0].y, was[1].y, eps);
      [da, db].forEach((d, k) => {
        const end = ends[k];
        if (end === null || !pieces[end].bar || pieces[end].points.length < 2) return;
        // On a bar that moved, where it was along it; on one that did not, across from what moved.
        if (d) now[k] = nearest(out.get(end) as Point[], was[k]);
        else if (straight) now[k] = nearest(pieces[end].points, now[1 - k]);
      });
    }
    out.set(i, stretch(points, now[0], now[1], eps, bend));
  });
  return out;
}
