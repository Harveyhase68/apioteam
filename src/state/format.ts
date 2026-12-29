const numbers = (digits: number) => new Intl.NumberFormat("en", { maximumFractionDigits: digits });

export function formatBytes(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1000;
  let unit = 0;
  while (value >= 999.95 && unit < units.length - 1) {
    value /= 1000;
    unit += 1;
  }
  return `${numbers(value < 10 ? 1 : 0).format(value)} ${units[unit]}`;
}

export function formatDuration(micros: number): string {
  const millis = micros / 1000;
  if (millis < 999.5) return `${numbers(millis < 10 ? 1 : 0).format(millis)} ms`;
  return `${numbers(2).format(millis / 1000)} s`;
}
