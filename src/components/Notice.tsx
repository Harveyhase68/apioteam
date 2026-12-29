import { createPortal } from "react-dom";
import { useNotice } from "../state/notice";

/** Floats above the window, so that nothing moves when it appears. */
export function NoticeArea() {
  const { notice, host, dismiss } = useNotice();
  if (!notice) return null;
  const isError = notice.tone === "error";
  const { action } = notice;
  const area = (
    <div
      role={isError ? "alert" : "status"}
      className={`fixed bottom-4 left-1/2 z-40 flex max-w-[min(90vw,46rem)] -translate-x-1/2 items-start gap-4 rounded border bg-raised px-4 py-2 shadow-lg ${isError ? "border-danger text-danger" : "border-line"}`}
    >
      <p className="min-w-0 break-words select-text">{notice.text}</p>
      {action && (
        <button
          type="button"
          className="font-semibold text-accent underline-offset-2 hover:underline"
          onClick={() => {
            dismiss();
            action.run();
          }}
        >
          {action.label}
        </button>
      )}
      <button type="button" className="text-muted underline-offset-2 hover:underline" onClick={dismiss}>
        Dismiss
      </button>
    </div>
  );
  return host ? createPortal(area, host) : area;
}
