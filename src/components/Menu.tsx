import { useEffect, useRef } from "react";
import { Popup, type Point } from "./Popup";

export interface MenuItem {
  label: string;
  hint?: string;
  checked?: boolean;
  disabled?: boolean;
  run: () => void;
}

export function Menu({
  at,
  items,
  label,
  onClose,
}: {
  at: Point;
  items: (MenuItem | "separator")[];
  label: string;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const buttons = () => [...(ref.current?.querySelectorAll<HTMLButtonElement>("button:enabled") ?? [])];
  useEffect(() => {
    ref.current?.querySelector<HTMLButtonElement>("button:enabled")?.focus();
  }, []);

  const move = (key: string) => {
    const all = buttons();
    const index = all.indexOf(document.activeElement as HTMLButtonElement);
    if (key === "ArrowDown") return all[(index + 1) % all.length];
    if (key === "ArrowUp") return all.at(index - 1);
    if (key === "Home") return all[0];
    if (key === "End") return all.at(-1);
    return undefined;
  };

  return (
    <Popup at={at} onClose={onClose}>
      <div
        ref={ref}
        role="menu"
        tabIndex={-1}
        aria-label={label}
        className="min-w-48"
        onKeyDown={(event) => {
          if (event.key === "Tab") onClose();
          const target = move(event.key);
          if (!target) return;
          event.preventDefault();
          target.focus();
        }}
      >
        {items.map((item, index) =>
          item === "separator" ? (
            // oxlint-disable-next-line react/no-array-index-key -- separators have no identity
            <hr key={`separator-${index}`} className="my-1 border-line" />
          ) : (
            <button
              key={item.label}
              type="button"
              role={item.checked === undefined ? "menuitem" : "menuitemradio"}
              aria-checked={item.checked}
              disabled={item.disabled}
              className="flex w-full items-center gap-6 px-3 py-1 text-left outline-none focus:bg-selected enabled:hover:bg-selected disabled:text-muted"
              onClick={() => {
                onClose();
                item.run();
              }}
            >
              <span className="flex-1">
                {item.checked !== undefined && (
                  <span className="inline-block w-5">{item.checked ? "✓" : ""}</span>
                )}
                {item.label}
              </span>
              {item.hint && <span className="text-muted">{item.hint}</span>}
            </button>
          ),
        )}
      </div>
    </Popup>
  );
}
