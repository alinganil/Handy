import React, { useEffect, useMemo, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { ChevronRight, Link2, Mic, Settings2, Video } from "lucide-react";
import { type } from "@tauri-apps/plugin-os";
import { MeetingsIcon } from "../icons/SectionIcons";
import { BrandLogo, hasBrandLogo } from "../icons/BrandLogo";
import { commands, type Meeting } from "@/bindings";
import { notify } from "@/stores/noticeStore";
import { useTranscriptionJobsStore } from "@/stores/transcriptionJobsStore";
import { MeetingDetailView } from "./MeetingDetail";
import { BotSetup, useBotConfig } from "./BotSetup";
import { CaptureSettings } from "./CaptureSettings";
import { NoiseBackground } from "../ui/noise-background";
import { Button as StatefulButton } from "../ui/stateful-button";
import { HeroCard, HeroEmphasis } from "../ui/HeroCard";
import { HalogenDots } from "../ui/HalogenDots";
import {
  IconButton,
  InkButton,
  ListCard,
  ListRow,
  PageHeader,
} from "../ui/Surface";
import { cn } from "@/lib/utils/cn";
import { onOpenMeeting, takePendingMeeting } from "@/lib/navigation";
import { useActiveMeeting, useMeetingLevel, useMeetings } from "./useMeetings";
import { LiveMeeting, useElapsed } from "./LiveTranscript";
import {
  EASE_STANDARD,
  EmptyState,
  ListItem,
  MeetingStatus,
  ProgressLine,
  dayLabel,
  formatClock,
  formatDuration,
  formatTime,
  linkPlatform,
  meetingTitle,
  platformName,
  useTranscribePercent,
} from "./parts";

const LEVEL_BARS = [0.55, 0.85, 1, 0.8, 0.5];

const LevelMeter: React.FC<{ level: number }> = ({ level }) => {
  const reduce = useReducedMotion();
  return (
    <span className="ms-auto flex h-4 items-center gap-[2px]" aria-hidden>
      {LEVEL_BARS.map((weight, i) => (
        <span
          key={i}
          className="h-full w-[2px] origin-center rounded-full bg-rec"
          style={{
            transform: `scaleY(${Math.max(0.25, Math.min(1, level * weight * 1.4))})`,
            transition: reduce ? "none" : "transform 80ms linear",
          }}
        />
      ))}
    </span>
  );
};

const IS_MAC = type() === "macos";

type RecorderMode = "mic" | "bot";

const fade = {
  initial: { opacity: 0 },
  animate: { opacity: 1 },
  exit: { opacity: 0 },
  transition: { duration: 0.16 },
};

/** Two-option switch in a recessed track, the selected option raised. */
const ModeToggle: React.FC<{
  value: RecorderMode;
  onChange: (mode: RecorderMode) => void;
}> = ({ value, onChange }) => {
  const { t } = useTranslation();
  const labels: Record<RecorderMode, string> = {
    mic: IS_MAC ? t("meetings.mode.mac") : t("meetings.mode.mic"),
    bot: t("meetings.mode.bot"),
  };
  return (
    <div
      role="radiogroup"
      className="flex h-9 items-center rounded-[11px] bg-line/70 p-[3px]"
    >
      {(["mic", "bot"] as const).map((id) => (
        <button
          key={id}
          role="radio"
          aria-checked={value === id}
          onClick={() => onChange(id)}
          className={cn(
            "relative h-full cursor-pointer rounded-[8px] px-3 text-[13px] font-medium transition-colors duration-100",
            value === id ? "text-text" : "text-ink-2 hover:text-text",
          )}
        >
          {value === id && (
            <motion.span
              layoutId="recorder-mode"
              transition={{ duration: 0.2, ease: EASE_STANDARD }}
              className="absolute inset-0 rounded-[8px] bg-background shadow-1"
            />
          )}
          <span className="relative">{labels[id]}</span>
        </button>
      ))}
    </div>
  );
};

/** Starts a recording on this computer or sends a bot to a call. */
const Recorder: React.FC<{ active: Meeting | null }> = ({ active }) => {
  const { t } = useTranslation();
  const [title, setTitle] = useState("");
  const [busy, setBusy] = useState(false);
  const [mode, setMode] = useState<RecorderMode>("mic");
  const [link, setLink] = useState("");
  const [setupOpen, setSetupOpen] = useState(false);
  const botConfig = useBotConfig();
  const linkBrand = linkPlatform(link);
  const botReady = botConfig.config?.ready ?? false;
  const level = useMeetingLevel(active !== null);
  const elapsed = useElapsed(active?.started_at ?? null);

  const start = async () => {
    if (busy) return;
    setBusy(true);
    const result = await commands.startMeeting(title.trim() || null);
    setBusy(false);
    if (result.status === "ok") setTitle("");
    else notify({ title: t("meetings.startFailed"), detail: result.error });
  };

  const sendBot = async () => {
    if (busy || !link.trim()) return;
    if (!botReady) {
      setSetupOpen(true);
      return;
    }
    setBusy(true);
    const result = await commands.sendMeetingBot(link, null);
    setBusy(false);
    if (result.status === "ok") setLink("");
    else notify({ title: t("meetings.bot.sendFailed"), detail: result.error });
  };

  const stop = async () => {
    setBusy(true);
    const result = await commands.stopMeeting();
    setBusy(false);
    if (result.status === "error")
      notify({ title: t("meetings.stopFailed"), detail: result.error });
  };

  const recording = active && (
    <motion.div
      key="recording"
      {...fade}
      className="flex h-[68px] items-center gap-3 rounded-[18px] border border-rec/15 bg-rec-wash ps-3 pe-3"
    >
      {/* Ink in both themes; the inset ring keeps its edge on dark. */}
      <span className="flex h-8 shrink-0 items-center gap-2.5 rounded-full bg-[#15141c] ps-3 pe-3.5 ring-1 ring-white/[0.07] ring-inset">
        <HalogenDots tick={Math.floor(elapsed)} level={level} />
        <span className="text-[13px] font-medium text-[#f3f0ea] tabular-nums">
          {formatClock(elapsed)}
        </span>
      </span>
      <span className="min-w-0 truncate text-[14px] font-medium">
        {meetingTitle(active, t)}
      </span>
      <LevelMeter level={level} />
      <InkButton onClick={stop} disabled={busy}>
        <span className="size-2 rounded-[2px] bg-current" />
        {t("meetings.stop")}
      </InkButton>
    </motion.div>
  );

  const bot = mode === "bot";
  const botSetupNeeded = {
    local: t("meetings.bot.local.missing"),
    server: t("meetings.bot.server.needsSetup"),
    vexa: t("meetings.bot.needsSetup"),
  };
  const description = bot
    ? botReady
      ? t("meetings.bot.joinsAs", {
          name: botConfig.config?.name || botConfig.config?.default_name,
        })
      : botSetupNeeded[botConfig.config?.mode ?? "local"]
    : t("meetings.recorder.description");
  const settingsLabel = bot
    ? t("meetings.bot.settings")
    : t("meetings.capture.settings");

  const idle = (
    <motion.div
      key="idle"
      {...fade}
      className="rounded-[18px] border border-line bg-wash/60 p-3"
    >
      <div className="flex items-center gap-2">
        <ModeToggle value={mode} onChange={setMode} />
        <IconButton
          onClick={() => setSetupOpen((open) => !open)}
          title={settingsLabel}
          aria-label={settingsLabel}
          aria-expanded={setupOpen}
          className={setupOpen ? "bg-wash text-text" : undefined}
        >
          <Settings2 size={16} strokeWidth={1.75} />
        </IconButton>
        <div className="ms-auto">
          <AnimatePresence mode="wait" initial={false}>
            {bot ? (
              <motion.div key="send" {...fade}>
                {/* Spins while the bot starts, then checks off. */}
                <StatefulButton
                  onClick={sendBot}
                  disabled={busy || !link.trim()}
                  className="h-9 min-w-0 rounded-[11px] bg-background-ui px-4 py-0 text-[13.5px] text-on-accent hover:ring-background-ui disabled:cursor-default disabled:opacity-50 dark:ring-offset-background"
                >
                  {t("meetings.bot.send")}
                </StatefulButton>
              </motion.div>
            ) : (
              <motion.div key="start" {...fade}>
                {/* The page's one call to action gets a slow, living glow. */}
                <NoiseBackground
                  containerClassName="w-fit rounded-[13px] p-[3px] bg-line-strong dark:bg-line-strong"
                  className="flex"
                  gradientColors={[
                    "rgb(109, 107, 224)",
                    "rgb(255, 128, 102)",
                    "rgb(242, 196, 109)",
                  ]}
                >
                  <button
                    onClick={start}
                    disabled={busy}
                    className="inline-flex h-[30px] cursor-pointer items-center gap-1.5 rounded-[10px] bg-background-ui px-3.5 text-[13.5px] font-medium text-on-accent transition-[opacity,scale] duration-100 hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
                  >
                    <span className="size-1.5 rounded-full bg-current" />
                    {t("meetings.start")}
                  </button>
                </NoiseBackground>
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      </div>

      <div className="mt-3 flex items-center gap-3.5 rounded-[13px] border border-line bg-background px-4 py-3 transition-colors focus-within:border-line-strong">
        <span className="grid size-9 shrink-0 place-items-center rounded-[10px] bg-wash text-ink-2">
          {bot && linkBrand ? (
            <BrandLogo id={linkBrand} size={20} />
          ) : bot ? (
            <Link2 size={17} strokeWidth={1.75} />
          ) : (
            <Mic size={17} strokeWidth={1.75} />
          )}
        </span>
        <div className="min-w-0 flex-1">
          {bot ? (
            <input
              key="link"
              value={link}
              onChange={(e) => setLink(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && sendBot()}
              placeholder={t("meetings.bot.linkPlaceholder")}
              aria-label={t("meetings.bot.linkPlaceholder")}
              spellCheck={false}
              className="w-full bg-transparent text-[14px] placeholder:text-ink-3 focus:outline-none"
            />
          ) : (
            <input
              key="title"
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && start()}
              placeholder={t("meetings.recorder.titlePlaceholder")}
              aria-label={t("meetings.recorder.titlePlaceholder")}
              className="w-full bg-transparent text-[14px] placeholder:text-ink-3 focus:outline-none"
            />
          )}
          <p className="mt-0.5 truncate text-xs text-ink-2" title={description}>
            {description}
          </p>
        </div>
      </div>

      {bot && setupOpen && (
        <div className="mt-3">
          <BotSetup
            config={botConfig.config}
            onSaved={() => {
              botConfig.reload();
              setSetupOpen(false);
            }}
          />
        </div>
      )}
      {!bot && setupOpen && (
        <div className="mt-3">
          <CaptureSettings />
        </div>
      )}
    </motion.div>
  );

  return (
    <AnimatePresence mode="wait" initial={false}>
      {recording || idle}
    </AnimatePresence>
  );
};

const MeetingRow: React.FC<{
  meeting: Meeting;
  justReady: boolean;
  onOpen: () => void;
}> = ({ meeting, justReady, onOpen }) => {
  const { t, i18n } = useTranslation();
  const percent = useTranscribePercent(meeting);
  const meta = [formatTime(meeting.started_at, i18n.language)];
  if (meeting.duration_secs > 0)
    meta.push(formatDuration(meeting.duration_secs, t));
  const platform = platformName(meeting.platform);
  if (platform) meta.push(platform);
  if (meeting.open_tasks > 0)
    meta.push(t("meetings.openTasks", { count: meeting.open_tasks }));

  return (
    <ListRow
      interactive
      role="button"
      tabIndex={0}
      onClick={onOpen}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onOpen();
        }
      }}
      className="relative focus-visible:bg-wash focus-visible:outline-none"
    >
      {justReady && (
        <motion.span
          initial={{ opacity: 1 }}
          animate={{ opacity: 0 }}
          transition={{ duration: 0.9, ease: EASE_STANDARD }}
          className="absolute inset-0 bg-accent-wash"
        />
      )}
      <span className="relative grid size-9 shrink-0 place-items-center rounded-[10px] bg-wash text-ink-2">
        {hasBrandLogo(meeting.platform) ? (
          <BrandLogo id={meeting.platform} size={20} />
        ) : meeting.source === "bot" ? (
          <Video size={16} strokeWidth={1.75} />
        ) : (
          <Mic size={16} strokeWidth={1.75} />
        )}
      </span>
      <span className="relative min-w-0 flex-1">
        <span className="block truncate font-medium">
          {meetingTitle(meeting, t)}
        </span>
        <span className="block truncate text-xs text-ink-2 tabular-nums">
          {meta.join(" · ")}
        </span>
        {percent !== null && percent > 0 && (
          <ProgressLine percent={percent} className="mt-1.5" />
        )}
      </span>
      <span className="relative">
        <MeetingStatus meeting={meeting} />
      </span>
      <ChevronRight
        size={16}
        strokeWidth={1.75}
        className="relative shrink-0 text-ink-3 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100 rtl:-scale-x-100"
      />
    </ListRow>
  );
};

/** Ids of meetings that turned ready while this page was showing. */
const useJustReady = (meetings: Meeting[]) => {
  const previous = useRef(new Map<number, Meeting["status"]>());
  const [fresh, setFresh] = useState<Set<number>>(new Set());

  useEffect(() => {
    const now = new Set<number>();
    for (const m of meetings) {
      const before = previous.current.get(m.id);
      if (before && before !== "ready" && m.status === "ready") now.add(m.id);
      previous.current.set(m.id, m.status);
    }
    if (now.size === 0) return;
    setFresh(now);
    const timer = setTimeout(() => setFresh(new Set()), 1000);
    return () => clearTimeout(timer);
  }, [meetings]);

  return fresh;
};

export const MeetingsPage: React.FC = () => {
  const { t, i18n } = useTranslation();
  const { meetings, loaded } = useMeetings();
  const active = useActiveMeeting();
  const [openId, setOpenId] = useState<number | null>(takePendingMeeting);
  useEffect(() => onOpenMeeting(setOpenId), []);
  const initializeJobs = useTranscriptionJobsStore((s) => s.initialize);
  const justReady = useJustReady(meetings);

  useEffect(() => {
    initializeJobs();
  }, [initializeJobs]);

  const groups = useMemo(() => {
    const byDay = new Map<string, Meeting[]>();
    for (const meeting of meetings) {
      if (meeting.id === active?.id) continue;
      const label = dayLabel(meeting.started_at, t, i18n.language);
      byDay.set(label, [...(byDay.get(label) ?? []), meeting]);
    }
    return [...byDay.entries()];
  }, [meetings, active?.id, t, i18n.language]);

  if (openId !== null) {
    return (
      <MeetingDetailView meetingId={openId} onBack={() => setOpenId(null)} />
    );
  }

  const empty = loaded && meetings.length === 0 && !active;

  return (
    <div className="w-full">
      <PageHeader
        title={t("meetings.title")}
        meta={
          meetings.length > 0
            ? t("meetings.count", { count: meetings.length })
            : undefined
        }
      />
      <Recorder active={active} />
      {active && (
        <LiveMeeting meeting={active} showListening={false} className="mt-4" />
      )}

      {empty && (
        <>
          <HeroCard
            id="meetings-intro"
            className="mt-5"
            title={
              <Trans
                i18nKey="meetings.hero.title"
                components={{ em: <HeroEmphasis /> }}
              />
            }
            body={t("meetings.hero.body")}
          />
          <EmptyState
            className="pt-12"
            icon={<MeetingsIcon size={22} strokeWidth={1.5} />}
            title={t("meetings.empty.title")}
            description={t("meetings.empty.description")}
          />
        </>
      )}

      {groups.map(([label, items]) => (
        <section key={label} className="mt-7">
          <h2 className="mb-2 px-1 text-[13px] font-medium text-ink-2">
            {label}
          </h2>
          <ListCard>
            <AnimatePresence initial={false}>
              {items.map((meeting, i) => (
                <ListItem key={meeting.id} index={i}>
                  <MeetingRow
                    meeting={meeting}
                    justReady={justReady.has(meeting.id)}
                    onOpen={() => setOpenId(meeting.id)}
                  />
                </ListItem>
              ))}
            </AnimatePresence>
          </ListCard>
        </section>
      ))}
    </div>
  );
};
