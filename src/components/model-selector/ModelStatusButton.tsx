import React from "react";
import { ChevronDown } from "lucide-react";
import { Tag } from "@/components/shared/Tag";
import { cn } from "@/lib/utils/cn";

export type ModelStatus =
  | "ready"
  | "loading"
  | "downloading"
  | "verifying"
  | "error"
  | "unloaded"
  | "none";

const DOT: Record<ModelStatus, string> = {
  ready: "bg-moss",
  loading: "bg-warning animate-pulse motion-reduce:animate-none",
  downloading: "bg-logo-primary animate-pulse motion-reduce:animate-none",
  verifying: "bg-logo-primary animate-pulse motion-reduce:animate-none",
  error: "bg-error",
  unloaded: "bg-ink-3",
  none: "bg-ink-3",
};

interface ModelStatusButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  status: ModelStatus;
  /** The model's friendly name; omitted when there's none to show. */
  modelName?: string | null;
  /** State beside the name: "Loading…", "42%". */
  detail?: string | null;
  isDropdownOpen: boolean;
  /** Ready, and transcribing in the background. */
  busy?: boolean;
  /** Shown beside the name when the model sends audio to a provider. */
  onlineLabel?: string | null;
}

/** The footer's model chip: a status dot, the model's name and its state. */
const ModelStatusButton = React.forwardRef<
  HTMLButtonElement,
  ModelStatusButtonProps
>(
  (
    {
      status,
      modelName,
      detail,
      isDropdownOpen,
      busy = false,
      onlineLabel,
      className,
      ...rest
    },
    ref,
  ) => (
    <button
      ref={ref}
      type="button"
      aria-haspopup="menu"
      aria-expanded={isDropdownOpen}
      {...rest}
      className={cn(
        "flex h-6 min-w-0 cursor-pointer items-center gap-1.5 rounded-[8px] px-2 text-ink-2 transition-colors duration-100 hover:bg-wash hover:text-text focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary",
        isDropdownOpen && "bg-wash text-text",
        className,
      )}
    >
      <span
        aria-hidden="true"
        className={cn(
          "size-1.5 shrink-0 rounded-full",
          DOT[status],
          status === "ready" &&
            busy &&
            "animate-pulse motion-reduce:animate-none",
        )}
      />
      {modelName && (
        <span className="max-w-44 truncate font-medium text-text">
          {modelName}
        </span>
      )}
      {onlineLabel && <Tag>{onlineLabel}</Tag>}
      {detail && (
        <span className="shrink-0 text-ink-3 tabular-nums">{detail}</span>
      )}
      <ChevronDown
        aria-hidden="true"
        className={cn(
          "size-3 shrink-0 text-ink-3 transition-transform duration-150",
          isDropdownOpen && "rotate-180",
        )}
      />
    </button>
  ),
);
ModelStatusButton.displayName = "ModelStatusButton";

export default ModelStatusButton;
