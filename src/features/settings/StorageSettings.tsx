import { useCallback, useEffect, useState } from "react";
import * as api from "../../api";
import type { Storage } from "../../api";
import { Button } from "../../components/Button";
import { formatBytes } from "../../state/format";
import { inform, reportError } from "../../state/notice";
import { useResponses } from "../../state/responses";

const DAY = 24 * 60 * 60 * 1000;

/** What takes up space, and how to get it back. */
export function StorageSettings() {
  const [storage, setStorage] = useState<Storage | null>(null);
  const [days, setDays] = useState(30);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => api.storage().then(setStorage, reportError), []);
  useEffect(() => void load(), [load]);
  if (!storage) return null;

  const run = async (work: () => Promise<void>, done: string) => {
    setBusy(true);
    try {
      await work();
      inform(done);
    } catch (error) {
      reportError(error);
    }
    await load();
    setBusy(false);
  };
  const clean = async () => {
    await api.deleteHistory(Date.now() - days * DAY);
    useResponses.getState().reset();
  };
  const rows = [
    ["Response history", `${storage.history_count} responses, ${formatBytes(storage.history_size)}`],
    ["Kept responses", `${storage.saved_count} responses, ${formatBytes(storage.saved_size)}`],
    ["Files of requests", formatBytes(storage.files_size)],
    ["Database file", formatBytes(storage.file_size)],
    ["Unused space in the file", formatBytes(storage.free)],
  ];
  return (
    <>
      <h2 className="mt-8 font-semibold">Storage</h2>
      <dl className="mt-2 grid max-w-md grid-cols-2 gap-y-1">
        {rows.map(([name, value]) => (
          <div key={name} className="contents">
            <dt className="text-muted">{name}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
      <p className="mt-1 text-muted">Contents are compressed, so the file can be smaller than their sum.</p>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <label className="flex items-center gap-2">
          Delete history older than
          <select
            value={days}
            className="rounded border border-line bg-raised px-2 py-1"
            onChange={(event) => setDays(Number(event.target.value))}
          >
            <option value={7}>7 days</option>
            <option value={30}>30 days</option>
            <option value={90}>90 days</option>
          </select>
        </label>
        <Button
          disabled={busy || storage.history_count === 0}
          onClick={() => void run(clean, `History older than ${days} days deleted.`)}
        >
          Delete
        </Button>
        <Button
          disabled={busy || storage.free === 0}
          onClick={() => void run(api.compactDatabase, "The database file was compacted.")}
        >
          {busy ? "Working…" : "Free unused space"}
        </Button>
      </div>
    </>
  );
}
