export const PAD_MIN_WIDTH_PX = 600;
export const DESKTOP_FINE_WIDTH_PX = 1024;
export const STYLUS_PALM_REJECTION_MS = 280;

export type SceneResponsiveMode = "desktop" | "pad" | "mobile";

export interface SceneTouchSample {
  id: number;
  x: number;
  y: number;
  force?: number;
}

export type SceneTouchGesture =
  | { type: "undo-2finger-tap" }
  | { type: "redo-3finger-tap" }
  | { type: "pinch-zoom"; factor: number; centerX: number; centerY: number }
  | {
      type: "two-finger-pan";
      phase: "start" | "move" | "end";
      centerX: number;
      centerY: number;
      dx: number;
      dy: number;
    };

export function detectSceneResponsiveMode(
  widthPx: number,
  coarsePointer: boolean,
  sawTouch: boolean,
): SceneResponsiveMode {
  if (widthPx < PAD_MIN_WIDTH_PX) return "mobile";
  if (coarsePointer || sawTouch || widthPx < DESKTOP_FINE_WIDTH_PX) {
    return "pad";
  }
  return "desktop";
}

interface FingerState {
  startX: number;
  startY: number;
  x: number;
  y: number;
}

export class SceneTouchGestureBridge {
  private fingers = new Map<number, FingerState>();
  private peakFingers = 0;
  private clusterStartMs = 0;
  private clusterMaxDriftPx = 0;
  private prevDist: number | null = null;
  private prevCenter: { x: number; y: number } | null = null;
  private panning = false;
  private lastStylusMs: number | null = null;

  public notifyStylus(nowMs: number): void {
    this.lastStylusMs = nowMs;
  }

  private isPalmRejected(nowMs: number, hasStylusForce: boolean): boolean {
    if (hasStylusForce || this.lastStylusMs === null) return false;
    const dt = nowMs - this.lastStylusMs;
    return dt >= 0 && dt < STYLUS_PALM_REJECTION_MS;
  }

  public onTouchStart(
    changed: readonly SceneTouchSample[],
    nowMs: number,
  ): SceneTouchGesture[] {
    const out: SceneTouchGesture[] = [];
    for (const pt of changed) {
      const hasStylusForce =
        typeof pt.force === "number" && pt.force > 0.02 && pt.force < 0.99;
      if (hasStylusForce && this.fingers.size === 0) {
        this.lastStylusMs = nowMs;
      }
      if (
        this.isPalmRejected(nowMs, hasStylusForce) &&
        !this.fingers.has(pt.id) &&
        this.fingers.size > 0
      ) {
        continue;
      }
      if (this.fingers.size === 0) {
        this.peakFingers = 0;
        this.clusterStartMs = nowMs;
        this.clusterMaxDriftPx = 0;
      }
      this.fingers.set(pt.id, {
        startX: pt.x,
        startY: pt.y,
        x: pt.x,
        y: pt.y,
      });
      if (this.fingers.size > this.peakFingers) {
        this.peakFingers = this.fingers.size;
      }
    }
    this.syncTwoFinger(out);
    return out;
  }

  public onTouchMove(changed: readonly SceneTouchSample[]): SceneTouchGesture[] {
    const out: SceneTouchGesture[] = [];
    for (const pt of changed) {
      const f = this.fingers.get(pt.id);
      if (!f) continue;
      f.x = pt.x;
      f.y = pt.y;
      const drift = Math.hypot(pt.x - f.startX, pt.y - f.startY);
      if (drift > this.clusterMaxDriftPx) {
        this.clusterMaxDriftPx = drift;
      }
    }
    if (this.fingers.size === 2) {
      const [a, b] = Array.from(this.fingers.values());
      if (a && b) {
        const dist = Math.hypot(a.x - b.x, a.y - b.y);
        const centerX = (a.x + b.x) * 0.5;
        const centerY = (a.y + b.y) * 0.5;
        if (this.prevDist !== null && this.prevDist > 8 && dist > 8) {
          const factor = Math.min(2.0, Math.max(0.5, dist / this.prevDist));
          if (Math.abs(factor - 1.0) > 0.012) {
            out.push({ type: "pinch-zoom", factor, centerX, centerY });
          }
        }
        if (this.prevCenter !== null) {
          const dx = centerX - this.prevCenter.x;
          const dy = centerY - this.prevCenter.y;
          if (dx * dx + dy * dy > 1.0) {
            if (!this.panning) {
              this.panning = true;
              out.push({
                type: "two-finger-pan",
                phase: "start",
                centerX: this.prevCenter.x,
                centerY: this.prevCenter.y,
                dx: 0,
                dy: 0,
              });
            }
            out.push({
              type: "two-finger-pan",
              phase: "move",
              centerX,
              centerY,
              dx,
              dy,
            });
          }
        }
        this.prevDist = dist;
        this.prevCenter = { x: centerX, y: centerY };
      }
    }
    return out;
  }

  public onTouchEnd(
    endedIds: readonly number[],
    nowMs: number,
  ): SceneTouchGesture[] {
    const out: SceneTouchGesture[] = [];
    const lastCenter = this.prevCenter;
    for (const id of endedIds) {
      this.fingers.delete(id);
    }
    if (this.panning && this.fingers.size < 2) {
      this.panning = false;
      out.push({
        type: "two-finger-pan",
        phase: "end",
        centerX: lastCenter?.x ?? 0,
        centerY: lastCenter?.y ?? 0,
        dx: 0,
        dy: 0,
      });
    }
    this.syncTwoFinger(out);
    if (this.fingers.size === 0) {
      const elapsed = Math.max(0, nowMs - this.clusterStartMs);
      if (this.peakFingers === 2 && elapsed <= 340 && this.clusterMaxDriftPx <= 20) {
        out.push({ type: "undo-2finger-tap" });
      } else if (
        this.peakFingers === 3 &&
        elapsed <= 380 &&
        this.clusterMaxDriftPx <= 24
      ) {
        out.push({ type: "redo-3finger-tap" });
      }
      this.peakFingers = 0;
    }
    return out;
  }

  public onTouchCancel(): SceneTouchGesture[] {
    const out: SceneTouchGesture[] = [];
    if (this.panning) {
      this.panning = false;
      out.push({
        type: "two-finger-pan",
        phase: "end",
        centerX: this.prevCenter?.x ?? 0,
        centerY: this.prevCenter?.y ?? 0,
        dx: 0,
        dy: 0,
      });
    }
    this.fingers.clear();
    this.prevDist = null;
    this.prevCenter = null;
    this.peakFingers = 0;
    return out;
  }

  private syncTwoFinger(_out: SceneTouchGesture[]): void {
    if (this.fingers.size === 2) {
      const [a, b] = Array.from(this.fingers.values());
      if (a && b) {
        this.prevDist = Math.hypot(a.x - b.x, a.y - b.y);
        this.prevCenter = { x: (a.x + b.x) * 0.5, y: (a.y + b.y) * 0.5 };
      }
    } else {
      this.prevDist = null;
      this.prevCenter = null;
    }
  }
}
