import { useCallback, useEffect, useState } from "react";
import * as api from "../../api";
import type { Credential, ExportCheck, ResponseChoice } from "../../api";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { useLibrary } from "../../state/library";
import { reportError } from "../../state/notice";
import { count, useTransfer } from "../../state/transfer";

export function ExportDialog({ root }: { root: string | null }) {
  const { close, exportTo } = useTransfer();
  const name = useLibrary((state) => (root ? state.nodes.get(root)?.name : undefined));
  const [check, setCheck] = useState<ExportCheck | null>(null);
  const [zip, setZip] = useState(true);
  const [unsaved, setUnsaved] = useState(true);
  const [responses, setResponses] = useState<ResponseChoice>("none");
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => api.checkExport(root).then(setCheck, reportError), [root]);
  useEffect(() => void load(), [load]);

  const run = async () => {
    setBusy(true);
    if (await exportTo(root, { zip, unsaved, responses })) close();
    else setBusy(false);
  };
  const protect = async (credentials: Credential[]) => {
    setBusy(true);
    try {
      for (const { item, place } of credentials) await api.protectCredential(item, place);
      await useLibrary.getState().reload();
    } catch (error) {
      reportError(error);
    }
    await load();
    setBusy(false);
  };

  return (
    <Dialog
      wide
      title={name ? `Export “${name}”` : "Export everything"}
      onCancel={close}
      actions={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button data-default look="primary" disabled={busy || !check} onClick={() => void run()}>
            {busy ? "Working…" : zip ? "Export to file…" : "Export into folder…"}
          </Button>
        </>
      }
    >
      <fieldset className="flex gap-5">
        <legend className="sr-only">Format</legend>
        <Radio label="One ZIP file" checked={zip} onChange={() => setZip(true)} />
        <Radio label="Folder with JSON files" checked={!zip} onChange={() => setZip(false)} />
      </fieldset>
      {check && check.unsaved > 0 && (
        <label className="mt-3 flex items-center gap-2">
          <input
            type="checkbox"
            className="accent-accent"
            checked={unsaved}
            onChange={(event) => setUnsaved(event.target.checked)}
          />
          Include changes that are not saved yet, in {count(check.unsaved, "item")}
        </label>
      )}
      {check && check.kept_responses + check.history > 0 && (
        <fieldset className="mt-4">
          <legend className="font-semibold">Responses</legend>
          <div className="mt-1 flex flex-wrap gap-x-5 gap-y-1">
            <Radio label="None" checked={responses === "none"} onChange={() => setResponses("none")} />
            <Radio
              label={`Kept ones (${check.kept_responses})`}
              checked={responses === "kept"}
              onChange={() => setResponses("kept")}
            />
            <Radio
              label={`Also the history (${check.history})`}
              checked={responses === "all"}
              onChange={() => setResponses("all")}
            />
          </div>
          {responses !== "none" && (
            <p className="mt-1 text-muted">
              Cookies and credentials in headers are removed. Bodies are exported as received and may contain
              confidential data.
            </p>
          )}
        </fieldset>
      )}
      <p className="mt-4 text-muted">
        Encrypted passwords and tokens are never exported. Whoever imports this enters their own.
      </p>
      {check && check.credentials.length > 0 && (
        <section aria-label="Readable credentials" className="mt-3 rounded border border-danger p-3">
          <h3 className="font-semibold">These look like credentials and would be readable</h3>
          <ul className="mt-2 max-h-40 overflow-auto">
            {check.credentials.map((credential) => (
              <li key={credential.item + credential.place} className="flex items-center gap-3 py-0.5">
                <span className="min-w-0 flex-1 truncate">
                  {credential.item_name}: <span className="text-muted">{credential.place}</span>
                </span>
                <button
                  type="button"
                  disabled={busy}
                  className="shrink-0 underline underline-offset-2"
                  onClick={() => void protect([credential])}
                >
                  Encrypt
                </button>
              </li>
            ))}
          </ul>
          <Button className="mt-2" disabled={busy} onClick={() => void protect(check.credentials)}>
            Encrypt all
          </Button>
        </section>
      )}
      {check && check.missing_files.length > 0 && (
        <div className="mt-3">
          <p>These files are only linked or missing here, so they are not exported:</p>
          <ul className="mt-1 max-h-24 overflow-auto text-muted">
            {check.missing_files.map(({ request, file }, index) => (
              // oxlint-disable-next-line react/no-array-index-key -- a request can contain the same name twice
              <li key={index}>
                {request}: {file}
              </li>
            ))}
          </ul>
        </div>
      )}
    </Dialog>
  );
}

function Radio({ label, checked, onChange }: { label: string; checked: boolean; onChange: () => void }) {
  return (
    <label className="flex items-center gap-2">
      <input type="radio" className="accent-accent" checked={checked} onChange={onChange} />
      {label}
    </label>
  );
}
