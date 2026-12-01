import React, { useEffect, useId, useMemo, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import {
  ArrowDownAZ,
  ArrowDownWideNarrow,
  ArrowRight,
  Plus,
  Search,
  X,
} from "lucide-react";
import { DictionaryIcon } from "../icons/SectionIcons";
import { EmptyState } from "../meetings/parts";
import { HeroCard, HeroEmphasis } from "../ui/HeroCard";
import { GlowGroup } from "../ui/GlowGroup";
import {
  IconButton,
  InkButton,
  ListCard,
  ListRow,
  PageHeader,
  UnderlineTabs,
} from "../ui/Surface";
import { useSettings } from "@/hooks/useSettings";
import { isComposingKeyEvent } from "@/lib/utils/keyboard";
import { notify } from "@/stores/noticeStore";
import { useSettingsStore } from "@/stores/settingsStore";
import { cn } from "@/lib/utils/cn";
import type { WordAlias } from "@/bindings";

const MAX_WORD = 50;
const RECENT_COUNT = 20;
const EASE = [0.22, 1, 0.36, 1] as const;
/** Chips folding into rows, and back. */
const MORPH = { type: "spring", stiffness: 420, damping: 36 } as const;
const MORPH_STAGGER = 0.035;
/** How long a new row keeps its chip tint. */
const ARRIVAL_MS = 900;

// Proper nouns that read the same in every language, so they aren't translated.
const EXAMPLES = ["Siobhán", "Kubernetes", "OKRs", "Nguyen"];

const NO_WORDS: string[] = [];
const NO_ALIASES: WordAlias[] = [];

type Tab = "all" | "recent";
type Sort = "alpha" | "newest";

const normalize = (word: string) =>
  word
    .replace(/[<>"']/g, "")
    .replace(/\s+/g, " ")
    .trim();

const keyOf = (word: string) => word.toLowerCase();

/** Words from a .txt or .csv: one per line, or separated by commas. */
const parseWordList = (text: string) =>
  text
    .split(/[\r\n,]+/)
    .map(normalize)
    .filter((word) => word && word.length <= MAX_WORD);

/** Names and terms every transcript should spell the user's way. */
export const DictionaryPage: React.FC = () => {
  const { t } = useTranslation();
  const reduce = useReducedMotion();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  // Oldest first: words learned from meetings are appended as they come in.
  const words = getSetting("custom_words") ?? NO_WORDS;
  const busy = isUpdating("custom_words");
  // What Heed heard, and how the user wrote it, learned from their fixes.
  const aliases = getSetting("word_aliases") ?? NO_ALIASES;
  const learnedHeadingId = useId();

  const [tab, setTab] = useState<Tab>("all");
  const [sort, setSort] = useState<Sort>("alpha");
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState("");
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState("");
  // Words typed so far, waiting as chips for "Add".
  const [chips, setChips] = useState<string[]>([]);
  // Keys of words that just folded in, in the order they were added.
  const [arrived, setArrived] = useState<string[]>([]);
  const [announcement, setAnnouncement] = useState("");
  const addRef = useRef<HTMLInputElement>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const mounted = useRef(true);
  const layoutPrefix = useId();

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    if (arrived.length === 0) return;
    const timer = setTimeout(() => setArrived([]), ARRIVAL_MS);
    return () => clearTimeout(timer);
  }, [arrived]);

  const word = normalize(draft);
  const known = useMemo(() => new Set(words.map(keyOf)), [words]);
  const duplicate = word !== "" && known.has(keyOf(word));
  const chipKeys = chips.map(keyOf);
  /** Already in the dictionary, or an earlier chip. */
  const chipIsDuplicate = (chip: string, index: number) =>
    known.has(keyOf(chip)) || chipKeys.indexOf(keyOf(chip)) !== index;
  // What "Add" would save: new chips plus the word still being typed.
  const addable = (() => {
    const seen = new Set(known);
    return [...chips, ...(word ? [word] : [])].filter((w) => {
      if (w.length > MAX_WORD || seen.has(keyOf(w))) return false;
      seen.add(keyOf(w));
      return true;
    });
  })();

  /** Shared between a chip and the row it becomes. */
  const morphId = (w: string) =>
    reduce ? undefined : `${layoutPrefix}-word-${keyOf(w)}`;

  const shown = useMemo(() => {
    const newest = [...words].reverse();
    const list =
      tab === "recent"
        ? newest.slice(0, RECENT_COUNT)
        : sort === "newest"
          ? newest
          : [...words].sort((a, b) =>
              a.localeCompare(b, undefined, { sensitivity: "base" }),
            );
    const q = query.trim().toLowerCase();
    return q ? list.filter((w) => w.toLowerCase().includes(q)) : list;
  }, [words, tab, sort, query]);

  const transition = reduce ? { duration: 0 } : { duration: 0.2, ease: EASE };

  const openAdd = (prefill = "") => {
    setDraft(prefill);
    setAdding(true);
    // The row may already be open, so autoFocus alone won't do.
    requestAnimationFrame(() => addRef.current?.focus());
  };

  const closeAdd = () => {
    setAdding(false);
    setDraft("");
    setChips([]);
  };

  const pushChips = (incoming: string[]) => {
    const clean = incoming
      .map(normalize)
      .filter((w) => w && w.length <= MAX_WORD);
    if (clean.length > 0) setChips((current) => [...current, ...clean]);
  };

  /** Turns the typed word into a chip. Returns whether there was one. */
  const chipDraft = () => {
    if (!word) return false;
    pushChips([word]);
    setDraft("");
    return true;
  };

  const onDraftChange = (value: string) => {
    if (!value.includes(",")) {
      setDraft(value);
      return;
    }
    const parts = value.split(",");
    const rest = parts.pop() ?? "";
    pushChips(parts);
    setDraft(rest.trimStart());
  };

  const undo = (added: string[]) => {
    const current = useSettingsStore.getState().settings?.custom_words ?? [];
    void updateSetting(
      "custom_words",
      current.filter((w) => !added.includes(w)),
    );
    if (!mounted.current) return;
    setArrived([]);
    setAdding(true);
    setChips((chipsNow) => [...added, ...chipsNow]);
    setAnnouncement(t("dictionary.undone", { count: added.length }));
  };

  const add = () => {
    if (addable.length === 0 || busy) return;
    const added = addable;
    updateSetting("custom_words", [...words, ...added]);
    // Stay open so more words can go in after these.
    setChips([]);
    setDraft("");
    setArrived(added.map(keyOf));
    const title = t("dictionary.import.added", { count: added.length });
    setAnnouncement(title);
    notify({
      level: "info",
      title,
      action: { label: t("common.undo"), onClick: () => undo(added) },
    });
  };

  const remove = (target: string) => {
    updateSetting(
      "custom_words",
      words.filter((w) => w !== target),
    );
    // An alias to a word that's gone would keep writing it.
    if (aliases.some((alias) => alias.written === target)) {
      updateSetting(
        "word_aliases",
        aliases.filter((alias) => alias.written !== target),
      );
    }
  };

  const forgetAlias = (target: WordAlias) =>
    updateSetting(
      "word_aliases",
      aliases.filter((alias) => alias !== target),
    );

  const importFile = async (file: File) => {
    let text: string;
    try {
      text = await file.text();
    } catch {
      notify({ title: t("dictionary.import.failed") });
      return;
    }
    const seen = new Set(known);
    const fresh = parseWordList(text).filter((w) => {
      if (seen.has(keyOf(w))) return false;
      seen.add(keyOf(w));
      return true;
    });
    if (fresh.length > 0) updateSetting("custom_words", [...words, ...fresh]);
    notify({
      level: fresh.length > 0 ? "info" : "warning",
      title:
        fresh.length > 0
          ? t("dictionary.import.added", { count: fresh.length })
          : t("dictionary.import.none"),
    });
  };

  const closeSearch = () => {
    setSearching(false);
    setQuery("");
  };

  const tools = (
    <>
      <AnimatePresence initial={false}>
        {searching && (
          <motion.input
            key="search"
            autoFocus
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") closeSearch();
            }}
            placeholder={t("dictionary.search")}
            aria-label={t("dictionary.search")}
            initial={{ width: 0, opacity: 0 }}
            animate={{ width: 180, opacity: 1 }}
            exit={{ width: 0, opacity: 0 }}
            transition={transition}
            className="h-8 min-w-0 rounded-[9px] bg-wash px-2.5 text-[13px] placeholder:text-ink-3 focus:outline-none"
          />
        )}
      </AnimatePresence>
      <IconButton
        onClick={() => (searching ? closeSearch() : setSearching(true))}
        title={t("dictionary.search")}
        aria-label={t("dictionary.search")}
        aria-pressed={searching}
      >
        <Search size={16} strokeWidth={1.75} />
      </IconButton>
      {tab === "all" && (
        <IconButton
          onClick={() => setSort(sort === "alpha" ? "newest" : "alpha")}
          title={t(
            sort === "alpha"
              ? "dictionary.sort.alpha"
              : "dictionary.sort.newest",
          )}
          aria-label={t(
            sort === "alpha"
              ? "dictionary.sort.alpha"
              : "dictionary.sort.newest",
          )}
        >
          {sort === "alpha" ? (
            <ArrowDownAZ size={16} strokeWidth={1.75} />
          ) : (
            <ArrowDownWideNarrow size={16} strokeWidth={1.75} />
          )}
        </IconButton>
      )}
    </>
  );

  return (
    <div className="w-full">
      <PageHeader
        title={t("dictionary.title")}
        meta={
          words.length > 0
            ? t("dictionary.count", { count: words.length })
            : undefined
        }
        actions={
          <>
            <InkButton onClick={() => fileRef.current?.click()}>
              {t("dictionary.import.action")}
            </InkButton>
            <InkButton onClick={() => openAdd()}>
              <Plus size={15} strokeWidth={2} />
              {t("dictionary.addNew")}
            </InkButton>
          </>
        }
      />
      <input
        ref={fileRef}
        type="file"
        accept=".txt,.csv,text/plain,text/csv"
        hidden
        onChange={(e) => {
          const file = e.target.files?.[0];
          // Reset so picking the same file again still fires.
          e.target.value = "";
          if (file) void importFile(file);
        }}
      />

      <UnderlineTabs<Tab>
        items={[
          { value: "all", label: t("dictionary.tabs.all") },
          { value: "recent", label: t("dictionary.tabs.recent") },
        ]}
        value={tab}
        onChange={setTab}
        end={<GlowGroup className="gap-1">{tools}</GlowGroup>}
      />

      <HeroCard
        id="dictionary"
        className="mb-5"
        title={
          <Trans
            i18nKey="dictionary.hero.title"
            components={{ em: <HeroEmphasis /> }}
          />
        }
        body={t("dictionary.hero.body")}
      >
        <HeroCard.Action onClick={() => openAdd()}>
          {t("dictionary.hero.action")}
        </HeroCard.Action>
        {EXAMPLES.map((example) => (
          <HeroCard.Chip
            key={example}
            onClick={() => openAdd(example)}
            title={t("dictionary.hero.tryExample", { word: example })}
          >
            {example}
          </HeroCard.Chip>
        ))}
      </HeroCard>

      <p className="sr-only" aria-live="polite">
        {announcement}
      </p>

      {words.length === 0 && !adding ? (
        <EmptyState
          icon={<DictionaryIcon size={22} strokeWidth={1.5} />}
          title={t("dictionary.empty.title")}
          description={t("dictionary.empty.description")}
        />
      ) : (
        <ListCard>
          <AnimatePresence initial={false}>
            {adding && (
              <motion.div
                key="add"
                initial={{ height: 0, opacity: 0 }}
                animate={{ height: "auto", opacity: 1 }}
                exit={{ height: 0, opacity: 0 }}
                transition={transition}
                className="overflow-hidden"
              >
                <ListRow className="bg-wash/60">
                  <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                    <AnimatePresence initial={false}>
                      {chips.map((chip, i) => {
                        const flagged = chipIsDuplicate(chip, i);
                        return (
                          <motion.span
                            key={`${keyOf(chip)}-${i}`}
                            layout={reduce ? false : "position"}
                            layoutId={flagged ? undefined : morphId(chip)}
                            initial={reduce ? { opacity: 0 } : false}
                            animate={{ opacity: 1 }}
                            exit={{ opacity: 0 }}
                            transition={{ ...transition, layout: MORPH }}
                            title={
                              flagged ? t("dictionary.duplicate") : undefined
                            }
                            className={cn(
                              "inline-flex h-7 max-w-full items-center gap-0.5 rounded-[8px] border ps-2 text-[13px]",
                              flagged
                                ? "border-dashed border-warning/60 text-warning"
                                : "border-line bg-background",
                            )}
                          >
                            <span className="truncate">{chip}</span>
                            {flagged && (
                              <span className="sr-only">
                                {t("dictionary.duplicate")}
                              </span>
                            )}
                            <button
                              type="button"
                              tabIndex={-1}
                              onMouseDown={(e) => e.preventDefault()}
                              onClick={() =>
                                setChips((current) =>
                                  current.filter((_, j) => j !== i),
                                )
                              }
                              title={t("dictionary.remove", { word: chip })}
                              aria-label={t("dictionary.remove", {
                                word: chip,
                              })}
                              className="grid size-6 cursor-pointer place-items-center rounded-[6px] text-ink-3 hover:text-text"
                            >
                              <X size={12} strokeWidth={1.75} />
                            </button>
                          </motion.span>
                        );
                      })}
                    </AnimatePresence>
                    <input
                      ref={addRef}
                      autoFocus
                      value={draft}
                      onChange={(e) => onDraftChange(e.target.value)}
                      onPaste={(e) => {
                        const text = e.clipboardData.getData("text");
                        if (!/[,\r\n]/.test(text)) return;
                        e.preventDefault();
                        pushChips(parseWordList(text));
                      }}
                      onKeyDown={(e) => {
                        if (isComposingKeyEvent(e.nativeEvent)) return;
                        if (e.key === "Enter") {
                          e.preventDefault();
                          if (!chipDraft()) add();
                        } else if (e.key === "Tab" && !e.shiftKey && word) {
                          e.preventDefault();
                          chipDraft();
                        } else if (
                          e.key === "Backspace" &&
                          draft === "" &&
                          chips.length > 0
                        ) {
                          e.preventDefault();
                          setChips((current) => current.slice(0, -1));
                        } else if (e.key === "Escape") {
                          closeAdd();
                        }
                      }}
                      onBlur={() =>
                        !draft.trim() && chips.length === 0 && closeAdd()
                      }
                      maxLength={MAX_WORD}
                      placeholder={
                        chips.length > 0
                          ? undefined
                          : t("dictionary.addPlaceholder")
                      }
                      aria-label={t("dictionary.addPlaceholder")}
                      aria-invalid={duplicate}
                      className="h-7 min-w-[10ch] flex-1 bg-transparent placeholder:text-ink-3 focus:outline-none"
                    />
                  </div>
                  <span
                    aria-live="polite"
                    className="shrink-0 text-[12.5px] text-ink-2"
                  >
                    {duplicate
                      ? t("dictionary.duplicate", { word })
                      : chips.length === 0 && t("dictionary.chipHint")}
                  </span>
                  {(chips.length > 0 || addable.length > 0) && (
                    <InkButton
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={add}
                      disabled={addable.length === 0 || busy}
                      className="h-7 shrink-0 rounded-[9px] px-3 text-[13px] tabular-nums"
                    >
                      {t("dictionary.addCount", { count: addable.length })}
                    </InkButton>
                  )}
                </ListRow>
              </motion.div>
            )}
            {shown.map((w) => {
              const order = arrived.indexOf(keyOf(w));
              // A row a chip folds into skips its own entrance and stays
              // unclipped while the chip travels in from the add row.
              const folding = order >= 0 && !reduce;
              return (
                <motion.div
                  key={w}
                  initial={folding ? false : { height: 0, opacity: 0 }}
                  animate={{ height: "auto", opacity: 1 }}
                  exit={{ height: 0, opacity: 0 }}
                  transition={transition}
                  className={folding ? undefined : "overflow-hidden"}
                >
                  <ListRow>
                    <motion.span
                      layoutId={morphId(w)}
                      layout={reduce ? false : "position"}
                      transition={{
                        layout: {
                          ...MORPH,
                          delay: Math.max(order, 0) * MORPH_STAGGER,
                        },
                      }}
                      className={cn(
                        "-mx-2 min-w-0 truncate rounded-[8px] px-2 py-0.5 transition-colors duration-700",
                        order >= 0 ? "bg-accent-wash" : "bg-transparent",
                      )}
                    >
                      {w}
                    </motion.span>
                    <span className="flex-1" />
                    <IconButton
                      onClick={() => remove(w)}
                      disabled={busy}
                      title={t("dictionary.remove", { word: w })}
                      aria-label={t("dictionary.remove", { word: w })}
                      className="size-7 opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                    >
                      <X size={14} strokeWidth={1.75} />
                    </IconButton>
                  </ListRow>
                </motion.div>
              );
            })}
          </AnimatePresence>
          {query.trim() && shown.length === 0 && (
            <ListRow className="text-ink-2">
              {t("dictionary.noMatches", { query: query.trim() })}
            </ListRow>
          )}
        </ListCard>
      )}

      {aliases.length > 0 && (
        <section aria-labelledby={learnedHeadingId} className="mt-8">
          <h2
            id={learnedHeadingId}
            className="text-[14px] font-medium text-text"
          >
            {t("dictionary.learned.title")}
          </h2>
          <p className="mb-3 mt-1 text-[12.5px] text-ink-2">
            {t("dictionary.learned.description")}
          </p>
          <ListCard>
            {aliases.map((alias) => {
              const label = t("dictionary.learned.remove", {
                heard: alias.heard,
                written: alias.written,
              });
              return (
                <ListRow key={`${alias.heard}|${alias.written}`}>
                  <span className="min-w-0 truncate text-ink-2">
                    {alias.heard}
                  </span>
                  <ArrowRight
                    size={14}
                    strokeWidth={1.75}
                    aria-hidden
                    className="shrink-0 text-ink-3 rtl:rotate-180"
                  />
                  <span className="min-w-0 truncate">{alias.written}</span>
                  <span className="flex-1" />
                  <IconButton
                    onClick={() => forgetAlias(alias)}
                    disabled={isUpdating("word_aliases")}
                    title={label}
                    aria-label={label}
                    className="size-7 opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                  >
                    <X size={14} strokeWidth={1.75} />
                  </IconButton>
                </ListRow>
              );
            })}
          </ListCard>
        </section>
      )}
    </div>
  );
};
