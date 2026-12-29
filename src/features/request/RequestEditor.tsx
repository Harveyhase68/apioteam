import { useState } from "react";
import type { Field, RequestContent } from "../../api";
import { Button } from "../../components/Button";
import { useApp } from "../../state/app";
import { useLibrary } from "../../state/library";
import { comboFor } from "../../state/shortcuts";
import { stateTexts } from "../../state/tree";
import { joinUrl, splitUrl } from "../../state/url";
import { FieldTable } from "./FieldTable";
import { MethodField } from "./MethodField";

type Section = "query" | "headers";
const sections: { id: Section; label: string }[] = [
  { id: "query", label: "Query" },
  { id: "headers", label: "Headers" },
];

export function RequestEditor({ id }: { id: string }) {
  const content = useLibrary((state) => state.editing[id]?.content);
  const states = useLibrary((state) => state.nodes.get(id)?.states) ?? [];
  const { edit, commit, discard } = useLibrary();
  const saveCombo = useApp((state) => comboFor("save", state.preferences.shortcuts));
  const [section, setSection] = useState<Section>("query");
  if (!content) return null;

  const change = (field: string, part: Partial<RequestContent>) => edit(id, field, part);
  const enabled = (fields: Field[]) => fields.filter((field) => field.enabled).length;
  const modified = states.includes("modified");
  const canSave = modified || states.includes("new");

  return (
    <section aria-label="Request" data-request={id} className="flex h-full flex-col">
      <div className="flex gap-2 p-3 pb-2">
        <MethodField method={content.method} onChange={(method) => change("method", { method })} />
        <input
          aria-label="URL"
          spellCheck={false}
          placeholder="https://"
          value={joinUrl(content.url, content.query)}
          onChange={(event) => change("url", splitUrl(event.target.value, content.query))}
          className="min-w-0 flex-1 rounded border border-line bg-raised px-2 py-1 font-mono text-xs"
        />
        <Button
          look={canSave ? "primary" : "normal"}
          disabled={!canSave}
          title={saveCombo}
          onClick={() => void commit(id)}
        >
          Save
        </Button>
      </div>
      <div className="flex items-center gap-1 border-b border-line px-3">
        <div role="tablist" aria-label="Parts of the request" className="flex gap-1">
          {sections.map(({ id: name, label }) => (
            <button
              key={name}
              type="button"
              role="tab"
              aria-selected={section === name}
              className="-mb-px border-b-2 border-transparent px-2 py-1 text-muted -outline-offset-2 aria-selected:border-accent aria-selected:text-ink"
              onClick={() => setSection(name)}
            >
              {label} {enabled(content[name]) || ""}
            </button>
          ))}
        </div>
        <p className="ml-auto text-muted">
          {states.length === 0 ? "Saved" : states.map((state) => stateTexts[state].detail).join(". ")}
        </p>
        {modified && (
          <button
            type="button"
            className="ml-2 underline underline-offset-2 hover:text-accent"
            onClick={() => void discard(id)}
          >
            Discard changes
          </button>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-auto p-3">
        <FieldTable
          key={section}
          label={section === "query" ? "Query parameters" : "Headers"}
          fields={content[section]}
          onChange={(fields, cell) => change(`${section}.${cell}`, { [section]: fields })}
        />
      </div>
    </section>
  );
}
