import { useEffect, useState } from "react";
import { commands, type ModelInfo } from "@/bindings";
import { useModelStore } from "@/stores/modelStore";
import { useSettingsStore } from "@/stores/settingsStore";

/**
 * The backend's suggested model for this machine and the user's spoken
 * languages, or null while unknown or when nothing fits.
 */
export const useRecommendedModel = (): ModelInfo | null => {
  const models = useModelStore((s) => s.models);
  const languagesKey = useSettingsStore(
    (s) => s.settings?.spoken_languages?.join(",") ?? "",
  );
  const accelerator = useSettingsStore(
    (s) => s.settings?.transcribe_accelerator,
  );
  const [id, setId] = useState<string | null>(null);

  // Re-ask when the inputs change; the catalog itself only changes on rescan.
  const catalogSize = models.length;
  useEffect(() => {
    let live = true;
    commands
      .getRecommendedModel()
      .then((result) => {
        if (live && result.status === "ok")
          setId(result.data?.model_id ?? null);
      })
      .catch(() => {
        if (live) setId(null);
      });
    return () => {
      live = false;
    };
  }, [languagesKey, accelerator, catalogSize]);

  return (id && models.find((m) => m.id === id)) || null;
};
