import { useEffect, useState } from "react";
import { AlertOctagon, AlertTriangle, FilePlus2, FileX2, Files, FolderTree, RefreshCw, SkipForward } from "lucide-react";
import { api } from "../api";
import { Card, Kpi } from "./ui";
import { ClassDonut, ClassLegendTable, ClassStackBar, TopFoldersChart } from "./charts";
import { fmtBytes, fmtCount } from "../lib/format";
import type { ActionClass, FolderStat, RunSummary } from "../lib/types";
import { CLASS_META, CHART_CLASSES } from "../lib/classes";

/** KPI row: what changes, in files and bytes. */
export function DeltaKpis({ run }: { run: RunSummary }) {
  const c = run.byClass;
  const mod = c.modified ?? { files: 0, bytes: 0 };
  const upd = { files: c.newer.files + c.changed.files + mod.files + c.older.files, bytes: c.newer.bytes + c.changed.bytes + mod.bytes + c.older.bytes };
  const parts: [string, number][] = [["newer", c.newer.files], ["changed", c.changed.files], ...(mod.files ? ([["modified", mod.files]] as [string, number][]) : []), ["older", c.older.files]];
  const isPreview = run.kind === "preview";
  return (
    <>
    <div className="grid grid-cols-5 gap-4">
      <Kpi big label={isPreview ? "To transfer" : "Transferred"} icon={<Files size={13} />} value={fmtBytes(run.bytes.copied)} sub={`${fmtCount(run.files.copied)} files`} color="var(--accent)" />
      <Kpi label="New" icon={<FilePlus2 size={13} />} value={fmtCount(c.new.files)} sub={fmtBytes(c.new.bytes)} color={CLASS_META.new.color} />
      <Kpi label={`Updated (${parts.map(([l]) => l).join(" / ")})`} icon={<RefreshCw size={13} />} value={fmtCount(upd.files)} sub={`${fmtBytes(upd.bytes)} · ${parts.map(([, n]) => fmtCount(n)).join(" / ")}`} color={CLASS_META.newer.color} />
      <Kpi
        label={run.mode === "mirror" ? (isPreview ? "Extras to delete" : "Extras deleted") : "Extras (kept)"}
        icon={<FileX2 size={13} />}
        value={fmtCount(c.extra.files)}
        sub={`${fmtBytes(c.extra.bytes)} · ${fmtCount(c.extraDir.files)} dirs`}
        color={CLASS_META.extra.color}
      />
      <Kpi label="Unchanged (skipped)" icon={<SkipForward size={13} />} value={fmtCount(run.files.skipped)} sub={fmtBytes(run.bytes.skipped)} color="var(--c-same)" />
    </div>
    {mod.files > 0 && (
      <div className="mt-3 flex items-start gap-2 rounded-md border border-[color-mix(in_srgb,var(--s-warn)_45%,transparent)] bg-[color-mix(in_srgb,var(--s-warn)_8%,transparent)] px-3 py-2 text-[12px] text-fg-2">
        <AlertTriangle size={14} className="shrink-0 mt-px text-warn" />
        <span>
          <b className="font-medium text-fg">{fmtCount(mod.files)} files ({fmtBytes(mod.bytes)}) are "Modified"</b>: same size and timestamp in both trees, only the change time differs. Robocopy compares change times when the job copies NTFS permissions or
          owner (/COPY:…S or …O), and {isPreview ? "will copy" : "copied"} these files in full. A NAS source (such as a Synology) never reports the same change time as
          the Windows copy, so the files are usually identical. If permissions are managed on the destination, turn off "Copy NTFS permissions &amp; owner" in the
          job to skip them.
        </span>
      </div>
    )}
    </>
  );
}

export function TotalsTable({ run }: { run: RunSummary }) {
  const rows: [string, RunSummary["files"], (n: number) => string][] = [
    ["Dirs", run.dirs, fmtCount],
    ["Files", run.files, fmtCount],
    ["Bytes", run.bytes, (n) => fmtBytes(n)],
  ];
  const cols: [keyof RunSummary["files"], string][] = [
    ["total", "Total"],
    ["copied", run.kind === "preview" ? "To copy" : "Copied"],
    ["skipped", "Skipped"],
    ["mismatch", "Mismatch"],
    ["failed", "Failed"],
    ["extras", "Extras"],
  ];
  const hidden = run.files.extras - run.byClass.extra.files;
  return (
    <>
    <table className="w-full text-[12.5px] num">
      <thead>
        <tr className="text-[11px] text-fg-3">
          <th className="text-left font-medium pb-1.5" />
          {cols.map(([, l]) => (
            <th key={l} className="text-right font-medium pb-1.5">
              {l}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.map(([label, t, f]) => (
          <tr key={label} className="border-t border-line">
            <td className="py-1.5 text-fg-2">{label}</td>
            {cols.map(([k]) => (
              <td key={k} className={`text-right ${k === "failed" && t.failed > 0 ? "text-crit font-semibold" : ""}`}>
                {f(t[k])}
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
    {hidden > 0 && (
      <p className="mt-2 text-[11.5px] text-fg-3">
        robocopy counts {fmtCount(hidden)} extra {hidden === 1 ? "file" : "files"} that {hidden === 1 ? "matches" : "match"} an exclude filter. Excluded files in the destination are listed in neither the actions nor the delete set, and are left in place.
      </p>
    )}
    </>
  );
}

export function BreakdownCard({ run, picked, onPick }: { run: RunSummary; picked: ActionClass[]; onPick: (c: ActionClass) => void }) {
  const [metric, setMetric] = useState<"bytes" | "files">("bytes");
  const classes: ActionClass[] = run.mode === "mirror" || run.byClass.extra.files ? CHART_CLASSES : CHART_CLASSES.filter((c) => c !== "extra");
  return (
    <Card
      title="Delta by class"
      actions={
        <div className="flex text-[11.5px] rounded-md border border-line overflow-hidden">
          {(["bytes", "files"] as const).map((m) => (
            <button key={m} onClick={() => setMetric(m)} className={`px-2 h-6 ${metric === m ? "bg-surface-3 text-fg font-medium" : "text-fg-3 hover:text-fg"}`}>
              {m === "bytes" ? "Size" : "Count"}
            </button>
          ))}
        </div>
      }
    >
      <div className="flex items-center gap-6">
        <ClassDonut byClass={run.byClass} metric={metric} classes={classes} size={170} />
        <div className="flex-1 min-w-0">
          <ClassLegendTable byClass={run.byClass} classes={classes} onPick={onPick} active={picked} />
        </div>
      </div>
      <div className="mt-4">
        <ClassStackBar byClass={run.byClass} classes={classes} />
      </div>
    </Card>
  );
}

export function FoldersCard({ run }: { run: RunSummary }) {
  const [rows, setRows] = useState<FolderStat[] | null>(null);
  const [depth, setDepth] = useState(2);
  useEffect(() => {
    setRows(null);
    api.folderBreakdown(run.id, depth, 8).then(setRows).catch(() => setRows([]));
  }, [run.id, depth]);
  return (
    <Card
      title={
        <span className="inline-flex items-center gap-1.5">
          <FolderTree size={13} /> Largest folders by delta
        </span>
      }
      actions={
        <div className="flex text-[11.5px] rounded-md border border-line overflow-hidden">
          {[1, 2, 3].map((d) => (
            <button key={d} onClick={() => setDepth(d)} className={`px-2 h-6 ${depth === d ? "bg-surface-3 text-fg font-medium" : "text-fg-3 hover:text-fg"}`}>
              L{d}
            </button>
          ))}
        </div>
      }
    >
      {rows === null ? (
        <div className="h-[220px] grid place-items-center text-fg-3 text-[12px]">Loading…</div>
      ) : rows.length === 0 ? (
        <div className="h-[220px] grid place-items-center text-fg-3 text-[12px]">{run.bytes.copied + run.byClass.extra.files === 0 ? "No changes in any folder" : "No folder data (only failed/extra items kept for this run)"}</div>
      ) : (
        <TopFoldersChart rows={rows.map((r) => ({ ...r, folder: r.folder || "(root)" }))} />
      )}
    </Card>
  );
}

export function ExitFlags({ run }: { run: RunSummary }) {
  if (run.exitCode == null) return null;
  const bits: [number, string, string][] = [
    [1, "Files copied", "var(--s-good)"],
    [2, "Extras detected", "var(--c-extra)"],
    [4, "Mismatches", "var(--s-warn)"],
    [8, "Copy failures", "var(--s-crit)"],
    [16, "Fatal error", "var(--s-crit)"],
  ];
  return (
    <div className="flex items-center gap-1.5 flex-wrap">
      <span className="font-mono text-[11.5px] text-fg-2 mr-1">exit {run.exitCode}</span>
      {run.exitCode === 0 && <span className="text-[11.5px] text-fg-3">No changes — source and destination already in sync</span>}
      {bits
        .filter(([b]) => (run.exitCode! & b) !== 0)
        .map(([b, l, c]) => (
          <span key={b} className="inline-flex items-center gap-1 rounded border border-line px-1.5 h-5 text-[11px] text-fg-2">
            <span className="h-1.5 w-1.5 rounded-full" style={{ background: c }} />
            {b} · {l}
          </span>
        ))}
    </div>
  );
}

export function ErrorBanner({ text }: { text: string }) {
  return (
    <div className="flex gap-2.5 rounded-lg border border-[color-mix(in_srgb,var(--s-crit)_45%,transparent)] bg-[color-mix(in_srgb,var(--s-crit)_8%,transparent)] p-3 text-[12.5px] animate-in">
      <AlertOctagon size={16} className="shrink-0 text-crit mt-px" />
      <div className="font-mono text-[12px] whitespace-pre-wrap selectable">{text}</div>
    </div>
  );
}
