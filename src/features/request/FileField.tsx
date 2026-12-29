import { useEffect, useState } from "react";
import * as api from "../../api";
import type { FileInfo, FileRef } from "../../api";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { formatBytes } from "../../state/format";
import { reportError } from "../../state/notice";

/** The HEX editor is meant for small contents. */
const MAX_EDITABLE = 64 * 1024;

/** A file that is sent: which one, where it is kept, and its bytes. */
export function FileField({
  request,
  file,
  onChange,
  detailed = false,
}: {
  request: string;
  file: FileRef | null;
  onChange: (file: FileRef) => void;
  /** Also offers the media type and the HEX editor. */
  detailed?: boolean;
}) {
  const id = file?.asset_id;
  const [found, setFound] = useState<{ id: string; info: FileInfo | null } | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let current = true;
    if (id) api.fileInfo(id).then((info) => current && setFound({ id, info }), reportError);
    return () => {
      current = false;
    };
  }, [id]);
  const info = found && found.id === id ? found.info : undefined;

  const add = async (path: string, copy: boolean | null) => {
    setBusy(true);
    try {
      const added = await api.addFile(request, path, copy);
      onChange(copy && file ? { ...added, media_type: file.media_type } : added);
    } catch (error) {
      reportError(error);
    } finally {
      setBusy(false);
    }
  };
  const choose = async () => {
    const path = await api.chooseFile();
    if (path) await add(path, null);
  };
  const edit = async () => {
    try {
      const data = id && info ? new Uint8Array(await api.readFile(id, 0, MAX_EDITABLE)) : new Uint8Array();
      setEditing([...data].map((byte) => byte.toString(16).padStart(2, "0")).join(" "));
    } catch (error) {
      reportError(error);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <Button disabled={busy} onClick={() => void choose()}>
          {busy ? "Copying…" : file ? "Choose another file…" : "Choose file…"}
        </Button>
        {file && <span className="font-mono text-xs break-all">{file.file_name}</span>}
        {info && <span className="text-muted">{formatBytes(info.size)}</span>}
        {file && info === null && (
          <span className="text-danger">This computer does not have the file. Choose it again.</span>
        )}
      </div>
      {info && detailed && (
        <p className="text-muted">
          {info.path ? (
            <>
              Read from <span className="font-mono text-xs break-all">{info.path}</span> when sending.{" "}
              <button
                type="button"
                className="text-ink underline underline-offset-2"
                disabled={busy}
                onClick={() => void add(info.path!, true)}
              >
                Copy it into the database
              </button>
            </>
          ) : (
            "A copy is kept in the database."
          )}
        </p>
      )}
      {detailed && (
        <div className="flex flex-wrap items-center gap-3">
          {file && (
            <label className="flex items-center gap-2">
              Content type
              <input
                spellCheck={false}
                value={file.media_type ?? ""}
                placeholder="application/octet-stream"
                className="w-64 rounded border border-line bg-raised px-2 py-1 font-mono text-xs"
                onChange={(event) => onChange({ ...file, media_type: event.target.value || null })}
              />
            </label>
          )}
          {(!file || (info && info.size <= MAX_EDITABLE)) && (
            <Button onClick={() => void edit()}>{file ? "Edit as HEX…" : "Enter bytes as HEX…"}</Button>
          )}
        </div>
      )}
      {editing !== null && (
        <HexDialog
          text={editing}
          onCancel={() => setEditing(null)}
          onDone={(bytes) => {
            setEditing(null);
            api
              .addFileBytes(request, file?.file_name ?? "body.bin", file?.media_type ?? null, bytes)
              .then(onChange, reportError);
          }}
        />
      )}
    </div>
  );
}

/** Bytes from pairs of digits; space between them does not matter. */
export function parseHex(text: string): number[] | null {
  const digits = text.replace(/0x|[\s,:]/gi, "");
  if (digits.length % 2 !== 0 || /[^0-9a-f]/i.test(digits)) return null;
  return (digits.match(/../g) ?? []).map((pair) => Number.parseInt(pair, 16));
}

function HexDialog({
  text: initial,
  onCancel,
  onDone,
}: {
  text: string;
  onCancel: () => void;
  onDone: (bytes: number[]) => void;
}) {
  const [text, setText] = useState(initial);
  const bytes = parseHex(text);
  return (
    <Dialog
      title="Edit bytes"
      onCancel={onCancel}
      actions={
        <>
          <Button onClick={onCancel}>Cancel</Button>
          <Button look="primary" disabled={!bytes} onClick={() => bytes && onDone(bytes)}>
            Use these bytes
          </Button>
        </>
      }
    >
      <textarea
        data-default
        aria-label="Bytes as HEX"
        rows={12}
        spellCheck={false}
        value={text}
        className="w-full rounded border border-line bg-panel p-2 font-mono text-xs"
        onChange={(event) => setText(event.target.value)}
      />
      <p className={bytes ? "text-muted" : "text-danger"}>
        {bytes ? formatBytes(bytes.length) : "Use pairs of the digits 0–9 and a–f, such as 48 65 6c."}
      </p>
    </Dialog>
  );
}
