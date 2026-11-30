import React, { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { ArrowDown } from "lucide-react";
import { commands } from "@/bindings";
import { getTranslatedModelName } from "@/lib/utils/modelTranslation";
import { navigateTo } from "@/lib/navigation";
import { useModelStore } from "@/stores/modelStore";
import {
  connectedCloudModels,
  findCloudModel,
  isCloudModelId,
  useCloudSttStore,
} from "@/stores/cloudSttStore";
import { LANGUAGE_DETECTOR_ID } from "@/hooks/useLanguageDetector";
import {
  areModelsLocked,
  useModelsLocked,
} from "@/stores/transcriptionJobsStore";
import { ModelStateEvent } from "@/lib/types/events";
import ModelStatusButton, { type ModelStatus } from "./ModelStatusButton";
import ModelDropdown from "./ModelDropdown";
import type { ActiveDownload } from "./DownloadProgressDisplay";
import { useRecommendedModel } from "./useRecommendedModel";
import { useCloudModelSelect } from "./CloudConsentDialog";

const percentFormat = new Intl.NumberFormat(undefined, { style: "percent" });

/** The footer's model chip and picker. With no model on disk it offers the
 * recommended one as a single click. */
const ModelSelector: React.FC = () => {
  const { t } = useTranslation();
  const {
    models,
    currentModel,
    downloadingModels,
    downloadProgress,
    verifyingModels,
    selectModel,
    downloadModel,
    cancelDownload,
  } = useModelStore();
  const modelsLocked = useModelsLocked();
  const recommended = useRecommendedModel();
  const cloudOverview = useCloudSttStore((s) => s.overview);
  const loadCloud = useCloudSttStore((s) => s.load);

  const [loadState, setLoadState] = useState<ModelStatus>("unloaded");
  const [open, setOpen] = useState(false);
  // Shown while a switch loads, before the store catches up.
  const [pendingModelId, setPendingModelId] = useState<string | null>(null);

  const rootRef = useRef<HTMLDivElement>(null);
  const chipRef = useRef<HTMLButtonElement>(null);

  const displayModelId = pendingModelId || currentModel;
  const cloud = useCloudModelSelect((ok) => {
    if (!ok) setPendingModelId(null);
  });

  // Online models change as keys are added; refresh whenever the picker opens.
  useEffect(() => {
    void loadCloud();
  }, [loadCloud, open]);

  useEffect(() => {
    if (!currentModel) return;
    commands
      .getTranscriptionModelStatus()
      .then((result) => {
        if (result.status === "ok")
          setLoadState(result.data === currentModel ? "ready" : "unloaded");
      })
      .catch(() => setLoadState("error"));
  }, [currentModel]);

  useEffect(() => {
    const modelState = listen<ModelStateEvent>(
      "model-state-changed",
      ({ payload }) => {
        switch (payload.event_type) {
          case "loading_started":
            setLoadState("loading");
            break;
          case "loading_completed":
            setLoadState("ready");
            setPendingModelId(null);
            break;
          case "loading_failed":
            setLoadState("error");
            setPendingModelId(null);
            break;
          case "unloaded":
            setLoadState("unloaded");
            break;
        }
      },
    );

    // A finished download becomes the model in use, unless something is
    // recording or a file job holds the current model.
    const downloadComplete = listen<string>(
      "model-download-complete",
      ({ payload: modelId }) => {
        // The language detector downloads like a model but isn't one.
        if (modelId === LANGUAGE_DETECTOR_ID) return;
        setTimeout(async () => {
          try {
            if ((await commands.isRecording()) || areModelsLocked()) return;
            setPendingModelId(modelId);
            if (!(await selectModel(modelId))) setPendingModelId(null);
          } catch {
            // Auto-select is a convenience; the user can still pick it.
          }
        }, 500);
      },
    );

    return () => {
      modelState.then((off) => off());
      downloadComplete.then((off) => off());
    };
  }, [selectModel]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [open]);

  const close = () => {
    setOpen(false);
    chipRef.current?.focus();
  };

  const handleSelect = async (modelId: string) => {
    setPendingModelId(modelId);
    close();
    if (!(await selectModel(modelId))) {
      setPendingModelId(null);
      setLoadState("error");
    }
  };

  const handleDownload = (modelId: string) => {
    void downloadModel(modelId);
  };

  const openModelsPage = () => {
    setOpen(false);
    navigateTo("models");
  };

  const downloads: ActiveDownload[] = [
    ...new Set([
      ...Object.keys(downloadingModels),
      ...Object.keys(verifyingModels),
    ]),
  ]
    .filter((id) => id !== LANGUAGE_DETECTOR_ID)
    .map((id) => ({
      id,
      model: models.find((m) => m.id === id),
      progress: downloadProgress[id],
      verifying: !!verifyingModels[id],
    }));

  const current = models.find((m) => m.id === displayModelId);
  const online = isCloudModelId(displayModelId);
  const currentCloud = online
    ? findCloudModel(cloudOverview, displayModelId)
    : null;
  // The list loads after first paint; don't flash "no model" before it does.
  const hasModel = online || models.length === 0 || !!current?.is_downloaded;
  const first = downloads[0];

  // An online model has nothing to load: it's ready once selected.
  const status: ModelStatus = first
    ? first.verifying
      ? "verifying"
      : "downloading"
    : !hasModel
      ? "none"
      : online
        ? "ready"
        : loadState;

  const name = (() => {
    if (first && (!hasModel || downloads.length === 1) && first.model)
      return getTranslatedModelName(first.model, t);
    if (current) return getTranslatedModelName(current, t);
    if (currentCloud) return currentCloud.model.name;
    return null;
  })();

  const detail = (() => {
    switch (status) {
      case "verifying":
        return t("modelSelector.verifyingGeneric");
      case "downloading":
        return downloads.length > 1
          ? t("modelSelector.downloadingMultiple", { count: downloads.length })
          : percentFormat.format((first?.progress?.percentage ?? 0) / 100);
      case "loading":
        return t("settings.models.loading");
      case "error":
        return t("modelSelector.modelError");
      default:
        return null;
    }
  })();

  const dropdown = open && (
    <ModelDropdown
      models={models}
      currentModelId={displayModelId}
      recommendedId={recommended?.id ?? null}
      downloads={downloads}
      cloudModels={connectedCloudModels(cloudOverview)}
      locked={modelsLocked}
      onModelSelect={handleSelect}
      onCloudSelect={(model) => {
        setPendingModelId(model.id);
        close();
        void cloud.select(model);
      }}
      onDownload={handleDownload}
      onCancelDownload={(id) => void cancelDownload(id)}
      onManage={openModelsPage}
      onClose={close}
    />
  );

  // Nothing to transcribe with: one click gets the recommended model.
  if (status === "none") {
    // With models on disk but none selected, picking beats downloading.
    const offer = models.some((m) => m.is_downloaded) ? null : recommended;
    const label = offer
      ? t("modelSelector.downloadModel", {
          name: getTranslatedModelName(offer, t),
        })
      : t("modelSelector.chooseModel");
    return (
      <div className="relative flex min-w-0 items-center" ref={rootRef}>
        <button
          type="button"
          onClick={() => {
            if (offer) handleDownload(offer.id);
            else if (models.some((m) => m.is_downloaded)) setOpen(true);
            else openModelsPage();
          }}
          className="flex h-6 min-w-0 cursor-pointer items-center gap-1.5 rounded-[8px] px-2 font-medium text-logo-primary transition-colors duration-100 hover:bg-accent-wash focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary"
        >
          {offer && (
            <ArrowDown className="size-3 shrink-0" aria-hidden="true" />
          )}
          <span className="truncate">{label}</span>
        </button>
        <ModelStatusButton
          ref={chipRef}
          status="none"
          isDropdownOpen={open}
          onClick={() => setOpen((o) => !o)}
          aria-label={t("modelSelector.title")}
          className="px-1.5"
        />
        {dropdown}
        {cloud.dialog}
      </div>
    );
  }

  return (
    <div className="relative min-w-0" ref={rootRef}>
      <ModelStatusButton
        ref={chipRef}
        status={status}
        modelName={name}
        detail={detail}
        isDropdownOpen={open}
        busy={modelsLocked}
        onlineLabel={online ? t("modelSelector.online") : null}
        onClick={() => setOpen((o) => !o)}
        title={[name, detail].filter(Boolean).join(" · ")}
      />
      {dropdown}
      {cloud.dialog}
    </div>
  );
};

export default ModelSelector;
