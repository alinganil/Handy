import React, { useState, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { getVersion } from "@tauri-apps/api/app";
import { version as packageVersion } from "../../../package.json";

import ModelSelector from "../model-selector";
import UpdateChecker from "../update-checker";
import NoticeChip from "./NoticeChip";
import TranscriptionStatus from "./TranscriptionStatus";

interface FooterProps {
  onShowHistory: () => void;
}

const Footer: React.FC<FooterProps> = ({ onShowHistory }) => {
  const { t } = useTranslation();
  // The build's own version until Tauri answers, and outside Tauri entirely.
  const [version, setVersion] = useState(packageVersion);

  useEffect(() => {
    getVersion()
      .then((appVersion) => {
        if (appVersion) setVersion(appVersion);
      })
      .catch(() => {});
  }, []);

  return (
    <div className="heed-footer w-full border-t border-line bg-sidebar">
      <div className="flex h-8 justify-between items-center text-xs px-3 text-ink-2">
        <div className="flex min-w-0 items-center gap-3">
          <ModelSelector />
          <TranscriptionStatus onShowHistory={onShowHistory} />
        </div>

        <div className="flex shrink-0 items-center gap-3">
          {/* Renders nothing while update checks are off. */}
          <UpdateChecker />
          <span className="text-ink-3 tabular-nums">
            {t("footer.version", { version })}
          </span>
          <NoticeChip />
        </div>
      </div>
    </div>
  );
};

export default Footer;
