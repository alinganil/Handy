import React from "react";
import { useTranslation } from "react-i18next";
import { type } from "@tauri-apps/plugin-os";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface PasteWhenFocusedProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** Wait for a text field before pasting. Only macOS can tell, so only it shows. */
export const PasteWhenFocused: React.FC<PasteWhenFocusedProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    if (type() !== "macos") return null;

    return (
      <ToggleSwitch
        checked={getSetting("paste_when_focused") ?? true}
        onChange={(enabled) => updateSetting("paste_when_focused", enabled)}
        isUpdating={isUpdating("paste_when_focused")}
        label={t("settings.advanced.pasteWhenFocused.label")}
        description={t("settings.advanced.pasteWhenFocused.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  },
);
