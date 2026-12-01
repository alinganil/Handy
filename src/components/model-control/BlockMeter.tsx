import React, { useEffect, useMemo, useRef } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";

// The meter's idea, a bar that fills with small coloured blocks as it tallies
// each kind of data and crumbles them away as space is freed, comes from
// keshav's "Storage scanner" (bencho.dev/finds/kshvbgde-storage-scan). This is
// Heed's own take on it; no code or visuals are shared.

/** One kind of data in a meter, already given its share of blocks. */
export interface MeterSegment {
  key: string;
  /** Blocks this segment fills. */
  count: number;
  /** A CSS colour, usually one of the `--meter-*` tokens. */
  color: string;
  /** Milliseconds between this segment's blocks as they fill. */
  stagger?: number;
}

interface BlockMeterProps {
  segments: MeterSegment[];
  /** Sockets in the bar; blocks the segments don't fill stay empty. */
  blocks: number;
  /** Milliseconds between blocks filling, for segments that don't set one. */
  stagger?: number;
  /** Waited before the first new block fills. */
  delay?: number;
  /** Called once the bar has caught up with a change: after removed blocks
   * finish crumbling, or straight away when nothing was removed. */
  onSettled?: () => void;
  label: string;
}

/** Spread of the crumble, first block to last, before each one's own fall. */
const CRUMBLE_SPREAD_MS = 360;
const GAP_PX = 2;
const BLOCK_PX = 7;
const ROWS = 2;

interface Block {
  key: string;
  color: string;
  index: number;
  stagger: number;
}

/** A small, stable pseudo-random number in [0, 1) per block, so each crumbles
 * its own way without changing between renders. */
const jitter = (key: string) => {
  let h = 2166136261;
  for (let i = 0; i < key.length; i++)
    h = Math.imul(h ^ key.charCodeAt(i), 16777619);
  return ((h >>> 0) % 1000) / 1000;
};

/** A horizontal bar of small blocks. New blocks drop in left to right; blocks
 * that go away crumble right to left: each falls a few pixels, tips and fades.
 * With reduced motion both are plain fades. */
export const BlockMeter: React.FC<BlockMeterProps> = ({
  segments,
  blocks,
  stagger = 30,
  delay = 0,
  onSettled,
  label,
}) => {
  const reduce = useReducedMotion();
  const filled = useMemo(() => {
    const out: Block[] = [];
    for (const segment of segments)
      for (let n = 0; n < segment.count && out.length < blocks; n++)
        out.push({
          key: `${segment.key}:${n}`,
          color: segment.color,
          index: out.length,
          stagger: segment.stagger ?? stagger,
        });
    return out;
  }, [segments, blocks, stagger]);

  // What was on screen last time, to tell new blocks from removed ones.
  const previous = useRef<Block[]>([]);
  const currentKeys = new Set(filled.map((b) => b.key));
  const previousKeys = new Set(previous.current.map((b) => b.key));

  // Each block keeps the delay it was given when it first appeared, so a
  // later render can't restart or re-time its fill.
  const enterDelays = useRef(new Map<string, number>());
  let clock = delay;
  for (const block of filled) {
    if (previousKeys.has(block.key) || enterDelays.current.has(block.key))
      continue;
    enterDelays.current.set(block.key, clock / 1000);
    clock += block.stagger;
  }

  const removed = previous.current
    .filter((b) => !currentKeys.has(b.key))
    .sort((a, b) => b.index - a.index);
  const exitDelay = new Map<string, number>();
  const step =
    removed.length > 1 ? CRUMBLE_SPREAD_MS / (removed.length - 1) : 0;
  removed.forEach((b, rank) => exitDelay.set(b.key, (rank * step) / 1000));

  const signature = filled.map((b) => b.key).join("|");
  const settledRef = useRef(onSettled);
  settledRef.current = onSettled;
  useEffect(() => {
    const hadRemovals = previous.current.some((b) => !currentKeys.has(b.key));
    previous.current = filled;
    for (const key of enterDelays.current.keys())
      if (!currentKeys.has(key)) enterDelays.current.delete(key);
    if (!hadRemovals) settledRef.current?.();
    // `signature` names the blocks on screen; the rest follows from it.
  }, [signature]);

  // Blocks sit in a short grid, filled column by column so the tally still
  // runs left to right.
  const cols = Math.ceil(blocks / ROWS);
  const cell = `((100% - ${(cols - 1) * GAP_PX}px) / ${cols})`;
  const place = (index: number): React.CSSProperties => ({
    position: "absolute",
    width: `calc${cell}`,
    height: BLOCK_PX,
    left: `calc(${Math.floor(index / ROWS)} * (${cell} + ${GAP_PX}px))`,
    top: (index % ROWS) * (BLOCK_PX + GAP_PX),
  });

  return (
    <div
      role="img"
      aria-label={label}
      className="relative w-full"
      style={{
        direction: "ltr",
        height: ROWS * BLOCK_PX + (ROWS - 1) * GAP_PX,
      }}
    >
      {Array.from({ length: blocks }, (_, i) => (
        <span
          key={i}
          className="rounded-[2px]"
          style={{ ...place(i), background: "var(--meter-socket)" }}
        />
      ))}
      <AnimatePresence
        initial
        custom={exitDelay}
        onExitComplete={() => settledRef.current?.()}
      >
        {filled.map((block) => {
          const j = jitter(block.key);
          const enter = enterDelays.current.get(block.key) ?? 0;
          return (
            <motion.span
              key={block.key}
              layout={!reduce}
              className="rounded-[2px]"
              style={{ ...place(block.index), background: block.color }}
              initial={
                reduce ? { opacity: 0 } : { opacity: 0, y: -5, scale: 0.6 }
              }
              animate={{
                opacity: 1,
                y: 0,
                scale: 1,
                rotate: 0,
                transition: reduce
                  ? { duration: 0.18 }
                  : {
                      delay: enter,
                      type: "spring",
                      stiffness: 520,
                      damping: 28,
                      opacity: { delay: enter, duration: 0.12 },
                    },
              }}
              variants={{
                crumble: (delays: Map<string, number>) => {
                  if (reduce)
                    return { opacity: 0, transition: { duration: 0.2 } };
                  const d = delays.get(block.key) ?? 0;
                  return {
                    opacity: 0,
                    y: 5 + j * 5,
                    rotate: (j < 0.5 ? -1 : 1) * (6 + j * 10),
                    scale: 0.85,
                    transition: {
                      delay: d,
                      type: "spring",
                      stiffness: 260,
                      damping: 16,
                      opacity: { delay: d + 0.08, duration: 0.18 },
                    },
                  };
                },
              }}
              exit="crumble"
            />
          );
        })}
      </AnimatePresence>
    </div>
  );
};
