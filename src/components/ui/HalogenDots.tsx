import React, { useEffect, useRef } from "react";
import { useAnimate, useReducedMotion } from "motion/react";
import { cn } from "@/lib/utils/cn";

const COLS = 6;
const ROWS = 3;
const DOTS = Array.from({ length: COLS * ROWS }, (_, i) => i);

const REST = 0.25;
// How far the live mic level lifts the resting brightness.
const LEVEL_LIFT = 0.35;
// The front crosses the 8 diagonals in ~280 ms; each dot's flash is short
// enough that the light reads as a moving band, not a block.
const STEP = 0.04;
const FLASH = 0.32;

/** A dot's diagonal, counted from the top-left corner. */
const diagonal = (i: number) => (i % COLS) + Math.floor(i / COLS);

interface HalogenDotsProps {
  /** Elapsed whole seconds; each change sends one wave across the grid. */
  tick: number;
  /** Holds the grid at a steady dim, with no wave. */
  paused?: boolean;
  /** Live input level, 0–1, raises the resting brightness. */
  level?: number;
  className?: string;
}

/**
 * A grid of dots in the recording colour that a wave of light sweeps through
 * once a second, like an old halogen display.
 *
 * Each dot is a dim base plus a hot filament layer on top. The wave only
 * animates the filament's opacity and scale, so it stays on the compositor.
 */
export const HalogenDots: React.FC<HalogenDotsProps> = ({
  tick,
  paused = false,
  level = 0,
  className,
}) => {
  const [scope, animate] = useAnimate<HTMLSpanElement>();
  const reduce = useReducedMotion();
  const lastTick = useRef(tick);

  useEffect(() => {
    if (tick === lastTick.current) return;
    lastTick.current = tick;
    if (paused || !scope.current) return;

    const controls = reduce
      ? animate(
          "[data-filament]",
          { opacity: [0, 0.35, 0] },
          { duration: 0.7, ease: "easeInOut" },
        )
      : animate(
          "[data-filament]",
          // Fast strike past full, then a slow filament cool-down.
          { opacity: [0, 1, 0.8, 0], scale: [0.9, 1.3, 1.1, 1] },
          {
            duration: FLASH,
            times: [0, 0.22, 0.45, 1],
            ease: ["easeOut", "easeOut", "easeIn"],
            delay: (i: number) => diagonal(i) * STEP,
          },
        );
    return () => controls.stop();
  }, [tick, paused, reduce, animate, scope]);

  const rest = paused
    ? REST
    : REST + LEVEL_LIFT * Math.min(1, Math.max(0, level));

  return (
    <span
      ref={scope}
      aria-hidden
      className={cn("grid grid-cols-6 gap-[2px]", className)}
    >
      {DOTS.map((i) => (
        <span key={i} className="relative size-[3px]">
          <span
            className="absolute inset-0 rounded-full bg-rec transition-opacity duration-150"
            style={{ opacity: rest }}
          />
          <span
            data-filament
            className="absolute inset-0 rounded-full opacity-0"
            style={{
              background:
                "color-mix(in oklab, var(--color-rec), rgb(242 196 109) 45%)",
              boxShadow:
                "0 0 3px 0.5px color-mix(in oklab, var(--color-rec) 85%, transparent), 0 0 5px 1px color-mix(in oklab, var(--color-rec) 35%, transparent)",
            }}
          />
        </span>
      ))}
    </span>
  );
};
