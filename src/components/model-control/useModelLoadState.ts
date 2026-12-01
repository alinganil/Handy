import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { commands } from "@/bindings";
import type { ModelStateEvent } from "@/lib/types/events";

/** Where the local model is, as the top control shows it. */
export type LoadState =
  | "ready"
  | "loading"
  | "unloading"
  | "offloaded"
  | "failed";

/** "Offloading…" stays up at least this long, so it reads as a step rather
 * than a flicker: the unload itself is nearly instant. */
const MIN_UNLOADING_MS = 450;

/** The local model's load state, driven by `model-state-changed` events, with
 * offload and load actions. `failed` carries the load error when there is one. */
export function useModelLoadState() {
  const [state, setState] = useState<LoadState>("offloaded");
  const [error, setError] = useState<string | null>(null);
  const unloadingSince = useRef<number | null>(null);
  const settleTimer = useRef<number>(0);

  const settle = useCallback((next: LoadState) => {
    window.clearTimeout(settleTimer.current);
    const since = unloadingSince.current;
    const wait = since === null ? 0 : MIN_UNLOADING_MS - (Date.now() - since);
    unloadingSince.current = null;
    if (wait <= 0) setState(next);
    else settleTimer.current = window.setTimeout(() => setState(next), wait);
  }, []);

  useEffect(() => {
    let live = true;
    commands
      .getModelLoadStatus()
      .then((result) => {
        if (live && result.status === "ok")
          setState(result.data.is_loaded ? "ready" : "offloaded");
      })
      .catch(() => {});

    const off = listen<ModelStateEvent>(
      "model-state-changed",
      ({ payload }) => {
        switch (payload.event_type) {
          case "loading_started":
            setError(null);
            settle("loading");
            break;
          case "loading_completed":
            settle("ready");
            break;
          case "loading_failed":
            setError(payload.error ?? null);
            settle("failed");
            break;
          case "unloaded":
          case "selection_changed":
            settle("offloaded");
            break;
        }
      },
    );
    return () => {
      live = false;
      window.clearTimeout(settleTimer.current);
      void off.then((stop) => stop());
    };
  }, [settle]);

  /** Frees the model's memory. Resolves false if Heed refused, e.g. while a
   * file is transcribing. */
  const offload = useCallback(async () => {
    unloadingSince.current = Date.now();
    setState("unloading");
    const result = await commands.unloadModelManually();
    if (result.status === "error") {
      unloadingSince.current = null;
      setState("ready");
      return false;
    }
    return true;
  }, []);

  /** Loads the selected model now, as a dictation would. */
  const load = useCallback(async () => {
    setError(null);
    setState("loading");
    const result = await commands.loadSelectedModel();
    if (result.status === "error") {
      setError(result.error);
      setState("failed");
      return false;
    }
    // A model that was already loaded sends no events; catch that here.
    const status = await commands.getModelLoadStatus();
    if (status.status === "ok" && status.data.is_loaded) setState("ready");
    return true;
  }, []);

  return { state, error, offload, load };
}
