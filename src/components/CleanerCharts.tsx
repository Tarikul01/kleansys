import type { CleanItem } from "../lib/api";
import { bytes, sum } from "../lib/format";
import { Donut } from "./Donut";
import { Gauge } from "./Gauge";
import { Panel } from "./ui";

/** A category keeps its colour whatever the scan finds. */
const COLORS: Record<string, string> = {
  Trash: "var(--color-series-6)",
  "Recycle Bin": "var(--color-series-6)",
  "Windows & updates": "var(--color-series-1)",
  "Packages & kernels": "var(--color-series-1)",
  "Snap & Flatpak": "var(--color-series-2)",
  "Logs & temporary files": "var(--color-series-3)",
  "Privacy & browsers": "var(--color-series-4)",
  "Application caches": "var(--color-series-5)",
  JavaScript: "var(--color-series-1)",
  Python: "var(--color-series-2)",
  "Rust & Go": "var(--color-series-3)",
  ".NET & Java": "var(--color-series-5)",
  "Editors & IDEs": "var(--color-series-4)",
};
const color = (category: string) => COLORS[category] ?? "var(--color-muted)";

const TOP = 5;

/** What the scan found by category, how much of it is ticked, and the largest items. */
export function CleanerCharts({ items, categories, selected }: { items: CleanItem[]; categories: string[]; selected: number }) {
  const total = sum(items, (i) => i.size);
  if (total === 0) return null;

  const groups = categories
    .map((name) => ({ name, size: sum(items.filter((i) => i.category === name), (i) => i.size), color: color(name) }))
    .filter((g) => g.size > 0);
  const largest = [...items].sort((a, b) => b.size - a.size).filter((i) => i.size > 0).slice(0, TOP);
  const share = (n: number) => (n / total < 0.01 ? "<1%" : `${Math.round((n / total) * 100)}%`);

  return (
    <div className="grid gap-5 lg:grid-cols-2">
      <Panel title="Space you can free">
        <Donut label="Space by category" caption="found" segments={groups} />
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
