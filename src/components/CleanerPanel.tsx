import { ChevronRight, Lock, ScanSearch, Sparkles } from "lucide-react";
import { useState } from "react";
import { api, type CleanItem, type CleanResult, type Scope } from "../lib/api";
import { bytes, plural, sum } from "../lib/format";
import { useSelection, useTask } from "../lib/hooks";
import { Button, Check, Dialog, Notice, Panel, Tag } from "./ui";

const size = (items: CleanItem[]) => `${items.some((i) => i.estimated) ? "≈ " : ""}${bytes(sum(items, (i) => i.size))}`;

/** Scan, preview, select, confirm, clean. Used for system and developer caches. */
export function CleanerPanel({ scope, intro }: { scope: Scope; intro: string }) {
  const [items, setItems] = useState<CleanItem[] | null>(null);
  const [notes, setNotes] = useState<string[]>([]);
  const [results, setResults] = useState<CleanResult[] | null>(null);
  const [confirming, setConfirming] = useState(false);
  const { selected, toggle, replace } = useSelection();
  const { busy, error, setError, run } = useTask();

  const load = async () => {
    const report = await api.scan(scope);
    setItems(report.items);
    setNotes(report.notes);
    replace([]);
  };
  const scan = () => {
    setResults(null);
    return run("scan", load);
  };
  const clean = () => {
    setConfirming(false);
    setResults(null);
    return run("clean", async () => {
      // The backend discards a scan once it is used, so always scan again.
      try {
        setResults(await api.clean(scope, chosen.map((i) => i.id)));
      } finally {
        await load();
      }
    });
  };

  const all = items ?? [];
  const chosen = all.filter((i) => selected.has(i.id));
  const categories = [...new Set(all.map((i) => i.category))];
  const failed = results?.filter((r) => !r.ok) ?? [];
  const usable = (list: CleanItem[]) => list.filter((i) => !i.blocked);

  return (
    <>
      <div className="flex items-center gap-3 rounded-lg bg-panel px-4 py-3">
        <p className="flex-1 text-muted">
          {items === null ? intro : `${size(all)} found in ${plural(all.length, "item")}. Nothing is removed until you clean.`}
        </p>
        {items !== null && all.length > 0 && (
          <Button onClick={() => replace(usable(all).filter((i) => i.risk === "safe").map((i) => i.id))} disabled={busy !== null}>
            <Sparkles size={15} /> Select recommended
          </Button>
        )}
        <Button tone={items === null ? "primary" : "plain"} onClick={scan} busy={busy === "scan"} disabled={busy !== null}>
          {busy !== "scan" && <ScanSearch size={15} />} {items === null ? "Scan" : "Scan again"}
        </Button>
        {items !== null && (
          <Button tone="primary" onClick={() => setConfirming(true)} busy={busy === "clean"} disabled={busy !== null || chosen.length === 0}>
            Clean selected{chosen.length > 0 && ` (${size(chosen)})`}
          </Button>
        )}
      </div>

      {error && <Notice kind="bad" onClose={() => setError(null)}>{error}</Notice>}
      {results && (
        <Notice kind={failed.length > 0 ? "warn" : "good"} onClose={() => setResults(null)}>
          {plural(results.length - failed.length, "item")} cleaned, {bytes(sum(results, (r) => r.freed))} freed.
          {failed.length > 0 && (
            <ul className="mt-1.5 list-disc pl-4 text-muted">
              {failed.map((r) => <li key={r.id}>{r.label}: {r.message}</li>)}
            </ul>
          )}
        </Notice>
      )}
      {items?.length === 0 && busy === null && <Notice kind="good">Nothing to clean here.</Notice>}

      {categories.map((category) => {
        const group = all.filter((i) => i.category === category);
        const open = usable(group);
        const on = open.filter((i) => selected.has(i.id)).length;
        return (
          <Panel key={category}>
            <label className="flex items-center gap-3 px-4 pt-3.5 pb-2">
              <Check
                label={`Select all in ${category}`}
                checked={on > 0 && on === open.length}
                partial={on > 0}
                disabled={open.length === 0 || busy !== null}
                onChange={(v) => toggle(open.map((i) => i.id), v)}
              />
              <h2 className="flex-1 font-medium">{category}</h2>
              <span className="text-muted tabular-nums">{size(group)}</span>
            </label>
            <ul className="pb-2">
              {group.map((item) => (
                <Row key={item.id} item={item} checked={selected.has(item.id)} disabled={busy !== null} onChange={(v) => toggle([item.id], v)} />
              ))}
            </ul>
          </Panel>
        );
      })}

      {notes.map((n) => <Notice key={n} kind="info">{n}</Notice>)}

      {confirming && (
        <Dialog
          title={`Clean ${plural(chosen.length, "item")}?`}
          danger={chosen.some((i) => i.risk === "danger")}
          confirmLabel={`Clean ${size(chosen)}`}
          onConfirm={clean}
          onClose={() => setConfirming(false)}
        >
          <ul className="flex flex-col gap-1.5">
            {chosen.map((i) => (
              <li key={i.id} className="flex justify-between gap-4">
                <span>{i.label}</span>
                <span className="text-muted tabular-nums">{size([i])}</span>
              </li>
            ))}
          </ul>
          {chosen.some((i) => i.needsRoot) && <p className="text-muted">Some items need administrator rights, so you will be asked for your password.</p>}
          {chosen.some((i) => i.risk === "danger") && <p className="text-danger">Your selection may include personal data. Check the preview first.</p>}
        </Dialog>
      )}
    </>
  );
}

function Row({ item, checked, disabled, onChange }: { item: CleanItem; checked: boolean; disabled: boolean; onChange: (on: boolean) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <li>
      <div className="flex items-start gap-3 px-4 py-2 hover:bg-raised/50">
        <span className="pt-0.5">
          <Check label={item.label} checked={checked} disabled={disabled || item.blocked !== null} onChange={onChange} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span>{item.label}</span>
            {item.risk === "caution" && <Tag tone="warn">Review first</Tag>}
            {item.risk === "danger" && <Tag tone="danger">May hold personal data</Tag>}
            {item.needsRoot && (
              <span title="Needs administrator rights" className="text-muted"><Lock size={12} aria-label="Needs administrator rights" /></span>
            )}
          </div>
          <p className="mt-0.5 text-xs text-muted">{item.description}</p>
          {item.blocked && <p className="mt-0.5 text-xs text-warn">Skipped: {item.blocked}</p>}
        </div>
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="flex items-center gap-1 pt-0.5 text-xs text-muted hover:text-ink"
        >
          {plural(item.count, "entry", "entries")}
          <ChevronRight size={14} className={`transition-transform ${open ? "rotate-90" : ""}`} />
        </button>
        <span className="w-24 text-right tabular-nums">{size([item])}</span>
      </div>
      {open && (
        <ul className="mx-4 mb-2 ml-11 max-h-52 overflow-y-auto rounded-md bg-base px-3 py-2 font-mono text-xs leading-5 text-muted select-text">
          {item.preview.map((p) => <li key={p} className="break-all">{p}</li>)}
        </ul>
      )}
    </li>
  );
}
