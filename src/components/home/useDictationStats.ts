import { useEffect, useState } from "react";
import { commands, events, type DictationStats } from "@/bindings";

/** Dictation totals over the last `days` days, or all time by default.
 * Refreshed whenever History changes. */
export const useDictationStats = (days: number | null = null) => {
  const [stats, setStats] = useState<DictationStats | null>(null);
  useEffect(() => {
    const load = () =>
      commands.getDictationStats(days).then((r) => {
        if (r.status === "ok") setStats(r.data);
      });
    load();
    const unlisten = events.historyUpdatePayload.listen(load);
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [days]);
  return stats;
};
