import { type ReactNode, useState } from "react";
import { bytes, sum } from "../lib/format";

const RADIUS = 52;
const CIRCLE = 2 * Math.PI * RADIUS;
const GAP = 2;

export type Segment = { name: string; size: number; color: string; note?: ReactNode };

/** Parts of a whole as a ring, with the total in the middle and a legend beside it. */
export function Donut({ label, caption, segments }: { label: string; caption: string; segments: Segment[] }) {
  const [hover, setHover] = useState<string | null>(null);
  const total = sum(segments, (s) => s.size);
  const drawn = segments.filter((s) => s.size > 0);
  let start = 0;
  const arcs = drawn.map((s) => {
    const length = (s.size / total) * CIRCLE;
    const arc = { ...s, start, length };
    start += length;
    return arc;
  });
  const shown = drawn.find((s) => s.name === hover);
  const share = (n: number) => (n / total < 0.01 ? "<1%" : `${Math.round((n / total) * 100)}%`);

  return (
    <div className="flex items-center gap-5 px-4 pb-4">
      <div className="relative size-36 shrink-0">
        <svg viewBox="0 0 128 128" className="size-full" role="img" aria-label={`${label}: ${segments.map((s) => `${s.name} ${bytes(s.size)}`).join(", ")}`}>
          {total === 0 && <circle cx={64} cy={64} r={RADIUS} fill="none" stroke="var(--color-raised)" strokeWidth={11} />}
          {arcs.map((a) => (
            <circle
              key={a.name}
              cx={64}
              cy={64}
              r={RADIUS}
              fill="none"
              stroke={a.color}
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
          <span className="text-xs text-muted">{shown ? share(shown.size) : caption}</span>
        </div>
      </div>
      <ul className="min-w-0 flex-1 text-xs">
        {segments.map((s) => (
          <li
            key={s.name}
            onPointerEnter={() => setHover(s.name)}
            onPointerLeave={() => setHover(null)}
            className={`flex items-start gap-2 rounded px-1.5 py-1 ${hover === s.name ? "bg-raised" : ""}`}
          >
            <span className="mt-0.5 size-2.5 shrink-0 rounded-sm" style={{ background: s.color }} />
            <span className="min-w-0 flex-1">
              {s.name}
              {s.note && <span className="block text-muted">{s.note}</span>}
            </span>
            <span className="text-muted tabular-nums">{bytes(s.size)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
