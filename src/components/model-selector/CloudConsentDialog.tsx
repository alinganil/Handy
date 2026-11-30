import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { Globe } from "lucide-react";
import type { CloudModelInfo } from "@/bindings";
import { Dialog } from "@/components/ui/Dialog";
import { Button } from "@/components/ui/Button";
import { useModelStore } from "@/stores/modelStore";
import { useSettingsStore } from "@/stores/settingsStore";
import { providerName, useCloudSttStore } from "@/stores/cloudSttStore";

interface CloudConsentDialogProps {
  model: CloudModelInfo | null;
  onCancel: () => void;
  onConfirm: () => void;
}

/** Asked once per provider, the first time one of its models is chosen. */
export const CloudConsentDialog: React.FC<CloudConsentDialogProps> = ({
  model,
  onCancel,
  onConfirm,
}) => {
  const { t } = useTranslation();
  const meetingsLocal = useSettingsStore(
    (s) => s.settings?.meetings_use_local_model ?? true,
  );
  if (!model) return null;
  const provider = providerName(model.provider, t);
  const setting = t("settings.models.online.meetingsLocal");

  return (
    <Dialog
      open
      onOpenChange={(open) => !open && onCancel()}
      closeLabel={t("settings.models.online.consent.cancel")}
      title={t("settings.models.online.consent.title", { provider })}
      footer={
        <>
          <Button variant="secondary" onClick={onCancel}>
            {t("settings.models.online.consent.cancel")}
          </Button>
          <Button variant="primary" onClick={onConfirm}>
            {t("settings.models.online.consent.confirm", { provider })}
          </Button>
        </>
      }
    >
      <div className="flex gap-3">
        <Globe
          className="mt-0.5 size-4 shrink-0 text-ink-3"
          aria-hidden="true"
        />
        <div className="space-y-2 text-[13.5px] leading-relaxed text-ink-2">
          <p>
            {t("settings.models.online.consent.body", {
              model: model.name,
              provider,
            })}
          </p>
          <p>
            {meetingsLocal
              ? t("settings.models.online.consent.meetingsLocal", { setting })
              : t("settings.models.online.consent.meetingsOnline", {
                  setting,
                })}
          </p>
        </div>
      </div>
    </Dialog>
  );
};

/** Selects an online model, asking first if its provider is new to the
 * user. Render `dialog` somewhere in the caller. */
export const useCloudModelSelect = (onSelected?: (ok: boolean) => void) => {
  const [pending, setPending] = useState<CloudModelInfo | null>(null);

  const finish = async (model: CloudModelInfo) => {
    const ok = await useModelStore.getState().selectModel(model.id);
    onSelected?.(ok);
  };

  const select = async (model: CloudModelInfo) => {
    const provider = useCloudSttStore
      .getState()
      .overview?.providers.find((p) => p.provider === model.provider);
    if (provider?.consented) {
      await finish(model);
    } else {
      setPending(model);
    }
  };

  const dialog = (
    <CloudConsentDialog
      model={pending}
      onCancel={() => {
        setPending(null);
        onSelected?.(false);
      }}
      onConfirm={async () => {
        const model = pending;
        setPending(null);
        if (!model) return;
        await useCloudSttStore.getState().consent(model.provider);
        await finish(model);
      }}
    />
  );

  return { select, dialog };
};
