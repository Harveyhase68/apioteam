import { useState } from "react";
import { Button } from "./Button";
import { Dialog } from "./Dialog";

/** Asks for a name. */
export function NameDialog({
  title,
  action,
  initial = "",
  onCancel,
  onDone,
}: {
  title: string;
  action: string;
  initial?: string;
  onCancel: () => void;
  onDone: (name: string) => void;
}) {
  const [name, setName] = useState(initial);
  const done = () => {
    if (name.trim()) onDone(name.trim());
  };
  return (
    <Dialog
      title={title}
      onCancel={onCancel}
      actions={
        <>
          <Button onClick={onCancel}>Cancel</Button>
          <Button look="primary" disabled={!name.trim()} onClick={done}>
            {action}
          </Button>
        </>
      }
    >
      <input
        data-default
        aria-label="Name"
        value={name}
        className="w-full rounded border border-line bg-panel px-2 py-1"
        onChange={(event) => setName(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") done();
        }}
      />
    </Dialog>
  );
}
