export const PAD_MIN_WIDTH_PX = 600;
export const DESKTOP_FINE_WIDTH_PX = 1024;
export const STYLUS_PALM_REJECTION_MS = 280;

export type LayoutModePreference = "auto" | "desktop" | "pad" | "mobile";
export type ResponsiveEditorLayoutMode = "desktop" | "pad" | "mobile";
export type MobileWorkspaceTab = "preview" | "assets" | "properties";

export interface TouchPointSample {
  id: number;
  x: number;
  y: number;
  force?: number;
}

export type RecognizedTouchGesture =
  | { type: "undo-2finger-tap" }
  | { type: "redo-3finger-tap" }
  | { type: "pinch-zoom"; factor: number; centerX: number; centerY: number }
  | { type: "two-finger-pan"; dx: number; dy: number; centerX: number; centerY: number }
  | { type: "long-press"; x: number; y: number }
  | { type: "three-finger-swipe"; direction: "left" | "right" };

/**
 * Pad (`>= 600px`) preserves 100% Desktop layout parity with 44px touch hit targets.
 * Mobile (`< 600px`) activates compact thumb-first tabs with 48px touch hit targets.
 */
export function detectResponsiveLayout(
  widthPx: number,
  coarsePointer: boolean,
  preference: LayoutModePreference = "auto",
  sawTouch = false,
): ResponsiveEditorLayoutMode {
  if (preference === "desktop") return "desktop";
  if (preference === "pad") return "pad";
  if (preference === "mobile") return "mobile";

  if (widthPx < PAD_MIN_WIDTH_PX) {
    return "mobile";
  }
  if (coarsePointer || sawTouch || widthPx < DESKTOP_FINE_WIDTH_PX) {
    return "pad";
  }
  return "desktop";
}

export function minTouchTargetPx(mode: ResponsiveEditorLayoutMode): number {
  if (mode === "mobile") return 48;
  if (mode === "pad") return 44;
  return 34;
}

export function layoutModeBadge(mode: ResponsiveEditorLayoutMode): string {
  if (mode === "pad") return "PAD · 100% PARITY";
  if (mode === "mobile") return "MOBILE · TOUCH";
  return "DESKTOP";
}

interface TrackedFinger {
  startX: number;
  startY: number;
  x: number;
  y: number;
  startTimeMs: number;
  maxDriftPx: number;
}

export class TouchGestureTracker {
  private fingers = new Map<number, TrackedFinger>();
  private peakFingers = 0;
  private clusterStartMs = 0;
  private clusterMaxDriftPx = 0;
  private clusterAvgDeltaX = 0;
  private prevTwoFingerDist: number | null = null;
  private prevTwoFingerCenter: { x: number; y: number } | null = null;
  private longPressFired = false;
  private lastStylusMs: number | null = null;
  private sawTouchInput = false;

  public get sawTouch(): boolean {
    return this.sawTouchInput;
  }

  public get activeFingerCount(): number {
    return this.fingers.size;
  }

  public notifyStylusActivity(nowMs: number): void {
    this.lastStylusMs = nowMs;
  }

  public isPalmRejected(nowMs: number, isStylusForce = false): boolean {
    if (isStylusForce || this.lastStylusMs === null) return false;
    const delta = nowMs - this.lastStylusMs;
    return delta >= 0 && delta < STYLUS_PALM_REJECTION_MS;
  }

  public onTouchStart(changed: readonly TouchPointSample[], nowMs: number): RecognizedTouchGesture[] {
    this.sawTouchInput = true;
    for (const pt of changed) {
      const hasStylusForce = typeof pt.force === "number" && pt.force > 0.02 && pt.force < 0.99;
      if (hasStylusForce && this.fingers.size === 0) {
        this.lastStylusMs = nowMs;
      }
      if (this.isPalmRejected(nowMs, hasStylusForce) && !this.fingers.has(pt.id) && this.fingers.size > 0) {
        continue;
      }
      if (this.fingers.size === 0) {
        this.peakFingers = 0;
        this.clusterStartMs = nowMs;
        this.clusterMaxDriftPx = 0;
        this.clusterAvgDeltaX = 0;
        this.longPressFired = false;
      }
      this.fingers.set(pt.id, {
        startX: pt.x,
        startY: pt.y,
        x: pt.x,
        y: pt.y,
        startTimeMs: nowMs,
        maxDriftPx: 0,
      });
      if (this.fingers.size > this.peakFingers) {
        this.peakFingers = this.fingers.size;
      }
    }
    this.syncTwoFingerBaseline();
    return [];
  }

  public onTouchMove(changed: readonly TouchPointSample[], nowMs: number): RecognizedTouchGesture[] {
    const out: RecognizedTouchGesture[] = [];
    for (const pt of changed) {
      const tracked = this.fingers.get(pt.id);
      if (!tracked) continue;
      tracked.x = pt.x;
      tracked.y = pt.y;
      const drift = Math.hypot(pt.x - tracked.startX, pt.y - tracked.startY);
      if (drift > tracked.maxDriftPx) tracked.maxDriftPx = drift;
      if (drift > this.clusterMaxDriftPx) this.clusterMaxDriftPx = drift;
    }

    if (this.fingers.size === 2) {
      const [a, b] = Array.from(this.fingers.values());
      if (a && b) {
        const dist = Math.hypot(a.x - b.x, a.y - b.y);
        const centerX = (a.x + b.x) * 0.5;
        const centerY = (a.y + b.y) * 0.5;
        if (this.prevTwoFingerDist !== null && this.prevTwoFingerDist > 8 && dist > 8) {
          const factor = Math.min(2.0, Math.max(0.5, dist / this.prevTwoFingerDist));
          if (Math.abs(factor - 1.0) > 0.012) {
            out.push({ type: "pinch-zoom", factor, centerX, centerY });
          }
        }
        if (this.prevTwoFingerCenter !== null) {
          const dx = centerX - this.prevTwoFingerCenter.x;
          const dy = centerY - this.prevTwoFingerCenter.y;
          if (dx * dx + dy * dy > 0.5) {
            out.push({ type: "two-finger-pan", dx, dy, centerX, centerY });
          }
        }
        this.prevTwoFingerDist = dist;
        this.prevTwoFingerCenter = { x: centerX, y: centerY };
      }
    } else if (this.fingers.size === 3) {
      let sumDx = 0;
      for (const f of this.fingers.values()) {
        sumDx += f.x - f.startX;
      }
      this.clusterAvgDeltaX = sumDx / 3;
    }

    const longPress = this.pollLongPress(nowMs);
    if (longPress) out.push(longPress);
    return out;
  }

  public pollLongPress(nowMs: number): RecognizedTouchGesture | null {
    if (this.fingers.size === 1 && this.peakFingers === 1 && !this.longPressFired) {
      const only = this.fingers.values().next().value;
      if (only && nowMs - only.startTimeMs >= 450 && only.maxDriftPx <= 10) {
        this.longPressFired = true;
        return { type: "long-press", x: only.x, y: only.y };
      }
    }
    return null;
  }

  public onTouchEnd(endedIds: readonly number[], nowMs: number): RecognizedTouchGesture[] {
    const out: RecognizedTouchGesture[] = [];
    for (const id of endedIds) {
      this.fingers.delete(id);
    }
    this.syncTwoFingerBaseline();
    if (this.fingers.size === 0) {
      const elapsedMs = Math.max(0, nowMs - this.clusterStartMs);
      if (this.peakFingers === 2 && elapsedMs <= 340 && this.clusterMaxDriftPx <= 20) {
        out.push({ type: "undo-2finger-tap" });
      } else if (this.peakFingers === 3 && elapsedMs <= 380 && this.clusterMaxDriftPx <= 24) {
        out.push({ type: "redo-3finger-tap" });
      } else if (this.peakFingers === 3 && Math.abs(this.clusterAvgDeltaX) >= 64 && elapsedMs <= 850) {
        out.push({
          type: "three-finger-swipe",
          direction: this.clusterAvgDeltaX > 0 ? "right" : "left",
        });
      }
      this.peakFingers = 0;
    }
    return out;
  }

  public onTouchCancel(cancelledIds?: readonly number[]): void {
    if (!cancelledIds) {
      this.fingers.clear();
    } else {
      for (const id of cancelledIds) {
        this.fingers.delete(id);
      }
    }
    this.syncTwoFingerBaseline();
    if (this.fingers.size === 0) {
      this.peakFingers = 0;
    }
  }

  private syncTwoFingerBaseline(): void {
    if (this.fingers.size === 2) {
      const [a, b] = Array.from(this.fingers.values());
      if (a && b) {
        this.prevTwoFingerDist = Math.hypot(a.x - b.x, a.y - b.y);
        this.prevTwoFingerCenter = { x: (a.x + b.x) * 0.5, y: (a.y + b.y) * 0.5 };
      }
    } else {
      this.prevTwoFingerDist = null;
      this.prevTwoFingerCenter = null;
    }
  }
}
