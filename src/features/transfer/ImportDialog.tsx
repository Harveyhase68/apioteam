import { useState } from "react";
import * as api from "../../api";
import type { Choice, ImportItem, ImportPreview, ImportSource, ItemStatus } from "../../api";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { Method } from "../../components/Method";
import { toErrorInfo } from "../../api";
import { collectionForCommand, count, hasEffect, useTransfer } from "../../state/transfer";

interface Found {
  source: ImportSource;
  preview: ImportPreview;
}

export function ImportDialog() {
  const { close, importFrom } = useTransfer();
  const [found, setFound] = useState<Found | null>(null);
  const [choices, setChoices] = useState<Record<string, Choice>>({});
  const [command, setCommand] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const collection = collectionForCommand();

  const inspect = async (source: ImportSource) => {
    setBusy(true);
    setError("");
    try {
      setFound({ source, preview: await api.inspectImport(source) });
      setChoices({});
    } catch (problem) {
      setError(toErrorInfo(problem).message);
    }
    setBusy(false);
  };
  const choose = async (choosing: Promise<string | null>) => {
    const path = await choosing;
    if (path) await inspect({ type: "file", path });
  };
  const run = async () => {
    if (!found) return;
    setBusy(true);
    if (await importFrom(found.source, choices)) close();
    else setBusy(false);
  };

  if (found) {
    return (
      <Dialog
        wide
        title="Import"
        onCancel={close}
        actions={
          <>
            <Button disabled={busy} onClick={() => setFound(null)}>
              Back
            </Button>
            <Button onClick={close}>Cancel</Button>
            <Button
              data-default
              look="primary"
              disabled={busy || !hasEffect(found.preview, choices)}
              onClick={() => void run()}
            >
              {busy ? "Importing…" : "Import"}
            </Button>
          </>
        }
      >
        <Preview
          preview={found.preview}
          choices={choices}
          onChoose={(ids, choice) =>
            setChoices({ ...choices, ...Object.fromEntries(ids.map((id) => [id, choice])) })
          }
        />
      </Dialog>
    );
  }
  return (
    <Dialog
      wide
      title="Import"
      onCancel={close}
      actions={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            look="primary"
            disabled={busy || !command.trim()}
            onClick={() => void inspect({ type: "curl", command, collection: collection?.id ?? null })}
          >
            Read command
          </Button>
        </>
      }
    >
      <p className="text-muted">
        An ApiOTeam export or a Postman collection (v2.1). Nothing changes before you have seen what it
        contains.
      </p>
      <div className="mt-3 flex gap-2">
        <Button data-default disabled={busy} onClick={() => void choose(api.chooseImportFile())}>
          Choose file…
        </Button>
        <Button disabled={busy} onClick={() => void choose(api.chooseFolder("Import folder"))}>
          Choose folder…
        </Button>
      </div>
      <label className="mt-5 block">
        Or paste a cURL command
        <textarea
          rows={6}
          spellCheck={false}
          value={command}
          placeholder="curl https://api.example.com/orders -H 'Accept: application/json'"
          className="mt-1 w-full rounded border border-line bg-panel p-2 font-mono text-xs"
          onChange={(event) => setCommand(event.target.value)}
        />
      </label>
      <p className="text-muted">
        {collection ? `The request goes into “${collection.name}”.` : "The request goes into a new project."}
      </p>
      {error && (
        <p role="alert" className="mt-3 break-words text-danger select-text">
          {error}
        </p>
      )}
    </Dialog>
  );
}

const statusTexts: Record<ItemStatus, string> = {
  new: "New",
  same: "Already here",
  different: "Different here",
  deleted: "Deleted here",
};

const options: Record<ItemStatus, [Choice, string][]> = {
  new: [
    ["take", "Import"],
    ["skip", "Skip"],
  ],
  same: [],
  different: [
    ["skip", "Keep mine"],
    ["take", "Replace mine"],
    ["copy", "Import as copy"],
  ],
  deleted: [
    ["skip", "Skip"],
    ["copy", "Import as copy"],
  ],
};

function Preview({
  preview,
  choices,
  onChoose,
}: {
  preview: ImportPreview;
  choices: Record<string, Choice>;
  onChoose: (ids: string[], choice: Choice) => void;
}) {
  const { items } = preview;
  const byId = new Map(items.map((item) => [item.id, item]));
  const effective = (item: ImportItem): Choice =>
    choices[item.id] ?? (item.status === "new" ? "take" : "skip");
  /** The container whose choice decides about this item as well. */
  const decidedBy = (item: ImportItem): ImportItem | undefined => {
    const parent = item.parent ? byId.get(item.parent) : undefined;
    if (!parent) return undefined;
    const above = decidedBy(parent);
    if (above) return above;
    const choice = effective(parent);
    const missing = parent.status === "new" || parent.status === "deleted";
    return choice === "copy" || (choice === "skip" && missing) ? parent : undefined;
  };
  const ordered: { item: ImportItem; depth: number }[] = [];
  const children = (parent: string | null) =>
    items.filter((item) => (item.parent && byId.has(item.parent) ? item.parent : null) === parent);
  const add = (parent: string | null, depth: number) => {
    for (const item of children(parent)) {
      ordered.push({ item, depth });
      add(item.id, depth + 1);
    }
  };
  add(null, 0);
  const different = items.filter((item) => item.status === "different");

  return (
    <>
      <p>
        {count(items.filter((item) => !item.partial).length, "item")}
        {preview.responses > 0 && ` and ${count(preview.responses, "response")}`}
      </p>
      {different.length > 1 && (
        <div className="mt-2 flex items-center gap-2">
          <span className="flex-1">{different.length} items are different here.</span>
          <Button
            onClick={() =>
              onChoose(
                different.map(({ id }) => id),
                "skip",
              )
            }
          >
            Keep all mine
          </Button>
          <Button
            onClick={() =>
              onChoose(
                different.map(({ id }) => id),
                "take",
              )
            }
          >
            Replace all
          </Button>
        </div>
      )}
      <ul
        aria-label="Contents"
        className="mt-2 max-h-72 overflow-auto rounded border border-line bg-panel py-1"
      >
        {ordered.map(({ item, depth }) => {
          const above = decidedBy(item);
          const choice = effective(item);
          return (
            <li key={item.id} className="flex items-center gap-2 px-2 py-0.5">
              <span className="flex min-w-0 flex-1 items-center gap-1.5" style={{ paddingLeft: depth * 16 }}>
                {item.method && <Method method={item.method} />}
                <span className="truncate">{item.name}</span>
              </span>
              <span className="text-muted">
                {above
                  ? effective(above) === "copy"
                    ? `Copied with “${above.name}”`
                    : `Skipped with “${above.name}”`
                  : statusTexts[item.status]}
              </span>
              {!above && options[item.status].length > 0 && (
                <select
                  aria-label={`What to do with ${item.name}`}
                  value={choice}
                  className="rounded border border-line bg-raised px-1 py-0.5"
                  onChange={(event) => onChoose([item.id], event.target.value as Choice)}
                >
                  {options[item.status].map(([value, label]) => (
                    <option key={value} value={value}>
                      {label}
                    </option>
                  ))}
                </select>
              )}
            </li>
          );
        })}
      </ul>
      {items.some(
        (item) => !decidedBy(item) && item.status === "different" && effective(item) === "take",
      ) && <p className="mt-2 text-muted">Your versions of replaced items go to the trash.</p>}
      <Notes preview={preview} />
    </>
  );
}

function Notes({ preview }: { preview: ImportPreview }) {
  const { missing_secrets: secrets, missing_files: files, notes } = preview;
  const lines = [
    ...(secrets.length > 0
      ? [`Passwords or tokens have to be entered again in: ${secrets.join(", ")}.`]
      : []),
    ...(files.length > 0
      ? [`Files that have to be chosen again: ${files.map(({ file }) => file).join(", ")}.`]
      : []),
    ...notes,
  ];
  if (lines.length === 0) return null;
  return (
    <ul className="mt-3 list-disc pl-5">
      {lines.map((line) => (
        <li key={line}>{line}</li>
      ))}
    </ul>
  );
}
