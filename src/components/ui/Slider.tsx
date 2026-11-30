import React from "react";
import { useTranslation } from "react-i18next";
import { SettingContainer } from "./SettingContainer";
import { ResetButton } from "./ResetButton";

interface SliderProps {
  value: number;
  onChange: (value: number) => void;
  min: number;
  max: number;
  step?: number;
  disabled?: boolean;
  label: string;
  description: string;
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
  showValue?: boolean;
  formatValue?: (value: number) => string;
  onReset?: () => void;
  isResetting?: boolean;
}

export const Slider: React.FC<SliderProps> = ({
  value,
  onChange,
  min,
  max,
  step = 0.01,
  disabled = false,
  label,
  description,
  descriptionMode = "tooltip",
  grouped = false,
  showValue = true,
  formatValue = (v) => v.toFixed(2),
  onReset,
  isResetting = false,
}) => {
  const { t } = useTranslation();
  const handleChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    onChange(parseFloat(e.target.value));
  };

  return (
    <SettingContainer
      title={label}
      description={description}
      descriptionMode={descriptionMode}
      grouped={grouped}
      layout="horizontal"
      disabled={disabled}
    >
      <div className="w-[220px] max-w-full">
        <div className="flex h-6 items-center gap-2.5">
          <input
            type="range"
            aria-label={label}
            min={min}
            max={max}
            step={step}
            value={value}
            onChange={handleChange}
            disabled={disabled}
            className="heed-range h-1 min-w-0 flex-1 rounded-full appearance-none cursor-pointer focus:outline-none disabled:opacity-50 disabled:cursor-not-allowed"
            style={{
              background: `linear-gradient(to right, var(--color-text) ${
                ((value - min) / (max - min)) * 100
              }%, var(--color-line) ${((value - min) / (max - min)) * 100}%)`,
            }}
          />
          {showValue && (
            <span className="w-11 shrink-0 text-end text-[13px] text-ink-2 tabular-nums">
              {formatValue(value)}
            </span>
          )}
          {onReset && (
            <ResetButton
              onClick={onReset}
              disabled={disabled || isResetting}
              ariaLabel={t("common.resetSetting", { setting: label })}
            />
          )}
        </div>
      </div>
    </SettingContainer>
  );
};
