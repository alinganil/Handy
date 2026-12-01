import React from "react";
import { useTranslation } from "react-i18next";
import { motion } from "motion/react";
import { type } from "@tauri-apps/plugin-os";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "@/hooks/useSettings";
import { EASE_GLIDE } from "./parts";

/** What a meeting recorded on this computer captures. */
export const CaptureSettings: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  // System audio capture and call detection are macOS-only for now.
  const isMac = type() === "macos";

  return (
    <motion.div
      initial={{ opacity: 0, y: -4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.2, ease: EASE_GLIDE }}
      className="divide-y divide-line rounded-lg bg-wash px-3.5"
    >
      {isMac && (
        <ToggleSwitch
          checked={getSetting("meeting_capture_system_audio") ?? true}
          onChange={(enabled) =>
            updateSetting("meeting_capture_system_audio", enabled)
          }
          isUpdating={isUpdating("meeting_capture_system_audio")}
          label={t("meetings.capture.systemAudio.label")}
          description={t("meetings.capture.systemAudio.description")}
          descriptionMode="inline"
          grouped
        />
      )}
      <ToggleSwitch
        checked={getSetting("meeting_noise_suppression") ?? true}
        onChange={(enabled) =>
          updateSetting("meeting_noise_suppression", enabled)
        }
        isUpdating={isUpdating("meeting_noise_suppression")}
        label={t("meetings.capture.noiseSuppression.label")}
        description={t("meetings.capture.noiseSuppression.description")}
        descriptionMode="inline"
        grouped
      />
      {isMac && (
        <ToggleSwitch
          checked={getSetting("meeting_detection_enabled") ?? true}
          onChange={(enabled) =>
            updateSetting("meeting_detection_enabled", enabled)
          }
          isUpdating={isUpdating("meeting_detection_enabled")}
          label={t("meetings.capture.detection.label")}
          description={t("meetings.capture.detection.description")}
          descriptionMode="inline"
          grouped
        />
      )}
      {isMac && (getSetting("meeting_detection_enabled") ?? true) && (
        <ToggleSwitch
          checked={getSetting("meeting_auto_stop") ?? false}
          onChange={(enabled) => updateSetting("meeting_auto_stop", enabled)}
          isUpdating={isUpdating("meeting_auto_stop")}
          label={t("meetings.capture.autoStop.label")}
          description={t("meetings.capture.autoStop.description")}
          descriptionMode="inline"
          grouped
        />
      )}
    </motion.div>
  );
};
