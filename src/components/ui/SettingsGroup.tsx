import React from "react";

interface SettingsGroupProps {
  title?: string;
  description?: string;
  children: React.ReactNode;
}

/** A labelled, softly tinted panel of setting rows with hairlines between
 * them. Rows bring their own vertical padding; the panel insets them. */
export const SettingsGroup: React.FC<SettingsGroupProps> = ({
  title,
  description,
  children,
}) => {
  return (
    <section className="w-full">
      {title && (
        <div className="mb-2.5 px-1">
          <h2 className="text-[11.5px] font-semibold uppercase tracking-[0.06em] text-ink-3">
            {title}
          </h2>
          {description && (
            <p className="mt-1 text-[13px] leading-snug text-ink-2">
              {description}
            </p>
          )}
        </div>
      )}
      <div className="rounded-[18px] border border-line/60 bg-wash/60 px-5 divide-y divide-line">
        {children}
      </div>
    </section>
  );
};
