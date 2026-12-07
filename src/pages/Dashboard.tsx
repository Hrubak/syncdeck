import { useEffect, useMemo, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { ArrowRight, CalendarClock, CheckCircle2, Database, Eye, FolderSync, Gauge, Play, Plus, XCircle } from "lucide-react";
import { api } from "../api";
import { liveForJob, useApp } from "../store/app";
import { PageHeader } from "../components/PageHeader";
import { Button, Empty, Kpi, ModeBadge, PathText, ProgressBar, StatusBadge } from "../components/ui";
import { RunSpark } from "../components/charts";
import { fmtBytes, fmtCount, fmtDuration, fmtRelative, fmtSpeed, pct } from "../lib/format";
import { describeSchedule } from "../lib/schedule";
import type { Job, Progress, RunSummary } from "../lib/types";

export default function Dashboard() {
  const { jobs, live, loaded, lastFinished } = useApp();
  const [runs, setRuns] = useState<RunSummary[]>([]);
  useEffect(() => {
    api.listRuns(null, 1000).then(setRuns);
  }, [lastFinished]);

  const stats = useMemo(() => {
    const now = Date.now();
    const exec = runs.filter((r) => r.kind === "execute");
    const last7 = exec.filter((r) => now - new Date(r.startedAt).getTime() < 7 * 86400e3);
    const last30 = exec.filter((r) => now - new Date(r.startedAt).getTime() < 30 * 86400e3);
    const ok = last30.filter((r) => r.status === "success" || r.status === "warning").length;
    const next = jobs
      .filter((j) => j.nextRunAt)
      .sort((a, b) => (a.nextRunAt! < b.nextRunAt! ? -1 : 1))[0];
    return {
      bytes7: last7.reduce((a, r) => a + r.bytes.copied, 0),
      files7: last7.reduce((a, r) => a + r.files.copied, 0),
      rate: last30.length ? (ok / last30.length) * 100 : null,
      runs30: last30.length,
      failed30: last30.length - ok,
      next,
    };
  }, [runs, jobs]);

  const running = Object.values(live);

  return (
    <div>
      <PageHeader
        title="Jobs"
        subtitle={`${jobs.length} sync jobs · ${running.length ? `${running.length} running` : "idle"}`}
        actions={
          <Link to="/jobs/new">
            <Button variant="primary" icon={<Plus size={15} />}>
              New job
            </Button>
          </Link>
        }
      />
      <div className="p-7 space-y-6">
        <div className="grid grid-cols-4 gap-4">
          <Kpi
            label="Running now"
            icon={<Gauge size={13} />}
            value={running.length ? fmtSpeed(running.reduce((a, p) => a + (p.kind === "execute" ? p.bps : 0), 0)) : "Idle"}
            sub={running.length ? `${running.length} job${running.length > 1 ? "s" : ""} active` : "No transfers in progress"}
            color={running.length ? "var(--s-run)" : undefined}
          />
          <Kpi label="Synced, last 7 days" icon={<Database size={13} />} value={fmtBytes(stats.bytes7)} sub={`${fmtCount(stats.files7)} files copied`} />
          <Kpi
            label="Success rate, 30 days"
            icon={<CheckCircle2 size={13} />}
            value={stats.rate == null ? "—" : `${stats.rate.toFixed(0)}%`}
            sub={`${stats.runs30} runs · ${stats.failed30} failed`}
            color={stats.rate == null ? undefined : stats.rate >= 95 ? "var(--s-good)" : stats.rate >= 80 ? "var(--s-warn)" : "var(--s-crit)"}
          />
          <Kpi
            label="Next scheduled"
            icon={<CalendarClock size={13} />}
            value={stats.next ? fmtRelative(stats.next.nextRunAt) : "None"}
            sub={stats.next ? stats.next.name : "No schedules enabled"}
          />
        </div>

        {loaded && jobs.length === 0 ? (
          <div className="card">
            <Empty icon={<FolderSync size={36} />} title="No sync jobs yet">
              Create a job with a source and destination, preview the exact delta, then run it.
              <div className="mt-4">
                <Link to="/jobs/new">
                  <Button variant="primary" icon={<Plus size={15} />}>
                    Create first job
                  </Button>
                </Link>
              </div>
            </Empty>
          </div>
        ) : (
          <div className="grid grid-cols-1 xl:grid-cols-2 2xl:grid-cols-3 gap-4">
            {jobs.map((j, i) => (
              <JobCard key={j.id} job={j} live={liveForJob(live, j.id)} runs={runs.filter((r) => r.jobId === j.id)} index={i} />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

function JobCard({ job, live, runs, index }: { job: Job; live?: Progress; runs: RunSummary[]; index: number }) {
  const nav = useNavigate();
  const last = job.lastRun;
  const status = live ? "running" : last ? last.status : "never";
  const [busy, setBusy] = useState(false);

  const start = async (kind: "preview" | "execute", e: React.MouseEvent) => {
    e.stopPropagation();
    setBusy(true);
    try {
      await api.startRun(job.id, kind);
      nav(kind === "preview" ? `/jobs/${job.id}/preview` : `/jobs/${job.id}/run`);
    } catch (err) {
      alert(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      onClick={() => nav(`/jobs/${job.id}`)}
      className="card animate-in p-4 cursor-pointer transition-all duration-200 hover:border-line-strong hover:-translate-y-px hover:shadow-md group"
      style={{ animationDelay: `${index * 40}ms` }}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <h3 className="text-[14.5px] font-semibold truncate">{job.name}</h3>
            <ModeBadge mode={job.mode} />
          </div>
          <div className="mt-1.5 flex items-center gap-1.5 text-fg-2 min-w-0">
            <PathText path={job.source} className="max-w-[45%]" />
            <ArrowRight size={12} className="shrink-0 text-fg-3" />
            <PathText path={job.destination} className="max-w-[45%]" />
          </div>
        </div>
        <StatusBadge status={status} label={live ? (live.kind === "preview" ? "Previewing" : "Running") : undefined} />
      </div>

      <div className="mt-4 min-h-[64px]">
        {live ? (
          <LiveStrip p={live} />
        ) : last ? (
          <div className="grid grid-cols-3 gap-3">
            <Metric label="Last run" value={fmtRelative(last.startedAt)} sub={fmtDuration(last.durationSec)} />
            <Metric label="Synced" value={fmtBytes(last.bytes.copied)} sub={`${fmtCount(last.files.copied)} files`} />
            <Metric
              label="Failed"
              value={
                <span className={last.files.failed ? "text-crit inline-flex items-center gap-1" : ""}>
                  {last.files.failed ? <XCircle size={14} /> : null}
                  {fmtCount(last.files.failed)}
                </span>
              }
              sub={job.mode === "mirror" ? `${fmtCount(last.byClass.extra.files)} extras removed` : `${fmtCount(last.files.skipped)} unchanged`}
            />
          </div>
        ) : (
          <div className="text-[12.5px] text-fg-3 pt-2">Not run yet. Start with a dry-run preview to see the exact delta.</div>
        )}
      </div>

      <div className="mt-4 pt-3 border-t border-line flex items-center justify-between gap-3">
        <div className="flex items-center gap-3 min-w-0">
          <RunSpark runs={runs} />
          <div className="text-[11.5px] text-fg-3 min-w-0 truncate">
            <CalendarClock size={12} className="inline -mt-0.5 mr-1" />
            {describeSchedule(job.schedule)}
            {job.nextRunAt && <span className="text-fg-2"> · next {fmtRelative(job.nextRunAt)}</span>}
          </div>
        </div>
        <div className="flex items-center gap-1.5 opacity-80 group-hover:opacity-100 transition-opacity">
          <Button size="sm" variant="ghost" icon={<Eye size={13} />} disabled={!!live || busy} onClick={(e) => start("preview", e)}>
            Preview
          </Button>
          <Button size="sm" variant="secondary" icon={<Play size={13} />} disabled={!!live || busy} onClick={(e) => start("execute", e)}>
            Run
          </Button>
        </div>
      </div>
    </div>
  );
}

function Metric({ label, value, sub }: { label: string; value: React.ReactNode; sub?: React.ReactNode }) {
  return (
    <div>
      <div className="text-[11px] text-fg-3">{label}</div>
      <div className="num text-[15px] font-semibold mt-0.5">{value}</div>
      {sub && <div className="num text-[11px] text-fg-3">{sub}</div>}
    </div>
  );
}

function LiveStrip({ p }: { p: Progress }) {
  if (p.kind === "preview" || p.phase === "scanning" || p.phase === "starting") {
    return (
      <div className="space-y-2">
        <div className="flex justify-between text-[12px] text-fg-2 num">
          <span>
            {p.kind === "preview" ? "Scanning…" : "Planning copy…"} {fmtCount(p.filesScanned)} files checked
            {p.expectedFiles ? ` (≈${Math.min(99, Math.round((p.filesScanned / p.expectedFiles) * 100))}%)` : ""}
          </span>
          <span>
            {fmtCount(p.kind === "preview" ? p.filesDone : p.filesTotal)} changes · {fmtBytes(p.kind === "preview" ? p.bytesDone : p.bytesTotal)}
          </span>
        </div>
        <ProgressBar value={p.expectedFiles ? Math.min(99.5, (p.filesScanned / p.expectedFiles) * 100) : 0} indeterminate={!p.expectedFiles} color="var(--s-run)" height={6} />
        <div className="font-mono text-[11px] text-fg-3 truncate">{p.currentDir || p.currentFile}</div>
      </div>
    );
  }
  const v = pct(p.bytesDone, p.bytesTotal);
  return (
    <div className="space-y-2">
      <div className="flex justify-between items-baseline num">
        <span className="text-[20px] font-semibold">{v.toFixed(1)}%</span>
        <span className="text-[12px] text-fg-2">
          {fmtSpeed(p.bps)} · ETA {fmtDuration(p.etaSec)}
        </span>
      </div>
      <ProgressBar value={v} active color="var(--s-run)" height={6} />
      <div className="flex justify-between text-[11px] text-fg-3 num">
        <span>
          {fmtBytes(p.bytesDone)} / {fmtBytes(p.bytesTotal)}
        </span>
        <span>
          {fmtCount(p.filesDone)} / {fmtCount(p.filesTotal)} files
        </span>
      </div>
    </div>
  );
}
