import type { ReactNode } from "react";
import type { RequestContent } from "../../api";

type Settings = RequestContent["settings"];

export function RequestSettings({
  settings,
  onChange,
}: {
  settings: Settings;
  onChange: (field: string, settings: Settings) => void;
}) {
  const change = (part: Partial<Settings>) =>
    onChange(`settings.${Object.keys(part).join()}`, { ...settings, ...part });
  return (
    <div className="flex max-w-[60ch] flex-col gap-3">
      <Switch
        label="Follow redirects"
        checked={settings.follow_redirects ?? true}
        onChange={(checked) => change({ follow_redirects: checked ? null : false })}
      />
      <Switch
        label="Check the server's certificate"
        checked={settings.verify_tls ?? true}
        onChange={(checked) => change({ verify_tls: checked ? null : false })}
      >
        {settings.verify_tls === false && (
          <span className="text-danger">Anyone on the network could read or change this request.</span>
        )}
      </Switch>
      <Switch
        label="Send {{…}} in the body unchanged"
        checked={settings.literal_body}
        onChange={(checked) => change({ literal_body: checked })}
      />
      <label className="flex items-center gap-2">
        Time limit in milliseconds
        <input
          inputMode="numeric"
          placeholder="None"
          value={settings.timeout_ms ?? ""}
          className="w-28 rounded border border-line bg-raised px-2 py-1"
          onChange={(event) => {
            const digits = event.target.value.replace(/\D/g, "").slice(0, 9);
            change({ timeout_ms: digits === "" ? null : Number(digits) });
          }}
        />
      </label>
    </div>
  );
}

function Switch({
  label,
  checked,
  onChange,
  children,
}: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  children?: ReactNode;
}) {
  return (
    <div>
      <label className="flex items-center gap-2">
        <input
          type="checkbox"
          className="accent-accent"
          checked={checked}
          onChange={(event) => onChange(event.target.checked)}
        />
        {label}
      </label>
      {children && <p className="mt-0.5 ml-5">{children}</p>}
    </div>
  );
}
