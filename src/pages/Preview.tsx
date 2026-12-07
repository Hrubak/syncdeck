import { useEffect, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { AlertTriangle, Eye, Loader2, Play, RotateCw, Square } from "lucide-react";
import { api } from "../api";
import { liveForJob, useApp } from "../store/app";
import { PageHeader } from "../components/PageHeader";
import { Button, Card, Empty, ModeBadge, ProgressBar } from "../components/ui";
import { ActionList } from "../components/ActionList";
import { BreakdownCard, DeltaKpis, ErrorBanner, ExitFlags, FoldersCard, TotalsTable } from "../components/RunViews";
import { fmtBytes, fmtCount, fmtDateTime, fmtDuration, fmtRelative } from "../lib/format";
import { CLASS_META, CHART_CLASSES } from "../lib/classes";
import type { ActionClass, Job, RunSummary } from "../lib/types";

export default function Preview() {
  const { id } = useParams();
  const nav = useNavigate();
  const { live, lastFinished } = useApp();
  const [job, setJob] = useState<Job | null>(null);
  const [run, setRun] = useState<RunSummary | null>(null);
  const [picked, setPicked] = useState<ActionClass[]>([]);
  const [confirming, setConfirming] = useState(false);
  const p = id ? liveForJob(live, id) : undefined;
  const scanning = p?.kind === "preview";

  useEffect(() => {
    if (!id) return;
    api.getJob(id).then((j) => {
      setJob(j);
      setRun(j.lastPreview ?? null);
    });
  }, [id, lastFinished]);

  const startPreview = async () => {
    if (!id) return;
    try {
      await api.startRun(id, "preview");
    } catch (e) {
      alert(String(e));
    }
  };
  const execute = async () => {
    if (!id) return;
    await api.startRun(id, "execute");
    nav(`/jobs/${id}/run`);
  };

  const deletes = run && run.mode === "mirror" ? run.byClass.extra.files : 0;
  const stale = run && job && new Date(job.updatedAt) > new Date(run.startedAt);

  return (
    <div>
      <PageHeader
        crumbs={[{ label: "Jobs", to: "/" }, { label: job?.name ?? "…", to: `/jobs/${id}` }, { label: "Dry-run preview" }]}
        title={
          <span className="flex items-center gap-2">
            Dry-run preview {job && <ModeBadge mode={job.mode} />}
          </span>
        }
        subtitle={run && !scanning ? `Scanned ${fmtRelative(run.startedAt)} in ${fmtDuration(run.durationSec)} · nothing has been copied` : "Lists exactly what would change, without copying"}
        actions={
          <>
            {scanning ? (
              <Button icon={<Square size={13} />} onClick={() => api.cancelRun(p!.runId)}>
                Stop scan
              </Button>
            ) : (
              <Button icon={<RotateCw size={14} />} onClick={startPreview} disabled={!!p}>
                {run ? "Re-scan" : "Run preview"}
              </Button>
            )}
            <Button variant="primary" icon={<Play size={14} />} disabled={!run || !!p} onClick={() => (deletes ? setConfirming(true) : execute())}>
              Execute sync
            </Button>
          </>
        }
      />
      <div className="p-7 space-y-5">
        {scanning && (
          <Card className="border-[color-mix(in_srgb,var(--s-run)_40%,transparent)]">
            <div className="flex items-center gap-3">
              <Loader2 size={18} className="animate-spin text-run" />
              <div className="flex-1 min-w-0">
                <div className="flex justify-between text-[13px] num">
                  <span className="font-medium">Comparing source and destination…</span>
                  <span className="text-fg-2">
                    {fmtCount(p!.filesDone)} changes · {fmtBytes(p!.bytesDone)} · {fmtDuration(p!.elapsedSec)}
                  </span>
                </div>
                <div className="mt-2">
                  <ProgressBar value={100} active color="var(--s-run)" height={5} />
                </div>
                <div className="mt-2 font-mono text-[11.5px] text-fg-3 truncate">{p!.currentFile || "…"}</div>
              </div>
            </div>
            <div className="mt-4 grid grid-cols-5 gap-3">
              {CHART_CLASSES.map((c) => (
                <div key={c} className="rounded-md bg-surface-2 border border-line px-3 py-2">
                  <div className="flex items-center gap-1.5 text-[11px] text-fg-3">
                    <span className="h-2 w-2 rounded-full" style={{ background: CLASS_META[c].color }} />
                    {CLASS_META[c].label}
                  </div>
                  <div className="num text-[16px] font-semibold">{fmtCount(p!.counts[c])}</div>
                </div>
              ))}
            </div>
          </Card>
        )}

        {!run && !scanning && (
          <div className="card">
            <Empty icon={<Eye size={36} />} title="No preview yet">
              The preview runs robocopy in list-only mode (/L) with this job's exact options and filters.
              <div className="mt-4">
                <Button variant="primary" icon={<Eye size={14} />} onClick={startPreview}>
                  Run preview
                </Button>
              </div>
            </Empty>
          </div>
        )}

        {run && !scanning && (
          <>
            {stale && (
              <div className="flex items-center gap-2 text-[12.5px] rounded-md border border-line bg-surface-2 px-3 py-2">
                <AlertTriangle size={14} className="text-warn" /> Job settings changed after this preview ({fmtDateTime(run.startedAt)}). Re-scan for an accurate delta.
              </div>
            )}
            {run.error && <ErrorBanner text={run.error} />}
            <DeltaKpis run={run} />
            <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)] gap-5">
              <BreakdownCard run={run} picked={picked} onPick={(c) => setPicked((s) => (s.includes(c) ? s.filter((x) => x !== c) : [...s, c]))} />
              <FoldersCard run={run} />
            </div>
            <Card title="Totals" actions={<ExitFlags run={run} />}>
              <TotalsTable run={run} />
            </Card>
            <Card title="Actions">
              <ActionList
                runId={run.id}
                byClass={run.byClass}
                classes={run.mode === "mirror" ? ["new", "newer", "changed", "older", "extra", "extraDir", "newDir"] : ["new", "newer", "changed", "older", "newDir"]}
                selected={picked}
                onSelect={setPicked}
              />
            </Card>
          </>
        )}
      </div>

      {confirming && run && (
        <div className="fixed inset-0 z-50 grid place-items-center bg-black/45 backdrop-blur-[2px] animate-in" onClick={() => setConfirming(false)}>
          <div className="card w-[460px] p-5" onClick={(e) => e.stopPropagation()}>
            <div className="flex items-center gap-2 text-[15px] font-semibold">
              <AlertTriangle size={18} className="text-[var(--c-extra)]" /> Mirror will delete files
            </div>
            <p className="mt-2 text-[13px] text-fg-2">
              This run will copy <b className="text-fg">{fmtBytes(run.bytes.copied)}</b> ({fmtCount(run.files.copied)} files) and <b className="text-fg">delete {fmtCount(run.byClass.extra.files)} files</b> ({fmtBytes(run.byClass.extra.bytes)}) and {fmtCount(run.byClass.extraDir.files)} folders that exist only in the destination:
            </p>
            <div className="mt-2 font-mono text-[12px] text-fg-2 truncate">{job?.destination}</div>
            <div className="mt-5 flex justify-end gap-2">
              <Button onClick={() => setConfirming(false)}>Cancel</Button>
              <Button variant="danger" icon={<Play size={14} />} onClick={() => (setConfirming(false), execute())}>
                Mirror and delete extras
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
