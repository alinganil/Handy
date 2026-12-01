import React from "react";
import ReactDOM from "react-dom/client";
import MeetingPrompt from "./MeetingPrompt";
import "@/i18n";

// The panel floats over the call; a stray right-click must not open the
// webview's menu. Kept in dev for Inspect.
if (import.meta.env.PROD) {
  window.addEventListener("contextmenu", (e) => e.preventDefault());
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <MeetingPrompt />
  </React.StrictMode>,
);
