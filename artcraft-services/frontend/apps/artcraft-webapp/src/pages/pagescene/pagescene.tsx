import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  useNavigate,
  useParams,
  useSearchParams,
} from "react-router-dom";
import { MediaFilesApi } from "@storyteller/api";
import { Stage3D, usePageSceneStore } from "@storyteller/ui-pagescene";
import {
  detectSceneResponsiveMode,
  SceneTouchGestureBridge,
  type SceneTouchGesture,
  type SceneTouchSample,
} from "./pagescene-touch";
import { Lightbox } from "../../components/lightbox/lightbox";
import {
  GalleryModal,
  GalleryDragComponent,
  galleryDragHidesImmediately,
} from "@storyteller/ui-gallery-modal";
import { useSession } from "../../lib/session";
import { useStage3DCostEstimate } from "../../lib/cost-estimate-api";
import { useSidebar } from "../../components/ui/sidebar";
import { useSignupCta } from "../../components/signup-cta-modal";
import { ActiveSceneTitle } from "../../components/topbar/ActiveSceneTitle";
import { TopBarActions } from "../../components/topbar/TopBarActions";
import Seo from "../../components/seo";
import { DemoOutputOverlay } from "./demo-output-overlay";
import { OtherScenesOverlay } from "./other-scenes-overlay";
import { usePromptPrefillFromOutput } from "./use-prompt-prefill-from-output";
import { useSceneCacheStore } from "./scene-cache-store";
import { useWebAppPageSceneAdapter } from "./web-adapter";
import {
  SceneSplashModal,
  useSceneSplashAutoOpen,
  useSceneSplashLibSync,
  useSceneSplashStore,
} from "./splash";

// Mirror of the lib's private `DEFAULT_CAMERAS` in PageSceneStore.ts.
// Re-applied to the store on every scene navigation so a stale
// `cameras` array (from the previous scene) can't drive the new
// viewport's FOV when the loaded scene's JSON omits camera data — see
// the camera-reset effect below for the full mechanism.
const DEFAULT_CAMERAS = [
  {
    id: "main",
    label: "Main View",
    focalLength: 17,
    position: { x: -2.5, y: 2.5, z: 2.5 },
    rotation: { x: 0, y: 0, z: 0 },
    lookAt: { x: 0, y: 0, z: 0 },
  },
  {
    id: "cam2",
    label: "Camera 2",
    focalLength: 10,
    position: { x: 0, y: 0.6, z: 1.5 },
    rotation: { x: 0, y: 0, z: 0 },
    lookAt: { x: 0, y: 0, z: 0 },
  },
];

// Stage3D mounts across Desktop, Pad (>= 600px, 100% Desktop Parity), and
// Mobile (< 600px, responsive touch controls) with multi-touch camera dolly/pan
// and 2-finger Undo / 3-finger Redo gestures.
export default function PageScene() {
  return (
    <>
      <Seo
        title="Edit 3D - ArtCraft"
        description="Compose a 3D scene and generate AI images and videos from it."
      />
      <PageSceneEditor />
    </>
  );
}

function PageSceneEditor() {
  const { sceneToken } = useParams<{ sceneToken?: string }>();
  const [searchParams] = useSearchParams();
  // `?image=`, `?video=`, and the legacy `?output=` / `?demo=` aliases
  // flip the editor into demo mode: the named media renders in a
  // top-right picture-in-picture card alongside the live scene. `image`
  // and `output`/`demo` are equivalent — they name the image side of
  // the preview (the legacy aliases keep existing shared links working).
  // `video` names a video token shown on the video side. When both sides
  // are present, the card adds a toggle and starts on video.
  const imageToken =
    searchParams.get("image") ||
    searchParams.get("output") ||
    searchParams.get("demo") ||
    null;
  const videoToken = searchParams.get("video") || null;
  const demoToken = imageToken || videoToken;
  const { user } = useSession();
  const navigate = useNavigate();
  const { setOpen } = useSidebar();
  const { openSignupCta } = useSignupCta();

  const didAutoCollapseRef = useRef(false);
  useEffect(() => {
    if (didAutoCollapseRef.current) return;
    setOpen(false);
    didAutoCollapseRef.current = true;
  }, [setOpen]);

  // On the 3D editor the primary drop target is the scene behind the gallery
  // modal, so dragging an asset should hide the gallery immediately (rather than
  // only once the cursor leaves the modal). This page mounts/unmounts with the
  // /edit-3d route, so flip the flag back off on leave.
  useEffect(() => {
    galleryDragHidesImmediately.value = true;
    return () => {
      galleryDragHidesImmediately.value = false;
    };
  }, []);

  useEffect(() => {
    usePageSceneStore.getState().setCurrentUserToken(user?.user_token);
  }, [user?.user_token]);

  // Track the last scene token the user actually visited (only when a
  // real token is in the URL) so the sidebar's "Edit 3D" link can return
  // them to it on next click. Don't overwrite on the blank `/edit-3d`
  // path — that would erase the memory whenever they bounce through it.
  useEffect(() => {
    if (sceneToken) {
      useSceneCacheStore.getState().setLastVisitedSceneToken(sceneToken);
    }
  }, [sceneToken]);

  // Reset sceneMeta to defaults when entering the blank-scene path so a
  // stale title/token doesn't leak from a previously-viewed scene into
  // the header display or File menu gating. The adapter's
  // onSceneTitleChange + loadSceneViaApi paths repopulate it once a
  // scene actually loads.
  useEffect(() => {
    if (!sceneToken) {
      usePageSceneStore.getState().setSceneMeta({
        title: undefined,
        token: undefined,
        ownerToken: undefined,
        isModified: undefined,
        isInitializing: true,
      });
    }
  }, [sceneToken]);

  // Reset the lib's camera Zustand state on every scene navigation.
  // The lib's camera tickPerFrame reads `cameras` + `selectedCameraId`
  // from this module-global store every frame and applies the matched
  // entry's `focalLength` to the viewport's THREE.PerspectiveCamera
  // (CameraController.ts). save_manager only emits CamerasReplacedEvent
  // when the loaded scene_json includes a `cameras` field — older
  // saves and some demo scenes don't, so without this reset an A→B
  // handoff leaves scene A's `cameras` array (and its 60mm focal
  // length) in the store and the new viewport renders at A's FOV
  // forever. Re-seeding with the same defaults the store ships with
  // mirrors the "fresh editor" state; if B's JSON has cameras, the
  // load path replaces these immediately.
  useEffect(() => {
    usePageSceneStore.setState({
      cameras: DEFAULT_CAMERAS,
      selectedCameraId: "main",
      focalLengthDragging: { isDragging: false, focalLength: 35 },
    });
  }, [sceneToken]);

  // Mirror the URL-token scene's metadata into the lib store. Cache-hit
  // loads short-circuit the lib's loadScene path (Editor.initialize
  // prefers cacheJsonString over the sceneToken), so loadSceneViaApi —
  // the only other writer of sceneMeta.{token,ownerToken,title} — never
  // runs on a revisit. Without this, the visitor-vs-owner Save gating
  // and header title break on cache hits. Fetch independently of the
  // scene-JSON load so it's correct either way.
  useEffect(() => {
    if (!sceneToken) return;
    // Load path already populated it for this token — skip the refetch.
    if (usePageSceneStore.getState().sceneMeta.token === sceneToken) return;
    let cancelled = false;
    void new MediaFilesApi()
      .GetMediaFileByToken({ mediaFileToken: sceneToken })
      .then((meta) => {
        if (cancelled || !meta.data) return;
        usePageSceneStore.getState().setSceneMeta({
          title: meta.data.maybe_title ?? undefined,
          token: sceneToken,
          ownerToken: meta.data.maybe_creator_user?.user_token ?? undefined,
          isModified: false,
          isInitializing: false,
        });
      })
      .catch(() => {
        // Leave the store as-is; the load path may still populate it.
      });
    return () => {
      cancelled = true;
    };
  }, [sceneToken]);

  useSceneSplashAutoOpen(sceneToken);
  useSceneSplashLibSync();
  const openSceneSplash = useSceneSplashStore((s) => s.open);

  // Live-update the Generate button's credit badge as the user changes the
  // selected model, resolution, or reference images. Mirrors the cost
  // estimate UX on the create-image / create-video promptboxes.
  useStage3DCostEstimate();

  // When the URL carries `?output=<media_token>` (the demo flow used by
  // splash examples + the lightbox "Open in 3D" handoff), seed the prompt
  // box with the prompt, model, and camera aspect ratio that produced
  // that output so the user lands in a working starting point. Without a
  // `?output=`, Stage3DBody's cold-sync handles the default letterbox by
  // reading the selected model's defaultAspectRatio (now 16:9 for the
  // InstructiveEdit-tagged models that populate the Stage3D page model list).
  usePromptPrefillFromOutput(imageToken);

  const navigateToImageTo3D = useCallback(() => {
    navigate("/create-image");
  }, [navigate]);

  // Record-mode handoff: open the app Lightbox on an uploaded media token. The
  // Lightbox offers every destination for the media kind (Edit-on-Canvas,
  // Make-Video, Recreate, Share, Download). Resolve the CDN URL from the token
  // so the preview + actions have a real URL to work with.
  const [lightbox, setLightbox] = useState<{
    token: string;
    cdnUrl: string;
    mediaClass: string;
  } | null>(null);

  const openMediaLightbox = useCallback(
    (token: string, kind: "image" | "video") => {
      void (async () => {
        let cdnUrl = "";
        try {
          const resp = await new MediaFilesApi().GetMediaFileByToken({
            mediaFileToken: token,
          });
          const links = (
            resp?.data as { media_links?: { cdn_url?: string } } | undefined
          )?.media_links;
          cdnUrl = links?.cdn_url ?? "";
        } catch {
          // ignore — open anyway; the sidebar metadata still loads by token
        }
        setLightbox({
          token,
          cdnUrl,
          mediaClass: kind === "video" ? "video" : "image",
        });
      })();
    },
    [],
  );

  const wrapperRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const node = wrapperRef.current;
    if (!node) return;
    const kick = () => window.dispatchEvent(new Event("resize"));
    const observer = new ResizeObserver(kick);
    observer.observe(node);
    // One-shot mount kick: the lib's useState ran before refs were
    // attached, so it read the window-size fallback. This re-fires its
    // listener now that the wrapper rect is measurable.
    kick();
    return () => observer.disconnect();
  }, []);

  const getViewportSize = useCallback(() => {
    const node = wrapperRef.current;
    if (!node) {
      return {
        width: window.innerWidth,
        height: window.innerHeight,
      };
    }
    return {
      width: node.clientWidth,
      height: node.clientHeight,
    };
  }, []);

  const adapter = useWebAppPageSceneAdapter({
    userToken: user?.user_token,
    initialSceneToken: sceneToken,
    navigateToImageTo3D,
    openMediaLightbox,
    getViewportSize,
    promptSignup: openSignupCta,
    onRequestNewSceneSelector: openSceneSplash,
  });

  // Editor state survives navigating to other webapp pages: read the
  // cached serialized JSON once on mount (so re-renders don't restart
  // the engine), and store the next snapshot via the lib's
  // onSceneSerialized callback on unmount. Mirrors how Tauri stashes
  // per-tab scene JSON via useTabStore.
  //
  // Keyed by sceneToken so each scene (and the playground) gets its own
  // slot — visiting /edit-3d/A, /edit-3d/B, /edit-3d/A round-trips back
  // to A's in-progress state rather than B's or the server's. Cache
  // hits short-circuit the lib's loadScene path (Editor.initialize
  // prefers cacheJsonString over the sceneToken).
  const setCurrent = useSceneCacheStore((s) => s.setCurrent);
  const cacheJsonString = useSceneCacheStore
    .getState()
    .getEntry(sceneToken)?.current;
  const onSceneSerialized = useCallback(
    (json: string) => setCurrent(sceneToken, json),
    [sceneToken, setCurrent],
  );

  const touchBridgeRef = useRef<SceneTouchGestureBridge | null>(null);
  if (!touchBridgeRef.current) {
    touchBridgeRef.current = new SceneTouchGestureBridge();
  }
  const [sawTouch, setSawTouch] = useState(false);
  const [hudMessage, setHudMessage] = useState<string | null>(null);
  const hudTimerRef = useRef<number | null>(null);
  const [viewportInfo, setViewportInfo] = useState<{
    width: number;
    coarse: boolean;
  }>(() => {
    if (typeof window === "undefined") return { width: 1440, coarse: false };
    const coarse =
      typeof window.matchMedia === "function" &&
      window.matchMedia("(pointer: coarse)").matches;
    return { width: window.innerWidth, coarse };
  });

  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const mql =
      typeof window.matchMedia === "function"
        ? window.matchMedia("(pointer: coarse)")
        : null;
    const sync = () => {
      setViewportInfo({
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
      if (hudTimerRef.current !== null) {
        window.clearTimeout(hudTimerRef.current);
      }
    };
  }, []);

  const flashHud = useCallback((msg: string) => {
    setHudMessage(msg);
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

  const responsiveMode = useMemo(
    () =>
      detectSceneResponsiveMode(
        viewportInfo.width,
        viewportInfo.coarse,
        sawTouch,
      ),
    [sawTouch, viewportInfo.coarse, viewportInfo.width],
  );

  const dispatchUndoRedoKey = useCallback(
    (redo: boolean) => {
      if (typeof window === "undefined") return;
      const evt = new KeyboardEvent("keydown", {
        key: "z",
        code: "KeyZ",
        ctrlKey: true,
        metaKey: true,
        shiftKey: redo,
        bubbles: true,
        cancelable: true,
      });
      window.dispatchEvent(evt);
      flashHud(redo ? "Redo · 3-Finger Tap" : "Undo · 2-Finger Tap");
    },
    [flashHud],
  );

  const findSceneCanvas = useCallback((): HTMLElement | null => {
    const root = wrapperRef.current;
    if (!root) return null;
    return root.querySelector("canvas") ?? root;
  }, []);

  const dispatchCameraWheel = useCallback(
    (deltaY: number, clientX?: number, clientY?: number) => {
      const target = findSceneCanvas();
      if (!target) return;
      const rect = target.getBoundingClientRect();
      target.dispatchEvent(
        new WheelEvent("wheel", {
          deltaY,
          clientX: clientX ?? rect.left + rect.width * 0.5,
          clientY: clientY ?? rect.top + rect.height * 0.5,
          bubbles: true,
          cancelable: true,
        }),
      );
    },
    [findSceneCanvas],
  );

  const handleSceneGestures = useCallback(
    (gestures: readonly SceneTouchGesture[]) => {
      for (const g of gestures) {
        switch (g.type) {
          case "undo-2finger-tap":
            dispatchUndoRedoKey(false);
            break;
          case "redo-3finger-tap":
            dispatchUndoRedoKey(true);
            break;
          case "pinch-zoom":
            dispatchCameraWheel((1 - g.factor) * 260, g.centerX, g.centerY);
            break;
          case "two-finger-pan": {
            const target = findSceneCanvas();
            if (!target) break;
            const mouseType =
              g.phase === "start"
                ? "mousedown"
                : g.phase === "move"
                  ? "mousemove"
                  : "mouseup";
            target.dispatchEvent(
              new MouseEvent(mouseType, {
                button: 2,
                buttons: g.phase === "end" ? 0 : 2,
                clientX: g.centerX,
                clientY: g.centerY,
                bubbles: true,
                cancelable: true,
              }),
            );
            break;
          }
        }
      }
    },
    [dispatchCameraWheel, dispatchUndoRedoKey, findSceneCanvas],
  );

  const toSceneSamples = (touches: React.TouchList): SceneTouchSample[] => {
    const out: SceneTouchSample[] = [];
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
  };

  const resetCameras = useCallback(() => {
    usePageSceneStore.getState().setCameras(structuredClone(DEFAULT_CAMERAS));
    flashHud("Reset 3D Camera");
  }, [flashHud]);

  const showTouchBar = responsiveMode !== "desktop" || sawTouch;
  const hitHeightPx = responsiveMode === "mobile" ? 42 : 38;

  return (
    <div
      ref={wrapperRef}
      data-responsive-layout={responsiveMode}
      className="relative h-full w-full overflow-hidden touch-manipulation"
      style={{ transform: "translateZ(0)" }}
      onPointerDown={(e) => {
        if (e.pointerType === "pen") {
          touchBridgeRef.current?.notifyStylus(performance.now());
        } else if (e.pointerType === "touch") {
          setSawTouch(true);
        }
      }}
      onTouchStart={(e) => {
        setSawTouch(true);
        const gs =
          touchBridgeRef.current?.onTouchStart(
            toSceneSamples(e.changedTouches),
            performance.now(),
          ) ?? [];
        if (gs.length > 0) handleSceneGestures(gs);
      }}
      onTouchMove={(e) => {
        const gs =
          touchBridgeRef.current?.onTouchMove(
            toSceneSamples(e.changedTouches),
          ) ?? [];
        if (gs.length > 0) handleSceneGestures(gs);
      }}
      onTouchEnd={(e) => {
        const ids = toSceneSamples(e.changedTouches).map((s) => s.id);
        const gs =
          touchBridgeRef.current?.onTouchEnd(ids, performance.now()) ?? [];
        if (gs.length > 0) handleSceneGestures(gs);
      }}
      onTouchCancel={() => {
        const gs = touchBridgeRef.current?.onTouchCancel() ?? [];
        if (gs.length > 0) handleSceneGestures(gs);
      }}
    >
      <Stage3D
        adapter={adapter}
        sceneToken={sceneToken}
        cacheJsonString={cacheJsonString}
        onSceneSerialized={onSceneSerialized}
        showCostCalculator={false}
        showImageTo3DButton={false}
        showHelpMenu={false}
        modelSelectorPlacement="prompt-box"
        topBarStartSlot={<ActiveSceneTitle />}
        topBarEndSlot={<TopBarActions />}
        promptboxAboveStackSlot={
          <OtherScenesOverlay
            currentSceneToken={sceneToken}
            demoOutputToken={demoToken}
          />
        }
      />
      {/* Controls3D's "My Library" popup item flips the
          galleryModalVisibleViewMode signal — the modal below subscribes
          to that signal, and items inside it dispatch onto galleryDnd
          which Stage3DBody's onImageDrop handler converts into scene
          adds. Both components portal themselves out of this wrapper. */}
      <GalleryModal mode="view" />
      <GalleryDragComponent />
      {/* Capture/Record handoff: the app Lightbox opens on the uploaded token
          with all destinations for the media kind. */}
      <Lightbox
        isOpen={!!lightbox}
        onClose={() => setLightbox(null)}
        mediaToken={lightbox?.token}
        cdnUrl={lightbox?.cdnUrl}
        mediaClass={lightbox?.mediaClass}
        showBatchCarousel={false}
      />
      {demoToken && (
        <DemoOutputOverlay imageToken={imageToken} videoToken={videoToken} />
      )}
      <SceneSplashModal currentSceneToken={sceneToken} />

      {showTouchBar && (
        <div
          className="pointer-events-auto absolute right-3 bottom-3 z-50 flex items-center gap-1.5 rounded-lg border border-white/20 bg-black/85 px-2.5 py-1.5 text-xs text-white shadow-lg backdrop-blur-md"
          style={{
            marginBottom: "env(safe-area-inset-bottom, 0px)",
            marginRight: "env(safe-area-inset-right, 0px)",
          }}
        >
          <span className="px-1.5 font-mono text-[11px] font-semibold tracking-wider text-sky-300">
            {responsiveMode === "pad"
              ? "PAD · 100% PARITY"
              : "MOBILE · 3D TOUCH"}
          </span>
          <button
            type="button"
            style={{ minHeight: `${hitHeightPx}px` }}
            onClick={() => dispatchUndoRedoKey(false)}
            className="rounded bg-white/10 px-2.5 font-medium hover:bg-white/20"
          >
            Undo
          </button>
          <button
            type="button"
            style={{ minHeight: `${hitHeightPx}px` }}
            onClick={() => dispatchUndoRedoKey(true)}
            className="rounded bg-white/10 px-2.5 font-medium hover:bg-white/20"
          >
            Redo
          </button>
          <button
            type="button"
            style={{ minHeight: `${hitHeightPx}px` }}
            onClick={() => dispatchCameraWheel(120)}
            className="rounded bg-white/10 px-2.5 font-medium hover:bg-white/20"
            aria-label="Zoom out 3D camera"
          >
            −
          </button>
          <button
            type="button"
            style={{ minHeight: `${hitHeightPx}px` }}
            onClick={() => dispatchCameraWheel(-120)}
            className="rounded bg-white/10 px-2.5 font-medium hover:bg-white/20"
            aria-label="Zoom in 3D camera"
          >
            +
          </button>
          <button
            type="button"
            style={{ minHeight: `${hitHeightPx}px` }}
            onClick={resetCameras}
            className="rounded border border-white/15 px-2.5 text-[11px] hover:bg-white/10"
          >
            Reset Cam
          </button>
        </div>
      )}

      {hudMessage && (
        <div
          role="status"
          aria-live="polite"
          className="pointer-events-none absolute bottom-20 left-1/2 z-50 -translate-x-1/2 rounded-full border border-sky-400/60 bg-black/85 px-4 py-2 text-xs font-semibold text-white shadow-xl backdrop-blur"
        >
          {hudMessage}
        </div>
      )}
    </div>
  );
}
