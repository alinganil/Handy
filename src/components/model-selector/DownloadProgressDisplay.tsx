import React from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import type { ModelInfo } from "@/bindings";
import type { DownloadProgress } from "@/stores/modelStore";
import { IconButton } from "@/components/ui/Surface";
import { ProgressLine } from "@/components/shared/ProgressLine";
import { BYTES_PER_MB, formatModelSize } from "@/lib/utils/format";
import { getTranslatedModelName } from "@/lib/utils/modelTranslation";

export interface ActiveDownload {
  id: string;
  model?: ModelInfo;
  progress?: DownloadProgress;
  /** Downloaded, and its checksum is being checked. */
  verifying: boolean;
}

interface DownloadProgressDisplayProps {
  downloads: ActiveDownload[];
  onCancel: (modelId: string) => void;
}

/** One row per download in flight: name, progress, speed and a cancel button. */
const DownloadProgressDisplay: React.FC<DownloadProgressDisplayProps> = ({
  downloads,
  onCancel,
}) => {
  const { t } = useTranslation();
  if (downloads.length === 0) return null;

  return (
    <div className="flex flex-col gap-1 px-1 pb-1">
      {downloads.map(({ id, model, progress, verifying }) => {
        const name = model ? getTranslatedModelName(model, t) : id;
        const percent = Math.round(progress?.percentage ?? 0);
        const speed =
          progress?.bytes_per_sec != null
            ? t("modelSelector.downloadSpeed", {
                speed: (progress.bytes_per_sec / BYTES_PER_MB).toFixed(1),
              })
            : null;
        const status = verifying
          ? t("modelSelector.verifyingGeneric")
          : [
              model?.size_mb
                ? t("modelTable.downloadingLine", {
                    percent,
                    total: formatModelSize(model.size_mb),
                  })
                : t("modelSelector.downloading", { percentage: percent }),
              speed,
            ]
              .filter(Boolean)
              .join(" · ");
        const cancelLabel = t("settings.models.cancelDownload", { name });

        return (
          <div
            key={id}
            className="flex items-center gap-3 rounded-[8px] bg-wash px-2.5 py-2"
          >
            <div className="min-w-0 flex-1">
              <div className="truncate text-[13px] font-medium text-text">
                {name}
              </div>
              <div
                className="truncate text-[11.5px] text-ink-3 tabular-nums"
                aria-live="polite"
              >
                {status}
              </div>
              <ProgressLine
                value={verifying ? 1 : percent / 100}
                busy={verifying}
                className="mt-1.5 h-[3px]"
              />
            </div>
            {!verifying && (
              <IconButton
                data-menu-item=""
                role="menuitem"
                tabIndex={-1}
                onClick={() => onCancel(id)}
                title={cancelLabel}
                aria-label={cancelLabel}
                className="size-7 shrink-0 focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary"
              >
                <X className="size-3.5" aria-hidden="true" />
              </IconButton>
            )}
          </div>
        );
      })}
    </div>
  );
};

export default DownloadProgressDisplay;
