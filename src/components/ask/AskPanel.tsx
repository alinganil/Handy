import React, { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import {
  ArrowUp,
  Globe,
  Laptop,
  RotateCcw,
  Sparkles,
  Square,
} from "lucide-react";
import { commands, type AskCitation, type AskProvider } from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { navigateTo, openMeetingAt } from "@/lib/navigation";
import { cn } from "@/lib/utils/cn";
import { AnnotatedText } from "@/components/ui/annotated-text";
import { InkButton, IconButton } from "@/components/ui/Surface";
import { useActiveMeeting } from "../meetings/useMeetings";
import { EASE_GLIDE } from "../meetings/parts";
import { useAsk, useAskProvider, type AskExchange } from "./useAsk";

/** `[1]`, `[1, 3]`, `[2-4]`, `[1 and 2]`: how the model cites excerpts. */
const CITATION = /\[\s*(\d{1,3}(?:\s*(?:[,;]|[-–]|,?\s*and)\s*\d{1,3})*)\s*\]/g;

/** The numbers inside one citation, ranges spelled out. */
const citedNumbers = (inner: string) => {
  const out: number[] = [];
  const tokens = inner.match(/\d+|[-–]/g) ?? [];
  for (let i = 0; i < tokens.length; i++) {
    if ((tokens[i] === "-" || tokens[i] === "–") && out.length) {
      const from = out[out.length - 1];
      const to = Number(tokens[i + 1]);
      for (let n = from + 1; n <= Math.min(to, from + 20); n++) out.push(n);
      i++;
    } else if (/\d/.test(tokens[i])) {
      out.push(Number(tokens[i]));
    }
  }
  return out;
};

/** `75` → `1:15`; past an hour, `1:02:05`. */
export const clock = (secs: number) => {
  const total = Math.max(0, Math.round(secs));
  const h = Math.floor(total / 3600);
  const m = Math.floor(total / 60) % 60;
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
};

const useCitationLabel = () => {
  const { t, i18n } = useTranslation();
  return (c: AskCitation) => {
    const title = c.title || t("meetings.untitled");
    const day = new Intl.DateTimeFormat(i18n.language, {
      month: "short",
      day: "numeric",
    }).format(new Date(c.started_at * 1000));
    const time = c.start_secs !== null ? clock(c.start_secs) : null;
    return { title, day, time };
  };
};

/** A citation as a small numbered chip that opens the meeting there. */
const CitationChip: React.FC<{
  n: number;
  citation?: AskCitation;
  onOpen: (c: AskCitation) => void;
}> = ({ n, citation, onOpen }) => {
  const { t } = useTranslation();
  const label = useCitationLabel();
  if (!citation) {
    return (
      <span className="mx-px inline-grid h-[17px] min-w-[17px] place-items-center rounded-[5px] bg-wash px-1 align-[1px] text-[10.5px] font-semibold text-ink-3 tabular-nums">
        {n}
      </span>
    );
  }
  const { title, time } = label(citation);
  const name = time
    ? t("ask.jump", { title, time })
    : t("ask.jumpNoTime", { title });
  return (
    <button
      type="button"
      onClick={() => onOpen(citation)}
      title={name}
      aria-label={name}
      className="mx-px inline-grid h-[17px] min-w-[17px] cursor-pointer place-items-center rounded-[5px] bg-accent-wash px-1 align-[1px] text-[10.5px] font-semibold text-logo-primary tabular-nums transition-colors duration-100 hover:bg-logo-primary hover:text-on-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-logo-primary"
    >
      {n}
    </button>
  );
};

/** One line of an answer: plain text, `**bold**`, and citation chips. */
const Inline: React.FC<{
  text: string;
  citations: Map<number, AskCitation>;
  onOpen: (c: AskCitation) => void;
}> = ({ text, citations, onOpen }) => {
  const parts: React.ReactNode[] = [];
  let last = 0;
  let key = 0;
  const pushText = (s: string) => {
    s.split(/(\*\*[^*]+\*\*)/g).forEach((piece) => {
      if (!piece) return;
      parts.push(
        piece.startsWith("**") && piece.endsWith("**") ? (
          <strong key={key++} className="font-semibold">
            {piece.slice(2, -2)}
          </strong>
        ) : (
          <React.Fragment key={key++}>{piece}</React.Fragment>
        ),
      );
    });
  };
  for (const match of text.matchAll(CITATION)) {
    pushText(text.slice(last, match.index));
    for (const n of citedNumbers(match[1])) {
      parts.push(
        <CitationChip
          key={key++}
          n={n}
          citation={citations.get(n)}
          onOpen={onOpen}
        />,
      );
    }
    last = (match.index ?? 0) + match[0].length;
  }
  pushText(text.slice(last));
  return <>{parts}</>;
};

/** An answer, with its paragraphs and bullet lists kept. */
const AnswerText: React.FC<{
  text: string;
  citations: AskCitation[];
  streaming: boolean;
  onOpen: (c: AskCitation) => void;
}> = ({ text, citations, streaming, onOpen }) => {
  const byIndex = useMemo(
    () => new Map(citations.map((c) => [c.index, c])),
    [citations],
  );
  // Runs of bullet lines become lists; everything else, paragraphs.
  const bullet = /^\s*(?:[-*•]|\d+[.)])\s+/;
  const runs: { list: boolean; lines: string[] }[] = [];
  for (const line of text.split("\n")) {
    if (!line.trim()) {
      runs.push({ list: false, lines: [] });
      continue;
    }
    const list = bullet.test(line);
    const last = runs[runs.length - 1];
    if (last && last.list === list && (list || last.lines.length > 0))
      last.lines.push(list ? line.replace(bullet, "") : line);
    else runs.push({ list, lines: [list ? line.replace(bullet, "") : line] });
  }
  const blocks = runs.filter((run) => run.lines.length > 0);
  const caret = streaming ? (
    <span
      aria-hidden="true"
      className="ms-0.5 inline-block h-[14px] w-[2px] translate-y-[2px] rounded-full bg-logo-primary motion-safe:animate-pulse"
    />
  ) : null;
  return (
    <div className="space-y-2 text-[14px] leading-6 text-text select-text">
      {blocks.map((block, i) => {
        const end = i === blocks.length - 1 ? caret : null;
        if (block.list) {
          return (
            <ul key={i} className="space-y-1 ps-4">
              {block.lines.map((line, j) => (
                <li key={j} className="list-disc marker:text-ink-3">
                  <Inline text={line} citations={byIndex} onOpen={onOpen} />
                  {j === block.lines.length - 1 && end}
                </li>
              ))}
            </ul>
          );
        }
        return (
          <p key={i} className="whitespace-pre-wrap">
            <Inline
              text={block.lines.join("\n")}
              citations={byIndex}
              onOpen={onOpen}
            />
            {end}
          </p>
        );
      })}
      {blocks.length === 0 && caret}
    </div>
  );
};

/** Which AI answers, and whether the meetings leave this computer. */
export const ProviderBadge: React.FC<{ provider: AskProvider }> = ({
  provider,
}) => {
  const { t } = useTranslation();
  const Icon = provider.on_device ? Laptop : Globe;
  const text = provider.on_device
    ? t("ask.provider.onDevice")
    : t("ask.provider.cloud", { name: provider.label });
  return (
    <span
      title={
        provider.model
          ? `${provider.label} · ${provider.model}`
          : provider.label
      }
      className={cn(
        "inline-flex h-6 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-[12px] font-medium",
        provider.on_device
          ? "bg-moss-wash text-moss"
          : "bg-accent-wash text-logo-primary",
      )}
    >
      <Icon size={12} strokeWidth={2} aria-hidden="true" />
      {text}
    </span>
  );
};

const Sources: React.FC<{
  citations: AskCitation[];
  onOpen: (c: AskCitation) => void;
}> = ({ citations, onOpen }) => {
  const { t } = useTranslation();
  const label = useCitationLabel();
  if (citations.length === 0) return null;
  return (
    <div className="mt-3 flex flex-wrap gap-1.5">
      <span className="sr-only">{t("ask.sources")}</span>
      {citations.map((c) => {
        const { title, day, time } = label(c);
        return (
          <button
            key={c.index}
            type="button"
            onClick={() => onOpen(c)}
            title={c.snippet}
            className="group inline-flex h-7 max-w-full cursor-pointer items-center gap-1.5 rounded-[8px] border border-line bg-background ps-1 pe-2.5 text-[12px] text-ink-2 transition-colors duration-100 hover:border-line-strong hover:text-text"
          >
            <span className="grid h-5 min-w-5 place-items-center rounded-[5px] bg-accent-wash px-1 text-[10.5px] font-semibold text-logo-primary tabular-nums">
              {c.index}
            </span>
            <span className="min-w-0 truncate font-medium text-text">
              {title}
            </span>
            <span className="shrink-0 tabular-nums text-ink-3">
              {time ? `${day} · ${time}` : day}
            </span>
          </button>
        );
      })}
    </div>
  );
};

const ExchangeView: React.FC<{
  exchange: AskExchange;
  live: boolean;
  onOpen: (c: AskCitation) => void;
  onSetup: () => void;
}> = ({ exchange, live, onOpen, onSetup }) => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const { status, answer, error } = exchange;
  const waiting = status === "asking" && answer === "";

  const errorText = () => {
    if (error === "apple_unavailable" || error === "timed_out")
      return t(`ask.errors.${error}`);
    return t("ask.errors.failed");
  };

  return (
    <motion.div
      initial={reduce ? false : { opacity: 0, y: 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.24, ease: EASE_GLIDE }}
      className="space-y-2.5"
    >
      <div className="flex justify-end">
        <p className="max-w-[85%] rounded-[14px] rounded-ee-[5px] bg-wash px-3.5 py-2 text-[14px] leading-6 text-text select-text">
          {exchange.question}
        </p>
      </div>
      <div className="pe-6">
        {waiting && (
          <p className="flex items-center gap-2 text-[13px] text-ink-2">
            <Sparkles
              size={14}
              strokeWidth={1.75}
              className="text-logo-primary motion-safe:animate-pulse"
              aria-hidden="true"
            />
            {t("ask.thinking")}
          </p>
        )}
        {answer !== "" && (
          <AnswerText
            text={answer}
            citations={exchange.citations}
            streaming={status === "asking"}
            onOpen={onOpen}
          />
        )}
        {status === "done" && !exchange.found && (
          <p className="text-[14px] leading-6 text-ink-2">
            {live ? t("ask.notFoundLive") : t("ask.notFound")}
          </p>
        )}
        {status === "done" && (
          <Sources citations={exchange.citations} onOpen={onOpen} />
        )}
        {status === "cancelled" && (
          <p className="mt-1 text-[12.5px] text-ink-3">{t("ask.cancelled")}</p>
        )}
        {status === "error" &&
          (error === "no_provider" ? (
            <SetupCard onSetup={onSetup} />
          ) : (
            <div className="space-y-0.5" role="alert">
              <p className="text-[13.5px] text-error">{errorText()}</p>
              {error &&
                ![
                  "apple_unavailable",
                  "timed_out",
                  "consent_required",
                ].includes(error) && (
                  <p className="text-xs break-words text-ink-2">{error}</p>
                )}
            </div>
          ))}
      </div>
    </motion.div>
  );
};

const SetupCard: React.FC<{ onSetup: () => void }> = ({ onSetup }) => {
  const { t } = useTranslation();
  return (
    <div className="rounded-[14px] border border-line bg-wash/60 p-4">
      <p className="text-[14px] font-medium text-text">
        {t("ask.setup.title")}
      </p>
      <p className="mt-1 max-w-[52ch] text-[13px] leading-5 text-ink-2">
        {t("ask.setup.description")}
      </p>
      <InkButton onClick={onSetup} className="mt-3 h-8 px-3.5 text-[13px]">
        {t("ask.setup.action")}
      </InkButton>
    </div>
  );
};

/** Asked once per cloud provider, before the first excerpts go to it. */
const ConsentCard: React.FC<{
  provider: AskProvider;
  onConfirm: () => void;
  onCancel: () => void;
}> = ({ provider, onConfirm, onCancel }) => {
  const { t } = useTranslation();
  return (
    <div
      role="alertdialog"
      aria-labelledby="ask-consent-title"
      className="rounded-[14px] border border-line bg-background p-4 shadow-1"
    >
      <div className="flex gap-3">
        <Globe
          className="mt-0.5 size-4 shrink-0 text-ink-3"
          aria-hidden="true"
        />
        <div className="space-y-1.5">
          <p id="ask-consent-title" className="text-[14px] font-medium">
            {t("ask.consent.title", { provider: provider.label })}
          </p>
          <p className="text-[13px] leading-5 text-ink-2">
            {t("ask.consent.body", { provider: provider.label })}
          </p>
          <p className="text-[13px] leading-5 text-ink-2">
            {t("ask.consent.local")}
          </p>
        </div>
      </div>
      <div className="mt-3 flex justify-end gap-2">
        <InkButton quiet onClick={onCancel} className="h-8 px-3.5 text-[13px]">
          {t("ask.consent.cancel")}
        </InkButton>
        <InkButton
          autoFocus
          onClick={onConfirm}
          className="h-8 px-3.5 text-[13px]"
        >
          {t("ask.consent.confirm", { provider: provider.label })}
        </InkButton>
      </div>
    </div>
  );
};

export interface AskPanelProps {
  /** Ask about this meeting only; all meetings when unset. */
  meetingId?: number | null;
  /** Called when a citation or the setup link leaves the panel. */
  onLeave?: () => void;
  /** A question to put in the box when the panel opens. */
  initialQuestion?: string;
  autoFocus?: boolean;
  className?: string;
}

/**
 * Ask Heed: a conversation about one meeting or all of them. Answers stream
 * in from the user's AI cleanup provider, with numbered citations that open
 * the meeting where it was said.
 */
export const AskPanel: React.FC<AskPanelProps> = ({
  meetingId = null,
  onLeave,
  initialQuestion,
  autoFocus,
  className,
}) => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const { settings } = useSettings();
  const active = useActiveMeeting();
  const live = meetingId !== null && active?.id === meetingId;
  const { status: providerStatus, refresh } = useAskProvider();
  const { exchanges, asking, ask, cancel, reset } = useAsk(meetingId);
  const [draft, setDraft] = useState(initialQuestion ?? "");
  const [pending, setPending] = useState<string | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const provider = providerStatus?.provider ?? null;

  useEffect(() => {
    if (initialQuestion !== undefined) setDraft(initialQuestion);
  }, [initialQuestion]);

  useEffect(() => {
    if (!autoFocus) return;
    const id = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(id);
  }, [autoFocus]);

  const lastAnswer = exchanges[exchanges.length - 1]?.answer;
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTo({ top: el.scrollHeight, behavior: reduce ? "auto" : "smooth" });
  }, [exchanges.length, lastAnswer, reduce]);

  // The provider settings changed since the badge was read.
  const lastError = exchanges[exchanges.length - 1]?.error;
  useEffect(() => {
    if (lastError === "consent_required" || lastError === "no_provider")
      refresh();
  }, [lastError, refresh]);

  const openCitation = (c: AskCitation) => {
    openMeetingAt({
      meetingId: c.meeting_id,
      startSecs: c.start_secs,
      snippet: c.snippet,
    });
    onLeave?.();
  };

  const openSetup = () => {
    navigateTo(settings?.post_process_enabled ? "postprocessing" : "advanced");
    onLeave?.();
  };

  const submit = (question: string) => {
    const text = question.trim();
    if (!text || asking) return;
    if (provider && !provider.on_device && !providerStatus?.consented) {
      setPending(text);
      return;
    }
    setDraft("");
    ask(text);
  };

  const confirmConsent = async () => {
    if (!provider || pending === null) return;
    await commands.consentAskProvider(provider.id);
    await refresh();
    const question = pending;
    setPending(null);
    setDraft("");
    ask(question);
  };

  const suggestions = live
    ? ["lastTenMinutes", "decided", "actionItems"]
    : meetingId !== null
      ? ["decided", "actionItems", "summary"]
      : ["lastWeek", "actionItems", "yesterday"];

  const empty = exchanges.length === 0;
  const notSetUp = providerStatus !== null && provider === null;

  return (
    <section
      aria-label={t("ask.title")}
      className={cn("flex min-h-0 flex-col", className)}
    >
      <header className="flex h-11 shrink-0 items-center gap-2 px-4">
        {live && (
          <span
            className="size-1.5 shrink-0 rounded-full bg-rec motion-safe:animate-breathe"
            aria-hidden="true"
          />
        )}
        <span className="text-[13px] font-medium text-ink-2">
          {meetingId === null
            ? t("ask.scope.all")
            : live
              ? t("ask.scope.live")
              : t("ask.scope.current")}
        </span>
        <div className="ms-auto flex items-center gap-1">
          {provider && <ProviderBadge provider={provider} />}
          {!empty && (
            <IconButton
              onClick={reset}
              title={t("ask.newChat")}
              aria-label={t("ask.newChat")}
              className="size-7"
            >
              <RotateCcw size={14} strokeWidth={1.75} />
            </IconButton>
          )}
        </div>
      </header>

      <div
        ref={scrollRef}
        className="min-h-0 flex-1 overflow-y-auto px-4 pb-2"
        aria-live="polite"
      >
        {empty ? (
          <div className="flex h-full min-h-[180px] flex-col justify-end gap-4 pb-2">
            <div>
              <h2 className="heed-display text-[24px] leading-8">
                <AnnotatedText
                  variant="underline"
                  color="text-[var(--meter-amber)]"
                  delay={0.2}
                  duration={0.5}
                >
                  {live || meetingId !== null
                    ? t("ask.headingMeeting")
                    : t("ask.heading")}
                </AnnotatedText>
              </h2>
              <p className="mt-1.5 max-w-[52ch] text-[13.5px] leading-5 text-ink-2">
                {t("ask.description")}
              </p>
            </div>
            {notSetUp ? (
              <SetupCard onSetup={openSetup} />
            ) : (
              <div className="flex flex-wrap gap-1.5">
                {suggestions.map((key) => (
                  <button
                    key={key}
                    type="button"
                    onClick={() => submit(t(`ask.suggestions.${key}`))}
                    disabled={providerStatus === null}
                    className="h-8 cursor-pointer rounded-full border border-line bg-background px-3.5 text-[13px] text-ink-2 transition-colors duration-100 hover:border-line-strong hover:text-text disabled:cursor-default disabled:opacity-50"
                  >
                    {t(`ask.suggestions.${key}`)}
                  </button>
                ))}
              </div>
            )}
          </div>
        ) : (
          <div className="flex flex-col gap-6 pt-2">
            {exchanges.map((exchange) => (
              <ExchangeView
                key={exchange.requestId}
                exchange={exchange}
                live={live}
                onOpen={openCitation}
                onSetup={openSetup}
              />
            ))}
          </div>
        )}
      </div>

      <div className="shrink-0 px-4 pt-2 pb-4">
        <AnimatePresence initial={false} mode="wait">
          {pending !== null && provider ? (
            <motion.div
              key="consent"
              initial={reduce ? false : { opacity: 0, y: 4 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.18, ease: EASE_GLIDE }}
            >
              <ConsentCard
                provider={provider}
                onConfirm={confirmConsent}
                onCancel={() => setPending(null)}
              />
            </motion.div>
          ) : (
            <motion.form
              key="input"
              initial={false}
              exit={{ opacity: 0 }}
              onSubmit={(e) => {
                e.preventDefault();
                submit(draft);
              }}
              className="flex items-end gap-2 rounded-[14px] border border-line bg-background py-1.5 ps-3.5 pe-1.5 shadow-1 transition-colors duration-100 focus-within:border-line-strong"
            >
              <textarea
                ref={inputRef}
                value={draft}
                rows={1}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (
                    e.key === "Enter" &&
                    !e.shiftKey &&
                    !e.nativeEvent.isComposing
                  ) {
                    e.preventDefault();
                    submit(draft);
                  }
                }}
                placeholder={
                  meetingId === null
                    ? t("ask.placeholder")
                    : t("ask.placeholderMeeting")
                }
                aria-label={t("ask.title")}
                className="max-h-32 min-h-8 flex-1 resize-none bg-transparent py-1 text-[14px] leading-6 placeholder:text-ink-3 focus:outline-none field-sizing-content"
              />
              {asking ? (
                <button
                  type="button"
                  onClick={cancel}
                  title={t("ask.stop")}
                  aria-label={t("ask.stop")}
                  className="grid size-8 shrink-0 cursor-pointer place-items-center rounded-[10px] bg-wash text-text transition-colors duration-100 hover:bg-line"
                >
                  <Square size={12} strokeWidth={0} fill="currentColor" />
                </button>
              ) : (
                <button
                  type="submit"
                  disabled={!draft.trim() || notSetUp}
                  title={t("ask.send")}
                  aria-label={t("ask.send")}
                  className="grid size-8 shrink-0 cursor-pointer place-items-center rounded-[10px] bg-text text-background transition-[opacity,scale] duration-150 active:scale-95 disabled:cursor-default disabled:opacity-30"
                >
                  <ArrowUp size={16} strokeWidth={2} />
                </button>
              )}
            </motion.form>
          )}
        </AnimatePresence>
      </div>
    </section>
  );
};

export default AskPanel;
