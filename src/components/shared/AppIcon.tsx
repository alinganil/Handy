import React, { useEffect, useState } from "react";
import { commands } from "@/bindings";
import { cn } from "@/lib/utils/cn";

/** Icons already asked for, as data URLs, or `null` when there is none.
 * Shared by every row so each app is fetched once per session. */
const icons = new Map<string, string | null>();
const pending = new Map<string, Promise<string | null>>();

const fetchIcon = (appId: string) => {
  let request = pending.get(appId);
  if (!request) {
    request = commands
      .getAppIcon(appId)
      .then((r) => (r.status === "ok" ? r.data : null))
      .catch(() => null)
      .then((icon) => {
        icons.set(appId, icon);
        pending.delete(appId);
        return icon;
      });
    pending.set(appId, request);
  }
  return request;
};

/** The icon of the app a dictation went into, or a lettered tile when the
 * app has none to show. */
export const AppIcon: React.FC<{
  appId: string;
  name: string;
  size?: number;
  className?: string;
}> = ({ appId, name, size = 20, className }) => {
  const [icon, setIcon] = useState(() => icons.get(appId));

  useEffect(() => {
    let live = true;
    setIcon(icons.get(appId));
    if (!icons.has(appId))
      void fetchIcon(appId).then((found) => live && setIcon(found));
    return () => {
      live = false;
    };
  }, [appId]);

  if (icon)
    return (
      <img
        src={icon}
        alt=""
        title={name}
        width={size}
        height={size}
        draggable={false}
        className={cn("shrink-0 select-none", className)}
      />
    );

  return (
    <span
      title={name}
      aria-hidden="true"
      style={{
        width: size,
        height: size,
        fontSize: Math.round(size * 0.55),
        borderRadius: Math.round(size * 0.25),
      }}
      className={cn(
        "grid shrink-0 place-items-center bg-line font-medium text-ink-2 uppercase select-none",
        // Keep the slot while the icon loads, without flashing a letter.
        icon === undefined && "text-transparent",
        className,
      )}
    >
      {name.trim().charAt(0)}
    </span>
  );
};
