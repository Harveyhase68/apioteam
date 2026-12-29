const colors: Record<string, string> = {
  GET: "text-get",
  POST: "text-post",
  PUT: "text-put",
  PATCH: "text-put",
  DELETE: "text-delete",
};
const short: Record<string, string> = { DELETE: "DEL", OPTIONS: "OPT", CONNECT: "CONN" };

export function Method({ method }: { method: string }) {
  return (
    <span
      title={method}
      className={`shrink-0 truncate font-mono text-[11px] font-semibold ${colors[method] ?? "text-muted"}`}
    >
      {short[method] ?? method}
    </span>
  );
}
