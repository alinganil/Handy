import React, { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronRight } from "lucide-react";
import type { CloudModelInfo, ModelInfo } from "@/bindings";
import { providerName } from "@/stores/cloudSttStore";
import { Tag } from "@/components/shared/Tag";
import { BrandLogo } from "@/components/icons/BrandLogo";
import { DownloadMark } from "@/components/shared/DownloadMark";
import { cn } from "@/lib/utils/cn";
import { getTranslatedModelName } from "@/lib/utils/modelTranslation";
import DownloadProgressDisplay, {
  type ActiveDownload,
} from "./DownloadProgressDisplay";
import { modelMeta } from "./modelFacts";

/** Catalog models offered for download here; the rest live on the Models page. */
const AVAILABLE_LIMIT = 5;

interface ModelDropdownProps {
  models: ModelInfo[];
  currentModelId: string;
  /** The backend's suggestion for this machine and the user's languages. */
  recommendedId: string | null;
  downloads: ActiveDownload[];
  /** Online models of connected providers. */
  cloudModels?: CloudModelInfo[];
  /** A file is transcribing: show the models, but don't let them be picked. */
  locked?: boolean;
  onModelSelect: (modelId: string) => void;
  onCloudSelect?: (model: CloudModelInfo) => void;
  onDownload: (modelId: string) => void;
  onCancelDownload: (modelId: string) => void;
  onManage: () => void;
  onClose: () => void;
}

const SectionLabel: React.FC<{ children: React.ReactNode }> = ({
  children,
}) => (
  <div className="px-2.5 pt-2 pb-1 text-[11.5px] font-medium text-ink-3">
    {children}
  </div>
);

interface ItemProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  model: ModelInfo;
  recommended: boolean;
  lead: React.ReactNode;
  trail?: React.ReactNode;
}

const ModelItem: React.FC<ItemProps> = ({
  model,
  recommended,
  lead,
  trail,
  className,
  ...rest
}) => {
  const { t, i18n } = useTranslation();
  return (
    <button
      type="button"
      data-menu-item=""
      tabIndex={-1}
      {...rest}
      className={cn(
        "group flex w-full items-center gap-2.5 rounded-[8px] px-2.5 py-2 text-start transition-colors duration-100 focus:outline-none focus-visible:bg-wash",
        rest.disabled
          ? "cursor-default opacity-50"
          : "cursor-pointer hover:bg-wash",
        className,
      )}
    >
      <span className="grid size-[18px] shrink-0 place-items-center">
        {lead}
      </span>
      <span className="min-w-0 flex-1">
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="truncate text-[13px] font-medium text-text">
            {getTranslatedModelName(model, t)}
          </span>
          {recommended && <Tag>{t("modelTable.roles.recommended")}</Tag>}
          {model.is_custom && <Tag>{t("modelSelector.custom")}</Tag>}
        </span>
        <span className="block truncate text-[11.5px] text-ink-3">
          {modelMeta(model, t, i18n.language)}
        </span>
      </span>
      {trail}
    </button>
  );
};

/** An online model: the same row, with the provider where the facts go. */
const CloudItem: React.FC<
  React.ButtonHTMLAttributes<HTMLButtonElement> & {
    model: CloudModelInfo;
    active: boolean;
  }
> = ({ model, active, className, ...rest }) => {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      data-menu-item=""
      tabIndex={-1}
      role="menuitemradio"
      aria-checked={active}
      {...rest}
      className={cn(
        "group flex w-full items-center gap-2.5 rounded-[8px] px-2.5 py-2 text-start transition-colors duration-100 focus:outline-none focus-visible:bg-wash",
        rest.disabled
          ? "cursor-default opacity-50"
          : "cursor-pointer hover:bg-wash",
        className,
      )}
    >
      <span className="grid size-[18px] shrink-0 place-items-center">
        {active && (
          <Check className="size-4 text-logo-primary" aria-hidden="true" />
        )}
      </span>
      <span className="min-w-0 flex-1">
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="truncate text-[13px] font-medium text-text">
            {model.name}
          </span>
          <Tag>{t("modelSelector.online")}</Tag>
        </span>
        <span className="flex min-w-0 items-center gap-1.5 text-[11.5px] text-ink-3">
          <BrandLogo id={model.provider} size={14} />
          <span className="truncate">{providerName(model.provider, t)}</span>
        </span>
      </span>
      {active ? (
        <span className="shrink-0 text-[11.5px] font-medium text-logo-primary">
          {t("modelSelector.inUse")}
        </span>
      ) : (
        <span className="shrink-0 text-[11.5px] text-ink-3 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100">
          {t("modelSelector.use")}
        </span>
      )}
    </button>
  );
};

/** The footer's model picker: downloads in flight, models on disk, online
 * models, and a short list of recommended ones to download. Arrow keys move,
 * Escape closes. */
const ModelDropdown: React.FC<ModelDropdownProps> = ({
  models,
  currentModelId,
  recommendedId,
  downloads,
  cloudModels = [],
  locked = false,
  onModelSelect,
  onCloudSelect,
  onDownload,
  onCancelDownload,
  onManage,
  onClose,
}) => {
  const { t } = useTranslation();
  const menuRef = useRef<HTMLDivElement>(null);

  const inFlight = new Set(downloads.map((d) => d.id));
  const downloaded = models.filter((m) => m.is_downloaded);
  const available = models
    .filter(
      (m) =>
        !m.is_downloaded &&
        !m.is_custom &&
        !inFlight.has(m.id) &&
        (m.is_recommended || m.id === recommendedId),
    )
    // The backend's pick first; the list is already in catalog rank order.
    .sort(
      (a, b) => Number(b.id === recommendedId) - Number(a.id === recommendedId),
    )
    .slice(0, AVAILABLE_LIMIT);

  const items = () =>
    Array.from(
      menuRef.current?.querySelectorAll<HTMLElement>("[data-menu-item]") ?? [],
    ).filter((el) => !(el as HTMLButtonElement).disabled);

  // Open on the model in use, else the first row.
  useEffect(() => {
    const all = items();
    const current = all.find(
      (el) => el.getAttribute("aria-checked") === "true",
    );
    (current ?? all[0])?.focus();
  }, []);

  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const all = items();
    const at = all.indexOf(document.activeElement as HTMLElement);
    const move = (to: number) => {
      e.preventDefault();
      all[(to + all.length) % all.length]?.focus();
    };
    switch (e.key) {
      case "ArrowDown":
        return move(at + 1);
      case "ArrowUp":
        return move(at < 0 ? all.length - 1 : at - 1);
      case "Home":
        return move(0);
      case "End":
        return move(all.length - 1);
      case "Escape":
        e.preventDefault();
        e.stopPropagation();
        onClose();
        return;
      case "Tab":
        onClose();
        return;
    }
  };

  return (
    <div
      ref={menuRef}
      role="menu"
      aria-label={t("modelSelector.title")}
      onKeyDown={onKeyDown}
      className="absolute bottom-full start-0 z-50 mb-2 flex max-h-[min(70vh,520px)] w-[340px] flex-col overflow-hidden rounded-[12px] border border-line bg-background shadow-2 motion-safe:animate-drop"
    >
      <h2 className="heed-display px-3.5 pt-3 pb-1.5 text-[17px] leading-6 text-text">
        {t("modelSelector.title")}
      </h2>

      {locked && (
        <p className="mx-3.5 mb-1.5 text-[12px] text-ink-2">
          {t("modelSelector.lockedWhileTranscribing")}
        </p>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto px-1 pb-1">
        <DownloadProgressDisplay
          downloads={downloads}
          onCancel={onCancelDownload}
        />

        <SectionLabel>{t("modelSelector.downloaded")}</SectionLabel>
        {downloaded.length > 0 ? (
          downloaded.map((model) => {
            const active = model.id === currentModelId;
            return (
              <ModelItem
                key={model.id}
                role="menuitemradio"
                aria-checked={active}
                model={model}
                recommended={model.id === recommendedId}
                disabled={locked && !active}
                onClick={() => !active && onModelSelect(model.id)}
                lead={
                  active ? (
                    <Check
                      className="size-4 text-logo-primary"
                      aria-hidden="true"
                    />
                  ) : null
                }
                trail={
                  active ? (
                    <span className="shrink-0 text-[11.5px] font-medium text-logo-primary">
                      {t("modelSelector.inUse")}
                    </span>
                  ) : (
                    <span className="shrink-0 text-[11.5px] text-ink-3 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100">
                      {t("modelSelector.use")}
                    </span>
                  )
                }
              />
            );
          })
        ) : (
          <p className="px-2.5 pb-1 text-[12.5px] text-ink-2">
            {t("modelSelector.noneDownloaded")}
          </p>
        )}

        {cloudModels.length > 0 && (
          <>
            <SectionLabel>{t("modelSelector.online")}</SectionLabel>
            {cloudModels.map((model) => {
              const active = model.id === currentModelId;
              return (
                <CloudItem
                  key={model.id}
                  model={model}
                  active={active}
                  disabled={locked && !active}
                  onClick={() => !active && onCloudSelect?.(model)}
                />
              );
            })}
          </>
        )}

        {available.length > 0 && (
          <>
            <SectionLabel>{t("modelSelector.available")}</SectionLabel>
            {available.map((model) => (
              <ModelItem
                key={model.id}
                role="menuitem"
                model={model}
                recommended={model.id === recommendedId}
                onClick={() => onDownload(model.id)}
                title={t("modelSelector.downloadModel", {
                  name: getTranslatedModelName(model, t),
                })}
                lead={<DownloadMark accent />}
              />
            ))}
          </>
        )}
      </div>

      <div className="border-t border-line p-1">
        <button
          type="button"
          role="menuitem"
          data-menu-item=""
          tabIndex={-1}
          onClick={onManage}
          className="flex w-full cursor-pointer items-center justify-between rounded-[8px] px-2.5 py-2 text-[13px] text-ink-2 transition-colors duration-100 hover:bg-wash hover:text-text focus:outline-none focus-visible:bg-wash focus-visible:text-text"
        >
          {t("modelSelector.manage")}
          <ChevronRight className="size-3.5" aria-hidden="true" />
        </button>
      </div>
    </div>
  );
};

export default ModelDropdown;
