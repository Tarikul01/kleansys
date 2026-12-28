import { useState } from "react";
import { rate } from "../lib/format";

export const HISTORY = 60;
const W = 600;
const H = 110;

type Series = { label: string; color: string; values: number[] };

/** Two transfer rates over the last samples, on one shared axis. */
export function RateChart({ title, series, interval }: { title: string; series: [Series, Series]; interval: number }) {
  const [hover, setHover] = useState<number | null>(null);
  const count = series[0].values.length;
  // At least 100 KB/s full scale, so idle noise stays flat.
  const top = Math.max(100_000, ...series.flatMap((s) => s.values)) * 1.1;
  const x = (i: number) => ((HISTORY - count + i) / (HISTORY - 1)) * W;
  const y = (v: number) => H - 2 - (v / top) * (H - 4);
  const at = hover !== null && hover < count ? hover : null;

  return (
    <section className="rounded-lg bg-panel p-4">
      <div className="flex items-baseline justify-between gap-4">
        <h2 className="font-medium">{title}</h2>
        <dl className="flex gap-5 text-xs">
          {series.map((s) => (
            <div key={s.label} className="flex items-center gap-1.5">
              <span className="h-0.5 w-3 rounded" style={{ background: s.color }} />
              <dt className="text-muted">{s.label}</dt>
              <dd className="w-18 text-right tabular-nums">{rate(s.values[at ?? count - 1] ?? 0)}</dd>
            </div>
          ))}
        </dl>
      </div>
      <div
        className="relative mt-3"
        onPointerMove={(e) => {
          const box = e.currentTarget.getBoundingClientRect();
          const i = Math.round(((e.clientX - box.left) / box.width) * (HISTORY - 1)) - (HISTORY - count);
          setHover(i >= 0 && i < count ? i : null);
        }}
        onPointerLeave={() => setHover(null)}
      >
        <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" className="h-28 w-full" role="img" aria-label={`${title}, recent history`}>
          {[0.5, 1].map((f) => (
            <line key={f} x1={0} x2={W} y1={H - f * (H - 1)} y2={H - f * (H - 1)} stroke="var(--color-line)" vectorEffect="non-scaling-stroke" />
          ))}
          <line x1={0} x2={W} y1={H - 0.5} y2={H - 0.5} stroke="var(--color-line)" vectorEffect="non-scaling-stroke" />
          {series.map((s) => (
            <polyline
              key={s.label}
              points={s.values.map((v, i) => `${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(" ")}
              fill="none"
              stroke={s.color}
              strokeWidth={2}
              strokeLinejoin="round"
              vectorEffect="non-scaling-stroke"
            />
          ))}
          {at !== null && <line x1={x(at)} x2={x(at)} y1={0} y2={H} stroke="var(--color-muted)" vectorEffect="non-scaling-stroke" />}
        </svg>
        <span className="pointer-events-none absolute top-0.5 left-0 bg-panel pr-1 text-[11px] text-muted">{rate(top)}</span>
      </div>
      <p className="mt-1 text-right text-[11px] text-muted">
        {at !== null && at < count - 1 ? `${Math.round(((count - 1 - at) * interval) / 1000)} s ago` : "now"}
      </p>
    </section>
  );
}
