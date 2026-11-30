import React from "react";
import { InfoTooltip } from "./InfoTooltip";

interface SettingContainerProps {
  title: string;
  description: string;
  children: React.ReactNode;
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
  layout?: "horizontal" | "stacked";
  disabled?: boolean;
  tooltipPosition?: "top" | "bottom";
  /** Horizontal only: the control takes the row's free width, for content that fits itself to it. */
  grow?: boolean;
}

/** One setting: its title (and description, inline or behind an info icon)
 * with the control at the end of the row, or beneath it when stacked. */
export const SettingContainer: React.FC<SettingContainerProps> = ({
  title,
  description,
  children,
  descriptionMode = "tooltip",
  grouped = false,
  layout = "horizontal",
  disabled = false,
  tooltipPosition = "top",
  grow = false,
}) => {
  const dim = disabled ? "opacity-50" : "";

  const label = (
    <>
      <div className="flex items-center gap-1.5">
        <h3 className={`text-[14px] font-medium leading-5 text-text ${dim}`}>
          {title}
        </h3>
        {descriptionMode === "tooltip" && (
          <InfoTooltip
            text={description}
            placement={tooltipPosition === "bottom" ? "below" : "above"}
          />
        )}
      </div>
      {descriptionMode === "inline" && (
        <p className={`mt-1 text-[13px] leading-[1.45] text-ink-2 ${dim}`}>
          {description}
        </p>
      )}
    </>
  );

  // A row in a SettingsGroup sits on the group's panel; on its own it
  // brings a panel of its own.
  const frame = grouped ? "" : "rounded-[14px] bg-wash/60 px-5";

  if (layout === "stacked") {
    return (
      <div className={`py-4 ${frame}`}>
        {label}
        <div className="mt-3 w-full">{children}</div>
      </div>
    );
  }

  return (
    <div
      className={`flex min-h-[72px] items-center justify-between gap-6 py-3.5 ${frame}`}
    >
      <div className={grow ? "max-w-[55%] shrink-0" : "min-w-0 flex-1"}>
        {label}
      </div>
      <div
        className={
          grow
            ? "relative flex min-w-0 flex-1 justify-end"
            : "relative flex shrink-0 items-center"
        }
      >
        {children}
      </div>
    </div>
  );
};
