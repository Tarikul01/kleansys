import { Lock } from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";
import { Button, Dialog, Empty, Notice, Page, Panel, SearchBox, Tag } from "../components/ui";
import { api, type PortKind, type PortRow } from "../lib/api";
import { message, plural } from "../lib/format";
import { usePolling } from "../lib/hooks";
import { isWindows } from "../lib/platform";

/** What usually listens there; a hint for ports whose program is hidden. */
const KNOWN: Record<number, string> = {
  21: "FTP server",
  22: "Remote login (SSH)",
  25: "Mail server",
  53: "Name lookup (DNS)",
  80: "Web server (HTTP)",
  111: "Network file sharing (RPC)",
  135: "Windows RPC",
  139: "File sharing (NetBIOS)",
  443: "Web server (HTTPS)",
  445: "File sharing (SMB)",
  631: "Printing (CUPS)",
  2049: "Network file sharing (NFS)",
  3306: "MySQL or MariaDB",
  3389: "Remote Desktop",
  5432: "PostgreSQL",
  5672: "RabbitMQ",
  6379: "Redis",
  9200: "Elasticsearch",
  11211: "Memcached",
  27017: "MongoDB",
};

const GROUPS: { kind: PortKind; title: string; detail: string; empty: string }[] = [
  {
    kind: "project",
    title: "Your projects",
    detail: "Development servers, such as React, Next.js, Vite, Django or Laravel. Stop one to use its port for another project.",
    empty: "No project is using a port right now.",
  },
  {
    kind: "container",
    title: "Docker containers",
    detail: "Stopping one keeps the container and its data, so you can start it again later.",
    empty: "No running container uses a port.",
  },
  {
    kind: "app",
    title: "Other apps",
    detail: "Apps you opened, such as a code editor. They are not projects.",
    empty: "No other app of yours uses a port.",
  },
  {
    kind: "system",
    title: "System ports",
    detail: "Shown for information only.",
    empty: "No system port found.",
  },
];

type Target = { row: PortRow; force: boolean };
const title = (row: PortRow) => row.name || KNOWN[row.port] || "System program";
const isPort = (text: string) => /^\d{1,5}$/.test(text) && Number(text) >= 1 && Number(text) <= 65535;

export function Ports({ active }: { active: boolean }) {
  const [rows, setRows] = useState<PortRow[] | null>(null);
  const [query, setQuery] = useState("");
  const [target, setTarget] = useState<Target | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [result, setResult] = useState<{ kind: "good" | "warn" | "bad"; text: string } | null>(null);
  const [failed, setFailed] = useState<string | null>(null);

  const load = async () => {
    try {
      setRows(await api.ports());
      setFailed(null);
    } catch (e) {
      setFailed(message(e));
    }
  };
  usePolling(load, 4000, active);

  const q = query.trim().toLowerCase();
  const shown = useMemo(
    () => (rows ?? []).filter((r) => !q || (/^\d+$/.test(q) ? String(r.port).startsWith(q) : `${title(r)} ${r.program} ${r.folder ?? ""} ${r.command} ${r.user}`.toLowerCase().includes(q))),
    [rows, q],
  );
  const free = rows !== null && isPort(q) && !rows.some((r) => r.port === Number(q));

  const stop = async ({ row, force }: Target) => {
    setTarget(null);
    setResult(null);
    setBusy(`${row.port} ${row.id}`);
    try {
      const outcome = await api.stopPort(row, force);
      if (outcome === "stillRunning") setTarget({ row, force: true });
      else if (outcome === "restarted") setResult({ kind: "warn", text: `${title(row)} was stopped, but port ${row.port} is in use again. A tool such as PM2 or nodemon probably started it again, so stop that tool instead.` });
      else setResult({ kind: "good", text: `${title(row)} was stopped. Port ${row.port} is free now.` });
    } catch (e) {
      setResult({ kind: "bad", text: message(e) });
    } finally {
      await load();
      setBusy(null);
    }
  };

  return (
    <Page
      title="Ports"
      subtitle="See which program uses which port, and free a port that another project needs."
      actions={<SearchBox value={query} onChange={setQuery} placeholder="Search port, project or program" />}
    >
      {failed && <Notice kind="bad">{failed}</Notice>}
      {result && <Notice kind={result.kind} onClose={() => setResult(null)}>{result.text}</Notice>}
      {free && <Notice kind="good">Port {Number(q)} is free. No program is using it.</Notice>}
      {!rows && !failed && <Notice kind="info">Reading ports…</Notice>}
      {rows && GROUPS.map((g) => {
        const items = shown.filter((r) => r.kind === g.kind);
        if (q && items.length === 0) return null;
        return (
          <Panel key={g.kind} title={`${g.title} (${items.length})`} detail={g.detail}>
            {g.kind === "app" && items.length > 0 && (
              <Warning>Stopping one of these can close the app, and unsaved work may be lost.</Warning>
            )}
            {g.kind === "system" && items.length > 0 && (
              <Warning>
                {isWindows ? "Windows" : "Your computer"} needs these, for example for the internet, printing or background services. Stopping them can cause problems, so KleanSys keeps them locked.
              </Warning>
            )}
            {items.length === 0 ? <Empty>{g.empty}</Empty> : (
              <ul className="pb-2">
                {items.map((r) => (
                  <Row key={`${r.port} ${r.id}`} row={r} busy={busy === `${r.port} ${r.id}`} locked={busy !== null} onStop={() => setTarget({ row: r, force: false })} />
                ))}
              </ul>
            )}
          </Panel>
        );
      })}
      {rows && q && shown.length === 0 && !free && <Empty>No port matches your search.</Empty>}
      {target && <Confirm {...target} onClose={() => setTarget(null)} onConfirm={() => void stop(target)} />}
    </Page>
  );
}

function Warning({ children }: { children: ReactNode }) {
  return <p className="mx-4 mb-2 rounded-md bg-raised px-3 py-2 text-xs text-warn">{children}</p>;
}

function Row({ row, busy, locked, onStop }: { row: PortRow; busy: boolean; locked: boolean; onStop: () => void }) {
  const name = title(row);
  const detail =
    row.kind === "project" ? [row.program !== name && row.program, row.folder ?? row.command]
    : row.kind === "container" ? [row.program, row.user && `project ${row.user}`]
    : row.kind === "app" ? [row.command]
    : [row.name && KNOWN[row.port], row.user && `run by ${row.user}`];
  return (
    <li className="flex items-center gap-4 px-4 py-2 hover:bg-raised/50">
      <span className="w-14 shrink-0 text-[length:1rem] font-medium tabular-nums select-text">{row.port}</span>
      <div className="min-w-0 flex-1">
        <div className="truncate">{name}</div>
        <div className="truncate text-xs text-muted" title={row.command || undefined}>{detail.filter(Boolean).join(" · ")}</div>
      </div>
      {row.network && (
        <span title="Other computers on your network may be able to open it, unless a firewall blocks them"><Tag tone="muted">open to network</Tag></span>
      )}
      <span className="flex w-20 shrink-0 justify-end">
        {row.kind === "system" ? (
          <span className="inline-flex items-center gap-1 text-xs text-muted"><Lock size={12} />Locked</span>
        ) : (
          <Button small busy={busy} disabled={locked} aria-label={`Stop ${name} on port ${row.port}`} onClick={onStop}>Stop</Button>
        )}
      </span>
    </li>
  );
}

function Confirm({ row, force, onClose, onConfirm }: Target & { onClose: () => void; onConfirm: () => void }) {
  const name = title(row);
  return (
    <Dialog
      title={force ? `${name} did not stop. Force it?` : `Stop ${name} on port ${row.port}?`}
      danger={force || row.kind === "app"}
      confirmLabel={force ? "Force stop" : row.kind === "app" ? "Stop anyway" : "Stop"}
      onClose={onClose}
      onConfirm={onConfirm}
    >
      {row.kind === "container" ? (
        <>
          <p>The container stops, and port {row.port} becomes free. Its data stays.</p>
          <p className="text-muted">Projects that use this container, for example as their database, stop working until you start it again.</p>
        </>
      ) : (
        <>
          <p className="font-mono text-xs break-all text-muted select-text">
            {plural(row.pids.length, "process", "processes")} (PID {row.pids.join(", ")}) · {row.command || row.program}
          </p>
          {row.kind === "app" && <p>This is an app, not a project. It may close completely or stop working properly until you open it again.</p>}
          {force ? <p>It stops at once, and work it has not saved is lost.</p>
            : row.kind === "project" && <p>The server stops, and port {row.port} becomes free. Your project files stay as they are, and you can start it again with your usual command.</p>}
        </>
      )}
    </Dialog>
  );
}
