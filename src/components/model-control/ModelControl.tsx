import React, { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { ChevronDown } from "lucide-react";
import { Spinner } from "@/components/ui/Spinner";
import { cn } from "@/lib/utils/cn";
import { getTranslatedModelName } from "@/lib/utils/modelTranslation";
import { useModelStore } from "@/stores/modelStore";
import {
  findCloudModel,
  isCloudModelId,
  providerName,
  useCloudSttStore,
} from "@/stores/cloudSttStore";
import { notify } from "@/stores/noticeStore";
import { UsagePanel } from "./UsagePanel";
import { useModelLoadState, type LoadState } from "./useModelLoadState";

const Dot: React.FC<{ className: string }> = ({ className }) => (
  <span
    aria-hidden="true"
    className={cn("inline-block size-[7px] shrink-0 rounded-full", className)}
  />
);

/** The model's state at the top of the main window, with one click to free
 * its memory or load it again. Its body opens a panel of the memory and disk
 * Heed uses. Online models have nothing local to offload, so they show their
 * provider and no action. */
export const ModelControl: React.FC = () => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const selectedId = useModelStore((s) => s.currentModel);
  const models = useModelStore((s) => s.models);
  const overview = useCloudSttStore((s) => s.overview);
  const loadCloud = useCloudSttStore((s) => s.load);
  const { state, error, offload, load } = useModelLoadState();
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLButtonElement>(null);

  const online = isCloudModelId(selectedId);
  useEffect(() => {
    if (online) void loadCloud();
  }, [online, loadCloud]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      setOpen(false);
      bodyRef.current?.focus();
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  if (!selectedId) return null;

  const local = models.find((m) => m.id === selectedId);
  const cloud = online ? findCloudModel(overview, selectedId) : null;
  const modelName = local ? getTranslatedModelName(local, t) : null;

  const view: LoadState | "online" = online ? "online" : state;
  const label = (() => {
    switch (view) {
      case "online":
        return cloud
          ? providerName(cloud.provider.provider, t)
          : t("modelControl.online");
      case "ready":
        return modelName ?? t("modelControl.ready");
      case "loading":
        return t("modelControl.loading");
      case "unloading":
        return t("modelControl.unloading");
      case "failed":
        return t("modelControl.failed");
      default:
        return t("modelControl.offloaded");
    }
  })();

  const mark =
    view === "loading" || view === "unloading" ? (
      <Spinner className="size-[11px] border-[1.5px]" />
    ) : (
      <Dot
        className={
          view === "ready"
            ? "bg-moss"
            : view === "online"
              ? "bg-logo-primary"
              : view === "failed"
                ? "bg-error"
                : "border-[1.5px] border-ink-3"
        }
      />
    );

  const runOffload = async () => {
    if (!(await offload()))
      notify({ title: t("modelControl.offloadFailed"), level: "warning" });
  };
  const runLoad = async () => {
    await load();
  };

  const action =
    view === "ready"
      ? {
          text: t("modelControl.offload"),
          hint: t("modelControl.offloadHint"),
          run: runOffload,
        }
      : view === "offloaded" || view === "failed"
        ? {
            text: t("modelControl.load"),
            hint: t("modelControl.loadHint"),
            run: runLoad,
          }
        : null;

  return (
    <div ref={rootRef} className="relative">
      <div
        className={cn(
          "flex h-7 items-stretch overflow-hidden rounded-[10px] border border-line bg-background text-[12px] shadow-1",
          open && "border-line-strong",
        )}
      >
        <button
          ref={bodyRef}
          type="button"
          aria-expanded={open}
          aria-haspopup="dialog"
          aria-label={t("modelControl.openPanel", { state: label })}
          title={view === "failed" && error ? error : undefined}
          onClick={() => setOpen((o) => !o)}
          className="flex min-w-0 cursor-pointer items-center gap-1.5 ps-2.5 pe-2 text-text transition-colors duration-100 hover:bg-wash focus:outline-none focus-visible:bg-wash"
        >
          {mark}
          <span
            className={cn(
              "max-w-[168px] truncate font-medium",
              (view === "offloaded" ||
                view === "loading" ||
                view === "unloading") &&
                "text-ink-2",
            )}
          >
            {label}
          </span>
          <ChevronDown
            aria-hidden="true"
            className={cn(
              "size-3 shrink-0 text-ink-3 transition-transform duration-150",
              open && "rotate-180",
            )}
          />
        </button>
        {action && (
          <button
            type="button"
            title={action.hint}
            onClick={() => void action.run()}
            className="cursor-pointer border-s border-line px-2.5 font-medium text-ink-2 transition-colors duration-100 hover:bg-wash hover:text-text focus:outline-none focus-visible:bg-wash focus-visible:text-text"
          >
            {action.text}
          </button>
        )}
      </div>
      <AnimatePresence>
        {open && (
          <motion.div
            role="dialog"
            aria-label={t("modelControl.panelTitle")}
            initial={
              reduce ? { opacity: 0 } : { opacity: 0, y: -4, scale: 0.98 }
            }
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={reduce ? { opacity: 0 } : { opacity: 0, y: -4, scale: 0.98 }}
            transition={{ duration: 0.16, ease: [0.22, 1, 0.36, 1] }}
            style={{ transformOrigin: "top right" }}
            className="absolute end-0 top-full z-30 mt-2 w-[340px] rounded-[18px] border border-line bg-background p-4 shadow-3"
          >
            <UsagePanel
              state={state}
              selectedId={selectedId}
              modelName={modelName}
              online={online}
            />
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
};
