import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type McpStatus, type Result } from "@/bindings";
import { notify } from "@/stores/noticeStore";
import { Button } from "../ui/Button";
import { Input } from "../ui/Input";
import { SettingContainer } from "../ui/SettingContainer";
import { SettingsGroup } from "../ui/SettingsGroup";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { copyToClipboard } from "./history/clipboard";

const mask = (token: string) => (token ? "•".repeat(24) : "");

const claudeCodeCommand = (url: string, token: string) =>
  `claude mcp add --transport http heed ${url} --header "Authorization: Bearer ${token}"`;

const jsonConfig = (url: string, token: string) =>
  JSON.stringify(
    {
      mcpServers: {
        heed: {
          type: "http",
          url,
          headers: { Authorization: `Bearer ${token}` },
        },
      },
    },
    null,
    2,
  );

const Snippet: React.FC<{
  shown: string;
  onCopy: () => void;
  copyLabel: string;
}> = ({ shown, onCopy, copyLabel }) => (
  <div className="flex items-start gap-2">
    <pre className="min-w-0 flex-1 overflow-x-auto rounded-[10px] border border-line bg-background px-3 py-2.5 font-mono text-xs leading-relaxed text-text whitespace-pre-wrap break-all select-text">
      {shown}
    </pre>
    <Button variant="secondary" size="sm" onClick={onCopy} className="shrink-0">
      {copyLabel}
    </Button>
  </div>
);

export const McpServer: React.FC = () => {
  const { t } = useTranslation();
  const [status, setStatus] = useState<McpStatus | null>(null);
  const [port, setPort] = useState("");
  const [busy, setBusy] = useState(false);
  const [tokenShown, setTokenShown] = useState(false);
  const [copied, setCopied] = useState<string | null>(null);

  const show = (next: McpStatus) => {
    setStatus(next);
    setPort(String(next.port));
  };

  useEffect(() => {
    commands.getMcpStatus().then(show).catch(console.error);
  }, []);

  const run = async (call: () => Promise<Result<McpStatus, string>>) => {
    setBusy(true);
    try {
      const result = await call();
      if (result.status === "ok") {
        show(result.data);
      } else {
        notify({
          title: t("settings.advanced.mcp.updateFailed"),
          detail: result.error,
        });
        show(await commands.getMcpStatus());
      }
    } finally {
      setBusy(false);
    }
  };

  const copy = async (what: string, text: string) => {
    if (await copyToClipboard(text)) {
      setCopied(what);
      setTimeout(() => setCopied((c) => (c === what ? null : c)), 2000);
    } else {
      notify({ title: t("settings.advanced.mcp.copyFailed") });
    }
  };
  const copyLabel = (what: string) =>
    copied === what
      ? t("settings.advanced.mcp.copied")
      : t("settings.advanced.mcp.copy");

  const applyPort = () => {
    if (!status) return;
    const value = Number(port);
    if (!Number.isInteger(value) || value < 1 || value > 65535) {
      setPort(String(status.port));
      return;
    }
    if (value !== status.port) {
      run(() => commands.setMcpPort(value));
    }
  };

  if (!status) return null;

  const shownToken = tokenShown ? status.token : mask(status.token);
  const statusText = status.running
    ? t("settings.advanced.mcp.status.running", { url: status.url })
    : status.error
      ? t("settings.advanced.mcp.status.error", { error: status.error })
      : t("settings.advanced.mcp.status.stopped");

  return (
    <SettingsGroup
      title={t("settings.advanced.groups.mcp")}
      description={t("settings.advanced.mcp.groupDescription")}
    >
      <ToggleSwitch
        checked={status.enabled}
        onChange={(enabled) => run(() => commands.setMcpEnabled(enabled))}
        isUpdating={busy}
        label={t("settings.advanced.mcp.enable.label")}
        description={t("settings.advanced.mcp.enable.description")}
        descriptionMode="tooltip"
        grouped
      />
      {status.enabled && (
        <>
          <SettingContainer
            title={t("settings.advanced.mcp.status.title")}
            description={t("settings.advanced.mcp.status.description")}
            grouped
          >
            <span
              className={`block max-w-[260px] text-end text-[13px] break-all ${status.running ? "text-ink-2" : "text-error"} select-text`}
            >
              {statusText}
            </span>
          </SettingContainer>

          <SettingContainer
            title={t("settings.advanced.mcp.port.title")}
            description={t("settings.advanced.mcp.port.description")}
            grouped
          >
            <Input
              type="number"
              min="1"
              max="65535"
              value={port}
              onChange={(e) => setPort(e.target.value)}
              onBlur={applyPort}
              onKeyDown={(e) => e.key === "Enter" && applyPort()}
              disabled={busy}
              className="w-24"
            />
          </SettingContainer>

          <ToggleSwitch
            checked={status.bind_all}
            onChange={(bindAll) => run(() => commands.setMcpBindAll(bindAll))}
            isUpdating={busy}
            label={t("settings.advanced.mcp.bindAll.label")}
            description={t("settings.advanced.mcp.bindAll.warning")}
            descriptionMode="inline"
            grouped
          />

          <SettingContainer
            title={t("settings.advanced.mcp.token.title")}
            description={t("settings.advanced.mcp.token.description")}
            layout="stacked"
            grouped
          >
            <div className="flex items-center gap-1.5">
              <code className="flex h-9 min-w-0 flex-1 items-center truncate rounded-[10px] border border-line bg-background px-3 font-mono text-xs text-ink-2 select-text">
                {shownToken}
              </code>
              <Button
                variant="ghost"
                size="md"
                onClick={() => setTokenShown(!tokenShown)}
              >
                {tokenShown
                  ? t("settings.advanced.mcp.token.hide")
                  : t("settings.advanced.mcp.token.show")}
              </Button>
              <Button
                variant="secondary"
                size="md"
                onClick={() => copy("token", status.token)}
              >
                {copyLabel("token")}
              </Button>
              <Button
                variant="secondary"
                size="md"
                disabled={busy}
                onClick={() => run(() => commands.regenerateMcpToken())}
              >
                {t("settings.advanced.mcp.token.regenerate")}
              </Button>
            </div>
          </SettingContainer>

          <SettingContainer
            title={t("settings.advanced.mcp.connect.title")}
            description={t("settings.advanced.mcp.connect.description")}
            descriptionMode="inline"
            layout="stacked"
            grouped
          >
            <div className="space-y-2">
              <p className="text-[13px] font-medium text-ink-2">
                {t("settings.advanced.mcp.connect.claudeCode")}
              </p>
              <Snippet
                shown={claudeCodeCommand(status.url, shownToken)}
                onCopy={() =>
                  copy("claude", claudeCodeCommand(status.url, status.token))
                }
                copyLabel={copyLabel("claude")}
              />
              <p className="pt-2 text-[13px] font-medium text-ink-2">
                {t("settings.advanced.mcp.connect.json")}
              </p>
              <Snippet
                shown={jsonConfig(status.url, shownToken)}
                onCopy={() =>
                  copy("json", jsonConfig(status.url, status.token))
                }
                copyLabel={copyLabel("json")}
              />
            </div>
          </SettingContainer>
        </>
      )}
    </SettingsGroup>
  );
};
