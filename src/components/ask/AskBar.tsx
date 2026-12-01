import React, { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { onOpenAskBar } from "@/lib/navigation";
import { cn } from "@/lib/utils/cn";
import { useActiveMeeting } from "../meetings/useMeetings";
import { AskPanel } from "./AskPanel";

type Scope = "all" | "current";

/**
 * ⌘J: Ask Heed from anywhere in the main window. It asks about every meeting
 * unless one is going on, when it can ask about just that one. (⌘K stays the
 * go-to palette.)
 */
export const AskBar: React.FC = () => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const active = useActiveMeeting();
  const [open, setOpen] = useState(false);
  const [scope, setScope] = useState<Scope>("all");
  const [initial, setInitial] = useState<string | undefined>(undefined);
  const activeRef = useRef(active);
  activeRef.current = active;
  const openRef = useRef(open);
  openRef.current = open;

  useEffect(() => {
    // Opening during a meeting starts on it.
    const show = (question?: string) => {
      setInitial(question);
      setScope(activeRef.current ? "current" : "all");
      setOpen(true);
    };
    const onKey = (e: KeyboardEvent) => {
      if (
        (e.metaKey || e.ctrlKey) &&
        !e.shiftKey &&
        !e.altKey &&
        e.key.toLowerCase() === "j"
      ) {
        e.preventDefault();
        if (openRef.current) setOpen(false);
        else show();
      }
    };
    window.addEventListener("keydown", onKey);
    const stop = onOpenAskBar(show);
    return () => {
      window.removeEventListener("keydown", onKey);
      stop();
    };
  }, []);

  // The meeting ending leaves its scope.
  useEffect(() => {
    if (!active) setScope("all");
  }, [active]);

  const meetingId = scope === "current" && active ? active.id : null;
  const close = () => setOpen(false);

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          className="fixed inset-0 z-[70] flex justify-center bg-black/25 pt-[10vh]"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.12 }}
          onMouseDown={(e) => e.target === e.currentTarget && close()}
        >
          <motion.div
            role="dialog"
            aria-modal="true"
            aria-label={t("ask.title")}
            initial={reduce ? false : { opacity: 0, scale: 0.98, y: -4 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={reduce ? { opacity: 0 } : { opacity: 0, scale: 0.98 }}
            transition={{ duration: 0.14, ease: [0.2, 0, 0, 1] }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                close();
              }
            }}
            className="flex h-[min(560px,80vh)] w-[620px] max-w-[calc(100vw-48px)] flex-col overflow-hidden rounded-xl bg-[color-mix(in_srgb,var(--color-background),white_5%)] shadow-3"
          >
            <div className="flex h-12 shrink-0 items-center gap-3 border-b border-line px-4">
              <span className="heed-display text-[17px] leading-none">
                {t("ask.title")}
              </span>
              {active && (
                <div
                  role="radiogroup"
                  aria-label={t("ask.scope.label")}
                  className="ms-2 flex rounded-[9px] bg-wash p-0.5"
                >
                  {(["all", "current"] as const).map((value) => (
                    <button
                      key={value}
                      type="button"
                      role="radio"
                      aria-checked={scope === value}
                      onClick={() => setScope(value)}
                      className={cn(
                        "h-6 cursor-pointer rounded-[7px] px-2.5 text-[12px] font-medium transition-colors duration-100",
                        scope === value
                          ? "bg-background text-text shadow-1"
                          : "text-ink-2 hover:text-text",
                      )}
                    >
                      {value === "all"
                        ? t("ask.scope.all")
                        : t("ask.scope.live")}
                    </button>
                  ))}
                </div>
              )}
              <kbd className="ms-auto rounded-[4px] border border-line px-1.5 text-[11px] text-ink-3">
                {t("command.esc")}
              </kbd>
            </div>
            <AskPanel
              key={meetingId ?? "all"}
              meetingId={meetingId}
              initialQuestion={initial}
              onLeave={close}
              autoFocus
              className="flex-1"
            />
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
};
