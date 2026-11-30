import React, { useMemo } from "react";
import { Dropdown, type DropdownOption } from "../../ui/Dropdown";
import { BrandLogo, hasBrandLogo } from "../../icons/BrandLogo";

interface ProviderSelectProps {
  options: DropdownOption[];
  value: string;
  onChange: (value: string) => void;
  disabled?: boolean;
}

export const ProviderSelect: React.FC<ProviderSelectProps> = React.memo(
  ({ options, value, onChange, disabled }) => {
    const branded = useMemo(
      () =>
        options.map((option) =>
          hasBrandLogo(option.value)
            ? {
                ...option,
                label: (
                  <span className="flex min-w-0 items-center gap-2">
                    <BrandLogo id={option.value} size={16} />
                    <span className="truncate">{option.label}</span>
                  </span>
                ),
              }
            : option,
        ),
      [options],
    );

    return (
      <Dropdown
        options={branded}
        selectedValue={value}
        onSelect={onChange}
        disabled={disabled}
        className="flex-1"
      />
    );
  },
);

ProviderSelect.displayName = "ProviderSelect";
