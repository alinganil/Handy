import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { motion } from "motion/react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { commands, type VexaConfig } from "@/bindings";
import { notify } from "@/stores/noticeStore";
import { EASE_GLIDE } from "./parts";

const HOSTED_URL = "https://api.cloud.vexa.ai";

export const useVexaConfig = () => {
  const [config, setConfig] = useState<VexaConfig | null>(null);
  const reload = () => commands.getVexaConfig().then(setConfig);
  useEffect(() => {
    reload();
  }, []);
  return { config, reload };
};

/** Where the meeting bot runs, and its key. */
export const BotSetup: React.FC<{
  config: VexaConfig | null;
  onSaved: () => void;
}> = ({ config, onSaved }) => {
  const { t } = useTranslation();
  const [url, setUrl] = useState(config?.url ?? HOSTED_URL);
  const [key, setKey] = useState("");
  const [saving, setSaving] = useState(false);
  const hosted =
    url.trim() === "" || url.trim().replace(/\/$/, "") === HOSTED_URL;

  const save = async () => {
    setSaving(true);
    const result = await commands.setVexaConfig(url, key.trim() || null);
    setSaving(false);
    if (result.status === "ok") {
      setKey("");
      onSaved();
    } else {
      notify({ title: t("meetings.bot.saveFailed"), detail: result.error });
    }
  };

  const field =
    "h-8 w-full rounded-md border border-line bg-background px-2.5 text-sm placeholder:text-ink-3 focus:border-line-strong focus:outline-none";

  return (
    <motion.div
      initial={{ opacity: 0, y: -4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.2, ease: EASE_GLIDE }}
      className="space-y-3 rounded-lg bg-wash p-3.5"
    >
      <div>
        <p className="text-sm font-medium">{t("meetings.bot.setupTitle")}</p>
        <p className="text-xs text-ink-2">
          {hosted
            ? t("meetings.bot.privacyHosted")
            : t("meetings.bot.privacySelfHosted")}
        </p>
      </div>
      <label className="block space-y-1">
        <span className="text-xs text-ink-2">{t("meetings.bot.url")}</span>
        <input
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          placeholder={HOSTED_URL}
          spellCheck={false}
          className={field}
        />
      </label>
      <label className="block space-y-1">
        <span className="text-xs text-ink-2">{t("meetings.bot.key")}</span>
        <input
          type="password"
          value={key}
          onChange={(e) => setKey(e.target.value)}
          placeholder={config?.has_key ? t("meetings.bot.keySaved") : "vxa_…"}
          spellCheck={false}
          className={field}
        />
      </label>
      <div className="flex items-center justify-between">
        <button
          onClick={() => openUrl("https://vexa.ai/account")}
          className="cursor-pointer text-xs text-ink-2 underline-offset-2 hover:text-text hover:underline"
        >
          {t("meetings.bot.getKey")}
        </button>
        <button
          onClick={save}
          disabled={saving}
          className="h-7 cursor-pointer rounded-md bg-text px-3 text-[13px] font-medium text-background transition-[opacity,scale] duration-100 hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
        >
          {t("meetings.bot.save")}
        </button>
      </div>
    </motion.div>
  );
};
