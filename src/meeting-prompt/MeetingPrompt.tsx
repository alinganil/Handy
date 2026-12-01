import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import "./MeetingPrompt.css";
import {
  commands,
  events,
  type MeetingPrompt as Prompt,
  type MeetingPromptAnswer,
} from "@/bindings";
import i18n, { syncLanguageFromSettings } from "@/i18n";
import { getLanguageDirection } from "@/lib/utils/rtl";

/**
 * The floating "Meeting in Zoom · Take notes?" pill. The backend shows and
 * hides the panel; this only draws the prompt it sends and answers it.
 */
const MeetingPrompt: React.FC = () => {
  const { t } = useTranslation();
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  // Bumped per prompt so the pill animates in each time it is shown.
  const [shown, setShown] = useState(0);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const take = (next: Prompt | null) => {
      setPrompt(next);
      setBusy(false);
      setShown((n) => n + 1);
    };
    // The panel can load after the first prompt was sent.
    commands.getMeetingPrompt().then((current) => current && take(current));
    const unlisten = events.meetingPrompt.listen(async ({ payload }) => {
      await syncLanguageFromSettings();
      take(payload);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  if (!prompt) return null;

  const answer = async (choice: MeetingPromptAnswer) => {
    if (busy) return;
    setBusy(true);
    // Failures are raised as notices by the backend.
    await commands.answerMeetingPrompt(choice);
    setBusy(false);
  };

  const started = prompt.kind === "started";
  const title = started
    ? t("meetings.prompt.started", { app: prompt.app })
    : t("meetings.prompt.ended");
  const question = started
    ? t("meetings.prompt.takeNotesQuestion")
    : t("meetings.prompt.stopNotesQuestion");
  const dismiss = started ? "not_now" : "keep_going";
  const dismissLabel = started
    ? t("meetings.prompt.notNow")
    : t("meetings.prompt.keepGoing");

  return (
    <div className="mp-stage" dir={getLanguageDirection(i18n.language)}>
      <div
        key={shown}
        className="mp-pill"
        role="alertdialog"
        aria-label={`${title} · ${question}`}
      >
        <span className={started ? "mp-dot" : "mp-dot mp-dot-ended"} />
        <span className="mp-text">
          <span className="mp-title">{title}</span>
          <span className="mp-question">{question}</span>
        </span>
        {started ? (
          <>
            {prompt.can_send_bot && (
              <button
                className="mp-button mp-ghost"
                disabled={busy}
                onClick={() => answer("send_bot")}
              >
                {t("meetings.prompt.sendBot")}
              </button>
            )}
            <button
              className="mp-button mp-primary"
              disabled={busy}
              onClick={() => answer("take_notes")}
            >
              {t("meetings.prompt.takeNotes")}
            </button>
          </>
        ) : (
          <button
            className="mp-button mp-stop"
            disabled={busy}
            onClick={() => answer("stop_notes")}
          >
            {t("meetings.prompt.stopNotes")}
          </button>
        )}
        <button
          className="mp-close"
          disabled={busy}
          onClick={() => answer(dismiss)}
          title={dismissLabel}
          aria-label={dismissLabel}
        >
          <X size={14} strokeWidth={2} />
        </button>
      </div>
    </div>
  );
};

export default MeetingPrompt;
