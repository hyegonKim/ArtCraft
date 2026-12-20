import { describe, expect, test } from "vitest";
import {
  detectResponsiveLayout,
  minTouchTargetPx,
  TouchGestureTracker,
} from "../touch-gestures";

describe("VideoEditor Pad parity & Mobile multi-touch UX", () => {
  test("Pad (>= 600px) uses 100% desktop layout parity + 44px targets, Mobile (< 600px) uses compact touch + 48px", () => {
    expect(detectResponsiveLayout(1024, true, "auto")).toBe("pad");
    expect(detectResponsiveLayout(768, true, "auto")).toBe("pad");
    expect(minTouchTargetPx("pad")).toBe(44);

    expect(detectResponsiveLayout(390, true, "auto")).toBe("mobile");
    expect(minTouchTargetPx("mobile")).toBe(48);

    expect(detectResponsiveLayout(1440, false, "auto")).toBe("desktop");
    expect(minTouchTargetPx("desktop")).toBe(34);
  });

  test("recognizes 2-finger tap Undo, 3-finger tap Redo, 2-finger pinch zoom, long-press, and 280ms stylus palm rejection", () => {
    const tracker = new TouchGestureTracker();

    // 2-finger tap -> Undo
    tracker.onTouchStart(
      [
        { id: 1, x: 100, y: 100 },
        { id: 2, x: 180, y: 100 },
      ],
      1000,
    );
    expect(tracker.onTouchEnd([1, 2], 1120)).toEqual([{ type: "undo-2finger-tap" }]);

    // 3-finger tap -> Redo
    tracker.onTouchStart(
      [
        { id: 1, x: 100, y: 100 },
        { id: 2, x: 150, y: 100 },
        { id: 3, x: 200, y: 100 },
      ],
      2000,
    );
    expect(tracker.onTouchEnd([1, 2, 3], 2150)).toEqual([{ type: "redo-3finger-tap" }]);

    // 2-finger spread -> pinch-zoom
    tracker.onTouchStart(
      [
        { id: 10, x: 100, y: 200 },
        { id: 11, x: 200, y: 200 },
      ],
      3000,
    );
    const pinch = tracker.onTouchMove(
      [
        { id: 10, x: 75, y: 200 },
        { id: 11, x: 225, y: 200 },
      ],
      3060,
    );
    expect(pinch.some((g) => g.type === "pinch-zoom" && g.factor > 1.3)).toBe(true);
    tracker.onTouchEnd([10, 11], 3300);

    // Stylus palm rejection within 280ms
    tracker.notifyStylusActivity(5000);
    expect(tracker.isPalmRejected(5150, false)).toBe(true);
    expect(tracker.isPalmRejected(5350, false)).toBe(false);

    // 1-finger long-press >= 450ms
    tracker.onTouchStart([{ id: 42, x: 260, y: 310 }], 6000);
    expect(tracker.pollLongPress(6480)).toEqual({ type: "long-press", x: 260, y: 310 });
  });
});
