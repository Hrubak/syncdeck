import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import clsx from "clsx";
import { Search, X } from "lucide-react";
import { api } from "../api";
import { CLASS_META } from "../lib/classes";
import { fmtBytes, fmtCount } from "../lib/format";
import type { ActionClass, ActionItem, ClassStats } from "../lib/types";

const PAGE = 400;

/**
 * Virtualized action list over a server-side paged query. Handles 1M+ rows:
 * only visible pages are fetched, cached per (filter, search) key.
 */
export function ActionList({
  runId,
  byClass,
  classes,
  selected,
  onSelect,
  height = 460,
  version = 0,
}: {
  runId: string | null;
  byClass: ClassStats | null;
  classes: ActionClass[];
  selected: ActionClass[];
  onSelect: (c: ActionClass[]) => void;
  height?: number;
  /** bump to refetch (e.g. while a run is still producing items) */
  version?: number;
}) {
  const [search, setSearch] = useState("");
  const [debounced, setDebounced] = useState("");
  const [total, setTotal] = useState(0);
  const [partial, setPartial] = useState(false);
  const [loading, setLoading] = useState(false);
  const pages = useRef(new Map<number, ActionItem[]>());
  const inflight = useRef(new Set<number>());
  const [, force] = useState(0);
  const parentRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const t = setTimeout(() => setDebounced(search), 250);
    return () => clearTimeout(t);
  }, [search]);

  const key = `${runId}|${selected.join(",")}|${debounced}|${version}`;
  const effClasses = selected.length ? selected : classes;

  const loadPage = async (p: number, k: string) => {
    if (!runId || inflight.current.has(p) || pages.current.has(p)) return;
    inflight.current.add(p);
    try {
      const res = await api.queryItems(runId, { classes: effClasses, search: debounced, offset: p * PAGE, limit: PAGE });
      if (k !== keyRef.current) return;
      pages.current.set(p, res.items);
      setTotal(res.total);
      setPartial(res.partial);
      force((x) => x + 1);
    } finally {
      inflight.current.delete(p);
    }
  };
  const keyRef = useRef(key);

  useEffect(() => {
    keyRef.current = key;
    pages.current = new Map();
    inflight.current = new Set();
    setLoading(true);
    loadPage(0, key).finally(() => setLoading(false));
    parentRef.current?.scrollTo({ top: 0 });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  const virt = useVirtualizer({
    count: total,
    getScrollElement: () => parentRef.current,
    estimateSize: () => 30,
    overscan: 20,
  });
  const vItems = virt.getVirtualItems();

  useEffect(() => {
    if (!vItems.length) return;
    const first = Math.floor(vItems[0].index / PAGE);
    const last = Math.floor(vItems[vItems.length - 1].index / PAGE);
    for (let p = first; p <= last; p++) loadPage(p, key);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [vItems.length ? vItems[0].index : -1, vItems.length ? vItems[vItems.length - 1].index : -1, key]);

  const toggle = (c: ActionClass) => {
    onSelect(selected.includes(c) ? selected.filter((x) => x !== c) : [...selected, c]);
  };

  const chips = useMemo(() => classes.map((c) => ({ c, n: byClass?.[c]?.files ?? 0 })), [classes, byClass]);

  return (
    <div className="flex flex-col">
      <div className="flex items-center gap-2 flex-wrap pb-3">
        <button
          onClick={() => onSelect([])}
          className={clsx("h-7 px-2.5 rounded-full text-[12px] border transition", selected.length === 0 ? "bg-fg text-bg border-fg font-medium" : "border-line text-fg-2 hover:text-fg")}
        >
          All
        </button>
        {chips.map(({ c, n }) => {
          const on = selected.includes(c);
          return (
            <button
              key={c}
              onClick={() => toggle(c)}
              className={clsx("h-7 pl-2 pr-2.5 rounded-full text-[12px] border inline-flex items-center gap-1.5 transition", on ? "border-fg-2 bg-surface-3 text-fg font-medium" : "border-line text-fg-2 hover:text-fg")}
            >
              <span className="h-2 w-2 rounded-full" style={{ background: CLASS_META[c].color }} />
              {CLASS_META[c].label}
              <span className="num text-fg-3">{fmtCount(n)}</span>
            </button>
          );
        })}
        <div className="relative ml-auto w-72">
          <Search size={13} className="absolute left-2.5 top-1/2 -translate-y-1/2 text-fg-3" />
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Filter by path…"
            className="h-7 w-full rounded-md border border-line bg-surface-2 pl-8 pr-7 text-[12.5px] outline-none focus:border-accent"
          />
          {search && (
            <button className="absolute right-2 top-1/2 -translate-y-1/2 text-fg-3 hover:text-fg" onClick={() => setSearch("")}>
              <X size={13} />
            </button>
          )}
        </div>
      </div>

      <div className="rounded-lg border border-line overflow-hidden">
        <div className="grid grid-cols-[86px_minmax(0,1fr)_110px] gap-3 px-3 h-8 items-center bg-surface-2 border-b border-line text-[11px] font-medium text-fg-3 uppercase tracking-wide">
          <span>Action</span>
          <span>Path</span>
          <span className="text-right">Size</span>
        </div>
        <div ref={parentRef} style={{ height }} className="overflow-auto relative bg-surface">
          {total === 0 && !loading && <div className="absolute inset-0 grid place-items-center text-[12.5px] text-fg-3">{runId ? "No matching actions" : "Run a preview to see actions"}</div>}
          <div style={{ height: virt.getTotalSize(), position: "relative" }}>
            {vItems.map((v) => {
              const it = pages.current.get(Math.floor(v.index / PAGE))?.[v.index % PAGE];
              return (
                <div
                  key={v.key}
                  className={clsx("absolute left-0 right-0 grid grid-cols-[86px_minmax(0,1fr)_110px] gap-3 px-3 items-center text-[12px] border-b border-line/60 hover:bg-surface-2", it?.cls === "failed" && "bg-[color-mix(in_srgb,var(--s-crit)_6%,transparent)]")}
                  style={{ top: v.start, height: v.size }}
                >
                  {it ? (
                    <>
                      <span className="inline-flex items-center gap-1.5 font-mono text-[10.5px] font-semibold" style={{ color: it.cls === "failed" ? "var(--s-crit)" : "var(--text-2)" }}>
                        <span className="h-2 w-2 rounded-full shrink-0" style={{ background: CLASS_META[it.cls].color }} />
                        {CLASS_META[it.cls].short}
                      </span>
                      <span className="font-mono text-[11.5px] truncate selectable" title={it.message ? `${it.path}\n${it.error != null ? `ERROR ${it.error}: ` : ""}${it.message}` : it.path}>
                        {it.path}
                        {it.message && (
                          <span className="text-crit ml-2">
                            {it.error != null && `ERROR ${it.error}: `}
                            {it.message}
                          </span>
                        )}
                      </span>
                      <span className="num text-right text-fg-2">{it.cls === "newDir" || it.cls === "extraDir" ? "—" : fmtBytes(it.size)}</span>
                    </>
                  ) : (
                    <>
                      <span className="h-2.5 w-12 rounded bg-surface-3" />
                      <span className="h-2.5 w-2/3 rounded bg-surface-3" />
                      <span className="h-2.5 w-12 rounded bg-surface-3 justify-self-end" />
                    </>
                  )}
                </div>
              );
            })}
          </div>
        </div>
        <div className="flex justify-between px-3 h-7 items-center bg-surface-2 border-t border-line text-[11px] text-fg-3 num">
          <span>
            {fmtCount(total)} rows{debounced && " matching"}
            {partial && " · only failed and extra items are kept for this run"}
          </span>
          {loading && <span>Loading…</span>}
        </div>
      </div>
    </div>
  );
}
