import React from "react";
import { useTranslation } from "react-i18next";
import { motion, useReducedMotion } from "motion/react";
import {
  AudioLines,
  Mail,
  MessageSquare,
  NotebookPen,
  SquareTerminal,
  type LucideIcon,
} from "lucide-react";
import {
  ChoiceMark,
  OnboardingShell,
  ScreenHeader,
  StepButton,
  choiceCard,
} from "../OnboardingShell";

export const GOALS: { id: string; icon: LucideIcon }[] = [
  { id: "email", icon: Mail },
  { id: "chat", icon: MessageSquare },
  { id: "notes", icon: NotebookPen },
  { id: "code", icon: SquareTerminal },
  { id: "meetings", icon: AudioLines },
];

/** What they'll use Heed for, so it can open in the right place. */
export const Goals: React.FC<{
  progress: { index: number; count: number };
  selected: string[];
  onChange: (goals: string[]) => void;
  onBack: () => void;
  onContinue: () => void;
}> = ({ progress, selected, onChange, onBack, onContinue }) => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const toggle = (id: string) =>
    onChange(
      selected.includes(id)
        ? selected.filter((g) => g !== id)
        : [...selected, id],
    );

  return (
    <OnboardingShell
      progress={progress}
      onBack={onBack}
      hint={selected.length === 0 ? t("onboarding.goals.hint") : undefined}
      primary={
        <StepButton quiet={!selected.length} onClick={onContinue}>
          {selected.length
            ? t("onboarding.shell.continue")
            : t("onboarding.goals.skip")}
        </StepButton>
      }
    >
      <div className="flex h-full flex-col items-center px-gutter pt-[18px] text-center">
        <ScreenHeader
          title={t("onboarding.goals.title")}
          sub={t("onboarding.goals.subtitle")}
        />
        <div
          role="group"
          aria-label={t("onboarding.goals.title")}
          className="mt-lead-max grid w-full max-w-[480px] grid-cols-1 gap-[8px] text-start"
        >
          {GOALS.map(({ id, icon: Icon }, i) => {
            const on = selected.includes(id);
            return (
              <motion.button
                key={id}
                type="button"
                role="checkbox"
                aria-checked={on}
                onClick={() => toggle(id)}
                initial={reduce ? false : { opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{
                  duration: 0.3,
                  ease: [0.22, 1, 0.36, 1],
                  delay: 0.05 + i * 0.04,
                }}
                whileTap={reduce ? undefined : { scale: 0.99 }}
                className={`flex h-[54px] cursor-pointer items-center gap-[14px] px-[16px] text-start focus:outline-none focus-visible:ring-2 focus-visible:ring-logo-primary ${choiceCard(on)}`}
              >
                <span className="grid size-[30px] shrink-0 place-items-center rounded-[9px] bg-wash text-ink-2">
                  <Icon size={16} strokeWidth={1.75} />
                </span>
                <span className="flex-1 text-[14px] font-medium">
                  {t(`onboarding.goals.options.${id}`)}
                </span>
                <ChoiceMark on={on} />
              </motion.button>
            );
          })}
        </div>
      </div>
    </OnboardingShell>
  );
};
