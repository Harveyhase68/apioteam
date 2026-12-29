import type { ComponentProps } from "react";

const looks = {
  primary: "border-accent bg-accent text-on-accent enabled:hover:opacity-90",
  normal: "border-line bg-raised enabled:hover:border-muted",
  danger: "border-danger bg-raised text-danger enabled:hover:bg-hover",
};

export function Button({
  look = "normal",
  className = "",
  ...props
}: ComponentProps<"button"> & { look?: keyof typeof looks }) {
  return (
    <button
      type="button"
      {...props}
      className={`rounded border px-3 py-1 disabled:cursor-default disabled:opacity-50 ${looks[look]} ${className}`}
    />
  );
}
