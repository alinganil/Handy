import React from "react";

/** Heed's own icons for the main sections: rounded strokes, and the brand's
 * full stop as a dot that takes the accent when the section is open. Each
 * moves a little when its row is hovered (see `.heed-icon` in App.css). */
export interface SectionIconProps {
  size?: number | string;
  strokeWidth?: number;
  className?: string;
}

const Frame: React.FC<
  SectionIconProps & { name: string; children: React.ReactNode }
> = ({ size = 16, strokeWidth = 1.75, className = "", name, children }) => (
  <svg
    width={size}
    height={size}
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    strokeWidth={strokeWidth}
    strokeLinecap="round"
    strokeLinejoin="round"
    aria-hidden="true"
    className={`heed-icon heed-icon-${name} ${className}`}
  >
    {children}
  </svg>
);

const Dot: React.FC<{ cx: number; cy: number; r?: number }> = ({
  cx,
  cy,
  r = 1.6,
}) => (
  <circle
    className="heed-icon-dot"
    cx={cx}
    cy={cy}
    r={r}
    fill="var(--icon-dot, currentColor)"
    stroke="none"
  />
);

export const HomeIcon: React.FC<SectionIconProps> = (props) => (
  <Frame name="home" {...props}>
    <path d="M4 10.5 12 4l8 6.5V19a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 19z" />
    <Dot cx={12} cy={15} />
  </Frame>
);

export const MeetingsIcon: React.FC<SectionIconProps> = (props) => (
  <Frame name="meetings" {...props}>
    <path className="heed-bar" d="M5 10v4" />
    <path className="heed-bar" d="M9 7v10" />
    <path className="heed-bar" d="M13 5v14" />
    <path className="heed-bar" d="M17 9v6" />
    <Dot cx={20.5} cy={17.5} r={1.4} />
  </Frame>
);

export const TasksIcon: React.FC<SectionIconProps> = (props) => (
  <Frame name="tasks" {...props}>
    <rect x="3.5" y="3.5" width="17" height="17" rx="5" />
    <path className="heed-check" d="m8 12.5 2.8 2.7L16.5 9" pathLength={1} />
  </Frame>
);

export const DictionaryIcon: React.FC<SectionIconProps> = (props) => (
  <Frame name="dictionary" {...props}>
    <path d="M5 5.5A2.5 2.5 0 0 1 7.5 3H19v15H7.5A2.5 2.5 0 0 0 5 20.5z" />
    <path className="heed-line" d="M9 8h6" />
    <Dot cx={12} cy={12.5} r={1.4} />
  </Frame>
);

export const SnippetsIcon: React.FC<SectionIconProps> = (props) => (
  <Frame name="snippets" {...props}>
    <path d="M8 4H6.5A2.5 2.5 0 0 0 4 6.5v11A2.5 2.5 0 0 0 6.5 20H8" />
    <path d="M16 4h1.5A2.5 2.5 0 0 1 20 6.5v11a2.5 2.5 0 0 1-2.5 2.5H16" />
    <path className="heed-line" d="M8.5 12h4" />
    <Dot cx={15.5} cy={12} r={1.4} />
  </Frame>
);

export const StyleIcon: React.FC<SectionIconProps> = (props) => (
  <Frame name="style" {...props}>
    <path d="M3.5 6h10M8.5 6v13" />
    <path className="heed-small" d="M14 11.5h6M17 11.5V19" />
    <Dot cx={20.5} cy={5.5} r={1.4} />
  </Frame>
);

export const HistoryIcon: React.FC<SectionIconProps> = (props) => (
  <Frame name="history" {...props}>
    <path d="M4 12a8 8 0 1 0 2.4-5.7" />
    <path d="M4 4v3.5h3.5" />
    <path className="heed-hand" d="M12 8v4l2.5 1.5" />
  </Frame>
);

export const TransformsIcon: React.FC<SectionIconProps> = (props) => (
  <Frame name="transforms" {...props}>
    <g className="heed-wand">
      <path d="M4.5 19.5 14.5 9.5" />
      <path d="m13 8 3 3" />
    </g>
    <path className="heed-spark" d="M18 3.5v4M16 5.5h4" />
    <Dot cx={8.5} cy={6} r={1.4} />
  </Frame>
);
