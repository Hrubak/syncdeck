import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { Activity, Clock, FileText, Gauge, Square, Timer, XCircle } from "lucide-react";
import { api } from "../api";
import { liveForJob, useApp } from "../store/app";
import { ScanProgress } from "../components/ScanProgress";
import { PageHeader } from "../components/PageHeader";
import { Button, Card, Empty, Kpi, ModeBadge, ProgressBar, StatusBadge } from "../components/ui";
import { VerifyCard } from "../components/VerifyCard";
import { BytesChart, SpeedChart } from "../components/charts";
import { fmtBytes, fmtClock, fmtCount, fmtDuration, fmtSpeed, pct } from "../lib/format";
import { CLASS_META } from "../lib/classes";
import type { ActionClass, Job } from "../lib/types";

export default function LiveRun() {
  const { id } = useParams();
  const nav = useNavigate();
  const { live, lastFinished } = useApp();
  const [job, setJob] = useState<Job | null>(null);
  const p = id ? liveForJob(live, id) : undefined;
  const runIdRef = useRef<string | null>(null);
  if (p) runIdRef.current = p.runId;

  useEffect(() => {
    if (id) api.getJob(id).then(setJob);
  }, [id]);

  // When this run finishes, go to its report.
  useEffect(() => {
    if (lastFinished && lastFinished.runId === runIdRef.current) {
      const t = setTimeout(() => nav(`/runs/${lastFinished.runId}`, { replace: true }), 700);
      return () => clearTimeout(t);
    }
  }, [lastFinished, nav]);

  const peak = useMemo(() => (p ? p.samples.reduce((m, s) => Math.max(m, s.bps), 0) : 0), [p]);
  const avg = p && p.elapsedSec > 0 ? p.bytesDone / p.elapsedSec : 0;

  if (!p || p.kind !== "execute") {
    return (
      <div>
        <PageHeader crumbs={[{ label: "Jobs", to: "/" }, { label: job?.name ?? "…", to: `/jobs/${id}` }, { label: "Run" }]} title="Live run" />
        <div className="p-7">
          <div className="card">
            <Empty icon={<Activity size={36} />} title={lastFinished?.jobId === id ? "Run finished" : "Not running"}>
              {lastFinished?.jobId === id ? "Opening the run report…" : "This job has no active transfer."}
              <div className="mt-4 flex gap-2 justify-center">
                <Button onClick={() => nav(`/jobs/${id}`)}>Job overview</Button>
                <Button variant="primary" onClick={() => id && api.startRun(id, "execute")}>
                  Start run
                </Button>
              </div>
            </Empty>
          </div>
        </div>
      </div>
    );
  }

  const v = pct(p.bytesDone, p.bytesTotal);
  const scanning = p.phase === "scanning" || p.phase === "starting";
  const classes: ActionClass[] = [...(job?.mode === "mirror" ? (["new", "newer", "changed", "modified", "older", "extra", "failed"] as ActionClass[]) : (["new", "newer", "changed", "modified", "older", "failed"] as ActionClass[])), ...(p.verify ? (["mismatch"] as ActionClass[]) : [])];

  return (
    <div>
      <PageHeader
        crumbs={[{ label: "Jobs", to: "/" }, { label: job?.name ?? "…", to: `/jobs/${id}` }, { label: "Live run" }]}
        title={
          <span className="flex items-center gap-2">
            {job?.name} {job && <ModeBadge mode={job.mode} />} <StatusBadge status="running" />
          </span>
        }
        subtitle={
          <span className="font-mono text-[12px]">
            {job?.source} → {job?.destination}
          </span>
        }
        actions={
          <Button variant="secondary" icon={<Square size={13} />} onClick={() => confirm("Stop this run? Files already copied stay in place.") && api.cancelRun(p.runId)}>
            Stop
          </Button>
        }
      />
      <div className="p-7 space-y-5">
        {scanning ? (
          <ScanProgress p={p} title="Building copy plan (list-only scan)…" changes={{ files: p.filesTotal, bytes: p.bytesTotal }} mirror={job?.mode === "mirror"} showClasses={false} sharepoint={!!job?.sharepoint} />
        ) : p.phase === "verifying" && p.verify ? (
          <VerifyCard v={p.verify} live />
        ) : (
        <Card>
          <div className="flex items-end justify-between gap-6">
            <div>
              <div className="text-[12px] text-fg-2">{scanning ? "Building copy plan (list-only scan)…" : p.phase === "finishing" ? "Finishing…" : "Copying"}</div>
              <div className="num text-[44px] leading-[48px] font-semibold tracking-tight">
                {scanning ? (
                  <span className="text-[30px]">
                    {fmtCount(p.filesTotal)} <span className="text-[18px] text-fg-3">files · {fmtBytes(p.bytesTotal)} planned</span>
                  </span>
                ) : (
                  <>
                    {v.toFixed(1)}
                    <span className="text-[24px] text-fg-3">%</span>
                  </>
                )}
              </div>
            </div>
            <div className="grid grid-cols-4 gap-8 text-right num pb-1">
              <Stat label="Speed" value={fmtSpeed(p.bps)} />
              <Stat label="ETA" value={fmtDuration(p.etaSec)} />
              <Stat label="Elapsed" value={fmtClock(p.elapsedSec)} />
              <Stat label="Transferred" value={`${fmtBytes(p.bytesDone)} / ${fmtBytes(p.bytesTotal)}`} />
            </div>
          </div>
          <div className="mt-4">
            <ProgressBar value={scanning ? 100 : v} active color={scanning ? "var(--text-3)" : "var(--s-run)"} height={10} />
          </div>
          <div className="mt-4 rounded-md bg-surface-2 border border-line px-3 py-2.5">
            <div className="flex items-center justify-between gap-4 text-[12px]">
              <span className="flex items-center gap-1.5 text-fg-2 min-w-0">
                <FileText size={13} className="shrink-0" />
                {/* Before the first file starts, show the engine's status line (SharePoint: library read, scan, folder creation). */}
                <span className="font-mono truncate selectable" title={p.currentFile || p.currentDir}>
                  {p.currentFile || p.currentDir || "…"}
                </span>
              </span>
              <span className="num text-fg-2 shrink-0">
                {fmtBytes(p.currentFileSize)} · {(p.currentFilePct * 100).toFixed(0)}%
              </span>
            </div>
            <div className="mt-2">
              <ProgressBar value={p.currentFilePct * 100} height={3} color="var(--c-newer)" />
            </div>
          </div>
        </Card>
        )}

        <div className="grid grid-cols-4 gap-4">
          <Kpi label="Files" icon={<FileText size={13} />} value={`${fmtCount(p.filesDone)}`} sub={`of ${fmtCount(p.filesTotal)} planned`} />
          <Kpi label="Average speed" icon={<Gauge size={13} />} value={fmtSpeed(avg)} sub={`peak ${fmtSpeed(peak)}`} />
          <Kpi label="Remaining" icon={<Timer size={13} />} value={fmtBytes(Math.max(0, p.bytesTotal - p.bytesDone))} sub={`${fmtCount(Math.max(0, p.filesTotal - p.filesDone))} files`} />
          <Kpi
            label="Failed"
            icon={<XCircle size={13} />}
            value={<span className={p.failed ? "text-crit" : ""}>{fmtCount(p.failed)}</span>}
            sub={p.failed ? "see report when finished" : "no errors so far"}
            color={p.failed ? "var(--s-crit)" : undefined}
          />
        </div>

        <div className="grid grid-cols-2 gap-5">
          <Card title="Transfer speed">
            <SpeedChart samples={p.samples} avg={avg} height={220} live />
          </Card>
          <Card title="Cumulative bytes">
            <BytesChart samples={p.samples} total={p.bytesTotal} height={220} live />
          </Card>
        </div>

        <Card
          title={
            <span className="inline-flex items-center gap-1.5">
              <Clock size={13} /> Processed by class
            </span>
          }
        >
          <div className="grid grid-cols-6 gap-3">
            {classes.map((c) => (
              <div key={c} className="rounded-md bg-surface-2 border border-line px-3 py-2">
                <div className="flex items-center gap-1.5 text-[11px] text-fg-3">
                  <span className="h-2 w-2 rounded-full" style={{ background: CLASS_META[c].color }} />
                  {c === "extra" ? "Extra (deleted)" : CLASS_META[c].label}
                </div>
                <div className={`num text-[18px] font-semibold ${c === "failed" && p.counts.failed ? "text-crit" : ""}`}>{fmtCount(p.counts[c])}</div>
              </div>
            ))}
          </div>
        </Card>
      </div>
    </div>
  );
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div>
      <div className="text-[11px] text-fg-3">{label}</div>
      <div className="text-[16px] font-semibold">{value}</div>
    </div>
  );
}
