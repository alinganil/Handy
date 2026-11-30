import { useCallback, useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useTranslation } from "react-i18next";
import { commands, type Transform } from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { useSettingsStore } from "@/stores/settingsStore";
import { navigateTo } from "@/lib/navigation";
import { notify } from "@/stores/noticeStore";

const NO_TRANSFORMS: Transform[] = [];

/** Command results come back as `{status, error}`; throw the error. */
const unwrap = async <T>(
  result: Promise<
    { status: "ok"; data: T } | { status: "error"; error: string }
  >,
): Promise<T> => {
  const settled = await result;
  if (settled.status === "error") throw new Error(settled.error);
  return settled.data;
};

/** Transforms in settings, and the commands that change them. Every change
 * reloads settings, since the backend owns validation and shortcuts. */
export const useTransforms = () => {
  const { t } = useTranslation();
  const { getSetting, refreshSettings } = useSettings();
  const defaults = useSettingsStore((s) => s.defaultSettings);

  const run = useCallback(
    async <T>(
      action: Promise<
        { status: "ok"; data: T } | { status: "error"; error: string }
      >,
    ) => {
      try {
        return await unwrap(action);
      } catch (error) {
        notify({
          title: t("transforms.errors.generic", { error: String(error) }),
        });
        throw error;
      } finally {
        await refreshSettings();
      }
    },
    [refreshSettings, t],
  );

  const providerId = getSetting("post_process_provider_id") ?? "";
  const model = getSetting("post_process_models")?.[providerId] ?? "";

  return {
    enabled: getSetting("transforms_enabled") ?? false,
    transforms: getSetting("transforms") ?? NO_TRANSFORMS,
    defaults: defaults?.transforms ?? NO_TRANSFORMS,
    autoApply: getSetting("transform_auto_apply") ?? false,
    autoApplyId: getSetting("transform_auto_apply_id") ?? null,
    hasProvider: providerId !== "" && model.trim() !== "",
    setEnabled: (enabled: boolean) =>
      run(commands.setTransformsEnabled(enabled)),
    save: (id: string | null, name: string, prompt: string) =>
      run(commands.saveTransform(id, name, prompt)),
    remove: (id: string) => run(commands.deleteTransform(id)),
    setShortcut: (id: string, shortcut: string | null) =>
      run(commands.setTransformShortcut(id, shortcut)),
    reset: () => run(commands.resetTransforms()),
    setAutoApply: (enabled: boolean, id: string | null) =>
      run(commands.setTransformAutoApply(enabled, id)),
  };
};

const OPEN_CHANGE = "heed:open-transform-change";
let pendingChange = false;

/** Opens the last change on the Transforms page, mounting it if needed. */
export const openLastChange = () => {
  pendingChange = true;
  navigateTo("transforms");
  window.dispatchEvent(new Event(OPEN_CHANGE));
};

/** Whether the last change was asked for before the page mounted, once. */
export const takePendingChange = () => {
  const pending = pendingChange;
  pendingChange = false;
  return pending;
};

export const onOpenLastChange = (handler: () => void) => {
  const listener = () => {
    pendingChange = false;
    handler();
  };
  window.addEventListener(OPEN_CHANGE, listener);
  return () => window.removeEventListener(OPEN_CHANGE, listener);
};

/** The "show last change" shortcut: the backend shows the window, this opens
 * the page. Mount once, where the main window always renders. */
export const useLastChangeShortcut = () => {
  useEffect(() => {
    const pending = listen("transform-change-requested", openLastChange);
    return () => {
      pending.then((unlisten) => unlisten());
    };
  }, []);
};
