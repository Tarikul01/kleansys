import { ExternalLink, Gauge, HardDrive, type LucideIcon, PackageOpen, Power, ShieldCheck, Sparkles, Wifi } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { Button, Dialog, Notice, Page, Panel, Stat, Switch } from "../components/ui";
import { api, type AutostartEntry, type Performance, type SystemTool } from "../lib/api";
import { usePolling, useTask } from "../lib/hooks";
import { memory, percent } from "../lib/format";

type Tool = { id: SystemTool; title: string; icon: LucideIcon; what: string; time: string; button: string; done: string };
const TOOLS: Tool[] = [
  {
    id: "optimize-drive",
    title: "Optimize the Windows drive",
    icon: HardDrive,
    what: "Trims an SSD or defragments a hard disk, whichever you have.",
    time: "An SSD takes a minute or so. A hard disk can take hours.",
    button: "Optimize",
    done: "The drive is optimized.",
  },
  {
    id: "repair-files",
    title: "Repair Windows files",
    icon: ShieldCheck,
    what: "Checks the files of Windows and replaces damaged ones (sfc /scannow). Helps against crashes and odd errors.",
    time: "Takes about 10 to 30 minutes.",
    button: "Check and repair",
    done: "The check is finished. The terminal below shows what it found.",
  },
  {
    id: "clean-components",
    title: "Remove replaced Windows parts",
    icon: PackageOpen,
    what: "Deletes old versions of Windows parts that updates have replaced (DISM). Often frees several GB.",
    time: "Takes about 5 to 30 minutes.",
    button: "Remove",
    done: "Replaced Windows parts were removed.",
  },
];

/** Only things that measurably help: no registry cleaning and no "RAM booster". */
export function SpeedUp({ active, go }: { active: boolean; go: (id: string) => void }) {
  const [settings, setSettings] = useState<Performance | null>(null);
  const [startup, setStartup] = useState<AutostartEntry[]>([]);
  const [ram, setRam] = useState<{ used: number; total: number } | null>(null);
  const [asking, setAsking] = useState<Tool | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const { busy, error, setError, run } = useTask();

  const load = useCallback(async () => {
    setSettings(await api.performance());
    setStartup(await api.autostart());
  }, []);
  useEffect(() => {
    if (active) void run("load", load);
  }, [active, load, run]);
  usePolling(async () => {
    await api.metrics().then((m) => setRam(m.memory), () => undefined);
  }, 3000, active);

  const act = (name: string, text: string | null, fn: () => Promise<void>) => {
    setDone(null);
    void run(name, async () => {
      await fn();
      await load();
      setDone(text);
    });
  };
  const locked = busy !== null;
  const starting = startup.filter((e) => e.enabled).length;
  const plan = settings?.plans.find((p) => p.active);

  return (
    <Page title="Speed up" subtitle="Settings and maintenance that make Windows start faster and run better.">
      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      {done && <Notice kind="good" onClose={() => setDone(null)}>{done}</Notice>}

      <div className="grid gap-5 lg:grid-cols-3">
        <Stat icon={Power} label="Start with Windows" value={String(starting)} detail={starting === 1 ? "app" : "apps"} />
        <Stat icon={Gauge} label="Memory in use" value={ram ? `${Math.round(percent(ram))}%` : "…"} detail={ram ? `${memory(ram.used)} of ${memory(ram.total)}` : "Reading…"} />
        <Stat icon={Sparkles} label="Power plan" value={plan?.name ?? "Standard"} detail="How Windows balances speed and energy" />
      </div>

      <Panel title="Quick wins">
        <ul className="pb-2">
          <Row
            title="Fewer apps at startup"
            text={starting > 0 ? `${starting} ${starting === 1 ? "app starts" : "apps start"} with Windows. Switching some off is the best way to a faster start.` : "No apps slow down your start."}
          >
            <Button tone="primary" onClick={() => go("services")}>Choose apps</Button>
          </Row>
          <Row title="Free disk space" text="Windows slows down when its drive is nearly full. Clean caches, logs and the Recycle Bin.">
            <Button onClick={() => go("cleaner")}>Open cleaner</Button>
          </Row>
          <Row title="Clear the DNS cache" text="Helps when some websites do not load. Windows looks up addresses again.">
            <Button busy={busy === "dns"} disabled={locked} onClick={() => act("dns", "The DNS cache is cleared.", api.flushDns)}>
              {busy !== "dns" && <Wifi size={15} />} Clear
            </Button>
          </Row>
        </ul>
      </Panel>

      {settings && (
        <Panel title="Look and power" detail="Takes effect right away. You can switch it back any time.">
          <ul className="pb-2">
            <Row title="Transparency effects" text="See-through taskbar and windows. Switch off on a computer with weak graphics.">
              <Switch on={settings.transparency} label="Transparency effects" disabled={locked} onChange={(on) => act("effect", null, () => api.setEffect("transparency", on))} />
            </Row>
            <Row title="Animations" text="Windows that fade and slide. Without them everything opens at once.">
              <Switch on={settings.animations} label="Animations" disabled={locked} onChange={(on) => act("effect", null, () => api.setEffect("animations", on))} />
            </Row>
            {settings.plans.length > 1 && (
              <Row title="Power plan" text="High performance is faster but uses more battery and makes more heat.">
                <select
                  aria-label="Power plan"
                  className="rounded-md bg-raised px-2.5 py-1.5"
                  disabled={locked}
                  value={plan?.id}
                  onChange={(e) => {
                    const id = e.target.value;
                    act("plan", null, () => api.setPowerPlan(id));
                  }}
                >
                  {settings.plans.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
                </select>
              </Row>
            )}
          </ul>
        </Panel>
      )}

      <Panel title="Maintenance" detail="Tools that come with Windows. They need administrator rights, and their progress shows in the terminal below.">
        <ul className="pb-2">
          {TOOLS.map((t) => (
            <Row key={t.id} icon={t.icon} title={t.title} text={`${t.what} ${t.time}`}>
              <Button busy={busy === t.id} disabled={locked} onClick={() => setAsking(t)}>{t.button}</Button>
            </Row>
          ))}
          <Row title="More in Windows Settings" text="Remove a previous Windows version, or let Windows clean up by itself (Storage Sense).">
            <Button disabled={locked} onClick={() => act("settings", null, () => api.openSettings("storage"))}><ExternalLink size={15} /> Open</Button>
          </Row>
        </ul>
      </Panel>

      {asking && (
        <Dialog
          title={`${asking.title}?`}
          confirmLabel={asking.button}
          onClose={() => setAsking(null)}
          onConfirm={() => {
            setAsking(null);
            act(asking.id, asking.done, () => api.runTool(asking.id));
          }}
        >
          <p>{asking.what}</p>
          <p className="text-muted">{asking.time} You can keep using the computer, but do not switch it off.</p>
          <p className="text-muted">Windows asks for your permission first.</p>
        </Dialog>
      )}
    </Page>
  );
}

function Row({ icon: Icon, title, text, children }: { icon?: LucideIcon; title: string; text: string; children: ReactNode }) {
  return (
    <li className="flex items-center gap-4 px-4 py-2.5 hover:bg-raised/50">
      {Icon && <span className="rounded-md bg-raised p-2 text-accent"><Icon size={18} /></span>}
      <div className="min-w-0 flex-1">
        <div>{title}</div>
        <div className="mt-0.5 text-xs text-muted">{text}</div>
      </div>
      {children}
    </li>
  );
}
