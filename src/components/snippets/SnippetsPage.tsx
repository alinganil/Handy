import React, { useEffect, useMemo, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { save } from "@tauri-apps/plugin-dialog";
import { ArrowRight, Download, Pencil, Plus, Search, X } from "lucide-react";
import { SnippetsIcon } from "../icons/SectionIcons";
import { EmptyState } from "../meetings/parts";
import { HeroCard, HeroEmphasis } from "../ui/HeroCard";
import {
  IconButton,
  InkButton,
  ListCard,
  ListRow,
  PageHeader,
} from "../ui/Surface";
import { commands, type Snippet } from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { isComposingKeyEvent } from "@/lib/utils/keyboard";
import { notify } from "@/stores/noticeStore";
import { useSettingsStore } from "@/stores/settingsStore";

const MAX_TRIGGER = 80;
/** Search shows up once the list is longer than this. */
const SEARCH_AFTER = 8;
const EASE = [0.22, 1, 0.36, 1] as const;
const NO_SNIPPETS: Snippet[] = [];
const EXAMPLES = ["link", "standup", "address"] as const;

/** How matching reads a trigger: words run together, any case. Mirrors
 * `trigger_key` in snippets.rs, which has the final say. */
const keyOf = (trigger: string) =>
  trigger
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean)
    .join("");

const setSnippets = (snippets: Snippet[]) =>
  useSettingsStore.setState((state) => ({
    settings: state.settings ? { ...state.settings, snippets } : null,
  }));

interface Draft {
  trigger: string;
  expansion: string;
}

/** The trigger and text fields, for adding a snippet or editing one. */
const SnippetEditor: React.FC<{
  initial: Draft;
  /** Whether another snippet already has this trigger. */
  isTaken: (trigger: string) => boolean;
  onSave: (draft: Draft) => Promise<boolean>;
  onCancel: () => void;
}> = ({ initial, isTaken, onSave, onCancel }) => {
  const { t } = useTranslation();
  const [draft, setDraft] = useState(initial);
  const [saving, setSaving] = useState(false);
  const textRef = useRef<HTMLTextAreaElement>(null);
  const taken = keyOf(draft.trigger) !== "" && isTaken(draft.trigger);
  const ready =
    keyOf(draft.trigger) !== "" && draft.expansion.trim() !== "" && !taken;

  useEffect(() => {
    // Prefilled from an example: the text is what's left to write.
    if (initial.trigger && !initial.expansion) textRef.current?.focus();
  }, [initial]);

  const submit = async () => {
    if (!ready || saving) return;
    setSaving(true);
    const saved = await onSave(draft);
    setSaving(false);
    if (!saved) textRef.current?.focus();
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (isComposingKeyEvent(e.nativeEvent)) return;
    if (e.key === "Escape") {
      e.preventDefault();
      onCancel();
    } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void submit();
    }
  };

  return (
    <div className="flex flex-col gap-2 bg-wash/60 px-5 py-4">
      <input
        autoFocus={!initial.trigger}
        value={draft.trigger}
        onChange={(e) => setDraft({ ...draft, trigger: e.target.value })}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.metaKey && !e.ctrlKey) {
            e.preventDefault();
            textRef.current?.focus();
            return;
          }
          onKeyDown(e);
        }}
        maxLength={MAX_TRIGGER}
        placeholder={t("snippets.triggerPlaceholder")}
        aria-label={t("snippets.trigger")}
        aria-invalid={taken}
        className="h-9 rounded-[10px] border border-line bg-background px-3 text-[14px] font-medium placeholder:font-normal placeholder:text-ink-3 focus:border-line-strong focus:outline-none"
      />
      <textarea
        ref={textRef}
        value={draft.expansion}
        onChange={(e) => setDraft({ ...draft, expansion: e.target.value })}
        onKeyDown={onKeyDown}
        rows={Math.min(8, Math.max(3, draft.expansion.split("\n").length))}
        placeholder={t("snippets.expansionPlaceholder")}
        aria-label={t("snippets.expansion")}
        className="resize-none rounded-[10px] border border-line bg-background px-3 py-2 text-[14px] leading-5 placeholder:text-ink-3 focus:border-line-strong focus:outline-none"
      />
      <div className="flex items-center gap-2">
        <span aria-live="polite" className="text-[12.5px] text-ink-2">
          {taken ? (
            <span className="text-warning">{t("snippets.taken")}</span>
          ) : (
            t("snippets.editorHint")
          )}
        </span>
        <span className="flex-1" />
        <InkButton
          quiet
          onClick={onCancel}
          className="h-8 rounded-[9px] px-3 text-[13px]"
        >
          {t("snippets.cancel")}
        </InkButton>
        <InkButton
          onClick={() => void submit()}
          disabled={!ready || saving}
          className="h-8 rounded-[9px] px-3 text-[13px]"
        >
          {t("snippets.save")}
        </InkButton>
      </div>
    </div>
  );
};

/** Phrases that insert saved text when spoken. */
export const SnippetsPage: React.FC = () => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const { getSetting } = useSettings();
  const snippets = getSetting("snippets") ?? NO_SNIPPETS;

  // `"new"` for the add form, a snippet's id while editing it.
  const [editing, setEditing] = useState<string | null>(null);
  const [prefill, setPrefill] = useState<Draft>({
    trigger: "",
    expansion: "",
  });
  const [query, setQuery] = useState("");
  const fileRef = useRef<HTMLInputElement>(null);

  const transition = reduce ? { duration: 0 } : { duration: 0.2, ease: EASE };
  const searchable = snippets.length > SEARCH_AFTER;

  const shown = useMemo(() => {
    const q = searchable ? query.trim().toLowerCase() : "";
    const sorted = [...snippets].sort((a, b) =>
      a.trigger.localeCompare(b.trigger, undefined, { sensitivity: "base" }),
    );
    return q
      ? sorted.filter(
          (s) =>
            s.trigger.toLowerCase().includes(q) ||
            s.expansion.toLowerCase().includes(q),
        )
      : sorted;
  }, [snippets, query, searchable]);

  const isTakenExcept = (id: string | null) => (trigger: string) => {
    const key = keyOf(trigger);
    return snippets.some((s) => s.id !== id && keyOf(s.trigger) === key);
  };

  const openAdd = (draft: Draft = { trigger: "", expansion: "" }) => {
    setPrefill(draft);
    setEditing("new");
  };

  const failed = (error: string) => {
    console.error("Snippet change failed:", error);
    notify({ title: t("snippets.saveFailed") });
    return false;
  };

  const add = async ({ trigger, expansion }: Draft) => {
    const result = await commands.addSnippet(trigger, expansion);
    if (result.status === "error") return failed(result.error);
    setSnippets(result.data);
    setEditing(null);
    return true;
  };

  const update = (id: string) => async (draft: Draft) => {
    const result = await commands.updateSnippet({ id, ...draft });
    if (result.status === "error") return failed(result.error);
    setSnippets(result.data);
    setEditing(null);
    return true;
  };

  const remove = async (snippet: Snippet) => {
    const result = await commands.deleteSnippet(snippet.id);
    if (result.status === "error") {
      failed(result.error);
      return;
    }
    setSnippets(result.data);
    notify({
      level: "info",
      title: t("snippets.removed", { trigger: snippet.trigger }),
      action: {
        label: t("common.undo"),
        onClick: () => void add(snippet),
      },
    });
  };

  const importFile = async (file: File) => {
    let text: string;
    try {
      text = await file.text();
    } catch {
      notify({ title: t("snippets.import.failed") });
      return;
    }
    const result = await commands.importSnippets(text);
    if (result.status === "error") {
      console.error("Snippet import failed:", result.error);
      notify({ title: t("snippets.import.invalid") });
      return;
    }
    setSnippets(result.data.snippets);
    const { added } = result.data;
    notify({
      level: added > 0 ? "info" : "warning",
      title:
        added > 0
          ? t("snippets.import.added", { count: added })
          : t("snippets.import.none"),
    });
  };

  const exportAll = async () => {
    let path: string | null;
    try {
      path = await save({
        defaultPath: "heed-snippets.json",
        filters: [{ name: "JSON", extensions: ["json"] }],
      });
    } catch (error) {
      console.error("Couldn't open the save dialog:", error);
      notify({ title: t("snippets.export.failed") });
      return;
    }
    if (!path) return;
    const result = await commands.exportSnippets(path);
    if (result.status === "error") {
      console.error("Snippet export failed:", result.error);
      notify({ title: t("snippets.export.failed") });
      return;
    }
    notify({
      level: "info",
      title: t("snippets.export.done", { count: result.data }),
    });
  };

  return (
    <div className="w-full">
      <PageHeader
        title={t("snippets.title")}
        meta={
          snippets.length > 0
            ? t("snippets.count", { count: snippets.length })
            : undefined
        }
        actions={
          <>
            {snippets.length > 0 && (
              <IconButton
                onClick={() => void exportAll()}
                title={t("snippets.export.action")}
                aria-label={t("snippets.export.action")}
              >
                <Download size={16} strokeWidth={1.75} />
              </IconButton>
            )}
            <InkButton onClick={() => fileRef.current?.click()}>
              {t("snippets.import.action")}
            </InkButton>
            <InkButton onClick={() => openAdd()}>
              <Plus size={15} strokeWidth={2} />
              {t("snippets.addNew")}
            </InkButton>
          </>
        }
      />
      <input
        ref={fileRef}
        type="file"
        accept=".json,application/json"
        hidden
        onChange={(e) => {
          const file = e.target.files?.[0];
          // Reset so picking the same file again still fires.
          e.target.value = "";
          if (file) void importFile(file);
        }}
      />

      <HeroCard
        id="snippets"
        className="mb-5"
        title={
          <Trans
            i18nKey="snippets.hero.title"
            components={{ em: <HeroEmphasis /> }}
          />
        }
        body={t("snippets.hero.body")}
      >
        <div className="flex w-full flex-col items-start gap-2">
          {EXAMPLES.map((key) => {
            const trigger = t(`snippets.hero.examples.${key}.trigger`);
            const expansion = t(`snippets.hero.examples.${key}.expansion`);
            return (
              <div
                key={key}
                className="flex max-w-full min-w-0 items-center gap-2"
              >
                <HeroCard.Chip
                  onClick={() => openAdd({ trigger, expansion })}
                  title={t("snippets.hero.tryExample", { trigger })}
                >
                  <i>{t("snippets.quoted", { text: trigger })}</i>
                </HeroCard.Chip>
                <ArrowRight
                  size={14}
                  strokeWidth={1.75}
                  className="shrink-0 text-[#f6f4f0]/60 rtl:rotate-180"
                  aria-hidden="true"
                />
                <span className="min-w-0 truncate rounded-[11px] bg-white/14 px-3.5 py-2 text-[13.5px] text-[#f6f4f0] ring-1 ring-white/10 backdrop-blur-sm ring-inset">
                  {expansion}
                </span>
              </div>
            );
          })}
        </div>
        <HeroCard.Action onClick={() => openAdd()} className="mt-2">
          {t("snippets.hero.action")}
        </HeroCard.Action>
      </HeroCard>

      {searchable && (
        <label className="mb-3 flex h-9 items-center gap-2 rounded-[11px] bg-wash px-3 text-ink-2 focus-within:text-text">
          <Search size={15} strokeWidth={1.75} className="shrink-0" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && setQuery("")}
            placeholder={t("snippets.search")}
            aria-label={t("snippets.search")}
            className="min-w-0 flex-1 bg-transparent text-[13.5px] text-text placeholder:text-ink-3 focus:outline-none"
          />
        </label>
      )}

      {snippets.length === 0 && editing === null ? (
        <EmptyState
          icon={<SnippetsIcon size={22} strokeWidth={1.5} />}
          title={t("snippets.empty.title")}
          description={t("snippets.empty.description")}
        />
      ) : (
        <ListCard>
          <AnimatePresence initial={false}>
            {editing === "new" && (
              <motion.div
                key="new"
                initial={{ height: 0, opacity: 0 }}
                animate={{ height: "auto", opacity: 1 }}
                exit={{ height: 0, opacity: 0 }}
                transition={transition}
                className="overflow-hidden"
              >
                <SnippetEditor
                  initial={prefill}
                  isTaken={isTakenExcept(null)}
                  onSave={add}
                  onCancel={() => setEditing(null)}
                />
              </motion.div>
            )}
            {shown.map((snippet) => (
              <motion.div
                key={snippet.id}
                initial={{ height: 0, opacity: 0 }}
                animate={{ height: "auto", opacity: 1 }}
                exit={{ height: 0, opacity: 0 }}
                transition={transition}
                className="overflow-hidden"
              >
                {editing === snippet.id ? (
                  <SnippetEditor
                    initial={snippet}
                    isTaken={isTakenExcept(snippet.id)}
                    onSave={update(snippet.id)}
                    onCancel={() => setEditing(null)}
                  />
                ) : (
                  <ListRow
                    interactive
                    role="button"
                    tabIndex={0}
                    onClick={() => setEditing(snippet.id)}
                    onKeyDown={(e) => {
                      if (e.target !== e.currentTarget) return;
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        setEditing(snippet.id);
                      }
                    }}
                    aria-label={t("snippets.edit", {
                      trigger: snippet.trigger,
                    })}
                  >
                    <span className="max-w-[40%] shrink-0 truncate font-medium">
                      {snippet.trigger}
                    </span>
                    <ArrowRight
                      size={14}
                      strokeWidth={1.75}
                      className="shrink-0 text-ink-3 rtl:rotate-180"
                      aria-hidden="true"
                    />
                    <span className="min-w-0 flex-1 truncate text-ink-2">
                      {snippet.expansion}
                    </span>
                    <span className="flex shrink-0 items-center opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100">
                      <IconButton
                        onClick={(e) => {
                          e.stopPropagation();
                          setEditing(snippet.id);
                        }}
                        title={t("snippets.edit", { trigger: snippet.trigger })}
                        aria-label={t("snippets.edit", {
                          trigger: snippet.trigger,
                        })}
                        className="size-7"
                      >
                        <Pencil size={13} strokeWidth={1.75} />
                      </IconButton>
                      <IconButton
                        onClick={(e) => {
                          e.stopPropagation();
                          void remove(snippet);
                        }}
                        title={t("snippets.remove", {
                          trigger: snippet.trigger,
                        })}
                        aria-label={t("snippets.remove", {
                          trigger: snippet.trigger,
                        })}
                        className="size-7"
                      >
                        <X size={14} strokeWidth={1.75} />
                      </IconButton>
                    </span>
                  </ListRow>
                )}
              </motion.div>
            ))}
          </AnimatePresence>
          {query.trim() && searchable && shown.length === 0 && (
            <ListRow className="text-ink-2">
              {t("snippets.noMatches", { query: query.trim() })}
            </ListRow>
          )}
        </ListCard>
      )}
    </div>
  );
};
