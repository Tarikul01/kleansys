import { AlertTriangle, ArrowDown, Container, Eye, RefreshCw, ShieldCheck, Sparkles, Trash2 } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { CleanerPanel } from "../components/CleanerPanel";
import { Donut } from "../components/Donut";
import { Gauge } from "../components/Gauge";
import { Button, Check, Dialog, Empty, Notice, Page, Panel, showPanels, Tabs } from "../components/ui";
import { api, type DockerImage, type DockerOverview } from "../lib/api";
import { bytes, plural, sum } from "../lib/format";
import { useSelection, useTask } from "../lib/hooks";
import { isWindows } from "../lib/platform";
import { DockerApps, type DockerPick, imageName, shortId as short } from "./DockerApps";

export function Developer({ active }: { active: boolean }) {
  const [tab, setTab] = useState<"docker" | "caches">("docker");
  return (
    <Page title="Docker & developer tools" subtitle="Free the space that Docker and programming tools leave behind.">
      <Tabs tabs={[{ id: "docker", label: "Docker" }, { id: "caches", label: "Developer caches" }]} value={tab} onChange={setTab} />
      <div hidden={tab !== "docker"} className={tab === "docker" ? "contents" : ""}>
        <Docker active={active && tab === "docker"} />
      </div>
      <div hidden={tab !== "caches"} className={tab === "caches" ? "contents" : ""}>
        <CleanerPanel scope="developer" intro="Programming tools keep copies of what they download and build. Scan to see how much space those copies take. Your projects are not touched." />
      </div>
    </Page>
  );
}

/** How much thought removing something needs. */
const RISKS = {
  safe: { label: "Safe to remove", icon: ShieldCheck, color: "text-accent" },
  check: { label: "Check first", icon: Eye, color: "text-warn" },
  data: { label: "Can delete your data", icon: AlertTriangle, color: "text-danger" },
};
type Risk = keyof typeof RISKS;

function RiskLabel({ risk }: { risk: Risk }) {
  const { label, icon: Icon, color } = RISKS[risk];
  return <span className={`inline-flex items-center gap-1.5 text-xs font-normal ${color}`}><Icon size={14} /> {label}</span>;
}

/** Heading of a section: a plain name, the risk, and what removing it changes. */
type About = { id: string; title: string; risk: Risk; docker: string; what: string; effect: string };
const heading = (a: About) => ({
  id: a.id,
  title: <span className="flex flex-wrap items-center gap-x-3 gap-y-1">{a.title} <RiskLabel risk={a.risk} /></span>,
  detail: (
    <>
      <span className="block">{a.what} <span className="whitespace-nowrap">(Docker calls this: {a.docker})</span></span>
      <span className="mt-1 block"><span className="text-ink">If you remove it:</span> {a.effect}</span>
    </>
  ),
});

const BUILD: About = {
  id: "docker-build",
  title: "Temporary build files",
  risk: "safe",
  docker: "build cache",
  what: "Work files Docker keeps after building an image, to make the next build faster.",
  effect: "nothing stops working. The next build takes longer and downloads its packages again.",
};
const LEFTOVERS: About = {
  id: "docker-leftovers",
  title: "Old image leftovers",
  risk: "safe",
  docker: "dangling images",
  what: "Old versions that were replaced when an image was rebuilt or updated. They no longer have a name.",
  effect: "nothing stops working. The newer version stays.",
};
const CONTAINERS: About = {
  id: "docker-containers",
  title: "Containers and their images",
  risk: "check",
  docker: "containers",
  what: "Every app in Docker, running or stopped, with the image it was made from. Tick a project or a container to include its images, or tick a single image. An image can only go together with the containers that use it.",
  effect: "running containers are stopped first, and files saved only inside a container are lost. App data stays and moves to \"App data not in use\" below.",
};
const IMAGES: About = {
  id: "docker-images",
  title: "Images not in use",
  risk: "check",
  docker: "unused images",
  what: "Ready-to-run app packages that no container uses right now.",
  effect: "Docker downloads it again when you need it. An image you built yourself must be built again. Images share files, so less space may be freed than their sizes suggest.",
};
const NETWORKS: About = {
  id: "docker-networks",
  title: "Networks not in use",
  risk: "check",
  docker: "unused networks",
  what: "Private connections between containers. They take almost no disk space.",
  effect: "Docker Compose creates its networks again. A network you made by hand must be made again.",
};
const VOLUMES: About = {
  id: "docker-volumes",
  title: "App data not in use",
  risk: "data",
  docker: "dangling volumes",
  what: "Saved data of Docker apps, often databases, that no container uses right now.",
  effect: "that data is gone for good. Keep it if you are not sure.",
};

type Pending = { danger?: boolean; title: string; label: string; done: string; body: ReactNode; run: () => Promise<unknown> };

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
        // Docker ends a prune with "Total reclaimed space: 1.2GB" or "Total: 1.2GB".
        const freed = typeof reply === "string" ? /^Total[^:]*:\s*(.+)$/.exec(reply)?.[1] : undefined;
        setDone(freed ? `${title}. ${freed} freed.` : `${title}.`);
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
    if (!error) return <Notice kind="info">Checking how much space Docker uses…</Notice>;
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

  const askImages = (images: DockerImage[], about: About) =>
    setPending({
      title: `Remove ${plural(images.length, "image")}?`,
      label: "Remove images",
      done: `${plural(images.length, "image")} removed`,
      body: (
        <>
          <NameList names={images.map(imageName)} />
          <Effect about={about} />
        </>
      ),
      run: () => api.removeImages(images.map((i) => i.reference)),
    });

  const imageColumns: Column<DockerImage>[] = [
    { head: "Image", cell: (i) => (i.repository === "<none>" ? short(i.id) : i.repository) },
    { head: "Version", cell: (i) => i.tag },
    { head: "Created", cell: (i) => i.created, nowrap: true },
    { head: "Size", cell: (i) => bytes(i.size), right: true },
  ];
  const locked = busy !== null;
  const unused = (kind: string) => data.usage.find((u) => u.kind === kind)?.reclaimable ?? 0;
  const buildFiles = unused("Build Cache");
  // Images share files, so adding up their full sizes promises too much.
  const leftovers = Math.min(unused("Images"), sum(data.danglingImages, (i) => i.own));
  const space: Record<Risk, number> = {
    safe: buildFiles + leftovers,
    check: sum(data.containers.filter((c) => !c.running), (c) => c.size) + unused("Images") - leftovers,
    data: sum(data.volumes, (v) => v.size ?? 0),
  };

  const inUse =
    sum(data.usage.filter((u) => u.kind === "Images"), (u) => u.size - u.reclaimable) + sum(data.containers.filter((c) => c.running), (c) => c.size);

  const askApps = ({ containers, images, imageCount, size }: DockerPick) => {
    const running = containers.filter((c) => c.running);
    const what = plural(containers.length, "container") + (imageCount > 0 ? ` and ${plural(imageCount, "image")}` : "");
    setPending({
      title: `Remove ${what}?`,
      label: running.length > 0 ? "Stop and remove" : "Remove",
      danger: true,
      done: `${what} removed`,
      body: (
        <>
          {running.length > 0 && <p>{plural(running.length, "container")} still running. The apps in them stop working.</p>}
          <NameList names={[...containers.map((c) => `${c.name}${c.running ? " (running)" : ""}`), ...images.map((i) => `image ${imageName(i)}`)]} />
          <p className="text-muted">
            Frees up to {bytes(size)}. Files saved only inside these containers are lost. App data in volumes stays. Images you built yourself must be built again.
          </p>
        </>
      ),
      run: () => api.removeApps(running.map((c) => c.id), containers.map((c) => c.id), images.map((i) => i.reference)),
    });
  };
  // Where each number on top can be cleaned, in page order. With nothing to
  // clean, the last resort still explains why.
  const filled = (...places: [About, boolean][]) => places.filter(([, has]) => has).map(([about]) => about);
  const leftoverImages = data.danglingImages.length > 0;
  const unusedImages = data.unusedImages.length > 0;
  const places = {
    Images: [filled([LEFTOVERS, leftoverImages], [CONTAINERS, data.usedImages.length > 0], [IMAGES, unusedImages]), IMAGES],
    Containers: [[], CONTAINERS],
    "Local Volumes": [[], VOLUMES],
    "Build Cache": [[], BUILD],
    safe: [filled([BUILD, buildFiles > 0], [LEFTOVERS, leftoverImages]), BUILD],
    check: [filled([CONTAINERS, data.containers.some((c) => !c.running)], [IMAGES, unusedImages]), IMAGES],
    data: [[], VOLUMES],
  } satisfies Record<string, [About[], About]>;
  const show = (place: string) => {
    const [found, otherwise] = places[place as keyof typeof places] ?? [[], CONTAINERS];
    showPanels(...(found.length > 0 ? found : [otherwise]).map((a) => a.id));
  };

  const askBuildFiles = () =>
    setPending({
      title: "Clear temporary build files?",
      label: `Clear ${bytes(buildFiles)}`,
      done: "Temporary build files cleared",
      body: <Effect about={BUILD} />,
      run: api.pruneBuildCache,
    });
  const askSafe = () =>
    setPending({
      title: `Free about ${bytes(space.safe)}?`,
      label: "Free up space",
      done: `Done. About ${bytes(space.safe)} freed`,
      body: (
        <>
          <ul className="flex flex-col gap-1.5">
            {buildFiles > 0 && <Line name={BUILD.title} size={buildFiles} />}
            {data.danglingImages.length > 0 && <Line name={LEFTOVERS.title} size={leftovers} />}
          </ul>
          <p className="text-muted">Containers, named images and app data stay. The next image build takes longer and downloads its packages again.</p>
        </>
      ),
      run: async () => {
        // Build files first: they are the larger part, and one image that
        // Docker refuses to remove should not keep them on the disk.
        if (buildFiles > 0) await api.pruneBuildCache();
        if (data.danglingImages.length > 0) await api.removeImages(data.danglingImages.map((i) => i.reference));
      },
    });

  return (
    <>
      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      {done && <Notice kind="good" onClose={() => setDone(null)}>{done}</Notice>}

      <div className="grid gap-5 lg:grid-cols-2">
        <Panel title="Space Docker uses" actions={refresh}>
          <Donut label="Space Docker uses" caption="in total" segments={segments(data.usage, show)} />
        </Panel>
        <Panel title="Space you can free">
          <div className="flex items-center gap-4 px-4 pb-4">
            {/* A high share is good news here, so this gauge never turns red. */}
            <Gauge
              label="Safe to free"
              value={(space.safe / Math.max(1, sum(data.usage, (u) => u.size))) * 100}
              detail="of Docker's space"
              warnAt={101}
              criticalAt={101}
            />
            <div className="flex min-w-0 flex-1 flex-col gap-3">
              <ul className="flex flex-col">
                {(["safe", "check", "data"] as const).map((risk) => (
                  <Jump key={risk} size={space[risk]} onClick={() => show(risk)}><RiskLabel risk={risk} /></Jump>
                ))}
                <Jump size={inUse} onClick={() => show("Containers")}>
                  <span className="inline-flex items-center gap-1.5 text-xs text-muted"><Container size={14} /> Used by containers</span>
                </Jump>
              </ul>
              <Button tone="primary" className="py-2.5!" busy={busy === "act"} disabled={locked || (space.safe === 0 && data.danglingImages.length === 0)} onClick={askSafe}>
                {busy !== "act" && <Sparkles size={16} />} {space.safe > 0 ? `Free up ${bytes(space.safe)}` : data.danglingImages.length > 0 ? "Remove leftovers" : "Nothing to free safely"}
              </Button>
            </div>
          </div>
        </Panel>
      </div>

      <Notice kind="info">
        Cleaning here changes only Docker. Your personal files, your other apps and {isWindows ? "Windows" : "Linux"} are not touched, and running containers are only removed if you tick them.
      </Notice>

      <Panel
        {...heading(BUILD)}
        actions={
          <Button disabled={locked || buildFiles === 0} onClick={askBuildFiles}>
            <Trash2 size={15} /> {buildFiles > 0 ? `Clear ${bytes(buildFiles)}` : "Nothing to clear"}
          </Button>
        }
      >
        <div className="pb-1.5" />
      </Panel>
      <SelectTable
        about={LEFTOVERS}
        empty="No leftovers."
        rows={data.danglingImages}
        id={(i) => i.id}
        name={(i) => short(i.id)}
        size={(i) => i.size}
        locked={locked}
        columns={imageColumns}
        shared
        onRemove={(rows) => askImages(rows, LEFTOVERS)}
      />
      <DockerApps {...heading(CONTAINERS)} data={data} locked={locked} onRemove={askApps} />
      <SelectTable
        about={IMAGES}
        empty="Every image is used by a container."
        rows={data.unusedImages}
        id={(i) => i.reference}
        name={(i) => i.reference}
        size={(i) => i.size}
        locked={locked}
        columns={imageColumns}
        shared
        onRemove={(rows) => askImages(rows, IMAGES)}
      />
      <Panel
        {...heading(NETWORKS)}
        actions={
          data.networks.length > 0 && (
            <Button
              disabled={locked}
              onClick={() =>
                setPending({
                  title: `Remove ${plural(data.networks.length, "unused network")}?`,
                  label: "Remove networks",
                  done: "Unused networks removed",
                  body: (
                    <>
                      <NameList names={data.networks.map((n) => n.name)} />
                      <Effect about={NETWORKS} />
                    </>
                  ),
                  run: api.pruneNetworks,
                })
              }
            >
              <Trash2 size={15} /> Remove all ({data.networks.length})
            </Button>
          )
        }
      >
        <Empty>{data.networks.length > 0 ? data.networks.map((n) => n.name).join(", ") : "Every network is in use."}</Empty>
      </Panel>
      <SelectTable
        about={VOLUMES}
        empty={data.usage.some((u) => u.kind === "Local Volumes" && u.size > 0) ? "All app data is used by containers. To delete it, remove its container first." : "No unused app data."}
        rows={data.volumes}
        id={(v) => v.name}
        name={(v) => v.name}
        size={(v) => v.size ?? 0}
        locked={locked}
        columns={[
          { head: "Name", cell: (v) => v.name },
          { head: "Project", cell: (v) => v.project ?? "None" },
          { head: "Size", cell: (v) => (v.size === null ? "Unknown" : bytes(v.size)), right: true },
        ]}
        onRemove={(rows) => setVolumesToDelete(rows.map((v) => v.name))}
      />

      {pending && (
        <Dialog danger={pending.danger} title={pending.title} confirmLabel={pending.label} onClose={() => setPending(null)} onConfirm={() => act(pending.done, pending.run)}>
          {pending.body}
        </Dialog>
      )}
      {volumesToDelete && (
        <VolumeDialog names={volumesToDelete} onClose={() => setVolumesToDelete(null)} onConfirm={(typed) => act("App data deleted", () => api.removeVolumes(volumesToDelete, typed))} />
      )}
    </>
  );
}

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
      title={`Permanently delete the data in ${plural(names.length, "volume")}?`}
      confirmLabel="Delete data"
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

const KINDS: Record<string, { name: string; color: string }> = {
  Images: { name: "Images (app packages)", color: "var(--color-series-1)" },
  Containers: { name: "Containers", color: "var(--color-series-2)" },
  "Local Volumes": { name: "App data", color: "var(--color-series-3)" },
  "Build Cache": { name: BUILD.title, color: "var(--color-series-4)" },
};
const segments = (usage: DockerOverview["usage"], show: (kind: string) => void) =>
  usage.map((u) => ({
    name: KINDS[u.kind]?.name ?? u.kind,
    color: KINDS[u.kind]?.color ?? "var(--color-muted)",
    size: u.size,
    onSelect: () => show(u.kind),
    note: u.reclaimable > 0 ? `${bytes(u.reclaimable)} not in use` : u.size > 0 ? "All in use" : undefined,
  }));

function Effect({ about }: { about: About }) {
  return <p className="text-muted">If you remove it: {about.effect}</p>;
}

/** A number that leads to the section where it can be cleaned. */
function Jump({ size, onClick, children }: { size: number; onClick: () => void; children: ReactNode }) {
  return (
    <li>
      <button type="button" title="Show where to clean this" onClick={onClick} className="group flex w-full items-center gap-2 rounded px-1.5 py-1 text-left hover:bg-raised focus-visible:bg-raised">
        <span className="min-w-0 flex-1">{children}</span>
        <span className="whitespace-nowrap tabular-nums">{bytes(size)}</span>
        <ArrowDown size={13} className="invisible shrink-0 text-accent group-hover:visible group-focus-visible:visible" />
      </button>
    </li>
  );
}

function Line({ name, size }: { name: string; size: number }) {
  return (
    <li className="flex justify-between gap-4">
      <span>{name}</span>
      <span className="text-muted tabular-nums">{bytes(size)}</span>
    </li>
  );
}

type Column<T> = { head: string; cell: (row: T) => ReactNode; right?: boolean; nowrap?: boolean };

function SelectTable<T>({ about, empty, rows, id, name, size, columns, locked, shared, onRemove }: {
  about: About;
  empty: string;
  rows: T[];
  id: (row: T) => string;
  name: (row: T) => string;
  size: (row: T) => number;
  columns: Column<T>[];
  locked: boolean;
  /** Rows share files, so less may be freed than their sizes add up to. */
  shared?: boolean;
  onRemove: (rows: T[]) => void;
}) {
  const { selected, toggle } = useSelection();
  // Rows may have disappeared since they were selected.
  const chosen = rows.filter((r) => selected.has(id(r)));
  const danger = about.risk === "data";
  // One button: it removes what is ticked, or everything when nothing is.
  // App data must always be ticked.
  const target = chosen.length > 0 || danger ? chosen : rows;
  const total = sum(target, size);
  return (
    <Panel
      {...heading(about)}
      actions={
        rows.length > 0 && (
          <Button tone={chosen.length === 0 ? "plain" : danger ? "danger" : "primary"} disabled={locked || target.length === 0} onClick={() => onRemove(target)}>
            <Trash2 size={15} />
            {target.length === 0 ? "Tick what to delete" : `Remove ${chosen.length > 0 ? chosen.length : "all"}${total > 0 ? ` (${shared ? "up to " : ""}${bytes(total)})` : ""}`}
          </Button>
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
                    label={`Select all ${about.title.toLowerCase()}`}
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
