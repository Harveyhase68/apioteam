import { useEffect, useState } from "react";
import * as api from "../../api";
import type { DefaultHeader, RequestContent } from "../../api";
import { reportError } from "../../state/notice";

/** What is sent without being written down, and how to change it. */
export function DefaultHeaders({
  request,
  content,
  onChange,
}: {
  request: string;
  content: RequestContent;
  onChange: (field: string, change: Partial<RequestContent>) => void;
}) {
  const [headers, setHeaders] = useState<DefaultHeader[]>([]);
  useEffect(() => {
    let current = true;
    api.defaultHeaders(request, content).then((next) => current && setHeaders(next), reportError);
    return () => {
      current = false;
    };
  }, [request, content]);

  const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
  const toggle = (name: string, use: boolean) => {
    const removed = content.settings.removed_default_headers.filter((other) => !same(other, name));
    if (!use) removed.push(name);
    onChange("default_headers", { settings: { ...content.settings, removed_default_headers: removed } });
  };
  const override = ({ name, value }: DefaultHeader) =>
    onChange("headers", { headers: [...content.headers, { name, value: value ?? "", enabled: true }] });

  return (
    <>
      <h3 className="mt-5 mb-1 font-semibold">Added automatically</h3>
      <table aria-label="Default headers" className="w-full table-fixed border-collapse">
        <tbody>
          {headers.map((header) => {
            const { name, value, removable, source, state } = header;
            const active = state === "active";
            return (
              <tr key={`${source} ${name}`} className={active ? "" : "text-muted"}>
                <td className="w-8 border border-line text-center">
                  <input
                    type="checkbox"
                    aria-label={`Send ${name}`}
                    title={
                      removable
                        ? undefined
                        : source === "authentication"
                          ? "Change this under Authentication."
                          : "Always sent. You can replace the value."
                    }
                    className="align-middle accent-accent"
                    checked={active}
                    disabled={!removable || state === "replaced"}
                    onChange={(event) => toggle(name, event.target.checked)}
                  />
                </td>
                <td
                  className={`w-[30%] border border-line px-2 py-1 font-mono text-xs ${active ? "" : "line-through"}`}
                >
                  {name}
                </td>
                <td className="border border-line px-2 py-1 font-mono text-xs break-all">
                  {state === "replaced"
                    ? "Replaced by your header"
                    : (value ??
                      (source === "authentication" ? "From Authentication" : "Calculated when sending"))}
                  {source === "project" && state !== "replaced" && (
                    <span className="font-sans text-muted"> from the project</span>
                  )}
                </td>
                <td className="w-24 border border-line text-center">
                  {active && source !== "authentication" && (
                    <button
                      type="button"
                      aria-label={`Replace ${name}`}
                      className="underline underline-offset-2 hover:text-accent"
                      onClick={() => override(header)}
                    >
                      Replace
                    </button>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </>
  );
}
