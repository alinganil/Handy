import React, {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { animate, useReducedMotion } from "motion/react";
import { Lock, Trash2 } from "lucide-react";
import { commands, type DeviceUsage, type StorageUsage } from "@/bindings";
import { Button } from "@/components/ui/Button";
import { Tooltip } from "@/components/ui/Tooltip";
import { allocateBlocks, METER_BLOCKS } from "@/lib/meter/blocks";
import { formatBytes } from "@/lib/utils/format";
import { getTranslatedModelName } from "@/lib/utils/modelTranslation";
import { useModelStore } from "@/stores/modelStore";
import { useModelsLocked } from "@/stores/transcriptionJobsStore";
import { BlockMeter, type MeterSegment } from "./BlockMeter";
import type { LoadState } from "./useModelLoadState";

/** Milliseconds per block while the storage scan tallies Heed's own data. */
const SCAN_STAGGER = 48;
/** Free space fills fast once the scan is done: it isn't being counted. */
const FREE_STAGGER = 7;

const APP_COLOR = "var(--meter-amber)";
const RECORDINGS_COLOR = "var(--meter-vermilion)";
const HISTORY_COLOR = "var(--meter-amber)";
const FREE_COLOR = "var(--meter-free)";

/** Each downloaded model gets its own shade of indigo, strongest first. */
const modelShade = (i: number) =>
  `color-mix(in oklab, var(--meter-indigo) ${Math.max(30, 100 - i * 18)}%, var(--color-background))`;

/** A number that counts from where it was to `target`. With reduced motion it
 * jumps straight there. */
function useCountUp(target: number, delayMs: number, durationMs: number) {
  const reduce = useReducedMotion();
  const [value, setValue] = useState(reduce ? target : 0);
  const current = useRef(value);
  useEffect(() => {
    if (reduce) {
      current.current = target;
      setValue(target);
      return;
    }
    const controls = animate(current.current, target, {
      delay: delayMs / 1000,
      duration: Math.max(0.2, durationMs / 1000),
      ease: [0.22, 1, 0.36, 1],
      onUpdate: (v) => {
        current.current = v;
        setValue(v);
      },
    });
    return () => controls.stop();
    // Only a new target restarts the count; timing applies to that run.
  }, [target, reduce]);
  return value;
}

const Swatch: React.FC<{ color: string }> = ({ color }) => (
  <span
    aria-hidden="true"
    className="inline-block size-[9px] shrink-0 rounded-[3px]"
    style={{ background: color }}
  />
);

const SectionHead: React.FC<{
  title: string;
  aside?: React.ReactNode;
}> = ({ title, aside }) => (
  <div className="mb-2.5 flex items-baseline justify-between gap-3">
    <h3 className="text-[12px] font-semibold text-ink-2">{title}</h3>
    {aside && (
      <span className="text-[12px] tabular-nums text-ink-3">{aside}</span>
    )}
  </div>
);

interface MemoryProps {
  state: LoadState;
  modelName: string | null;
  online: boolean;
}

/** RAM Heed and its model hold, against the machine's total. When the model
 * is offloaded its blocks crumble, and the figures change once they're gone. */
const MemoryMeter: React.FC<MemoryProps> = ({ state, modelName, online }) => {
  const { t } = useTranslation();
  const [usage, setUsage] = useState<DeviceUsage | null>(null);
  const [shown, setShown] = useState<DeviceUsage | null>(null);

  // Read again whenever the model settles in or out of memory.
  const settledState = state === "ready" || state === "offloaded";
  useEffect(() => {
    if (!settledState) return;
    let live = true;
    commands
      .getDeviceUsage()
      .then((u) => live && setUsage(u))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [settledState, state]);

  const modelBytes = (u: DeviceUsage | null) => {
    if (!u?.loaded_model_id) return { bytes: 0, estimated: false };
    if (u.engine_memory) return { bytes: u.engine_memory, estimated: false };
    return { bytes: u.loaded_model_size ?? 0, estimated: true };
  };

  const live = modelBytes(usage);
  const total = usage?.total_memory ?? 0;
  const appBytes = usage?.app_memory ?? 0;
  const counts = allocateBlocks(
    [appBytes, live.bytes, Math.max(0, total - appBytes - live.bytes)],
    METER_BLOCKS,
  );
  const segments: MeterSegment[] = [
    { key: "app", count: counts[0], color: APP_COLOR },
    { key: "model", count: counts[1], color: "var(--meter-indigo)" },
  ];

  // The figures follow at once, except when the model leaves memory: then
  // they wait for its blocks to finish crumbling.
  const modelLeaving = counts[1] === 0 && modelBytes(shown).bytes > 0;
  useEffect(() => {
    if (usage && !modelLeaving) setShown(usage);
  }, [usage, modelLeaving]);

  const settled = modelBytes(shown);
  const headline = (shown?.app_memory ?? 0) + settled.bytes;

  if (!usage || !total) {
    return (
      <section>
        <SectionHead title={t("modelControl.memory.title")} />
        <p className="text-[12.5px] text-ink-3">
          {usage ? t("modelControl.memory.unavailable") : " "}
        </p>
      </section>
    );
  }

  return (
    <section>
      <SectionHead
        title={t("modelControl.memory.title")}
        aside={t("modelControl.memory.ofTotal", {
          total: formatBytes(total),
        })}
      />
      <p className="mb-3 font-display text-[28px] leading-none tracking-[-0.01em] tabular-nums text-text">
        {formatBytes(headline)}
      </p>
      <BlockMeter
        blocks={METER_BLOCKS}
        segments={segments}
        stagger={28}
        onSettled={() => setShown(usage)}
        label={t("modelControl.memory.meterLabel", {
          used: formatBytes(appBytes + live.bytes),
          total: formatBytes(total),
        })}
      />
      <ul className="mt-3 flex flex-col gap-1.5 text-[12.5px]">
        {/* An online model holds no memory here; say nothing about it. */}
        {!(online && settled.bytes === 0) && (
          <li className="flex items-center gap-2">
            <Swatch color="var(--meter-indigo)" />
            <span className="min-w-0 flex-1 truncate text-text">
              {(!online && modelName) || t("modelControl.memory.model")}
            </span>
            <span className="tabular-nums text-ink-2">
              {settled.bytes > 0
                ? settled.estimated
                  ? t("modelControl.memory.estimate", {
                      size: formatBytes(settled.bytes),
                    })
                  : formatBytes(settled.bytes)
                : t("modelControl.memory.notLoaded")}
            </span>
          </li>
        )}
        {shown?.app_memory != null && (
          <li className="flex items-center gap-2">
            <Swatch color={APP_COLOR} />
            <span className="min-w-0 flex-1 truncate text-text">
              {t("modelControl.memory.app")}
            </span>
            <span className="tabular-nums text-ink-2">
              {formatBytes(shown.app_memory)}
            </span>
          </li>
        )}
      </ul>
    </section>
  );
};

/** One row of the storage legend, its size counting up during the scan. */
const StorageRow: React.FC<{
  color: string;
  label: string;
  bytes: number;
  countDelay: number;
  countDuration: number;
  muted?: boolean;
  action?: React.ReactNode;
  asking?: React.ReactNode;
}> = ({
  color,
  label,
  bytes,
  countDelay,
  countDuration,
  muted,
  action,
  asking,
}) => {
  const value = useCountUp(bytes, countDelay, countDuration);
  return (
    <li className="group flex min-h-7 items-center gap-2 text-[12.5px]">
      <Swatch color={color} />
      {asking ?? (
        <>
          <span
            className={`min-w-0 flex-1 truncate ${muted ? "text-ink-2" : "text-text"}`}
          >
            {label}
          </span>
          <span className="tabular-nums text-ink-2">{formatBytes(value)}</span>
          <span className="grid w-6 shrink-0 place-items-center">{action}</span>
        </>
      )}
    </li>
  );
};

interface StorageProps {
  selectedId: string;
  state: LoadState;
}

/** Disk Heed uses by kind, and the free space beside it. Opening the panel
 * runs a quick scan: blocks fill kind by kind while each size counts up.
 * Deleting a model crumbles its blocks. */
const StorageMeter: React.FC<StorageProps> = ({ selectedId, state }) => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const models = useModelStore((s) => s.models);
  const locked = useModelsLocked();
  const [usage, setUsage] = useState<StorageUsage | null>(null);
  const [failed, setFailed] = useState(false);
  // After the first scan, changes fill without the scan's pace.
  const [scanned, setScanned] = useState(false);
  const [asking, setAsking] = useState<string | null>(null);
  const [removing, setRemoving] = useState<Set<string>>(new Set());

  const refresh = useCallback(async () => {
    try {
      const result = await commands.getStorageUsage();
      if (result.status === "ok") {
        setUsage(result.data);
        setFailed(false);
      } else setFailed(true);
    } catch {
      setFailed(true);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const rows = useMemo(() => {
    if (!usage) return [];
    const out: {
      key: string;
      label: string;
      bytes: number;
      color: string;
      modelId?: string;
      free?: boolean;
    }[] = usage.models
      .filter((m) => !removing.has(m.id))
      .map((m, i) => {
        const info = models.find((x) => x.id === m.id);
        return {
          key: `model:${m.id}`,
          label: info ? getTranslatedModelName(info, t) : m.name,
          bytes: m.bytes,
          color: modelShade(i),
          modelId: m.id,
        };
      });
    out.push(
      {
        key: "recordings",
        label: t("modelControl.storage.recordings"),
        bytes: usage.recordings,
        color: RECORDINGS_COLOR,
      },
      {
        key: "history",
        label: t("modelControl.storage.history"),
        bytes: usage.history,
        color: HISTORY_COLOR,
      },
    );
    if (usage.free != null)
      out.push({
        key: "free",
        label: t("modelControl.storage.free"),
        bytes: usage.free,
        color: FREE_COLOR,
        free: true,
      });
    return out;
  }, [usage, removing, models, t]);

  const counts = allocateBlocks(
    rows.map((r) => r.bytes),
    METER_BLOCKS,
  );
  const pace = (free?: boolean) =>
    reduce ? 0 : !scanned ? (free ? FREE_STAGGER : SCAN_STAGGER) : 24;
  const segments: MeterSegment[] = rows.map((r, i) => ({
    key: r.key,
    count: counts[i],
    color: r.color,
    stagger: pace(r.free),
  }));
  // When each row's blocks start and finish filling, for its count-up.
  const timing = rows.reduce<{ start: number; length: number }[]>(
    (acc, r, i) => {
      const start = acc.length
        ? acc[acc.length - 1].start + acc[acc.length - 1].length
        : 0;
      acc.push({ start, length: counts[i] * pace(r.free) });
      return acc;
    },
    [],
  );

  const used = rows.filter((r) => !r.free).reduce((a, r) => a + r.bytes, 0);

  const remove = async (modelId: string) => {
    setAsking(null);
    setRemoving((s) => new Set(s).add(modelId));
    await useModelStore.getState().deleteModel(modelId);
    await refresh();
    setRemoving((s) => {
      const next = new Set(s);
      next.delete(modelId);
      return next;
    });
  };

  if (failed && !usage)
    return (
      <section>
        <SectionHead title={t("modelControl.storage.title")} />
        <p className="text-[12.5px] text-ink-3">
          {t("modelControl.storage.unavailable")}
        </p>
      </section>
    );

  return (
    <section>
      <SectionHead
        title={t("modelControl.storage.title")}
        aside={
          !usage
            ? t("modelControl.storage.scanning")
            : usage.volume_total != null && usage.free != null
              ? t("modelControl.storage.freeOf", {
                  free: formatBytes(usage.free),
                  total: formatBytes(usage.volume_total),
                })
              : undefined
        }
      />
      <BlockMeter
        blocks={METER_BLOCKS}
        segments={segments}
        delay={scanned ? 0 : 120}
        onSettled={() => usage && setScanned(true)}
        label={t("modelControl.storage.meterLabel", {
          used: formatBytes(used),
          free: formatBytes(usage?.free ?? 0),
        })}
      />
      <ul className="mt-3 flex flex-col">
        {rows.map((r, i) => {
          const loadedHere =
            r.modelId === selectedId &&
            (state === "ready" || state === "loading" || state === "unloading");
          const blocked = loadedHere || (locked && r.modelId === selectedId);
          const deleteLabel = r.modelId
            ? t("settings.models.deleteModel", { name: r.label })
            : "";
          const action = r.modelId ? (
            blocked ? (
              <Tooltip
                text={
                  loadedHere
                    ? t("modelControl.storage.offloadFirst")
                    : t("modelSelector.lockedWhileTranscribing")
                }
                placement="below"
              >
                <button
                  type="button"
                  aria-label={deleteLabel}
                  aria-disabled="true"
                  className="grid size-6 cursor-default place-items-center rounded-[6px] text-ink-3"
                >
                  <Lock className="size-[12px]" aria-hidden="true" />
                </button>
              </Tooltip>
            ) : (
              <button
                type="button"
                aria-label={deleteLabel}
                title={deleteLabel}
                onClick={() => setAsking(r.modelId ?? null)}
                className="grid size-6 cursor-pointer place-items-center rounded-[6px] text-ink-3 opacity-50 transition-opacity hover:bg-wash hover:text-text group-hover:opacity-100 focus-visible:opacity-100 focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary"
              >
                <Trash2 className="size-[13px]" aria-hidden="true" />
              </button>
            )
          ) : null;
          const ask =
            asking && asking === r.modelId ? (
              <div
                className="flex min-w-0 flex-1 items-center gap-2"
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.stopPropagation();
                    setAsking(null);
                  }
                }}
              >
                <span className="min-w-0 flex-1 text-text">
                  {t(
                    r.modelId === selectedId
                      ? "settings.models.deleteAskActive"
                      : "settings.models.deleteAsk",
                    { name: r.label, size: formatBytes(r.bytes) },
                  )}
                </span>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => setAsking(null)}
                >
                  {t("settings.models.cancel")}
                </Button>
                <Button
                  variant="danger"
                  size="sm"
                  autoFocus
                  onClick={() => r.modelId && void remove(r.modelId)}
                >
                  {t("common.delete")}
                </Button>
              </div>
            ) : undefined;
          return (
            <StorageRow
              key={r.key}
              color={r.color}
              label={r.label}
              bytes={usage ? r.bytes : 0}
              countDelay={scanned ? 0 : 120 + timing[i].start}
              countDuration={scanned ? 300 : Math.max(240, timing[i].length)}
              muted={r.free}
              action={action}
              asking={ask}
            />
          );
        })}
      </ul>
    </section>
  );
};

/** The model control's panel: memory, then storage. */
export const UsagePanel: React.FC<{
  state: LoadState;
  selectedId: string;
  modelName: string | null;
  online: boolean;
}> = ({ state, selectedId, modelName, online }) => (
  <div className="flex flex-col gap-5">
    <MemoryMeter state={state} modelName={modelName} online={online} />
    <div className="h-px bg-line" />
    <StorageMeter selectedId={selectedId} state={state} />
  </div>
);
