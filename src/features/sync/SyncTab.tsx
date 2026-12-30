import { useState } from "react";
import * as api from "../../api";
import type { ConflictReason, ExportCheck, Place, Repository } from "../../api";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { useLibrary } from "../../state/library";
import { reportError } from "../../state/notice";
import { useSync } from "../../state/sync";
import { count } from "../../state/transfer";
import { ConnectDialog, RepositoryDialog } from "./RepositoryDialogs";

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

const placeText = (place: Place) => {
  switch (place.type) {
    case "folder":
      return place.path;
    case "github":
      return `github.com/${place.repository}, branch ${place.branch}`;
    case "gitlab":
      return `${place.address.replace(/^https?:\/\//, "")}/${place.project}, branch ${place.branch}`;
    case "dropbox":
      return "Dropbox, in the folder of this application";
  }
};

const reasons: Record<ConflictReason, string> = {
  both_modified: "Changed here and by someone else",
  draft_outdated: "Changed while you were editing",
  deleted_remotely: "Deleted by someone else, but changed here",
  deleted_locally: "Deleted here, but changed by someone else",
  missing_remotely: "Vanished from the repository",
};

type Open =
  | { type: "connect" }
  | { type: "settings" | "disconnect"; repository: Repository }
  | { type: "credentials"; project: string; repository: string; check: ExportCheck };

export function SyncTab() {
  const { repositories, conflicts, change } = useSync();
  const nodes = useLibrary((state) => state.nodes);
  const compare = useLibrary((state) => state.compare);
  const [open, setOpen] = useState<Open | null>(null);
  const close = () => setOpen(null);

  const assign = (project: string, repository: string | null) =>
    change(() => api.assignProject(project, repository));
  /** Readable credentials would be visible to everyone with access. */
  const share = async (project: string, repository: string) => {
    try {
      const check = await api.checkExport(project);
      if (check.credentials.length > 0) setOpen({ type: "credentials", project, repository, check });
      else await assign(project, repository);
    } catch (error) {
      reportError(error);
    }
  };

  return (
    <section aria-label="Synchronization" className="h-full overflow-auto px-10 py-6">
      <h1 className="text-xl font-semibold">Synchronization</h1>
      <p className="mt-1 max-w-[70ch] text-muted">
        Share projects with other people or your other computers through a repository that belongs to you.
        Everything also stays on this computer. Encrypted passwords and tokens are never sent.
      </p>

      {conflicts.length > 0 && (
        <section aria-label="Conflicts" className="mt-6">
          <h2 className="font-semibold text-danger">{count(conflicts.length, "conflict")} to decide</h2>
          <ul className="mt-2 border-t border-line">
            {conflicts.map((conflict) => (
              <li key={conflict.id} className="flex items-center gap-4 border-b border-line py-2">
                <div className="min-w-0 flex-1">
                  <p className="truncate font-semibold">{conflict.name}</p>
                  <p className="text-muted">
                    {reasons[conflict.reason]}
                    {conflict.inside > 0 && `, with ${count(conflict.inside, "changed item")} inside`}
                  </p>
                </div>
                <Button aria-label={`Decide about ${conflict.name}`} onClick={() => compare(conflict.id)}>
                  Decide…
                </Button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {repositories.map((repository) => (
        <RepositorySection
          key={repository.id}
          repository={repository}
          onOpen={(type) => setOpen({ type, repository })}
          onShare={(project) => void share(project, repository.id)}
          onRemove={(project) => void assign(project, null)}
        />
      ))}
      <Button
        look={repositories.length === 0 ? "primary" : "normal"}
        className="mt-6"
        onClick={() => setOpen({ type: "connect" })}
      >
        Connect a repository…
      </Button>

      {open?.type === "connect" && <ConnectDialog onClose={close} />}
      {open?.type === "settings" && <RepositoryDialog repository={open.repository} onClose={close} />}
      {open?.type === "disconnect" && (
        <Dialog
          title={`Disconnect “${open.repository.name}”?`}
          onCancel={close}
          actions={
            <>
              <Button data-default onClick={close}>
                Cancel
              </Button>
              <Button
                look="danger"
                onClick={() =>
                  void change(() => api.disconnectRepository(open.repository.id)).then(
                    (done) => done && close(),
                  )
                }
              >
                Disconnect
              </Button>
            </>
          }
        >
          <p>
            The projects stay here and in the repository, but changes are no longer exchanged. The access
            token or sign-in is deleted from this computer.
          </p>
        </Dialog>
      )}
      {open?.type === "credentials" && (
        <Dialog
          title="Readable credentials"
          onCancel={close}
          actions={
            <>
              <Button data-default onClick={close}>
                Cancel
              </Button>
              <Button
                onClick={() => {
                  close();
                  void assign(open.project, open.repository);
                }}
              >
                Share as they are
              </Button>
              <Button
                look="primary"
                onClick={() => {
                  close();
                  void change(async () => {
                    for (const { item, place } of open.check.credentials)
                      await api.protectCredential(item, place);
                    await useLibrary.getState().reload();
                    await api.assignProject(open.project, open.repository);
                  });
                }}
              >
                Encrypt and share
              </Button>
            </>
          }
        >
          <p>
            “{nodes.get(open.project)?.name}” contains what looks like credentials. Everybody with access to
            the repository could read them:
          </p>
          <ul className="mt-2 max-h-40 overflow-auto">
            {open.check.credentials.map(({ item, item_name, place }) => (
              <li key={item + place} className="truncate">
                {item_name}: <span className="text-muted">{place}</span>
              </li>
            ))}
          </ul>
          <p className="mt-2 text-muted">Encrypted ones stay here. Others enter their own.</p>
        </Dialog>
      )}
    </section>
  );
}

function RepositorySection({
  repository,
  onOpen,
  onShare,
  onRemove,
}: {
  repository: Repository;
  onOpen: (type: "settings" | "disconnect") => void;
  onShare: (project: string) => void;
  onRemove: (project: string) => void;
}) {
  const { repositories, running, errors, synchronize, change } = useSync();
  const nodes = useLibrary((state) => state.nodes);
  const { id, name, place, waiting, last_synced_at, projects } = repository;
  const error = errors[id];
  const assigned = new Set(repositories.flatMap((other) => other.projects.map((project) => project.id)));
  const free = [...nodes.values()].filter((node) => node.kind === "project" && !assigned.has(node.id));
  const state = [
    last_synced_at === null
      ? "Not synchronized yet"
      : `Last synchronized ${dateFormat.format(last_synced_at)}`,
    waiting > 0 && `${count(waiting, "change")} waiting`,
    !repository.automatic && "only on request",
  ].filter(Boolean);
  return (
    <section aria-label={name} className="mt-6 max-w-3xl rounded border border-line p-4">
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          <h2 className="truncate font-semibold">{name}</h2>
          <p className="break-all text-muted select-text">{placeText(place)}</p>
          <p className="text-muted">{state.join(", ")}</p>
        </div>
        <Button look="primary" disabled={running !== null} onClick={() => void synchronize(id)}>
          {running === id ? "Synchronizing…" : "Synchronize now"}
        </Button>
        <Button onClick={() => onOpen("settings")}>Settings…</Button>
        <Button disabled={running === id} onClick={() => onOpen("disconnect")}>
          Disconnect…
        </Button>
      </div>
      {error && (
        <div role="alert" className="mt-3 text-danger">
          <p>{error.message}</p>
          {error.code === "repository_changed" && (
            <>
              <p className="mt-1 text-ink">
                You can go on with what is there now. Whatever is different here and there becomes a conflict,
                so nothing is replaced without asking.
              </p>
              <Button
                className="mt-2 text-ink"
                onClick={() =>
                  void change(() => api.acceptRepository(id)).then((done) => {
                    if (done) void synchronize(id);
                  })
                }
              >
                Compare with it again
              </Button>
            </>
          )}
        </div>
      )}
      <h3 className="mt-4 font-semibold">Shared projects</h3>
      {projects.length === 0 && <p className="mt-1 text-muted">None yet.</p>}
      <ul className="mt-1">
        {projects.map((project) => {
          const title = nodes.get(project.id)?.name ?? "";
          return (
            <li key={project.id} className="flex items-center gap-4 py-1">
              <span className="min-w-0 flex-1 truncate">{title}</span>
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  className="accent-accent"
                  aria-label={`Share kept responses of ${title}`}
                  checked={project.share_responses}
                  onChange={(event) => {
                    const share = event.target.checked;
                    void change(() => api.shareResponses(project.id, share));
                  }}
                />
                Also kept responses
              </label>
              <button
                type="button"
                aria-label={`Stop sharing ${title}`}
                className="underline underline-offset-2 hover:text-accent"
                onClick={() => onRemove(project.id)}
              >
                Stop sharing
              </button>
            </li>
          );
        })}
      </ul>
      {free.length > 0 && (
        <select
          aria-label={`Share a project through ${name}`}
          value=""
          className="mt-2 rounded border border-line bg-raised px-2 py-1"
          onChange={(event) => onShare(event.target.value)}
        >
          <option value="" disabled>
            Share a project…
          </option>
          {free.map((node) => (
            <option key={node.id} value={node.id}>
              {node.name}
            </option>
          ))}
        </select>
      )}
    </section>
  );
}
