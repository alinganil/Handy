import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, events, type AppUsage } from "@/bindings";
import { Panel } from "@/components/ui/Surface";
import { AppIcon } from "@/components/shared/AppIcon";

const TOP_APPS = 5;

/** The apps with the most dictated words over `days`, refreshed whenever
 * History changes. */
const useAppUsage = (days: number | null) => {
  const [apps, setApps] = useState<AppUsage[] | null>(null);
  useEffect(() => {
    let live = true;
    const load = () =>
      commands.getAppUsage(days, TOP_APPS).then((r) => {
        if (live && r.status === "ok") setApps(r.data);
      });
    load();
    const unlisten = events.historyUpdatePayload.listen(load);
    return () => {
      live = false;
      unlisten.then((fn) => fn());
    };
  }, [days]);
  return apps;
};

/** "Where you dictate": the top apps by words, each with a bar scaled to
 * the first. Follows the range picked under the Heed card. */
export const AppUsagePanel: React.FC<{ days: number | null }> = ({ days }) => {
  const { t, i18n } = useTranslation();
  const apps = useAppUsage(days);
  const compact = new Intl.NumberFormat(i18n.language, {
    notation: "compact",
    maximumFractionDigits: 1,
  });
  const max = Math.max(1, ...(apps ?? []).map((a) => a.words));

  return (
    <Panel>
      <h2 className="mb-3 text-[13.5px] font-semibold">
        {t("home.apps.title")}
      </h2>
      {apps && apps.length === 0 ? (
        <p className="text-[13px] text-ink-2">{t("home.apps.empty")}</p>
      ) : (
        <ul className="flex flex-col gap-2.5">
          {(apps ?? []).map((app) => (
            <li
              key={app.app_id}
              className="flex items-center gap-2.5"
              title={t("home.apps.words", { count: app.words })}
            >
              <AppIcon appId={app.app_id} name={app.app_name} size={20} />
              <div className="min-w-0 flex-1">
                <div className="flex items-baseline justify-between gap-2">
                  <span className="truncate text-[13px] font-medium">
                    {app.app_name}
                  </span>
                  <span className="shrink-0 text-[11.5px] text-ink-3 tabular-nums">
                    {compact.format(app.words)}
                  </span>
                </div>
                <div className="mt-1 h-[3px] overflow-hidden rounded-full bg-line">
                  <div
                    className="h-full rounded-full bg-logo-primary transition-[width] duration-300 ease-out"
                    style={{ width: `${(app.words / max) * 100}%` }}
                  />
                </div>
              </div>
            </li>
          ))}
        </ul>
      )}
    </Panel>
  );
};
