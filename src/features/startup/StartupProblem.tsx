import type { ErrorInfo } from "../../api";
import { Button } from "../../components/Button";
import { useApp } from "../../state/app";

export function StartupProblem({ error }: { error: ErrorInfo }) {
  const { start, openOther, createNew } = useApp();
  return (
    <main className="flex h-full flex-col justify-center bg-panel px-16">
      <h1 className="text-xl font-semibold">The database could not be opened</h1>
      <p role="alert" className="mt-3 max-w-[75ch] break-words select-text">
        {error.message}
      </p>
      <p className="mt-2 max-w-[75ch] text-muted">
        If it is on a removable drive, connect the drive and try again. Creating a new database does not
        change or delete any existing file.
      </p>
      <div className="mt-5 flex flex-wrap gap-2">
        <Button look="primary" onClick={() => void start()}>
          Try again
        </Button>
        <Button onClick={() => void openOther()}>Open another database…</Button>
        <Button onClick={() => void createNew()}>Create new database</Button>
      </div>
    </main>
  );
}
