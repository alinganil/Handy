import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { motion } from "motion/react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  commands,
  events,
  type MeetingBotConfig,
  type MeetingBotMode,
  type MeetingBotStatus,
} from "@/bindings";
import { notify } from "@/stores/noticeStore";
import { Button } from "../ui/Button";
import { Input } from "../ui/Input";
import { Radio } from "../ui/Radio";
import { Switch } from "../ui/Switch";
import { EASE_GLIDE } from "./parts";

const HOSTED_VEXA = "https://api.cloud.vexa.ai";
const MODES: MeetingBotMode[] = ["local", "server", "vexa"];

export const useBotConfig = () => {
  const [config, setConfig] = useState<MeetingBotConfig | null>(null);
  const reload = () => commands.getMeetingBotConfig().then(setConfig);
  useEffect(() => {
    reload();
  }, []);
  return { config, reload };
};

/** A bot on this computer's status while it runs, or null. */
export const useBotStatus = (meetingId: number) => {
  const [status, setStatus] = useState<MeetingBotStatus | null>(null);
  useEffect(() => {
    let live = true;
    commands.getMeetingBotStatus(meetingId).then((s) => live && setStatus(s));
    const unlisten = events.meetingBotStatus.listen(({ payload }) => {
      if (payload.meeting_id === meetingId) setStatus(payload);
    });
    return () => {
      live = false;
      unlisten.then((f) => f());
    };
  }, [meetingId]);
  return status;
};

/** The words for a local bot's status, such as "Left the call: Removed by
 * a participant". */
export const botStatusText = (
  status: MeetingBotStatus,
  t: (key: string) => string,
) => {
  const phase = t(`meetings.bot.phase.${status.phase}`);
  return status.reason
    ? `${phase}: ${t(`meetings.bot.reason.${status.reason}`)}`
    : phase;
};

const Field: React.FC<{ label: string; children: React.ReactNode }> = ({
  label,
  children,
}) => (
  <label className="block space-y-1">
    <span className="text-xs text-ink-2">{label}</span>
    {children}
  </label>
);

/** Where the meeting bot runs, what it's called, and how it introduces
 * itself. */
export const BotSetup: React.FC<{
  config: MeetingBotConfig | null;
  onSaved: () => void;
}> = ({ config, onSaved }) => {
  const { t } = useTranslation();
  const [mode, setMode] = useState<MeetingBotMode>(config?.mode ?? "local");
  const [name, setName] = useState(config?.name ?? "");
  const [disclosure, setDisclosure] = useState(config?.disclosure ?? true);
  const [serverUrl, setServerUrl] = useState(config?.server_url ?? "");
  const [serverKey, setServerKey] = useState("");
  const [vexaUrl, setVexaUrl] = useState(config?.vexa_url ?? HOSTED_VEXA);
  const [vexaKey, setVexaKey] = useState("");
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [tested, setTested] = useState<"ok" | "failed" | null>(null);

  useEffect(() => {
    if (!config) return;
    setMode(config.mode);
    setName(config.name);
    setDisclosure(config.disclosure);
    setServerUrl(config.server_url);
    setVexaUrl(config.vexa_url);
  }, [config]);

  const hostedVexa =
    vexaUrl.trim() === "" || vexaUrl.trim().replace(/\/$/, "") === HOSTED_VEXA;

  const save = async () => {
    setSaving(true);
    const result = await commands.setMeetingBotConfig({
      mode,
      name,
      disclosure,
      server_url: serverUrl,
      server_key: serverKey.trim() || null,
      vexa_url: vexaUrl,
      vexa_key: vexaKey.trim() || null,
    });
    setSaving(false);
    if (result.status === "ok") {
      setServerKey("");
      setVexaKey("");
      onSaved();
    } else {
      notify({ title: t("meetings.bot.saveFailed"), detail: result.error });
    }
  };

  const test = async () => {
    setTesting(true);
    setTested(null);
    const result = await commands.testMeetingBotServer(
      serverUrl,
      serverKey.trim() || null,
    );
    setTesting(false);
    if (result.status === "ok") {
      setTested("ok");
    } else {
      setTested("failed");
      notify({ title: t("meetings.bot.server.failed"), detail: result.error });
    }
  };

  const modeHint: Record<MeetingBotMode, string> = {
    local: config?.browser
      ? t("meetings.bot.local.found", { browser: config.browser })
      : t("meetings.bot.local.missing"),
    server: t("meetings.bot.server.hint"),
    vexa: hostedVexa
      ? t("meetings.bot.privacyHosted")
      : t("meetings.bot.privacySelfHosted"),
  };

  return (
    <motion.div
      initial={{ opacity: 0, y: -4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.2, ease: EASE_GLIDE }}
      className="space-y-3.5 rounded-lg bg-wash p-3.5"
    >
      <div
        role="radiogroup"
        aria-label={t("meetings.bot.mode.label")}
        className="space-y-1"
      >
        <p className="text-sm font-medium">{t("meetings.bot.mode.label")}</p>
        {MODES.map((id) => (
          <button
            key={id}
            role="radio"
            aria-checked={mode === id}
            onClick={() => {
              setMode(id);
              setTested(null);
            }}
            className="flex w-full cursor-pointer items-start gap-2.5 rounded-md px-1 py-1.5 text-start hover:bg-line/40"
          >
            <Radio checked={mode === id} className="mt-px" />
            <span className="min-w-0">
              <span className="block text-[13px] font-medium">
                {t(`meetings.bot.mode.${id}`)}
              </span>
              {mode === id && (
                <span className="block text-xs text-ink-2">{modeHint[id]}</span>
              )}
            </span>
          </button>
        ))}
      </div>

      {mode === "server" && (
        <div className="space-y-2.5">
          <Field label={t("meetings.bot.server.url")}>
            <Input
              variant="compact"
              value={serverUrl}
              onChange={(e) => setServerUrl(e.target.value)}
              placeholder="https://bot.example.com"
              spellCheck={false}
              className="w-full"
            />
          </Field>
          <Field label={t("meetings.bot.key")}>
            <Input
              variant="compact"
              type="password"
              value={serverKey}
              onChange={(e) => setServerKey(e.target.value)}
              placeholder={
                config?.server_has_key ? t("meetings.bot.keySaved") : ""
              }
              spellCheck={false}
              className="w-full"
            />
          </Field>
          <div className="flex items-center gap-2.5">
            <Button
              variant="secondary"
              size="sm"
              onClick={test}
              disabled={testing || !serverUrl.trim()}
            >
              {testing
                ? t("meetings.bot.server.testing")
                : t("meetings.bot.server.test")}
            </Button>
            {tested === "ok" && (
              <span className="text-xs text-ink-2">
                {t("meetings.bot.server.connected")}
              </span>
            )}
          </div>
        </div>
      )}

      {mode === "vexa" && (
        <div className="space-y-2.5">
          <Field label={t("meetings.bot.url")}>
            <Input
              variant="compact"
              value={vexaUrl}
              onChange={(e) => setVexaUrl(e.target.value)}
              placeholder={HOSTED_VEXA}
              spellCheck={false}
              className="w-full"
            />
          </Field>
          <Field label={t("meetings.bot.key")}>
            <Input
              variant="compact"
              type="password"
              value={vexaKey}
              onChange={(e) => setVexaKey(e.target.value)}
              placeholder={
                config?.vexa_has_key ? t("meetings.bot.keySaved") : "vxa_…"
              }
              spellCheck={false}
              className="w-full"
            />
          </Field>
          <button
            onClick={() => openUrl("https://vexa.ai/account")}
            className="cursor-pointer text-xs text-ink-2 underline-offset-2 hover:text-text hover:underline"
          >
            {t("meetings.bot.getKey")}
          </button>
        </div>
      )}

      <div className="space-y-2.5 border-t border-line pt-3">
        <Field label={t("meetings.bot.name")}>
          <Input
            variant="compact"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={config?.default_name}
            maxLength={60}
            className="w-full"
          />
        </Field>
        {/* Vexa's bots don't post in the chat. */}
        {mode !== "vexa" && (
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0">
              <p id="bot-disclosure" className="text-[13px] font-medium">
                {t("meetings.bot.disclosure")}
              </p>
              <p className="text-xs text-ink-2">
                {t("meetings.bot.disclosureHint")}
              </p>
            </div>
            <Switch
              checked={disclosure}
              onChange={setDisclosure}
              ariaLabelledBy="bot-disclosure"
            />
          </div>
        )}
      </div>

      <div className="flex justify-end">
        <Button size="sm" onClick={save} disabled={saving}>
          {t("meetings.bot.save")}
        </Button>
      </div>
    </motion.div>
  );
};
