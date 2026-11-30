import React, { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, events, type DayActivity } from "@/bindings";

const WEEKS = 20;
const DAY_MS = 86_400_000;

/** Cell fills from empty to full accent; index is the activity level. */
const LEVELS = [
  "var(--color-line)",
  "color-mix(in oklab, var(--color-logo-primary) 28%, var(--color-background))",
  "color-mix(in oklab, var(--color-logo-primary) 50%, var(--color-background))",
  "color-mix(in oklab, var(--color-logo-primary) 75%, var(--color-background))",
  "var(--color-logo-primary)",
];

/** Local date as YYYY-MM-DD, matching the backend's day keys. */
const dayKey = (date: Date) =>
  `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;

const level = (words: number, max: number) =>
  words <= 0 ? 0 : Math.min(4, Math.ceil((words / max) * 4));

const useActivity = () => {
  const [days, setDays] = useState<DayActivity[]>([]);
  useEffect(() => {
    const load = () =>
      commands.getDictationActivity(WEEKS * 7).then((r) => {
        if (r.status === "ok") setDays(r.data);
      });
    load();
    const unlisten = events.historyUpdatePayload.listen(load);
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);
  return days;
};

/** Words per day over recent weeks: one column a week, Sunday on top. */
export const ActivityGrid: React.FC = () => {
  const { t, i18n } = useTranslation();
  const activity = useActivity();

  const { cells, months } = useMemo(() => {
    const words = new Map(activity.map((d) => [d.day, d.words]));
    const max = Math.max(1, ...activity.map((d) => d.words));
    const today = new Date();
    today.setHours(12, 0, 0, 0);
    // Noon avoids DST edges when stepping a day at a time.
    const start = new Date(
      today.getTime() - (today.getDay() + (WEEKS - 1) * 7) * DAY_MS,
    );
    const monthFormat = new Intl.DateTimeFormat(i18n.language, {
      month: "short",
    });
    const dateFormat = new Intl.DateTimeFormat(i18n.language, {
      weekday: "short",
      month: "short",
      day: "numeric",
    });

    const cells = Array.from({ length: WEEKS * 7 }, (_, i) => {
      const date = new Date(start.getTime() + i * DAY_MS);
      const count = words.get(dayKey(date)) ?? 0;
      return {
        key: dayKey(date),
        future: date > today,
        level: level(count, max),
        title: t("home.activity.cell", {
          date: dateFormat.format(date),
          count,
        }),
      };
    });

    // Label a column when its week starts a new month.
    const months: { week: number; label: string }[] = [];
    for (let week = 0; week < WEEKS; week++) {
      const first = new Date(start.getTime() + week * 7 * DAY_MS);
      const prev = new Date(first.getTime() - 7 * DAY_MS);
      if (
        week === 0 ? first.getDate() <= 7 : first.getMonth() !== prev.getMonth()
      )
        months.push({ week, label: monthFormat.format(first) });
    }
    return { cells, months };
  }, [activity, i18n.language, t]);

  const columns = { gridTemplateColumns: `repeat(${WEEKS}, minmax(0, 1fr))` };

  return (
    <div>
      <div className="mb-1 grid h-4 text-[10.5px] text-ink-3" style={columns}>
        {months.map((m) => (
          <span
            key={m.week}
            className="whitespace-nowrap"
            style={{ gridColumnStart: m.week + 1, gridRowStart: 1 }}
          >
            {m.label}
          </span>
        ))}
      </div>
      <div
        role="img"
        aria-label={t("home.activity.label")}
        className="grid grid-flow-col grid-rows-7 gap-[3px]"
        style={columns}
      >
        {cells.map((cell) => (
          <span
            key={cell.key}
            title={cell.future ? undefined : cell.title}
            className="aspect-square rounded-[3px]"
            style={{
              background: cell.future ? "transparent" : LEVELS[cell.level],
            }}
          />
        ))}
      </div>
      <div className="mt-3 flex items-center justify-end gap-[3px] text-[10.5px] text-ink-3">
        <span className="me-1">{t("home.activity.less")}</span>
        {LEVELS.map((fill) => (
          <span
            key={fill}
            className="size-[9px] rounded-[2px]"
            style={{ background: fill }}
          />
        ))}
        <span className="ms-1">{t("home.activity.more")}</span>
      </div>
    </div>
  );
};
