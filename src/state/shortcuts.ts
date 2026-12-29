import { useEffect } from "react";

export const isMac = /mac/i.test(navigator.userAgent);
const mod = isMac ? "Cmd" : "Ctrl";

export const commands = {
  new_project: { label: "New project", combo: `${mod}+Alt+N` },
  new_collection: { label: "New collection", combo: `${mod}+Shift+N` },
  new_request: { label: "New request", combo: `${mod}+N` },
  send: { label: "Send", combo: `${mod}+Enter` },
  save: { label: "Save", combo: `${mod}+S` },
  next_tab: { label: "Next tab", combo: "Ctrl+Tab" },
  previous_tab: { label: "Previous tab", combo: "Ctrl+Shift+Tab" },
  close_tab: { label: "Close tab", combo: `${mod}+W` },
  reopen_tab: { label: "Reopen closed tab", combo: `${mod}+Shift+T` },
  quick_open: { label: "Go to request", combo: `${mod}+P` },
} as const;

export type Command = keyof typeof commands;
export const commandNames = Object.keys(commands) as Command[];

type Shortcuts = Record<string, string | undefined>;

export const comboFor = (command: Command, custom: Shortcuts) => custom[command] ?? commands[command].combo;

/** "Ctrl+Shift+N", or `null` while only modifier keys are pressed. */
export function comboOf(event: KeyboardEvent): string | null {
  if (["Control", "Shift", "Alt", "AltGraph", "Meta"].includes(event.key)) return null;
  // With Alt, some layouts report another character than the one on the key.
  const letter = /^[a-z]$/i.test(event.key) ? event.key.toUpperCase() : undefined;
  const physical = /^(?:Key|Digit)(.)$/.exec(event.code)?.[1];
  const key = letter ?? physical ?? event.key;
  return [
    event.ctrlKey && "Ctrl",
    event.metaKey && "Cmd",
    event.altKey && "Alt",
    event.shiftKey && "Shift",
    key === " " ? "Space" : key,
  ]
    .filter(Boolean)
    .join("+");
}

/** Combinations that would get in the way of typing or editing. */
export const isUsable = (combo: string) =>
  (/^(?:Ctrl|Cmd|Alt)\+/.test(combo) || /^(?:Shift\+)?F\d+$/.test(combo)) &&
  !new RegExp(`^${mod}\\+(?:Shift\\+)?[ACVXYZ]$`).test(combo);

/** Commands that share their combination with another command. */
export function duplicates(custom: Shortcuts): Set<Command> {
  const combos = commandNames.map((command) => comboFor(command, custom));
  return new Set(
    commandNames.filter((_, i) => combos.indexOf(combos[i]!) !== combos.lastIndexOf(combos[i]!)),
  );
}

export function useShortcuts(custom: Shortcuts, run: (command: Command) => void, enabled: boolean) {
  useEffect(() => {
    const listener = (event: KeyboardEvent) => {
      const combo = comboOf(event);
      const command = commandNames.find((name) => comboFor(name, custom) === combo);
      if (!command) return;
      // Also keeps the web view from printing, opening windows and so on.
      event.preventDefault();
      if (enabled && !event.repeat) run(command);
    };
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, [custom, run, enabled]);
}
