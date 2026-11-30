import React, { useEffect, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { motion } from "motion/react";
import { ArrowUpRight, Check, Copy } from "lucide-react";
import { commands, events, type HistoryEntry } from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { useOsType } from "@/hooks/useOsType";
import { formatKeyCombination } from "@/lib/utils/keyboard";
import { copyToClipboard } from "@/components/settings/history/clipboard";
import { HeroCard, HeroEmphasis } from "@/components/ui/HeroCard";
import { ListCard, ListRow, Panel } from "@/components/ui/Surface";
import { MeetingsIcon } from "@/components/icons/SectionIcons";
import { notify } from "@/stores/noticeStore";
import { cn } from "@/lib/utils/cn";
import { useAllTasks, useMeetings } from "../meetings/useMeetings";
import {
  ListItem,
  dayLabel,
  formatTime,
  meetingTitle,
} from "../meetings/parts";
import { navigateTo, openMeeting } from "@/lib/navigation";
import { useDictationStats } from "./useDictationStats";
import { ActivityGrid } from "./ActivityGrid";
import { HeedCard, RANGE_DAYS, type CardRange } from "./HeedCard";
import { AppUsagePanel } from "./AppUsagePanel";
import { AppIcon } from "@/components/shared/AppIcon";

type Range = "today" | "earlier";

const greetingKey = () => {
  const hour = new Date().getHours();
  if (hour < 5) return "home.greeting.night";
  if (hour < 12) return "home.greeting.morning";
  if (hour < 18) return "home.greeting.afternoon";
  return "home.greeting.evening";
};

const isToday = (unixSeconds: number) =>
  new Date(unixSeconds * 1000).toDateString() === new Date().toDateString();

const entryText = (entry: HistoryEntry) =>
  entry.post_processed_text ?? entry.transcription_text;

/** Recent dictations, newest first, skipping files and empty takes. */
const useRecentDictations = () => {
  const [entries, setEntries] = useState<HistoryEntry[]>([]);
  useEffect(() => {
    const load = () =>
      commands.getHistoryEntries(null, 40).then((r) => {
        if (r.status !== "ok") return;
        setEntries(
          r.data.entries.filter(
            (e) => e.source_name === null && entryText(e).trim(),
          ),
        );
      });
    load();
    const unlisten = events.historyUpdatePayload.listen(load);
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);
  return entries;
};

const startMeeting = async (failedTitle: string) => {
  navigateTo("meetings");
  const result = await commands.startMeeting(null);
  if (result.status === "error")
    notify({ title: failedTitle, detail: result.error });
};

/** Keycaps for the dark hero card. */
const HeroKeys: React.FC<{ combination: string }> = ({ combination }) => (
  <span className="inline-flex h-9 items-center gap-1 rounded-[11px] bg-white/10 px-2 ring-1 ring-white/10 ring-inset">
    {combination.split(" + ").map((key) => (
      <kbd
        key={key}
        className="inline-flex h-6 min-w-6 items-center justify-center rounded-[6px] bg-[#f6f4f0]/14 px-1.5 font-ui text-[12px] font-medium text-[#f6f4f0] shadow-[inset_0_-1px_0_rgb(0_0_0/0.35)]"
      >
        {key}
      </kbd>
    ))}
  </span>
);

/** Two-option switch with a sliding thumb. */
const Segmented: React.FC<{
  value: Range;
  onChange: (value: Range) => void;
  options: { value: Range; label: string }[];
}> = ({ value, onChange, options }) => (
  <div role="tablist" className="flex rounded-[10px] bg-line/70 p-0.5">
    {options.map((option) => {
      const active = option.value === value;
      return (
        <button
          key={option.value}
          role="tab"
          aria-selected={active}
          onClick={() => onChange(option.value)}
          className={cn(
            "relative h-7 cursor-pointer rounded-[8px] px-3 text-[13px] font-medium transition-colors duration-150",
            active ? "text-text" : "text-ink-2 hover:text-text",
          )}
        >
          {active && (
            <motion.span
              layoutId="home-range"
              transition={{ type: "spring", stiffness: 520, damping: 40 }}
              className="absolute inset-0 rounded-[8px] bg-background shadow-1"
            />
          )}
          <span className="relative">{option.label}</span>
        </button>
      );
    })}
  </div>
);

const DictationRow: React.FC<{ entry: HistoryEntry; showDay: boolean }> = ({
  entry,
  showDay,
}) => {
  const { i18n, t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const text = entryText(entry);

  const copy = async () => {
    if (await copyToClipboard(text)) {
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    }
  };

  return (
    <ListRow className="items-start">
      {entry.app_id && entry.app_name ? (
        <AppIcon appId={entry.app_id} name={entry.app_name} size={18} />
      ) : (
        <span aria-hidden="true" className="size-[18px] shrink-0" />
      )}
      <span className="w-16 shrink-0 pt-px text-xs text-ink-3 tabular-nums">
        {showDay
          ? dayLabel(entry.timestamp, t, i18n.language)
          : formatTime(entry.timestamp, i18n.language)}
      </span>
      <p className="min-w-0 flex-1 line-clamp-3 text-sm select-text">{text}</p>
      <button
        onClick={copy}
        title={t("home.copy")}
        aria-label={t("home.copy")}
        className="-my-0.5 grid size-6 shrink-0 cursor-pointer place-items-center rounded-md text-ink-3 opacity-0 transition-opacity hover:text-text focus-visible:opacity-100 group-hover:opacity-100"
      >
        {copied ? (
          <Check
            size={14}
            strokeWidth={1.75}
            className="motion-safe:animate-pop"
          />
        ) : (
          <Copy size={14} strokeWidth={1.75} />
        )}
      </button>
    </ListRow>
  );
};

/** A row in the work card that opens another page. */
const WorkRow: React.FC<{
  label: string;
  value: string;
  onClick: () => void;
}> = ({ label, value, onClick }) => (
  <button
    onClick={onClick}
    className="group flex w-full cursor-pointer items-center gap-3 rounded-[12px] px-3 py-2.5 text-start transition-colors duration-100 hover:bg-background"
  >
    <span className="w-28 shrink-0 text-xs text-ink-2">{label}</span>
    <span className="min-w-0 flex-1 truncate text-sm font-medium">{value}</span>
    <ArrowUpRight
      size={14}
      strokeWidth={1.75}
      className="shrink-0 text-ink-3 opacity-0 transition-opacity group-hover:opacity-100 rtl:-scale-x-100"
    />
  </button>
);

export const HomePage: React.FC = () => {
  const { t, i18n } = useTranslation();
  const stats = useDictationStats();
  const recent = useRecentDictations();
  const { meetings } = useMeetings();
  const { tasks } = useAllTasks();
  const { getSetting } = useSettings();
  const osType = useOsType();
  const [range, setRange] = useState<Range>("today");
  const [cardRange, setCardRange] = useState<CardRange>("week");

  const binding = getSetting("bindings")?.transcribe?.current_binding ?? "";
  const shortcut = formatKeyCombination(binding, osType);
  const latest = meetings[0];
  const openTasks = tasks.filter((task) => !task.done).length;
  const shown = recent
    .filter((e) => isToday(e.timestamp) === (range === "today"))
    .slice(0, 8);

  const minutesSaved = Math.round(stats?.minutes_saved ?? 0);
  const saved =
    minutesSaved >= 60
      ? t("home.stats.hours", {
          hours: Math.floor(minutesSaved / 60),
          minutes: minutesSaved % 60,
        })
      : t("home.stats.minutes", { count: minutesSaved });

  return (
    <div className="@container w-full">
      <h1 className="heed-display text-[30px] leading-9">{t(greetingKey())}</h1>
      <p className="mt-1 text-[13px] text-ink-2">
        {new Intl.DateTimeFormat(i18n.language, {
          weekday: "long",
          month: "long",
          day: "numeric",
        }).format(new Date())}
      </p>

      <div className="mt-6 grid items-start gap-5 @min-[760px]:grid-cols-[minmax(0,1fr)_260px]">
        <div className="flex min-w-0 flex-col gap-4">
          <HeroCard
            id="home-shortcut"
            title={
              <Trans
                i18nKey="home.hero.title"
                components={{ em: <HeroEmphasis /> }}
              />
            }
            body={t("home.hero.body")}
          >
            {shortcut && <HeroKeys combination={shortcut} />}
            <HeroCard.Action
              onClick={() => startMeeting(t("meetings.startFailed"))}
            >
              {t("home.hero.startMeeting")}
            </HeroCard.Action>
          </HeroCard>

          <section className="rounded-[18px] border border-line bg-wash/60 p-2">
            <div className="flex items-center justify-between gap-3 p-1">
              <Segmented
                value={range}
                onChange={setRange}
                options={[
                  { value: "today", label: t("home.today") },
                  { value: "earlier", label: t("home.earlier") },
                ]}
              />
              <button
                onClick={() => startMeeting(t("meetings.startFailed"))}
                className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-[10px] border border-line bg-background px-3 text-[13px] font-medium shadow-1 transition-[background-color,scale] duration-150 hover:bg-wash active:scale-[0.98]"
              >
                <MeetingsIcon size={15} strokeWidth={1.75} />
                {t("home.start")}
              </button>
            </div>
            {(latest || openTasks > 0) && (
              <div className="mt-1">
                {latest && (
                  <WorkRow
                    label={t("home.latestMeeting")}
                    value={meetingTitle(latest, t)}
                    onClick={() => openMeeting(latest.id)}
                  />
                )}
                {openTasks > 0 && (
                  <WorkRow
                    label={t("home.tasks")}
                    value={t("home.openTasks", { count: openTasks })}
                    onClick={() => navigateTo("tasks")}
                  />
                )}
              </div>
            )}
          </section>

          {shown.length === 0 ? (
            <div className="rounded-[16px] border border-line px-6 py-12 text-center">
              <p className="text-sm font-medium">
                {range === "today"
                  ? t("home.todayEmpty")
                  : t("home.earlierEmpty")}
              </p>
              <p className="mt-1 text-[13px] text-ink-2">
                {t("home.emptyHint")}
              </p>
            </div>
          ) : (
            <ListCard key={range}>
              {shown.map((entry, i) => (
                <ListItem key={entry.id} index={i}>
                  <DictationRow entry={entry} showDay={range === "earlier"} />
                </ListItem>
              ))}
            </ListCard>
          )}
        </div>

        <aside className="flex flex-col gap-4">
          <div>
            <HeedCard allTime={stats} onRangeChange={setCardRange} />
            <p className="mt-3 px-1 text-[13px] text-ink-2">
              {stats?.words_per_minute
                ? t("home.rail.saved", { time: saved })
                : t("home.stats.measuring")}
            </p>
          </div>
          <AppUsagePanel days={RANGE_DAYS[cardRange]} />
          <Panel>
            <h2 className="mb-3 text-[13.5px] font-semibold">
              {t("home.activity.title")}
            </h2>
            <ActivityGrid />
          </Panel>
        </aside>
      </div>
    </div>
  );
};
