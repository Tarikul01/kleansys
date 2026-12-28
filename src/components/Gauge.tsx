const RADIUS = 52;
const ARC = 0.75; // three quarters of a circle, open at the bottom
const CIRCLE = 2 * Math.PI * RADIUS;

/** Circular meter. Colour changes only when the value needs attention. */
export function Gauge({ label, value, detail, warnAt = 80, criticalAt = 92 }: {
  label: string;
  value: number;
  detail: string;
  warnAt?: number;
  criticalAt?: number;
}) {
  const v = Math.min(100, Math.max(0, value));
  const level = v >= criticalAt ? "critical" : v >= warnAt ? "high" : null;
  const stroke = level === "critical" ? "var(--color-danger)" : level ? "var(--color-warn)" : "var(--color-accent)";
  const ring = { cx: 64, cy: 64, r: RADIUS, fill: "none", strokeWidth: 9, strokeLinecap: "round" as const, transform: "rotate(135 64 64)" };
  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuenow={Math.round(v)}
      aria-valuemin={0}
      aria-valuemax={100}
      className="flex min-w-0 flex-col items-center px-2 pt-4 pb-3"
    >
      <div className="relative size-36">
        <svg viewBox="0 0 128 128" className="size-full">
          <circle {...ring} stroke="var(--color-raised)" strokeDasharray={`${CIRCLE * ARC} ${CIRCLE}`} />
          <circle
            {...ring}
            stroke={stroke}
            strokeDasharray={`${CIRCLE * ARC * (v / 100)} ${CIRCLE}`}
            // No transition: without GPU compositing every frame is painted by the CPU.
            style={{ opacity: v < 0.5 ? 0 : 1 }}
          />
        </svg>
        <div className="absolute inset-0 flex flex-col items-center justify-center">
          <span className="text-2xl font-medium tabular-nums">
            {Math.round(v)}
            <span className="text-sm text-muted">%</span>
          </span>
          {level && <span className={`text-xs ${level === "critical" ? "text-danger" : "text-warn"}`}>{level}</span>}
        </div>
      </div>
      <span className="-mt-3 font-medium">{label}</span>
      <span className="mt-0.5 text-center text-xs text-muted tabular-nums">{detail}</span>
    </div>
  );
}
