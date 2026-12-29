import { lazy, Suspense, type ComponentProps } from "react";
import type { BodyKind } from "../api";

export type Language = BodyKind | "raw";

/** CodeMirror is only loaded when it is needed, which keeps the start fast. */
const CodeMirror = lazy(() => import("./CodeMirror"));

/** Shows or, with `onChange`, edits code. CTRL+F searches in it. */
export function Code(props: ComponentProps<typeof CodeMirror>) {
  return (
    <Suspense fallback={null}>
      <CodeMirror {...props} />
    </Suspense>
  );
}
