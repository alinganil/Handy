import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface LearnFromCorrectionsProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** Learns the names the user fixes in a field right after a dictation. */
export const LearnFromCorrections: React.FC<LearnFromCorrectionsProps> =
  React.memo(({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    return (
      <ToggleSwitch
        checked={getSetting("learn_from_corrections") ?? true}
        onChange={(enabled) => updateSetting("learn_from_corrections", enabled)}
        isUpdating={isUpdating("learn_from_corrections")}
        label={t("settings.advanced.learnFromCorrections.label")}
        description={t("settings.advanced.learnFromCorrections.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  });
LearnFromCorrections.displayName = "LearnFromCorrections";
