import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";

export interface Point {
  x: number;
  y: number;
}

/** A layer at a point of the window. Closes on Escape and on clicks elsewhere. */
export function Popup({ at, onClose, children }: { at: Point; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState(at);

  // Keeps the popup inside the window.
  useLayoutEffect(() => {
    const box = ref.current?.getBoundingClientRect();
    if (!box) return;
    setPlace({
      x: Math.max(4, Math.min(at.x, window.innerWidth - box.width - 4)),
      y: Math.max(4, Math.min(at.y, window.innerHeight - box.height - 4)),
    });
  }, [at.x, at.y]);

  useEffect(() => {
    const previous = document.activeElement;
    const outside = (event: PointerEvent) => {
      if (!ref.current?.contains(event.target as globalThis.Node)) onClose();
    };
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", onClose);
    return () => {
      window.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("blur", onClose);
      // Return the focus, unless the user already put it somewhere else.
      if (document.activeElement === document.body && previous instanceof HTMLElement) previous.focus();
    };
  }, [onClose]);

  return (
    <div
      ref={ref}
      role="presentation"
      style={{ left: place.x, top: place.y }}
      className="fixed z-50 max-h-[80vh] overflow-auto rounded border border-line bg-raised py-1 shadow-lg"
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.stopPropagation();
        onClose();
      }}
    >
      {children}
    </div>
  );
}
