import React from "react";
import anthropic from "@/assets/logos/anthropic.png";
import apple from "@/assets/logos/apple.png";
import aws from "@/assets/logos/aws.png";
import cerebras from "@/assets/logos/cerebras.png";
import deepgram from "@/assets/logos/deepgram.svg";
import elevenlabs from "@/assets/logos/elevenlabs.svg";
import googleMeet from "@/assets/logos/google_meet.png";
import groq from "@/assets/logos/groq.svg";
import openai from "@/assets/logos/openai.svg";
import openrouter from "@/assets/logos/openrouter.png";
import teams from "@/assets/logos/teams.png";
import zai from "@/assets/logos/zai.svg";
import zoom from "@/assets/logos/zoom.png";
import { cn } from "@/lib/utils/cn";

/** Official icons shipped with the app (see assets/logos/SOURCES.md), keyed
 * by the ids the backend uses for meeting platforms and providers. */
const LOGOS: Record<string, string> = {
  anthropic,
  apple_intelligence: apple,
  bedrock_mantle: aws,
  cerebras,
  deepgram,
  elevenlabs,
  google_meet: googleMeet,
  groq,
  openai,
  openrouter,
  teams,
  zai,
  zoom,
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
