import { useNavigate } from "react-router-dom";
import { StatusBadge } from "./ui";
import { fmtBytes, fmtCount, fmtDateTime, fmtDuration, fmtSpeed } from "../lib/format";
import type { RunSummary } from "../lib/types";

export function RunTable({ runs, showJob }: { runs: RunSummary[]; showJob?: boolean }) {
  const nav = useNavigate();
  return (
    <table className="w-full text-[12.5px] num">
      <thead>
        <tr className="text-[11px] text-fg-3 uppercase tracking-wide">
          <th className="text-left font-medium py-2 pl-4">Started</th>
          {showJob && <th className="text-left font-medium">Job</th>}
          <th className="text-left font-medium">Type</th>
          <th className="text-left font-medium">Status</th>
          <th className="text-right font-medium">Duration</th>
          <th className="text-right font-medium">Data</th>
          <th className="text-right font-medium">Files</th>
          <th className="text-right font-medium">Extras</th>
          <th className="text-right font-medium">Failed</th>
          <th className="text-right font-medium pr-4">Avg speed</th>
        </tr>
      </thead>
      <tbody>
        {runs.map((r) => (
          <tr key={r.id} onClick={() => nav(`/runs/${r.id}`)} className="border-t border-line cursor-pointer hover:bg-surface-2 transition-colors">
            <td className="py-2 pl-4">{fmtDateTime(r.startedAt)}</td>
            {showJob && <td className="truncate max-w-[220px]">{r.jobName}</td>}
            <td className="text-fg-2">{r.kind === "preview" ? "Preview" : "Sync"}</td>
            <td>
              <StatusBadge status={r.status} />
            </td>
            <td className="text-right">{fmtDuration(r.durationSec)}</td>
            <td className="text-right">{fmtBytes(r.bytes.copied)}</td>
            <td className="text-right">{fmtCount(r.files.copied)}</td>
            <td className="text-right text-fg-2">{fmtCount(r.byClass.extra.files)}</td>
            <td className={`text-right ${r.files.failed ? "text-crit font-semibold" : "text-fg-3"}`}>{fmtCount(r.files.failed)}</td>
            <td className="text-right pr-4 text-fg-2">{r.kind === "execute" ? fmtSpeed(r.avgBps) : "—"}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
