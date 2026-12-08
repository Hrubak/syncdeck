import { ShieldCheck } from "lucide-react";
import { Card, ProgressBar } from "./ui";
import { fmtBytes, fmtCount, fmtDuration, fmtSpeed, pct } from "../lib/format";
import type { VerifySummary } from "../lib/types";

/** Post-copy verification: live progress while hashing, verified / mismatch / skipped after. */
export function VerifyCard({ v, live }: { v: VerifySummary; live?: boolean }) {
  const checked = v.filesVerified + v.filesMismatched + v.filesSkipped;
  const done = pct(v.bytesDone, v.bytesTotal);
  const rate = v.durationSec > 0 ? v.bytesDone / v.durationSec : 0;
  const ok = !live && v.filesMismatched === 0;
  return (
    <Card
      title={
        <span className="flex items-center gap-1.5">
          <ShieldCheck size={14} className={v.filesMismatched ? "text-crit" : ok ? "text-good" : "text-fg-2"} />
          {live ? "Verifying copied files…" : "Verification"}
        </span>
      }
      actions={<span className="font-mono text-[11.5px] text-fg-3">{v.algorithm}</span>}
    >
      {live && (
        <div className="mb-4">
          <div className="flex items-end justify-between gap-6">
            <div className="num text-[44px] leading-[48px] font-semibold tracking-tight">
              {done.toFixed(1)}
              <span className="text-[24px] text-fg-3">%</span>
            </div>
            <div className="text-right num text-[12px] text-fg-2 pb-1">
              {fmtBytes(v.bytesDone)} / {fmtBytes(v.bytesTotal)} hashed · {fmtSpeed(rate)}
              <div className="text-fg-3">
                {fmtCount(checked)} of {fmtCount(v.filesTotal)} files
              </div>
            </div>
          </div>
          <div className="mt-3">
            <ProgressBar value={done} active color="var(--s-run)" height={10} />
          </div>
        </div>
      )}
      <div className="grid grid-cols-4 gap-4 num">
        <VStat label="Verified" value={fmtCount(v.filesVerified)} color={v.filesVerified ? "var(--s-good)" : undefined} sub="hashes match" />
        <VStat label="Mismatch" value={fmtCount(v.filesMismatched)} color={v.filesMismatched ? "var(--s-crit)" : undefined} sub={v.filesMismatched ? "listed under Mismatch" : "none"} />
        <VStat label="Skipped" value={fmtCount(v.filesSkipped)} color={v.filesSkipped ? "var(--s-warn)" : undefined} sub={v.filesSkipped ? "not compared; see docs" : "none"} />
        <VStat label="Hashed" value={fmtBytes(v.bytesDone)} sub={`${fmtCount(v.filesTotal)} files · ${fmtDuration(v.durationSec)}`} />
      </div>
    </Card>
  );
}

function VStat({ label, value, sub, color }: { label: string; value: string; sub: string; color?: string }) {
  return (
    <div className="relative pl-3">
      <span className="absolute left-0 top-1 bottom-1 w-[3px] rounded-r" style={{ background: color ?? "var(--line)" }} />
      <div className="text-[11.5px] font-medium text-fg-2">{label}</div>
      <div className="text-[20px] leading-7 font-semibold tracking-tight" style={color ? { color } : undefined}>
        {value}
      </div>
      <div className="text-[11.5px] text-fg-3">{sub}</div>
    </div>
  );
}
