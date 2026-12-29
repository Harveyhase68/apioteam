import type { Body, TextSyntax } from "../../api";
import { Code } from "../../components/Code";
import { FieldTable } from "./FieldTable";
import { FileField } from "./FileField";
import { noFile, PartTable } from "./PartTable";

type Choice = "none" | TextSyntax | "form" | "multipart" | "file";
const choices: { id: Choice; label: string }[] = [
  { id: "none", label: "None" },
  { id: "json", label: "JSON" },
  { id: "xml", label: "XML" },
  { id: "text", label: "Text" },
  { id: "raw", label: "Raw" },
  { id: "form", label: "Form" },
  { id: "multipart", label: "Multipart" },
  { id: "file", label: "File" },
];

const choiceOf = (body: Body): Choice => {
  if (body.type === "none") return "none";
  if (body.type === "text") return body.syntax;
  if (body.type === "form_url_encoded") return "form";
  return body.type === "binary" ? "file" : "multipart";
};

export function BodyEditor({
  request,
  body,
  onChange,
}: {
  request: string;
  body: Body;
  /** `edited` names what changed, so that typing is undone as one step. */
  onChange: (body: Body, edited: string) => void;
}) {
  const active = choiceOf(body);
  const choose = (choice: Choice) => {
    if (choice === "none") onChange({ type: "none" }, "type");
    else if (choice === "form") onChange({ type: "form_url_encoded", fields: [] }, "type");
    else if (choice === "multipart") onChange({ type: "multipart", parts: [] }, "type");
    else if (choice === "file") onChange({ type: "binary", file: noFile() }, "type");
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
          <Code
            label="Body"
            value={body.text.join("\n")}
            language={body.syntax}
            onChange={(text) => onChange({ ...body, text: text.split("\n") }, "text")}
          />
        </div>
      )}
      {body.type === "multipart" && (
        <PartTable
          request={request}
          parts={body.parts}
          onChange={(parts, cell) => onChange({ ...body, parts }, cell)}
        />
      )}
      {body.type === "binary" && (
        <FileField
          detailed
          request={request}
          file={body.file.file_name ? body.file : null}
          onChange={(file) => onChange({ ...body, file }, "file")}
        />
      )}
      {body.type === "form_url_encoded" && (
        <FieldTable
          label="Form fields"
          fields={body.fields}
          onChange={(fields, cell) => onChange({ ...body, fields }, cell)}
        />
      )}
    </div>
  );
}
