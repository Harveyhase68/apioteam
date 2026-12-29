import type { DatabaseInfo, Theme } from "../../api";
import { Button } from "../../components/Button";
import { useApp } from "../../state/app";
import { useTransfer } from "../../state/transfer";
import { BackupSection } from "./BackupSection";
import { ShortcutSettings } from "./ShortcutSettings";
import { StorageSettings } from "./StorageSettings";

const themes: { value: Theme; label: string }[] = [
  { value: "system", label: "Same as system" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

export function SettingsTab({ database }: { database: DatabaseInfo }) {
  const { preferences, setTheme, move, moving, check, openOther } = useApp();
  return (
    <section aria-label="Settings" className="h-full overflow-auto bg-panel px-10 py-6">
      <h1 className="text-xl font-semibold">Settings</h1>

      <fieldset className="mt-6">
        <legend className="font-semibold">Theme</legend>
        <div className="mt-2 flex gap-5">
          {themes.map(({ value, label }) => (
            <label key={value} className="flex items-center gap-2">
              <input
                type="radio"
                name="theme"
                className="accent-accent"
                checked={preferences.theme === value}
                onChange={() => void setTheme(value)}
              />
              {label}
            </label>
          ))}
        </div>
      </fieldset>

      <h2 className="mt-8 font-semibold">Database</h2>
      <p className="mt-1 max-w-[70ch] text-muted">
        Everything you create is stored in this file. When you move it, the contents are copied and verified
        before the new file is used.
      </p>
      <p className="mt-3 font-mono text-xs break-all select-text">{database.path}</p>
      {database.synced_by && (
        <p className="mt-2 max-w-[70ch] text-danger">
          This folder is synchronized by {database.synced_by}, which can damage the database while it is in
          use. Move it to a folder that is not synchronized.
        </p>
      )}
      <div className="mt-3 flex flex-wrap gap-2">
        <Button onClick={() => void move()} disabled={moving}>
          {moving ? "Moving…" : "Move database…"}
        </Button>
        <Button onClick={() => void openOther()} disabled={moving}>
          Open another database…
        </Button>
        <Button onClick={() => void check()} disabled={moving}>
          Check for damage
        </Button>
        <Button onClick={() => void useTransfer.getState().openExport(null)}>Export everything…</Button>
      </div>
      <BackupSection />
      <StorageSettings />
      <ShortcutSettings />
    </section>
  );
}
