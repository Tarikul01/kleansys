import { ChevronRight, Lock, ScanSearch, Sparkles } from "lucide-react";
import { useState } from "react";
import { api, type CleanItem, type CleanPick, type CleanResult, type Scope } from "../lib/api";
import { bytes, plural, sum } from "../lib/format";
import { useSelection, useTask } from "../lib/hooks";
import { isWindows } from "../lib/platform";
import { CleanerCharts } from "./CleanerCharts";
import { Button, Check, Dialog, Notice, Panel, Tag } from "./ui";

const size = (items: CleanItem[]) => {
  const total = sum(items, (i) => i.size);
  if (total === 0 && items.some((i) => i.sizeUnknown)) return "Size unknown";
  return `${items.some((i) => i.estimated) ? "≈ " : ""}${bytes(total)}${items.some((i) => i.sizeUnknown) ? "+" : ""}`;
};
/** Listed only to show that there is nothing to do. */
const isEmpty = (item: CleanItem) => item.count === 0 && item.blocked !== null;

/** Selection keys: one per part, or one for an item that is all or nothing. */
const keysOf = (item: CleanItem) => (item.parts.length > 0 ? item.parts.map((_, n) => `${item.id}\n${n}`) : [item.id]);

/** The ticked part of an item, or null when nothing in it is ticked. */
function pick(item: CleanItem, selected: ReadonlySet<string>): (CleanPick & { item: CleanItem }) | null {
  const keys = keysOf(item);
  const parts = keys.flatMap((k, n) => (selected.has(k) ? [n] : []));
  if (parts.length === 0) return null;
  if (parts.length === keys.length) return { id: item.id, parts: null, item };
  return { id: item.id, parts, item: { ...item, size: sum(parts, (n) => item.parts[n].size) } };
}

/** Scan, preview, select, confirm, clean. Used for system and developer caches. */
export function CleanerPanel({ scope, intro }: { scope: Scope; intro: string }) {
  const [items, setItems] = useState<CleanItem[] | null>(null);
  const [notes, setNotes] = useState<string[]>([]);
  const [results, setResults] = useState<CleanResult[] | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [closing, setClosing] = useState<CleanItem | null>(null);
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
        setResults(await api.clean(scope, picks.map(({ id, parts }) => ({ id, parts }))));
      } finally {
        await load();
      }
    });
  };

  const closeProgram = (item: CleanItem) => {
    setClosing(null);
    return run("scan", async () => {
      await api.closeBlocking(item.id);
      await load();
    });
  };

  const all = items ?? [];
  const picks = all.flatMap((i) => pick(i, selected) ?? []);
  // The chosen items, with the size of only what is ticked in each.
  const chosen = picks.map((p) => p.item);
  const categories = [...new Set(all.map((i) => i.category))];
  const failed = results?.filter((r) => !r.ok) ?? [];
  const usable = (list: CleanItem[]) => list.filter((i) => !i.blocked);

  return (
    <>
      <div className="flex items-center gap-3 rounded-lg bg-panel px-4 py-3">
        <p className="flex-1 text-muted">
          {items === null ? intro : `${size(all)} found in ${plural(all.filter((i) => !isEmpty(i)).length, "item")}. Nothing is removed until you clean.`}
        </p>
        {items !== null && all.length > 0 && (
          <Button onClick={() => replace(usable(all).filter((i) => i.risk === "safe").flatMap(keysOf))} disabled={busy !== null}>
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
      {items?.every(isEmpty) && busy === null && <Notice kind="good">Nothing to clean here.</Notice>}

      {all.length > 0 && <CleanerCharts items={all} categories={categories} selected={sum(chosen, (i) => i.size)} />}

      {categories.map((category) => {
        const group = all.filter((i) => i.category === category);
        const keys = usable(group).flatMap(keysOf);
        const on = keys.filter((k) => selected.has(k)).length;
        return (
          <Panel key={category}>
            <label className="flex items-center gap-3 px-4 pt-3.5 pb-2">
              <Check
                label={`Select all in ${category}`}
                checked={on > 0 && on === keys.length}
                partial={on > 0}
                disabled={keys.length === 0 || busy !== null}
                onChange={(v) => toggle(keys, v)}
              />
              <h2 className="flex-1 font-medium">{category}</h2>
              <span className="text-muted tabular-nums">{size(group)}</span>
            </label>
            <ul className="pb-2">
              {group.map((item) => (
                <Row key={item.id} item={item} selected={selected} disabled={busy !== null} toggle={toggle} onCloseProgram={setClosing} />
              ))}
            </ul>
          </Panel>
        );
      })}

      {notes.map((n) => <Notice key={n} kind="info">{n}</Notice>)}

      {closing && (
        <Dialog title={`Close ${closing.closable}?`} confirmLabel={`Close ${closing.closable}`} onConfirm={() => closeProgram(closing)} onClose={() => setClosing(null)}>
          <p>All its windows close, and text you typed into a page but did not send is lost. Then KleanSys scans again.</p>
          <p className="text-muted">Nothing is deleted yet.</p>
        </Dialog>
      )}

      {confirming && (
        <Dialog
          title={`Clean ${plural(chosen.length, "item")}?`}
          danger={chosen.some((i) => i.risk === "danger")}
          confirmLabel={`Clean ${size(chosen)}`}
          onConfirm={clean}
          onClose={() => setConfirming(false)}
        >
          <ul className="flex flex-col gap-1.5">
            {picks.map(({ id, parts, item }) => (
              <li key={id} className="flex justify-between gap-4">
                <span>
                  {item.label}
                  {parts && <span className="text-muted"> ({parts.length} of {item.parts.length} parts)</span>}
                </span>
                <span className="text-muted tabular-nums">{size([item])}</span>
              </li>
            ))}
          </ul>
          {chosen.some((i) => i.needsRoot) && <p className="text-muted">Some items need administrator rights, so {isWindows ? "Windows asks for your permission" : "you will be asked for your password"}.</p>}
          {chosen.some((i) => i.risk === "danger") && <p className="text-danger">Your selection may include personal data. Check the preview first.</p>}
        </Dialog>
      )}
    </>
  );
}

function Row({ item, selected, disabled, toggle, onCloseProgram }: {
  item: CleanItem;
  selected: ReadonlySet<string>;
  disabled: boolean;
  toggle: (keys: string[], on: boolean) => void;
  onCloseProgram: (item: CleanItem) => void;
}) {
  const [open, setOpen] = useState(false);
  const keys = keysOf(item);
  const on = keys.filter((k) => selected.has(k)).length;
  const split = item.parts.length > 0;
  const locked = disabled || item.blocked !== null;
  return (
    <li>
      <div className="flex items-start gap-3 px-4 py-2 hover:bg-raised/50">
        <span className="pt-0.5">
          <Check label={item.label} checked={on === keys.length} partial={on > 0} disabled={locked} onChange={(v) => toggle(keys, v)} />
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
          {item.description && <p className="mt-0.5 text-xs text-muted">{item.description}</p>}
          {item.blocked && <p className={`text-xs ${isEmpty(item) ? "text-muted" : "mt-0.5 text-warn"}`}>{item.blocked}</p>}
          {item.closable && (
            <Button small className="mt-1.5" disabled={disabled} onClick={() => onCloseProgram(item)}>Close {item.closable}</Button>
          )}
        </div>
        {!isEmpty(item) && !(item.sizeUnknown && item.preview.length === 0) && <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="flex items-center gap-1 pt-0.5 text-xs text-muted hover:text-ink"
        >
          {split
            ? on > 0 && on < keys.length ? `${on} of ${keys.length} parts` : plural(keys.length, "part")
            : plural(item.count, "entry", "entries")}
          <ChevronRight size={14} className={`transition-transform ${open ? "rotate-90" : ""}`} />
        </button>}
        <span className="w-24 text-right tabular-nums">{size([item])}</span>
      </div>
      {open && split && (
        <ul className="mx-4 mb-2 ml-11 max-h-72 overflow-y-auto rounded-md bg-base py-1">
          {item.parts.map((part, n) => (
            <li key={keys[n]}>
              <label className="flex items-center gap-3 px-3 py-1.5 hover:bg-raised/50">
                <Check label={part.label} checked={selected.has(keys[n])} disabled={locked} onChange={(v) => toggle([keys[n]], v)} />
                <span className="min-w-0 flex-1 text-xs break-all">
                  {part.label}
                  {part.detail && <span className="ml-2 font-mono text-muted">{part.detail}</span>}
                </span>
                {part.size > 0 && <span className="text-xs text-muted tabular-nums">{bytes(part.size)}</span>}
              </label>
            </li>
          ))}
        </ul>
      )}
      {open && !split && item.preview.length > 1 && (
        <p className="mx-4 mb-1 ml-11 text-xs text-muted">These are removed together and cannot be chosen one by one.</p>
      )}
      {open && !split && (
        <ul className="mx-4 mb-2 ml-11 max-h-52 overflow-y-auto rounded-md bg-base px-3 py-2 font-mono text-xs leading-5 text-muted select-text">
          {item.preview.map((p) => <li key={p} className="break-all">{p}</li>)}
        </ul>
      )}
    </li>
  );
}
