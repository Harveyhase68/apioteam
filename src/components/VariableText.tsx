import { createContext, useContext, useRef, useState, type ComponentProps, type MouseEvent } from "react";
import { splitVariables, type KnownVariable } from "../state/variables";
import { Popup, type Point } from "./Popup";
import { VariablePopup } from "./VariablePopup";

/** Set by the editor of an item; fields below highlight its variables. */
export const VariableContext = createContext<{ item: string; known: Map<string, KnownVariable> } | null>(
  null,
);

/** Highlighting very long texts would make typing slow. */
const MAX_HIGHLIGHTED = 50_000;

type Shared = { value: string; className?: string };
type Props =
  | (Shared & { multiline?: false } & ComponentProps<"input">)
  | (Shared & { multiline: true } & ComponentProps<"textarea">);

/** A text field that marks `{{variables}}`. A click on one shows and changes it. */
export function VariableText({ multiline, className = "", ...field }: Props) {
  const context = useContext(VariableContext);
  const layer = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState<{ at: Point; name: string } | null>(null);
  const { value } = field;
  const parts =
    context && value.length <= MAX_HIGHLIGHTED && value.includes("{{") ? splitVariables(value) : [];
  const variables = parts.filter((part) => part.name !== undefined);

  const click = (event: MouseEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    const { selectionStart: from, selectionEnd: to } = event.currentTarget;
    const hit = variables.find(
      ({ start, text }) => from !== null && from === to && from > start && from < start + text.length,
    );
    if (hit?.name) setOpen({ at: { x: event.clientX, y: event.clientY + 14 }, name: hit.name });
  };
  const scroll = (element: HTMLElement) => {
    if (!layer.current) return;
    layer.current.scrollLeft = element.scrollLeft;
    layer.current.scrollTop = element.scrollTop;
  };
  const shared = { spellCheck: false, autoComplete: "off", onClick: click };
  // Both layers must break lines in the same places.
  const shape = multiline
    ? "h-full whitespace-pre-wrap break-words [scrollbar-gutter:stable]"
    : "whitespace-pre";

  return (
    <span
      className={`relative block min-w-0 ${multiline ? "h-full" : ""} ${className.includes("bg-raised") ? "rounded bg-raised" : ""}`}
    >
      {variables.length > 0 && (
        <div
          ref={layer}
          aria-hidden="true"
          className={`${className} ${shape} pointer-events-none absolute inset-0 overflow-hidden border-transparent! bg-transparent! text-transparent!`}
        >
          {parts.map(({ text, start, name }) =>
            name === undefined ? (
              text
            ) : (
              <mark
                key={start}
                data-known={context?.known.has(name)}
                className="rounded-sm bg-variable text-transparent data-[known=false]:bg-missing"
              >
                {text}
              </mark>
            ),
          )}
          {/* A line break at the end needs something after it to take effect. */}
          {multiline && " "}
        </div>
      )}
      {multiline ? (
        <textarea
          {...shared}
          {...(field as ComponentProps<"textarea">)}
          className={`${className} ${shape} relative block bg-transparent`}
          onScroll={(event) => scroll(event.currentTarget)}
        />
      ) : (
        <input
          {...shared}
          {...(field as ComponentProps<"input">)}
          className={`${className} relative block bg-transparent`}
          onScroll={(event) => scroll(event.currentTarget)}
        />
      )}
      {open && context && (
        <Popup at={open.at} onClose={() => setOpen(null)}>
          <VariablePopup
            item={context.item}
            name={open.name}
            known={context.known.get(open.name)}
            onDone={() => setOpen(null)}
          />
        </Popup>
      )}
    </span>
  );
}
