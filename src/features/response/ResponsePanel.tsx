import { useEffect, useState } from "react";
import type { HeaderEntry, Progress, ResponseInfo } from "../../api";
import { NameDialog } from "../../components/NameDialog";
import { SectionTabs } from "../../components/SectionTabs";
import { Status } from "../../components/Status";
import { useApp } from "../../state/app";
import { formatBytes, formatDuration } from "../../state/format";
import { shownResponse, useResponses } from "../../state/responses";
import { comboFor } from "../../state/shortcuts";
import { BodyViewer } from "./BodyViewer";

export function ResponsePanel({ request }: { request: string }) {
  const response = useResponses((state) => shownResponse(state, request));
  const running = useResponses((state) => state.running[request]);
  const loaded = useResponses((state) => state.histories[request] !== undefined);
  const sendCombo = useApp((state) => comboFor("send", state.preferences.shortcuts));
  if (running) return <Running since={running.since} progress={running.progress} />;
  if (response) return <Response key={response.id} response={response} />;
  return (
    <section aria-label="Response" className="p-3 text-muted">
      {loaded && `The response appears here. Send with ${sendCombo}.`}
    </section>
  );
}

function Running({ since, progress }: { since: number; progress: Progress }) {
  const [now, setNow] = useState(since);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 100);
    return () => clearInterval(timer);
  }, []);
  return (
    <section aria-label="Response" className="p-3 text-muted">
      {progress.received > 0
        ? `Receiving, ${formatBytes(progress.received)}`
        : progress.sent > 0
          ? `Sending, ${formatBytes(progress.sent)}`
          : "Waiting for the response"}
      , {((now - since) / 1000).toFixed(1)} s
    </section>
  );
}

type Section = "body" | "headers" | "request" | "timing";

function Response({ response }: { response: ResponseInfo }) {
  const [section, setSection] = useState<Section>("body");
  const [naming, setNaming] = useState(false);
  const rename = useResponses((state) => state.rename);
  const { name, request_id: request } = response;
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
        <span className="flex-1" />
        {name && <strong className="font-semibold">{name}</strong>}
        <button type="button" className="underline underline-offset-2" onClick={() => setNaming(true)}>
          {name ? "Rename" : "Keep…"}
        </button>
        {name && (
          <button
            type="button"
            className="underline underline-offset-2"
            onClick={() => void rename(request, response.id, null)}
          >
            Return to history
          </button>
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
          { id: "timing", label: "Timing" },
        ]}
      />
      <div className="min-h-0 flex-1 overflow-auto">
        {section === "body" && <BodyViewer response={response} />}
        {section === "headers" && <HeaderList headers={response.headers} />}
        {section === "request" && <Sent response={response} />}
        {section === "timing" && <Times response={response} />}
      </div>
      {naming && (
        <NameDialog
          title="Keep this response"
          action="Keep"
          initial={name ?? ""}
          onCancel={() => setNaming(false)}
          onDone={(next) => {
            setNaming(false);
            void rename(request, response.id, next);
          }}
        />
      )}
    </section>
  );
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

function Times({ response }: { response: ResponseInfo }) {
  const { total_us: total, first_byte_us: first } = response.timing;
  const rows: [string, string][] = [
    ["Until the response began", first === null ? "–" : formatDuration(first)],
    ["Receiving the body", first === null ? "–" : formatDuration(total - first)],
    ["Total", formatDuration(total)],
    ["Transferred", formatBytes(response.wire_size)],
    ["Size after decompression", formatBytes(response.body_size)],
  ];
  return (
    <table>
      <tbody>
        {rows.map(([name, value]) => (
          <tr key={name}>
            <th scope="row" className="px-3 py-1 text-left font-normal text-muted">
              {name}
            </th>
            <td className="px-3 py-1 text-right">{value}</td>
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
