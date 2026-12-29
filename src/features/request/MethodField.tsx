import { useState } from "react";

const methods = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT"];
const CUSTOM = "custom";

/** Characters allowed in an HTTP method (RFC 9110, "token"). */
const forbidden = /[^!#$%&'*+\-.^_`|~0-9A-Za-z]/g;

export function MethodField({ method, onChange }: { method: string; onChange: (method: string) => void }) {
  const [custom, setCustom] = useState(!methods.includes(method));
  const look = "rounded border border-line bg-raised px-2 py-1 font-mono text-xs font-semibold";
  return (
    <>
      <select
        aria-label="Method"
        value={custom || !methods.includes(method) ? CUSTOM : method}
        className={look}
        onChange={(event) => {
          const { value } = event.target;
          setCustom(value === CUSTOM);
          if (value !== CUSTOM) onChange(value);
        }}
      >
        {methods.map((name) => (
          <option key={name}>{name}</option>
        ))}
        <option value={CUSTOM}>Custom…</option>
      </select>
      {(custom || !methods.includes(method)) && (
        <input
          aria-label="Custom method"
          spellCheck={false}
          value={method}
          className={`${look} w-28`}
          onChange={(event) => onChange(event.target.value.replace(forbidden, ""))}
        />
      )}
    </>
  );
}
