import type { TFunction } from "i18next";
import { platform } from "@tauri-apps/plugin-os";
import type { NoticeCode } from "@/bindings";

interface NoticeDisplay {
  title: string;
  // Without one, the Live overlay shows the notice's detail instead.
  explanation?: (t: TFunction) => string;
}

// See "Error notices" in AGENTS.md for how to add a code.
const NOTICE_DISPLAY: Record<NoticeCode, NoticeDisplay> = {
  TranscriptionFailed: {
    title: "errors.transcriptionFailedTitle",
  },
  PasteFailed: {
    title: "errors.pasteFailedTitle",
    explanation: (t) => t("errors.pasteFailed"),
  },
  PasteBlockedElevated: {
    title: "errors.pasteBlockedElevatedTitle",
    explanation: (t) => t("errors.pasteBlockedElevated"),
  },
  NoMicrophone: {
    title: "errors.noInputDeviceTitle",
    explanation: (t) => t("errors.noInputDevice"),
  },
  MicrophoneSilent: {
    title: "errors.microphoneSilentTitle",
    explanation: (t) => t("errors.microphoneSilent"),
  },
  MicPermissionDenied: {
    title: "errors.micPermissionDeniedTitle",
    explanation: (t) =>
      t(`errors.micPermissionDenied.${platform()}`, {
        defaultValue: t("errors.micPermissionDenied.generic"),
      }),
  },
  RecordingFailed: {
    title: "errors.recordingFailedTitle",
  },
  ModelLoadFailed: {
    title: "errors.modelLoadFailedTitle",
    explanation: (t) => t("errors.modelLoadFailed"),
  },
  NoModelSelected: {
    title: "errors.noModelSelectedTitle",
    explanation: (t) => t("errors.noModelSelected"),
  },
  PostProcessFailed: {
    title: "errors.postProcessFailedTitle",
    explanation: (t) => t("errors.postProcessFailed"),
  },
  FileTranscriptionFailed: {
    title: "errors.fileTranscriptionFailedTitle",
  },
  FilePostProcessFailed: {
    title: "errors.filePostProcessFailedTitle",
    explanation: (t) => t("errors.filePostProcessFailed"),
  },
  SystemAudioUnavailable: {
    title: "errors.systemAudioUnavailableTitle",
    explanation: (t) => t("errors.systemAudioUnavailable"),
  },
  CloudKeyMissing: {
    title: "errors.cloudKeyMissingTitle",
    explanation: (t) => t("errors.cloudKeyMissing"),
  },
  CloudKeyInvalid: {
    title: "errors.cloudKeyInvalidTitle",
    explanation: (t) => t("errors.cloudKeyInvalid"),
  },
  CloudRateLimited: {
    title: "errors.cloudRateLimitedTitle",
    explanation: (t) => t("errors.cloudRateLimited"),
  },
  CloudUnreachable: {
    title: "errors.cloudUnreachableTitle",
    explanation: (t) => t("errors.cloudUnreachable"),
  },
  TransformNoProvider: {
    title: "errors.transformNoProviderTitle",
    explanation: (t) => t("errors.transformNoProvider"),
  },
  TransformNothingToEdit: {
    title: "errors.transformNothingToEditTitle",
    explanation: (t) => t("errors.transformNothingToEdit"),
  },
  TransformFailed: {
    title: "errors.transformFailedTitle",
    explanation: (t) => t("errors.transformFailed"),
  },
  PasteWaitExpired: {
    title: "errors.pasteWaitExpiredTitle",
    explanation: (t) => t("errors.pasteWaitExpired"),
  },
  ModelFallback: {
    title: "errors.modelFallbackTitle",
    explanation: (t) => t("errors.modelFallback"),
  },
  NotEnoughDiskSpace: {
    title: "errors.notEnoughDiskSpaceTitle",
    explanation: (t) => t("errors.notEnoughDiskSpace"),
  },
  MeetingPromptFailed: {
    title: "errors.meetingPromptFailedTitle",
  },
  MeetingBotFailed: {
    title: "errors.meetingBotFailedTitle",
    explanation: (t) => t("errors.meetingBotFailed"),
  },
};

export const noticeDisplay = (code: NoticeCode) => NOTICE_DISPLAY[code];
