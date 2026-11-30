import React from "react";

interface InputProps extends React.InputHTMLAttributes<HTMLInputElement> {
  variant?: "default" | "compact";
}

export const Input: React.FC<InputProps> = ({
  className = "",
  variant = "default",
  disabled,
  ...props
}) => {
  const baseClasses =
    "text-[13.5px] text-text bg-background border border-line rounded-[10px] text-start shadow-[0_1px_1px_rgb(0_0_0/0.03)] placeholder:text-ink-3 transition-[border-color,box-shadow] duration-100";

  const interactiveClasses = disabled
    ? "opacity-60 cursor-not-allowed bg-wash"
    : "hover:border-line-strong focus:outline-none focus:border-logo-primary focus:shadow-[0_0_0_3px_var(--color-accent-wash)]";

  const variantClasses = {
    default: "h-9 px-3",
    compact: "h-8 px-2.5",
  } as const;

  return (
    <input
      className={`${baseClasses} ${variantClasses[variant]} ${interactiveClasses} ${className}`}
      disabled={disabled}
      {...props}
    />
  );
};
