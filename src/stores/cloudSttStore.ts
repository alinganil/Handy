import { create } from "zustand";
import type { TFunction } from "i18next";
import {
  commands,
  type CloudModelInfo,
  type CloudProvider,
  type CloudProviderInfo,
  type CloudSttError,
  type CloudSttOverview,
} from "@/bindings";

export const CLOUD_ID_PREFIX = "cloud:";

export const isCloudModelId = (id: string | null | undefined) =>
  !!id && id.startsWith(CLOUD_ID_PREFIX);

/** Brand names stay as they are in every language. */
const BRAND_NAMES: Record<Exclude<CloudProvider, "custom">, string> = {
  openai: "OpenAI",
  groq: "Groq",
  deepgram: "Deepgram",
  elevenlabs: "ElevenLabs",
};

export const providerName = (provider: CloudProvider, t: TFunction) =>
  provider === "custom"
    ? t("settings.models.online.customName")
    : BRAND_NAMES[provider];

/** A failed key test or save, in the user's language. */
export const cloudErrorMessage = (error: CloudSttError, t: TFunction) => {
  switch (error.kind) {
    case "missing_key":
      return t("settings.models.online.errors.missing_key");
    case "invalid_key":
      return t("settings.models.online.errors.invalid_key");
    case "forbidden":
      return t("settings.models.online.errors.forbidden");
    case "rate_limited":
      return t("settings.models.online.errors.rate_limited");
    case "network":
    case "timeout":
      return t("settings.models.online.errors.network");
    case "not_configured":
      return t("settings.models.online.errors.not_configured");
    default:
      return t("settings.models.online.errors.other", {
        detail: "detail" in error ? error.detail : error.kind,
      });
  }
};

interface CloudSttStore {
  overview: CloudSttOverview | null;
  load: () => Promise<void>;
  /** `null` on success. */
  saveKey: (
    provider: CloudProvider,
    key: string,
  ) => Promise<CloudSttError | null>;
  removeKey: (provider: CloudProvider) => Promise<CloudSttError | null>;
  test: (provider: CloudProvider) => Promise<CloudSttError | null>;
  /** `null` on success, else the backend's message. */
  saveCustomEndpoint: (
    baseUrl: string,
    model: string,
  ) => Promise<string | null>;
  consent: (provider: CloudProvider) => Promise<void>;
}

const keyStoreError = (detail: unknown): CloudSttError => ({
  kind: "key_store",
  detail: String(detail),
});

export const useCloudSttStore = create<CloudSttStore>()((set, get) => ({
  overview: null,

  load: async () => {
    try {
      const result = await commands.getCloudSttOverview();
      if (result.status === "ok") set({ overview: result.data });
    } catch (err) {
      console.error("Failed to load online models:", err);
    }
  },

  saveKey: async (provider, key) => {
    try {
      const result = await commands.setCloudSttKey(provider, key);
      await get().load();
      return result.status === "ok" ? null : result.error;
    } catch (err) {
      return keyStoreError(err);
    }
  },

  removeKey: async (provider) => {
    try {
      const result = await commands.clearCloudSttKey(provider);
      await get().load();
      return result.status === "ok" ? null : result.error;
    } catch (err) {
      return keyStoreError(err);
    }
  },

  test: async (provider) => {
    try {
      const result = await commands.testCloudSttProvider(provider);
      return result.status === "ok" ? null : result.error;
    } catch (err) {
      return { kind: "network", detail: String(err) };
    }
  },

  saveCustomEndpoint: async (baseUrl, model) => {
    try {
      const result = await commands.setCloudSttCustomEndpoint(baseUrl, model);
      await get().load();
      return result.status === "ok" ? null : result.error;
    } catch (err) {
      return String(err);
    }
  },

  consent: async (provider) => {
    await commands.consentCloudSttProvider(provider);
    await get().load();
  },
}));

/** Online models the user can pick now: those of connected providers. */
export const connectedCloudModels = (
  overview: CloudSttOverview | null,
): CloudModelInfo[] =>
  overview?.providers.filter((p) => p.connected).flatMap((p) => p.models) ?? [];

export const findCloudModel = (
  overview: CloudSttOverview | null,
  id: string,
): { model: CloudModelInfo; provider: CloudProviderInfo } | null => {
  for (const provider of overview?.providers ?? []) {
    const model = provider.models.find((m) => m.id === id);
    if (model) return { model, provider };
  }
  return null;
};
