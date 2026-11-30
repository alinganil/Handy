import React, { useId } from "react";
import { motion } from "motion/react";
import { cn } from "@/lib/utils/cn";

/** A page's title row: the display-face heading, an optional count beside it,
 * and its actions at the end. */
export const PageHeader: React.FC<{
  title: React.ReactNode;
  meta?: React.ReactNode;
  actions?: React.ReactNode;
  description?: React.ReactNode;
}> = ({ title, meta, actions, description }) => (
  <header className="mb-6">
    <div className="flex min-h-10 items-center gap-3">
      <h1 className="heed-display text-[30px] leading-9">{title}</h1>
      {meta && (
        <span className="self-end pb-1 text-[13px] text-ink-2 tabular-nums">
          {meta}
        </span>
      )}
      {actions && (
        <div className="ms-auto flex items-center gap-2">{actions}</div>
      )}
    </div>
    {description && (
      <p className="mt-1 max-w-[60ch] text-[13.5px] text-ink-2">
        {description}
      </p>
    )}
  </header>
);

/** The solid, ink-coloured button used for a page's main actions. */
export const InkButton: React.FC<
  React.ButtonHTMLAttributes<HTMLButtonElement> & { quiet?: boolean }
> = ({ className, quiet, ...props }) => (
  <button
    {...props}
    className={cn(
      "inline-flex h-9 cursor-pointer items-center gap-1.5 rounded-[11px] px-4 text-[13.5px] font-medium transition-[background-color,opacity,scale] duration-150 active:scale-[0.98] disabled:cursor-default disabled:opacity-40",
      quiet
        ? "bg-wash text-text hover:bg-line"
        : "bg-text text-background hover:opacity-90",
      className,
    )}
  />
);

export interface TabItem<T extends string> {
  value: T;
  label: React.ReactNode;
  badge?: React.ReactNode;
}

/** Text tabs over a hairline, with an underline that slides to the open one. */
export function UnderlineTabs<T extends string>({
  items,
  value,
  onChange,
  end,
}: {
  items: TabItem<T>[];
  value: T;
  onChange: (value: T) => void;
  /** Icon buttons at the end of the row, like search or sort. */
  end?: React.ReactNode;
}) {
  const id = useId();
  return (
    <div className="mb-5 flex items-end gap-6 border-b border-line">
      <div role="tablist" className="flex items-end gap-6">
        {items.map((item) => {
          const active = item.value === value;
          return (
            <button
              key={item.value}
              role="tab"
              aria-selected={active}
              onClick={() => onChange(item.value)}
              className={cn(
                "relative flex cursor-pointer items-center gap-2 pb-2.5 text-[14px] transition-colors duration-150",
                active ? "font-medium text-text" : "text-ink-2 hover:text-text",
              )}
            >
              {item.label}
              {item.badge}
              {active && (
                <motion.span
                  layoutId={`tab-${id}`}
                  className="absolute inset-x-0 -bottom-px h-[2px] rounded-full bg-text"
                  transition={{ type: "spring", stiffness: 520, damping: 40 }}
                />
              )}
            </button>
          );
        })}
      </div>
      {end && (
        <div className="ms-auto flex items-center gap-1 pb-1.5">{end}</div>
      )}
    </div>
  );
}

/** A small icon button for tab rows and card headers. */
export const IconButton: React.FC<
  React.ButtonHTMLAttributes<HTMLButtonElement>
> = ({ className, ...props }) => (
  <button
    {...props}
    className={cn(
      "grid size-8 cursor-pointer place-items-center rounded-[9px] text-ink-2 transition-colors duration-100 hover:bg-wash hover:text-text",
      className,
    )}
  />
);

/** A rounded card that groups rows, with hairlines between them. */
export const ListCard: React.FC<{
  children: React.ReactNode;
  className?: string;
}> = ({ children, className }) => (
  <div
    className={cn(
      "overflow-hidden rounded-[16px] border border-line bg-background divide-y divide-line",
      className,
    )}
  >
    {children}
  </div>
);

/** One row in a `ListCard`. */
export const ListRow: React.FC<
  React.HTMLAttributes<HTMLDivElement> & { interactive?: boolean }
> = ({ className, interactive, ...props }) => (
  <div
    {...props}
    className={cn(
      "group flex min-h-14 items-center gap-3 px-5 py-3 text-[14px]",
      interactive &&
        "cursor-pointer transition-colors duration-100 hover:bg-wash",
      className,
    )}
  />
);

/** A plain panel on the sheet: the stat rail, a chart, a section. */
export const Panel: React.FC<{
  children: React.ReactNode;
  className?: string;
}> = ({ children, className }) => (
  <div
    className={cn(
      "rounded-[18px] border border-line bg-wash/60 p-5",
      className,
    )}
  >
    {children}
  </div>
);
