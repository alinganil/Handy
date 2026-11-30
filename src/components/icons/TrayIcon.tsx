/** The menu bar mark, matching src-tauri/resources/tray_*.png. The stem uses
 * currentColor like a macOS template image; recording turns the dot red. */
type TrayIconState = "idle" | "recording" | "transcribing";

const TrayIcon = ({
  state,
  size,
}: {
  state: TrayIconState;
  size: number | string;
}) => (
  <svg
    width={size}
    height={size}
    viewBox="0 0 24 24"
    fill="none"
    aria-hidden="true"
    xmlns="http://www.w3.org/2000/svg"
  >
    <path
      d="M7 3.5V20.5M7 13a5 5 0 0 1 10 0"
      stroke="currentColor"
      strokeWidth="3"
      strokeLinecap="round"
    />
    {state === "transcribing" ? (
      <circle cx="17" cy="19" r="2.1" stroke="currentColor" strokeWidth="1.6" />
    ) : (
      <circle
        cx="17"
        cy="19"
        r="2.5"
        fill={state === "recording" ? "var(--color-rec)" : "currentColor"}
        className={state === "recording" ? "animate-breathe" : undefined}
      />
    )}
  </svg>
);

export default TrayIcon;
