import { useCallback, useEffect, useState } from "react";
import {
  commands,
  events,
  type Meeting,
  type MeetingDetail,
  type MeetingTask,
} from "@/bindings";

// Runs `load` now and again whenever the backend reports a meeting change.
const useLiveQuery = <T>(load: () => Promise<T | null>, initial: T) => {
  const [data, setData] = useState<T>(initial);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    let cancelled = false;
    const refresh = () =>
      load().then((value) => {
        if (cancelled || value === null) return;
        setData(value);
        setLoaded(true);
      });

    refresh();
    const unlisten = events.meetingsChanged.listen(refresh);
    return () => {
      cancelled = true;
      unlisten.then((fn) => fn());
    };
  }, [load]);

  return { data, loaded };
};

const unwrap = <T>(
  result: { status: "ok"; data: T } | { status: "error"; error: string },
): T | null => {
  if (result.status === "ok") return result.data;
  console.error(result.error);
  return null;
};

export const useMeetings = () => {
  const load = useCallback(
    async () => unwrap(await commands.listMeetings()),
    [],
  );
  const { data, loaded } = useLiveQuery<Meeting[]>(load, []);
  return { meetings: data, loaded };
};

export const useMeetingDetail = (id: number) => {
  const load = useCallback(
    async () => unwrap(await commands.getMeeting(id)),
    [id],
  );
  return useLiveQuery<MeetingDetail | null>(load, null).data;
};

export const useAllTasks = () => {
  const load = useCallback(
    async () => unwrap(await commands.listMeetingTasks()),
    [],
  );
  const { data, loaded } = useLiveQuery<MeetingTask[]>(load, []);
  return { tasks: data, loaded };
};

export const useActiveMeeting = () => {
  const load = useCallback(
    async () => ({ meeting: await commands.getActiveMeeting() }),
    [],
  );
  return useLiveQuery<{ meeting: Meeting | null }>(load, { meeting: null }).data
    .meeting;
};

// Microphone level while recording, 0 to 1.
export const useMeetingLevel = (recording: boolean) => {
  const [level, setLevel] = useState(0);

  useEffect(() => {
    if (!recording) {
      setLevel(0);
      return;
    }
    const unlisten = events.meetingLevel.listen(({ payload }) =>
      setLevel(payload.level),
    );
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [recording]);

  return level;
};
