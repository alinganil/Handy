import React from "react";

interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?:
    | "primary"
    | "primary-soft"
    | "secondary"
    | "outline"
    | "warning"
    | "danger"
    | "danger-ghost"
    | "ghost";
  size?: "sm" | "md" | "lg";
}

export const Button: React.FC<ButtonProps> = ({
  children,
  className = "",
  variant = "primary",
  size = "md",
  ...props
}) => {
  const baseClasses =
    "inline-flex items-center justify-center gap-1.5 font-medium border focus:outline-none transition-[background-color,border-color,color,scale] duration-100 disabled:opacity-50 disabled:cursor-not-allowed cursor-pointer";

  const variantClasses = {
    primary:
      "text-on-accent bg-background-ui border-background-ui hover:bg-background-ui/90 hover:border-background-ui/90 active:scale-[0.98] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-logo-primary",
    "primary-soft":
      "text-text bg-accent-wash border-transparent hover:bg-accent-wash/70 focus-visible:ring-1 focus-visible:ring-logo-primary",
    // The quiet grey button settings rows use ("Change", "Open").
    secondary:
      "text-text bg-line/70 border-transparent hover:bg-line active:scale-[0.98] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-logo-primary",
    // For screens where secondary's grey fill reads as disabled (onboarding)
    outline:
      "text-text bg-background border-line-strong hover:bg-wash focus-visible:ring-1 focus-visible:ring-logo-primary",
    // Secondary's neutral resting look, but hover/focus use the semantic
    // --color-warning token (theme.css) instead of the accent — for
    // buttons sitting on warning surfaces like SecureInputWarning
    warning:
      "text-text bg-wash border-line hover:bg-warning-wash hover:border-warning focus:ring-1 focus:ring-warning",
    danger:
      "text-background bg-error border-error hover:bg-error/80 hover:border-error/80 focus:ring-1 focus:ring-error",
    "danger-ghost":
      "text-error border-transparent hover:bg-error-wash focus:bg-error-wash",
    ghost: "text-current border-transparent hover:bg-wash active:bg-line",
  };

  const sizeClasses = {
    sm: "h-7 px-2.5 text-xs rounded-[8px]",
    md: "h-9 px-4 text-[13.5px] rounded-[10px]",
    lg: "h-10 px-5 text-[14.5px] rounded-[10px]",
  };

  return (
    <button
      className={`${baseClasses} ${variantClasses[variant]} ${sizeClasses[size]} ${className}`}
      {...props}
    >
      {children}
    </button>
  );
};
