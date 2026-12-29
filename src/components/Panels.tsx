import { Children, Fragment, type ReactNode } from "react";
import { Group, Panel, Separator } from "react-resizable-panels";
import { useApp } from "../state/app";

export interface PanelSpec {
  id: string;
  /** Percent, used until the user changes it. */
  size: number;
  /** Pixels. */
  minSize: number;
  collapsible?: boolean;
  content: ReactNode;
}

/** Resizable panels that remember their sizes under `id`. */
export function Panels({
  id,
  direction,
  panels,
}: {
  id: string;
  direction: "horizontal" | "vertical";
  panels: PanelSpec[];
}) {
  const saved = useApp((state) => state.preferences.layouts[id]);
  const setLayout = useApp((state) => state.setLayout);
  const line = direction === "horizontal" ? "w-px cursor-col-resize" : "h-px cursor-row-resize";
  return (
    <Group
      id={id}
      orientation={direction}
      defaultLayout={saved ?? Object.fromEntries(panels.map((panel) => [panel.id, panel.size]))}
      onLayoutChanged={(layout, { isUserInteraction }) => {
        if (isUserInteraction) void setLayout(id, layout);
      }}
    >
      {Children.toArray(
        panels.map((panel, index) => (
          <Fragment key={panel.id}>
            {index > 0 && (
              <Separator
                aria-label={`Resize ${panel.id}`}
                className={`bg-line data-[separator=active]:bg-accent data-[separator=hover]:bg-accent ${line}`}
              />
            )}
            <Panel id={panel.id} minSize={panel.minSize} collapsible={panel.collapsible} collapsedSize={0}>
              {panel.content}
            </Panel>
          </Fragment>
        )),
      )}
    </Group>
  );
}
