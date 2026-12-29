import { useCallback, useEffect, useState } from "react";
import * as api from "../../api";
import type { Backup, BackupSettings } from "../../api";
import { Button } from "../../components/Button";
import { inform, reportError } from "../../state/notice";

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/** Regular exports into a folder. */
export function BackupSection() {
  const [backup, setBackup] = useState<Backup | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => api.backup().then(setBackup, reportError), []);
  useEffect(() => void load(), [load]);

  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await work();
    } catch (error) {
      reportError(error);
    }
    await load();
    setBusy(false);
  };
  const change = (settings: BackupSettings | null) => run(() => api.setBackup(settings));
  const write = () => run(async () => inform(`Backup written: ${await api.runBackup(true)}`));
  const choose = async () => {
    const folder = await api.chooseFolder("Choose a folder for backups");
    if (!folder) return;
    await change({ keep: 10, ...backup?.settings, folder });
    await write();
  };

  return (
    <section aria-label="Backups">
      <h2 className="mt-8 font-semibold">Backups</h2>
      <p className="mt-1 max-w-[70ch] text-muted">
        Once a day, if something changed, everything is exported into a ZIP file, including drafts and kept
        responses. Encrypted passwords and tokens are left out. To restore something, import the file.
      </p>
      {backup && (
        <>
          <p className="mt-3 font-mono text-xs break-all select-text">{backup.settings.folder}</p>
          <p className="mt-1 text-muted">
            {backup.last_backup_at === null
              ? "No backup yet"
              : `Last backup ${dateFormat.format(backup.last_backup_at)}`}
          </p>
        </>
      )}
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button disabled={busy} onClick={() => void choose()}>
          {backup ? "Change folder…" : "Choose a folder…"}
        </Button>
        {backup && (
          <>
            <Button disabled={busy} onClick={() => void write()}>
              {busy ? "Working…" : "Back up now"}
            </Button>
            <Button disabled={busy} onClick={() => void change(null)}>
              Turn off
            </Button>
            <label className="ml-2 flex items-center gap-2">
              Keep
              <select
                value={backup.settings.keep}
                className="rounded border border-line bg-raised px-2 py-1"
                onChange={(event) => void change({ ...backup.settings, keep: Number(event.target.value) })}
              >
                {[5, 10, 30, 100].map((count) => (
                  <option key={count} value={count}>
                    {count} backups
                  </option>
                ))}
              </select>
            </label>
          </>
        )}
      </div>
    </section>
  );
}
