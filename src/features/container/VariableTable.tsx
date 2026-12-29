import type { SecretOrText, Variable } from "../../api";
import * as api from "../../api";
import { SecretInput } from "../../components/SecretInput";
import { VariableText } from "../../components/VariableText";
import { reportError } from "../../state/notice";

const cell = "w-full px-2 py-1 font-mono text-xs -outline-offset-2";

/** Names and values, with an extra row at the end for adding another one. */
export function VariableTable({
  variables,
  onChange,
}: {
  variables: Variable[];
  /** `edited` names the cell, so that typing is undone as one step. */
  onChange: (change: (variables: Variable[]) => Variable[], edited: string) => void;
}) {
  // Secrets arrive later, so the change applies to the list as it is then.
  const change = (index: number, part: Partial<Variable>, column: string) =>
    onChange((list) => {
      const next = [...list];
      next[index] = { ...(list[index] ?? { name: "", value: "" }), ...part };
      return next;
    }, `${index}.${column}`);

  const toggleSecret = async (index: number, value: SecretOrText) => {
    try {
      const next =
        typeof value === "string"
          ? (await api.protectSecret(value)).value
          : ((await api.revealSecret(value.secret_ref)) ?? "");
      change(index, { value: next }, "secret");
    } catch (error) {
      reportError(error);
    }
  };

  const names = variables.map((variable) => variable.name.trim());
  return (
    <table aria-label="Variables" className="w-full max-w-4xl table-fixed border-collapse">
      <thead>
        <tr className="text-left text-muted">
          <th className="w-[30%] px-2 py-1 font-normal">Name</th>
          <th className="px-2 py-1 font-normal">Value</th>
          <th className="w-16 px-2 py-1 font-normal">Secret</th>
          <th className="w-9">
            <span className="sr-only">Remove</span>
          </th>
        </tr>
      </thead>
      <tbody>
        {[...variables, null].map((variable, index) => {
          const name = variable?.name ?? "";
          const value = variable?.value ?? "";
          const row = index + 1;
          const invalid = name !== "" && !/^\s*[\p{L}\p{N}_.-]+\s*$/u.test(name);
          const problem = invalid
            ? "Use letters, digits, “_”, “-” and “.” only."
            : name.trim() && names.indexOf(name.trim()) !== index
              ? "This name is used above, so this row has no effect."
              : null;
          return (
            // oxlint-disable-next-line react/no-array-index-key -- rows have no identity
            <tr key={index} className="align-top">
              <td className="border border-line p-0">
                <input
                  aria-label={`name ${row}`}
                  spellCheck={false}
                  placeholder={variable ? undefined : "Add"}
                  value={name}
                  className={`${cell} bg-transparent`}
                  onChange={(event) => change(index, { name: event.target.value }, "name")}
                />
                {problem && <p className="px-2 pb-1 text-danger">{problem}</p>}
              </td>
              <td className="border border-line p-0">
                {typeof value === "string" ? (
                  <VariableText
                    aria-label={`value ${row}`}
                    value={value}
                    className={cell}
                    onChange={(event) => change(index, { value: event.target.value }, "value")}
                  />
                ) : (
                  <SecretInput
                    bare
                    label={`value ${row}`}
                    value={value}
                    onChange={(next) => change(index, { value: next }, "value")}
                  />
                )}
              </td>
              <td className="border border-line py-1 text-center">
                {variable && (
                  <input
                    type="checkbox"
                    aria-label={`Keep ${name || `row ${row}`} secret`}
                    className="align-middle accent-accent"
                    checked={typeof value !== "string"}
                    disabled={value === ""}
                    title={value === "" ? "Enter a value first." : undefined}
                    onChange={() => void toggleSecret(index, value)}
                  />
                )}
              </td>
              <td className="border border-line text-center">
                {variable && (
                  <button
                    type="button"
                    aria-label={`Remove ${name || `row ${row}`}`}
                    className="w-full py-0.5 text-muted -outline-offset-2 hover:text-danger"
                    onClick={() => onChange((list) => list.filter((_, i) => i !== index), `remove.${index}`)}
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
