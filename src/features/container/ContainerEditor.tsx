import { useMemo } from "react";
import type { CollectionContent, ProjectContent } from "../../api";
import { SaveBar } from "../../components/SaveBar";
import { VariableContext } from "../../components/VariableText";
import { useLibrary } from "../../state/library";
import { useVariables } from "../../state/variables";
import { FieldTable } from "../request/FieldTable";
import { VariableTable } from "./VariableTable";

/** What applies to everything in a project or collection. */
export function ContainerEditor({ id }: { id: string }) {
  const name = useLibrary((state) => state.nodes.get(id)?.name);
  const content = useLibrary((state) => state.editing[id]?.content);
  const edit = useLibrary((state) => state.edit);
  const known = useVariables(id);
  const context = useMemo(() => ({ item: id, known }), [id, known]);
  if (!content || content.kind === "request") return null;

  /** The newest content, because secrets are encrypted in the background. */
  const latest = () => {
    const current = useLibrary.getState().editing[id]?.content;
    return (current?.kind === "request" ? undefined : current) ?? content;
  };
  const change = (field: string, part: Partial<ProjectContent & CollectionContent>) => edit(id, field, part);

  return (
    <VariableContext value={context}>
      <section aria-label={content.kind} data-item={id} className="flex h-full flex-col">
        <div className="flex items-center gap-4 border-b border-line px-3 py-2">
          <h1 className="min-w-0 flex-1 truncate text-[15px] font-semibold">{name}</h1>
          <SaveBar id={id} />
        </div>
        <div className="flex min-h-0 flex-1 flex-col gap-6 overflow-auto p-3">
          <div>
            <h2 className="font-semibold">Variables</h2>
            <p className="mb-1 max-w-[75ch] text-muted">
              Write {"{{name}}"} in any request{" "}
              {content.kind === "project" ? "of this project" : "of this collection"} to use a value.
              {content.kind === "collection" && " They take precedence over those of the project."}
            </p>
            <VariableTable
              variables={content.variables}
              onChange={(apply, cell) =>
                change(`variables.${cell}`, { variables: apply(latest().variables) })
              }
            />
          </div>
          {content.kind === "project" && (
            <div className="max-w-4xl">
              <h2 className="font-semibold">Default headers</h2>
              <p className="text-muted">
                Sent with every request that does not have its own header of that name.
              </p>
              <FieldTable
                label="Default headers"
                fields={content.settings.default_headers}
                onChange={(fields, cell) =>
                  change(`headers.${cell}`, { settings: { ...content.settings, default_headers: fields } })
                }
              />
            </div>
          )}
          <label className="flex max-w-4xl flex-col gap-1">
            <span className="font-semibold">Description</span>
            <textarea
              rows={6}
              value={content.description}
              className="rounded border border-line bg-raised p-2"
              onChange={(event) => change("description", { description: event.target.value })}
            />
          </label>
        </div>
      </section>
    </VariableContext>
  );
}
