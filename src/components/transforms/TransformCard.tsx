import React from "react";
import { useTranslation } from "react-i18next";
import { Pencil, Plus, Trash2, X } from "lucide-react";
import type { Transform } from "@/bindings";
import { IconButton } from "../ui/Surface";
import { ShortcutKeys } from "./ShortcutKeys";
import { cn } from "@/lib/utils/cn";

const CARD =
  "group relative flex min-h-[132px] flex-col rounded-[14px] border border-line bg-background p-4 transition-[border-color,box-shadow] duration-150";

interface TransformCardProps {
  transform: Transform;
  name: string;
  description: string;
  disabled: boolean;
  onEdit: () => void;
  onDelete: () => void;
  onShortcut: (shortcut: string | null) => Promise<void>;
}

/** One transform: its name, what it does, and the keys that run it. */
export const TransformCard: React.FC<TransformCardProps> = ({
  transform,
  name,
  description,
  disabled,
  onEdit,
  onDelete,
  onShortcut,
}) => {
  const { t } = useTranslation();
  return (
    <article
      className={cn(
        CARD,
        !disabled && "hover:border-line-strong hover:shadow-1",
      )}
    >
      <div className="flex items-start gap-2">
        <h3 className="min-w-0 flex-1 truncate text-[14.5px] font-semibold text-text">
          {name}
        </h3>
        <div className="-me-2 -mt-2 flex opacity-0 transition-opacity duration-100 group-focus-within:opacity-100 group-hover:opacity-100">
          <IconButton
            aria-label={t("transforms.card.edit", { name })}
            title={t("transforms.card.edit", { name })}
            onClick={onEdit}
            disabled={disabled}
          >
            <Pencil size={14} strokeWidth={1.75} />
          </IconButton>
          <IconButton
            aria-label={t("transforms.card.delete", { name })}
            title={t("transforms.card.delete", { name })}
            onClick={onDelete}
            disabled={disabled}
            className="hover:text-error"
          >
            <Trash2 size={14} strokeWidth={1.75} />
          </IconButton>
        </div>
      </div>
      <p className="mt-1 line-clamp-2 text-[13px] leading-5 text-ink-2">
        {description}
      </p>
      <div className="mt-auto flex items-center gap-1 pt-4">
        <ShortcutKeys
          bindingId={`transform:${transform.id}`}
          binding={transform.shortcut ?? null}
          label={t("transforms.card.shortcut", { name })}
          disabled={disabled}
          save={(binding) => onShortcut(binding)}
        />
        {transform.shortcut && !disabled && (
          <IconButton
            aria-label={t("transforms.shortcut.remove")}
            title={t("transforms.shortcut.remove")}
            onClick={() => onShortcut(null)}
            className="size-7 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100"
          >
            <X size={13} strokeWidth={1.75} />
          </IconButton>
        )}
      </div>
    </article>
  );
};

/** The dashed card that starts a new transform. */
export const CreateTransformCard: React.FC<{
  disabled: boolean;
  onCreate: () => void;
}> = ({ disabled, onCreate }) => {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      onClick={onCreate}
      disabled={disabled}
      className={cn(
        CARD,
        "cursor-pointer items-start border-dashed text-start hover:border-line-strong hover:bg-wash/60 disabled:cursor-default disabled:hover:bg-transparent",
      )}
    >
      <span className="grid size-8 place-items-center rounded-[10px] bg-wash text-ink-2 transition-colors group-hover:bg-background group-hover:text-text">
        <Plus size={16} strokeWidth={1.75} />
      </span>
      <span className="mt-3 text-[14.5px] font-semibold text-text">
        {t("transforms.create.title")}
      </span>
      <span className="mt-1 text-[13px] leading-5 text-ink-2">
        {t("transforms.create.description")}
      </span>
    </button>
  );
};
