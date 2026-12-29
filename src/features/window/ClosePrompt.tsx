import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { useLibrary, type ClosePrompt as Prompt } from "../../state/library";
import { pathTo } from "../../state/tree";

const MAX_LISTED = 8;

export function ClosePrompt({ prompt }: { prompt: Prompt }) {
  const { nodes, answerClosePrompt } = useLibrary();
  const one = prompt.ids.length === 1;
  const name = nodes.get(prompt.ids[0] ?? "")?.name;
  const answer = (choice: Parameters<typeof answerClosePrompt>[0]) => () => void answerClosePrompt(choice);
  return (
    <Dialog
      title={one ? `Save changes to “${name}”?` : `Save changes to ${prompt.ids.length} requests?`}
      onCancel={answer("cancel")}
      actions={
        <>
          <Button onClick={answer("cancel")}>Cancel</Button>
          <Button onClick={answer("discard")}>Discard</Button>
          <Button onClick={answer("keep")}>{one ? "Keep draft" : "Keep drafts"}</Button>
          <Button look="primary" data-default onClick={answer("save")}>
            {one ? "Save" : "Save all"}
          </Button>
        </>
      }
    >
      {!one && (
        <ul className="mb-3">
          {prompt.ids.slice(0, MAX_LISTED).map((id) => (
            <li key={id} className="truncate">
              {pathTo(nodes, id)
                .map((node) => node.name)
                .join(" › ")}
            </li>
          ))}
          {prompt.ids.length > MAX_LISTED && <li>and {prompt.ids.length - MAX_LISTED} more</li>}
        </ul>
      )}
      <p className="text-muted">
        A draft stays on this computer and is there the next time you open the request. It becomes part of the
        project only when you save it.
      </p>
    </Dialog>
  );
}
