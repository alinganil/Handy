import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface MeetingTimerSettingProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** macOS: the running meeting time beside the menu bar icon. */
export const MeetingTimerSetting: React.FC<MeetingTimerSettingProps> =
  React.memo(({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    return (
      <ToggleSwitch
        checked={getSetting("tray_show_meeting_timer") ?? true}
        onChange={(enabled) =>
          updateSetting("tray_show_meeting_timer", enabled)
        }
        isUpdating={isUpdating("tray_show_meeting_timer")}
        label={t("settings.general.meetingTimer.label")}
        description={t("settings.general.meetingTimer.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  });
