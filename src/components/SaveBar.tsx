import { useApp } from "../state/app";
import { useLibrary } from "../state/library";
import { comboFor } from "../state/shortcuts";
import { stateTexts } from "../state/tree";
import { Button } from "./Button";

/** Says whether an item is saved, and offers what can be done about it. */
export function SaveBar({ id }: { id: string }) {
  const states = useLibrary((state) => state.nodes.get(id)?.states) ?? [];
  const { commit, discard, compare } = useLibrary();
  const shortcuts = useApp((state) => state.preferences.shortcuts);
  const modified = states.includes("modified");
  return (
    <div className="flex items-center gap-2">
      <p className="text-muted">
        {states.length === 0 ? "Saved" : states.map((state) => stateTexts[state].detail).join(". ")}
      </p>
      {states.includes("conflict") && (
        <button
          type="button"
          className="text-danger underline underline-offset-2"
          onClick={() => compare(id)}
        >
          Compare and decide
        </button>
      )}
      {modified && (
        <button
          type="button"
          className="underline underline-offset-2 hover:text-accent"
          onClick={() => void discard(id)}
        >
          Discard changes
        </button>
      )}
      <Button
        disabled={!modified && !states.includes("new")}
        title={comboFor("save", shortcuts)}
        onClick={() => void commit(id)}
      >
        Save
      </Button>
    </div>
  );
}
