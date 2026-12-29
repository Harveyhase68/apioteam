import { useEffect, useState } from "react";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import type { ResponseInfo } from "../../api";
import { Method } from "../../components/Method";
import { Status } from "../../components/Status";
import { formatBytes, formatDuration } from "../../state/format";
import { shownResponse, useResponses } from "../../state/responses";

const timeFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "short", timeStyle: "medium" });

export function HistoryPanel({ request }: { request: string }) {
  const history = useResponses((state) => state.histories[request]);
  const shown = useResponses((state) => shownResponse(state, request)?.id);
  const { loadHistory, loadMore, show, remove, clear } = useResponses();
  const [confirming, setConfirming] = useState(false);
  useEffect(() => void loadHistory(request), [request, loadHistory]);

  const item = (entry: ResponseInfo) => (
    <li
      key={entry.id}
      className={`flex items-center pr-2 ${entry.id === shown ? "bg-selected" : "hover:bg-hover"}`}
    >
      <button
        type="button"
        aria-current={entry.id === shown}
        className="flex min-w-0 flex-1 items-center gap-4 px-3 py-1 text-left -outline-offset-2"
        onClick={() => show(request, entry.id)}
      >
        <span className="w-24 shrink-0">
          <Status response={entry} />
        </span>
        <span className="w-16 shrink-0">{formatDuration(entry.timing.total_us)}</span>
        <span className="w-16 shrink-0">{formatBytes(entry.body_size)}</span>
        <span className="shrink-0 text-muted">{timeFormat.format(entry.received_at)}</span>
        {entry.name && <strong className="shrink-0 font-semibold">{entry.name}</strong>}
        <Method method={entry.sent.method} />
        <span className="truncate text-muted">{entry.sent.url}</span>
      </button>
      <button
        type="button"
        aria-label={`Delete response from ${timeFormat.format(entry.received_at)}`}
        className="rounded px-1.5 text-muted hover:text-danger"
        onClick={() => void remove(request, entry.id)}
      >
        ×
      </button>
    </li>
  );

  return (
    <section aria-label="Response history" className="flex h-full flex-col">
      <div className="flex items-center px-3 py-1.5">
        <h2 className="flex-1 font-semibold">History</h2>
        {history && history.entries.length > 0 && (
          <button type="button" className="text-muted hover:text-ink" onClick={() => setConfirming(true)}>
            Delete all
          </button>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-auto pb-2">
        {history?.entries.length === 0 && history.saved.length === 0 && (
          <p className="px-3 text-muted">Every response to this request is kept here.</p>
        )}
        <ul>
          {history?.saved.map(item)}
          {history?.entries.map(item)}
        </ul>
        {history?.more && (
          <button
            type="button"
            className="px-3 py-1 underline underline-offset-2"
            onClick={() => void loadMore(request)}
          >
            Show older
          </button>
        )}
      </div>
      {confirming && (
        <Dialog
          title="Delete all responses to this request?"
          onCancel={() => setConfirming(false)}
          actions={
            <>
              <Button data-default onClick={() => setConfirming(false)}>
                Cancel
              </Button>
              <Button
                look="danger"
                onClick={() => {
                  setConfirming(false);
                  void clear(request);
                }}
              >
                Delete all
              </Button>
            </>
          }
        >
          <p>This cannot be undone. The request itself and responses with a name stay.</p>
        </Dialog>
      )}
    </section>
  );
}
