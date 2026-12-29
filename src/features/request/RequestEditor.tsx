import { useState } from "react";
import type { Field, RequestContent } from "../../api";
import { Button } from "../../components/Button";
import { Panels } from "../../components/Panels";
import { SectionTabs } from "../../components/SectionTabs";
import { useApp } from "../../state/app";
import { useLibrary } from "../../state/library";
import { useResponses } from "../../state/responses";
import { comboFor } from "../../state/shortcuts";
import { stateTexts } from "../../state/tree";
import { joinUrl, splitUrl } from "../../state/url";
import { ResponsePanel } from "../response/ResponsePanel";
import { BodyEditor } from "./BodyEditor";
import { DefaultHeaders } from "./DefaultHeaders";
import { FieldTable } from "./FieldTable";
import { MethodField } from "./MethodField";
import { RequestSettings } from "./RequestSettings";

type Change = (field: string, part: Partial<RequestContent>) => void;

export function RequestEditor({ id }: { id: string }) {
  const content = useLibrary((state) => state.editing[id]?.content);
  const states = useLibrary((state) => state.nodes.get(id)?.states) ?? [];
  const { edit, commit, discard } = useLibrary();
  const { send, cancel } = useResponses();
  const running = useResponses((state) => state.running[id] !== undefined);
  const shortcuts = useApp((state) => state.preferences.shortcuts);
  if (!content) return null;

  const change: Change = (field, part) => edit(id, field, part);
  const modified = states.includes("modified");
  const canSave = modified || states.includes("new");

  return (
    <section aria-label="Request" data-request={id} className="flex h-full flex-col">
      <div className="flex gap-2 px-3 pt-3">
        <MethodField method={content.method} onChange={(method) => change("method", { method })} />
        <input
          aria-label="URL"
          spellCheck={false}
          placeholder="https://"
          value={joinUrl(content.url, content.query)}
          onChange={(event) => change("url", splitUrl(event.target.value, content.query))}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.ctrlKey && !event.metaKey) void send(id);
          }}
          className="min-w-0 flex-1 rounded border border-line bg-raised px-2 py-1 font-mono text-xs"
        />
        {running ? (
          <Button className="w-20" onClick={() => cancel(id)}>
            Cancel
          </Button>
        ) : (
          <Button
            look="primary"
            className="w-20"
            title={comboFor("send", shortcuts)}
            onClick={() => void send(id)}
          >
            Send
          </Button>
        )}
        <Button disabled={!canSave} title={comboFor("save", shortcuts)} onClick={() => void commit(id)}>
          Save
        </Button>
      </div>
      <div className="flex justify-end gap-2 px-3 py-1 text-muted">
        <p>{states.length === 0 ? "Saved" : states.map((state) => stateTexts[state].detail).join(". ")}</p>
        {modified && (
          <button
            type="button"
            className="text-ink underline underline-offset-2 hover:text-accent"
            onClick={() => void discard(id)}
          >
            Discard changes
          </button>
        )}
      </div>
      <div className="min-h-0 flex-1 border-t border-line">
        <Panels
          id="request"
          direction="horizontal"
          panels={[
            { id: "edit", size: 50, minSize: 240, content: <Parts content={content} change={change} /> },
            { id: "response", size: 50, minSize: 200, content: <ResponsePanel request={id} /> },
          ]}
        />
      </div>
    </section>
  );
}

type Section = "query" | "headers" | "body" | "settings";

function Parts({ content, change }: { content: RequestContent; change: Change }) {
  const [section, setSection] = useState<Section>("query");
  const enabled = (fields: Field[]) => fields.filter((field) => field.enabled).length;
  const table = (name: "query" | "headers", label: string) => (
    <FieldTable
      key={name}
      label={label}
      fields={content[name]}
      onChange={(fields, cell) => change(`${name}.${cell}`, { [name]: fields })}
    />
  );
  return (
    <div className="flex h-full flex-col">
      <SectionTabs
        label="Parts of the request"
        active={section}
        onChange={setSection}
        sections={[
          { id: "query", label: "Query", count: enabled(content.query) },
          { id: "headers", label: "Headers", count: enabled(content.headers) },
          { id: "body", label: content.body.type === "none" ? "Body" : "Body ●" },
          { id: "settings", label: "Settings" },
        ]}
      />
      <div className="min-h-0 flex-1 overflow-auto p-3">
        {section === "query" && table("query", "Query parameters")}
        {section === "headers" && (
          <>
            {table("headers", "Headers")}
            <DefaultHeaders content={content} onChange={change} />
          </>
        )}
        {section === "body" && (
          <BodyEditor body={content.body} onChange={(body, edited) => change(`body.${edited}`, { body })} />
        )}
        {section === "settings" && (
          <RequestSettings
            settings={content.settings}
            onChange={(field, settings) => change(field, { settings })}
          />
        )}
      </div>
    </div>
  );
}
