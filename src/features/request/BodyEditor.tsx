import type { Body, TextSyntax } from "../../api";
import { VariableText } from "../../components/VariableText";
import { FieldTable } from "./FieldTable";

type Choice = "none" | TextSyntax | "form";
const choices: { id: Choice; label: string }[] = [
  { id: "none", label: "None" },
  { id: "json", label: "JSON" },
  { id: "xml", label: "XML" },
  { id: "text", label: "Text" },
  { id: "raw", label: "Raw" },
  { id: "form", label: "Form" },
];

const choiceOf = (body: Body): Choice | null => {
  if (body.type === "none") return "none";
  if (body.type === "text") return body.syntax;
  return body.type === "form_url_encoded" ? "form" : null;
};

export function BodyEditor({
  body,
  onChange,
}: {
  body: Body;
  /** `edited` names what changed, so that typing is undone as one step. */
  onChange: (body: Body, edited: string) => void;
}) {
  const active = choiceOf(body);
  const choose = (choice: Choice) => {
    if (choice === "none") onChange({ type: "none" }, "type");
    else if (choice === "form") onChange({ type: "form_url_encoded", fields: [] }, "type");
    // The text stays when only its type changes.
    else if (body.type === "text") onChange({ ...body, syntax: choice }, "type");
    else onChange({ type: "text", syntax: choice, media_type: null, text: [""] }, "type");
  };

  return (
    <div className="flex h-full flex-col gap-3">
      <fieldset className="flex flex-wrap gap-x-4 gap-y-1">
        <legend className="sr-only">Type of the body</legend>
        {choices.map(({ id, label }) => (
          <label key={id} className="flex items-center gap-1.5">
            <input
              type="radio"
              name="body-type"
              className="accent-accent"
              checked={active === id}
              onChange={() => choose(id)}
            />
            {label}
          </label>
        ))}
      </fieldset>
      {body.type === "none" && <p className="text-muted">The request is sent without a body.</p>}
      {body.type === "text" && (
        <div className="min-h-24 flex-1 rounded border border-line bg-raised">
          <VariableText
            multiline
            aria-label="Body"
            value={body.text.join("\n")}
            className="w-full resize-none p-2 font-mono text-xs"
            onChange={(event) => onChange({ ...body, text: event.target.value.split("\n") }, "text")}
          />
        </div>
      )}
      {body.type === "form_url_encoded" && (
        <FieldTable
          label="Form fields"
          fields={body.fields}
          onChange={(fields, cell) => onChange({ ...body, fields }, cell)}
        />
      )}
      {active === null && <p className="text-muted">This version cannot edit this type of body.</p>}
    </div>
  );
}
