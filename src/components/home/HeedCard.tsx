import React, { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { motion, useAnimate, useReducedMotion, useSpring } from "motion/react";
import type { DictationStats } from "@/bindings";
import { HeedMark } from "@/components/icons/HeedMark";
import { cn } from "@/lib/utils/cn";
import { useDictationStats } from "./useDictationStats";

export type CardRange = "week" | "month" | "all";
type Range = CardRange;

/** Days each range covers, as the stats commands take them. */
export const RANGE_DAYS: Record<CardRange, number | null> = {
  week: 7,
  month: 30,
  all: null,
};

const RANGES: Range[] = ["week", "month", "all"];
const MAX_TILT = 8;
const EASE_OUT_QUINT = [0.22, 1, 0.36, 1] as const;
const SLEEVE = { duration: 0.28, ease: EASE_OUT_QUINT };
const TILT_SPRING = { stiffness: 260, damping: 22, mass: 0.6 };

/** Parses a `YYYY-MM-DD` key as a local date. */
const parseDay = (day: string) => {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d);
};

/** Three-way switch under the card. */
const RangeSwitch: React.FC<{
  value: Range;
  onChange: (value: Range) => void;
}> = ({ value, onChange }) => {
  const { t } = useTranslation();
  const id = useId();
  return (
    <div
      role="tablist"
      aria-label={t("home.card.range")}
      className="flex rounded-[10px] bg-line/70 p-0.5"
    >
      {RANGES.map((range) => {
        const active = range === value;
        return (
          <button
            key={range}
            role="tab"
            aria-selected={active}
            onClick={() => onChange(range)}
            className={cn(
              "relative h-7 flex-1 cursor-pointer rounded-[8px] px-2 text-[12.5px] font-medium whitespace-nowrap transition-colors duration-150",
              active ? "text-text" : "text-ink-2 hover:text-text",
            )}
          >
            {active && (
              <motion.span
                layoutId={`card-range-${id}`}
                transition={{ type: "spring", stiffness: 520, damping: 40 }}
                className="absolute inset-0 rounded-[8px] bg-background shadow-1"
              />
            )}
            <span className="relative">{t(`home.card.${range}`)}</span>
          </button>
        );
      })}
    </div>
  );
};

const Figure: React.FC<{ value: React.ReactNode; unit: string }> = ({
  value,
  unit,
}) => (
  <div className="min-w-0">
    <p className="heed-display text-[24px] leading-7 tabular-nums">{value}</p>
    <p className="mt-0.5 truncate text-[10.5px] text-[#f6f4f0]/60">{unit}</p>
  </div>
);

/** What the card prints for one range. */
const CardFace: React.FC<{
  range: Range;
  stats: DictationStats | null;
  since: string | null;
}> = ({ range, stats, since }) => {
  const { t, i18n } = useTranslation();
  const compact = new Intl.NumberFormat(i18n.language, {
    notation: "compact",
    maximumFractionDigits: 1,
  });
  const plain = new Intl.NumberFormat(i18n.language, {
    maximumFractionDigits: 0,
  });
  const wpm = stats?.words_per_minute;

  return (
    <div className="flex h-full flex-col justify-between p-4">
      <div className="flex items-center justify-between">
        <HeedMark size={20} dot="rgb(255 128 102)" className="text-[#f6f4f0]" />
        <span className="text-[11px] font-medium text-[#f6f4f0]/70">
          {t(`home.card.${range}`)}
        </span>
      </div>

      <div className="grid grid-cols-[1.3fr_1fr_1fr] gap-2">
        <Figure
          value={compact.format(stats?.total_words ?? 0)}
          unit={t("home.card.words")}
        />
        <Figure
          value={
            wpm ? plain.format(wpm) : <span className="opacity-40">–</span>
          }
          unit={t("home.stats.wpm")}
        />
        <Figure
          value={plain.format(stats?.streak_days ?? 0)}
          unit={t("home.rail.streak")}
        />
      </div>

      <div className="flex items-baseline justify-between gap-2 text-[10.5px] text-[#f6f4f0]/55">
        <span className="truncate">
          {since && t("home.card.since", { date: since })}
        </span>
        <span
          title={t("home.card.serialTitle")}
          className="shrink-0 font-mono tracking-[0.08em] tabular-nums"
        >
          {t("home.card.serial", {
            id: String(stats?.dictations ?? 0).padStart(6, "0"),
          })}
        </span>
      </div>
    </div>
  );
};

/**
 * A holographic card with the user's dictation numbers. Switching the range
 * slides a sleeve over the card, swaps the numbers underneath, then draws the
 * sleeve back off the other side.
 */
export const HeedCard: React.FC<{
  allTime: DictationStats | null;
  onRangeChange?: (range: CardRange) => void;
}> = ({ allTime, onRangeChange }) => {
  const { i18n } = useTranslation();
  const reduce = useReducedMotion();
  const week = useDictationStats(RANGE_DAYS.week);
  const month = useDictationStats(RANGE_DAYS.month);
  const byRange: Record<Range, DictationStats | null> = {
    week,
    month,
    all: allTime,
  };

  const [selected, setSelected] = useState<Range>("week");
  const [shown, setShown] = useState<Range>("week");
  const shownRef = useRef<Range>("week");
  const pending = useRef<Range>("week");
  const busy = useRef(false);
  const [sleeve, animateSleeve] = useAnimate<HTMLDivElement>();

  const cardRef = useRef<HTMLDivElement>(null);
  const rotateX = useSpring(0, TILT_SPRING);
  const rotateY = useSpring(0, TILT_SPRING);

  const show = useCallback((range: Range) => {
    shownRef.current = range;
    setShown(range);
  }, []);

  // One sleeve pass at a time. Clicks during a pass only move the target, so
  // the card lands on the last choice without stacking animations.
  const run = useCallback(async () => {
    if (busy.current || !sleeve.current) return;
    busy.current = true;
    try {
      while (pending.current !== shownRef.current) {
        const from = RANGES.indexOf(shownRef.current);
        const to = RANGES.indexOf(pending.current);
        const rtl = i18n.dir() === "rtl" ? -1 : 1;
        const dir = (to > from ? 1 : -1) * rtl;
        await animateSleeve(
          sleeve.current,
          { x: [`${-dir * 101}%`, "0%"] },
          SLEEVE,
        );
        show(pending.current);
        await animateSleeve(sleeve.current, { x: `${dir * 101}%` }, SLEEVE);
      }
    } finally {
      busy.current = false;
    }
  }, [animateSleeve, i18n, show, sleeve]);

  const select = (range: Range) => {
    setSelected(range);
    onRangeChange?.(range);
    pending.current = range;
    if (reduce) show(range);
    else void run();
  };

  useEffect(() => {
    if (reduce) {
      rotateX.jump(0);
      rotateY.jump(0);
    }
  }, [reduce, rotateX, rotateY]);

  const onPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const card = cardRef.current;
    if (reduce || !card) return;
    const rect = card.getBoundingClientRect();
    const px = (e.clientX - rect.left) / rect.width;
    const py = (e.clientY - rect.top) / rect.height;
    card.style.setProperty("--px", px.toFixed(3));
    card.style.setProperty("--py", py.toFixed(3));
    card.dataset.hover = "";
    rotateY.set((px - 0.5) * 2 * MAX_TILT);
    rotateX.set((0.5 - py) * 2 * MAX_TILT);
  };

  const onPointerLeave = () => {
    delete cardRef.current?.dataset.hover;
    rotateX.set(0);
    rotateY.set(0);
  };

  const first = allTime?.first_day;
  const since = first
    ? new Intl.DateTimeFormat(i18n.language, {
        month: "short",
        year: "numeric",
      }).format(parseDay(first))
    : null;

  return (
    <div className="flex flex-col gap-3">
      <div className="[perspective:600px]">
        <motion.div
          ref={cardRef}
          onPointerMove={onPointerMove}
          onPointerLeave={onPointerLeave}
          style={{ rotateX, rotateY, transformStyle: "preserve-3d" }}
          className="heed-card relative aspect-[1.586] w-full rounded-[16px] bg-[#15141c] text-[#f6f4f0] shadow-2 dark:ring-1 dark:ring-white/10"
        >
          <div
            aria-hidden
            className="absolute inset-0 overflow-hidden rounded-[inherit]"
          >
            <div className="heed-card-glow absolute inset-0" />
            <div className="heed-card-iris absolute inset-0" />
            <div className="heed-card-foil absolute inset-0" />
            <div className="heed-hero-grain absolute inset-0" />
            <div className="heed-card-glare absolute inset-0" />
            <div className="absolute inset-0 rounded-[inherit] shadow-[inset_0_1px_0_rgb(255_255_255/0.12)]" />
          </div>

          <div
            aria-live="polite"
            className="absolute inset-0 [transform:translateZ(12px)]"
          >
            <CardFace range={shown} stats={byRange[shown]} since={since} />
          </div>

          <div
            aria-hidden
            className="pointer-events-none absolute inset-0 overflow-hidden rounded-[inherit] [transform:translateZ(14px)]"
          >
            <div
              ref={sleeve}
              style={{ transform: "translateX(101%)" }}
              className="absolute inset-0 bg-[#0e0d12] shadow-[inset_0_1px_0_rgb(255_255_255/0.14)]"
            >
              <div className="heed-hero-grain absolute inset-0 opacity-[0.06]" />
            </div>
          </div>
        </motion.div>
      </div>

      <RangeSwitch value={selected} onChange={select} />
    </div>
  );
};
