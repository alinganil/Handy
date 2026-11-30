import React from "react";

interface MarkProps {
  size?: number;
  className?: string;
}

/** The "h" with a full stop. The stem follows `currentColor`. */
export const HeedMark: React.FC<MarkProps & { dot?: string }> = ({
  size = 24,
  className,
  dot = "var(--color-logo-primary)",
}) => (
  <svg
    width={size}
    height={size}
    viewBox="0 0 24 24"
    fill="none"
    aria-hidden="true"
    className={className}
  >
    <path
      d="M7 3.5V20.5M7 13a5 5 0 0 1 10 0v1.5"
      stroke="currentColor"
      strokeWidth="2.5"
      strokeLinecap="round"
    />
    <circle cx="17" cy="19.25" r="2" fill={dot} />
  </svg>
);

/** The app icon: the mark on an ink tile. */
export const HeedTile: React.FC<MarkProps & { radius?: number }> = ({
  size = 20,
  radius,
  className = "",
}) => (
  <span
    style={{ width: size, height: size, borderRadius: radius ?? size * 0.25 }}
    className={`grid shrink-0 place-items-center bg-text text-background ${className}`}
  >
    {/* The tile is ink, so its dot takes the other theme's accent. */}
    <HeedMark size={Math.round(size * 0.72)} dot="var(--color-tile-dot)" />
  </span>
);

/** "heed" in single strokes. For marketing surfaces, not app chrome. */
export const HeedWordmark: React.FC<{ width?: number; className?: string }> = ({
  width = 72,
  className,
}) => (
  <svg
    width={width}
    height={(width * 24) / 72}
    viewBox="0 0 72 24"
    fill="none"
    stroke="currentColor"
    strokeWidth="3"
    strokeLinecap="round"
    strokeLinejoin="round"
    role="img"
    aria-label="Heed"
    className={className}
  >
    <path d="M1.5 1.5V22.5M1.5 15a6 6 0 0 1 12 0v7.5" />
    <path d="M19 15.75H32.5A6.75 6.75 0 1 0 30.52 20.52" />
    <path d="M38 15.75H51.5A6.75 6.75 0 1 0 49.52 20.52" />
    <circle cx="63.75" cy="15.75" r="6.75" />
    <path d="M70.5 1.5V22.5" />
  </svg>
);
