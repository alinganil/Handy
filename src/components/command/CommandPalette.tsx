import React, { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import {
  AudioLines,
  CornerDownLeft,
  FileText,
  Search,
  Sparkles,
} from "lucide-react";
import { commands } from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { notify } from "@/stores/noticeStore";
import {
  navigateTo,
  onOpenCommandPalette,
  openAskBar,
  openMeeting,
} from "@/lib/navigation";
import { SECTIONS_CONFIG, type SidebarSection } from "../Sidebar";
import { useMeetings } from "../meetings/useMeetings";
import { meetingTitle } from "../meetings/parts";
import { MeetingsIcon } from "../icons/SectionIcons";

interface Item {
  id: string;
  group: "actions" | "pages" | "meetings" | "ask";
  label: string;
  hint?: string;
  icon: React.ElementType;
  run: () => void;
}

const MAX_MEETINGS = 8;

/** ⌘K: jump to any page or meeting, or start something, from the keyboard. */
export const CommandPalette: React.FC = () => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const { settings } = useSettings();
  const { meetings } = useMeetings();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setOpen((now) => !now);
      }
    };
    window.addEventListener("keydown", onKey);
    const stopListening = onOpenCommandPalette(() => setOpen(true));
    return () => {
      window.removeEventListener("keydown", onKey);
      stopListening();
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setIndex(0);
    // After the panel mounts.
    const id = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(id);
  }, [open]);

  const items = useMemo<Item[]>(() => {
    const close = (run: () => void) => () => {
      setOpen(false);
      run();
    };
    const actions: Item[] = [
      {
        id: "start-meeting",
        group: "actions",
        label: t("command.startMeeting"),
        icon: MeetingsIcon,
        run: close(async () => {
          navigateTo("meetings");
          const result = await commands.startMeeting(null);
          if (result.status === "error")
            notify({ title: t("meetings.startFailed"), detail: result.error });
        }),
      },
    ];
    const pages: Item[] = (Object.keys(SECTIONS_CONFIG) as SidebarSection[])
      .filter((id) => SECTIONS_CONFIG[id].enabled(settings))
      .map((id) => ({
        id: `page-${id}`,
        group: "pages",
        label: t(SECTIONS_CONFIG[id].labelKey),
        hint:
          SECTIONS_CONFIG[id].group === "settings"
            ? t("sidebar.settingsGroup")
            : undefined,
        icon: SECTIONS_CONFIG[id].icon,
        run: close(() => navigateTo(id)),
      }));
    const recent: Item[] = meetings.slice(0, 50).map((m) => ({
      id: `meeting-${m.id}`,
      group: "meetings",
      label: meetingTitle(m, t),
      hint: new Date(m.started_at * 1000).toLocaleDateString(),
      icon: FileText,
      run: close(() => openMeeting(m.id)),
    }));
    return [...actions, ...pages, ...recent];
  }, [t, settings, meetings]);

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    // Typed words can always go to Ask Heed, below the matches.
    const ask: Item = {
      id: "ask",
      group: "ask",
      label: t("command.askAbout", { query: query.trim() }),
      icon: Sparkles,
      run: () => {
        setOpen(false);
        openAskBar(query.trim());
      },
    };
    if (!q) {
      return items.filter(
        (item, i, all) =>
          item.group !== "meetings" ||
          all.slice(0, i).filter((x) => x.group === "meetings").length <
            MAX_MEETINGS,
      );
    }
    // Prefix matches first, then anywhere in the label.
    const score = (label: string) => {
      const l = label.toLowerCase();
      if (l.startsWith(q)) return 0;
      if (l.split(/\s+/).some((w) => w.startsWith(q))) return 1;
      return l.includes(q) ? 2 : -1;
    };
    // Groups stay together, in their usual order; best matches lead each.
    const order: Item["group"][] = ["actions", "pages", "meetings"];
    const matches = items
      .map((item) => ({ item, s: score(item.label) }))
      .filter(({ s }) => s >= 0)
      .sort(
        (a, b) =>
          order.indexOf(a.item.group) - order.indexOf(b.item.group) ||
          a.s - b.s,
      )
      .map(({ item }) => item);
    return [...matches, ask];
  }, [items, query, t]);

  useEffect(() => setIndex(0), [query]);
  useEffect(() => {
    listRef.current
      ?.querySelector<HTMLElement>(`[data-index="${index}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [index]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      setOpen(false);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setIndex((i) => Math.min(i + 1, shown.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setIndex((i) => Math.max(i - 1, 0));
    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      shown[index]?.run();
    }
  };

  const groupLabel: Record<Item["group"], string> = {
    actions: t("command.groups.actions"),
    pages: t("command.groups.pages"),
    meetings: t("command.groups.meetings"),
    ask: t("command.groups.ask"),
  };

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          className="fixed inset-0 z-[70] flex justify-center bg-black/25 pt-[14vh]"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.12 }}
          onMouseDown={(e) => e.target === e.currentTarget && setOpen(false)}
        >
          <motion.div
            role="dialog"
            aria-modal="true"
            aria-label={t("command.label")}
            initial={reduce ? false : { opacity: 0, scale: 0.98, y: -4 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={reduce ? { opacity: 0 } : { opacity: 0, scale: 0.98 }}
            transition={{ duration: 0.14, ease: [0.2, 0, 0, 1] }}
            onKeyDown={onKeyDown}
            className="flex h-fit max-h-[400px] w-[520px] max-w-[calc(100vw-48px)] flex-col overflow-hidden rounded-xl bg-[color-mix(in_srgb,var(--color-background),white_5%)] shadow-3"
          >
            <label className="flex h-12 shrink-0 items-center gap-2.5 border-b border-line px-4">
              <Search size={16} strokeWidth={1.75} className="text-ink-3" />
              <input
                ref={inputRef}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("command.placeholder")}
                role="combobox"
                aria-expanded="true"
                aria-controls="command-list"
                aria-activedescendant={
                  shown[index] ? `command-${shown[index].id}` : undefined
                }
                className="min-w-0 flex-1 bg-transparent text-[15px] placeholder:text-ink-3 focus:outline-none"
              />
              <kbd className="rounded-[4px] border border-line px-1.5 text-[11px] text-ink-3">
                {t("command.esc")}
              </kbd>
            </label>
            <div
              ref={listRef}
              id="command-list"
              role="listbox"
              className="min-h-0 flex-1 overflow-y-auto p-1.5"
            >
              {shown.every((item) => item.group === "ask") && (
                <p className="px-3 py-6 text-center text-[13px] text-ink-2">
                  {t("command.empty")}
                </p>
              )}
              {shown.map((item, i) => {
                const Icon = item.icon;
                const active = i === index;
                const first = i === 0 || shown[i - 1].group !== item.group;
                return (
                  <React.Fragment key={item.id}>
                    {first && (
                      <p className="px-2.5 pt-2 pb-1 text-xs font-medium text-ink-3">
                        {groupLabel[item.group]}
                      </p>
                    )}
                    <div
                      id={`command-${item.id}`}
                      role="option"
                      aria-selected={active}
                      data-index={i}
                      onMouseMove={() => !active && setIndex(i)}
                      onClick={item.run}
                      className={`flex h-9 cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-[13px] ${
                        active ? "bg-wash text-text" : "text-ink-2"
                      }`}
                    >
                      <Icon size={16} strokeWidth={1.75} className="shrink-0" />
                      <span className="min-w-0 flex-1 truncate text-text">
                        {item.label}
                      </span>
                      {item.hint && (
                        <span className="shrink-0 text-xs text-ink-3">
                          {item.hint}
                        </span>
                      )}
                      {active && (
                        <CornerDownLeft
                          size={14}
                          strokeWidth={1.75}
                          className="shrink-0 text-ink-3"
                        />
                      )}
                    </div>
                  </React.Fragment>
                );
              })}
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
};
