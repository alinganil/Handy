import React from "react";
import { motion, useReducedMotion } from "motion/react";
import { cn } from "@/lib/utils/cn";

/** The brand's three light sources: indigo, vermilion and amber. */
const GLOWS = [
  { color: "rgb(109 107 224 / 0.55)", x: "78%", y: "20%", size: "62%" },
  { color: "rgb(255 128 102 / 0.42)", x: "92%", y: "88%", size: "52%" },
  { color: "rgb(242 196 109 / 0.32)", x: "60%", y: "110%", size: "46%" },
];

/**
 * Slowly drifting brand glows under film grain. Fills its positioned parent
 * and sits behind its content, so the parent should set `isolate` and the
 * dark base colour.
 */
export const HeroGlow: React.FC<{ className?: string }> = ({ className }) => {
  const reduce = useReducedMotion();
  return (
    <div aria-hidden className={cn("absolute inset-0 -z-10", className)}>
      {GLOWS.map((glow, i) => (
        <motion.div
          key={glow.color}
          className="absolute rounded-full blur-3xl"
          style={{
            background: glow.color,
            width: glow.size,
            aspectRatio: "1",
            left: glow.x,
            top: glow.y,
            translateX: "-50%",
            translateY: "-50%",
          }}
          animate={
            reduce ? undefined : { x: [0, 18, -10, 0], y: [0, -12, 8, 0] }
          }
          transition={{
            duration: 14 + i * 4,
            repeat: Infinity,
            ease: "easeInOut",
          }}
        />
      ))}
      <div className="heed-hero-grain absolute inset-0" />
    </div>
  );
};
