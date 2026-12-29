import type { ComponentProps } from "react";

const looks = {
  primary: "border-accent bg-accent text-on-accent hover:opacity-90",
  normal: "border-line bg-raised hover:border-muted",
};

export function Button({
  look = "normal",
  ...props
}: ComponentProps<"button"> & { look?: keyof typeof looks }) {
  return (
    <button
      type="button"
      {...props}
      className={`rounded border px-3 py-1 disabled:cursor-default disabled:opacity-50 ${looks[look]}`}
    />
  );
}
