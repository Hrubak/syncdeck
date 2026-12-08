import { useEffect, useState } from "react";
import { Link, useParams } from "react-router-dom";
import { Clock, Copy, FileText, Gauge, ScrollText } from "lucide-react";
import { api } from "../api";
import { PageHeader } from "../components/PageHeader";
import { Button, Card, Kpi, ModeBadge, StatusBadge } from "../components/ui";
import { BytesChart, SpeedChart } from "../components/charts";
import { ActionList } from "../components/ActionList";
import { BreakdownCard, DeltaKpis, ErrorBanner, ExitFlags, FoldersCard, TotalsTable } from "../components/RunViews";
import { VerifyCard } from "../components/VerifyCard";
import { fmtDateTime, fmtDuration, fmtSpeed } from "../lib/format";
import type { ActionClass, RunSummary } from "../lib/types";

export default function RunDetail() {
  const { runId } = useParams();
  const [run, setRun] = useState<RunSummary | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [picked, setPicked] = useState<ActionClass[]>([]);
  const [log, setLog] = useState<string | null>(null);

  useEffect(() => {
    if (!runId) return;
    api.getRun(runId).then(
      (r) => {
        setRun(r);
        if (r.verify?.filesMismatched) setPicked(["mismatch"]);
        else if (r.files.failed) setPicked(["failed"]);
      },
      (e) => setErr(String(e)),
    );
  }, [runId]);

  if (err) return <div className="p-7"><ErrorBanner text={err} /></div>;
  if (!run) return <div className="p-7 text-fg-3">Loading…</div>;

  const isExec = run.kind === "execute";
  const classes: ActionClass[] = ["new", "newer", "changed", "modified", "older", ...(run.mode === "mirror" || run.byClass.extra.files ? (["extra"] as ActionClass[]) : []), "failed", ...(run.verify ? (["mismatch"] as ActionClass[]) : [])];

  return (
    <div>
      <PageHeader
        crumbs={[{ label: "Jobs", to: "/" }, { label: run.jobName, to: `/jobs/${run.jobId}` }, { label: isExec ? "Run report" : "Preview report" }]}
        title={
          <span className="flex items-center gap-2">
            {isExec ? "Run" : "Preview"} · {fmtDateTime(run.startedAt)} <ModeBadge mode={run.mode} /> <StatusBadge status={run.status} />
          </span>
        }
        subtitle={`Duration ${fmtDuration(run.durationSec)}${isExec ? ` · avg ${fmtSpeed(run.avgBps)}` : ""}`}
        actions={
          <>
            <Button icon={<ScrollText size={14} />} onClick={() => api.readLog(run.id, 256 * 1024).then(setLog)}>
              View log
            </Button>
            <Link to={`/jobs/${run.jobId}`}>
              <Button>Job overview</Button>
            </Link>
          </>
        }
      />
      <div className="p-7 space-y-5">
        {run.error && <ErrorBanner text={run.error} />}
        <DeltaKpis run={run} />
        {isExec && (
          <>
            <div className="grid grid-cols-4 gap-4">
              <Kpi label="Duration" icon={<Clock size={13} />} value={fmtDuration(run.durationSec)} sub={`${fmtDateTime(run.startedAt)} → ${fmtDateTime(run.endedAt)}`} />
              <Kpi label="Average speed" icon={<Gauge size={13} />} value={fmtSpeed(run.avgBps)} sub={`peak ${fmtSpeed(run.peakBps)}`} />
              <Kpi label="Failed files" icon={<FileText size={13} />} value={<span className={run.files.failed ? "text-crit" : ""}>{run.files.failed.toLocaleString()}</span>} color={run.files.failed ? "var(--s-crit)" : undefined} sub={run.files.failed ? "listed under Failed below" : "none"} />
              <Kpi label="Exit code" value={<span className="font-mono">{run.exitCode ?? "—"}</span>} sub={run.exitFlags.join(", ") || "—"} />
            </div>
            {run.verify && <VerifyCard v={run.verify} />}
            <div className="grid grid-cols-2 gap-5">
              <Card title="Transfer speed">
                <SpeedChart samples={run.speedSamples} avg={run.avgBps} />
              </Card>
              <Card title="Cumulative bytes">
                <BytesChart samples={run.speedSamples} total={run.bytesPlanned || run.bytes.copied} />
              </Card>
            </div>
          </>
        )}
        <div className="grid grid-cols-2 gap-5">
          <BreakdownCard run={run} picked={picked} onPick={(c) => setPicked((s) => (s.includes(c) ? s.filter((x) => x !== c) : [...s, c]))} />
          <FoldersCard run={run} />
        </div>
        <Card title="Totals" actions={<ExitFlags run={run} />}>
          <TotalsTable run={run} />
        </Card>
        <Card title="Actions">
          <ActionList runId={run.id} byClass={run.byClass} classes={classes} selected={picked} onSelect={setPicked} />
        </Card>
        <Card
          title="Command"
          actions={
            <button className="text-fg-3 hover:text-fg" onClick={() => navigator.clipboard.writeText(run.commandLine)} title="Copy">
              <Copy size={14} />
            </button>
          }
        >
          <pre className="font-mono text-[11.5px] text-fg-2 whitespace-pre-wrap break-all selectable">{run.commandLine}</pre>
          {run.logPath && <div className="mt-2 text-[11.5px] text-fg-3 font-mono selectable">Log: {run.logPath}</div>}
        </Card>
      </div>

      {log !== null && (
        <div className="fixed inset-0 z-50 bg-black/45 backdrop-blur-[2px] grid place-items-center animate-in" onClick={() => setLog(null)}>
          <div className="card w-[min(1100px,92vw)] h-[80vh] flex flex-col" onClick={(e) => e.stopPropagation()}>
            <div className="flex items-center justify-between px-4 h-11 border-b border-line">
              <span className="font-semibold text-[13px]">Log (last 256 KB)</span>
              <Button size="sm" variant="ghost" onClick={() => setLog(null)}>
                Close
              </Button>
            </div>
            <pre className="flex-1 overflow-auto p-4 font-mono text-[11.5px] leading-[1.5] text-fg-2 selectable whitespace-pre">{log || "(empty)"}</pre>
          </div>
        </div>
      )}
    </div>
  );
}
