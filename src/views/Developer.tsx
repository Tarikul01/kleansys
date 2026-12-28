import { RefreshCw } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { CleanerPanel } from "../components/CleanerPanel";
import { Button, Check, Dialog, Empty, Notice, Page, Panel, Tabs } from "../components/ui";
import { api, type DockerImage, type DockerOverview } from "../lib/api";
import { bytes, plural, sum } from "../lib/format";
import { useSelection, useTask } from "../lib/hooks";

export function Developer({ active }: { active: boolean }) {
  const [tab, setTab] = useState<"docker" | "caches">("docker");
  return (
    <Page title="Docker & developer tools" subtitle="Reclaim space from containers, images, package managers and editors.">
      <Tabs tabs={[{ id: "docker", label: "Docker" }, { id: "caches", label: "Developer caches" }]} value={tab} onChange={setTab} />
      <div hidden={tab !== "docker"} className={tab === "docker" ? "contents" : ""}>
        <Docker active={active && tab === "docker"} />
      </div>
      <div hidden={tab !== "caches"} className={tab === "caches" ? "contents" : ""}>
        <CleanerPanel scope="developer" intro="Scan for package manager, compiler and editor caches in your home folder." />
      </div>
    </Page>
  );
}

type Pending = { title: string; label: string; body: ReactNode; run: () => Promise<unknown> };

function Docker({ active }: { active: boolean }) {
  const [data, setData] = useState<DockerOverview | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);
  const [volumesToDelete, setVolumesToDelete] = useState<string[] | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const { busy, error, setError, run } = useTask();

  const load = useCallback(async () => setData(await api.docker()), []);
  useEffect(() => {
    if (active && data === null) void run("load", load);
  }, [active, data, load, run]);

  const act = (title: string, fn: () => Promise<unknown>) => {
    setPending(null);
    setVolumesToDelete(null);
    setDone(null);
    void run("act", async () => {
      try {
        const reply = await fn();
        setDone(typeof reply === "string" && reply ? `${title}. ${reply}` : `${title}.`);
      } finally {
        await load();
      }
    });
  };

  const refresh = (
    <Button onClick={() => run("load", load)} busy={busy === "load"} disabled={busy !== null}>
      {busy !== "load" && <RefreshCw size={14} />} Refresh
    </Button>
  );

  if (!data) {
    if (!error) return <Notice kind="info">Reading Docker storage…</Notice>;
    return (
      <>
        <Notice kind="bad">{error}</Notice>
        <div>{refresh}</div>
      </>
    );
  }
  if (data.unavailable) {
    return (
      <>
        <Notice kind="warn">{data.unavailable}</Notice>
        <div>{refresh}</div>
      </>
    );
  }

  const askImages = (images: DockerImage[]) =>
    setPending({
      title: `Remove ${plural(images.length, "image")}?`,
      label: "Remove images",
      body: (
        <>
          <NameList names={images.map((i) => (i.reference === i.id ? short(i.id) : i.reference))} />
          <p className="text-muted">Images from a registry can be pulled again. Images you built locally must be rebuilt.</p>
        </>
      ),
      run: () => api.removeImages(images.map((i) => i.reference)),
    });

  const imageColumns: Column<DockerImage>[] = [
    { head: "Repository", cell: (i) => (i.repository === "<none>" ? short(i.id) : i.repository) },
    { head: "Tag", cell: (i) => i.tag },
    { head: "Created", cell: (i) => i.created, nowrap: true },
    { head: "Size", cell: (i) => bytes(i.size), right: true },
  ];
  const locked = busy !== null;
  const buildCache = data.usage.find((u) => u.kind === "Build Cache");

  return (
    <>
      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      {done && <Notice kind="good" onClose={() => setDone(null)}>{done}</Notice>}

      <Usage usage={data.usage} actions={refresh} />

      <SelectTable
        title="Stopped containers"
        detail="Removing a container deletes files written inside it, but not its volumes."
        empty="No stopped containers."
        rows={data.containers}
        id={(c) => c.id}
        name={(c) => c.name}
        size={(c) => c.size}
        locked={locked}
        columns={[
          { head: "Name", cell: (c) => c.name },
          { head: "Image", cell: (c) => c.image },
          { head: "Status", cell: (c) => c.status, nowrap: true },
          { head: "Size", cell: (c) => bytes(c.size), right: true },
        ]}
        onRemove={(rows) =>
          setPending({
            title: `Remove ${plural(rows.length, "stopped container")}?`,
            label: "Remove containers",
            body: <NameList names={rows.map((c) => c.name)} />,
            run: () => api.removeContainers(rows.map((c) => c.id)),
          })
        }
      />
      <SelectTable
        title="Dangling images"
        detail="Untagged layers left behind by rebuilds. Not used by any container."
        empty="No dangling images."
        rows={data.danglingImages}
        id={(i) => i.id}
        name={(i) => short(i.id)}
        size={(i) => i.size}
        locked={locked}
        columns={imageColumns}
        onRemove={askImages}
      />
      <SelectTable
        title="Unused tagged images"
        detail="No container uses these right now, but they may be base images you still need."
        empty="Every tagged image is used by a container."
        rows={data.unusedImages}
        id={(i) => i.reference}
        name={(i) => i.reference}
        size={(i) => i.size}
        locked={locked}
        columns={imageColumns}
        onRemove={askImages}
      />

      <div className="grid gap-5 lg:grid-cols-2">
        <Panel title="Build cache" detail={buildCache ? `${bytes(buildCache.reclaimable)} reclaimable in ${plural(buildCache.total, "record")}` : undefined}>
          <div className="flex flex-wrap items-center gap-2 px-4 pb-4">
            {([false, true] as const).map((all) => (
              <Button
                key={String(all)}
                small
                disabled={locked || !buildCache?.reclaimable}
                onClick={() =>
                  setPending({
                    title: all ? "Prune the whole build cache?" : "Prune dangling build cache?",
                    label: "Prune cache",
                    body: <p className="text-muted">{all ? "The next build of every image starts from scratch and takes longer." : "Only cache that no image refers to is removed."}</p>,
                    run: () => api.pruneBuildCache(all),
                  })
                }
              >
                {all ? "Prune all cache" : "Prune dangling cache"}
              </Button>
            ))}
          </div>
        </Panel>
        <Panel title="Unused networks" detail={data.networks.length ? data.networks.map((n) => n.name).join(", ") : "Every network is in use."}>
          <div className="px-4 pb-4">
            <Button
              small
              disabled={locked || data.networks.length === 0}
              onClick={() =>
                setPending({
                  title: `Prune ${plural(data.networks.length, "unused network")}?`,
                  label: "Prune networks",
                  body: (
                    <>
                      <NameList names={data.networks.map((n) => n.name)} />
                      <p className="text-muted">Docker Compose recreates its networks on the next start.</p>
                    </>
                  ),
                  run: api.pruneNetworks,
                })
              }
            >
              Prune networks
            </Button>
          </div>
        </Panel>
      </div>

      <SelectTable
        title="Dangling volumes"
        detail="Not attached to any container. These often hold databases, and deleting them cannot be undone."
        empty="No dangling volumes."
        danger
        rows={data.volumes}
        id={(v) => v.name}
        name={(v) => v.name}
        size={(v) => v.size ?? 0}
        locked={locked}
        columns={[
          { head: "Volume", cell: (v) => v.name },
          { head: "Compose project", cell: (v) => v.project ?? "None" },
          { head: "Size", cell: (v) => (v.size === null ? "Unknown" : bytes(v.size)), right: true },
        ]}
        onRemove={(rows) => setVolumesToDelete(rows.map((v) => v.name))}
      />

      {pending && (
        <Dialog title={pending.title} confirmLabel={pending.label} onClose={() => setPending(null)} onConfirm={() => act(`${pending.label}: done`, pending.run)}>
          {pending.body}
        </Dialog>
      )}
      {volumesToDelete && (
        <VolumeDialog names={volumesToDelete} onClose={() => setVolumesToDelete(null)} onConfirm={(typed) => act("Volumes deleted", () => api.removeVolumes(volumesToDelete, typed))} />
      )}
    </>
  );
}

const short = (id: string) => id.replace("sha256:", "").slice(0, 12);

function NameList({ names }: { names: string[] }) {
  return (
    <ul className="max-h-56 overflow-y-auto rounded-md bg-base px-3 py-2 font-mono text-xs leading-5 select-text">
      {names.map((n) => <li key={n} className="break-all">{n}</li>)}
    </ul>
  );
}

function VolumeDialog({ names, onClose, onConfirm }: { names: string[]; onClose: () => void; onConfirm: (typed: string) => void }) {
  const [typed, setTyped] = useState("");
  return (
    <Dialog
      danger
      title={`Permanently delete ${plural(names.length, "volume")}?`}
      confirmLabel="Delete volumes"
      confirmDisabled={typed !== "DELETE"}
      onClose={onClose}
      onConfirm={() => onConfirm(typed)}
    >
      <p>All data in these volumes will be lost, including any databases. There is no undo and no Trash.</p>
      <NameList names={names} />
      <label className="flex flex-col gap-1.5 text-muted">
        Type DELETE to confirm
        <input value={typed} onChange={(e) => setTyped(e.target.value)} autoFocus autoComplete="off" className="rounded-md bg-base px-3 py-2 font-mono text-ink" />
      </label>
    </Dialog>
  );
}

/** Each kind gets its own bar on a shared scale; the lighter part is reclaimable. */
function Usage({ usage, actions }: { usage: DockerOverview["usage"]; actions: ReactNode }) {
  const largest = Math.max(1, ...usage.map((u) => u.size));
  return (
    <Panel title="Storage" detail={`${bytes(sum(usage, (u) => u.size))} used by Docker, ${bytes(sum(usage, (u) => u.reclaimable))} reclaimable`} actions={actions}>
      <div className="flex flex-col gap-3 px-4 pt-1 pb-4">
        {usage.map((u) => {
          const free = Math.min(u.reclaimable, u.size);
          const width = (n: number) => `${(n / largest) * 100}%`;
          return (
            <div key={u.kind} className="grid grid-cols-[7rem_1fr_18rem] items-center gap-4" title={`${u.kind}: ${bytes(u.size - free)} in use, ${bytes(free)} reclaimable`}>
              <span>{u.kind === "Local Volumes" ? "Volumes" : u.kind}</span>
              <div className="flex h-2.5 gap-0.5">
                {u.size > free && <div className="rounded-r bg-series-1" style={{ width: width(u.size - free) }} />}
                {free > 0 && <div className="rounded-r bg-series-2" style={{ width: width(free) }} />}
              </div>
              <span className="text-right text-xs text-muted tabular-nums">
                {u.active} of {u.total} active · {bytes(u.size)} · {bytes(free)} reclaimable
              </span>
            </div>
          );
        })}
        <div className="flex gap-5 text-xs text-muted">
          <span className="flex items-center gap-1.5"><span className="size-2 rounded-sm bg-series-1" /> In use</span>
          <span className="flex items-center gap-1.5"><span className="size-2 rounded-sm bg-series-2" /> Reclaimable</span>
        </div>
      </div>
    </Panel>
  );
}

type Column<T> = { head: string; cell: (row: T) => ReactNode; right?: boolean; nowrap?: boolean };

function SelectTable<T>({ title, detail, empty, rows, id, name, size, columns, locked, danger, onRemove }: {
  title: string;
  detail: string;
  empty: string;
  rows: T[];
  id: (row: T) => string;
  name: (row: T) => string;
  size: (row: T) => number;
  columns: Column<T>[];
  locked: boolean;
  danger?: boolean;
  onRemove: (rows: T[]) => void;
}) {
  const { selected, toggle } = useSelection();
  // Rows may have disappeared since they were selected.
  const chosen = rows.filter((r) => selected.has(id(r)));
  const tone = danger ? "danger" : "plain";
  return (
    <Panel
      title={title}
      detail={detail}
      actions={
        rows.length > 0 && (
          <>
            <Button small tone={tone} disabled={locked || chosen.length === 0} onClick={() => onRemove(chosen)}>
              Remove selected{chosen.length > 0 && ` (${bytes(sum(chosen, size))})`}
            </Button>
            {!danger && <Button small disabled={locked} onClick={() => onRemove(rows)}>Remove all</Button>}
          </>
        )
      }
    >
      {rows.length === 0 ? (
        <Empty>{empty}</Empty>
      ) : (
        <div className="max-h-80 overflow-auto pb-2">
          <table className="w-full text-left">
            <thead className="sticky top-0 bg-panel text-xs text-muted">
              <tr>
                <th className="w-10 py-1.5 pl-4">
                  <Check
                    label={`Select all ${title.toLowerCase()}`}
                    checked={chosen.length === rows.length}
                    partial={chosen.length > 0}
                    disabled={locked}
                    onChange={(on) => toggle(rows.map(id), on)}
                  />
                </th>
                {columns.map((c) => <th key={c.head} className={`px-2 py-1.5 font-normal last:pr-4 ${c.right ? "text-right" : ""}`}>{c.head}</th>)}
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={id(r)} className="hover:bg-raised/50">
                  <td className="py-1.5 pl-4">
                    <Check label={`Select ${name(r)}`} checked={selected.has(id(r))} disabled={locked} onChange={(on) => toggle([id(r)], on)} />
                  </td>
                  {columns.map((c) => (
                    <td key={c.head} className={`px-2 py-1.5 last:pr-4 ${c.right ? "text-right whitespace-nowrap tabular-nums" : c.nowrap ? "whitespace-nowrap" : "break-all"}`}>
                      {c.cell(r)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Panel>
  );
}
