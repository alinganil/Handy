import React, { useRef } from "react";
import { useTranslation } from "react-i18next";
import { CapturedKeys, Keycaps } from "@/components/shared/Keycaps";
import { useOsType } from "@/hooks/useOsType";
import { useShortcutCapture } from "@/hooks/useShortcutCapture";
import { usePressAway } from "@/hooks/usePressAway";
import { cn } from "@/lib/utils/cn";

interface ShortcutKeysProps {
  /** Binding id the capture is for (a transform uses `transform:<id>`). */
  bindingId: string;
  /** The current shortcut, or null for none. */
  binding: string | null;
  /** Saves a captured shortcut; omit to save it to `bindings`. */
  save?: (binding: string) => Promise<void>;
  disabled?: boolean;
  /** Names the control, e.g. "Shortcut for Polish". */
  label: string;
}

/** A shortcut drawn as keycaps; click it and press keys to change it. */
export const ShortcutKeys: React.FC<ShortcutKeysProps> = ({
  bindingId,
  binding,
  save,
  disabled = false,
  label,
}) => {
  const { t } = useTranslation();
  const osType = useOsType();
  const ref = useRef<HTMLButtonElement | null>(null);
  const { capturing, partial, start, cancel } = useShortcutCapture(
    bindingId,
    osType,
    { save, escapeCancels: true },
  );
  usePressAway(capturing, ref, cancel);

  return (
    <button
      ref={ref}
      type="button"
      disabled={disabled}
      aria-label={label}
      title={label}
      onClick={() => {
        if (!capturing) start();
      }}
      className={cn(
        "group/keycaps -my-1 inline-flex min-h-9 shrink-0 cursor-pointer items-center rounded-[10px] px-1.5 pb-1 transition-colors duration-100 hover:bg-wash focus-visible:outline-2 focus-visible:outline-logo-primary disabled:cursor-default disabled:hover:bg-transparent",
        capturing && "bg-wash",
      )}
    >
      {capturing ? (
        <CapturedKeys
          partial={partial}
          osType={osType}
          slotLabel={t("transforms.shortcut.pressKeys")}
        />
      ) : binding ? (
        <Keycaps binding={binding} osType={osType} lift={!disabled} />
      ) : (
        <span className="px-1.5 pt-1 text-[13px] text-ink-3 group-hover/keycaps:text-text">
          {t("transforms.shortcut.add")}
        </span>
      )}
    </button>
  );
};
