import { type PointerEvent, useEffect, useState } from "react";

/** How a drawing is shown: moved by `x`, `y` and then scaled by `k`. */
export type View = { x: number; y: number; k: number };

export type Size = { width: number; height: number };

/** A part of the drawing, in the drawing's own units. */
export type Box = { x: number; y: number } & Size;

export const ZOOM = { min: 0.2, max: 2 };

/**
 * Scaled about `at`, a point in the viewport, so what is under the pointer stays
 * there. `fitted` is the scale the whole drawing is seen at, which can be below
 * the smallest zoom and has to stay in reach.
 */
export function zoomAt(
  view: View,
  factor: number,
  at: { x: number; y: number },
  fitted: number = ZOOM.min,
): View {
  const k = Math.min(ZOOM.max, Math.max(Math.min(ZOOM.min, view.k, fitted), view.k * factor));
  const kept = k / view.k;
  return { k, x: at.x - (at.x - view.x) * kept, y: at.y - (at.y - view.y) * kept };
}

/** Moved just enough to bring a box inside the viewport, or not at all. */
export function reveal(view: View, box: Box, viewport: Size): View {
  const margin = 24;
  const left = view.x + box.x * view.k;
  const top = view.y + box.y * view.k;
  const right = left + box.width * view.k;
  const bottom = top + box.height * view.k;
  let { x, y } = view;
  if (left < margin) x += margin - left;
  else if (right > viewport.width - margin) x -= right - (viewport.width - margin);
  if (top < margin) y += margin - top;
  else if (bottom > viewport.height - margin) y -= bottom - (viewport.height - margin);
  return { ...view, x, y };
}

/**
 * A drawing the reader pans and zooms. It is fitted to the viewport by `fit`
 * until they move it. `drag` goes on what they take hold of, `setViewport` on
 * the element the drawing is seen through.
 */
export function usePanZoom(drawing: Size, fit: (drawing: Size, viewport: Size) => View) {
  // Held in state, not a ref: it is observed from the moment it is attached.
  const [viewport, setViewport] = useState<HTMLDivElement | null>(null);
  const [measured, setMeasured] = useState<Size | null>(null);
  // Null until the reader moves it: until then it is fitted to the viewport.
  const [moved, setMoved] = useState<View | null>(null);
  const view = moved ?? (measured ? fit(drawing, measured) : null);

  useEffect(() => {
    if (!viewport) return;
    const observer = new ResizeObserver(() => {
      const { clientWidth: width, clientHeight: height } = viewport;
      // A hidden tab is measured as nothing, which is no size to fit or reveal in,
      // and coming back to the size it had is no change.
      if (width === 0 || height === 0) return;
      setMeasured((was) =>
        was?.width === width && was.height === height ? was : { width, height },
      );
    });
    observer.observe(viewport);
    return () => observer.disconnect();
  }, [viewport]);

  // A pinch arrives as a wheel with Ctrl held, and a two-finger drag as a plain
  // wheel. React listens to wheels passively, so it could not keep the page from
  // scrolling or zooming as well. Several wheels can arrive before a render, so
  // each builds on the last rather than on the view this render drew.
  useEffect(() => {
    if (!viewport || !measured) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const bounds = viewport.getBoundingClientRect();
      const at = { x: event.clientX - bounds.left, y: event.clientY - bounds.top };
      setMoved((current) => {
        const fitted = fit(drawing, measured);
        const from = current ?? fitted;
        return event.ctrlKey
          ? zoomAt(from, Math.exp(-event.deltaY / 100), at, fitted.k)
          : { ...from, x: from.x - event.deltaX, y: from.y - event.deltaY };
      });
    };
    viewport.addEventListener("wheel", onWheel, { passive: false });
    return () => viewport.removeEventListener("wheel", onWheel);
  }, [viewport, measured, drawing, fit]);

  function drag(event: PointerEvent<SVGElement>) {
    if (!view) return;
    const handle = event.currentTarget;
    const start = { x: event.clientX, y: event.clientY };
    const from = view;
    handle.setPointerCapture(event.pointerId);
    const onMove = (move: globalThis.PointerEvent) => {
      setMoved({ ...from, x: from.x + move.clientX - start.x, y: from.y + move.clientY - start.y });
    };
    const ends = ["pointerup", "pointercancel", "lostpointercapture"] as const;
    const onEnd = () => {
      handle.removeEventListener("pointermove", onMove);
      for (const end of ends) handle.removeEventListener(end, onEnd);
    };
    handle.addEventListener("pointermove", onMove);
    for (const end of ends) handle.addEventListener(end, onEnd);
  }

  function zoomBy(factor: number) {
    if (!measured || !view) return;
    const centre = { x: measured.width / 2, y: measured.height / 2 };
    setMoved(zoomAt(view, factor, centre, fit(drawing, measured).k));
  }

  return { setViewport, measured, view, setMoved, drag, zoomBy };
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;
  const fc = await import("fast-check");

  describe("zoomAt", () => {
    it("keeps the point under the pointer where it was", () => {
      const view = zoomAt({ x: 10, y: 20, k: 1 }, 2, { x: 110, y: 120 });

      expect(view).toEqual({ k: 2, x: -90, y: -80 });
      // The drawing's point (100, 100) was at (110, 120), and still is.
      expect(view.x + 100 * view.k).toBe(110);
      expect(view.y + 100 * view.k).toBe(120);
    });

    it("stops at its bounds", () => {
      expect(zoomAt({ x: 0, y: 0, k: 1.5 }, 4, { x: 0, y: 0 }).k).toBe(ZOOM.max);
      expect(zoomAt({ x: 0, y: 0, k: 0.3 }, 0.1, { x: 0, y: 0 }).k).toBe(ZOOM.min);
    });

    it("does not jump from a view fitted below its bounds", () => {
      const fitted = { x: 0, y: 0, k: 0.1 };
      const at = { x: 0, y: 0 };
      expect(zoomAt(fitted, 0.8, at, 0.1).k).toBe(0.1);
      const closer = zoomAt(fitted, 1.25, at, 0.1);
      expect(closer.k).toBeCloseTo(0.125);
      expect(zoomAt(closer, 0.8, at, 0.1).k).toBeCloseTo(0.1);
    });
  });

  describe("reveal", () => {
    it("moves only as far as it takes to show a box", () => {
      const viewport = { width: 600, height: 400 };
      const shown = { x: 0, y: 0, k: 1 };
      const size = { width: 208, height: 66 };

      expect(reveal(shown, { x: 100, y: 100, ...size }, viewport)).toEqual(shown);
      expect(reveal(shown, { x: 500, y: 500, ...size }, viewport)).toEqual({
        k: 1,
        x: 600 - 24 - (500 + size.width),
        y: 400 - 24 - (500 + size.height),
      });
    });
  });

  describe("for any view", () => {
    const number = (min: number, max: number) => fc.double({ min, max, noNaN: true });
    const view = fc.record({ x: number(-1e4, 1e4), y: number(-1e4, 1e4), k: number(0.05, 2) });

    it("zooms about the pointer, and within the bounds", async () => {
      const pointer = fc.record({ x: number(0, 2e3), y: number(0, 2e3) });
      await fc.assert(
        fc.property(view, number(0.1, 10), pointer, (from, factor, at) => {
          const to = zoomAt(from, factor, at);
          expect((at.x - to.x) / to.k).toBeCloseTo((at.x - from.x) / from.k, 3);
          expect((at.y - to.y) / to.k).toBeCloseTo((at.y - from.y) / from.k, 3);
          expect(to.k).toBeGreaterThanOrEqual(Math.min(from.k, ZOOM.min));
          expect(to.k).toBeLessThanOrEqual(ZOOM.max);
        }),
      );
    });

    it("reveals the whole of a box that fits, and then has nothing left to do", async () => {
      const viewport = { width: 600, height: 400 };
      const box = fc.record({
        x: number(-1e4, 1e4),
        y: number(-1e4, 1e4),
        width: number(1, 270),
        height: number(1, 170),
      });
      await fc.assert(
        fc.property(view, box, (from, wanted) => {
          const to = reveal(from, wanted, viewport);
          const [left, top] = [to.x + wanted.x * to.k, to.y + wanted.y * to.k];
          expect(left).toBeGreaterThan(24 - 1e-6);
          expect(top).toBeGreaterThan(24 - 1e-6);
          expect(left + wanted.width * to.k).toBeLessThan(600 - 24 + 1e-6);
          expect(top + wanted.height * to.k).toBeLessThan(400 - 24 + 1e-6);
          const again = reveal(to, wanted, viewport);
          expect(again.x).toBeCloseTo(to.x, 6);
          expect(again.y).toBeCloseTo(to.y, 6);
        }),
      );
    });
  });
}
