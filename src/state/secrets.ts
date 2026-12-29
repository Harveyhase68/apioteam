import * as api from "../api";
import type { SecretOrText } from "../api";
import { inform, reportError } from "./notice";
import { enqueue } from "./queue";

interface Pending {
  text: string;
  apply: (value: SecretOrText) => void;
  timer: ReturnType<typeof setTimeout>;
}

const DELAY_MILLIS = 400;
const pending = new Map<string, Pending>();
let warned = false;

/** Encrypts what was typed after a short pause and passes on the reference. */
export function enterSecret(field: string, text: string, apply: Pending["apply"]) {
  clearTimeout(pending.get(field)?.timer);
  const timer = setTimeout(() => void protect(field).catch(reportError), DELAY_MILLIS);
  pending.set(field, { text, apply, timer });
}

async function protect(field: string) {
  const entry = pending.get(field);
  if (!entry) return;
  clearTimeout(entry.timer);
  pending.delete(field);
  const { value, permanent } = await enqueue(() => api.protectSecret(entry.text));
  // Newer text is already on its way.
  if (!pending.has(field)) entry.apply(value);
  if (!permanent && !warned) {
    warned = true;
    inform("The credential store of this computer is not available. Secrets last until ApiOTeam closes.");
  }
}

/** Finishes everything that was typed, for example before sending. */
export async function secretsEntered() {
  await Promise.all([...pending.keys()].map(protect));
}
