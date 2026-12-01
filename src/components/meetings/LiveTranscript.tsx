import React, {
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import {
  commands,
  events,
  type Meeting,
  type MeetingTranscriptChunk,
} from "@/bindings";
import { HalogenDots } from "../ui/HalogenDots";
import { EASE_GLIDE, formatClock } from "./parts";
import { useMeetingLevel } from "./useMeetings";

/** A meeting is live while it records here or its bot is in the call. */
export const isLive = (meeting: Meeting) =>
  meeting.status === "recording" ||
  (meeting.source === "bot" && meeting.status === "joining");

/** Seconds since `startedAt` (Unix seconds), ticking once a second. */
export const useElapsed = (startedAt: number | null) => {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (startedAt === null) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [startedAt]);
  return startedAt === null ? 0 : Math.max(0, now / 1000 - startedAt);
};

/**
 * The meeting's transcript so far: what's saved, then each chunk the
 * backend reports as it lands. A chunk sent again under the same `seq`
 * replaces the old one (a bot's segments can be rewritten).
 */
const useLiveChunks = (meetingId: number) => {
  const [chunks, setChunks] = useState<MeetingTranscriptChunk[]>([]);

  useEffect(() => {
    let cancelled = false;
    const merge = (incoming: MeetingTranscriptChunk[]) =>
      setChunks((current) => {
        const bySeq = new Map(current.map((c) => [c.seq, c]));
        for (const chunk of incoming) bySeq.set(chunk.seq, chunk);
        return [...bySeq.values()].sort((a, b) => a.seq - b.seq);
      });

    commands.getMeetingTranscriptChunks(meetingId).then((result) => {
      if (cancelled) return;
      if (result.status === "ok") merge(result.data);
      else console.error(result.error);
    });
    const unlisten = events.meetingTranscriptChunk.listen(({ payload }) => {
      if (!cancelled && payload.meeting_id === meetingId) merge([payload]);
    });
    return () => {
      cancelled = true;
      unlisten.then((fn) => fn());
    };
  }, [meetingId]);

  return chunks;
};

interface Paragraph {
  key: number;
  speaker: string | null;
  start: number;
  chunks: MeetingTranscriptChunk[];
}

/** Consecutive chunks by the same speaker read as one paragraph; chunks
 * without a speaker (a recording) each stand alone. */
const toParagraphs = (chunks: MeetingTranscriptChunk[]): Paragraph[] => {
  const paragraphs: Paragraph[] = [];
  for (const chunk of chunks) {
    const last = paragraphs[paragraphs.length - 1];
    if (last && chunk.speaker && last.speaker === chunk.speaker) {
      last.chunks.push(chunk);
    } else {
      paragraphs.push({
        key: chunk.seq,
        speaker: chunk.speaker,
        start: chunk.start,
        chunks: [chunk],
      });
    }
  }
  return paragraphs;
};

/** The "listening" pill: the halogen timer the recorder shows, small. */
const Listening: React.FC<{ meeting: Meeting }> = ({ meeting }) => {
  const { t } = useTranslation();
  const recordingHere =
    meeting.source === "microphone" && meeting.status === "recording";
  const level = useMeetingLevel(recordingHere);
  const elapsed = useElapsed(meeting.started_at);
  return (
    <span className="inline-flex h-7 items-center gap-2 rounded-full bg-[#15141c] ps-2.5 pe-3 ring-1 ring-white/[0.07] ring-inset">
      <HalogenDots tick={Math.floor(elapsed)} level={level} />
      <span className="text-[12px] font-medium text-[#f3f0ea]">
        {t("meetings.live.listening")}
      </span>
      <span className="text-[12px] text-[#f3f0ea]/60 tabular-nums">
        {formatClock(elapsed)}
      </span>
    </span>
  );
};

/**
 * The transcript as it is made, newest at the bottom. It follows new text
 * unless the reader has scrolled up to look back.
 */
export const LiveTranscript: React.FC<{
  meeting: Meeting;
  /** Off where the recorder's own timer pill is already on screen. */
  showListening?: boolean;
}> = ({ meeting, showListening = true }) => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const chunks = useLiveChunks(meeting.id);
  const paragraphs = toParagraphs(chunks);
  const newest = chunks[chunks.length - 1]?.seq;
  const scroller = useRef<HTMLDivElement>(null);
  const following = useRef(true);

  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && following.current) {
      el.scrollTo({
        top: el.scrollHeight,
        behavior: reduce ? "auto" : "smooth",
      });
    }
  }, [newest, reduce]);

  const onScroll = () => {
    const el = scroller.current;
    if (!el) return;
    following.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
  };

  return (
    <section className="rounded-[18px] border border-line bg-wash/60">
      <div className="flex items-center justify-between gap-3 px-5 pt-4 pb-2">
        <h3 className="text-[13px] font-medium text-ink-2">
          {t("meetings.live.title")}
        </h3>
        {showListening && isLive(meeting) && <Listening meeting={meeting} />}
      </div>
      <div
        ref={scroller}
        onScroll={onScroll}
        aria-live="polite"
        className="max-h-[min(52vh,420px)] overflow-y-auto px-5 pb-5"
      >
        {paragraphs.length === 0 ? (
          <p className="py-2 text-sm text-ink-2">
            {t("meetings.live.waiting")}
          </p>
        ) : (
          <div className="flex flex-col gap-4 select-text">
            {paragraphs.map((paragraph) => (
              <div key={paragraph.key} className="flex gap-3">
                <span className="w-10 shrink-0 pt-[3px] text-[12px] text-ink-3 tabular-nums">
                  {formatClock(paragraph.start)}
                </span>
                <p className="min-w-0 text-[15px] leading-6">
                  {paragraph.speaker && (
                    <span className="block text-[13px] font-semibold text-ink-2">
                      {paragraph.speaker}
                    </span>
                  )}
                  <AnimatePresence initial={false}>
                    {paragraph.chunks.map((chunk, i) => (
                      <motion.span
                        key={chunk.seq}
                        initial={
                          chunk.seq === newest && !reduce
                            ? { opacity: 0, y: 4 }
                            : false
                        }
                        animate={{ opacity: 1, y: 0 }}
                        transition={{ duration: 0.45, ease: EASE_GLIDE }}
                        className="inline"
                      >
                        {i > 0 ? " " : ""}
                        {chunk.text}
                      </motion.span>
                    ))}
                  </AnimatePresence>
                </p>
              </div>
            ))}
          </div>
        )}
      </div>
    </section>
  );
};

type AskPanelProps = { meetingId: number };
type AskPanelModule = {
  AskPanel?: React.ComponentType<AskPanelProps>;
  default?: React.ComponentType<AskPanelProps>;
};

const Nothing: React.FC<AskPanelProps> = () => null;

// Ask Heed mounts here once `src/components/ask/AskPanel.tsx` exists; until
// then the glob is empty and the slot renders nothing.
const askLoaders = import.meta.glob<AskPanelModule>("../ask/AskPanel.tsx");
const loadAsk = Object.values(askLoaders)[0];
const AskPanel: React.LazyExoticComponent<
  React.ComponentType<AskPanelProps>
> | null = loadAsk
  ? React.lazy(async () => {
      const mod = await loadAsk();
      return { default: mod.AskPanel ?? mod.default ?? Nothing };
    })
  : null;

/** Where Ask Heed sits beside a live meeting, when it is built in. */
export const AskSlot: React.FC<{ meetingId: number }> = ({ meetingId }) => {
  if (!AskPanel) return null;
  return (
    <aside className="w-full shrink-0 lg:w-[320px]">
      <Suspense fallback={null}>
        <AskPanel meetingId={meetingId} />
      </Suspense>
    </aside>
  );
};

/** A live meeting: its transcript, with Ask Heed beside it. */
export const LiveMeeting: React.FC<{
  meeting: Meeting;
  showListening?: boolean;
  className?: string;
}> = ({ meeting, showListening, className }) => (
  <div
    className={`flex flex-col gap-4 lg:flex-row lg:items-start ${className ?? ""}`}
  >
    <div className="min-w-0 flex-1">
      <LiveTranscript meeting={meeting} showListening={showListening} />
    </div>
    <AskSlot meetingId={meeting.id} />
  </div>
);
