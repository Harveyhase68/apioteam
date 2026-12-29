import { useEffect, useId, useState } from "react";
import * as api from "../api";
import type { SecretOrText } from "../api";
import { reportError } from "../state/notice";
import { enterSecret } from "../state/secrets";

/**
 * A field for a password or token. What is typed gets encrypted; the item only
 * keeps a reference. `{{variables}}` stay readable.
 */
export function SecretInput({
  label,
  value,
  onChange,
  multiline = false,
  bare = false,
}: {
  label: string;
  value: SecretOrText;
  onChange: (value: SecretOrText) => void;
  multiline?: boolean;
  /** Without a frame, for use in a table. */
  bare?: boolean;
}) {
  const field = useId();
  const reference = typeof value === "string" ? null : value.secret_ref;
  /** What the user typed or asked to see; `null` while the value stays hidden. */
  const [typed, setTyped] = useState<{ text: string; reference: string | null } | null>(null);
  const [shown, setShown] = useState(false);
  /** The reference whose value this computer does not have. */
  const [absent, setAbsent] = useState<string | null>(null);
  const missing = reference !== null && absent === reference;
  // Undo or another tab may have changed the value.
  const text = typed ? typed.text : typeof value === "string" ? value : "";

  useEffect(() => {
    let current = true;
    if (reference) {
      api
        .revealSecret(reference)
        .then((found) => current && setAbsent(found === null ? reference : null), reportError);
    }
    return () => {
      current = false;
    };
  }, [reference]);

  const type = (next: string) => {
    setTyped({ text: next, reference });
    enterSecret(field, next, onChange);
  };
  const toggle = () => {
    setShown(!shown);
    if (!shown && reference && !typed) {
      api
        .revealSecret(reference)
        .then((found) => found !== null && setTyped({ text: found, reference }), reportError);
    }
    if (shown) setTyped(null);
  };
  const visible = shown || /^\s*\{\{[^{}]*\}?\}?\s*$/.test(text);
  const shared = {
    "aria-label": label,
    spellCheck: false,
    autoComplete: "off",
    value: text,
    placeholder: missing ? "Needs a value on this computer" : reference ? "Stored encrypted" : undefined,
    className: `min-w-0 flex-1 bg-transparent px-2 py-1 font-mono text-xs ${bare ? "-outline-offset-2" : ""} ${missing ? "placeholder:text-danger" : ""}`,
  };
  return (
    <span className={`flex items-start ${bare ? "" : "rounded border border-line bg-raised"}`}>
      {multiline && (visible || text === "") ? (
        <textarea {...shared} rows={5} onChange={(event) => type(event.target.value)} />
      ) : (
        <input
          {...shared}
          type={visible ? "text" : "password"}
          onChange={(event) => type(event.target.value)}
        />
      )}
      {(text !== "" || (reference && !missing)) && (
        <button type="button" className="px-2 py-1 text-muted hover:text-ink" onClick={toggle}>
          {shown ? "Hide" : "Show"}
        </button>
      )}
    </span>
  );
}
