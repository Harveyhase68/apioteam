import { useCallback, useEffect, useState } from "react";
import * as api from "../../api";
import type { TrashItem } from "../../api";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { useLibrary } from "../../state/library";
import { inform, reportError } from "../../state/notice";
import { kindLabels } from "../../state/tree";

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function TrashTab() {
  const { nodes, run, forgetActions } = useLibrary();
  const [items, setItems] = useState<TrashItem[] | null>(null);
  const [confirming, setConfirming] = useState(false);
  const reload = useCallback(() => api.listTrash().then(setItems, reportError), []);
  // oxlint-disable-next-line react/exhaustive-effect-dependencies -- deleting and restoring changes the tree
  useEffect(() => void reload(), [reload, nodes]);
  if (!items) return null;

  const empty = async () => {
    setConfirming(false);
    try {
      await api.emptyTrash();
      // Earlier deletions can no longer be undone.
      forgetActions();
      inform("Trash emptied.");
    } catch (error) {
      reportError(error);
    }
    await reload();
  };

  return (
    <section aria-label="Trash" className="h-full overflow-auto px-10 py-6">
      <h1 className="text-xl font-semibold">Trash</h1>
      <p className="mt-1 max-w-[70ch] text-muted">
        {items.length === 0
          ? "The trash is empty. Deleted items are kept here for 30 days."
          : "Items are removed for good 30 days after they were deleted. If a deletion was already synchronized, restoring makes a copy."}
      </p>
      {items.length > 0 && (
        <>
          <ul className="mt-4 border-t border-line">
            {items.map((item) => (
              <li key={item.id} className="flex items-center gap-4 border-b border-line py-2">
                <div className="min-w-0 flex-1">
                  <p className="truncate">
                    <span className="font-semibold">{item.name}</span>
                    {item.contains > 0 && ` and ${item.contains} inside`}
                  </p>
                  <p className="truncate text-muted">
                    {item.path.length > 0
                      ? `Deleted ${kindLabels[item.kind]} from ${item.path.join(" › ")}`
                      : `Deleted ${kindLabels[item.kind]}`}
                    , {dateFormat.format(item.deleted_at)}
                  </p>
                </div>
                <Button
                  aria-label={`Restore ${item.name}`}
                  onClick={() => void run({ type: "restore", id: item.id })}
                >
                  Restore
                </Button>
              </li>
            ))}
          </ul>
          <Button className="mt-4" onClick={() => setConfirming(true)}>
            Empty trash…
          </Button>
        </>
      )}
      {confirming && (
        <Dialog
          title="Empty the trash?"
          onCancel={() => setConfirming(false)}
          actions={
            <>
              <Button data-default onClick={() => setConfirming(false)}>
                Cancel
              </Button>
              <Button look="danger" onClick={() => void empty()}>
                Empty trash
              </Button>
            </>
          }
        >
          <p>Everything in it is deleted for good, including drafts. This cannot be undone.</p>
        </Dialog>
      )}
    </section>
  );
}
