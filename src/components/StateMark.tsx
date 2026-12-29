import type { ItemState } from "../api";
import { stateTexts } from "../state/tree";

const colors: Record<ItemState, string> = {
  conflict: "text-danger font-bold",
  new: "text-muted",
  modified: "text-accent",
  waiting: "text-muted",
};

/** Shows the most important state; the tooltip names all. Nothing means saved. */
export function StateMark({ states }: { states: ItemState[] }) {
  const [first] = states;
  if (!first) return null;
  const title = states.map((state) => `${stateTexts[state].label}: ${stateTexts[state].detail}`).join("\n");
  return (
    <span title={title} className={`shrink-0 ${colors[first]}`}>
      <span aria-hidden="true">{stateTexts[first].mark}</span>
      <span className="sr-only">{states.map((state) => stateTexts[state].label).join(", ")}</span>
    </span>
  );
}
