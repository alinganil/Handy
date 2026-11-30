import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import type { Transform } from "@/bindings";
import { Dialog } from "../ui/Dialog";
import { Input } from "../ui/Input";
import { Textarea } from "../ui/Textarea";
import { IconButton, InkButton } from "../ui/Surface";
import { ShortcutKeys } from "./ShortcutKeys";

const MAX_NAME = 60;
const MAX_PROMPT = 4000;

interface TransformEditorProps {
  open: boolean;
  /** The transform to edit; `null` creates one. */
  transform: Transform | null;
  /** Shown instead of the stored name and prompt for an unchanged built-in. */
  displayName?: string;
  onClose: () => void;
  onSave: (
    name: string,
    prompt: string,
    shortcut: string | null,
  ) => Promise<void>;
}

/** Name, prompt and shortcut for a transform of the user's own. */
export const TransformEditor: React.FC<TransformEditorProps> = ({
  open,
  transform,
  displayName,
  onClose,
  onSave,
}) => {
  const { t } = useTranslation();
  const [name, setName] = useState("");
  const [prompt, setPrompt] = useState("");
  const [shortcut, setShortcut] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    setName(displayName ?? transform?.name ?? "");
    setPrompt(transform?.prompt ?? "");
    setShortcut(transform?.shortcut ?? null);
  }, [open, transform, displayName]);

  const valid = name.trim() !== "" && prompt.trim() !== "";

  const submit = async (event?: React.FormEvent) => {
    event?.preventDefault();
    if (!valid || saving) return;
    setSaving(true);
    try {
      await onSave(name.trim(), prompt.trim(), shortcut);
      onClose();
    } catch {
      // The hook already reported it; keep the form open to fix it.
    } finally {
      setSaving(false);
    }
  };

  const shortcutLabel = t("transforms.editor.shortcut");

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => !next && onClose()}
      title={
        transform
          ? t("transforms.editor.editTitle")
          : t("transforms.editor.newTitle")
      }
      description={t("transforms.editor.description")}
      closeLabel={t("transforms.editor.cancel")}
      footer={
        <div className="flex justify-end gap-2">
          <InkButton quiet type="button" onClick={onClose}>
            {t("transforms.editor.cancel")}
          </InkButton>
          <InkButton
            type="submit"
            form="transform-editor"
            disabled={!valid || saving}
          >
            {t("transforms.editor.save")}
          </InkButton>
        </div>
      }
    >
      <form
        id="transform-editor"
        onSubmit={submit}
        className="flex flex-col gap-4 pb-1"
      >
        <label className="flex flex-col gap-1.5">
          <span className="text-[12.5px] font-medium text-ink-2">
            {t("transforms.editor.name")}
          </span>
          <Input
            value={name}
            maxLength={MAX_NAME}
            placeholder={t("transforms.editor.namePlaceholder")}
            onChange={(e) => setName(e.target.value)}
          />
        </label>
        <label className="flex flex-col gap-1.5">
          <span className="text-[12.5px] font-medium text-ink-2">
            {t("transforms.editor.prompt")}
          </span>
          <Textarea
            value={prompt}
            maxLength={MAX_PROMPT}
            rows={5}
            placeholder={t("transforms.editor.promptPlaceholder")}
            onChange={(e) => setPrompt(e.target.value)}
          />
        </label>
        <div className="flex items-center justify-between gap-3">
          <span className="text-[12.5px] font-medium text-ink-2">
            {shortcutLabel}
          </span>
          <div className="flex items-center gap-1">
            <ShortcutKeys
              bindingId={`transform:${transform?.id ?? "new"}`}
              binding={shortcut}
              label={shortcutLabel}
              save={async (binding) => setShortcut(binding)}
            />
            {shortcut && (
              <IconButton
                type="button"
                aria-label={t("transforms.shortcut.remove")}
                title={t("transforms.shortcut.remove")}
                onClick={() => setShortcut(null)}
              >
                <X size={14} strokeWidth={1.75} />
              </IconButton>
            )}
          </div>
        </div>
      </form>
    </Dialog>
  );
};
