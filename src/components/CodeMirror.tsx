import { defaultKeymap, indentWithTab } from "@codemirror/commands";
import { css } from "@codemirror/lang-css";
import { html } from "@codemirror/lang-html";
import { javascript } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import { markdown } from "@codemirror/lang-markdown";
import { xml } from "@codemirror/lang-xml";
import { yaml } from "@codemirror/lang-yaml";
import {
  bracketMatching,
  foldGutter,
  HighlightStyle,
  indentUnit,
  syntaxHighlighting,
} from "@codemirror/language";
import { search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, type Extension } from "@codemirror/state";
import {
  Decoration,
  drawSelection,
  EditorView,
  keymap,
  lineNumbers,
  MatchDecorator,
  ViewPlugin,
  type DecorationSet,
  type ViewUpdate,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { useContext, useEffect, useRef, useState } from "react";
import { pattern, splitVariables } from "../state/variables";
import type { Language } from "./Code";
import { Popup, type Point } from "./Popup";
import { VariablePopup } from "./VariablePopup";
import { VariableContext } from "./VariableText";

const languages: Partial<Record<Language, () => Extension>> = {
  json,
  xml,
  html,
  css,
  javascript,
  yaml,
  markdown,
};

const colors = HighlightStyle.define([
  { tag: [tags.propertyName, tags.tagName, tags.heading], color: "var(--accent)" },
  { tag: [tags.string, tags.special(tags.string), tags.attributeValue], color: "var(--get)" },
  { tag: [tags.number, tags.bool, tags.null, tags.atom], color: "var(--post)" },
  { tag: [tags.keyword, tags.attributeName, tags.link], color: "var(--put)" },
  { tag: [tags.comment, tags.meta], color: "var(--muted)" },
]);

const theme = EditorView.theme({
  "&": { height: "100%", fontSize: "12px", backgroundColor: "transparent", color: "var(--ink)" },
  "&.cm-focused": { outline: "2px solid var(--accent)", outlineOffset: "-2px" },
  ".cm-scroller": { fontFamily: "var(--font-mono, monospace)", lineHeight: "1.5" },
  ".cm-gutters": { backgroundColor: "transparent", color: "var(--muted)", border: "none" },
  ".cm-cursor": { borderLeftColor: "var(--ink)" },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground": {
    background: "color-mix(in srgb, var(--accent) 28%, transparent)",
  },
  ".cm-matchingBracket, &.cm-focused .cm-matchingBracket": { backgroundColor: "var(--selected)" },
  ".cm-searchMatch": { backgroundColor: "var(--variable)" },
  ".cm-searchMatch-selected": { backgroundColor: "var(--missing)" },
  ".cm-panels": { backgroundColor: "var(--base)", color: "var(--ink)", borderColor: "var(--line)" },
  ".cm-textfield": { backgroundColor: "var(--raised)", border: "1px solid var(--line)" },
  ".cm-button": {
    backgroundImage: "none",
    backgroundColor: "var(--raised)",
    border: "1px solid var(--line)",
  },
  ".cm-foldPlaceholder": { backgroundColor: "var(--selected)", border: "none", color: "var(--ink)" },
  ".cm-variable, .cm-variable *": { backgroundColor: "var(--variable)" },
  ".cm-missing, .cm-missing *": { backgroundColor: "var(--missing)" },
});

/** Marks `{{variables}}`. */
function marks(known: ReadonlyMap<string, unknown>): Extension {
  const matcher = new MatchDecorator({
    regexp: new RegExp(pattern),
    decoration: ([, name = ""]) => Decoration.mark({ class: known.has(name) ? "cm-variable" : "cm-missing" }),
  });
  return ViewPlugin.fromClass(
    class {
      decorations: DecorationSet;
      constructor(view: EditorView) {
        this.decorations = matcher.createDeco(view);
      }
      update(update: ViewUpdate) {
        this.decorations = matcher.updateDeco(update, this.decorations);
      }
    },
    { decorations: (plugin) => plugin.decorations },
  );
}

export default function CodeMirror({
  label,
  value,
  language,
  onChange,
}: {
  label: string;
  value: string;
  language: Language;
  /** Makes the text editable. */
  onChange?: (value: string) => void;
}) {
  const parent = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const change = useRef(onChange);
  const context = useContext(VariableContext);
  const known = onChange ? context?.known : undefined;
  const [open, setOpen] = useState<{ at: Point; name: string } | null>(null);
  const [parts] = useState(() => ({ language: new Compartment(), marks: new Compartment() }));
  // These stay the same for as long as the editor exists.
  const [{ editable, title }] = useState({ editable: onChange !== undefined, title: label });
  useEffect(() => {
    change.current = onChange;
  });

  useEffect(() => {
    const state = EditorState.create({
      extensions: [
        theme,
        syntaxHighlighting(colors),
        lineNumbers(),
        foldGutter(),
        drawSelection(),
        bracketMatching(),
        search({ top: true }),
        EditorView.lineWrapping,
        EditorView.contentAttributes.of({ "aria-label": title, spellcheck: "false" }),
        parts.language.of([]),
        parts.marks.of([]),
        indentUnit.of("  "),
        // Undo belongs to the request as a whole.
        keymap.of([
          ...searchKeymap,
          ...defaultKeymap.filter(({ key }) => key !== "Mod-Enter"),
          indentWithTab,
        ]),
        editable ? [] : [EditorState.readOnly.of(true), EditorView.contentAttributes.of({ tabindex: "0" })],
        EditorView.updateListener.of((update) => {
          const own = update.transactions.every((transaction) => !transaction.isUserEvent("replace"));
          if (update.docChanged && own) change.current?.(update.state.doc.toString());
        }),
      ],
    });
    const editor = new EditorView({ state, parent: parent.current! });
    view.current = editor;
    return () => {
      editor.destroy();
      view.current = null;
    };
  }, [title, editable, parts]);

  useEffect(() => {
    view.current?.dispatch({ effects: parts.language.reconfigure(languages[language]?.() ?? []) });
  }, [language, parts]);
  useEffect(() => {
    view.current?.dispatch({ effects: parts.marks.reconfigure(known ? marks(known) : []) });
  }, [known, parts]);
  useEffect(() => {
    const editor = view.current;
    if (!editor || editor.state.doc.toString() === value) return;
    editor.dispatch({
      changes: { from: 0, to: editor.state.doc.length, insert: value },
      userEvent: "replace",
    });
  }, [value]);

  /** A click on a variable shows and changes it. */
  const click = (x: number, y: number) => {
    const editor = view.current;
    if (!editor || !known || !editor.state.selection.main.empty) return;
    const position = editor.posAtCoords({ x, y });
    if (position === null) return;
    const line = editor.state.doc.lineAt(position);
    const hit = splitVariables(line.text).find(
      ({ name, start, text }) =>
        name && position > line.from + start && position < line.from + start + text.length,
    );
    if (hit?.name) setOpen({ at: { x, y: y + 14 }, name: hit.name });
  };

  return (
    <>
      {/* oxlint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-static-element-interactions -- the editor inside handles the keyboard */}
      <div
        ref={parent}
        className="h-full min-h-0 overflow-hidden select-text"
        onClick={(event) => click(event.clientX, event.clientY)}
      />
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
    </>
  );
}
