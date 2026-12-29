import type { ReactNode } from "react";

/** Switches between the parts of a request or response. */
export function SectionTabs<Id extends string>({
  label,
  sections,
  active,
  onChange,
  children,
}: {
  label: string;
  sections: { id: Id; label: string; count?: number }[];
  active: Id;
  onChange: (id: Id) => void;
  children?: ReactNode;
}) {
  return (
    <div className="flex items-center gap-1 border-b border-line px-3">
      <div role="tablist" aria-label={label} className="flex gap-1">
        {sections.map((section) => (
          <button
            key={section.id}
            type="button"
            role="tab"
            aria-selected={active === section.id}
            className="-mb-px border-b-2 border-transparent px-2 py-1 whitespace-nowrap text-muted -outline-offset-2 aria-selected:border-accent aria-selected:text-ink"
            onClick={() => onChange(section.id)}
          >
            {section.label} {section.count || ""}
          </button>
        ))}
      </div>
      {children}
    </div>
  );
}
