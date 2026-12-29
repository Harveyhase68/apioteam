import { useMemo, useState } from "react";
import type { Field, RequestContent } from "../../api";
import { Button } from "../../components/Button";
import { Panels } from "../../components/Panels";
import { SaveBar } from "../../components/SaveBar";
import { SectionTabs } from "../../components/SectionTabs";
import { VariableContext, VariableText } from "../../components/VariableText";
import { useApp } from "../../state/app";
import { useLibrary } from "../../state/library";
import { useResponses } from "../../state/responses";
import { comboFor } from "../../state/shortcuts";
import { joinUrl, splitUrl } from "../../state/url";
import { useVariables } from "../../state/variables";
import { ResponsePanel } from "../response/ResponsePanel";
import { AuthEditor } from "./AuthEditor";
import { BodyEditor } from "./BodyEditor";
import { DefaultHeaders } from "./DefaultHeaders";
import { FieldTable } from "./FieldTable";
import { MethodField } from "./MethodField";
import { RequestSettings } from "./RequestSettings";

type Change = (field: string, part: Partial<RequestContent>) => void;

export function RequestEditor({ id }: { id: string }) {
  const content = useLibrary((state) => state.editing[id]?.content);
  const edit = useLibrary((state) => state.edit);
  const { send, cancel } = useResponses();
  const running = useResponses((state) => state.running[id] !== undefined);
  const shortcuts = useApp((state) => state.preferences.shortcuts);
  const known = useVariables(id);
  const context = useMemo(() => ({ item: id, known }), [id, known]);
  if (content?.kind !== "request") return null;

  const change: Change = (field, part) => edit(id, field, part);

  return (
    <VariableContext value={context}>
      <section aria-label="Request" data-item={id} className="flex h-full flex-col">
        <div className="flex gap-2 px-3 pt-3">
          <MethodField method={content.method} onChange={(method) => change("method", { method })} />
          <div className="min-w-0 flex-1 rounded border border-line bg-raised">
            <VariableText
              aria-label="URL"
              spellCheck={false}
              placeholder="https://"
              value={joinUrl(content.url, content.query)}
              onChange={(event) => change("url", splitUrl(event.target.value, content.query))}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.ctrlKey && !event.metaKey) void send(id);
              }}
              className="w-full px-2 py-1 font-mono text-xs"
            />
          </div>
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
        </div>
        <div className="flex justify-end px-3 py-1.5">
          <SaveBar id={id} />
        </div>
        <div className="min-h-0 flex-1 border-t border-line">
          <Panels
            id="request"
            direction="horizontal"
            panels={[
              {
                id: "edit",
                size: 50,
                minSize: 240,
                content: <Parts id={id} content={content} change={change} />,
              },
              { id: "response", size: 50, minSize: 200, content: <ResponsePanel request={id} /> },
            ]}
          />
        </div>
      </section>
    </VariableContext>
  );
}

type Section = "query" | "headers" | "auth" | "body" | "settings";

function Parts({ id, content, change }: { id: string; content: RequestContent; change: Change }) {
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
          { id: "auth", label: content.auth.type === "none" ? "Authentication" : "Authentication ●" },
          { id: "body", label: content.body.type === "none" ? "Body" : "Body ●" },
          { id: "settings", label: "Settings" },
        ]}
      />
      <div className="min-h-0 flex-1 overflow-auto p-3">
        {section === "query" && table("query", "Query parameters")}
        {section === "headers" && (
          <>
            {table("headers", "Headers")}
            <DefaultHeaders request={id} content={content} onChange={change} />
          </>
        )}
        {section === "auth" && (
          <AuthEditor
            request={id}
            auth={content.auth}
            onChange={(auth, edited) => change(`auth.${edited}`, { auth })}
          />
        )}
        {section === "body" && (
          <BodyEditor
            request={id}
            body={content.body}
            onChange={(body, edited) => change(`body.${edited}`, { body })}
          />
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
