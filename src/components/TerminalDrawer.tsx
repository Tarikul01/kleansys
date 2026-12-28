import { listen } from "@tauri-apps/api/event";
import { ChevronDown, ChevronUp, TerminalSquare, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

type Line = { id: number; stream: "command" | "stdout" | "stderr" | "info"; line: string };

const LIMIT = 2000;
const COLORS: Record<Line["stream"], string> = {
  command: "text-accent",
  stdout: "text-ink",
  stderr: "text-warn",
  info: "text-muted",
};

export function TerminalDrawer() {
  const [open, setOpen] = useState(false);
  const [lines, setLines] = useState<Line[]>([]);
  const box = useRef<HTMLDivElement>(null);
  const follow = useRef(true);

  useEffect(() => {
    let next = 0;
    let pending: Line[] = [];
    let timer: number | undefined;
    // Batch bursts of output into one render.
    const flush = () => {
      timer = undefined;
      const batch = pending;
      pending = [];
      setLines((l) => [...l, ...batch].slice(-LIMIT));
    };
    const unlisten = listen<Omit<Line, "id">>("terminal", ({ payload }) => {
      pending.push({ ...payload, id: next++ });
      timer ??= window.setTimeout(flush, 80);
    });
    return () => {
      window.clearTimeout(timer);
      void unlisten.then((stop) => stop());
    };
  }, []);

  useEffect(() => {
    if (open && follow.current && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [lines, open]);

  const last = lines.at(-1);
  return (
    <section aria-label="Command output" className="shrink-0 border-t border-line bg-panel">
      <div className="flex items-center">
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="flex min-w-0 flex-1 items-center gap-2.5 px-4 py-2 text-left hover:bg-raised"
        >
          <TerminalSquare size={15} className="shrink-0 text-muted" />
          <span className="shrink-0">Terminal</span>
          {!open && <span className="truncate font-mono text-xs text-muted">{last?.line ?? "Output of cleanup commands appears here"}</span>}
          <span className="ml-auto text-muted">{open ? <ChevronDown size={16} /> : <ChevronUp size={16} />}</span>
        </button>
        {open && (
          <button type="button" onClick={() => setLines([])} aria-label="Clear output" className="px-4 py-2 text-muted hover:text-ink">
            <Trash2 size={14} />
          </button>
        )}
      </div>
      {open && (
        <div
          ref={box}
          onScroll={(e) => {
            const el = e.currentTarget;
            follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
          }}
          className="h-56 overflow-y-auto bg-base px-4 py-2 font-mono text-xs leading-5 select-text"
        >
          {lines.length === 0 && <p className="text-muted">No commands have run yet.</p>}
          {lines.map((l) => (
            <div key={l.id} className={`break-all whitespace-pre-wrap ${COLORS[l.stream]}`}>
              {l.stream === "command" ? `$ ${l.line}` : l.line}
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
