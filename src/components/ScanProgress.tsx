import { useEffect, useRef, useState } from "react";
import { AlertTriangle, FileText, Folder, Info, Loader2 } from "lucide-react";
import { Card, ProgressBar } from "./ui";
import { fmtBytes, fmtClock, fmtCount, fmtDuration } from "../lib/format";
import { CLASS_META, CHART_CLASSES } from "../lib/classes";
import type { Progress } from "../lib/types";

type Point = { t: number; files: number; dirs: number };

const STALL_SEC = 20;
const RATE_WINDOW_SEC = 8;

/**
 * Live feedback for a list-only robocopy scan (preview, or the planning pass before a copy).
 * Robocopy prints one header per source folder with its file count, so the engine reports
 * folders/files checked even when nothing changed. When an earlier run with the same command
 * line exists, its totals turn this into an approximate percentage.
 */
export function ScanProgress({ p, title, changes, mirror, showClasses = true, sharepoint = false }: { p: Progress; title: string; changes: { files: number; bytes: number }; mirror: boolean; showClasses?: boolean; sharepoint?: boolean }) {
  const hist = useRef<{ runId: string; pts: Point[]; dir: string; dirSince: number }>({ runId: "", pts: [], dir: "", dirSince: 0 });
  const [, force] = useState(0);

  // Keep a short client-side history for the rate, the sparkline and stall detection.
  useEffect(() => {
    const h = hist.current;
    if (h.runId !== p.runId) {
      h.runId = p.runId;
      h.pts = [];
      h.dir = "";
      h.dirSince = p.elapsedSec;
    }
    const last = h.pts[h.pts.length - 1];
    if (!last || p.elapsedSec - last.t >= 0.9) {
      h.pts.push({ t: p.elapsedSec, files: p.filesScanned, dirs: p.dirsScanned });
      if (h.pts.length > 240) h.pts = h.pts.filter((_, i) => i % 2 === 0 || i === h.pts.length - 1);
    }
    if (p.currentDir !== h.dir) {
      h.dir = p.currentDir;
      h.dirSince = p.elapsedSec;
    }
    force((n) => n + 1);
  }, [p.runId, p.elapsedSec, p.filesScanned, p.dirsScanned, p.currentDir]);

  const pts = hist.current.pts;
  const rate = rateOver(pts, RATE_WINDOW_SEC);
  const series = rateSeries(pts);
  const sameDirFor = p.currentDir ? p.elapsedSec - hist.current.dirSince : 0;
  const started = p.dirsScanned > 0 || p.filesScanned > 0;

  const expected = p.expectedFiles && p.expectedFiles > 0 ? p.expectedFiles : null;
  const fraction = expected ? Math.min(0.995, p.filesScanned / expected) : null;
  const remaining = expected && rate.files > 0 ? Math.max(0, expected - p.filesScanned) / rate.files : null;
  const deletes = mirror ? p.counts.extra : 0;
  const classes = mirror ? CHART_CLASSES : CHART_CLASSES.filter((c) => c !== "extra");

  return (
    <Card className="border-[color-mix(in_srgb,var(--s-run)_40%,transparent)]">
      <div className="flex items-center gap-3">
        <Loader2 size={18} className="animate-spin text-run shrink-0" />
        <div className="flex-1 min-w-0 flex items-baseline justify-between gap-4">
          <span className="text-[13.5px] font-medium">{started ? title : sharepoint ? "Connecting to SharePoint…" : "Starting robocopy…"}</span>
          <span className="num text-[12.5px] text-fg-2 shrink-0">elapsed {fmtClock(p.elapsedSec)}</span>
        </div>
      </div>

      <div className="mt-3">
        <ProgressBar value={(fraction ?? 0) * 100} indeterminate={fraction === null} color="var(--s-run)" height={6} />
        <div className="mt-1.5 flex justify-between gap-4 text-[11.5px] text-fg-3 num">
          {fraction !== null ? (
            <>
              <span>
                ≈ {(fraction * 100).toFixed(fraction < 0.1 ? 1 : 0)}% checked · based on the last scan of this job ({fmtCount(expected)} files)
              </span>
              <span>{remaining !== null && started ? `about ${fmtDuration(remaining)} left` : ""}</span>
            </>
          ) : (
            <span>First scan with these settings: the total is known when the scan finishes.</span>
          )}
        </div>
      </div>

      <div className="mt-4 grid grid-cols-4 gap-3">
        <Tile label="Folders checked" value={fmtCount(p.dirsScanned)} sub={p.expectedDirs ? `of ~${fmtCount(p.expectedDirs)}` : "source folders compared"} />
        <Tile label="Files checked" value={fmtCount(p.filesScanned)} sub={expected ? `of ~${fmtCount(expected)}` : "size and timestamp compared"} />
        <Tile label="Check rate" value={started ? `${fmtCount(Math.round(rate.files))} files/s` : "—"} sub={started ? `${fmtCount(Math.round(rate.dirs))} folders/s` : "waiting for the first folder"}>
          <Sparkline values={series} />
        </Tile>
        <Tile
          label="Changes found"
          value={fmtCount(changes.files)}
          sub={`${fmtBytes(changes.bytes)} to copy${mirror ? ` · ${fmtCount(deletes)} to delete` : ""}`}
          tone={deletes > 0 ? "warn" : undefined}
        />
      </div>

      <div className="mt-3 rounded-md bg-surface-2 border border-line px-3 py-2 space-y-1">
        <div className="flex items-center gap-2 text-[12px] min-w-0">
          <Folder size={13} className="shrink-0 text-fg-3" />
          <span className="text-fg-3 shrink-0">Checking</span>
          <span className="font-mono truncate selectable text-fg-2" title={p.currentDir}>
            {p.currentDir || "…"}
          </span>
        </div>
        <div className="flex items-center gap-2 text-[12px] min-w-0">
          <FileText size={13} className="shrink-0 text-fg-3" />
          <span className="text-fg-3 shrink-0">Latest change</span>
          <span className="font-mono truncate selectable text-fg-3" title={p.currentFile}>
            {p.currentFile || "none yet"}
          </span>
        </div>
        {sameDirFor >= STALL_SEC && (
          <div className="flex items-center gap-2 text-[12px] text-fg-2 pt-0.5">
            <AlertTriangle size={13} className="shrink-0 text-warn" />
            The scan has been in this folder for {fmtDuration(sameDirFor)}. It is still running: a folder with many files, or a slow share, takes a while to list.
          </div>
        )}
      </div>

      {showClasses && (
      <div className="mt-3 grid gap-3" style={{ gridTemplateColumns: `repeat(${classes.length}, minmax(0, 1fr))` }}>
        {classes.map((c) => (
          <div key={c} className="rounded-md bg-surface-2 border border-line px-3 py-2">
            <div className="flex items-center gap-1.5 text-[11px] text-fg-3">
              <span className="h-2 w-2 rounded-full" style={{ background: CLASS_META[c].color }} />
              {c === "extra" ? "Extra (to delete)" : CLASS_META[c].label}
            </div>
            <div className="num text-[16px] font-semibold">{fmtCount(p.counts[c])}</div>
          </div>
        ))}
      </div>
      )}

      <div className="mt-3 flex items-start gap-2 text-[11.5px] text-fg-3">
        <Info size={13} className="shrink-0 mt-px" />
        <span>
          {sharepoint
            ? "Nothing is uploaded while scanning. Syncdeck reads the library's changes from SharePoint (the first scan reads the whole library), then compares size and modified date of every source file."
            : "Nothing is copied while scanning. Robocopy compares the size and timestamp of every file in both trees, so on network shares the scan is limited by how fast the servers list folders, not by bandwidth."}
        </span>
      </div>
    </Card>
  );
}

function Tile({ label, value, sub, tone, children }: { label: string; value: string; sub: string; tone?: "warn"; children?: React.ReactNode }) {
  return (
    <div className="relative rounded-md bg-surface-2 border border-line px-3 py-2 overflow-hidden">
      <div className="text-[11px] text-fg-3">{label}</div>
      <div className="num text-[18px] font-semibold leading-tight">{value}</div>
      <div className={`num text-[11px] truncate ${tone === "warn" ? "text-[var(--c-extra)]" : "text-fg-3"}`}>{sub}</div>
      {children}
    </div>
  );
}

/** Files and folders per second over the last `win` seconds. */
function rateOver(pts: Point[], win: number): { files: number; dirs: number } {
  if (pts.length < 2) return { files: 0, dirs: 0 };
  const b = pts[pts.length - 1];
  let a = pts[0];
  for (let i = pts.length - 2; i >= 0; i--) {
    a = pts[i];
    if (b.t - a.t >= win) break;
  }
  const dt = b.t - a.t;
  return dt > 0 ? { files: (b.files - a.files) / dt, dirs: (b.dirs - a.dirs) / dt } : { files: 0, dirs: 0 };
}

/** Files/s between consecutive points, lightly smoothed. */
function rateSeries(pts: Point[]): number[] {
  const out: number[] = [];
  for (let i = 1; i < pts.length; i++) {
    const dt = pts[i].t - pts[i - 1].t;
    out.push(dt > 0 ? (pts[i].files - pts[i - 1].files) / dt : 0);
  }
  return out.map((_, i) => {
    const s = out.slice(Math.max(0, i - 2), i + 1);
    return s.reduce((x, y) => x + y, 0) / s.length;
  });
}

function Sparkline({ values }: { values: number[] }) {
  if (values.length < 3) return null;
  const v = values.slice(-90);
  const max = Math.max(...v, 1);
  const w = 100;
  const h = 100;
  const pts = v.map((y, i) => `${(i / (v.length - 1)) * w},${h - (y / max) * h * 0.9}`).join(" ");
  return (
    <svg className="absolute right-2 bottom-2 w-[42%] h-[55%] pointer-events-none" viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" aria-hidden>
      <polyline points={`0,${h} ${pts} ${w},${h}`} fill="var(--s-run)" opacity={0.12} stroke="none" />
      <polyline points={pts} fill="none" stroke="var(--s-run)" strokeWidth={2} vectorEffect="non-scaling-stroke" strokeLinejoin="round" />
    </svg>
  );
}
