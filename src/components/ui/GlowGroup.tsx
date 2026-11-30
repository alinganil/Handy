import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  animate,
  motion,
  useMotionValue,
  useReducedMotion,
} from "motion/react";
import { cn } from "@/lib/utils/cn";

/** What can light up: enabled buttons, or anything marked `data-glow-item`. */
const ITEM = "button:not(:disabled), [data-glow-item]";
/** How far the glow reaches past its item, as a multiple of the item's size. */
const REACH = 1.5;
const SLIDE = {
  type: "spring",
  stiffness: 420,
  damping: 34,
  mass: 0.7,
} as const;

interface Spot {
  x: number;
  y: number;
  size: number;
}

/**
 * A row of icon buttons with a soft brand glow behind the one under the
 * pointer or keyboard focus. The glow slides between items on a spring and
 * fades when neither is in the group. It's absolutely positioned, so it
 * never moves the layout.
 */
export const GlowGroup: React.FC<{
  children: React.ReactNode;
  className?: string;
}> = ({ children, className }) => {
  const reduce = useReducedMotion();
  const ref = useRef<HTMLDivElement>(null);
  const current = useRef<HTMLElement | null>(null);
  const hovered = useRef<HTMLElement | null>(null);
  const [lit, setLit] = useState(false);
  const x = useMotionValue(0);
  const y = useMotionValue(0);
  const size = useMotionValue(0);

  const itemAt = useCallback((target: EventTarget | null) => {
    const group = ref.current;
    if (!(target instanceof Element) || !group) return null;
    const item = target.closest<HTMLElement>(ITEM);
    return item && group.contains(item) ? item : null;
  }, []);

  const place = useCallback(
    (item: HTMLElement, jump: boolean) => {
      const group = ref.current;
      if (!group) return;
      const box = group.getBoundingClientRect();
      const rect = item.getBoundingClientRect();
      const reach = Math.max(rect.width, rect.height) * REACH;
      const spot: Spot = {
        x: rect.left - box.left + rect.width / 2 - reach / 2,
        y: rect.top - box.top + rect.height / 2 - reach / 2,
        size: reach,
      };
      const values = [
        [x, spot.x],
        [y, spot.y],
        [size, spot.size],
      ] as const;
      for (const [value, to] of values) {
        if (jump || reduce) value.jump(to);
        else animate(value, to, SLIDE);
      }
    },
    [x, y, size, reduce],
  );

  const show = useCallback(
    (item: HTMLElement | null) => {
      if (item === current.current) return;
      const wasLit = current.current !== null;
      current.current = item;
      if (item) place(item, !wasLit);
      setLit(item !== null);
    },
    [place],
  );

  const focused = () => {
    const active = document.activeElement;
    return active instanceof HTMLElement && active.matches(":focus-visible")
      ? itemAt(active)
      : null;
  };

  // Items can move while lit, e.g. when a search field opens beside them.
  useEffect(() => {
    const group = ref.current;
    if (!group || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (current.current?.isConnected) place(current.current, true);
      else if (current.current) show(null);
    });
    observer.observe(group);
    return () => observer.disconnect();
  }, [place, show]);

  return (
    <div
      ref={ref}
      className={cn(
        "relative flex items-center [&>*:not([data-glow-layer])]:relative",
        className,
      )}
      // Gaps between items keep the glow where it is, so it can slide.
      onPointerOver={(e) => {
        const item = e.pointerType === "touch" ? null : itemAt(e.target);
        if (!item) return;
        hovered.current = item;
        show(item);
      }}
      onPointerLeave={() => {
        hovered.current = null;
        show(focused());
      }}
      onFocus={(e) => {
        const item = itemAt(e.target);
        if (item?.matches(":focus-visible")) show(item);
      }}
      onBlur={(e) => {
        if (!itemAt(e.relatedTarget)) show(hovered.current);
      }}
    >
      <motion.span
        aria-hidden
        data-glow-layer
        className="pointer-events-none absolute top-0 left-0"
        style={{ x, y, width: size, height: size }}
        initial={false}
        animate={{
          opacity: lit ? 1 : 0,
          scale: lit || reduce ? 1 : 0.6,
        }}
        transition={{
          duration: reduce ? 0.12 : 0.28,
          ease: [0.22, 1, 0.36, 1],
        }}
      >
        <span className="heed-glow block size-full rounded-full" />
      </motion.span>
      {children}
    </div>
  );
};
