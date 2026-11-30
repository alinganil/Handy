import React from "react";

interface TextareaProps
  extends React.TextareaHTMLAttributes<HTMLTextAreaElement> {
  variant?: "default" | "compact";
}

export const Textarea: React.FC<TextareaProps> = ({
  className = "",
  variant = "default",
  ...props
}) => {
  const baseClasses =
    "text-[13.5px] leading-[1.5] text-text bg-background border border-line rounded-[10px] text-start placeholder:text-ink-3 transition-[border-color,box-shadow] duration-100 hover:border-line-strong focus:outline-none focus:border-logo-primary focus:shadow-[0_0_0_3px_var(--color-accent-wash)] resize-y";

  const variantClasses = {
    default: "px-3 py-2.5 min-h-[100px]",
    compact: "px-2.5 py-1.5 min-h-[80px]",
  };

  return (
    <textarea
      className={`${baseClasses} ${variantClasses[variant]} ${className}`}
      {...props}
    />
  );
};
