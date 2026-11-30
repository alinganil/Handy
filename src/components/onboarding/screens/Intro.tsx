import React from "react";
import { Trans, useTranslation } from "react-i18next";
import { motion, useReducedMotion } from "motion/react";
import { ArrowRight } from "lucide-react";
import { HeroCard, HeroEmphasis } from "../../ui/HeroCard";
import { HeedMark } from "../../icons/HeedMark";
import { OnboardingShell } from "../OnboardingShell";

const EASE = [0.22, 1, 0.36, 1] as const;
const BARS = [0.35, 0.6, 0.9, 0.55, 1, 0.7, 0.4, 0.8, 0.5];

/** A quiet level meter: the overlay's bars, idling like someone talking. */
const Listening: React.FC = () => {
  const reduce = useReducedMotion();
  return (
    <div className="flex h-[22px] items-center gap-[3px]" aria-hidden>
      {BARS.map((peak, i) => (
        <motion.span
          key={i}
          className="w-[3px] rounded-full bg-[#f6f4f0]/45"
          initial={{ height: 3 }}
          animate={
            reduce
              ? { height: 3 + peak * 8 }
              : { height: [3, 3 + peak * 19, 4, 3 + peak * 12, 3] }
          }
          transition={
            reduce
              ? { duration: 0 }
              : {
                  duration: 1.8,
                  repeat: Infinity,
                  delay: 0.6 + i * 0.07,
                  ease: "easeInOut",
                }
          }
        />
      ))}
    </div>
  );
};

/** First screen: who we are, and that setup is quick and private. */
export const Intro: React.FC<{ onContinue: () => void }> = ({ onContinue }) => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();

  return (
    <OnboardingShell
      stage
      primary={
        <HeroCard.Action
          onClick={onContinue}
          autoFocus
          className="inline-flex h-10 items-center gap-2 px-5 text-[14px] focus-visible:ring-2 focus-visible:ring-white/35 focus-visible:outline-none"
        >
          {t("onboarding.intro.start")}
          <ArrowRight size={15} strokeWidth={2} className="rtl:-scale-x-100" />
        </HeroCard.Action>
      }
    >
      <div className="flex h-full flex-col items-center justify-center px-gutter pb-[24px] text-center">
        <motion.div
          initial={reduce ? false : { opacity: 0, scale: 0.92, y: 6 }}
          animate={{ opacity: 1, scale: 1, y: 0 }}
          transition={{ duration: 0.5, ease: EASE }}
          className="grid size-[64px] place-items-center rounded-[18px] bg-white/10 text-[#f6f4f0] ring-1 ring-white/15 backdrop-blur-sm ring-inset"
        >
          <HeedMark size={40} dot="rgb(242 196 109)" />
        </motion.div>

        <motion.h1
          initial={reduce ? false : { opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.45, ease: EASE, delay: 0.12 }}
          className="heed-display heed-hero-title mt-[28px] mb-0 text-[52px] leading-[1.05] text-balance"
        >
          <Trans
            i18nKey="onboarding.intro.title"
            components={{ em: <HeroEmphasis /> }}
          />
        </motion.h1>
        <motion.p
          initial={reduce ? false : { opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={{ duration: 0.4, delay: 0.24 }}
          className="mt-[14px] mb-0 max-w-[400px] text-body text-[#f6f4f0]/75"
        >
          {t("onboarding.intro.subtitle")}
        </motion.p>

        <div className="mt-[36px]">
          <Listening />
        </div>
      </div>
    </OnboardingShell>
  );
};
