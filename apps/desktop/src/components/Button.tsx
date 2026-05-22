import { forwardRef } from "react";
import type { ButtonHTMLAttributes, ReactNode } from "react";

type Variant = "primary" | "secondary" | "ghost" | "outline" | "outline-accent" | "danger" | "danger-solid";
type Size = "sm" | "md" | "lg";

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: Variant;
  size?: Size;
  children: ReactNode;
}

const variantStyles: Record<Variant, string> = {
  primary:
    "bg-accent text-surface-0 hover:bg-accent/90 active:bg-accent/80 font-medium",
  secondary:
    "bg-surface-2 text-text-primary hover:bg-surface-1 active:bg-surface-2 font-medium",
  ghost:
    "bg-transparent text-text-primary hover:bg-surface-2 active:bg-surface-1",
  outline:
    "bg-transparent border border-border-strong text-text-primary hover:bg-surface-1",
  "outline-accent":
    "bg-transparent border border-accent text-accent hover:bg-accent/10 active:bg-accent/15 font-medium",
  danger:
    "bg-signal-critical/15 text-signal-critical hover:bg-signal-critical/25",
  "danger-solid":
    "bg-signal-critical text-white hover:bg-signal-critical/90 active:bg-signal-critical/80 font-medium",
};

const sizeStyles: Record<Size, string> = {
  sm: "h-7 px-3 text-xs rounded-md",
  md: "h-9 px-4 text-sm rounded-lg",
  lg: "h-11 px-5 text-base rounded-lg",
};

const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "primary", size = "md", className = "", children, ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      className={`inline-flex items-center justify-center gap-2 transition-colors duration-150 focus:outline-none focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface-0 disabled:opacity-40 disabled:pointer-events-none ${variantStyles[variant]} ${sizeStyles[size]} ${className}`}
      {...rest}
    >
      {children}
    </button>
  );
});

export default Button;
