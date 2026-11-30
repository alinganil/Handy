import React from "react";

interface SwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  /** Names the switch for assistive tech when no visible label points at it. */
  ariaLabel?: string;
  /** The id of a visible label that names the switch. */
  ariaLabelledBy?: string;
}

/** The on/off switch on its own; ToggleSwitch puts it in a settings row.
 * A pill track that turns ink when on, with a soft thumb that stretches
 * while pressed. */
export const Switch: React.FC<SwitchProps> = ({
  checked,
  onChange,
  disabled = false,
  ariaLabel,
  ariaLabelledBy,
}) => {
  return (
    <label
      className={`flex items-center ${disabled ? "cursor-not-allowed" : "cursor-pointer"}`}
    >
      <input
        type="checkbox"
        role="switch"
        aria-label={ariaLabel}
        aria-labelledby={ariaLabelledBy}
        className="peer sr-only"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span
        aria-hidden="true"
        className={[
          // Track
          "relative h-6 w-10 shrink-0 rounded-full bg-line-strong transition-colors duration-200 ease-[cubic-bezier(0.2,0,0,1)]",
          "peer-checked:bg-text peer-disabled:opacity-50",
          "peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-logo-primary",
          // Thumb
          "after:absolute after:start-[2px] after:top-[2px] after:size-5 after:rounded-full after:bg-white after:content-['']",
          "after:shadow-[0_1px_2px_rgb(0_0_0/0.12),0_2px_6px_rgb(0_0_0/0.08)]",
          "after:transition-[translate,width,background-color] after:duration-200 after:ease-[cubic-bezier(0.2,0,0,1)]",
          "peer-checked:after:translate-x-4 peer-checked:after:bg-background rtl:peer-checked:after:-translate-x-4",
          // Pressed: the thumb widens toward the side it will move to.
          "peer-enabled:active:after:w-6 peer-checked:peer-enabled:active:after:translate-x-3 rtl:peer-checked:peer-enabled:active:after:-translate-x-3",
        ].join(" ")}
      />
    </label>
  );
};
