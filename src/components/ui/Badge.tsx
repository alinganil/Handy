import React from "react";

interface BadgeProps {
  children: React.ReactNode;
  variant?: "primary" | "secondary";
  className?: string;
}

const Badge: React.FC<BadgeProps> = ({
  children,
  variant = "primary",
  className = "",
}) => {
  const variantClasses = {
    primary: "bg-accent-wash text-logo-primary",
    secondary: "bg-line/70 text-ink-2",
  };

  return (
    <span
      className={`inline-flex items-center rounded-[6px] px-1.5 py-0.5 text-[11px] font-medium leading-4 ${variantClasses[variant]} ${className}`}
    >
      {children}
    </span>
  );
};

export default Badge;
