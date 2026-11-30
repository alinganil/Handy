import React, { useEffect, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { HeroCard, HeroEmphasis } from "../ui/HeroCard";
import { InkButton, PageHeader, UnderlineTabs } from "../ui/Surface";
import type { StylePreset, WritingStyle, WritingStyles } from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { cn } from "@/lib/utils/cn";

type Category = keyof WritingStyles;

const CATEGORIES: Category[] = ["personal", "work", "email", "other"];
const CARDS = ["formal", "casual", "very_casual"] as const;
const MAX_CUSTOM = 500;
const EASE = [0.22, 1, 0.36, 1] as const;

/** Translation key segment for a preset. */
const presetKey = (preset: StylePreset) =>
  preset === "very_casual" ? "veryCasual" : preset;

/**
 * The sample message as each preset would leave it. The translation is
 * written formally; the lighter styles are derived from it by rule so every
 * language gets matching samples.
 */
const render = (sample: string, preset: StylePreset, language: string) => {
  if (preset === "formal" || preset === "custom") return sample;
  const casual = sample
    .replace(/,(\s)/g, "$1")
    .replace(/[，、]/g, " ")
    .replace(/[.。।]\s*$/, "");
  if (preset === "casual") return casual;
  const lower = casual.toLocaleLowerCase(language);
  return language.startsWith("en")
    ? lower.replace(/\bi\b/g, "I").replace(/\bi'/g, "I'")
    : lower;
};

/** How dictation reads in each kind of app. */
export const StylePage: React.FC = () => {
  const { t, i18n } = useTranslation();
  const reduce = useReducedMotion();
  const { getSetting, updateSetting } = useSettings();
  const styles = getSetting("writing_styles");
  const appAware = getSetting("app_aware_style") ?? true;
  const [tab, setTab] = useState<Category>("personal");

  const current: WritingStyle = styles?.[tab] ?? {
    preset: "casual",
    custom: "",
  };
  const saved = current.custom ?? "";
  const [custom, setCustom] = useState(saved);
  // Follow the open tab, and changes from elsewhere.
  useEffect(() => setCustom(saved), [tab, saved]);

  const choose = (next: Partial<WritingStyle>) => {
    if (!styles) return;
    void updateSetting("writing_styles", {
      ...styles,
      [tab]: { ...current, ...next },
    });
  };

  const sample = t(`style.samples.${tab}`);
  const transition = reduce ? { duration: 0 } : { duration: 0.2, ease: EASE };
  const isCustom = current.preset === "custom";

  return (
    <div className="w-full">
      <PageHeader title={t("style.title")} />

      <HeroCard
        id="style"
        className="mb-5"
        title={
          <Trans
            i18nKey="style.hero.title"
            components={{ em: <HeroEmphasis /> }}
          />
        }
        body={t("style.hero.body")}
      />

      {!appAware && (
        <div className="mb-5 flex items-center gap-3 rounded-[14px] border border-line bg-wash/60 px-4 py-3 text-[13.5px]">
          <span className="min-w-0 flex-1 text-ink-2">{t("style.off")}</span>
          <InkButton
            onClick={() => void updateSetting("app_aware_style", true)}
            className="h-8 shrink-0 rounded-[9px] px-3 text-[13px]"
          >
            {t("style.turnOn")}
          </InkButton>
        </div>
      )}

      <UnderlineTabs<Category>
        items={CATEGORIES.map((value) => ({
          value,
          label: t(`style.tabs.${value}`),
        }))}
        value={tab}
        onChange={setTab}
      />

      <p className="mb-4 text-[13px] text-ink-2">{t(`style.apps.${tab}`)}</p>

      <div
        role="radiogroup"
        aria-label={t(`style.tabs.${tab}`)}
        className="flex flex-col gap-3"
      >
        <div className="grid grid-cols-3 gap-3">
          {CARDS.map((preset) => {
            const selected = current.preset === preset;
            return (
              <button
                key={preset}
                type="button"
                role="radio"
                aria-checked={selected}
                onClick={() => choose({ preset })}
                className={cn(
                  "flex cursor-pointer flex-col rounded-[16px] border bg-background p-4 text-start transition-[border-color,box-shadow] duration-150",
                  selected
                    ? "border-transparent ring-2 ring-text"
                    : "border-line hover:border-line-strong",
                )}
              >
                <span className="heed-display text-[19px] leading-6">
                  {t(`style.presets.${presetKey(preset)}.title`)}
                </span>
                <span className="mt-0.5 text-[12.5px] text-ink-2">
                  {t(`style.presets.${presetKey(preset)}.hint`)}
                </span>
                <span className="mt-4 rounded-[12px] rounded-ss-[4px] bg-wash px-3 py-2.5 text-[13px] leading-5">
                  {render(sample, preset, i18n.language)}
                </span>
              </button>
            );
          })}
        </div>

        <div
          className={cn(
            "rounded-[16px] border bg-background transition-[border-color,box-shadow] duration-150",
            isCustom
              ? "border-transparent ring-2 ring-text"
              : "border-line hover:border-line-strong",
          )}
        >
          <button
            type="button"
            role="radio"
            aria-checked={isCustom}
            onClick={() => choose({ preset: "custom" })}
            className="flex w-full cursor-pointer items-baseline gap-3 p-4 text-start"
          >
            <span className="heed-display text-[19px] leading-6">
              {t("style.presets.custom.title")}
            </span>
            <span className="text-[12.5px] text-ink-2">
              {t("style.presets.custom.hint")}
            </span>
          </button>
          <AnimatePresence initial={false}>
            {isCustom && (
              <motion.div
                initial={{ height: 0, opacity: 0 }}
                animate={{ height: "auto", opacity: 1 }}
                exit={{ height: 0, opacity: 0 }}
                transition={transition}
                className="overflow-hidden"
              >
                <div className="px-4 pb-4">
                  <textarea
                    autoFocus={!saved}
                    value={custom}
                    onChange={(e) => setCustom(e.target.value)}
                    onBlur={() => custom !== saved && choose({ custom })}
                    maxLength={MAX_CUSTOM}
                    rows={3}
                    placeholder={t("style.customPlaceholder")}
                    aria-label={t("style.presets.custom.title")}
                    className="w-full resize-none rounded-[10px] border border-line bg-wash/40 px-3 py-2 text-[14px] leading-5 placeholder:text-ink-3 focus:border-line-strong focus:outline-none"
                  />
                  {!custom.trim() && (
                    <p className="mt-1.5 text-[12.5px] text-ink-2">
                      {t("style.customEmpty")}
                    </p>
                  )}
                </div>
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      </div>

      <p className="mt-5 max-w-[64ch] text-[12.5px] text-ink-2">
        {t("style.withoutCleanup")}
      </p>
    </div>
  );
};
