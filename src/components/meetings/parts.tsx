import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { motion, useReducedMotion } from "motion/react";
import { Plus, Trash2 } from "lucide-react";
import type { TFunction } from "i18next";
import { commands, type Meeting, type MeetingTask } from "@/bindings";
import { formatDate } from "@/utils/dateFormat";
import { useTranscriptionJobsStore } from "@/stores/transcriptionJobsStore";
import { cn } from "@/lib/utils/cn";

export const EASE_GLIDE = [0.22, 1, 0.36, 1] as const;
export const EASE_STANDARD = [0.2, 0, 0, 1] as const;
export const EASE_EXIT = [0.4, 0, 1, 1] as const;

export const meetingTitle = (meeting: Meeting, t: TFunction) =>
  meeting.title || t("meetings.untitled");

const PLATFORMS: Record<string, string> = {
  google_meet: "Google Meet",
  teams: "Teams",
  zoom: "Zoom",
};

/** The call app a bot meeting ran in, by its product name. */
export const platformName = (platform: string | null) =>
  platform ? (PLATFORMS[platform] ?? platform) : null;

/** The call app a meeting link opens, matching the backend's link parsing. */
export const linkPlatform = (link: string) => {
  const url = link.trim().toLowerCase();
  if (/meet\.google\.com\/[a-z]+-[a-z]+-[a-z]+/.test(url)) return "google_meet";
  if (/zoom\.us\/(j|wc\/join)\/\d{9,}/.test(url)) return "zoom";
  if (url.includes("teams.microsoft.com") || url.includes("teams.live.com"))
    return "teams";
  return null;
};

export const formatDuration = (seconds: number, t: TFunction) => {
  const minutes = Math.round(seconds / 60);
  if (minutes < 1) return t("meetings.duration.underMinute");
  if (minutes < 60) return t("meetings.duration.minutes", { count: minutes });
  return t("meetings.duration.hours", {
    hours: Math.floor(minutes / 60),
    minutes: minutes % 60,
  });
};

export const formatClock = (seconds: number) => {
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = Math.floor(seconds % 60);
  const pad = (n: number) => n.toString().padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
};

export const formatTime = (unixSeconds: number, locale: string) =>
  new Intl.DateTimeFormat(locale, {
    hour: "numeric",
    minute: "2-digit",
  }).format(new Date(unixSeconds * 1000));

// "Today", "Yesterday", or the date.
export const dayLabel = (unixSeconds: number, t: TFunction, locale: string) => {
  const day = new Date(unixSeconds * 1000);
  const today = new Date();
  const yesterday = new Date();
  yesterday.setDate(today.getDate() - 1);
  if (day.toDateString() === today.toDateString()) return t("meetings.today");
  if (day.toDateString() === yesterday.toDateString())
    return t("meetings.yesterday");
  return formatDate(String(unixSeconds), locale);
};

/** Transcription progress of a meeting, 0-100, while it's running. */
export const useTranscribePercent = (meeting: Meeting) =>
  useTranscriptionJobsStore((s) => {
    if (meeting.status !== "transcribing" || meeting.history_entry_id === null)
      return null;
    const job = s.jobs[meeting.history_entry_id];
    return job?.state === "running" ? job.percent : 0;
  });

/** A 2px line that fills to `percent`. */
export const ProgressLine: React.FC<{
  percent: number;
  className?: string;
}> = ({ percent, className = "" }) => (
  <span
    className={`block h-[2px] overflow-hidden rounded-full bg-line ${className}`}
  >
    <span
      className="block h-full origin-left bg-ink-3 transition-transform duration-300 ease-linear rtl:origin-right"
      style={{ transform: `scaleX(${percent / 100})` }}
    />
  </span>
);

const STATUS_STYLE: Record<Meeting["status"], { pill: string; dot: string }> = {
  joining: { pill: "bg-wash text-ink-2", dot: "bg-ink-3 animate-breathe" },
  recording: { pill: "bg-rec-wash text-rec", dot: "bg-rec animate-breathe" },
  transcribing: { pill: "bg-wash text-ink-2", dot: "bg-ink-3" },
  summarizing: { pill: "bg-wash text-ink-2 status-sweep", dot: "bg-ink-3" },
  failed: { pill: "bg-error-wash text-error", dot: "bg-error" },
  ready: { pill: "", dot: "" },
};

/** A pill for meetings that aren't ready yet. */
export const MeetingStatus: React.FC<{ meeting: Meeting }> = ({ meeting }) => {
  const { t } = useTranslation();
  const percent = useTranscribePercent(meeting);
  if (meeting.status === "ready") return null;

  const style = STATUS_STYLE[meeting.status];
  const label =
    percent !== null && percent > 0
      ? t("meetings.status.transcribingPercent", { percent })
      : t(`meetings.status.${meeting.status}`);

  return (
    <motion.span
      layout
      transition={{ duration: 0.2, ease: EASE_STANDARD }}
      className={cn(
        "inline-flex h-6 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium tabular-nums",
        style.pill,
      )}
    >
      <span className={cn("size-1.5 rounded-full", style.dot)} />
      <motion.span
        key={meeting.status}
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        transition={{ duration: 0.16 }}
      >
        {label}
      </motion.span>
    </motion.span>
  );
};

const Checkbox: React.FC<{
  checked: boolean;
  onToggle: () => void;
  label: string;
}> = ({ checked, onToggle, label }) => {
  const reduce = useReducedMotion();
  return (
    <button
      role="checkbox"
      aria-checked={checked}
      title={label}
      onClick={onToggle}
      className="mt-[3px] grid size-4 shrink-0 cursor-pointer place-items-center"
    >
      <motion.span
        initial={false}
        animate={{
          scale: checked && !reduce ? [0.85, 1] : 1,
        }}
        transition={{ duration: 0.14, ease: EASE_GLIDE }}
        className={`grid size-4 place-items-center rounded-[4px] border-[1.5px] transition-colors duration-100 ${
          checked
            ? "border-moss bg-moss text-white"
            : "border-line-strong hover:border-ink-3"
        }`}
      >
        <svg viewBox="0 0 12 12" className="size-3" fill="none">
          <motion.path
            d="M2.5 6.25 5 8.5l4.5-5"
            stroke="currentColor"
            strokeWidth={1.75}
            strokeLinecap="round"
            strokeLinejoin="round"
            initial={false}
            animate={{ pathLength: checked ? 1 : 0, opacity: checked ? 1 : 0 }}
            transition={{
              duration: reduce ? 0 : 0.16,
              delay: checked && !reduce ? 0.04 : 0,
              ease: EASE_STANDARD,
            }}
          />
        </svg>
      </motion.span>
    </button>
  );
};

/** One action item. Pass `className` to fit it to a card's padding. */
export const TaskRow: React.FC<{ task: MeetingTask; className?: string }> = ({
  task,
  className,
}) => {
  const { t } = useTranslation();

  return (
    <div
      className={cn(
        "group -mx-2 flex items-start gap-2.5 rounded-md px-2 py-1.5 transition-colors duration-100 hover:bg-wash",
        className,
      )}
    >
      <Checkbox
        checked={task.done}
        label={
          task.done
            ? t("meetings.tasks.markOpen")
            : t("meetings.tasks.markDone")
        }
        onToggle={() => commands.setMeetingTaskDone(task.id, !task.done)}
      />
      <div className="min-w-0 flex-1 select-text">
        <p className="text-sm">
          <span className={`task-text ${task.done ? "is-done" : ""}`}>
            {task.text}
          </span>
        </p>
        {task.owner && <p className="text-xs text-ink-2">{task.owner}</p>}
      </div>
      <button
        onClick={() => commands.deleteMeetingTask(task.id)}
        title={t("meetings.tasks.delete")}
        aria-label={t("meetings.tasks.delete")}
        className="mt-0.5 cursor-pointer rounded p-0.5 text-ink-3 opacity-0 transition-opacity hover:text-error focus-visible:opacity-100 group-hover:opacity-100"
      >
        <Trash2 size={14} strokeWidth={1.75} />
      </button>
    </div>
  );
};

/** Animated list wrapper for rows that come and go. */
export const ListItem: React.FC<{
  index?: number;
  children: React.ReactNode;
}> = ({ index = 0, children }) => {
  const reduce = useReducedMotion();
  return (
    <motion.div
      layout="position"
      initial={reduce ? { opacity: 0 } : { opacity: 0, y: 4 }}
      animate={{
        opacity: 1,
        y: 0,
        transition: {
          duration: reduce ? 0.12 : 0.2,
          ease: EASE_GLIDE,
          delay: reduce ? 0 : Math.min(index, 6) * 0.024,
        },
      }}
      exit={
        reduce
          ? { opacity: 0, transition: { duration: 0.12 } }
          : {
              opacity: 0,
              height: 0,
              transition: {
                opacity: { duration: 0.14, ease: EASE_EXIT },
                height: { duration: 0.18, ease: EASE_STANDARD, delay: 0.1 },
              },
            }
      }
      className="overflow-hidden"
    >
      {children}
    </motion.div>
  );
};

export const AddTaskRow: React.FC<{
  meetingId: number;
  className?: string;
}> = ({ meetingId, className }) => {
  const { t } = useTranslation();
  const [text, setText] = useState("");

  const add = async () => {
    if (!text.trim()) return;
    const result = await commands.addMeetingTask(meetingId, text);
    if (result.status === "ok") setText("");
  };

  return (
    <div
      className={cn(
        "-mx-2 flex items-center gap-2.5 rounded-md px-2 py-1.5",
        className,
      )}
    >
      <span className="grid size-4 shrink-0 place-items-center">
        <Plus size={14} strokeWidth={1.75} className="text-ink-3" />
      </span>
      <input
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && add()}
        placeholder={t("meetings.tasks.add")}
        className="flex-1 bg-transparent text-sm placeholder:text-ink-3 focus:outline-none"
      />
    </div>
  );
};

export const EmptyState: React.FC<{
  icon: React.ReactNode;
  title: string;
  description: string;
  className?: string;
}> = ({ icon, title, description, className }) => (
  <div
    className={cn("flex flex-col items-center pt-16 text-center", className)}
  >
    <span className="text-ink-3">{icon}</span>
    <p className="mt-3 text-sm font-medium">{title}</p>
    <p className="text-xs text-ink-2">{description}</p>
  </div>
);
