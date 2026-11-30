import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface AppAwareStyleProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** Cleanup writes for the app being dictated into. */
export const AppAwareStyle: React.FC<AppAwareStyleProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    return (
      <ToggleSwitch
        checked={getSetting("app_aware_style") ?? true}
        onChange={(enabled) => updateSetting("app_aware_style", enabled)}
        isUpdating={isUpdating("app_aware_style")}
        label={t("settings.postProcessing.appAware.label")}
        description={t("settings.postProcessing.appAware.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  },
);
AppAwareStyle.displayName = "AppAwareStyle";
