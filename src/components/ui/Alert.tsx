import React from "react";
import { AlertCircle, AlertTriangle, Info, CheckCircle } from "lucide-react";

type AlertVariant = "error" | "warning" | "info" | "success";

interface AlertProps {
  variant?: AlertVariant;
  /** When true, removes rounded corners for use inside containers */
  contained?: boolean;
  children: React.ReactNode;
  className?: string;
}

const variantStyles: Record<
  AlertVariant,
  { container: string; icon: string; text: string }
> = {
  error: {
    container: "bg-error-wash",
    icon: "text-error",
    text: "text-text",
  },
  warning: {
    container: "bg-warning-wash",
    icon: "text-warning",
    text: "text-text",
  },
  info: {
    container: "bg-wash",
    icon: "text-ink-2",
    text: "text-ink-2",
  },
  success: {
    container: "bg-moss-wash",
    icon: "text-moss",
    text: "text-text",
  },
};

const variantIcons: Record<AlertVariant, React.ElementType> = {
  error: AlertCircle,
  warning: AlertTriangle,
  info: Info,
  success: CheckCircle,
};

export const Alert: React.FC<AlertProps> = ({
  variant = "error",
  contained = false,
  children,
  className = "",
}) => {
  const styles = variantStyles[variant];
  const Icon = variantIcons[variant];

  return (
    <div
      className={`flex items-start gap-2.5 px-3.5 py-3 ${styles.container} ${contained ? "" : "rounded-lg"} ${className}`}
    >
      <Icon className={`size-4 shrink-0 mt-px ${styles.icon}`} />
      <p className={`text-[13px] leading-[1.45] ${styles.text}`}>{children}</p>
    </div>
  );
};
