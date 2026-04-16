import type { HTMLAttributes, ReactNode } from "react";

interface CardProps extends HTMLAttributes<HTMLDivElement> {
  children: ReactNode;
  tone?: "default" | "elevated";
}

export default function Card({
  children,
  tone = "default",
  className = "",
  ...rest
}: CardProps): JSX.Element {
  const toneStyles =
    tone === "elevated"
      ? "bg-surface-2 shadow-card"
      : "bg-surface-1 border border-border-subtle";
  return (
    <div
      className={`rounded-xl ${toneStyles} ${className}`}
      {...rest}
    >
      {children}
    </div>
  );
}
