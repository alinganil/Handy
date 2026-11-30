import React, { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence } from "motion/react";
import { TasksIcon } from "../icons/SectionIcons";
import type { MeetingTask } from "@/bindings";
import { useAllTasks, useMeetings } from "./useMeetings";
import { ListCard, PageHeader, UnderlineTabs } from "../ui/Surface";
import { openMeeting } from "@/lib/navigation";
import { EmptyState, ListItem, TaskRow, dayLabel, meetingTitle } from "./parts";

/** How long a task you just ticked off stays before leaving the open list. */
const LINGER_MS = 900;

/** Ids of tasks ticked off in the last moment, so you see them get done. */
const useJustDone = (tasks: MeetingTask[]) => {
  const wasDone = useRef(new Map<number, boolean>());
  const timers = useRef<number[]>([]);
  const [justDone, setJustDone] = useState<Set<number>>(new Set());

  useEffect(() => {
    const newly = tasks
      .filter((task) => task.done && wasDone.current.get(task.id) === false)
      .map((task) => task.id);
    for (const task of tasks) wasDone.current.set(task.id, task.done);
    if (newly.length === 0) return;

    setJustDone((ids) => new Set([...ids, ...newly]));
    timers.current.push(
      window.setTimeout(() => {
        setJustDone((ids) => {
          const next = new Set(ids);
          newly.forEach((id) => next.delete(id));
          return next;
        });
      }, LINGER_MS),
    );
  }, [tasks]);

  useEffect(() => () => timers.current.forEach(clearTimeout), []);
  return justDone;
};

type View = "open" | "done";

export const TasksPage: React.FC = () => {
  const { t, i18n } = useTranslation();
  const { tasks, loaded } = useAllTasks();
  const { meetings } = useMeetings();
  const [view, setView] = useState<View>("open");
  const justDone = useJustDone(tasks);

  const openCount = tasks.filter((task) => !task.done).length;
  const doneCount = tasks.length - openCount;

  // Tasks arrive newest meeting first; keep that order per meeting.
  const groups = useMemo(() => {
    const byMeeting = new Map<number, MeetingTask[]>();
    for (const task of tasks) {
      // A task ticked off in the open view lingers there for a moment.
      const visible =
        view === "done" ? task.done : !task.done || justDone.has(task.id);
      if (!visible) continue;
      byMeeting.set(task.meeting_id, [
        ...(byMeeting.get(task.meeting_id) ?? []),
        task,
      ]);
    }
    return [...byMeeting.entries()].flatMap(([meetingId, items]) => {
      const meeting = meetings.find((m) => m.id === meetingId);
      return meeting ? [{ meeting, items }] : [];
    });
  }, [tasks, meetings, view, justDone]);

  const tab = (value: View, label: string, count: number) => ({
    value,
    label,
    badge: (
      <span className="text-[13px] font-normal text-ink-3 tabular-nums">
        {count}
      </span>
    ),
  });

  return (
    <div className="w-full">
      <PageHeader
        title={t("meetings.tasks.title")}
        meta={t("meetings.tasks.openCount", { count: openCount })}
      />
      <UnderlineTabs
        items={[
          tab("open", t("meetings.tasks.tabs.open"), openCount),
          tab("done", t("meetings.tasks.tabs.done"), doneCount),
        ]}
        value={view}
        onChange={setView}
      />

      {loaded && groups.length === 0 && (
        <EmptyState
          className="pt-12"
          icon={<TasksIcon size={22} strokeWidth={1.5} />}
          title={t(`meetings.tasks.empty.${view}.title`)}
          description={t(`meetings.tasks.empty.${view}.description`)}
        />
      )}

      <div className="flex flex-col gap-4">
        <AnimatePresence initial={false}>
          {groups.map(({ meeting, items }) => (
            <ListItem key={meeting.id}>
              <ListCard>
                <button
                  onClick={() => openMeeting(meeting.id)}
                  className="group flex w-full cursor-pointer items-baseline gap-3 bg-wash/60 px-5 py-2.5 text-start"
                >
                  <h2 className="min-w-0 truncate text-[13px] font-medium group-hover:underline group-hover:underline-offset-2">
                    {meetingTitle(meeting, t)}
                  </h2>
                  <span className="ms-auto shrink-0 text-xs text-ink-2">
                    {dayLabel(meeting.started_at, t, i18n.language)}
                  </span>
                </button>
                <AnimatePresence initial={false}>
                  {items.map((task, i) => (
                    <ListItem key={task.id} index={i}>
                      <TaskRow
                        task={task}
                        className="mx-0 rounded-none px-5 py-3"
                      />
                    </ListItem>
                  ))}
                </AnimatePresence>
              </ListCard>
            </ListItem>
          ))}
        </AnimatePresence>
      </div>
    </div>
  );
};
