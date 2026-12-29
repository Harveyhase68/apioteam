import { useEffect, useState } from "react";
import { useApp } from "../../state/app";
import {
  comboFor,
  comboOf,
  commandNames,
  commands,
  duplicates,
  isUsable,
  type Command,
} from "../../state/shortcuts";

export function ShortcutSettings() {
  const custom = useApp((state) => state.preferences.shortcuts);
  const setShortcuts = useApp((state) => state.setShortcuts);
  const [recording, setRecording] = useState<Command | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const shared = duplicates(custom);

  useEffect(() => {
    if (!recording) return;
    // Capturing keeps the pressed combination from running its command.
    const listener = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopImmediatePropagation();
      const combo = comboOf(event);
      if (!combo) return;
      if (combo === "Escape") return setRecording(null);
      if (!isUsable(combo))
        return setProblem(`${combo} is needed for typing or editing. Choose another one.`);
      const { [recording]: _old, ...others } = custom;
      void setShortcuts(combo === commands[recording].combo ? others : { ...others, [recording]: combo });
      setProblem(null);
      setRecording(null);
    };
    window.addEventListener("keydown", listener, true);
    return () => window.removeEventListener("keydown", listener, true);
  }, [recording, custom, setShortcuts]);

  return (
    <>
      <h2 className="mt-8 font-semibold">Keyboard shortcuts</h2>
      <table className="mt-2">
        <tbody>
          {commandNames.map((command) => (
            <tr key={command}>
              <th scope="row" className="py-0.5 pr-8 text-left font-normal">
                {commands[command].label}
              </th>
              <td>
                <button
                  type="button"
                  aria-label={`Change shortcut for ${commands[command].label}, ${comboFor(command, custom)}`}
                  className="min-w-36 rounded border border-line bg-raised px-2 py-0.5 text-left hover:border-muted"
                  onClick={() => {
                    setProblem(null);
                    setRecording(recording === command ? null : command);
                  }}
                  onBlur={() => setRecording(null)}
                >
                  {recording === command ? "Press keys…" : comboFor(command, custom)}
                </button>
              </td>
              <td className="pl-3">
                {shared.has(command) && <span className="text-danger">Used more than once </span>}
                {custom[command] && (
                  <button
                    type="button"
                    className="underline underline-offset-2"
                    onClick={() => {
                      const { [command]: _old, ...others } = custom;
                      void setShortcuts(others);
                    }}
                  >
                    Reset
                  </button>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {problem && (
        <p role="alert" className="mt-2 text-danger">
          {problem}
        </p>
      )}
    </>
  );
}
