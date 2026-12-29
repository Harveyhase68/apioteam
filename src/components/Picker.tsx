import { useId, useState } from "react";
import type { TreeNode } from "../api";
import { fold } from "../state/tree";
import { Method } from "./Method";
import { Popup, type Point } from "./Popup";

const MAX_SHOWN = 100;

/** A searchable list for choosing one item of the tree. */
export function Picker({
  at,
  items,
  current,
  label,
  detail,
  onPick,
  onClose,
}: {
  at: Point;
  items: TreeNode[];
  current?: string;
  label: string;
  detail?: (node: TreeNode) => string;
  onPick: (node: TreeNode) => void;
  onClose: () => void;
}) {
  const list = useId();
  const [search, setSearch] = useState("");
  const matches = items.filter((item) => item.sort_name.includes(fold(search.trim())));
  const shown = matches.slice(0, MAX_SHOWN);
  const [chosen, setChosen] = useState(() =>
    Math.max(
      0,
      items.slice(0, MAX_SHOWN).findIndex((i) => i.id === current),
    ),
  );

  const pick = (node: TreeNode | undefined) => {
    if (!node) return;
    onClose();
    onPick(node);
  };
  return (
    <Popup at={at} onClose={onClose}>
      <div className="w-80">
        <div className="px-2 pt-1 pb-2">
          <input
            // oxlint-disable-next-line jsx-a11y/no-autofocus -- opened by the user to type here
            autoFocus
            role="combobox"
            aria-label={label}
            aria-expanded="true"
            aria-controls={list}
            aria-activedescendant={shown[chosen] && `${list}-${chosen}`}
            placeholder={label}
            value={search}
            className="w-full rounded border border-line bg-panel px-2 py-1"
            onChange={(event) => {
              setSearch(event.target.value);
              setChosen(0);
            }}
            onKeyDown={(event) => {
              const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
              if (step && shown.length > 0) {
                event.preventDefault();
                setChosen((chosen + step + shown.length) % shown.length);
              } else if (event.key === "Enter") pick(shown[chosen]);
            }}
          />
        </div>
        {/* oxlint-disable-next-line jsx-a11y/prefer-tag-over-role -- a select cannot show methods and paths */}
        <div role="listbox" id={list} aria-label={label} className="max-h-80 overflow-auto">
          {shown.map((node, index) => (
            <div
              key={node.id}
              ref={index === chosen ? (row) => row?.scrollIntoView?.({ block: "nearest" }) : undefined}
              id={`${list}-${index}`}
              // oxlint-disable-next-line jsx-a11y/prefer-tag-over-role -- see above
              role="option"
              tabIndex={-1}
              aria-selected={index === chosen}
              className="flex cursor-default items-center gap-2 px-3 py-1 hover:bg-selected aria-selected:bg-selected"
              onClick={() => pick(node)}
              onKeyDown={() => {}}
            >
              {node.method && <Method method={node.method} />}
              <span className="truncate">{node.name}</span>
              {detail && <span className="ml-auto truncate pl-3 text-muted">{detail(node)}</span>}
            </div>
          ))}
        </div>
        {shown.length === 0 && <p className="px-3 py-1 text-muted">Nothing found.</p>}
        {matches.length > shown.length && (
          <p className="px-3 pt-1 text-muted">
            {matches.length - shown.length} more. Type to narrow the list.
          </p>
        )}
      </div>
    </Popup>
  );
}
