import React from "react";
import { useTranslation } from "react-i18next";
import { motion } from "motion/react";
import {
  Check,
  Cog,
  Cpu,
  FlaskConical,
  Info,
  PenLine,
  Search,
  Sparkles,
  SlidersHorizontal,
} from "lucide-react";
import {
  DictionaryIcon,
  HistoryIcon,
  HomeIcon,
  MeetingsIcon,
  SnippetsIcon,
  StyleIcon,
  TasksIcon,
  TransformsIcon,
} from "./icons/SectionIcons";
import { HeedTile } from "./icons/HeedMark";
import { useSettings } from "../hooks/useSettings";
import {
  GeneralSettings,
  AdvancedSettings,
  HistorySettings,
  AboutSettings,
  PostProcessingSettings,
  ModelsSettings,
} from "./settings";
import { HomePage } from "./home/HomePage";
import { DictionaryPage } from "./dictionary/DictionaryPage";
import { SnippetsPage } from "./snippets/SnippetsPage";
import { StylePage } from "./style/StylePage";
import { TransformsPage } from "./transforms/TransformsPage";
import { useLastChangeShortcut } from "./transforms/useTransforms";
import { MeetingsPage } from "./meetings/MeetingsPage";
import { TasksPage } from "./meetings/TasksPage";
import {
  useActiveMeeting,
  useAllTasks,
  useMeetings,
} from "./meetings/useMeetings";
import { useDictationStats } from "./home/useDictationStats";
import { openAskBar, openCommandPalette } from "../lib/navigation";
import type { AppSettings } from "@/bindings";

export type SidebarSection = keyof typeof SECTIONS_CONFIG;

interface SectionConfig {
  labelKey: string;
  /** A section icon, or a lucide icon for the settings pages. */
  icon: React.ElementType;
  group: "work" | "settings";
  /** `null` when App renders the section itself (Debug, with its handlers). */
  component: React.ComponentType | null;
  enabled: (settings: AppSettings | null) => boolean;
}

const always = () => true;

export const SECTIONS_CONFIG = {
  home: {
    labelKey: "sidebar.home",
    icon: HomeIcon,
    group: "work",
    component: HomePage,
    enabled: always,
  },
  meetings: {
    labelKey: "sidebar.meetings",
    icon: MeetingsIcon,
    group: "work",
    component: MeetingsPage,
    enabled: always,
  },
  tasks: {
    labelKey: "sidebar.tasks",
    icon: TasksIcon,
    group: "work",
    component: TasksPage,
    enabled: always,
  },
  dictionary: {
    labelKey: "sidebar.dictionary",
    icon: DictionaryIcon,
    group: "work",
    component: DictionaryPage,
    enabled: always,
  },
  snippets: {
    labelKey: "sidebar.snippets",
    icon: SnippetsIcon,
    group: "work",
    component: SnippetsPage,
    enabled: always,
  },
  style: {
    labelKey: "sidebar.style",
    icon: StyleIcon,
    group: "work",
    component: StylePage,
    enabled: always,
  },
  transforms: {
    labelKey: "sidebar.transforms",
    icon: TransformsIcon,
    group: "work",
    component: TransformsPage,
    enabled: always,
  },
  history: {
    labelKey: "sidebar.history",
    icon: HistoryIcon,
    group: "work",
    component: HistorySettings,
    enabled: always,
  },
  general: {
    labelKey: "sidebar.general",
    icon: SlidersHorizontal,
    group: "settings",
    component: GeneralSettings,
    enabled: always,
  },
  models: {
    labelKey: "sidebar.models",
    icon: Cpu,
    group: "settings",
    component: ModelsSettings,
    enabled: always,
  },
  postprocessing: {
    labelKey: "sidebar.postProcessing",
    icon: PenLine,
    group: "settings",
    component: PostProcessingSettings,
    enabled: (settings) => settings?.post_process_enabled ?? false,
  },
  advanced: {
    labelKey: "sidebar.advanced",
    icon: Cog,
    group: "settings",
    component: AdvancedSettings,
    enabled: always,
  },
  debug: {
    labelKey: "sidebar.debug",
    icon: FlaskConical,
    group: "settings",
    component: null,
    enabled: (settings) => settings?.debug_mode ?? false,
  },
  about: {
    labelKey: "sidebar.about",
    icon: Info,
    group: "settings",
    component: AboutSettings,
    enabled: always,
  },
} as const satisfies Record<string, SectionConfig>;

/** First-run checklist; each step reads real state and hides once all pass. */
const SetupCard: React.FC<{
  onSectionChange: (section: SidebarSection) => void;
  meetingCount: number;
}> = ({ onSectionChange, meetingCount }) => {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const stats = useDictationStats();
  if (!settings || !stats) return null;

  const steps: { key: string; done: boolean; section: SidebarSection }[] = [
    {
      key: "dictate",
      done: stats.total_words > 0,
      section: "home",
    },
    {
      key: "dictionary",
      done: (settings.custom_words?.length ?? 0) > 0,
      section: "dictionary",
    },
    { key: "meeting", done: meetingCount > 0, section: "meetings" },
    {
      key: "cleanup",
      done: settings.post_process_enabled ?? false,
      section: settings.post_process_enabled ? "postprocessing" : "advanced",
    },
  ];
  const done = steps.filter((step) => step.done).length;
  if (done === steps.length) return null;

  return (
    <div className="mt-3 rounded-[12px] border border-line bg-background p-3 shadow-1">
      <p className="text-[12.5px] font-semibold">{t("sidebar.setup.title")}</p>
      <div
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={steps.length}
        aria-valuenow={done}
        aria-label={t("sidebar.setup.progress", {
          done,
          total: steps.length,
        })}
        className="mt-2 h-1 overflow-hidden rounded-full bg-line"
      >
        <motion.div
          className="h-full rounded-full bg-logo-primary"
          initial={false}
          animate={{ width: `${(done / steps.length) * 100}%` }}
          transition={{ duration: 0.4, ease: [0.22, 1, 0.36, 1] }}
        />
      </div>
      <ul className="mt-2 -mx-1.5">
        {steps.map((step) => (
          <li key={step.key}>
            <button
              onClick={() => onSectionChange(step.section)}
              className={`flex w-full cursor-pointer items-center gap-2 rounded-md px-1.5 py-1 text-start text-[12.5px] transition-colors duration-100 hover:bg-wash ${
                step.done ? "text-ink-3" : "text-text"
              }`}
            >
              {step.done ? (
                <span className="grid size-4 shrink-0 place-items-center rounded-full bg-accent-wash text-logo-primary">
                  <Check size={10} strokeWidth={2.5} />
                </span>
              ) : (
                <span className="size-4 shrink-0 rounded-full border-[1.5px] border-line-strong" />
              )}
              <span className="min-w-0 truncate">
                {t(`sidebar.setup.${step.key}`)}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
};

interface SidebarProps {
  activeSection: SidebarSection;
  onSectionChange: (section: SidebarSection) => void;
}

export const Sidebar: React.FC<SidebarProps> = ({
  activeSection,
  onSectionChange,
}) => {
  const { t } = useTranslation();
  const { settings } = useSettings();
  useLastChangeShortcut();
  const recording = useActiveMeeting() !== null;
  const { meetings } = useMeetings();
  const { tasks } = useAllTasks();
  const counts: Partial<Record<SidebarSection, number>> = {
    meetings: meetings.length,
    tasks: tasks.filter((task) => !task.done).length,
  };
  const isMac = document.documentElement.dataset.platform === "macos";

  const sections = (Object.keys(SECTIONS_CONFIG) as SidebarSection[])
    .map((id) => ({ id, ...SECTIONS_CONFIG[id] }))
    .filter((section) => section.enabled(settings));

  const row = (section: (typeof sections)[number]) => {
    const Icon = section.icon;
    const active = activeSection === section.id;
    return (
      <button
        key={section.id}
        onClick={() => onSectionChange(section.id)}
        aria-current={active ? "page" : undefined}
        style={
          active
            ? ({
                "--icon-dot": "var(--color-logo-primary)",
              } as React.CSSProperties)
            : undefined
        }
        className={`group relative h-7 px-2 flex items-center gap-2 rounded-md text-[13px] font-medium cursor-pointer transition-colors duration-100 ${
          active ? "text-text" : "text-ink-2 hover:bg-wash hover:text-text"
        }`}
      >
        {active && (
          <motion.span
            layoutId="nav-active"
            transition={{ duration: 0.2, ease: [0.2, 0, 0, 1] }}
            className="absolute inset-0 rounded-md bg-wash"
          />
        )}
        <Icon size={16} strokeWidth={1.75} className="relative shrink-0" />
        <span className="relative truncate" title={t(section.labelKey)}>
          {t(section.labelKey)}
        </span>
        {section.id === "meetings" && recording ? (
          <span className="relative ms-auto size-1.5 shrink-0 rounded-full bg-rec animate-breathe" />
        ) : (
          !!counts[section.id] && (
            <span className="relative ms-auto text-xs font-normal text-ink-3 tabular-nums">
              {counts[section.id]}
            </span>
          )
        )}
      </button>
    );
  };

  return (
    <nav className="heed-sidebar w-[204px] h-full shrink-0 flex flex-col bg-sidebar">
      <div
        data-tauri-drag-region
        className="heed-sidebar-header h-12 px-3 flex items-center gap-2"
      >
        <HeedTile size={20} radius={5} />
        {/* eslint-disable-next-line i18next/no-literal-string */}
        <span className="heed-display text-[17px] leading-none">Heed</span>
      </div>
      <div className="min-h-0 px-2 pb-3 flex flex-col gap-px overflow-y-auto">
        <button
          onClick={openCommandPalette}
          className="mb-1 h-7 px-2 flex items-center gap-2 rounded-md text-[13px] font-medium text-ink-2 cursor-pointer transition-colors duration-100 hover:bg-wash hover:text-text"
        >
          <Search size={16} strokeWidth={1.75} className="shrink-0" />
          <span className="flex-1 truncate text-start">
            {t("sidebar.search")}
          </span>
          <kbd className="shrink-0 font-ui text-[11px] text-ink-3">
            {isMac ? "⌘K" : "Ctrl K"}
          </kbd>
        </button>
        <button
          onClick={() => openAskBar()}
          className="mb-1 h-7 px-2 flex items-center gap-2 rounded-md text-[13px] font-medium text-ink-2 cursor-pointer transition-colors duration-100 hover:bg-wash hover:text-text"
        >
          <Sparkles size={16} strokeWidth={1.75} className="shrink-0" />
          <span className="flex-1 truncate text-start">{t("sidebar.ask")}</span>
          <kbd className="shrink-0 font-ui text-[11px] text-ink-3">
            {isMac ? "⌘J" : "Ctrl J"}
          </kbd>
        </button>
        {sections.filter((s) => s.group === "work").map(row)}
        <SetupCard
          onSectionChange={onSectionChange}
          meetingCount={meetings.length}
        />
        <p className="mt-4 px-2 h-6 flex items-center text-xs font-medium text-ink-3">
          {t("sidebar.settingsGroup")}
        </p>
        {sections.filter((s) => s.group === "settings").map(row)}
      </div>
    </nav>
  );
};
