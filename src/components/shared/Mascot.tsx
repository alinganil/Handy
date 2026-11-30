import React from "react";
import { HeedTile } from "../icons/HeedMark";

interface MascotProps {
  /** Height in px. */
  size: number;
  /** A one-off reaction, such as a tap (re-key it to play again). */
  animation?: "wave" | "slap" | null;
}

/** The app tile, used where onboarding needs a presence on screen. */
export const Mascot: React.FC<MascotProps> = ({ size, animation = null }) => (
  <span
    className={`block select-none ${animation === "slap" ? "animate-slap" : animation === "wave" ? "animate-rise" : ""}`}
  >
    <HeedTile size={size} radius={size * 0.24} />
  </span>
);
