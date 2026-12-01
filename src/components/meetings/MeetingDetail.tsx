import React, { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import {
  ArrowLeft,
  Calendar,
  Check,
  Clock,
  Copy,
  ListChecks,
  Plus,
  RotateCcw,
  Trash2,
  Video,
  X,
} from "lucide-react";
import { commands, type Meeting, type MeetingDetail } from "@/bindings";
import { notify } from "@/stores/noticeStore";
import { cn } from "@/lib/utils/cn";
import { onFocusTranscript, takeTranscriptFocus } from "@/lib/navigation";
import { copyToClipboard } from "@/components/settings/history/clipboard";
import { formatDateTime } from "@/utils/dateFormat";
import { useMeetingDetail } from "./useMeetings";
import { LiveMeeting, isLive } from "./LiveTranscript";
import { botStatusText, useBotStatus } from "./BotSetup";
import { IconButton, ListCard, Panel, UnderlineTabs } from "../ui/Surface";
import { GlowGroup } from "../ui/GlowGroup";
import { BrandLogo, hasBrandLogo } from "../icons/BrandLogo";
import {
  AddTaskRow,
  EASE_GLIDE,
  ListItem,
  MeetingStatus,
  ProgressLine,
  TaskRow,
  formatDuration,
  meetingTitle,
  platformName,
  useTranscribePercent,
} from "./parts";

type Tab = "live" | "notes" | "tasks" | "transcript";

const taskLines = (tasks: MeetingDetail["tasks"]) =>
  tasks.map(
    (task) =>
      `[${task.done ? "x" : " "}] ${task.text}${task.owner ? ` (${task.owner})` : ""}`,
  );

const notesAsMarkdown = (detail: MeetingDetail, t: TFunction) => {
  const { meeting, tasks } = detail;
  const lines = [`# ${meetingTitle(meeting, t)}`, ""];
  if (meeting.summary) lines.push(meeting.summary, "");
  const list = (heading: string, items: string[]) => {
    if (items.length === 0) return;
    lines.push(`## ${heading}`, ...items.map((item) => `- ${item}`), "");
  };
  list(t("meetings.detail.actionItems"), taskLines(tasks));
  list(t("meetings.detail.decisions"), meeting.decisions);
  list(t("meetings.detail.keyPoints"), meeting.key_points);
  return lines.join("\n").trim();
};

/** True for a moment after a meeting's notes arrive while it's open. */
const useNotesJustArrived = (meeting: Meeting | undefined) => {
  const previous = useRef<Meeting["status"] | null>(null);
  const [arrived, setArrived] = useState(false);

  useEffect(() => {
    if (!meeting) return;
    const before = previous.current;
    previous.current = meeting.status;
    if (
      before &&
      before !== "ready" &&
      meeting.status === "ready" &&
      meeting.summary
    ) {
      setArrived(true);
      const timer = setTimeout(() => setArrived(false), 2000);
      return () => clearTimeout(timer);
    }
  }, [meeting]);

  return arrived;
};

const Block: React.FC<{
  index: number;
  stagger: boolean;
  children: React.ReactNode;
}> = ({ index, stagger, children }) => {
  const reduce = useReducedMotion();
  if (!stagger || reduce) return <div>{children}</div>;
  return (
    <motion.div
      initial={{ opacity: 0, y: 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.24, ease: EASE_GLIDE, delay: index * 0.04 }}
    >
      {children}
    </motion.div>
  );
};

/** A calm card for one part of the notes, with an optional heading. */
const Card: React.FC<{
  title?: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}> = ({ title, action, children }) => (
  <Panel>
    {(title || action) && (
      <div className="mb-2.5 flex items-baseline justify-between gap-3">
        {title && (
          <h3 className="text-[13px] font-medium text-ink-2">{title}</h3>
        )}
        {action}
      </div>
    )}
    {children}
  </Panel>
);

const EditableTitle: React.FC<{
  id: number;
  title: string;
  celebrate: boolean;
}> = ({ id, title, celebrate }) => {
  const { t } = useTranslation();
  const [value, setValue] = useState(title);
  useEffect(() => setValue(title), [title]);

  return (
    <div className="flex items-baseline gap-2">
      <input
        value={value}
        onChange={(e) => setValue(e.target.value)}
        onBlur={() =>
          value.trim() !== title && commands.renameMeeting(id, value)
        }
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        placeholder={t("meetings.untitled")}
        className="-mx-1 min-w-0 flex-1 rounded-md bg-transparent px-1 heed-display text-[28px] leading-9 placeholder:text-ink-3 hover:bg-wash focus:bg-wash focus:outline-none"
      />
      <AnimatePresence>
        {celebrate && (
          <motion.span
            initial={{ scale: 0, opacity: 1 }}
            animate={{
              scale: [0, 1.15, 1],
              transition: { duration: 0.36, ease: [0.34, 1.4, 0.64, 1] },
            }}
            exit={{ opacity: 0, transition: { duration: 0.3, delay: 1.2 } }}
            className="size-2 shrink-0 rounded-full bg-logo-primary"
          />
        )}
      </AnimatePresence>
    </div>
  );
};

/** How long "Add all" can be undone before the words are saved. */
const UNDO_WINDOW_MS = 6000;
/** Avatars shown in the folded stack; the rest become "+N". */
const STACK_SIZE = 5;
const FOLD = { type: "spring", stiffness: 380, damping: 32 } as const;
/** Brand-tinted fills for the stack, in turn. */
const STACK_TINTS = [
  "bg-accent-wash text-logo-primary",
  "bg-rec-wash text-rec",
  "bg-warning-wash text-warning",
];

const VocabularyBlock: React.FC<{ meetingId: number; words: string[] }> = ({
  meetingId,
  words,
}) => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const layoutPrefix = useId();
  // "Add all" folds the words into a stack and saves them once the undo
  // window passes, or when the view closes.
  const [folded, setFolded] = useState<string[]>([]);
  const [announcement, setAnnouncement] = useState("");
  const pending = useRef<string[]>([]);
  const timer = useRef<ReturnType<typeof setTimeout>>();

  const commit = useCallback(async () => {
    clearTimeout(timer.current);
    const list = pending.current;
    pending.current = [];
    if (list.length === 0) return;
    const result = await commands.learnMeetingWords(meetingId, list);
    if (result.status === "error") {
      setFolded([]);
      notify({ title: t("meetings.detail.vocabulary.saveFailed") });
    }
  }, [meetingId, t]);

  useEffect(
    () => () => {
      void commit();
    },
    [commit],
  );

  const stacked = folded.filter((word) => words.includes(word));
  const open = words.filter((word) => !folded.includes(word));
  if (words.length === 0) return null;

  const morphId = (word: string) =>
    reduce ? undefined : `${layoutPrefix}-vocab-${word}`;

  const addAll = () => {
    const next = [...stacked, ...open];
    pending.current = next;
    setFolded(next);
    setAnnouncement(
      t("meetings.detail.vocabulary.folded", { count: next.length }),
    );
    clearTimeout(timer.current);
    timer.current = setTimeout(() => void commit(), UNDO_WINDOW_MS);
  };

  const undo = () => {
    clearTimeout(timer.current);
    pending.current = [];
    setFolded([]);
    setAnnouncement(
      t("meetings.detail.vocabulary.unfolded", { count: stacked.length }),
    );
  };

  const fade = { duration: reduce ? 0.15 : 0.2, ease: EASE_GLIDE };

  return (
    <Card
      title={t("meetings.detail.vocabulary.title")}
      action={
        open.length > 0 && (
          <button
            onClick={addAll}
            className="cursor-pointer rounded-sm text-[13px] font-medium text-logo-primary underline-offset-2 hover:underline focus-visible:underline focus-visible:outline-none"
          >
            {t("meetings.detail.vocabulary.addAll")}
          </button>
        )
      }
    >
      <p className="sr-only" aria-live="polite">
        {announcement}
      </p>
      {open.length > 0 && (
        <p className="mb-3 text-xs text-ink-2">
          {t("meetings.detail.vocabulary.description")}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-1.5">
        <AnimatePresence initial={false}>
          {open.map((word) => (
            <motion.span
              key={word}
              layout={!reduce}
              layoutId={morphId(word)}
              initial={reduce ? { opacity: 0 } : false}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0, scale: reduce ? 1 : 0.96 }}
              transition={{ ...fade, layout: FOLD }}
              style={{ borderRadius: 7 }}
              className="inline-flex items-center overflow-hidden border border-line bg-background text-[13px]"
            >
              <button
                onClick={() => commands.learnMeetingWords(meetingId, [word])}
                title={t("meetings.detail.vocabulary.add")}
                className="flex cursor-pointer items-center gap-1 py-0.5 ps-1.5 pe-1 hover:text-logo-primary"
              >
                <Plus size={12} strokeWidth={1.75} />
                {word}
              </button>
              <button
                onClick={() => commands.dismissMeetingWords(meetingId, [word])}
                title={t("meetings.detail.vocabulary.dismiss")}
                aria-label={`${t("meetings.detail.vocabulary.dismiss")} ${word}`}
                className="cursor-pointer py-0.5 ps-0.5 pe-1.5 text-ink-3 hover:text-text"
              >
                <X size={12} strokeWidth={1.75} />
              </button>
            </motion.span>
          ))}
        </AnimatePresence>

        <AnimatePresence initial={false}>
          {stacked.length > 0 && (
            <motion.div
              key="stack"
              layout={!reduce}
              initial={{ opacity: reduce ? 0 : 1 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={fade}
              className="flex items-center gap-2.5"
            >
              <span className="flex items-center ps-1.5">
                {stacked.slice(0, STACK_SIZE).map((word, i) => (
                  <motion.span
                    key={word}
                    layoutId={morphId(word)}
                    title={word}
                    transition={{
                      ...fade,
                      layout: { ...FOLD, delay: i * 0.035 },
                    }}
                    style={{ borderRadius: 999, zIndex: STACK_SIZE - i }}
                    className={`-ms-1.5 grid size-6 place-items-center text-[11px] font-semibold uppercase ring-2 ring-background ${STACK_TINTS[i % STACK_TINTS.length]}`}
                  >
                    {Array.from(word)[0]}
                  </motion.span>
                ))}
                {stacked.length > STACK_SIZE && (
                  <span className="-ms-1.5 grid h-6 min-w-6 place-items-center rounded-full bg-wash px-1.5 text-[11px] text-ink-2 tabular-nums ring-2 ring-background">
                    +{stacked.length - STACK_SIZE}
                  </span>
                )}
              </span>
              <span className="text-[13px] text-ink-2">
                {t("meetings.detail.vocabulary.folded", {
                  count: stacked.length,
                })}
              </span>
              <button
                onClick={undo}
                className="cursor-pointer rounded-sm text-[13px] font-medium text-text underline-offset-2 hover:underline focus-visible:underline focus-visible:outline-none"
              >
                {t("common.undo")}
              </button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </Card>
  );
};

const normalise = (text: string) =>
  text
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim();

/** The index of the paragraph holding `snippet`, matched on its first words
 * so trimming and punctuation in the excerpt don't matter. */
const findPassage = (paragraphs: string[], snippet: string) => {
  const words = normalise(snippet).split(" ").filter(Boolean);
  for (let take = Math.min(words.length, 8); take >= 3; take--) {
    const probe = words.slice(0, take).join(" ");
    const index = paragraphs.findIndex((p) => normalise(p).includes(probe));
    if (index >= 0) return index;
  }
  return -1;
};

/** The transcript. A bot's has "Name: text" paragraphs; names get weight.
 * `focus` scrolls to and briefly marks the paragraph holding that passage. */
const Transcript: React.FC<{
  text: string;
  speakers: boolean;
  focus?: string | null;
}> = ({ text, speakers, focus }) => {
  const marked = useRef<HTMLParagraphElement>(null);
  const paragraphs = text.split("\n\n");
  const target = focus ? findPassage(paragraphs, focus) : -1;

  useEffect(() => {
    marked.current?.scrollIntoView({ block: "center", behavior: "smooth" });
  }, [target, focus]);

  if (!speakers) {
    return (
      <div className="flex flex-col gap-4 text-[15px] leading-6 select-text">
        {paragraphs.map((paragraph, i) => (
          <p
            key={i}
            ref={i === target ? marked : undefined}
            className={cn(
              "-mx-2 rounded-[8px] px-2 whitespace-pre-wrap transition-colors duration-700",
              i === target && "bg-[rgb(242_196_109/0.22)]",
            )}
          >
            {paragraph}
          </p>
        ))}
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-4 select-text">
      {paragraphs.map((paragraph, i) => {
        const colon = paragraph.indexOf(": ");
        const named = colon > 0 && colon < 60;
        return (
          <p
            key={i}
            ref={i === target ? marked : undefined}
            className={cn(
              "-mx-2 rounded-[8px] px-2 text-[15px] leading-6 transition-colors duration-700",
              i === target && "bg-[rgb(242_196_109/0.22)]",
            )}
          >
            {named && (
              <span className="block text-[13px] font-semibold text-ink-2">
                {paragraph.slice(0, colon)}
              </span>
            )}
            {named ? paragraph.slice(colon + 2) : paragraph}
          </p>
        );
      })}
    </div>
  );
};

/** Progress, failure or a missing provider, written into the document. */
const StatusLine: React.FC<{ meeting: Meeting }> = ({ meeting }) => {
  const { t } = useTranslation();
  const percent = useTranscribePercent(meeting);
  // A bot on this computer says more than the meeting's status can.
  const botStatus = useBotStatus(meeting.id);
  const retry = (
    <button
      onClick={() => commands.retryMeeting(meeting.id)}
      className="cursor-pointer text-[13px] font-medium text-text underline-offset-2 hover:underline"
    >
      {t("meetings.detail.retry")}
    </button>
  );

  if (
    meeting.source === "bot" &&
    (meeting.status === "joining" || meeting.status === "recording")
  ) {
    return (
      <p className="flex flex-wrap items-center gap-x-3 text-sm text-ink-2">
        <span className="inline-flex items-center gap-2">
          <span
            className={`size-1.5 rounded-full animate-breathe ${meeting.status === "recording" ? "bg-rec" : "bg-ink-3"}`}
          />
          {botStatus
            ? botStatusText(botStatus, t)
            : t(`meetings.bot.state.${meeting.status}`)}
        </span>
        <button
          onClick={() => commands.stopMeetingBot(meeting.id)}
          className="cursor-pointer text-[13px] font-medium text-text underline-offset-2 hover:underline"
        >
          {t("meetings.bot.stop")}
        </button>
      </p>
    );
  }
  if (meeting.status === "transcribing" || meeting.status === "summarizing") {
    return (
      <div className="space-y-2">
        {percent !== null && <ProgressLine percent={percent} />}
        <p className="text-sm text-ink-2">
          {t(`meetings.detail.progress.${meeting.status}`)}
        </p>
      </div>
    );
  }
  if (meeting.status === "failed") {
    const code = meeting.notes_error;
    const known =
      code === "interrupted" || code === "no_speech" || code === "bot_failed";
    return (
      <div className="space-y-0.5">
        <p className="flex flex-wrap items-baseline gap-x-3 text-sm text-error">
          {known
            ? t(`meetings.detail.errors.${code}`)
            : t("meetings.detail.failed")}
          {(meeting.history_entry_id !== null || meeting.source === "bot") &&
            retry}
        </p>
        {!known && code && <p className="text-xs text-ink-2">{code}</p>}
      </div>
    );
  }
  if (meeting.notes_error === "no_provider") {
    return (
      <div className="space-y-0.5">
        <p className="text-sm font-medium">
          {t("meetings.detail.noProvider.title")}
        </p>
        <p className="text-xs text-ink-2">
          {t("meetings.detail.noProvider.description")}
        </p>
      </div>
    );
  }
  if (meeting.notes_error) {
    return (
      <p className="flex flex-wrap items-baseline gap-x-3 text-sm text-warning">
        {t("meetings.detail.notesFailed", { error: meeting.notes_error })}
        {retry}
      </p>
    );
  }
  return null;
};

export const MeetingDetailView: React.FC<{
  meetingId: number;
  onBack: () => void;
}> = ({ meetingId, onBack }) => {
  const { t, i18n } = useTranslation();
  const detail = useMeetingDetail(meetingId);
  const [tab, setTab] = useState<Tab | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [copied, setCopied] = useState(false);
  const arrived = useNotesJustArrived(detail?.meeting);
  // A passage Ask Heed cited: open the transcript at it.
  const [focus, setFocus] = useState<string | null>(null);

  useEffect(() => {
    const show = (snippet: string) => {
      setFocus(snippet);
      setTab("transcript");
    };
    const pending = takeTranscriptFocus(meetingId);
    if (pending) show(pending.snippet);
    return onFocusTranscript((f) => {
      if (f.meetingId === meetingId) show(f.snippet);
    });
  }, [meetingId]);

  if (!detail) return null;
  const { meeting, tasks, transcript } = detail;
  const live = isLive(meeting);
  // Live while the meeting runs, notes once it ends; a pick of the user's
  // stands unless its tab went away.
  const current: Tab =
    tab && (tab !== "live" || live) ? tab : live ? "live" : "notes";
  const openTasks = tasks.filter((task) => !task.done).length;
  // Status lines already explain missing notes while they're on their way.
  const showEmptyNotes = meeting.status === "ready" && !meeting.notes_error;
  const canRegenerate =
    meeting.status === "ready" && transcript !== null && !meeting.notes_error;

  const copy = async () => {
    const text = {
      notes: notesAsMarkdown(detail, t),
      tasks: taskLines(tasks).join("\n"),
      transcript,
      live: null,
    }[current];
    if (text && (await copyToClipboard(text))) {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    }
  };

  const remove = async () => {
    if (!confirmDelete) {
      setConfirmDelete(true);
      setTimeout(() => setConfirmDelete(false), 3000);
      return;
    }
    const result = await commands.deleteMeeting(meeting.id);
    if (result.status === "ok") onBack();
    else notify({ title: t("meetings.deleteFailed"), detail: result.error });
  };

  const deleteLabel = confirmDelete
    ? t("meetings.detail.confirmDelete")
    : t("meetings.detail.delete");

  let block = 0;
  const blocks: React.ReactNode[] = [];
  const push = (node: React.ReactNode) =>
    blocks.push(
      <Block key={block} index={block++} stagger={arrived}>
        {node}
      </Block>,
    );

  if (meeting.summary)
    push(
      <Card>
        <p className="max-w-[62ch] text-[15px] leading-6 tracking-[-0.005em] select-text">
          {meeting.summary}
        </p>
      </Card>,
    );
  if (meeting.decisions.length > 0)
    push(
      <Card title={t("meetings.detail.decisions")}>
        <div className="flex flex-col gap-2 select-text">
          {meeting.decisions.map((decision, i) => (
            <p
              key={i}
              className="border-s-2 border-line-strong py-0.5 ps-3 text-sm"
            >
              {decision}
            </p>
          ))}
        </div>
      </Card>,
    );
  if (meeting.key_points.length > 0)
    push(
      <Card title={t("meetings.detail.keyPoints")}>
        <ul className="flex flex-col gap-1.5 text-sm select-text">
          {meeting.key_points.map((point, i) => (
            <li
              key={i}
              className="flex before:me-2.5 before:mt-2 before:size-1 before:shrink-0 before:rounded-full before:bg-ink-3"
            >
              {point}
            </li>
          ))}
        </ul>
      </Card>,
    );
  if (meeting.vocabulary.length > 0)
    push(<VocabularyBlock meetingId={meeting.id} words={meeting.vocabulary} />);

  return (
    <div className="w-full">
      <div className="-mt-1 mb-5 flex h-8 items-center justify-between">
        <button
          onClick={onBack}
          className="inline-flex cursor-pointer items-center gap-1 text-xs text-ink-2 hover:text-text"
        >
          <ArrowLeft
            size={14}
            strokeWidth={1.75}
            className="rtl:-scale-x-100"
          />
          {t("meetings.detail.back")}
        </button>
        <GlowGroup className="gap-0.5">
          {canRegenerate && (
            <IconButton
              title={t("meetings.detail.regenerate")}
              aria-label={t("meetings.detail.regenerate")}
              onClick={() => commands.retryMeeting(meeting.id)}
            >
              <RotateCcw size={16} strokeWidth={1.75} />
            </IconButton>
          )}
          <IconButton
            title={t("meetings.detail.copy")}
            aria-label={t("meetings.detail.copy")}
            onClick={copy}
          >
            {copied ? (
              <Check
                size={16}
                strokeWidth={1.75}
                className="motion-safe:animate-pop"
              />
            ) : (
              <Copy size={16} strokeWidth={1.75} />
            )}
          </IconButton>
          <IconButton
            title={deleteLabel}
            aria-label={deleteLabel}
            onClick={remove}
            className={
              confirmDelete ? "text-error hover:text-error" : undefined
            }
          >
            <Trash2 size={16} strokeWidth={1.75} />
          </IconButton>
        </GlowGroup>
      </div>

      <EditableTitle
        id={meeting.id}
        title={meeting.title}
        celebrate={arrived}
      />

      <div className="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1 text-[13px] text-ink-2 tabular-nums">
        <span className="inline-flex items-center gap-1.5">
          <Calendar size={14} strokeWidth={1.75} className="text-ink-3" />
          {formatDateTime(String(meeting.started_at), i18n.language)}
        </span>
        {meeting.platform && (
          <span className="inline-flex items-center gap-1.5">
            {hasBrandLogo(meeting.platform) ? (
              <BrandLogo id={meeting.platform} size={16} />
            ) : (
              <Video size={14} strokeWidth={1.75} className="text-ink-3" />
            )}
            {platformName(meeting.platform)}
          </span>
        )}
        {meeting.duration_secs > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <Clock size={14} strokeWidth={1.75} className="text-ink-3" />
            {formatDuration(meeting.duration_secs, t)}
          </span>
        )}
        {openTasks > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <ListChecks size={14} strokeWidth={1.75} className="text-ink-3" />
            {t("meetings.detail.openCount", { count: openTasks })}
          </span>
        )}
        <MeetingStatus meeting={meeting} />
      </div>

      <div className="mt-7">
        <UnderlineTabs
          items={[
            ...(live
              ? [
                  {
                    value: "live" as const,
                    label: t("meetings.detail.tabs.live"),
                  },
                ]
              : []),
            { value: "notes", label: t("meetings.detail.tabs.notes") },
            {
              value: "tasks",
              label: t("meetings.detail.tabs.tasks"),
              badge: openTasks > 0 && (
                <span className="text-[13px] font-normal text-ink-3 tabular-nums">
                  {openTasks}
                </span>
              ),
            },
            {
              value: "transcript",
              label: t("meetings.detail.tabs.transcript"),
            },
          ]}
          value={current}
          onChange={setTab}
        />
      </div>

      <div className="mb-4 empty:hidden">
        <StatusLine meeting={meeting} />
      </div>

      <div>
        {current === "live" && <LiveMeeting meeting={meeting} />}

        {current === "notes" &&
          (blocks.length > 0 ? (
            <div className="flex flex-col gap-3">{blocks}</div>
          ) : (
            showEmptyNotes && (
              <p className="text-sm text-ink-2">
                {t("meetings.detail.noNotes")}
              </p>
            )
          ))}

        {current === "tasks" && (
          <ListCard>
            <AnimatePresence initial={false}>
              {tasks.map((task, i) => (
                <ListItem key={task.id} index={i}>
                  <TaskRow
                    task={task}
                    className="mx-0 rounded-none px-5 py-3"
                  />
                </ListItem>
              ))}
            </AnimatePresence>
            <AddTaskRow meetingId={meeting.id} className="mx-0 px-5 py-3" />
          </ListCard>
        )}

        {current === "transcript" &&
          (transcript ? (
            <Panel>
              <Transcript
                text={transcript}
                speakers={meeting.source === "bot"}
                focus={focus}
              />
            </Panel>
          ) : (
            <p className="text-sm text-ink-2">
              {t("meetings.detail.noTranscript")}
            </p>
          ))}
      </div>
    </div>
  );
};
