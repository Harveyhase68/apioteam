import { useEffect, useRef, type ReactNode } from "react";

/** A modal question. Escape counts as `onCancel`; the button marked `data-default` gets the focus. */
export function Dialog({
  title,
  children,
  actions,
  onCancel,
  wide = false,
}: {
  title: string;
  children: ReactNode;
  actions: ReactNode;
  onCancel: () => void;
  wide?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    ref.current?.showModal();
    ref.current?.querySelector<HTMLElement>("[data-default]")?.focus();
  }, []);
  return (
    <dialog
      ref={ref}
      aria-label={title}
      className={`m-auto ${wide ? "w-[min(90vw,44rem)]" : "w-[min(90vw,32rem)]"} rounded border border-line bg-raised p-5 text-ink shadow-xl backdrop:bg-black/40`}
      onCancel={(event) => {
        event.preventDefault();
        onCancel();
      }}
    >
      <h2 className="text-[15px] font-semibold">{title}</h2>
      <div className="mt-2">{children}</div>
      <div className="mt-5 flex flex-wrap justify-end gap-2">{actions}</div>
    </dialog>
  );
}
