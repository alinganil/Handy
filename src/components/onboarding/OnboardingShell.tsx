import React from "react";
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import { cn } from "@/lib/utils/cn";
import { HeroGlow } from "../ui/HeroGlow";
import { InkButton } from "../ui/Surface";

interface OnboardingShellProps {
  /** Where this screen is in the flow; no dashes on a standalone screen. */
  progress?: { index: number; count: number };
  /** Top right: Welcome's menu language. */
  pill?: React.ReactNode;
  children: React.ReactNode;
  /** The footer's left slot; replaces Back. */
  left?: React.ReactNode;
  onBack?: () => void;
  hint?: React.ReactNode;
  /** Warnings read as warnings, not hints. */
  hintTone?: "quiet" | "warning";
  primary?: React.ReactNode;
  /** The dark, glowing stage the intro opens on, instead of the plain sheet. */
  stage?: boolean;
}

/** Frame for every onboarding screen: progress dashes, screen, footer. */
export const OnboardingShell: React.FC<OnboardingShellProps> = ({
  progress,
  pill,
  children,
  left,
  onBack,
  hint,
  hintTone = "quiet",
  primary,
  stage = false,
}) => {
  const { t } = useTranslation();
  return (
    <div
      data-onboarding=""
      // Inline so it wins over the macOS rule that paints [data-onboarding].
      style={stage ? { backgroundColor: "#15141c" } : undefined}
      className={cn(
        "relative isolate flex h-screen w-full cursor-default overflow-hidden select-none",
        stage ? "text-[#f6f4f0]" : "bg-background text-text",
      )}
    >
      {stage && <HeroGlow />}
      {/* Disabled buttons go neutral so the only accent one is the next step.
          The column is capped so a long row truncates instead of widening. */}
      <div className="relative m-auto grid h-[600px] w-[720px] shrink-0 grid-cols-[minmax(0,1fr)] grid-rows-[48px_1fr_76px] font-ui text-body leading-[1.6] antialiased [&_button:disabled]:border-line [&_button:disabled]:bg-wash [&_button:disabled]:text-ink-3 [&_button:disabled]:opacity-100">
        <div
          data-tauri-drag-region
          className="heed-titlebar relative flex items-center justify-between ps-[28px] pe-[20px]"
        >
          {progress ? (
            <div
              className="flex w-[240px] gap-[4px]"
              role="img"
              aria-label={t("onboarding.shell.progress", {
                step: progress.index + 1,
                count: progress.count,
              })}
            >
              {Array.from({ length: progress.count }, (_, i) => (
                <i
                  key={i}
                  className="h-[2px] flex-1 overflow-hidden rounded-full bg-text/10"
                >
                  <i
                    className={`block h-full origin-left rounded-full bg-text transition-transform duration-500 ease-glide rtl:origin-right ${
                      i <= progress.index ? "scale-x-100" : "scale-x-0"
                    }`}
                  />
                </i>
              ))}
            </div>
          ) : (
            <span />
          )}
          {pill}
        </div>
        <div className="min-h-0">{children}</div>
        <div className="flex items-center justify-between gap-[16px] px-[28px] pb-[4px]">
          {left ??
            (onBack ? (
              <StepButton quiet onClick={onBack}>
                {t("onboarding.shell.back")}
              </StepButton>
            ) : (
              <span />
            ))}
          <div
            className={`ms-auto min-w-0 text-small ${hintTone === "warning" ? "text-warning" : "text-ink-3"}`}
          >
            {hint}
          </div>
          {primary}
        </div>
      </div>
    </div>
  );
};

/** Horizontal alignment; text is always centred. */
const ALIGN = {
  center: "items-center",
  stretch: "items-stretch",
} as const;

/** Gap between header and content, per layout. */
const GAP = {
  center: "min-h-lead max-h-lead-max flex-[1_1_0]",
  top: "h-lead flex-none",
} as const;

/** A screen's main block: header, gap, content. */
export const ScreenMain = React.forwardRef<
  HTMLDivElement,
  React.HTMLAttributes<HTMLDivElement> & {
    align?: keyof typeof ALIGN;
    /** Usually a ScreenHeader. */
    header?: React.ReactNode;
    /** "center" centres everything; "top" pins the header and content fills. */
    layout?: keyof typeof GAP;
  }
>(
  (
    {
      children,
      align = "center",
      header,
      layout = "center",
      className = "",
      ...rest
    },
    ref,
  ) => (
    <div
      ref={ref}
      {...rest}
      className={`flex h-full min-h-0 min-w-0 flex-col ${layout === "center" ? "justify-center-safe" : ""} text-center px-gutter ${className}`}
    >
      {header}
      {header && <div aria-hidden="true" className={GAP[layout]} />}
      <div
        className={`flex min-h-0 w-full flex-col ${layout === "top" ? "flex-1" : ""} ${ALIGN[align]}`}
      >
        {children}
      </div>
    </div>
  ),
);
ScreenMain.displayName = "ScreenMain";

/** A screen's title and subtitle; pass as ScreenMain's header. */
export const ScreenHeader: React.FC<{
  title: React.ReactNode;
  sub?: React.ReactNode;
  subClassName?: string;
  /** Note above the title, out of flow so it doesn't push the title down. */
  above?: React.ReactNode;
}> = ({ title, sub, subClassName, above }) => (
  <div className="relative w-full flex-none">
    {above && (
      <div className="absolute inset-x-0 bottom-full mb-[12px]">{above}</div>
    )}
    <ScreenTitle>{title}</ScreenTitle>
    {sub && <ScreenSub className={subClassName}>{sub}</ScreenSub>}
  </div>
);

export const ScreenTitle: React.FC<{
  children: React.ReactNode;
  className?: string;
}> = ({ children, className = "" }) => (
  <h1
    className={`heed-display m-0 text-[32px] leading-[1.12] text-balance ${className}`}
  >
    {children}
  </h1>
);

export const ScreenSub: React.FC<{
  children: React.ReactNode;
  className?: string;
}> = ({ children, className = "" }) => (
  <p className={`mt-[4px] mb-0 text-ink-2 text-pretty ${className}`}>
    {children}
  </p>
);

/** The footer's buttons: the ink pill to go on, `quiet` for Back and Skip. */
export const StepButton: React.FC<React.ComponentProps<typeof InkButton>> = ({
  className,
  ...props
}) => (
  <InkButton
    {...props}
    className={cn(
      "h-10 px-5 text-[14px] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-logo-primary",
      className,
    )}
  />
);

/** A choice card's mark: an empty ring, or an ink disc with a check. */
export const ChoiceMark: React.FC<{ on: boolean; className?: string }> = ({
  on,
  className,
}) => (
  <span
    aria-hidden="true"
    className={cn(
      "grid size-[20px] shrink-0 place-items-center rounded-full border-[1.5px] transition-colors duration-150",
      on ? "border-text bg-text text-background" : "border-line-strong",
      className,
    )}
  >
    {on && <Check size={12} strokeWidth={3} />}
  </span>
);

/** A choice card's frame: a hairline at rest, an ink ring once chosen. */
export const choiceCard = (on: boolean, interactive = true) =>
  cn(
    "rounded-card border bg-background transition-[background-color,border-color,box-shadow] duration-150",
    on ? "border-text shadow-[0_0_0_0.5px_var(--color-text)]" : "border-line",
    !on && interactive && "hover:border-line-strong hover:bg-wash/50",
  );
