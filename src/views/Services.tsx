import { ArrowDown, ArrowUp, Lock } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Button, Dialog, Empty, Notice, Page, Panel, SearchBox, Switch, Tabs, Tag } from "../components/ui";
import { api, type AutostartEntry, type ProcessRow, type ServiceRow, type ServiceVerb } from "../lib/api";
import { memory, message, plural } from "../lib/format";
import { usePolling, useTask } from "../lib/hooks";
import { isWindows } from "../lib/platform";

type Tab = "processes" | "services" | "startup";

export function Services({ active }: { active: boolean }) {
  const [tab, setTab] = useState<Tab>("processes");
  return (
    <Page title="Processes & services" subtitle="See what is running, and choose what starts with your computer.">
      <Tabs
        tabs={[{ id: "processes", label: "Processes" }, { id: "services", label: "System services" }, { id: "startup", label: "Startup apps" }]}
        value={tab}
        onChange={setTab}
      />
      {tab === "processes" && <Processes active={active} />}
      {tab === "services" && <SystemServices />}
      {tab === "startup" && <Startup />}
    </Page>
  );
}

const MAX_ROWS = 100;
type SortKey = "pid" | "name" | "cpu" | "memory";

function Processes({ active }: { active: boolean }) {
  const [rows, setRows] = useState<ProcessRow[] | null>(null);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({ key: "cpu", desc: true });
  const [target, setTarget] = useState<{ process: ProcessRow; signal: "term" | "kill" } | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = async () => {
    try {
      setRows(await api.processes());
    } catch (e) {
      setError(message(e));
    }
  };
  usePolling(load, 3000, active);

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    const match = (rows ?? []).filter((p) => !q || String(p.pid) === q || `${p.name} ${p.command} ${p.user}`.toLowerCase().includes(q));
    const { key, desc } = sort;
    return match.sort((a, b) => {
      const order = key === "name" ? a.name.localeCompare(b.name) : a[key] - b[key];
      return (desc ? -order : order) || a.pid - b.pid;
    });
  }, [rows, query, sort]);

  const send = async () => {
    if (!target) return;
    setTarget(null);
    setError(null);
    try {
      await api.signal(target.process, target.signal);
      await load();
    } catch (e) {
      setError(message(e));
    }
  };

  const header = (key: SortKey, label: string, className = "") => (
    <th className={`px-2 py-1.5 font-normal ${className}`} aria-sort={sort.key === key ? (sort.desc ? "descending" : "ascending") : "none"}>
      <button
        type="button"
        className="inline-flex items-center gap-1 hover:text-ink"
        onClick={() => setSort({ key, desc: sort.key === key ? !sort.desc : key === "cpu" || key === "memory" })}
      >
        {label}
        {sort.key === key && (sort.desc ? <ArrowDown size={12} /> : <ArrowUp size={12} />)}
      </button>
    </th>
  );

  // Keep the search and sorting, but not a hidden table.
  if (!active) return null;
  return (
    <>
      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      <Panel
        title={rows ? plural(shown.length, "process", "processes") : error ? "Processes unavailable" : "Reading processes…"}
        detail={isWindows ? "100% CPU is one full thread." : "100% CPU is one full thread. Memory leaves out libraries shared with other programs."}
        actions={<SearchBox value={query} onChange={setQuery} placeholder="Search name, command, user or PID" />}
      >
        <table className="w-full table-fixed text-left">
          <thead className="text-xs text-muted">
            <tr>
              {header("pid", "PID", "w-22 pl-4")}
              {header("name", "Name")}
              <th className="w-28 px-2 font-normal">User</th>
              {header("cpu", "CPU", "w-20 text-right")}
              {header("memory", "Memory", "w-28 text-right")}
              <th className="w-36 pr-4"><span className="sr-only">Actions</span></th>
            </tr>
          </thead>
          <tbody>
            {shown.slice(0, MAX_ROWS).map((p) => (
              <tr key={`${p.pid}-${p.started}`} className="hover:bg-raised/50">
                <td className="py-1.5 pr-2 pl-4 text-muted tabular-nums">{p.pid}</td>
                <td className="truncate px-2" title={p.command || p.name}>{p.name}</td>
                <td className="truncate px-2 text-muted">{p.user}</td>
                <td className="px-2 text-right tabular-nums">{p.cpu.toFixed(1)}%</td>
                <td className="px-2 text-right tabular-nums">{memory(p.memory)}</td>
                <td className="pr-4 text-right">
                  {p.own && (
                    <span className="inline-flex gap-1.5">
                      <Button small aria-label={`End ${p.name}`} title="Ask the process to exit" onClick={() => setTarget({ process: p, signal: "term" })}>End</Button>
                      <Button small aria-label={`Kill ${p.name}`} title="Stop it immediately" className="text-danger!" onClick={() => setTarget({ process: p, signal: "kill" })}>Kill</Button>
                    </span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {shown.length > MAX_ROWS && <Empty>Showing the first {MAX_ROWS}. Search to narrow the list.</Empty>}
        {rows && shown.length === 0 && <Empty>No process matches your search.</Empty>}
      </Panel>
      {target && (
        <Dialog
          title={`${target.signal === "kill" ? "Kill" : "End"} ${target.process.name}?`}
          danger={target.signal === "kill"}
          confirmLabel={target.signal === "kill" ? "Kill process" : "End process"}
          onClose={() => setTarget(null)}
          onConfirm={send}
        >
          <p className="font-mono text-xs break-all text-muted select-text">PID {target.process.pid} · {target.process.command || target.process.name}</p>
          <p>
            {target.signal === "kill"
              ? "The process stops immediately and unsaved work is lost. Killing a desktop component can end your session."
              : "The process is asked to exit and can save its work first."}
          </p>
        </Dialog>
      )}
    </>
  );
}

const TOGGLEABLE = ["enabled", "disabled", "enabled-runtime"];

function SystemServices() {
  const [rows, setRows] = useState<ServiceRow[] | null>(null);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<"all" | "running" | "failed">("all");
  const [confirm, setConfirm] = useState<{ row: ServiceRow; verb: ServiceVerb } | null>(null);
  const { busy, error, setError, run } = useTask();

  const load = useCallback(async () => setRows(await api.services()), []);
  useEffect(() => {
    void run("load", load);
  }, [load, run]);

  const control = (row: ServiceRow, verb: ServiceVerb) => {
    setConfirm(null);
    void run(row.unit, async () => {
      try {
        await api.controlService(row.unit, verb);
      } finally {
        await load();
      }
    });
  };
  const request = (row: ServiceRow, verb: ServiceVerb) =>
    verb === "stop" || verb === "disable" ? setConfirm({ row, verb }) : control(row, verb);

  const q = query.trim().toLowerCase();
  const shown = (rows ?? []).filter(
    (s) =>
      (!q || `${s.unit} ${s.description}`.toLowerCase().includes(q)) &&
      (filter === "all" || (filter === "running" ? s.sub === "running" : s.active === "failed")),
  );

  return (
    <>
      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      <Panel
        title={rows ? plural(shown.length, "service") : busy === "load" ? "Reading services…" : "Services unavailable"}
        detail="Changes need administrator rights."
        actions={
          <>
            <select
              value={filter}
              onChange={(e) => setFilter(e.target.value as typeof filter)}
              aria-label="Filter by state"
              className="rounded-md bg-raised px-2.5 py-1.5"
            >
              <option value="all">All states</option>
              <option value="running">Running</option>
              <option value="failed">Failed</option>
            </select>
            <SearchBox value={query} onChange={setQuery} placeholder="Search services" />
            <Button onClick={() => run("load", load)} busy={busy === "load"} disabled={busy !== null}>Refresh</Button>
          </>
        }
      >
        <table className="w-full table-fixed text-left">
          <thead className="text-xs text-muted">
            <tr>
              <th className="py-1.5 pl-4 font-normal">Service</th>
              <th className="w-28 px-2 font-normal">State</th>
              <th className="w-24 px-2 font-normal">Action</th>
              <th className="w-36 pr-4 text-right font-normal">Start at boot</th>
            </tr>
          </thead>
          <tbody>
            {shown.map((s) => {
              const running = s.active === "active" || s.active === "activating";
              const enabled = s.startup.startsWith("enabled");
              const locked = busy !== null;
              return (
                <tr key={s.unit} className="hover:bg-raised/50">
                  <td className="py-1.5 pr-2 pl-4">
                    <div className="flex items-center gap-1.5">
                      <span className="truncate" title={s.unit}>{s.unit.replace(/\.service$/, "")}</span>
                      {s.protected && <span title="Needed for a working session, so it cannot be stopped here" className="text-muted"><Lock size={12} aria-label="Protected" /></span>}
                    </div>
                    <div className="truncate text-xs text-muted">{s.description}</div>
                  </td>
                  <td className="px-2"><Tag tone={s.active === "failed" ? "danger" : running ? "good" : "muted"}>{s.sub || s.active}</Tag></td>
                  <td className="px-2">
                    <Button
                      small
                      busy={busy === s.unit}
                      disabled={locked || s.startup === "masked" || (running && s.protected)}
                      aria-label={`${running ? "Stop" : "Start"} ${s.unit}`}
                      onClick={() => request(s, running ? "stop" : "start")}
                    >
                      {running ? "Stop" : "Start"}
                    </Button>
                  </td>
                  <td className="pr-4 text-right">
                    {TOGGLEABLE.includes(s.startup) ? (
                      <Switch
                        on={enabled}
                        label={`Start ${s.unit} at boot`}
                        disabled={locked || (enabled && s.protected)}
                        onChange={(on) => request(s, on ? "enable" : "disable")}
                      />
                    ) : (
                      <span className="text-xs text-muted">{s.startup || "generated"}</span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
        {rows && shown.length === 0 && <Empty>No service matches.</Empty>}
      </Panel>
      {confirm && (
        <Dialog
          title={`${confirm.verb === "stop" ? "Stop" : "Disable"} ${confirm.row.unit}?`}
          confirmLabel={confirm.verb === "stop" ? "Stop service" : "Disable service"}
          onClose={() => setConfirm(null)}
          onConfirm={() => control(confirm.row, confirm.verb)}
        >
          {confirm.row.description && <p>{confirm.row.description}</p>}
          <p className="text-muted">
            {confirm.verb === "stop" ? "Programs that depend on it may stop working until it is started again." : isWindows ? "It keeps running now, but starts only when a program needs it." : "It keeps running now, but will not start at the next boot."}
          </p>
        </Dialog>
      )}
    </>
  );
}

function Startup() {
  const [entries, setEntries] = useState<AutostartEntry[] | null>(null);
  const { busy, error, setError, run } = useTask();
  const load = useCallback(async () => setEntries(await api.autostart()), []);
  useEffect(() => {
    void run("load", load);
  }, [load, run]);

  return (
    <>
      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      <Panel title="Startup apps" detail={isWindows ? "Each app here makes signing in slower. Switch off what you do not need right away; you can still open it yourself." : "Apps in ~/.config/autostart, launched when you log in."}>
        {entries?.length === 0 && <Empty>No apps are set to start when you log in.</Empty>}
        <ul className="pb-2">
          {entries?.map((e) => (
            <li key={e.file} className="flex items-center gap-4 px-4 py-2 hover:bg-raised/50">
              <div className="min-w-0 flex-1">
                <div>{e.name}</div>
                <div className="truncate text-xs text-muted" title={e.exec}>{e.comment || e.exec}</div>
              </div>
              <Switch
                on={e.enabled}
                label={`Start ${e.name} at login`}
                disabled={busy !== null}
                onChange={(on) => run(e.file, async () => {
                  await api.setAutostart(e.file, on);
                  await load();
                })}
              />
            </li>
          ))}
        </ul>
      </Panel>
    </>
  );
}
