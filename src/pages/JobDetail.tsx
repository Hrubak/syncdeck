import { useEffect, useState } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import { ArrowRight, CalendarClock, Eye, Pencil, Play } from "lucide-react";
import { api } from "../api";
import { liveForJob, useApp } from "../store/app";
import { PageHeader } from "../components/PageHeader";
import { Button, Card, Empty, Kpi, ModeBadge, PathText, ProgressBar, StatusBadge } from "../components/ui";
import { ClassStackBar, RunHistoryChart } from "../components/charts";
import { RunTable } from "../components/RunTable";
import { fmtBytes, fmtCount, fmtDateTime, fmtDuration, fmtRelative, fmtSpeed, pct } from "../lib/format";
import { describeSchedule } from "../lib/schedule";
import { CLASS_META, CHART_CLASSES } from "../lib/classes";
import type { Job, RunSummary } from "../lib/types";

export default function JobDetail() {
  const { id } = useParams();
  const nav = useNavigate();
  const { live, lastFinished } = useApp();
  const [job, setJob] = useState<Job | null>(null);
  const [runs, setRuns] = useState<RunSummary[]>([]);
  const p = id ? liveForJob(live, id) : undefined;

  useEffect(() => {
    if (!id) return;
    api.getJob(id).then(setJob);
    api.listRuns(id, 200).then(setRuns);
  }, [id, lastFinished]);

  if (!job) return <div className="p-7 text-fg-3">Loading…</div>;
  const exec = runs.filter((r) => r.kind === "execute");
  const totalBytes = exec.reduce((a, r) => a + r.bytes.copied, 0);
  const ok = exec.filter((r) => r.status === "success" || r.status === "warning").length;
  const start = async (kind: "preview" | "execute") => {
    try {
      await api.startRun(job.id, kind);
      nav(kind === "preview" ? `/jobs/${job.id}/preview` : `/jobs/${job.id}/run`);
    } catch (e) {
      alert(String(e));
    }
  };
  const lp = job.lastPreview;

  return (
    <div>
      <PageHeader
        crumbs={[{ label: "Jobs", to: "/" }, { label: job.name }]}
        title={
          <span className="flex items-center gap-2">
            {job.name} <ModeBadge mode={job.mode} /> <StatusBadge status={p ? "running" : job.lastRun?.status ?? "never"} />
          </span>
        }
        subtitle={
          <span className="flex items-center gap-1.5">
            <PathText path={job.source} /> <ArrowRight size={12} className="text-fg-3 shrink-0" /> <PathText path={job.destination} />
          </span>
        }
        actions={
          <>
            <Link to={`/jobs/${job.id}/edit`}>
              <Button icon={<Pencil size={13} />}>Edit</Button>
            </Link>
            <Button icon={<Eye size={14} />} disabled={!!p} onClick={() => start("preview")}>
              Preview
            </Button>
            <Button variant="primary" icon={<Play size={14} />} disabled={!!p} onClick={() => (job.mode === "mirror" && !lp ? nav(`/jobs/${job.id}/preview`) : start("execute"))}>
              Run now
            </Button>
          </>
        }
      />
      <div className="p-7 space-y-5">
        {p && (
          <Link to={p.kind === "preview" ? `/jobs/${job.id}/preview` : `/jobs/${job.id}/run`} className="block card p-4 hover:border-line-strong animate-in">
            <div className="flex justify-between text-[13px] num">
              <span className="font-medium text-run">{p.kind === "preview" ? "Preview scan in progress" : `Running · ${pct(p.bytesDone, p.bytesTotal).toFixed(1)}%`}</span>
              <span className="text-fg-2">{p.kind === "execute" ? `${fmtSpeed(p.bps)} · ETA ${fmtDuration(p.etaSec)}` : `${fmtCount(p.filesDone)} changes found`}</span>
            </div>
            <div className="mt-2">
              <ProgressBar value={p.kind === "execute" ? pct(p.bytesDone, p.bytesTotal) : 100} active color="var(--s-run)" height={6} />
            </div>
          </Link>
        )}
        <div className="grid grid-cols-4 gap-4">
          <Kpi label="Last run" value={job.lastRun ? fmtRelative(job.lastRun.startedAt) : "Never"} sub={job.lastRun ? `${fmtBytes(job.lastRun.bytes.copied)} in ${fmtDuration(job.lastRun.durationSec)}` : "—"} />
          <Kpi label="Total synced" value={fmtBytes(totalBytes)} sub={`${exec.length} runs`} />
          <Kpi label="Success rate" value={exec.length ? `${((ok / exec.length) * 100).toFixed(0)}%` : "—"} sub={`${exec.length - ok} failed`} color={exec.length ? (ok === exec.length ? "var(--s-good)" : "var(--s-warn)") : undefined} />
          <Kpi
            label="Schedule"
            icon={<CalendarClock size={13} />}
            value={describeSchedule(job.schedule)}
            sub={job.nextRunAt ? `next ${fmtRelative(job.nextRunAt)} · ${fmtDateTime(job.nextRunAt)}` : "manual only"}
          />
        </div>

        <div className="grid grid-cols-[minmax(0,1.6fr)_minmax(0,1fr)] gap-5">
          <Card title="Data copied per run">
            {exec.length ? <RunHistoryChart runs={runs} onPick={(r) => nav(`/runs/${r.id}`)} /> : <Empty title="No runs yet" />}
          </Card>
          <Card title="Latest preview" actions={lp && <Link to={`/jobs/${job.id}/preview`} className="text-[12px] text-accent hover:underline">Open</Link>}>
            {lp ? (
              <div className="space-y-3">
                <div className="flex justify-between items-baseline num">
                  <span className="text-[22px] font-semibold">{fmtBytes(lp.bytes.copied)}</span>
                  <span className="text-[12px] text-fg-3">{fmtRelative(lp.startedAt)}</span>
                </div>
                <ClassStackBar byClass={lp.byClass} />
                <div className="grid grid-cols-2 gap-x-4 gap-y-1 text-[12px] num">
                  {CHART_CLASSES.filter((c) => lp.byClass[c].files > 0).map((c) => (
                    <div key={c} className="flex justify-between">
                      <span className="flex items-center gap-1.5 text-fg-2">
                        <span className="h-2 w-2 rounded-sm" style={{ background: CLASS_META[c].color }} />
                        {CLASS_META[c].label}
                      </span>
                      <span>{fmtCount(lp.byClass[c].files)}</span>
                    </div>
                  ))}
                </div>
              </div>
            ) : (
              <div className="text-[12.5px] text-fg-3 py-6 text-center">
                No preview yet.
                <div className="mt-3">
                  <Button size="sm" icon={<Eye size={13} />} onClick={() => start("preview")}>
                    Run preview
                  </Button>
                </div>
              </div>
            )}
          </Card>
        </div>

        <Card title="Run history" pad={false}>
          {runs.length ? <RunTable runs={runs} /> : <Empty title="No runs recorded" />}
        </Card>
      </div>
    </div>
  );
}
