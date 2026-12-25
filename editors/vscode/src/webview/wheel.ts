// Zooming faster or slower with keys held: Shift faster, Ctrl and Shift slower. Not Ctrl alone, as
// browsers send a pinch on a touchpad as a wheel turned with Ctrl held (but never with Shift); not
// Alt, which shows the browser's menu and which window managers take for themselves. As cimlens has
// it (web/src/grid/wheel.ts).

import type { Core } from "cytoscape";

/**
 * How far a notch of a wheel zooms, as a power of ten: what Cytoscape's own wheel zoom came to for a
 * wheel it took for one turned in notches, at the sensitivity of 0.8 these grids had (×1.022).
 */
export const NOTCH = (3 / 250) * 0.8;

/** How far a smooth wheel (a touchpad, a pinch) zooms, as a power of ten, per pixel turned. */
export const PER_PIXEL = 0.8 / 250;

/** The most one wheel event zooms, as a power of ten: one wild event is not a leap. */
export const MOST = 0.5;

/**
 * A notch's size in pixels, as the wheel turned shows it: the smallest of its turns in whole
 * notches yet, starting from 100, as Chrome's. Kept per page: one wheel is all one hand turns.
 */
export const notched = { size: 100, seen: false };

/**
 * A turn in pixels, whatever unit the browser gave it in. Its unit read first: Firefox gives a
 * page that reads `deltaY` before `deltaMode` the turn in pixels instead of lines, a notch some
 * 57 px, which would be taken for a touchpad's turn and zoom fiftyfold a notch's.
 */
export function pixelsOf(e: Pick<WheelEvent, 'deltaY' | 'deltaMode'>): number {
  const mode = e.deltaMode;
  return e.deltaY * (mode === 1 ? 100 / 3 : mode === 2 ? 800 : 1);
}

/**
 * How far one wheel event zooms, as a power of ten, positive in; `factor` from `wheelFactor`.
 * Cytoscape decides from the first few turns whether a wheel turns in notches, and from then on
 * divides every turn by the smallest it saw: one turn of a pixel (a touchpad brushed, a smooth
 * scroll's last step) and each notch zoomed ninefold, until the drawing was made anew. Here each
 * turn is judged on its own: whole multiples of 5 pixels, as notches come, step by notches; any
 * other turn (a touchpad's, a pinch's) by pixels. Only notches tell the notch's size.
 */
export function zoomOf(e: Pick<WheelEvent, 'deltaY' | 'deltaMode'>, factor: number, notch = notched): number {
  const px = pixelsOf(e);
  const size = Math.abs(px);
  if (size === 0) return 0;
  let decades: number;
  if (size >= 20 && size % 5 === 0) {
    if (!notch.seen || size < notch.size) Object.assign(notch, { size, seen: true });
    decades = NOTCH * (size / notch.size);
  } else decades = PER_PIXEL * size;
  return -Math.sign(px) * Math.min(MOST, decades * factor);
}

/** How much slower, or faster, the wheel zooms with Ctrl and Shift, or Shift, held. */
export const SLOW = 0.25;
export const FAST = 4;

/** The factor the wheel zooms by for `e`: Shift faster, Ctrl (or ⌘) and Shift slower, else 1. */
export function wheelFactor(e: Pick<WheelEvent, 'shiftKey' | 'ctrlKey' | 'metaKey'>): number {
  return !e.shiftKey ? 1 : e.ctrlKey || e.metaKey ? SLOW : FAST;
}

/**
 * Before whatever zooms inside `view` sees a wheel turn, calls `speed` with that turn's factor (and
 * the turn), so that it can set its sensitivity. A turn with Shift held that the browser made sideways (most
 * do: Shift with the wheel scrolls across) is sent on upright instead, so that it still zooms.
 */
export function zoomSpeeds(view: HTMLElement, speed: (factor: number, e: WheelEvent) => void): () => void {
  const wheel = (e: WheelEvent) => {
    // Its unit before anything reads its size, or Firefox gives it in pixels (see `pixelsOf`):
    // this listener is the first to see it.
    void e.deltaMode;
    if (!(e.target instanceof Node) || !view.contains(e.target)) return;
    if (e.shiftKey && e.deltaY === 0 && e.deltaX !== 0) {
      e.preventDefault();
      e.stopImmediatePropagation();
      e.target.dispatchEvent(
        new WheelEvent('wheel', {
          deltaY: e.deltaX,
          deltaMode: e.deltaMode,
          clientX: e.clientX,
          clientY: e.clientY,
          screenX: e.screenX,
          screenY: e.screenY,
          shiftKey: true,
          altKey: e.altKey,
          ctrlKey: e.ctrlKey,
          metaKey: e.metaKey,
          bubbles: true,
          cancelable: true,
          composed: true,
        }),
      );
      return;
    }
    speed(wheelFactor(e), e);
  };
  // On the window and capturing: before Cytoscape's own listener, which captures on its container.
  window.addEventListener('wheel', wheel, { capture: true, passive: false });
  return () => window.removeEventListener('wheel', wheel, { capture: true });
}

/** Cytoscape's renderer, as far as this uses it: not in its types. */
interface Renderer {
  wheelSensitivity?: number;
  hoverData?: { dragging?: boolean; draggingEles?: boolean; cxtStarted?: boolean };
}

/**
 * The wheel zooms the Cytoscape drawing in `view` by `zoomOf`, about the pointer. Cytoscape still
 * takes the turn (for its snapshot while zooming, and its `scrollzoom`), at a sensitivity of 0.
 */
export function cytoscapeWheel(view: HTMLElement, cy: () => Core | undefined): () => void {
  return zoomSpeeds(view, (factor, e) => {
    const core = cy();
    const renderer = (core as unknown as { renderer?: () => Renderer | undefined } | undefined)?.renderer?.();
    if (!core || !renderer || core.destroyed()) return;
    renderer.wheelSensitivity = 0;
    if (!core.zoomingEnabled() || !core.userZoomingEnabled() || !core.panningEnabled() || !core.userPanningEnabled()) return;
    const held = renderer.hoverData;
    if (held?.dragging || held?.draggingEles || held?.cxtStarted) return;
    const decades = zoomOf(e, factor);
    if (!decades) return;
    const box = core.container()!.getBoundingClientRect();
    core.zoom({ level: core.zoom() * 10 ** decades, renderedPosition: { x: e.clientX - box.left, y: e.clientY - box.top } });
  });
}
