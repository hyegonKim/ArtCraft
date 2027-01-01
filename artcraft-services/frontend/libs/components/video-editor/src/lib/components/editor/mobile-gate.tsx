"use client";

import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useEditor } from "../../editor/use-editor";
import {
  detectResponsiveLayout,
  layoutModeBadge,
  minTouchTargetPx,
  TouchGestureTracker,
  type LayoutModePreference,
  type MobileWorkspaceTab,
  type RecognizedTouchGesture,
  type ResponsiveEditorLayoutMode,
  type TouchPointSample,
} from "./touch-gestures";

export type {
  LayoutModePreference,
  MobileWorkspaceTab,
  ResponsiveEditorLayoutMode,
};

const MODE_STORAGE_KEY = "artcraft-video-editor-layout-mode";
const MOBILE_TABS: readonly MobileWorkspaceTab[] = [
  "preview",
  "assets",
  "properties",
];

interface ResponsiveEditorContextValue {
  layoutMode: ResponsiveEditorLayoutMode;
  modePreference: LayoutModePreference;
  setModePreference: (pref: LayoutModePreference) => void;
  mobilePanel: MobileWorkspaceTab;
  setMobilePanel: (tab: MobileWorkspaceTab) => void;
  minHitTargetPx: number;
}

const ResponsiveEditorContext = createContext<ResponsiveEditorContextValue>({
  layoutMode: "desktop",
  modePreference: "auto",
  setModePreference: () => undefined,
  mobilePanel: "preview",
  setMobilePanel: () => undefined,
  minHitTargetPx: 34,
});

export function useResponsiveEditorLayout(): ResponsiveEditorContextValue {
  return useContext(ResponsiveEditorContext);
}

interface MobileGateProps {
  children: React.ReactNode;
}

function toSamples(touches: React.TouchList): TouchPointSample[] {
  const out: TouchPointSample[] = [];
  for (let i = 0; i < touches.length; i += 1) {
    const t = touches.item(i);
    if (!t) continue;
    const force =
      typeof (t as unknown as { force?: number }).force === "number"
        ? (t as unknown as { force?: number }).force
        : undefined;
    out.push({ id: t.identifier, x: t.clientX, y: t.clientY, force });
  }
  return out;
}

/**
 * Non-blocking Responsive Pad Parity & Multi-Touch Host (replaces the legacy
 * `"Desktop only (for now)"` blocker).
 *
 * - Pad (`>= 600px`): 100% identical desktop multi-panel layout + 44px touch targets.
 * - Mobile (`< 600px`): thumb-friendly workspace tabs + Timeline + 48px touch targets.
 * - Multi-touch & Stylus UX: 2-finger tap Undo, 3-finger tap Redo, 2-finger pinch zoom,
 *   3-finger swipe panel cycle, 280ms stylus palm rejection, Touch Quick Bar & Gesture HUD.
 */
export function MobileGate({ children }: MobileGateProps) {
  const editor = useEditor();
  const trackerRef = useRef<TouchGestureTracker | null>(null);
  if (!trackerRef.current) {
    trackerRef.current = new TouchGestureTracker();
  }

  const [modePreference, setModePreferenceState] =
    useState<LayoutModePreference>(() => {
      if (typeof window === "undefined") return "auto";
      const saved = window.localStorage.getItem(MODE_STORAGE_KEY);
      if (
        saved === "auto" ||
        saved === "desktop" ||
        saved === "pad" ||
        saved === "mobile"
      ) {
        return saved;
      }
      return "auto";
    });

  const [viewport, setViewport] = useState<{ width: number; coarse: boolean }>(
    () => {
      if (typeof window === "undefined") {
        return { width: 1440, coarse: false };
      }
      const coarse =
        typeof window.matchMedia === "function" &&
        window.matchMedia("(pointer: coarse)").matches;
      return { width: window.innerWidth, coarse };
    },
  );
  const [sawTouch, setSawTouch] = useState(false);
  const [mobilePanel, setMobilePanel] = useState<MobileWorkspaceTab>("preview");
  const [quickBarExpanded, setQuickBarExpanded] = useState(true);
  const [hudMessage, setHudMessage] = useState<string | null>(null);
  const hudTimerRef = useRef<number | null>(null);

  const flashHud = useCallback((message: string) => {
    setHudMessage(message);
    if (typeof window !== "undefined") {
      if (hudTimerRef.current !== null) {
        window.clearTimeout(hudTimerRef.current);
      }
      hudTimerRef.current = window.setTimeout(() => {
        setHudMessage(null);
        hudTimerRef.current = null;
      }, 1700);
    }
  }, []);

  useEffect(() => {
    return () => {
      if (typeof window !== "undefined" && hudTimerRef.current !== null) {
        window.clearTimeout(hudTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const mql =
      typeof window.matchMedia === "function"
        ? window.matchMedia("(pointer: coarse)")
        : null;
    const sync = () => {
      setViewport({
        width: window.innerWidth,
        coarse: mql ? mql.matches : false,
      });
    };
    sync();
    window.addEventListener("resize", sync);
    mql?.addEventListener?.("change", sync);
    return () => {
      window.removeEventListener("resize", sync);
      mql?.removeEventListener?.("change", sync);
    };
  }, []);

  const setModePreference = useCallback((pref: LayoutModePreference) => {
    setModePreferenceState(pref);
    if (typeof window !== "undefined") {
      window.localStorage.setItem(MODE_STORAGE_KEY, pref);
    }
  }, []);

  const layoutMode = useMemo(
    () =>
      detectResponsiveLayout(
        viewport.width,
        viewport.coarse,
        modePreference,
        sawTouch,
      ),
    [modePreference, sawTouch, viewport.coarse, viewport.width],
  );

  const minHitTargetPx = minTouchTargetPx(layoutMode);

  const applyGestures = useCallback(
    (gestures: readonly RecognizedTouchGesture[], target: EventTarget | null) => {
      for (const gesture of gestures) {
        switch (gesture.type) {
          case "undo-2finger-tap": {
            editor.command.undo();
            flashHud("Undo · 2-Finger Tap");
            break;
          }
          case "redo-3finger-tap": {
            editor.command.redo();
            flashHud("Redo · 3-Finger Tap");
            break;
          }
          case "pinch-zoom": {
            if (typeof window !== "undefined") {
              const el =
                (typeof document !== "undefined" &&
                  document.elementFromPoint(
                    gesture.centerX,
                    gesture.centerY,
                  )) ||
                (target instanceof Element ? target : null);
              if (el) {
                const deltaY = (1 - gesture.factor) * 220;
                const wheel = new WheelEvent("wheel", {
                  deltaY,
                  ctrlKey: true,
                  clientX: gesture.centerX,
                  clientY: gesture.centerY,
                  bubbles: true,
                  cancelable: true,
                });
                el.dispatchEvent(wheel);
              }
            }
            break;
          }
          case "long-press": {
            setQuickBarExpanded(true);
            flashHud("Touch Quick Controls Ready");
            break;
          }
          case "three-finger-swipe": {
            if (layoutMode === "mobile") {
              setMobilePanel((prev) => {
                const idx = MOBILE_TABS.indexOf(prev);
                const nextIdx =
                  gesture.direction === "right"
                    ? (idx + 1) % MOBILE_TABS.length
                    : (idx + MOBILE_TABS.length - 1) % MOBILE_TABS.length;
                return MOBILE_TABS[nextIdx] ?? "preview";
              });
              flashHud("3-Finger Swipe · Switched Panel");
            }
            break;
          }
          case "two-finger-pan":
            break;
        }
      }
    },
    [editor, flashHud, layoutMode],
  );

  const handlePointerDown = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (event.pointerType === "pen") {
        trackerRef.current?.notifyStylusActivity(performance.now());
      } else if (event.pointerType === "touch") {
        setSawTouch(true);
      }
    },
    [],
  );

  const handleTouchStart = useCallback(
    (event: React.TouchEvent<HTMLDivElement>) => {
      setSawTouch(true);
      const gestures =
        trackerRef.current?.onTouchStart(
          toSamples(event.changedTouches),
          performance.now(),
        ) ?? [];
      if (gestures.length > 0) {
        applyGestures(gestures, event.target);
      }
    },
    [applyGestures],
  );

  const handleTouchMove = useCallback(
    (event: React.TouchEvent<HTMLDivElement>) => {
      const gestures =
        trackerRef.current?.onTouchMove(
          toSamples(event.changedTouches),
          performance.now(),
        ) ?? [];
      if (gestures.length > 0) {
        applyGestures(gestures, event.target);
      }
    },
    [applyGestures],
  );

  const handleTouchEnd = useCallback(
    (event: React.TouchEvent<HTMLDivElement>) => {
      const endedIds = toSamples(event.changedTouches).map((t) => t.id);
      const gestures =
        trackerRef.current?.onTouchEnd(endedIds, performance.now()) ?? [];
      if (gestures.length > 0) {
        applyGestures(gestures, event.target);
      }
    },
    [applyGestures],
  );

  const handleTouchCancel = useCallback(
    (event: React.TouchEvent<HTMLDivElement>) => {
      const cancelledIds = toSamples(event.changedTouches).map((t) => t.id);
      trackerRef.current?.onTouchCancel(cancelledIds);
    },
    [],
  );

  const contextValue = useMemo<ResponsiveEditorContextValue>(
    () => ({
      layoutMode,
      modePreference,
      setModePreference,
      mobilePanel,
      setMobilePanel,
      minHitTargetPx,
    }),
    [
      layoutMode,
      minHitTargetPx,
      mobilePanel,
      modePreference,
      setModePreference,
    ],
  );

  const showTouchChrome =
    layoutMode === "pad" || layoutMode === "mobile" || sawTouch;

  const cycleMode = () => {
    const order: LayoutModePreference[] = ["auto", "pad", "mobile", "desktop"];
    const next =
      order[(order.indexOf(modePreference) + 1) % order.length] ?? "auto";
    setModePreference(next);
    flashHud(`Layout · ${next.toUpperCase()}`);
  };

  return (
    <ResponsiveEditorContext.Provider value={contextValue}>
      <div
        data-responsive-layout={layoutMode}
        style={
          {
            "--editor-hit-target": `${minHitTargetPx}px`,
          } as React.CSSProperties
        }
        className="relative flex h-full w-full flex-col overflow-hidden touch-manipulation"
        onPointerDown={handlePointerDown}
        onTouchStart={handleTouchStart}
        onTouchMove={handleTouchMove}
        onTouchEnd={handleTouchEnd}
        onTouchCancel={handleTouchCancel}
      >
        {children}

        {showTouchChrome && (
          <div
            className="pointer-events-auto fixed right-3 bottom-3 z-50 flex items-center gap-1.5 rounded-lg border border-white/20 bg-black/85 px-2.5 py-1.5 text-xs text-white shadow-lg backdrop-blur-md"
            style={{
              marginBottom: "env(safe-area-inset-bottom, 0px)",
              marginRight: "env(safe-area-inset-right, 0px)",
            }}
          >
            <button
              type="button"
              onClick={() => setQuickBarExpanded((v) => !v)}
              style={{ minHeight: `${minHitTargetPx - 8}px` }}
              className="rounded px-2 font-mono text-[11px] font-semibold tracking-wider text-sky-300 hover:bg-white/10"
              title="Toggle touch quick controls"
            >
              {layoutModeBadge(layoutMode)}
            </button>
            {quickBarExpanded && (
              <>
                <button
                  type="button"
                  onClick={() => {
                    editor.command.undo();
                    flashHud("Undo");
                  }}
                  style={{ minHeight: `${minHitTargetPx - 8}px` }}
                  className="rounded bg-white/10 px-2.5 font-medium hover:bg-white/20 active:bg-white/25"
                >
                  Undo
                </button>
                <button
                  type="button"
                  onClick={() => {
                    editor.command.redo();
                    flashHud("Redo");
                  }}
                  style={{ minHeight: `${minHitTargetPx - 8}px` }}
                  className="rounded bg-white/10 px-2.5 font-medium hover:bg-white/20 active:bg-white/25"
                >
                  Redo
                </button>
                <button
                  type="button"
                  onClick={() => {
                    editor.playback.toggle();
                    flashHud("Play / Pause");
                  }}
                  style={{ minHeight: `${minHitTargetPx - 8}px` }}
                  className="rounded bg-white/10 px-2.5 font-medium hover:bg-white/20 active:bg-white/25"
                >
                  Play
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setMobilePanel("properties");
                    flashHud("Movavi 27 + Apple FCP 13 & W^X FxPlug4 Ready");
                  }}
                  style={{ minHeight: `${minHitTargetPx - 8}px` }}
                  className="rounded bg-sky-500/20 px-2.5 text-[11px] font-medium text-sky-200 hover:bg-sky-500/30 active:bg-sky-500/40"
                  title="Open Movavi Suite 27 & Apple Final Cut Pro / FxPlug4 Properties"
                >
                  Suite
                </button>
                <button
                  type="button"
                  onClick={cycleMode}
                  style={{ minHeight: `${minHitTargetPx - 8}px` }}
                  className="rounded border border-white/15 px-2 text-[11px] text-white/80 hover:bg-white/10"
                  title="Switch layout mode (Auto / Pad Parity / Mobile / Desktop)"
                >
                  {modePreference.toUpperCase()}
                </button>
              </>
            )}
          </div>
        )}

        {hudMessage && (
          <div
            role="status"
            aria-live="polite"
            className="pointer-events-none fixed bottom-20 left-1/2 z-50 -translate-x-1/2 rounded-full border border-sky-400/60 bg-black/85 px-4 py-2 text-xs font-semibold text-white shadow-xl backdrop-blur"
          >
            {hudMessage}
          </div>
        )}
      </div>
    </ResponsiveEditorContext.Provider>
  );
}
