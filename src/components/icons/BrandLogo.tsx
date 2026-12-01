import React from "react";
import { cn } from "@/lib/utils/cn";

/** Logos shipped with the app (see assets/logos/SOURCES.md), keyed by file
 * name. `scripts/fetch-brand-logos.ts` writes them; nothing loads at runtime. */
const FILES = import.meta.glob<string>("@/assets/logos/*.{png,svg}", {
  eager: true,
  import: "default",
});

const BY_STEM: Record<string, string> = Object.fromEntries(
  Object.entries(FILES).map(([path, src]) => [
    path.slice(path.lastIndexOf("/") + 1, path.lastIndexOf(".")),
    src,
  ]),
);

/** Backend ids whose logo is filed under another brand. */
const ALIASES: Record<string, string> = {
  apple_intelligence: "apple",
  bedrock_mantle: "aws",
};

const LOGOS: Record<string, string> = {
  ...BY_STEM,
  ...Object.fromEntries(
    Object.entries(ALIASES)
      .filter(([, stem]) => stem in BY_STEM)
      .map(([id, stem]) => [id, BY_STEM[stem]]),
  ),
};

export const hasBrandLogo = (id: string | null | undefined) =>
  !!id && id in LOGOS;

/** A service's own logo, small and unaltered on a white tile so it reads in
 * both themes. Renders nothing for an id without one. */
export const BrandLogo: React.FC<{
  id: string | null | undefined;
  size?: number;
  className?: string;
}> = ({ id, size = 18, className }) => {
  const src = id ? LOGOS[id] : undefined;
  if (!src) return null;
  return (
    <span
      aria-hidden="true"
      style={{ width: size, height: size, borderRadius: size * 0.25 }}
      className={cn(
        "inline-grid shrink-0 place-items-center overflow-hidden bg-white ring-1 ring-black/10 dark:ring-white/10",
        className,
      )}
    >
      <img
        src={src}
        alt=""
        draggable={false}
        className="size-full object-contain select-none"
      />
    </span>
  );
};
