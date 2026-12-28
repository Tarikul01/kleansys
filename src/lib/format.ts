function scale(value: number, base: number, units: string[]): string {
  let i = 0;
  while (value >= base && i < units.length - 1) {
    value /= base;
    i++;
  }
  return `${i === 0 || value >= 100 ? Math.round(value) : value.toFixed(1)} ${units[i]}`;
}

/** Storage sizes, decimal like file managers and drive labels. */
export const bytes = (n: number) => scale(n, 1000, ["B", "KB", "MB", "GB", "TB"]);

/** Memory sizes, binary like the hardware. */
export const memory = (n: number) => scale(n, 1024, ["B", "KiB", "MiB", "GiB", "TiB"]);

/** Transfer rates start at KB/s so the unit does not flicker when idle. */
export const rate = (n: number) => `${scale(n / 1000, 1000, ["KB", "MB", "GB"])}/s`;

export const percent = (c: { used: number; total: number }) => (c.total > 0 ? (c.used / c.total) * 100 : 0);

export const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

export const sum = <T,>(items: T[], of: (item: T) => number) => items.reduce((total, item) => total + of(item), 0);

export function duration(seconds: number): string {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  return [d && `${d}d`, (d || h) && `${h}h`, `${m}m`].filter(Boolean).join(" ");
}

export const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
