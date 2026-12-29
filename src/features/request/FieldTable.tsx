import { useRef, type KeyboardEvent } from "react";
import type { Field } from "../../api";
import { VariableText } from "../../components/VariableText";

const empty: Field = { name: "", value: "", enabled: true };
const cell = "w-full px-2 py-1 font-mono text-xs -outline-offset-2";

/** Names and values with an extra row at the end for adding another one. */
export function FieldTable({
  label,
  fields,
  onChange,
}: {
  label: string;
  fields: Field[];
  /** `edited` names the cell, so that typing is undone as one step. */
  onChange: (fields: Field[], edited: string) => void;
}) {
  const table = useRef<HTMLTableElement>(null);
  const rows = [...fields, empty];

  const change = (index: number, part: Partial<Field>, column: string) => {
    const next = [...fields];
    next[index] = { ...(fields[index] ?? empty), ...part };
    onChange(next, `${index}.${column}`);
  };
  const remove = (index: number) => {
    onChange(
      fields.filter((_, i) => i !== index),
      `remove.${index}`,
    );
    focus(Math.min(index, fields.length - 1), "name");
  };
  const focus = (index: number, column: string) =>
    table.current?.querySelector<HTMLInputElement>(`[data-cell="${index}.${column}"]`)?.focus();
  const onKeyDown = (event: KeyboardEvent, index: number, column: string) => {
    if (event.key === "ArrowDown" || event.key === "Enter") focus(index + 1, column);
    else if (event.key === "ArrowUp") focus(index - 1, column);
    else return;
    event.preventDefault();
  };

  return (
    <table ref={table} aria-label={label} className="w-full table-fixed border-collapse">
      <thead>
        <tr className="text-left text-muted">
          <th className="w-8">
            <span className="sr-only">Enabled</span>
          </th>
          <th className="w-[30%] px-2 py-1 font-normal">Name</th>
          <th className="px-2 py-1 font-normal">Value</th>
          <th className="w-[25%] px-2 py-1 font-normal">Description</th>
          <th className="w-9">
            <span className="sr-only">Remove</span>
          </th>
        </tr>
      </thead>
      <tbody>
        {rows.map((field, index) => {
          const isNew = index === fields.length;
          const input = (column: "name" | "value" | "description", placeholder: string) => {
            const Input = column === "description" ? "input" : VariableText;
            return (
              <td className="border border-line p-0">
                <Input
                  aria-label={`${column} ${index + 1}`}
                  data-cell={`${index}.${column}`}
                  spellCheck={column === "description"}
                  placeholder={isNew ? placeholder : undefined}
                  value={field[column] ?? ""}
                  className={`${cell} bg-transparent ${field.enabled ? "" : "text-muted line-through"}`}
                  onChange={(event) => change(index, { [column]: event.target.value }, column)}
                  onKeyDown={(event) => onKeyDown(event, index, column)}
                />
              </td>
            );
          };
          return (
            // oxlint-disable-next-line react/no-array-index-key -- fields have no identity; duplicates are allowed
            <tr key={index}>
              <td className="border border-line text-center">
                {!isNew && (
                  <input
                    type="checkbox"
                    aria-label={`Use ${field.name || `row ${index + 1}`}`}
                    className="align-middle accent-accent"
                    checked={field.enabled}
                    onChange={(event) => change(index, { enabled: event.target.checked }, "enabled")}
                  />
                )}
              </td>
              {input("name", "Add")}
              {input("value", "")}
              {input("description", "")}
              <td className="border border-line text-center">
                {!isNew && (
                  <button
                    type="button"
                    aria-label={`Remove ${field.name || `row ${index + 1}`}`}
                    className="w-full py-0.5 text-muted -outline-offset-2 hover:text-danger"
                    onClick={() => remove(index)}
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
