import { useEffect, useState } from "react";
import * as api from "../../api";
import type { Comparison, ConflictReason, FieldDifference, Resolution } from "../../api";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { useLibrary } from "../../state/library";
import { reportError } from "../../state/notice";
import { useSync } from "../../state/sync";
import { count } from "../../state/transfer";

const explanations: Record<ConflictReason, string> = {
  both_modified: "This was changed here and by someone else. Choose what to keep.",
  draft_outdated: "A new version arrived while you were editing. Choose what to keep.",
  deleted_remotely: "Someone deleted this, but it was changed here.",
  deleted_locally: "This was deleted here, but someone changed it meanwhile.",
  missing_remotely: "This vanished from the repository without having been deleted by ApiOTeam.",
};

const fieldNames: Record<string, string> = {
  url: "URL",
  url_params: "Path parameters",
  query: "Query parameters",
  auth: "Authentication",
  collection_id: "Collection",
  project_id: "Project",
  sort_key: "Position",
};
const fieldName = (field: string) => {
  const text = fieldNames[field] ?? field.replaceAll("_", " ");
  return text.charAt(0).toUpperCase() + text.slice(1);
};

/** Shows both versions side by side and lets the user choose for every field. */
export function CompareDialog({ id }: { id: string }) {
  const close = () => useLibrary.getState().compare(null);
  const { resolve, conflicts } = useSync();
  const inside = conflicts.find((conflict) => conflict.id === id)?.inside ?? 0;
  const [comparison, setComparison] = useState<Comparison | null>(null);
  const [theirs, setTheirs] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    const show = (result: Comparison) => {
      setComparison(result);
      // What only they changed is taken from them.
      setTheirs(result.fields.filter((f) => f.changed_by === "theirs").map(({ field }) => field));
    };
    api.compareVersions(id).then(show, (error: unknown) => {
      reportError(error);
      useLibrary.getState().compare(null);
    });
  }, [id]);
  if (!comparison) return null;
  const { fields, reason, name, kind } = comparison;

  const decide = async (resolution: Resolution) => {
    setBusy(true);
    if (await resolve(id, resolution)) close();
    else setBusy(false);
  };
  const choose = (field: string, take: boolean) =>
    setTheirs(take ? [...theirs, field] : theirs.filter((other) => other !== field));
  const finish = () => {
    if (theirs.length === 0) return decide({ type: "mine" });
    if (theirs.length === fields.length) return decide({ type: "theirs" });
    return decide({ type: "merge", theirs });
  };
  const canChoose = reason === "both_modified" || reason === "draft_outdated";
  const keepText = {
    deleted_remotely: "Keep as a new item",
    deleted_locally: "Take back the deletion",
    missing_remotely: "Publish it again",
  }[reason as string];

  return (
    <Dialog
      wide
      title={name ? `Two versions of “${name}”` : "Two versions"}
      onCancel={close}
      actions={
        <>
          <Button data-default onClick={close}>
            Decide later
          </Button>
          {canChoose ? (
            <>
              {kind === "request" && (
                <Button disabled={busy} onClick={() => void decide({ type: "both" })}>
                  Keep both
                </Button>
              )}
              <Button look="primary" disabled={busy} onClick={() => void finish()}>
                Use selected
              </Button>
            </>
          ) : (
            <>
              <Button look="danger" disabled={busy} onClick={() => void decide({ type: "delete" })}>
                Delete
              </Button>
              <Button look="primary" disabled={busy} onClick={() => void decide({ type: "keep" })}>
                {keepText}
              </Button>
            </>
          )}
        </>
      }
    >
      <p>
        {explanations[reason]}
        {inside > 0 && ` ${count(inside, "changed item")} inside.`}
      </p>
      {canChoose && (
        <>
          <div className="mt-3 max-h-[50vh] overflow-auto border-y border-line">
            {fields.map((field) => (
              <Field
                key={field.field}
                difference={field}
                theirs={theirs.includes(field.field)}
                onChoose={(take) => choose(field.field, take)}
              />
            ))}
          </div>
          <p className="mt-3 text-muted">
            {kind === "request" ? "“Keep both” makes your version a copy. " : ""}
            Versions that are not used go to the trash.
          </p>
        </>
      )}
    </Dialog>
  );
}

function Field({
  difference,
  theirs,
  onChoose,
}: {
  difference: FieldDifference;
  theirs: boolean;
  onChoose: (theirs: boolean) => void;
}) {
  const { field, base, mine, changed_by } = difference;
  const name = fieldName(field);
  return (
    <fieldset className="border-b border-line py-2 last:border-0">
      <legend className="float-left w-full font-semibold">
        {name}
        {changed_by === "both" && <span className="font-normal text-muted"> (changed on both sides)</span>}
      </legend>
      <div className="clear-both grid grid-cols-2 gap-3 pt-1">
        <Version label="Mine" name={name} text={mine} checked={!theirs} onChoose={() => onChoose(false)} />
        <Version
          label="Theirs"
          name={name}
          text={difference.theirs}
          checked={theirs}
          onChoose={() => onChoose(true)}
        />
      </div>
      {changed_by === "both" && base !== null && base.length < 200 && (
        <p className="mt-1 truncate text-muted">Before: {base || "empty"}</p>
      )}
    </fieldset>
  );
}

function Version({
  label,
  name,
  text,
  checked,
  onChoose,
}: {
  label: string;
  name: string;
  text: string | null;
  checked: boolean;
  onChoose: () => void;
}) {
  return (
    <label
      className={`min-w-0 rounded border p-2 ${checked ? "border-accent bg-selected" : "border-line hover:border-muted"}`}
    >
      <span className="flex items-center gap-2">
        <input
          type="radio"
          name={name}
          aria-label={`${name}: ${label}`}
          className="accent-accent"
          checked={checked}
          onChange={onChoose}
        />
        {label}
      </span>
      <pre className="mt-1 max-h-40 overflow-auto font-mono text-xs break-all whitespace-pre-wrap select-text">
        {text || <span className="text-muted">empty</span>}
      </pre>
    </label>
  );
}
