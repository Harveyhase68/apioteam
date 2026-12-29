import { useEffect } from "react";
import type { Theme } from "../api";

/** Applies the chosen theme and follows the system while "system" is selected. */
export function useTheme(theme: Theme) {
  useEffect(() => {
    const systemDark = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const dark = theme === "dark" || (theme === "system" && systemDark.matches);
      document.documentElement.dataset.theme = dark ? "dark" : "light";
    };
    apply();
    systemDark.addEventListener("change", apply);
    return () => systemDark.removeEventListener("change", apply);
  }, [theme]);
}
