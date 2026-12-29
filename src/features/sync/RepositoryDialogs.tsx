import { useEffect, useState, type ComponentProps } from "react";
import * as api from "../../api";
import type { Place, Repository } from "../../api";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { inform, reportError } from "../../state/notice";
import { useSync } from "../../state/sync";

type PlaceType = Place["type"];
const placeNames: Record<PlaceType, string> = {
  github: "GitHub",
  gitlab: "GitLab",
  folder: "Folder or network drive",
};

function TextField({ label, hint, ...props }: ComponentProps<"input"> & { label: string; hint?: string }) {
  return (
    <label className="mt-3 block">
      {label}
      <input
        {...props}
        className="mt-1 w-full rounded border border-line bg-panel px-2 py-1"
        autoComplete="off"
        spellCheck={false}
      />
      {hint && <span className="mt-0.5 block text-muted">{hint}</span>}
    </label>
  );
}

export function ConnectDialog({ onClose }: { onClose: () => void }) {
  const [type, setType] = useState<PlaceType>("github");
  const [path, setPath] = useState("");
  const [program, setProgram] = useState<string | null>(null);
  useEffect(() => void api.syncedBy(path).then(setProgram, reportError), [path]);
  /** The user may know better. */
  const [copied, setCopied] = useState<boolean | null>(null);
  const isCopied = copied ?? program !== null;
  const [repository, setRepository] = useState("");
  const [address, setAddress] = useState("https://gitlab.com");
  const [branch, setBranch] = useState("main");
  const [token, setToken] = useState("");
  const [clientName, setClientName] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => void api.computerName().then(setClientName, reportError), []);

  const target = type === "folder" ? path : repository;
  const complete =
    target.trim() !== "" && (type === "folder" || (branch.trim() !== "" && token.trim() !== ""));
  const place: Place =
    type === "folder"
      ? { type, path, copied: isCopied }
      : type === "github"
        ? { type, repository, branch }
        : { type, address, project: repository, branch };

  const connect = async () => {
    setBusy(true);
    const name = target.trim().split(/[\\/]/).findLast(Boolean) ?? "Repository";
    const done = await useSync.getState().change(async () => {
      const { id, public: isPublic } = await api.connectRepository({
        name,
        place,
        token: type === "folder" ? null : token,
        client_name: clientName,
      });
      if (isPublic) {
        inform("Connected. This repository is public: everybody can read what you synchronize with it.");
      } else {
        inform("Connected. Choose which projects to share.");
      }
      // Shows what is already there.
      void useSync
        .getState()
        .load()
        .then(() => useSync.getState().synchronize(id));
    });
    if (done) onClose();
    else setBusy(false);
  };
  const chooseFolder = async () => {
    const chosen = await api.chooseFolder("Choose the folder of the repository");
    if (chosen) setPath(chosen);
  };

  return (
    <Dialog
      title="Connect a repository"
      onCancel={onClose}
      actions={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button look="primary" disabled={!complete || busy} onClick={() => void connect()}>
            {busy ? "Connecting…" : "Connect"}
          </Button>
        </>
      }
    >
      <fieldset className="flex flex-wrap gap-5">
        <legend className="sr-only">Where</legend>
        {(Object.keys(placeNames) as PlaceType[]).map((value) => (
          <label key={value} className="flex items-center gap-2">
            <input
              type="radio"
              name="place"
              className="accent-accent"
              checked={type === value}
              onChange={() => setType(value)}
            />
            {placeNames[value]}
          </label>
        ))}
      </fieldset>
      {type === "folder" ? (
        <>
          <div className="flex items-end gap-2">
            <div className="flex-1">
              <TextField label="Folder" value={path} onChange={(event) => setPath(event.target.value)} />
            </div>
            <Button onClick={() => void chooseFolder()}>Choose…</Button>
          </div>
          <p className="mt-2 text-muted">Use an empty folder, or one that others already synchronize with.</p>
          <label className="mt-3 flex items-start gap-2">
            <input
              type="checkbox"
              className="mt-1 accent-accent"
              checked={isCopied}
              onChange={(event) => setCopied(event.target.checked)}
            />
            <span>
              {program ?? "A program like OneDrive, Dropbox, Google Drive or iCloud"} copies this folder to
              other computers
              <span className="block text-muted">
                Changes then arrive later. If two people change the same item in the meantime, one version can
                end up in the trash. GitHub, GitLab or a network drive suit teams better.
              </span>
            </span>
          </label>
        </>
      ) : (
        <>
          {type === "gitlab" && (
            <TextField label="Server" value={address} onChange={(event) => setAddress(event.target.value)} />
          )}
          <TextField
            label={type === "github" ? "Repository" : "Project"}
            placeholder={type === "github" ? "owner/name" : "group/name"}
            hint="Create an empty, private one there first."
            value={repository}
            onChange={(event) => setRepository(event.target.value)}
          />
          <TextField label="Branch" value={branch} onChange={(event) => setBranch(event.target.value)} />
          <TextField
            label="Access token"
            type="password"
            hint={
              type === "github"
                ? "A fine-grained token for this repository with write access to “Contents”."
                : "A project access token with the scope “api” and the role Developer or higher."
            }
            value={token}
            onChange={(event) => setToken(event.target.value)}
          />
          <p className="mt-3 text-muted">
            The token is stored encrypted on this computer. Deleted items stay visible in the Git history.
          </p>
        </>
      )}
      <TextField
        label="Name of this computer"
        hint="Everybody with access to the repository can see it."
        value={clientName}
        onChange={(event) => setClientName(event.target.value)}
      />
    </Dialog>
  );
}

export function RepositoryDialog({ repository, onClose }: { repository: Repository; onClose: () => void }) {
  const [name, setName] = useState(repository.name);
  const [clientName, setClientName] = useState(repository.client_name);
  const [automatic, setAutomatic] = useState(repository.automatic);
  const [token, setToken] = useState("");
  const save = async () => {
    const settings = { name, client_name: clientName, automatic, token: token || null };
    if (await useSync.getState().change(() => api.updateRepository(repository.id, settings))) onClose();
  };
  return (
    <Dialog
      title={`Settings of “${repository.name}”`}
      onCancel={onClose}
      actions={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button look="primary" disabled={name.trim() === ""} onClick={() => void save()}>
            Save
          </Button>
        </>
      }
    >
      <TextField label="Name" value={name} onChange={(event) => setName(event.target.value)} />
      <TextField
        label="Name of this computer"
        hint="Everybody with access to the repository can see it."
        value={clientName}
        onChange={(event) => setClientName(event.target.value)}
      />
      {repository.place.type !== "folder" && (
        <TextField
          label="New access token"
          type="password"
          hint="Leave empty to keep the current one."
          value={token}
          onChange={(event) => setToken(event.target.value)}
        />
      )}
      <label className="mt-3 flex items-center gap-2">
        <input
          type="checkbox"
          className="accent-accent"
          checked={automatic}
          onChange={(event) => setAutomatic(event.target.checked)}
        />
        Synchronize after every saved change and every few minutes
      </label>
    </Dialog>
  );
}
