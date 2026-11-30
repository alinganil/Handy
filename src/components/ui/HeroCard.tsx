import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence, motion } from "motion/react";
import { X } from "lucide-react";
import { cn } from "@/lib/utils/cn";
import { AnnotatedText } from "./annotated-text";
import { HeroGlow } from "./HeroGlow";

const dismissKey = (id: string) => `heed.hero.${id}.dismissed`;

export interface HeroCardProps {
  /** Remembers a dismissal under this id. Omit for a card that can't close. */
  id?: string;
  /** Headline in the display face. Wrap one word in `<em>` to lean on it. */
  title: React.ReactNode;
  body?: React.ReactNode;
  /** Buttons or chips under the copy; see `HeroCard.Action`. */
  children?: React.ReactNode;
  /** Something to show on the card's right side, like a product glimpse. */
  aside?: React.ReactNode;
  className?: string;
}

/**
 * The dark, glowing card that opens a page: what the page is for, in one
 * sentence, and the first thing to do on it.
 */
const HeroCardBase: React.FC<HeroCardProps> = ({
  id,
  title,
  body,
  children,
  aside,
  className,
}) => {
  const { t } = useTranslation();
  const [open, setOpen] = useState(
    () => !id || localStorage.getItem(dismissKey(id)) !== "1",
  );

  const dismiss = () => {
    if (id) localStorage.setItem(dismissKey(id), "1");
    setOpen(false);
  };

  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.section
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, height: 0, marginTop: 0, marginBottom: 0 }}
          transition={{ duration: 0.28, ease: [0.22, 1, 0.36, 1] }}
          className={cn(
            "heed-hero relative isolate flex overflow-hidden rounded-[20px] bg-[#15141c] text-[#f6f4f0] shadow-2",
            className,
          )}
        >
          <HeroGlow />

          <div className="relative min-w-0 flex-1 px-7 py-6">
            <h2 className="heed-display heed-hero-title text-[30px] leading-[1.1] text-balance">
              {title}
            </h2>
            {body && (
              <p className="mt-2 max-w-[46ch] text-[13.5px] leading-5 text-[#f6f4f0]/75">
                {body}
              </p>
            )}
            {children && (
              <div className="mt-5 flex flex-wrap items-center gap-2">
                {children}
              </div>
            )}
          </div>

          {aside && (
            <div className="relative hidden shrink-0 items-end pe-6 pt-6 sm:flex">
              {aside}
            </div>
          )}

          {id && (
            <button
              onClick={dismiss}
              title={t("common.dismiss")}
              aria-label={t("common.dismiss")}
              className="absolute end-3 top-3 grid size-7 cursor-pointer place-items-center rounded-full text-[#f6f4f0]/60 transition-colors hover:bg-white/10 hover:text-[#f6f4f0]"
            >
              <X size={15} strokeWidth={1.75} />
            </button>
          )}
        </motion.section>
      )}
    </AnimatePresence>
  );
};

/** A light pill button sitting on the dark card. */
const HeroAction: React.FC<
  React.ButtonHTMLAttributes<HTMLButtonElement> & { quiet?: boolean }
> = ({ className, quiet, ...props }) => (
  <button
    {...props}
    className={cn(
      "h-9 cursor-pointer rounded-[11px] px-4 text-[13.5px] font-medium transition-[background-color,scale] duration-150 active:scale-[0.98]",
      quiet
        ? "text-[#f6f4f0]/85 hover:bg-white/10 hover:text-[#f6f4f0]"
        : "bg-[#f6f4f0] text-[#15141c] hover:bg-white",
      className,
    )}
  />
);

/** A frosted chip, for examples like words or phrases. Pass `onClick` and it
 * becomes a button. */
const HeroChip: React.FC<{
  children: React.ReactNode;
  onClick?: () => void;
  title?: string;
}> = ({ children, onClick, title }) => {
  const look =
    "inline-flex h-9 items-center rounded-[11px] bg-white/14 px-3.5 text-[13.5px] text-[#f6f4f0] ring-1 ring-white/10 backdrop-blur-sm ring-inset";
  if (!onClick) return <span className={look}>{children}</span>;
  return (
    <button
      type="button"
      onClick={onClick}
      title={title}
      className={cn(
        look,
        "cursor-pointer transition-[background-color,scale] duration-150 hover:bg-white/22 focus-visible:ring-2 focus-visible:ring-white/60 focus-visible:outline-none active:scale-[0.98]",
      )}
    >
      {children}
    </button>
  );
};

/**
 * The one word a hero headline leans on: italic, with a hand-drawn amber
 * underline that draws in once the card is on screen. Use it as the `em`
 * component of a `<Trans>` title.
 */
export const HeroEmphasis: React.FC<{ children?: React.ReactNode }> = ({
  children,
}) => (
  <AnnotatedText
    variant="underline"
    color="text-[rgb(242_196_109)]"
    delay={0.35}
    duration={0.55}
  >
    <em>{children}</em>
  </AnnotatedText>
);

export const HeroCard = Object.assign(HeroCardBase, {
  Action: HeroAction,
  Chip: HeroChip,
});
