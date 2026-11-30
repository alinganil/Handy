import React, { useEffect, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { RotateCcw } from "lucide-react";
import type { Transform } from "@/bindings";
import { HeroCard, HeroEmphasis } from "../ui/HeroCard";
import { InkButton, ListCard, ListRow, PageHeader } from "../ui/Surface";
import { Switch } from "../ui/Switch";
import { Dropdown } from "../ui/Dropdown";
import { Keycaps } from "../shared/Keycaps";
import { useSettings } from "@/hooks/useSettings";
import { useOsType } from "@/hooks/useOsType";
import { navigateTo } from "@/lib/navigation";
import { cn } from "@/lib/utils/cn";
import { ShortcutKeys } from "./ShortcutKeys";
import { CreateTransformCard, TransformCard } from "./TransformCard";
import { TransformEditor } from "./TransformEditor";
import { ChangeView } from "./ChangeView";
import {
  onOpenLastChange,
  takePendingChange,
  useTransforms,
} from "./useTransforms";

const COMMAND_BINDING = "transform";
const SHOW_CHANGE_BINDING = "show_last_transform";
const RESET_CONFIRM_MS = 3000;

/** A settings row: title and description on the start side, a control at the end. */
const Row: React.FC<{
  title: string;
  description: string;
  children: React.ReactNode;
}> = ({ title, description, children }) => (
  <ListRow className="py-3.5">
    <div className="min-w-0 flex-1">
      <p className="text-[14px] font-medium text-text">{title}</p>
      <p className="mt-0.5 text-[12.5px] leading-[18px] text-ink-2">
        {description}
      </p>
    </div>
    <div className="flex shrink-0 items-center gap-2">{children}</div>
  </ListRow>
);

/** Rewrite selected text by voice, or with saved prompts on their own keys. */
export const TransformsPage: React.FC = () => {
  const { t } = useTranslation();
  const osType = useOsType();
  const { getSetting } = useSettings();
  const transforms = useTransforms();
  const {
    enabled,
    hasProvider,
    autoApply,
    autoApplyId,
    defaults,
    transforms: list,
  } = transforms;

  const [editing, setEditing] = useState<Transform | "new" | null>(null);
  const [changeOpen, setChangeOpen] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const resetTimer = useRef<ReturnType<typeof setTimeout>>();

  useEffect(() => {
    if (takePendingChange()) setChangeOpen(true);
    return onOpenLastChange(() => setChangeOpen(true));
  }, []);
  useEffect(() => () => clearTimeout(resetTimer.current), []);

  const bindings = getSetting("bindings") ?? {};
  const commandKeys = bindings[COMMAND_BINDING]?.current_binding ?? null;
  const showKeys = bindings[SHOW_CHANGE_BINDING]?.current_binding ?? null;

  const builtIn = (transform: Transform) =>
    defaults.find((d) => d.id === transform.id);
  const nameOf = (transform: Transform) => {
    const original = builtIn(transform);
    return original && original.name === transform.name
      ? t(`transforms.presets.${transform.id}.name`, transform.name)
      : transform.name;
  };
  const descriptionOf = (transform: Transform) => {
    const original = builtIn(transform);
    return original && original.prompt === transform.prompt
      ? t(`transforms.presets.${transform.id}.description`, transform.prompt)
      : transform.prompt;
  };
  const displayName = (name: string) => {
    const original = defaults.find((d) => d.name === name);
    return original
      ? t(`transforms.presets.${original.id}.name`, original.name)
      : name;
  };

  const editingTransform = editing === "new" ? null : editing;
  const editingName =
    editingTransform &&
    builtIn(editingTransform)?.name === editingTransform.name
      ? nameOf(editingTransform)
      : undefined;

  const saveEditor = async (
    name: string,
    prompt: string,
    shortcut: string | null,
  ) => {
    // An untouched built-in name stays in English, so it keeps translating.
    const storedName =
      editingTransform && name === editingName ? editingTransform.name : name;
    const saved = await transforms.save(
      editingTransform?.id ?? null,
      storedName,
      prompt,
    );
    if (shortcut !== (editingTransform?.shortcut ?? null)) {
      await transforms.setShortcut(saved.id, shortcut);
    }
  };

  const reset = () => {
    if (!confirmReset) {
      setConfirmReset(true);
      resetTimer.current = setTimeout(
        () => setConfirmReset(false),
        RESET_CONFIRM_MS,
      );
      return;
    }
    clearTimeout(resetTimer.current);
    setConfirmReset(false);
    transforms.reset().catch(() => {});
  };

  const autoApplyOptions = list.map((transform) => ({
    value: transform.id,
    label: nameOf(transform),
  }));

  return (
    <div className="w-full">
      <PageHeader
        title={t("transforms.title")}
        actions={
          <>
            <span
              id="transforms-enabled-label"
              className="text-[13px] text-ink-2"
            >
              {enabled ? t("transforms.on") : t("transforms.off")}
            </span>
            <Switch
              checked={enabled}
              onChange={(next) => transforms.setEnabled(next).catch(() => {})}
              ariaLabel={t("transforms.toggle")}
            />
          </>
        }
      />

      <HeroCard
        className="mb-5"
        title={
          <Trans
            i18nKey="transforms.hero.title"
            components={{ em: <HeroEmphasis /> }}
          />
        }
        body={t("transforms.hero.body")}
      >
        {!enabled && (
          <HeroCard.Action
            onClick={() => transforms.setEnabled(true).catch(() => {})}
          >
            {t("transforms.hero.action")}
          </HeroCard.Action>
        )}
        <HeroCard.Chip>{t("transforms.hero.example1")}</HeroCard.Chip>
        <HeroCard.Chip>{t("transforms.hero.example2")}</HeroCard.Chip>
      </HeroCard>

      {enabled && !hasProvider && (
        <div className="mb-5 flex items-center gap-3 rounded-[14px] border border-warning/30 bg-warning-wash px-4 py-3">
          <p className="flex-1 text-[13px] text-text">
            {t("transforms.noProvider")}
          </p>
          <InkButton
            quiet
            className="h-8 shrink-0"
            onClick={() =>
              navigateTo(
                getSetting("post_process_enabled")
                  ? "postprocessing"
                  : "advanced",
              )
            }
          >
            {t("transforms.noProviderAction")}
          </InkButton>
        </div>
      )}

      <div
        aria-disabled={!enabled}
        className={cn(
          "transition-opacity duration-150",
          !enabled && "opacity-55",
        )}
      >
        <ListCard className="mb-8">
          <Row
            title={t("transforms.command.title")}
            description={t("transforms.command.description")}
          >
            <ShortcutKeys
              bindingId={COMMAND_BINDING}
              binding={commandKeys}
              label={t("transforms.command.title")}
              disabled={!enabled}
            />
          </Row>
          <Row
            title={t("transforms.autoApply.title")}
            description={t("transforms.autoApply.description")}
          >
            <Dropdown
              className="w-[184px]"
              options={autoApplyOptions}
              selectedValue={autoApplyId}
              placeholder={t("transforms.autoApply.placeholder")}
              disabled={!enabled}
              tone="neutral"
              onSelect={(id) =>
                transforms.setAutoApply(true, id).catch(() => {})
              }
            />
            <Switch
              checked={autoApply}
              disabled={!enabled}
              ariaLabel={t("transforms.autoApply.title")}
              onChange={(next) =>
                transforms
                  .setAutoApply(next, autoApplyId ?? list[0]?.id ?? null)
                  .catch(() => {})
              }
            />
          </Row>
          <Row
            title={t("transforms.showChange.title")}
            description={t("transforms.showChange.description")}
          >
            <InkButton
              quiet
              className="h-8"
              disabled={!enabled}
              onClick={() => setChangeOpen(true)}
            >
              {t("transforms.showChange.view")}
            </InkButton>
            <ShortcutKeys
              bindingId={SHOW_CHANGE_BINDING}
              binding={showKeys}
              label={t("transforms.showChange.title")}
              disabled={!enabled}
            />
          </Row>
        </ListCard>

        <div className="mb-3 flex items-end justify-between gap-3">
          <h2 className="text-[15px] font-semibold text-text">
            {t("transforms.mine")}
          </h2>
          <button
            type="button"
            onClick={reset}
            disabled={!enabled}
            className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-[9px] px-2.5 text-[13px] text-ink-2 transition-colors duration-100 hover:bg-wash hover:text-text disabled:cursor-default disabled:hover:bg-transparent"
          >
            <RotateCcw size={13} strokeWidth={1.75} />
            {confirmReset
              ? t("transforms.resetConfirm")
              : t("transforms.reset")}
          </button>
        </div>

        <div className="grid grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-3">
          {list.map((transform) => (
            <TransformCard
              key={transform.id}
              transform={transform}
              name={nameOf(transform)}
              description={descriptionOf(transform)}
              disabled={!enabled}
              onEdit={() => setEditing(transform)}
              onDelete={() => transforms.remove(transform.id).catch(() => {})}
              onShortcut={async (shortcut) => {
                await transforms.setShortcut(transform.id, shortcut);
              }}
            />
          ))}
          <CreateTransformCard
            disabled={!enabled}
            onCreate={() => setEditing("new")}
          />
        </div>

        {showKeys && (
          <p className="mt-4 text-[12.5px] text-ink-2">
            <Trans
              i18nKey="transforms.hint"
              components={{
                keys: (
                  <Keycaps binding={showKeys} osType={osType} size="line" />
                ),
              }}
            />
          </p>
        )}
      </div>

      <TransformEditor
        open={editing !== null}
        transform={editingTransform}
        displayName={editingName}
        onClose={() => setEditing(null)}
        onSave={saveEditor}
      />
      <ChangeView
        open={changeOpen}
        onClose={() => setChangeOpen(false)}
        displayName={displayName}
      />
    </div>
  );
};
