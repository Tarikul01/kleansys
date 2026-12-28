import { ArrowDown, ArrowUp, AppWindow, FolderHeart, HardDrive, Lock, MemoryStick, RefreshCw, Trash2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Donut } from "../components/Donut";
import { Button, Check, Dialog, Empty, Notice, Page, Panel, SearchBox, Stat, Tabs, Tag } from "../components/ui";
import { api, type AppUsage, type InstalledApp, type UninstallPlan } from "../lib/api";
import { bytes, memory, plural, sum } from "../lib/format";
import { usePolling, useSelection, useTask } from "../lib/hooks";
import { isWindows } from "../lib/platform";

type SortKey = "name" | "size" | "data" | "memory" | "cpu";
const NOTHING: AppUsage = { memory: 0, cpu: 0, processes: 0 };
const SOURCES = { deb: "APT", snap: "Snap", flatpak: "Flatpak", desktop: "Desktop", store: "Store" };
const TOP = 6;

type Kind = InstalledApp["kind"];
const kinds = (): { id: Kind; label: string; one: string; many?: string }[] => [
  { id: "app", label: "Installed apps", one: "installed app" },
  { id: "system", label: "System apps", one: "system app" },
  isWindows ? { id: "command", label: "Runtimes & drivers", one: "runtime or driver", many: "runtimes and drivers" } : { id: "command", label: "Command-line packages", one: "package" },
];

export function Apps({ active }: { active: boolean }) {
  const [apps, setApps] = useState<InstalledApp[] | null>(null);
  const [usage, setUsage] = useState<Record<string, AppUsage>>({});
  const [kind, setKind] = useState<Kind>("app");
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({ key: "size", desc: true });
  const [target, setTarget] = useState<{ app: InstalledApp; plan: UninstallPlan } | null>(null);
  const [done, setDone] = useState<{ name: string; freed: number; errors: string[] } | null>(null);
  const { selected, toggle, replace } = useSelection();
  const { busy, error, setError, run } = useTask();

  const load = useCallback(async () => {
    setApps(await api.apps());
    setUsage(await api.appUsage());
  }, []);
  useEffect(() => {
    void run("load", load);
  }, [load, run]);
  usePolling(async () => {
    // A missed reading only leaves the previous numbers on screen.
    if (apps && busy === null) await api.appUsage().then(setUsage, () => undefined);
  }, 5000, active);

  const use = (a: InstalledApp) => usage[a.id] ?? NOTHING;
  const value = (a: InstalledApp, key: Exclude<SortKey, "name">) => (key === "size" || key === "data" ? a[key] : use(a)[key]);
  const ofKind = useMemo(() => (apps ?? []).filter((a) => a.kind === kind), [apps, kind]);
  const current = kinds().find((k) => k.id === kind);
  const q = query.trim().toLowerCase();
  const shown = ofKind
    .filter((a) => !q || `${a.name} ${a.id} ${a.summary}`.toLowerCase().includes(q))
    .sort((a, b) => {
      const { key, desc } = sort;
      const order = key === "name" ? a.name.localeCompare(b.name) : value(a, key) - value(b, key);
      return (desc ? -order : order) || a.name.localeCompare(b.name);
    });
  const largest = [...ofKind].sort((a, b) => b.size + b.data - a.size - a.data).slice(0, TOP);

  const ask = (app: InstalledApp) => {
    setDone(null);
    void run(app.id, async () => {
      const plan = await api.planUninstall(app.id);
      replace(plan.related.map((_, n) => String(n)));
      setTarget({ app, plan });
    });
  };
  const uninstall = () => {
    if (!target) return;
    const { app, plan } = target;
    const parts = plan.related.flatMap((_, n) => (selected.has(String(n)) ? [n] : []));
    setTarget(null);
    void run(app.id, async () => {
      const result = await api.uninstall(app.id, parts);
      setDone({ name: app.name, ...result });
      await load();
    });
  };

  const header = (key: SortKey, label: string, className = "") => (
    <th className={`px-2 py-1.5 font-normal ${className}`} aria-sort={sort.key === key ? (sort.desc ? "descending" : "ascending") : "none"}>
      <button type="button" className="inline-flex items-center gap-1 hover:text-ink" onClick={() => setSort({ key, desc: sort.key === key ? !sort.desc : key !== "name" })}>
        {label}
        {sort.key === key && (sort.desc ? <ArrowDown size={12} /> : <ArrowUp size={12} />)}
      </button>
    </th>
  );

  if (!active) return null;
  return (
    <Page title="Installed apps" subtitle="See what each app uses, and remove the ones you do not need together with their files.">
      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      {done && (
        <Notice kind={done.errors.length > 0 ? "warn" : "good"} onClose={() => setDone(null)}>
          {done.name} was uninstalled. About {bytes(done.freed)} freed.
          {done.errors.length > 0 && (
            <ul className="mt-1.5 list-disc pl-4 text-muted">{done.errors.map((e) => <li key={e}>{e}</li>)}</ul>
          )}
          {!isWindows && <p className="mt-1 text-muted">Libraries it no longer needs appear in System cleaner as orphaned dependencies.</p>}
        </Notice>
      )}

      {apps && (
        <>
          <Overview apps={apps} usage={usage} />
          <div className="grid gap-5 lg:grid-cols-2">
            <Panel title="What takes the space">
              <Donut label="Space used by software" caption="in total" segments={breakdown(apps)} />
            </Panel>
            {largest.length > 0 && <Largest apps={largest} />}
          </div>
        </>
      )}

      <div className="flex flex-wrap items-center justify-between gap-3">
        <Tabs tabs={kinds().map((k) => ({ id: k.id, label: `${k.label}${apps ? ` (${apps.filter((a) => a.kind === k.id).length})` : ""}` }))} value={kind} onChange={setKind} />
        <div className="flex items-center gap-2">
          <SearchBox value={query} onChange={setQuery} placeholder="Search apps" />
          <Button onClick={() => run("load", load)} busy={busy === "load"} disabled={busy !== null}>
            {busy !== "load" && <RefreshCw size={14} />} Refresh
          </Button>
        </div>
      </div>

      {kind === "system" && <Notice kind="info">{isWindows ? "Windows" : "Your desktop"} needs these apps, so they cannot be uninstalled.</Notice>}
      {isWindows && kind === "command" && <Notice kind="info">Other programs or your hardware need these, so they cannot be uninstalled here.</Notice>}

      <Panel
        title={apps ? plural(shown.length, current?.one ?? "app", current?.many) : busy ? "Reading installed apps…" : "Apps unavailable"}
        detail={apps && `${bytes(sum(shown, (a) => a.size))} installed, ${bytes(sum(shown, (a) => a.data))} of settings, caches and data in your home folder`}
      >
        <table className="w-full table-fixed text-left">
          <thead className="text-xs text-muted">
            <tr>
              {header("name", "Name", "pl-4")}
              {header("size", "App", "w-22 text-right")}
              {header("data", "Your files", "w-24 text-right")}
              {header("memory", "Memory", "w-24 text-right")}
              {header("cpu", "CPU", "w-18 text-right")}
              <th className="w-32 pr-4"><span className="sr-only">Actions</span></th>
            </tr>
          </thead>
          <tbody>
            {shown.map((a) => {
              const u = use(a);
              return (
                <tr key={a.id} className="hover:bg-raised/50">
                  <td className="py-1.5 pr-2 pl-4">
                    <div className="flex items-center gap-2">
                      <span className="truncate" title={`${a.name} ${a.version}`}>{a.name}</span>
                      {a.source !== "deb" && a.source !== "desktop" && <Tag tone="muted">{SOURCES[a.source]}</Tag>}
                      {u.processes > 0 && <Tag tone="good">Running</Tag>}
                    </div>
                    <div className="truncate text-xs text-muted" title={a.summary}>{a.summary}</div>
                  </td>
                  <td className="px-2 text-right tabular-nums">{bytes(a.size)}</td>
                  <td className="px-2 text-right tabular-nums">{a.data > 0 ? bytes(a.data) : "–"}</td>
                  <td className="px-2 text-right tabular-nums">{u.processes > 0 ? memory(u.memory) : "–"}</td>
                  <td className="px-2 text-right tabular-nums">{u.processes > 0 ? `${u.cpu.toFixed(1)}%` : "–"}</td>
                  <td className="pr-4 text-right">
                    {a.locked ? (
                      <span className="inline-flex text-muted" title={a.locked}><Lock size={14} aria-label={a.locked} /></span>
                    ) : (
                      <Button small className="text-danger!" busy={busy === a.id} disabled={busy !== null} aria-label={`Uninstall ${a.name}`} onClick={() => ask(a)}>
                        {busy !== a.id && <Trash2 size={13} />} Uninstall
                      </Button>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
        {apps && shown.length === 0 && <Empty>{q ? "Nothing matches your search." : "Nothing here."}</Empty>}
      </Panel>

      {target && <UninstallDialog {...target} selected={selected} toggle={toggle} onConfirm={uninstall} onClose={() => setTarget(null)} />}
    </Page>
  );
}

/** The headline numbers for apps the user can manage. */
function Overview({ apps, usage }: { apps: InstalledApp[]; usage: Record<string, AppUsage> }) {
  const own = apps.filter((a) => a.kind === "app");
  const running = own.flatMap((a) => usage[a.id] ?? []).filter((u) => u.processes > 0);
  const data = sum(own, (a) => a.data);
  return (
    <div className="grid grid-cols-2 gap-5 lg:grid-cols-4">
      <Stat icon={AppWindow} label="Installed apps" value={own.length.toLocaleString()} detail={`${running.length} running now`} />
      <Stat icon={HardDrive} label="Space they use" value={bytes(sum(own, (a) => a.size) + data)} detail="Apps and their files" />
      <Stat icon={FolderHeart} label="Your files in apps" value={bytes(data)} detail="Settings, caches and data" />
      <Stat icon={MemoryStick} label="Memory in use" value={memory(sum(running, (u) => u.memory))} detail="By running apps" />
    </div>
  );
}

const breakdown = (apps: InstalledApp[]) => {
  const size = (kind: Kind) => sum(apps.filter((a) => a.kind === kind), (a) => a.size);
  return [
    { name: "Installed apps", size: size("app"), color: "var(--color-series-1)" },
    { name: "Your files in apps", size: sum(apps, (a) => a.data), color: "var(--color-series-2)", note: "Settings, caches and data" },
    { name: "System apps", size: size("system"), color: "var(--color-series-3)", note: isWindows ? "Needed by Windows" : "Needed by your desktop" },
    { name: isWindows ? "Runtimes & drivers" : "Command-line packages", size: size("command"), color: "var(--color-series-4)" },
  ];
};

/** Disk space of the largest apps: the app itself and its files at home. */
function Largest({ apps }: { apps: InstalledApp[] }) {
  const top = Math.max(1, ...apps.map((a) => a.size + a.data));
  const parts = [
    { key: "size", label: "App", color: "var(--color-series-1)" },
    { key: "data", label: "Your files", color: "var(--color-series-2)" },
  ] as const;
  return (
    <Panel
      title="Largest on disk"
      actions={parts.map((p) => (
        <span key={p.key} className="ml-3 flex items-center gap-1.5 text-xs text-muted">
          <span className="size-2.5 rounded-sm" style={{ background: p.color }} />
          {p.label}
        </span>
      ))}
    >
      <ul className="flex flex-col gap-2 px-4 pb-4 text-xs">
        {apps.map((a) => (
          <li key={a.id} className="flex items-center gap-3" title={`${a.name}: app ${bytes(a.size)}, your files ${bytes(a.data)}`}>
            <span className="w-32 shrink-0 truncate">{a.name}</span>
            <span className="flex h-2.5 min-w-0 flex-1 gap-0.5">
              {parts.map((p) => a[p.key] > 0 && <span key={p.key} className="min-w-0.5 last:rounded-r" style={{ width: `${(a[p.key] / top) * 100}%`, background: p.color }} />)}
            </span>
            <span className="w-16 shrink-0 text-right text-muted tabular-nums">{bytes(a.size + a.data)}</span>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

function UninstallDialog({ app, plan, selected, toggle, onConfirm, onClose }: {
  app: InstalledApp;
  plan: UninstallPlan;
  selected: ReadonlySet<string>;
  toggle: (keys: string[], on: boolean) => void;
  onConfirm: () => void;
  onClose: () => void;
}) {
  const own = app.id.slice(app.id.lastIndexOf(":") + 1);
  const others = plan.packages.filter((p) => !app.id.endsWith(`:${p.label}`) && p.label !== own);
  const keys = plan.related.map((_, n) => String(n));
  const on = keys.filter((k) => selected.has(k)).length;
  const total = sum(plan.packages, (p) => p.size) + sum(plan.related.filter((_, n) => selected.has(String(n))), (r) => r.size);
  return (
    <Dialog title={`Uninstall ${app.name}?`} danger confirmLabel={`Uninstall (${bytes(total)})`} confirmDisabled={plan.running > 0} onConfirm={onConfirm} onClose={onClose}>
      {plan.running > 0 && <Notice kind="warn">{app.name} is running. Close it, then click Uninstall again.</Notice>}
      {app.source === "desktop" && (
        <p>Its own uninstaller opens. Follow its steps to the end, then KleanSys deletes the files ticked below. If you cancel it, nothing is deleted.</p>
      )}
      {others.length > 0 && (
        <div>
          <p>These packages need it, so they are removed too:</p>
          <p className="mt-1 max-h-24 overflow-y-auto font-mono text-xs break-words text-muted select-text">{others.map((p) => p.label).join(", ")}</p>
          {others.some((p) => p.label.startsWith("ubuntu-desktop")) && (
            <p className="mt-1 text-xs text-warn">ubuntu-desktop is only a bundle of default apps, so your desktop keeps working. Reinstall it before upgrading to a new Ubuntu release.</p>
          )}
        </div>
      )}
      {plan.related.length > 0 ? (
        <div>
          <label className="flex items-center gap-3 py-1">
            <Check label="Delete all of its files" checked={on === keys.length} partial={on > 0} onChange={(v) => toggle(keys, v)} />
            <span>Also delete its files in your home folder</span>
          </label>
          <ul className="mt-1 max-h-60 overflow-y-auto rounded-md bg-base py-1">
            {plan.related.map((r, n) => (
              <li key={r.path}>
                <label className="flex items-center gap-3 px-3 py-1.5 hover:bg-raised/50">
                  <Check label={r.path} checked={selected.has(keys[n])} onChange={(v) => toggle([keys[n]], v)} />
                  <span className="min-w-0 flex-1 text-xs break-all">
                    {r.kind} <span className="ml-1 font-mono text-muted">{r.path}</span>
                  </span>
                  <span className="text-xs text-muted tabular-nums">{bytes(r.size)}</span>
                </label>
              </li>
            ))}
          </ul>
        </div>
      ) : (
        <p className="text-muted">It has no files of its own in your home folder.</p>
      )}
      {on > 0 && (
        <p className="flex gap-2 text-danger">
          <Trash2 size={16} className="mt-0.5 shrink-0" />
          Ticked files are deleted permanently, including saved logins, history and settings. Untick what you want to keep.
        </p>
      )}
    </Dialog>
  );
}
