import { useEffect, useRef, useState } from "react";
import { reportError } from "../state/notice";

const ROW = 18;
const PER_ROW = 16;
const PAGE = 64 * 1024;
/** Browsers cannot scroll further, so very long contents scroll in larger steps. */
const MAX_HEIGHT = 8_000_000;

const hex = (value: number, digits: number) => value.toString(16).padStart(digits, "0");

/** Bytes of any length. Only what is visible gets loaded. */
export function HexView({
  size,
  read,
}: {
  size: number;
  read: (offset: number, length: number) => Promise<ArrayBuffer>;
}) {
  const scroller = useRef<HTMLElement>(null);
  const [height, setHeight] = useState(400);
  const [first, setFirst] = useState(0);
  const [pages, setPages] = useState<ReadonlyMap<number, Uint8Array>>(new Map());
  const [goTo, setGoTo] = useState("");

  const rows = Math.ceil(size / PER_ROW);
  const visible = Math.ceil(height / ROW);
  const last = Math.max(0, rows - Math.floor(height / ROW));
  const fullHeight = Math.min(rows * ROW, MAX_HEIGHT);
  const range = Math.max(1, fullHeight - height);
  const digits = Math.max(8, size.toString(16).length);

  useEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const observer = new ResizeObserver(() => setHeight(element.clientHeight));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const from = Math.floor((first * PER_ROW) / PAGE);
  const to = Math.floor(Math.min(size - 1, (first + visible) * PER_ROW) / PAGE);
  useEffect(() => {
    let current = true;
    const needed = Array.from({ length: to - from + 1 }, (_, index) => from + index);
    const missing = needed.filter((page) => !pages.has(page));
    if (missing.length === 0) return;
    Promise.all(
      missing.map(async (page) => [page, new Uint8Array(await read(page * PAGE, PAGE))] as const),
    ).then((loaded) => {
      // Pages that are out of sight are dropped.
      const kept = [...pages].filter(([page]) => page >= from - 2 && page <= to + 2);
      if (current) setPages(new Map([...kept, ...loaded]));
    }, reportError);
    return () => {
      current = false;
    };
  }, [from, to, pages, read]);

  const show = (row: number) => {
    const target = Math.max(0, Math.min(last, Math.round(row)));
    setFirst(target);
    if (scroller.current) scroller.current.scrollTop = (target / Math.max(1, last)) * range;
  };
  const jump = () => {
    const offset = /^0x/i.test(goTo.trim()) ? Number.parseInt(goTo, 16) : Number(goTo);
    if (Number.isFinite(offset)) show(offset / PER_ROW - 1);
  };

  const lines = Array.from({ length: Math.min(visible, rows - first) }, (_, index) => {
    const offset = (first + index) * PER_ROW;
    const page = pages.get(Math.floor(offset / PAGE));
    return { offset, bytes: page?.subarray(offset % PAGE, (offset % PAGE) + PER_ROW) };
  });
  return (
    <div className="flex h-full min-h-0 flex-col">
      <form
        className="flex items-center gap-2 px-3 pb-2"
        onSubmit={(event) => {
          event.preventDefault();
          jump();
        }}
      >
        <label className="flex items-center gap-2">
          Go to byte
          <input
            value={goTo}
            placeholder="1024 or 0x400"
            className="w-32 rounded border border-line bg-raised px-2 py-0.5 font-mono text-xs"
            onChange={(event) => setGoTo(event.target.value)}
          />
        </label>
      </form>
      {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- a list that scrolls by itself */}
      <section
        ref={scroller}
        // oxlint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- scrolls with the keyboard
        tabIndex={0}
        aria-label="Bytes"
        className="min-h-0 flex-1 overflow-auto -outline-offset-2"
        onScroll={(event) => {
          const top = event.currentTarget.scrollTop;
          const row = Math.round((top / range) * last);
          if (rows * ROW <= MAX_HEIGHT || Math.abs(row - first) > 1) setFirst(Math.min(last, row));
        }}
        onWheel={(event) => {
          // One step of the wheel would skip thousands of rows.
          if (rows * ROW <= MAX_HEIGHT) return;
          show(first + Math.sign(event.deltaY) * 3);
        }}
        onKeyDown={(event) => {
          const steps: Record<string, number> = {
            ArrowDown: 1,
            ArrowUp: -1,
            PageDown: visible,
            PageUp: -visible,
          };
          const step = steps[event.key];
          if (step === undefined) return;
          event.preventDefault();
          show(first + step);
        }}
      >
        <div style={{ height: fullHeight }}>
          <pre className="sticky top-0 px-3 font-mono text-xs select-text" style={{ lineHeight: `${ROW}px` }}>
            {lines.map(({ offset, bytes }) => (
              <div key={offset}>
                <span className="text-muted">{hex(offset, digits)}</span>
                {"  "}
                {Array.from({ length: PER_ROW }, (_, index) => {
                  const byte = bytes?.[index];
                  return (byte === undefined ? "  " : hex(byte, 2)) + (index === 7 ? "  " : " ");
                }).join("")}{" "}
                <span className="text-muted">
                  {[...(bytes ?? [])]
                    .map((byte) => (byte > 31 && byte < 127 ? String.fromCharCode(byte) : "."))
                    .join("")}
                </span>
              </div>
            ))}
          </pre>
        </div>
      </section>
    </div>
  );
}
