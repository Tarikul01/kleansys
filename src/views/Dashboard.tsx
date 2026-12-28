import { useEffect, useState } from "react";
import { Gauge } from "../components/Gauge";
import { HISTORY, RateChart } from "../components/RateChart";
import { Notice, Page, Panel } from "../components/ui";
import { api, type Metrics, type SystemInfo } from "../lib/api";
import { bytes, duration, memory, message, percent } from "../lib/format";
import { usePolling } from "../lib/hooks";

const INTERVAL = 1500;
type Rates = Pick<Metrics, "netDown" | "netUp" | "diskRead" | "diskWrite">;

export function Dashboard({ active }: { active: boolean }) {
  const [info, setInfo] = useState<SystemInfo | null>(null);
  const [now, setNow] = useState<Metrics | null>(null);
  const [history, setHistory] = useState<Rates[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.systemInfo().then(setInfo, (e) => setError(message(e)));
  }, []);
  usePolling(async () => {
    try {
      const m = await api.metrics();
      setNow(m);
      setHistory((h) => [...h, { netDown: m.netDown, netUp: m.netUp, diskRead: m.diskRead, diskWrite: m.diskWrite }].slice(-HISTORY));
      setError(null);
    } catch (e) {
      setError(message(e));
    }
  }, INTERVAL, active);

  const values = (key: keyof Rates) => history.map((h) => h[key]);
  const temp = (t: number | null | undefined) => (t == null ? "No sensor" : `${Math.round(t)} °C`);
  const facts: [string, string | undefined][] = [
    ["Distribution", info?.distro],
    ["Kernel", info?.kernel],
    ["Hostname", info?.hostname],
    ["Uptime", now ? duration(now.uptime) : undefined],
    ["Processor", info ? `${info.cpuModel || info.arch} (${info.cores} threads)` : undefined],
    ["Load average", now?.load.map((l) => l.toFixed(2)).join("  ")],
    ["CPU temperature", now ? temp(now.cpuTemp) : undefined],
    ["GPU temperature", now ? temp(now.gpuTemp) : undefined],
  ];

  return (
    <Page title="Dashboard" subtitle="Live view of this computer, updated every 1.5 seconds.">
      {error && <Notice kind="bad">{error}</Notice>}
      <Panel className="grid grid-cols-[repeat(auto-fit,minmax(9.5rem,1fr))]">
        <Gauge label="CPU" value={now?.cpuTotal ?? 0} detail={now ? `${now.cpuCores.length} threads` : "Reading…"} />
        <Gauge label="Memory" value={now ? percent(now.memory) : 0} detail={now ? `${memory(now.memory.used)} of ${memory(now.memory.total)}` : "Reading…"} />
        <Gauge
          label="Swap"
          value={now ? percent(now.swap) : 0}
          detail={!now ? "Reading…" : now.swap.total ? `${memory(now.swap.used)} of ${memory(now.swap.total)}` : "Not configured"}
        />
        {now?.disks.map((d) => (
          <Gauge key={d.label} label={`${d.label} disk`} value={percent(d)} detail={`${bytes(d.used)} of ${bytes(d.total)}`} />
        ))}
      </Panel>

      {now && (
        <Panel title="CPU threads">
          <div className="grid grid-cols-4 gap-x-5 gap-y-2.5 px-4 pb-4">
            {now.cpuCores.map((load, i) => (
              <div key={i} className="flex items-center gap-2 text-xs tabular-nums">
                <span className="w-5 text-muted">{i}</span>
                <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-raised">
                  <div className="h-full origin-left bg-series-1" style={{ transform: `scaleX(${Math.min(1, load / 100)})` }} />
                </div>
                <span className="w-8 text-right">{Math.round(load)}%</span>
              </div>
            ))}
          </div>
        </Panel>
      )}

      <div className="grid gap-5 lg:grid-cols-2">
        <RateChart title="Network" interval={INTERVAL} series={[
          { label: "Download", color: "var(--color-series-1)", values: values("netDown") },
          { label: "Upload", color: "var(--color-series-2)", values: values("netUp") },
        ]} />
        <RateChart title="Disk activity" interval={INTERVAL} series={[
          { label: "Read", color: "var(--color-series-1)", values: values("diskRead") },
          { label: "Write", color: "var(--color-series-2)", values: values("diskWrite") },
        ]} />
      </div>

      <Panel title="System">
        <dl className="grid gap-x-10 gap-y-2 px-4 pb-4 md:grid-cols-2">
          {facts.map(([label, value]) => (
            <div key={label} className="flex justify-between gap-4">
              <dt className="shrink-0 text-muted">{label}</dt>
              <dd className="truncate text-right tabular-nums select-text" title={value}>{value ?? "…"}</dd>
            </div>
          ))}
        </dl>
      </Panel>
    </Page>
  );
}
