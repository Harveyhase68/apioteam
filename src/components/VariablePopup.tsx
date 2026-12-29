import { useRef, useState } from "react";
import type { SecretOrText } from "../api";
import { useLibrary } from "../state/library";
import { secretsEntered } from "../state/secrets";
import { pathTo } from "../state/tree";
import type { KnownVariable } from "../state/variables";
import { Button } from "./Button";
import { SecretInput } from "./SecretInput";

const isSecret = (value: SecretOrText) => typeof value !== "string";

/** Shows a variable where it is used, and changes or creates it. */
export function VariablePopup({
  item,
  name,
  known,
  onDone,
}: {
  item: string;
  name: string;
  known: KnownVariable | undefined;
  onDone: () => void;
}) {
  const nodes = useLibrary((state) => state.nodes);
  const setVariable = useLibrary((state) => state.setVariable);
  const [value, setValue] = useState<SecretOrText>(known?.value ?? "");
  /** Encrypting finishes after the last rendering. */
  const latest = useRef(value);
  const change = (next: SecretOrText) => {
    latest.current = next;
    setValue(next);
  };
  const [secret, setSecret] = useState(known ? isSecret(known.value) : false);
  const [project, collection] = pathTo(nodes, item);
  const places = [collection, project].filter((place) => place !== undefined);
  const origin = known ? places.find((place) => place.kind === known.origin) : undefined;

  const save = async (place: string, remove = false) => {
    if (secret) await secretsEntered();
    void setVariable(place, name, remove ? null : latest.current);
    onDone();
  };

  return (
    <section aria-label={`Variable ${name}`} className="flex w-80 flex-col gap-2 px-3 py-2">
      <p>
        <strong className="font-mono text-xs">{name}</strong>{" "}
        <span className="text-muted">{origin ? `from “${origin.name}”` : "has no value yet"}</span>
      </p>
      {secret ? (
        <SecretInput label="Value" value={value} onChange={change} />
      ) : (
        <input
          aria-label="Value"
          spellCheck={false}
          value={typeof value === "string" ? value : ""}
          className="w-full rounded border border-line bg-panel px-2 py-1 font-mono text-xs"
          onChange={(event) => change(event.target.value)}
        />
      )}
      {!known && (
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            className="accent-accent"
            checked={secret}
            onChange={(event) => {
              setSecret(event.target.checked);
              change("");
            }}
          />
          Secret
        </label>
      )}
      <div className="flex flex-wrap gap-2">
        {origin && (
          <Button look="primary" onClick={() => void save(origin.id)}>
            Save
          </Button>
        )}
        {places
          .filter((place) => !origin || (place.kind === "collection" && place !== origin))
          .map((place) => (
            <Button key={place.id} onClick={() => void save(place.id)}>
              {origin ? `Override in “${place.name}”` : `Add to “${place.name}”`}
            </Button>
          ))}
        {origin && (
          <Button look="danger" onClick={() => void save(origin.id, true)}>
            Delete
          </Button>
        )}
      </div>
    </section>
  );
}
