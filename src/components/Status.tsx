import type { ResponseInfo } from "../api";

const reasons: Record<number, string> = {
  200: "OK",
  201: "Created",
  202: "Accepted",
  204: "No Content",
  206: "Partial Content",
  301: "Moved Permanently",
  302: "Found",
  303: "See Other",
  304: "Not Modified",
  307: "Temporary Redirect",
  308: "Permanent Redirect",
  400: "Bad Request",
  401: "Unauthorized",
  403: "Forbidden",
  404: "Not Found",
  405: "Method Not Allowed",
  406: "Not Acceptable",
  408: "Request Timeout",
  409: "Conflict",
  410: "Gone",
  413: "Content Too Large",
  415: "Unsupported Media Type",
  418: "I'm a Teapot",
  422: "Unprocessable Content",
  429: "Too Many Requests",
  500: "Internal Server Error",
  501: "Not Implemented",
  502: "Bad Gateway",
  503: "Service Unavailable",
  504: "Gateway Timeout",
};

const outcomes = { completed: "", partial: "Incomplete", cancelled: "Cancelled", failed: "Failed" };

/** Status code, or how the attempt ended if there was none. */
export function Status({ response, long = false }: { response: ResponseInfo; long?: boolean }) {
  const { status, outcome } = response;
  const color = status === null || status >= 400 ? "text-danger" : status >= 300 ? "text-put" : "text-get";
  const reason = status !== null && long ? reasons[status] : undefined;
  return (
    <span className={`font-semibold whitespace-nowrap ${color}`}>
      {[status, reason].filter(Boolean).join(" ")}
      {outcome !== "completed" &&
        ` ${status === null ? outcomes[outcome] : `(${outcomes[outcome].toLowerCase()})`}`}
    </span>
  );
}
