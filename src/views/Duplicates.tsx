import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { FolderPlus, X } from "lucide-react";
import { useEffect, useState } from "react";
import { Button, Check, Dialog, Empty, Notice, Page, Panel, Tabs } from "../components/ui";
import { api, type DuplicateProgress, type DuplicateReport, type FoundFile } from "../lib/api";
import { bytes, message, plural, sum } from "../lib/format";
import { useSelection, useTask } from "../lib/hooks";
import { trashName } from "../lib/platform";

const PAGE = 100;

export function Duplicates() {
  const [dirs, setDirs] = useState<string[]>([]);
  const [managed, setManaged] = useState(false);
  const [report, setReport] = useState<DuplicateReport | null>(null);
  const [progress, setProgress] = useState<DuplicateProgress | null>(null);
  const [tab, setTab] = useState<"duplicates" | "large">("duplicates");
  const [limit, setLimit] = useState(PAGE);
  const [confirming, setConfirming] = useState(false);
  const [outcome, setOutcome] = useState<{ moved: number; errors: string[] } | null>(null);
  const { selected, toggle, replace } = useSelection();
  const { busy, error, setError, run } = useTask();

  useEffect(() => {
    api.defaultScanDirs().then(setDirs, (e) => setError(message(e)));
    const unlisten = listen<DuplicateProgress>("duplicate-progress", (e) => setProgress(e.payload));
    return () => void unlisten.then((stop) => stop());
  }, [setError]);

  const addFolders = async () => {
    const picked = await open({ directory: true, multiple: true, title: "Choose folders to scan" });
    if (picked) setDirs((d) => [...new Set([...d, ...picked])]);
  };
  const scan = () => {
    setOutcome(null);
    setReport(null);
    setProgress(null);
    replace([]);
    setLimit(PAGE);
    void run("scan", async () => setReport(await api.findDuplicates(dirs, managed)));
  };

  const groups = report?.groups ?? [];
  const large = report?.large ?? [];
  const files = new Map([...groups.flatMap((g) => g.files), ...large].map((f) => [f.path, f]));
  const chosen = [...selected].flatMap((p) => files.get(p) ?? []);
  const wasted = sum(groups, (g) => g.size * (g.files.length - 1));

  const trash = () => {
    setConfirming(false);
    void run("trash", async () => {
      const result = await api.trash(chosen.map((f) => f.path));
      const gone = new Set(result.trashed);
      const keep = (f: FoundFile) => !gone.has(f.path);
      setReport((r) => r && {
        ...r,
        groups: r.groups.map((g) => ({ ...g, files: g.files.filter(keep) })).filter((g) => g.files.length > 1),
        large: r.large.filter(keep),
      });
      replace([]);
      setOutcome({ moved: gone.size, errors: result.errors });
    });
  };

  /** Never let the last copy in a group be ticked. */
  const isLastCopy = (group: FoundFile[], path: string) => !selected.has(path) && group.filter((f) => !selected.has(f.path)).length === 1;

  return (
    <Page title="Duplicate & large files" subtitle="Finds files with identical content, and files over 500 MB.">
      <Panel
        title="Folders to scan"
        actions={
          <>
            <Button onClick={addFolders} disabled={busy !== null}><FolderPlus size={15} /> Add folder</Button>
            {busy === "scan" ? (
              <Button onClick={() => void api.cancelDuplicates()}>Cancel scan</Button>
            ) : (
              <Button tone="primary" onClick={scan} disabled={busy !== null || dirs.length === 0}>Find files</Button>
            )}
          </>
        }
      >
        <div className="flex flex-col gap-3 px-4 pb-4">
          {dirs.length === 0 && <p className="text-muted">Add a folder to begin.</p>}
          <ul className="flex flex-wrap gap-2">
            {dirs.map((d) => (
              <li key={d} className="flex items-center gap-2 rounded-md bg-raised py-1 pr-1.5 pl-2.5">
                <span className="break-all">{d}</span>
                <button type="button" aria-label={`Remove ${d}`} disabled={busy !== null} onClick={() => setDirs(dirs.filter((x) => x !== d))} className="text-muted hover:text-ink">
                  <X size={14} />
                </button>
              </li>
            ))}
          </ul>
          <label className="flex items-center gap-2.5 text-muted">
            <Check label="Include hidden and tool-managed folders" checked={managed} disabled={busy !== null} onChange={setManaged} />
            Include hidden and tool-managed folders such as .git and node_modules, where duplicates are normal
          </label>
        </div>
      </Panel>

      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      {busy === "scan" && <Progress progress={progress} />}
      {outcome && (
        <Notice kind={outcome.errors.length ? "warn" : "good"} onClose={() => setOutcome(null)}>
          {plural(outcome.moved, "file")} moved to the {trashName()}. Empty it in System cleaner to free the space.
          {outcome.errors.length > 0 && <ul className="mt-1.5 list-disc pl-4 text-muted">{outcome.errors.map((e) => <li key={e}>{e}</li>)}</ul>}
        </Notice>
      )}
      {report?.cancelled && <Notice kind="warn">The scan was cancelled, so these results are incomplete.</Notice>}
      {report && report.unreadable > 0 && <Notice kind="info">{plural(report.unreadable, "file or folder", "files or folders")} could not be read and were skipped.</Notice>}

      {report && (
        <>
          <div className="flex items-center gap-3">
            <Tabs
              tabs={[
                { id: "duplicates", label: `Duplicates (${groups.length})` },
                { id: "large", label: `Large files (${large.length})` },
              ]}
              value={tab}
              onChange={setTab}
            />
            <span className="flex-1 text-xs text-muted">
              {plural(report.scanned, "file")} scanned, {bytes(wasted)} in extra copies
            </span>
            {tab === "duplicates" && groups.length > 0 && (
              <Button disabled={busy !== null} onClick={() => replace(groups.flatMap((g) => g.files.slice(1).map((f) => f.path)))} title="Keeps the file with the oldest modification date in each group">
                Select all but oldest
              </Button>
            )}
            <Button tone="primary" busy={busy === "trash"} disabled={busy !== null || chosen.length === 0} onClick={() => setConfirming(true)}>
              Move to {trashName()}{chosen.length > 0 && ` (${bytes(sum(chosen, (f) => f.size))})`}
            </Button>
          </div>

          {tab === "duplicates" && groups.length === 0 && <Notice kind="good">No duplicate files found.</Notice>}
          {tab === "duplicates" &&
            groups.slice(0, limit).map((g) => (
              <Panel key={g.hash} title={`${g.files.length} copies of ${bytes(g.size)}`} detail={<span className="font-mono" title={g.hash}>SHA-256 {g.hash.slice(0, 16)}…</span>}>
                <ul className="pb-2">
                  {g.files.map((f) => (
                    <FileRow key={f.path} file={f} checked={selected.has(f.path)} disabled={busy !== null || isLastCopy(g.files, f.path)} onChange={(on) => toggle([f.path], on)} />
                  ))}
                </ul>
              </Panel>
            ))}
          {tab === "duplicates" && groups.length > limit && (
            <Button className="self-center" onClick={() => setLimit(limit + PAGE)}>Show more ({groups.length - limit} groups left)</Button>
          )}
          {tab === "large" && (
            <Panel title="Files over 500 MB">
              {large.length === 0 && <Empty>No large files found.</Empty>}
              <ul className="pb-2">
                {large.map((f) => (
                  <FileRow key={f.path} file={f} showSize checked={selected.has(f.path)} disabled={busy !== null} onChange={(on) => toggle([f.path], on)} />
                ))}
              </ul>
            </Panel>
          )}
        </>
      )}

      {confirming && (
        <Dialog title={`Move ${plural(chosen.length, "file")} to the ${trashName()}?`} confirmLabel={`Move to ${trashName()}`} onClose={() => setConfirming(false)} onConfirm={trash}>
          <ul className="max-h-60 overflow-y-auto rounded-md bg-base px-3 py-2 font-mono text-xs leading-5 select-text">
            {chosen.map((f) => <li key={f.path} className="break-all">{f.path}</li>)}
          </ul>
          <p className="text-muted">You can restore them from the {trashName()}.</p>
        </Dialog>
      )}
    </Page>
  );
}

function FileRow({ file, checked, disabled, showSize, onChange }: { file: FoundFile; checked: boolean; disabled: boolean; showSize?: boolean; onChange: (on: boolean) => void }) {
  return (
    <li>
      <label className="flex items-center gap-3 px-4 py-1.5 hover:bg-raised/50">
        <Check label={file.path} checked={checked} disabled={disabled} onChange={onChange} />
        <span className="min-w-0 flex-1 break-all">{file.path}</span>
        <span className="text-xs whitespace-nowrap text-muted">{new Date(file.modified * 1000).toLocaleDateString()}</span>
        {showSize && <span className="w-20 text-right tabular-nums">{bytes(file.size)}</span>}
      </label>
    </li>
  );
}

function Progress({ progress }: { progress: DuplicateProgress | null }) {
  const known = progress !== null && progress.total > 0;
  const value = known ? Math.min(1, progress.done / progress.total) : 0;
  return (
    <div role="status" className="rounded-lg bg-panel px-4 py-3">
      <div className="flex justify-between">
        <span>{progress?.phase ?? "Starting"}…</span>
        <span className="text-muted tabular-nums">
          {known ? `${bytes(progress.done)} of ${bytes(progress.total)}` : progress ? plural(progress.done, "file") : ""}
        </span>
      </div>
      <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-raised">
        <div className={`h-full origin-left bg-accent transition-transform duration-300 ${known ? "" : "animate-pulse"}`} style={{ transform: `scaleX(${known ? value : 1})` }} />
      </div>
    </div>
  );
}
