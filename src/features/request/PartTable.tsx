import type { Body } from "../../api";
import { VariableText } from "../../components/VariableText";
import { FileField } from "./FileField";

type Part = Extract<Body, { type: "multipart" }>["parts"][number];
const empty: Part = { name: "", enabled: true, type: "text", value: "" };
const cell = "w-full px-2 py-1 font-mono text-xs -outline-offset-2";

/** The fields of a multipart form: texts and files. */
export function PartTable({
  request,
  parts,
  onChange,
}: {
  request: string;
  parts: Part[];
  onChange: (parts: Part[], edited: string) => void;
}) {
  const replace = (index: number, part: Part, column: string) => {
    const next = [...parts];
    next[index] = part;
    onChange(next, `${index}.${column}`);
  };
  return (
    <table aria-label="Parts" className="w-full table-fixed border-collapse">
      <thead>
        <tr className="text-left text-muted">
          <th className="w-8">
            <span className="sr-only">Enabled</span>
          </th>
          <th className="w-[28%] px-2 py-1 font-normal">Name</th>
          <th className="w-20 px-2 py-1 font-normal">Type</th>
          <th className="px-2 py-1 font-normal">Value</th>
          <th className="w-9">
            <span className="sr-only">Remove</span>
          </th>
        </tr>
      </thead>
      <tbody>
        {[...parts, null].map((existing, index) => {
          const part = existing ?? empty;
          const row = part.name || `row ${index + 1}`;
          const base = { name: part.name, enabled: part.enabled };
          return (
            // oxlint-disable-next-line react/no-array-index-key -- parts have no identity; duplicates are allowed
            <tr key={index} className="align-top">
              <td className="border border-line py-1 text-center">
                {existing && (
                  <input
                    type="checkbox"
                    aria-label={`Use ${row}`}
                    className="align-middle accent-accent"
                    checked={part.enabled}
                    onChange={(event) =>
                      replace(index, { ...part, enabled: event.target.checked }, "enabled")
                    }
                  />
                )}
              </td>
              <td className="border border-line p-0">
                <VariableText
                  aria-label={`name ${index + 1}`}
                  placeholder={existing ? undefined : "Add"}
                  value={part.name}
                  className={cell}
                  onChange={(event) => replace(index, { ...part, name: event.target.value }, "name")}
                />
              </td>
              <td className="border border-line p-0">
                <select
                  aria-label={`Type of ${row}`}
                  value={part.type}
                  className="w-full bg-transparent px-1 py-1"
                  onChange={(event) =>
                    replace(
                      index,
                      event.target.value === "text"
                        ? { ...base, type: "text", value: "" }
                        : // Shown until a file is chosen; sending names what is missing.
                          { ...base, type: "file", file: noFile() },
                      "type",
                    )
                  }
                >
                  <option value="text">Text</option>
                  <option value="file">File</option>
                </select>
              </td>
              <td className="border border-line p-0">
                {part.type === "text" ? (
                  <VariableText
                    aria-label={`value ${index + 1}`}
                    value={part.value}
                    className={cell}
                    onChange={(event) => replace(index, { ...part, value: event.target.value }, "value")}
                  />
                ) : (
                  <div className="p-1">
                    <FileField
                      request={request}
                      file={part.file.file_name ? part.file : null}
                      onChange={(file) => replace(index, { ...part, file }, "file")}
                    />
                  </div>
                )}
              </td>
              <td className="border border-line text-center">
                {existing && (
                  <button
                    type="button"
                    aria-label={`Remove ${row}`}
                    className="w-full py-0.5 text-muted -outline-offset-2 hover:text-danger"
                    onClick={() =>
                      onChange(
                        parts.filter((_, i) => i !== index),
                        `remove.${index}`,
                      )
                    }
                  >
                    ×
                  </button>
                )}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

/** Stands for a file that has not been chosen yet. */
export const noFile = () => ({
  asset_id: crypto.randomUUID(),
  file_name: "",
  media_type: null,
  content: null,
});
