/**
 * The URL field shows the address together with its enabled query parameters.
 * Text is kept exactly as typed; encoding happens when a request is sent.
 */
import type { Field } from "../api";

const splitFragment = (url: string): [string, string] => {
  const at = url.indexOf("#");
  return at < 0 ? [url, ""] : [url.slice(0, at), url.slice(at)];
};

/** Characters that would end a parameter must be encoded to stay part of it. */
const escapeValue = (text: string) => text.replaceAll("&", "%26").replaceAll("#", "%23");
const escapeName = (text: string) => escapeValue(text).replaceAll("=", "%3D");

export function joinUrl(url: string, query: Field[]): string {
  const [address, fragment] = splitFragment(url);
  const parts = query
    .filter((field) => field.enabled)
    .map(({ name, value }) =>
      value === null ? escapeName(name) : `${escapeName(name)}=${escapeValue(value)}`,
    );
  return address + (parts.length > 0 ? `?${parts.join("&")}` : "") + fragment;
}

/** Splits edited text. Disabled parameters and descriptions are kept. */
export function splitUrl(text: string, previous: Field[]): { url: string; query: Field[] } {
  const [address, fragment] = splitFragment(text);
  const at = address.indexOf("?");
  const url = (at < 0 ? address : address.slice(0, at)) + fragment;
  const parsed = at < 0 ? [] : address.slice(at + 1).split("&");

  const query: Field[] = [];
  let index = 0;
  for (const field of previous) {
    if (!field.enabled) query.push(field);
    else if (index < parsed.length) query.push(parseField(parsed[index++] ?? "", field.description));
  }
  while (index < parsed.length) query.push(parseField(parsed[index++] ?? ""));
  return { url, query };
}

function parseField(text: string, description = ""): Field {
  const at = text.indexOf("=");
  return {
    name: at < 0 ? text : text.slice(0, at),
    value: at < 0 ? null : text.slice(at + 1),
    enabled: true,
    ...(description ? { description } : {}),
  };
}
