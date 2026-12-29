import { useEffect, useState } from "react";
import * as api from "../../api";
import type { BodyView, HeaderEntry, ResponseInfo } from "../../api";
import { Button } from "../../components/Button";
import { SectionTabs } from "../../components/SectionTabs";
import { Status } from "../../components/Status";
import { useApp } from "../../state/app";
import { formatBytes, formatDuration } from "../../state/format";
import { inform, reportError } from "../../state/notice";
import { shownResponse, useResponses } from "../../state/responses";
import { comboFor } from "../../state/shortcuts";

export function ResponsePanel({ request }: { request: string }) {
  const response = useResponses((state) => shownResponse(state, request));
  const running = useResponses((state) => state.running[request]);
  const loaded = useResponses((state) => state.histories[request] !== undefined);
  const sendCombo = useApp((state) => comboFor("send", state.preferences.shortcuts));
  if (running) return <Running since={running.since} bytes={running.bytes} />;
  if (response) return <Response key={response.id} response={response} />;
  return (
    <section aria-label="Response" className="p-3 text-muted">
      {loaded && `The response appears here. Send with ${sendCombo}.`}
    </section>
  );
}

function Running({ since, bytes }: { since: number; bytes: number }) {
  const [now, setNow] = useState(since);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 100);
    return () => clearInterval(timer);
  }, []);
  return (
    <section aria-label="Response" className="p-3 text-muted">
      {bytes > 0 ? `Receiving, ${formatBytes(bytes)}` : "Waiting for the response"},{" "}
      {((now - since) / 1000).toFixed(1)} s
    </section>
  );
}

type Section = "body" | "headers" | "request";

function Response({ response }: { response: ResponseInfo }) {
  const [section, setSection] = useState<Section>("body");
  return (
    <section aria-label="Response" className="flex h-full flex-col">
      <div className="flex flex-wrap items-baseline gap-x-4 gap-y-1 p-3 pb-2">
        <Status response={response} long />
        {response.status !== null && (
          <>
            <span title="From sending the request to the last byte">
              {formatDuration(response.timing.total_us)}
            </span>
            <span title={`${formatBytes(response.wire_size)} transferred`}>
              {formatBytes(response.body_size)}
            </span>
            <span className="text-muted">{response.http_version}</span>
          </>
        )}
      </div>
      {response.error && (
        <p role="alert" className="px-3 pb-2 break-words text-danger select-text">
          {response.error}
        </p>
      )}
      <SectionTabs
        label="Parts of the response"
        active={section}
        onChange={setSection}
        sections={[
          { id: "body", label: "Body" },
          { id: "headers", label: "Headers", count: response.headers.length },
          { id: "request", label: "Sent request" },
        ]}
      />
      <div className="min-h-0 flex-1 overflow-auto">
        {section === "body" && <BodyPart response={response} />}
        {section === "headers" && <HeaderList headers={response.headers} />}
        {section === "request" && <Sent response={response} />}
      </div>
    </section>
  );
}

function BodyPart({ response }: { response: ResponseInfo }) {
  const [view, setView] = useState<BodyView | null>(null);
  const [formatted, setFormatted] = useState(true);
  const empty = response.body_size === 0;
  useEffect(() => {
    let current = true;
    if (!empty) api.viewResponse(response.id).then((next) => current && setView(next), reportError);
    return () => {
      current = false;
    };
  }, [response.id, empty]);

  if (empty)
    return (
      <p className="p-3 text-muted">
        {response.status === null ? "There was no response." : "The response has no body."}
      </p>
    );
  if (!view) return null;

  const save = async () => {
    try {
      const path = await api.chooseFileToSave(fileName(response));
      if (!path) return;
      await api.saveResponseBody(response.id, path);
      inform(`Saved to ${path}`);
    } catch (error) {
      reportError(error);
    }
  };
  const copy = () => {
    navigator.clipboard.writeText(view.text).then(() => inform("Body copied."), reportError);
  };
  const text = formatted && view.formatted !== null ? view.formatted : view.text;

  return (
    <div className="flex h-full flex-col">
      <div className="flex flex-wrap items-center gap-2 px-3 py-2">
        {view.formatted !== null && (
          <label className="mr-2 flex items-center gap-1.5">
            <input
              type="checkbox"
              className="accent-accent"
              checked={formatted}
              onChange={(event) => setFormatted(event.target.checked)}
            />
            Formatted
          </label>
        )}
        {view.kind !== "binary" && !view.truncated && <Button onClick={copy}>Copy</Button>}
        <Button onClick={() => void save()}>Save to file…</Button>
        {view.truncated && view.kind !== "binary" && (
          <span className="text-muted">Only the first megabyte is shown.</span>
        )}
      </div>
      {view.kind === "binary" ? (
        <p className="px-3 text-muted">Binary data. Save it to a file to open it.</p>
      ) : (
        <pre
          // oxlint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- lets the keyboard scroll and select
          tabIndex={0}
          aria-label="Response body"
          className="min-h-0 flex-1 overflow-auto px-3 pb-3 font-mono text-xs break-words whitespace-pre-wrap -outline-offset-2 select-text"
        >
          {text}
        </pre>
      )}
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
  const ending = /^text\/plain/.test(type)
    ? "txt"
    : /(json|xml|html|png|jpeg|gif|pdf|csv|zip)$/.exec(type)?.[1];
  return `${last}.${ending ?? "bin"}`;
}

function HeaderList({ headers }: { headers: HeaderEntry[] }) {
  return (
    <table className="w-full select-text">
      <tbody>
        {headers.map((header, index) => (
          // oxlint-disable-next-line react/no-array-index-key -- a fixed list; duplicates are allowed
          <tr key={index} className="border-b border-line align-top">
            <th scope="row" className="w-[35%] px-3 py-1 text-left font-mono text-xs font-normal text-muted">
              {header.name}
            </th>
            <td className="px-3 py-1 font-mono text-xs break-all">{header.value}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Sent({ response }: { response: ResponseInfo }) {
  const { sent } = response;
  return (
    <>
      <p className="px-3 py-2 font-mono text-xs break-all select-text">
        {sent.method} {sent.url}
      </p>
      {sent.redirects?.map((redirect, index) => (
        // oxlint-disable-next-line react/no-array-index-key -- a fixed list; loops repeat addresses
        <p key={index} className="px-3 pb-1 break-all text-muted">
          Redirected with {redirect.status} from {redirect.from}
        </p>
      ))}
      <HeaderList headers={sent.headers} />
    </>
  );
}
