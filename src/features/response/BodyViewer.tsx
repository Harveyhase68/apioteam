import { useCallback, useEffect, useState } from "react";
import * as api from "../../api";
import type { BodyKind, BodyView, ResponseInfo } from "../../api";
import { Button } from "../../components/Button";
import { Code } from "../../components/Code";
import { HexView } from "../../components/HexView";
import { formatBytes } from "../../state/format";
import { inform, reportError } from "../../state/notice";

type Mode = "formatted" | "preview" | "raw" | "hex";
const modeNames: Record<Mode, string> = {
  formatted: "Formatted",
  preview: "Preview",
  raw: "Raw",
  hex: "HEX",
};

const kindNames: Record<BodyKind, string> = {
  json: "JSON",
  xml: "XML",
  html: "HTML",
  css: "CSS",
  javascript: "JavaScript",
  yaml: "YAML",
  markdown: "Markdown",
  text: "Text",
  image: "Image",
  binary: "Binary data",
};

function modesOf(view: BodyView): Mode[] {
  if (view.kind === "image") return ["preview", "hex"];
  if (view.kind === "binary") return ["hex"];
  if (view.kind === "html" || view.kind === "markdown") return ["raw", "preview", "hex"];
  return view.formatted === null ? ["raw", "hex"] : ["formatted", "raw", "hex"];
}

export function BodyViewer({ response }: { response: ResponseInfo }) {
  const [view, setView] = useState<BodyView | null>(null);
  const [chosen, setChosen] = useState<Mode | null>(null);
  const { id, body_size: size } = response;
  const empty = size === 0;
  const load = useCallback(
    (offset: number, whole = false) => api.viewResponse(id, offset, whole).then(setView, reportError),
    [id],
  );
  useEffect(() => {
    if (!empty) void load(0);
  }, [load, empty]);

  if (empty) {
    const text = response.status === null ? "There was no response." : "The response has no body.";
    return <p className="p-3 text-muted">{text}</p>;
  }
  if (!view) return null;

  const modes = modesOf(view);
  const mode = chosen && modes.includes(chosen) ? chosen : modes[0]!;
  const text = mode === "formatted" ? (view.formatted ?? view.text) : view.text;
  const inParts = view.offset > 0 || view.next !== null;

  const save = async () => {
    try {
      const path = await api.chooseFileToSave(fileName(response));
      if (!path) return;
      await api.saveResponseBody(id, path);
      inform(`Saved to ${path}`);
    } catch (error) {
      reportError(error);
    }
  };
  const copy = () => navigator.clipboard.writeText(text).then(() => inform("Body copied."), reportError);

  return (
    <div className="flex h-full flex-col">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2 px-3 py-2">
        <fieldset aria-label="Show as" className="flex rounded border border-line bg-raised">
          {modes.map((name) => (
            <button
              key={name}
              type="button"
              aria-pressed={mode === name}
              className="px-2.5 py-1 -outline-offset-2 not-first:border-l not-first:border-line hover:bg-hover aria-pressed:bg-selected"
              onClick={() => setChosen(name)}
            >
              {modeNames[name]}
            </button>
          ))}
        </fieldset>
        <span className="flex-1 text-muted">{kindNames[view.kind]}</span>
        {(mode === "formatted" || mode === "raw") && !inParts && (
          <Button onClick={() => void copy()}>Copy</Button>
        )}
        <Button onClick={() => void save()}>Save to file…</Button>
      </div>
      {inParts && mode === "raw" && <Parts view={view} size={size} load={load} />}
      <div className="min-h-0 flex-1">
        {(mode === "formatted" || mode === "raw") && (
          <Code label="Response body" value={text} language={view.kind} />
        )}
        {mode === "hex" && <Bytes id={id} size={size} />}
        {mode === "preview" &&
          (view.kind === "image" ? (
            <div className="h-full overflow-auto p-3">
              <img
                src={api.contentUrl("image", id)}
                alt="Response"
                className="max-w-full bg-[repeating-conic-gradient(var(--line)_0_25%,transparent_0_50%)] bg-size-[16px_16px]"
              />
            </div>
          ) : (
            <Page id={id} />
          ))}
      </div>
    </div>
  );
}

/** Moves through a text that is too long to be shown at once. */
function Parts({
  view,
  size,
  load,
}: {
  view: BodyView;
  size: number;
  load: (offset: number, whole?: boolean) => Promise<void>;
}) {
  const [previous, setPrevious] = useState<number[]>([]);
  return (
    <div className="flex flex-wrap items-center gap-2 px-3 pb-2">
      <span className="text-muted">
        {formatBytes(view.offset)} to {formatBytes(view.next ?? size)} of {formatBytes(size)}
      </span>
      <Button
        disabled={previous.length === 0}
        onClick={() => {
          void load(previous.at(-1) ?? 0);
          setPrevious(previous.slice(0, -1));
        }}
      >
        Previous part
      </Button>
      <Button
        disabled={view.next === null}
        onClick={() => {
          setPrevious([...previous, view.offset]);
          if (view.next !== null) void load(view.next);
        }}
      >
        Next part
      </Button>
      {view.whole_possible && <Button onClick={() => void load(0, true)}>Show everything</Button>}
    </div>
  );
}

function Bytes({ id, size }: { id: string; size: number }) {
  const read = useCallback((offset: number, length: number) => api.readResponse(id, offset, length), [id]);
  return <HexView size={size} read={read} />;
}

/** The page cannot run scripts, and loads nothing from the network unless the user wants it. */
function Page({ id }: { id: string }) {
  const [external, setExternal] = useState(false);
  return (
    <div className="flex h-full flex-col">
      {!external && (
        <p className="px-3 pb-2 text-muted">
          Images and styles from the network are not loaded.{" "}
          <button type="button" className="underline underline-offset-2" onClick={() => setExternal(true)}>
            Load them
          </button>
        </p>
      )}
      <iframe
        key={String(external)}
        title="Preview"
        sandbox=""
        referrerPolicy="no-referrer"
        src={api.contentUrl("page", id) + (external ? "?external" : "")}
        className="min-h-0 w-full flex-1 bg-white"
      />
    </div>
  );
}

/** From the address, with an ending that fits the content. */
function fileName(response: ResponseInfo): string {
  const path = response.sent.url.split(/[?#]/)[0] ?? "";
  const last =
    path
      .split("/")
      .slice(3)
      .pop()
      ?.replace(/[^\w.-]/g, "_") || "response";
  if (/\.\w+$/.test(last)) return last;
  const type = response.content_type?.split(";")[0]?.trim() ?? "";
  const ending = type.startsWith("text/plain")
    ? "txt"
    : /(json|xml|html|png|jpeg|gif|pdf|csv|zip|yaml|markdown|css|javascript)$/.exec(type)?.[1];
  return `${last}.${ending ?? "bin"}`;
}
