import type { Notice as NoticeData } from "../state/app";

export function Notice({ notice, onDismiss }: { notice: NoticeData; onDismiss: () => void }) {
  const isError = notice.tone === "error";
  return (
    <div
      role={isError ? "alert" : "status"}
      className={`flex items-start gap-3 border-b border-line px-3 py-2 ${isError ? "bg-raised text-danger" : "bg-selected"}`}
    >
      <p className="min-w-0 flex-1 break-words select-text">{notice.text}</p>
      <button type="button" onClick={onDismiss} className="underline underline-offset-2">
        Dismiss
      </button>
    </div>
  );
}
