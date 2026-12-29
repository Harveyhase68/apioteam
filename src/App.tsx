import { useEffect } from "react";
import { MainWindow } from "./features/window/MainWindow";
import { StartupProblem } from "./features/startup/StartupProblem";
import { NoticeArea } from "./components/Notice";
import { useApp, type Status } from "./state/app";
import { useTheme } from "./state/theme";

export function App() {
  const status = useApp((state) => state.status);
  const start = useApp((state) => state.start);
  useTheme(useApp((state) => state.preferences.theme));

  useEffect(() => {
    void start();
  }, [start]);

  return (
    <>
      <Screen status={status} />
      <NoticeArea />
    </>
  );
}

function Screen({ status }: { status: Status }) {
  switch (status.name) {
    case "opening":
      return null;
    case "failed":
      return <StartupProblem error={status.error} />;
    case "ready":
      return <MainWindow database={status.database} />;
  }
}
