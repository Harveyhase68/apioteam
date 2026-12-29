import { useEffect, useMemo, useState } from "react";
import * as api from "../api";
import type { Scope, Variable } from "../api";
import { useLibrary } from "./library";
import { reportError } from "./notice";
import { enqueue } from "./queue";

export interface KnownVariable extends Variable {
  origin: "collection" | "project";
}

/** A piece of text; `name` is set if it is a variable. */
export interface TextPart {
  text: string;
  start: number;
  name?: string;
}

export const pattern = /\{\{\s*([\p{L}\p{N}_.-]+)\s*\}\}/gu;

/** Only for display; the backend replaces the variables. */
export function splitVariables(text: string): TextPart[] {
  const parts: TextPart[] = [];
  let end = 0;
  for (const match of text.matchAll(pattern)) {
    if (match.index > end) parts.push({ text: text.slice(end, match.index), start: end });
    parts.push({ text: match[0], start: match.index, name: match[1] });
    end = match.index + match[0].length;
  }
  if (end < text.length) parts.push({ text: text.slice(end), start: end });
  return parts;
}

/** Variables an item can use, by name. Those of the collection win. */
export function useVariables(id: string): Map<string, KnownVariable> {
  const [scope, setScope] = useState<Scope | null>(null);
  // The containers change when they are edited, saved or moved.
  const nodes = useLibrary((state) => state.nodes);
  const own = useLibrary((state) => {
    const content = state.editing[id]?.content;
    return content && content.kind !== "request" ? content : null;
  });
  useEffect(() => {
    let current = true;
    enqueue(() => api.scope(id)).then((next) => current && setScope(next), reportError);
    return () => {
      current = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- see above
  }, [id, nodes]);
  return useMemo(() => {
    const known = new Map<string, KnownVariable>();
    const add = (variables: Variable[], origin: KnownVariable["origin"]) => {
      // The first one with a name counts.
      for (const variable of variables.toReversed()) known.set(variable.name.trim(), { ...variable, origin });
    };
    add(scope?.project ?? [], "project");
    add(scope?.collection ?? [], "collection");
    if (own) add(own.variables, own.kind === "project" ? "project" : "collection");
    return known;
  }, [scope, own]);
}
