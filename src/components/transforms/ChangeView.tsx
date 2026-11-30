import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy } from "lucide-react";
import { commands, type TransformChange } from "@/bindings";
import { notify } from "@/stores/noticeStore";
import { Dialog } from "../ui/Dialog";
import { InkButton } from "../ui/Surface";
import { cn } from "@/lib/utils/cn";

const SEGMENT_STYLE = {
  same: "",
  removed: "rounded-[4px] bg-error-wash text-error line-through decoration-1",
  added: "rounded-[4px] bg-moss-wash text-moss no-underline",
} as const;

// del/ins so a screen reader says which words went and which came.
const SEGMENT_TAG = { same: "span", removed: "del", added: "ins" } as const;

/** What the last transform changed, word by word, with the way back. */
export const ChangeView: React.FC<{
  open: boolean;
  onClose: () => void;
  /** Shows a built-in transform's name in the app's language. */
  displayName: (name: string) => string;
}> = ({ open, onClose, displayName }) => {
  const { t } = useTranslation();
  const [change, setChange] = useState<TransformChange | null>(null);

  useEffect(() => {
    if (!open) return;
    commands
      .getLastTransform()
      .then(setChange)
      .catch(() => setChange(null));
  }, [open]);

  const copyOriginal = async () => {
    const result = await commands.copyLastTransformOriginal();
    notify({
      title:
        result.status === "ok"
          ? t("transforms.change.copied")
          : t("transforms.errors.generic", { error: result.error }),
    });
    if (result.status === "ok") onClose();
  };

  const source = change?.instruction
    ? t("transforms.change.spoken", { instruction: change.instruction })
    : change?.name
      ? displayName(change.name)
      : undefined;

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => !next && onClose()}
      title={t("transforms.change.title")}
      description={source}
      closeLabel={t("transforms.change.close")}
      className="max-w-xl"
      footer={
        change && (
          <div className="flex items-center justify-between gap-3">
            <p className="text-[12.5px] text-ink-2">
              {t("transforms.change.undoHint")}
            </p>
            <InkButton onClick={copyOriginal} className="shrink-0">
              <Copy size={14} strokeWidth={1.75} />
              {t("transforms.change.copyOriginal")}
            </InkButton>
          </div>
        )
      }
    >
      {change ? (
        <div className="max-h-[50vh] overflow-y-auto rounded-[12px] border border-line bg-wash/50 px-4 py-3 text-[14px] leading-6 whitespace-pre-wrap text-text">
          {change.segments.map((segment, i) => {
            const Tag = SEGMENT_TAG[segment.kind];
            return (
              <Tag
                key={i}
                className={cn(
                  SEGMENT_STYLE[segment.kind],
                  segment.kind !== "same" && "px-0.5",
                )}
              >
                {segment.text}
              </Tag>
            );
          })}
        </div>
      ) : (
        <p className="pb-2 text-[13.5px] text-ink-2">
          {t("transforms.change.empty")}
        </p>
      )}
    </Dialog>
  );
};
