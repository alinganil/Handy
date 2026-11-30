import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import type { CloudModelInfo, CloudProviderInfo } from "@/bindings";
import { Alert } from "@/components/ui/Alert";
import { Button } from "@/components/ui/Button";
import { Input } from "@/components/ui/Input";
import { Switch } from "@/components/ui/Switch";
import { ListCard, ListRow } from "@/components/ui/Surface";
import { BrandLogo } from "@/components/icons/BrandLogo";
import { useCloudModelSelect } from "@/components/model-selector/CloudConsentDialog";
import { cn } from "@/lib/utils/cn";
import { useModelStore } from "@/stores/modelStore";
import { useModelsLocked } from "@/stores/transcriptionJobsStore";
import { useSettings } from "@/hooks/useSettings";
import {
  cloudErrorMessage,
  providerName,
  useCloudSttStore,
} from "@/stores/cloudSttStore";

/** Stands in for a saved key, which never leaves the credential store. */
const KEY_MASK = "••••••••";
/** Format hints, not prose: the same in every language. */
const URL_HINT = "https://api.example.com/v1";
const MODEL_HINT = "whisper-1";

type TestState =
  | { state: "idle" }
  | { state: "testing" }
  | { state: "ok" }
  | { state: "error"; message: string };

const Status: React.FC<{ connected: boolean }> = ({ connected }) => {
  const { t } = useTranslation();
  return (
    <span className="flex items-center gap-1.5 text-[12.5px] text-ink-2">
      <span
        aria-hidden="true"
        className={cn(
          "size-1.5 rounded-full",
          connected ? "bg-moss" : "bg-ink-3",
        )}
      />
      {connected
        ? t("settings.models.online.connected")
        : t("settings.models.online.notConnected")}
    </span>
  );
};

const TestResult: React.FC<{ test: TestState }> = ({ test }) => {
  const { t } = useTranslation();
  if (test.state === "ok")
    return (
      <p role="status" className="text-[12.5px] text-moss">
        {t("settings.models.online.testOk")}
      </p>
    );
  if (test.state === "error")
    return (
      <p role="alert" className="text-[12.5px] text-error">
        {test.message}
      </p>
    );
  return null;
};

/** The masked key, or a field to paste one. A saved key is never shown. */
const KeyField: React.FC<{
  provider: CloudProviderInfo;
  optional?: boolean;
  onSaved: () => void;
  onError: (message: string) => void;
}> = ({ provider, optional, onSaved, onError }) => {
  const { t } = useTranslation();
  const { saveKey, removeKey } = useCloudSttStore();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);

  const save = async () => {
    if (!draft.trim()) return;
    setBusy(true);
    const error = await saveKey(provider.provider, draft);
    setBusy(false);
    if (error) {
      onError(
        `${t("settings.models.online.saveFailed")}: ${cloudErrorMessage(error, t)}`,
      );
      return;
    }
    setDraft("");
    setEditing(false);
    onSaved();
  };

  const remove = async () => {
    setBusy(true);
    const error = await removeKey(provider.provider);
    setBusy(false);
    if (error) onError(cloudErrorMessage(error, t));
  };

  if (provider.has_key && !editing) {
    return (
      <div className="flex min-w-0 flex-1 items-center gap-2">
        <span className="min-w-0 flex-1 truncate text-[13px] text-ink-2">
          <span aria-hidden="true" className="me-2 tracking-[0.2em]">
            {KEY_MASK}
          </span>
          {t("settings.models.online.keySaved")}
        </span>
        <Button
          variant="secondary"
          size="sm"
          disabled={busy}
          onClick={() => setEditing(true)}
        >
          {t("settings.models.online.replace")}
        </Button>
        <Button
          variant="danger-ghost"
          size="sm"
          disabled={busy}
          onClick={remove}
        >
          {t("settings.models.online.remove")}
        </Button>
      </div>
    );
  }

  return (
    <form
      className="flex min-w-0 flex-1 items-center gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <Input
        type="password"
        variant="compact"
        autoComplete="off"
        spellCheck={false}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        placeholder={
          optional
            ? t("settings.models.online.keyOptional")
            : t("settings.models.online.keyPlaceholder")
        }
        aria-label={t("settings.models.online.keyPlaceholder")}
        className="min-w-0 flex-1"
        disabled={busy}
      />
      <Button
        type="submit"
        variant="secondary"
        size="sm"
        disabled={busy || !draft.trim()}
      >
        {t("settings.models.online.save")}
      </Button>
      {editing && (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => {
            setEditing(false);
            setDraft("");
          }}
        >
          {t("settings.models.cancel")}
        </Button>
      )}
    </form>
  );
};

/** The custom endpoint's URL and model name, saved when a field loses focus. */
const CustomEndpointFields: React.FC<{ onError: (m: string) => void }> = ({
  onError,
}) => {
  const { t } = useTranslation();
  const { settings, refreshSettings } = useSettings();
  const saveCustomEndpoint = useCloudSttStore((s) => s.saveCustomEndpoint);
  const savedUrl = settings?.cloud_stt_custom_base_url ?? "";
  const savedModel = settings?.cloud_stt_custom_model ?? "";
  const [url, setUrl] = useState(savedUrl);
  const [model, setModel] = useState(savedModel);

  useEffect(() => setUrl(savedUrl), [savedUrl]);
  useEffect(() => setModel(savedModel), [savedModel]);

  const commit = async () => {
    if (url === savedUrl && model === savedModel) return;
    const error = await saveCustomEndpoint(url, model);
    if (error) onError(error);
    await refreshSettings();
  };

  return (
    <div className="grid w-full grid-cols-1 gap-2 sm:grid-cols-2">
      <label className="flex flex-col gap-1 text-[12px] text-ink-2">
        {t("settings.models.online.baseUrl")}
        <Input
          variant="compact"
          value={url}
          spellCheck={false}
          placeholder={URL_HINT}
          onChange={(e) => setUrl(e.target.value)}
          onBlur={commit}
        />
      </label>
      <label className="flex flex-col gap-1 text-[12px] text-ink-2">
        {t("settings.models.online.modelName")}
        <Input
          variant="compact"
          value={model}
          spellCheck={false}
          placeholder={MODEL_HINT}
          onChange={(e) => setModel(e.target.value)}
          onBlur={commit}
        />
      </label>
    </div>
  );
};

const ModelLine: React.FC<{
  model: CloudModelInfo;
  active: boolean;
  usable: boolean;
  onUse: () => void;
}> = ({ model, active, usable, onUse }) => {
  const { t } = useTranslation();
  return (
    <ListRow className="min-h-11 py-2">
      <span className="grid size-4 shrink-0 place-items-center">
        {active && (
          <Check className="size-4 text-logo-primary" aria-hidden="true" />
        )}
      </span>
      <span className="min-w-0 flex-1 truncate text-[13.5px] text-text">
        {model.name}
      </span>
      {active ? (
        <span className="text-[12px] font-medium text-logo-primary">
          {t("modelSelector.inUse")}
        </span>
      ) : (
        <Button
          variant="secondary"
          size="sm"
          disabled={!usable}
          onClick={onUse}
        >
          {t("modelSelector.use")}
        </Button>
      )}
    </ListRow>
  );
};

const ProviderCard: React.FC<{
  provider: CloudProviderInfo;
  currentModel: string;
  locked: boolean;
  onUse: (model: CloudModelInfo) => void;
}> = ({ provider, currentModel, locked, onUse }) => {
  const { t } = useTranslation();
  const testProvider = useCloudSttStore((s) => s.test);
  const [test, setTest] = useState<TestState>({ state: "idle" });
  const custom = provider.provider === "custom";
  const name = providerName(provider.provider, t);

  const runTest = async () => {
    setTest({ state: "testing" });
    const error = await testProvider(provider.provider);
    setTest(
      error
        ? { state: "error", message: cloudErrorMessage(error, t) }
        : { state: "ok" },
    );
  };

  const fail = (message: string) => setTest({ state: "error", message });
  const canTest = provider.connected;

  return (
    <ListCard>
      <div className="flex flex-col gap-3 px-5 py-4">
        <div className="flex items-center gap-3">
          <BrandLogo id={provider.provider} size={20} />
          <div className="min-w-0 flex-1">
            <h3 className="text-[14px] font-medium text-text">{name}</h3>
            {custom && (
              <p className="text-[12.5px] text-ink-2">
                {t("settings.models.online.customDescription")}
              </p>
            )}
            {!provider.supports_vocabulary && (
              <p className="text-[12.5px] text-ink-3">
                {t("settings.models.online.noVocabulary")}
              </p>
            )}
          </div>
          <Status connected={provider.connected} />
          <Button
            variant="outline"
            size="sm"
            disabled={!canTest || test.state === "testing"}
            onClick={runTest}
          >
            {test.state === "testing"
              ? t("settings.models.online.testing")
              : t("settings.models.online.test")}
          </Button>
        </div>
        {custom && <CustomEndpointFields onError={fail} />}
        <KeyField
          provider={provider}
          optional={!provider.key_required}
          onSaved={() => void runTest()}
          onError={fail}
        />
        <TestResult test={test} />
      </div>
      {provider.models.map((model) => (
        <ModelLine
          key={model.id}
          model={model}
          active={model.id === currentModel}
          usable={provider.connected && !locked}
          onUse={() => onUse(model)}
        />
      ))}
    </ListCard>
  );
};

/** The Models page's online tab: providers, their keys, and their models. */
export const OnlineModels: React.FC = () => {
  const { t } = useTranslation();
  const { overview, load } = useCloudSttStore();
  const currentModel = useModelStore((s) => s.currentModel);
  const locked = useModelsLocked();
  const { settings, updateSetting, isUpdating } = useSettings();
  const { select, dialog } = useCloudModelSelect();

  useEffect(() => {
    void load();
  }, [load]);

  const meetingsLocal = settings?.meetings_use_local_model ?? true;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-[12px] pb-6 *:shrink-0">
      <p className="max-w-[62ch] text-[13.5px] leading-relaxed text-ink-2">
        {t("settings.models.online.description")}
      </p>

      {overview?.key_storage === "app_data" && (
        <Alert variant="warning">
          {t("settings.models.online.insecureStorage")}
        </Alert>
      )}

      <ListCard>
        <ListRow>
          <div className="min-w-0 flex-1">
            <p
              id="meetings-local-label"
              className="text-[14px] font-medium text-text"
            >
              {t("settings.models.online.meetingsLocal")}
            </p>
            <p className="text-[12.5px] text-ink-2">
              {t("settings.models.online.meetingsLocalDescription")}
            </p>
          </div>
          <Switch
            checked={meetingsLocal}
            disabled={isUpdating("meetings_use_local_model")}
            onChange={(on) => updateSetting("meetings_use_local_model", on)}
            ariaLabelledBy="meetings-local-label"
          />
        </ListRow>
      </ListCard>

      {overview?.providers.map((provider) => (
        <ProviderCard
          key={provider.provider}
          provider={provider}
          currentModel={currentModel}
          locked={locked}
          onUse={(model) => void select(model)}
        />
      ))}
      {dialog}
    </div>
  );
};
