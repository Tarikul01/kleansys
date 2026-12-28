import { useState } from "react";
import type { CleanItem } from "../lib/api";
import { bytes, sum } from "../lib/format";
import { Gauge } from "./Gauge";
import { Panel } from "./ui";

/** A category keeps its colour whatever the scan finds. */
const COLORS: Record<string, string> = {
  "Packages & kernels": "var(--color-series-1)",
  "Snap & Flatpak": "var(--color-series-2)",
  "Logs & temporary files": "var(--color-series-3)",
  "Privacy & browsers": "var(--color-series-4)",
  "Application caches": "var(--color-series-5)",
  JavaScript: "var(--color-series-1)",
  Python: "var(--color-series-2)",
  "Rust & Go": "var(--color-series-3)",
  "Editors & IDEs": "var(--color-series-4)",
};
const color = (category: string) => COLORS[category] ?? "var(--color-muted)";

const RADIUS = 52;
const CIRCLE = 2 * Math.PI * RADIUS;
const GAP = 2;
const TOP = 5;

/** What the scan found by category, how much of it is ticked, and the largest items. */
export function CleanerCharts({ items, categories, selected }: { items: CleanItem[]; categories: string[]; selected: number }) {
  const [hover, setHover] = useState<string | null>(null);
  const total = sum(items, (i) => i.size);
  if (total === 0) return null;

  const groups = categories.map((name) => ({ name, size: sum(items.filter((i) => i.category === name), (i) => i.size) })).filter((g) => g.size > 0);
  let start = 0;
  const arcs = groups.map((g) => {
    const length = (g.size / total) * CIRCLE;
    const arc = { ...g, start, length };
    start += length;
    return arc;
  });
  const shown = groups.find((g) => g.name === hover);
  const largest = [...items].sort((a, b) => b.size - a.size).filter((i) => i.size > 0).slice(0, TOP);
  const share = (n: number) => (n / total < 0.01 ? "<1%" : `${Math.round((n / total) * 100)}%`);

  return (
    <div className="grid gap-5 lg:grid-cols-2">
      <Panel title="Space you can free">
        <div className="flex items-center gap-5 px-4 pb-4">
          <div className="relative size-36 shrink-0">
            <svg viewBox="0 0 128 128" className="size-full" role="img" aria-label={`Space by category: ${groups.map((g) => `${g.name} ${bytes(g.size)}`).join(", ")}`}>
              {arcs.map((a) => (
                <circle
                  key={a.name}
                  cx={64}
                  cy={64}
                  r={RADIUS}
                  fill="none"
                  stroke={color(a.name)}
                  strokeWidth={hover === a.name ? 15 : 11}
                  strokeDasharray={`${Math.max(1, a.length - (arcs.length > 1 ? GAP : 0))} ${CIRCLE}`}
                  strokeDashoffset={-a.start}
                  transform="rotate(-90 64 64)"
                  onPointerEnter={() => setHover(a.name)}
                  onPointerLeave={() => setHover(null)}
                />
              ))}
            </svg>
            <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center">
              <span className="text-lg font-medium tabular-nums">{bytes(shown?.size ?? total)}</span>
              <span className="text-xs text-muted">{shown ? share(shown.size) : "found"}</span>
            </div>
          </div>
          <ul className="min-w-0 flex-1 text-xs">
            {groups.map((g) => (
              <li
                key={g.name}
                onPointerEnter={() => setHover(g.name)}
                onPointerLeave={() => setHover(null)}
                className={`flex items-center gap-2 rounded px-1.5 py-1 ${hover === g.name ? "bg-raised" : ""}`}
              >
                <span className="size-2.5 shrink-0 rounded-sm" style={{ background: color(g.name) }} />
                <span className="min-w-0 flex-1">{g.name}</span>
                <span className="text-muted tabular-nums">{bytes(g.size)}</span>
              </li>
            ))}
          </ul>
        </div>
      </Panel>
      <Panel title="Largest items">
        <div className="flex items-center gap-3 px-4 pb-4">
          <ul className="flex min-w-0 flex-1 flex-col gap-2.5 text-xs">
            {largest.map((i) => (
              <li key={i.id} title={`${i.label}: ${bytes(i.size)}, ${share(i.size)} of what was found`}>
                <div className="flex justify-between gap-3">
                  <span className="truncate">{i.label}</span>
                  <span className="shrink-0 text-muted tabular-nums">{bytes(i.size)}</span>
                </div>
                <div className="mt-1 h-1.5">
                  <div className="h-full min-w-0.5 rounded-r" style={{ width: `${(i.size / largest[0].size) * 100}%`, background: color(i.category) }} />
                </div>
              </li>
            ))}
          </ul>
          {/* Selecting everything is not a problem, so this gauge never turns red. */}
          <Gauge label="Selected" value={(selected / total) * 100} detail={bytes(selected)} warnAt={101} criticalAt={101} />
        </div>
      </Panel>
    </div>
  );
}
