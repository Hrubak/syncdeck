import { Area, AreaChart, Bar, BarChart, CartesianGrid, Cell, Pie, PieChart, ReferenceLine, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import type { ReactNode } from "react";
import { CLASS_META, CHART_CLASSES } from "../lib/classes";
import { fmtBytes, fmtClock, fmtCount, fmtDateTime, fmtDuration, fmtSpeed } from "../lib/format";
import type { ActionClass, ClassStats, RunSummary, SpeedSample } from "../lib/types";

const axisTick = { fill: "var(--text-3)", fontSize: 11 };

function TipBox({ children }: { children: ReactNode }) {
  return <div className="rounded-md border border-line-strong bg-surface px-2.5 py-1.5 text-[12px] shadow-lg num">{children}</div>;
}

/* ---------------- Speed over time ---------------- */

export function SpeedChart({ samples, height = 190, avg, live }: { samples: SpeedSample[]; height?: number; avg?: number; live?: boolean }) {
  const data = samples.length ? samples : [{ t: 0, bps: 0, bytes: 0 }];
  const maxT = data[data.length - 1].t;
  return (
    <ResponsiveContainer width="100%" height={height}>
      <AreaChart data={data} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
        <defs>
          <linearGradient id="spd" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="var(--c-new)" stopOpacity={0.35} />
            <stop offset="100%" stopColor="var(--c-new)" stopOpacity={0.02} />
          </linearGradient>
        </defs>
        <CartesianGrid stroke="var(--grid)" vertical={false} />
        <XAxis dataKey="t" type="number" domain={[0, Math.max(live ? 10 : 1, maxT)]} tick={axisTick} tickLine={false} axisLine={false} tickFormatter={(v) => fmtClock(v)} minTickGap={40} />
        <YAxis tick={axisTick} tickLine={false} axisLine={false} width={64} tickFormatter={(v) => fmtSpeed(v)} />
        {avg ? <ReferenceLine y={avg} stroke="var(--text-3)" strokeDasharray="4 4" label={{ value: `avg ${fmtSpeed(avg)}`, position: "insideTopRight", fill: "var(--text-2)", fontSize: 11 }} /> : null}
        <Tooltip
          cursor={{ stroke: "var(--text-3)", strokeWidth: 1 }}
          content={({ active, payload }) =>
            active && payload?.length ? (
              <TipBox>
                <div className="text-fg-3">{fmtClock((payload[0].payload as SpeedSample).t)}</div>
                <div>
                  <b>{fmtSpeed((payload[0].payload as SpeedSample).bps)}</b>
                </div>
              </TipBox>
            ) : null
          }
        />
        <Area type="monotone" dataKey="bps" stroke="var(--c-new)" strokeWidth={2} fill="url(#spd)" isAnimationActive={false} dot={false} activeDot={{ r: 4, strokeWidth: 2, stroke: "var(--surface)" }} />
      </AreaChart>
    </ResponsiveContainer>
  );
}

/* ---------------- Cumulative bytes ---------------- */

export function BytesChart({ samples, total, height = 190, live }: { samples: SpeedSample[]; total: number; height?: number; live?: boolean }) {
  // Cumulative bytes start from the origin.
  const data = samples.length && samples[0].t > 0 ? [{ t: 0, bps: 0, bytes: 0 }, ...samples] : samples.length ? samples : [{ t: 0, bps: 0, bytes: 0 }];
  const maxT = data[data.length - 1].t;
  return (
    <ResponsiveContainer width="100%" height={height}>
      <AreaChart data={data} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
        <defs>
          <linearGradient id="cum" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="var(--c-newer)" stopOpacity={0.3} />
            <stop offset="100%" stopColor="var(--c-newer)" stopOpacity={0.02} />
          </linearGradient>
        </defs>
        <CartesianGrid stroke="var(--grid)" vertical={false} />
        <XAxis dataKey="t" type="number" domain={[0, Math.max(live ? 10 : 1, maxT)]} tick={axisTick} tickLine={false} axisLine={false} tickFormatter={(v) => fmtClock(v)} minTickGap={40} />
        <YAxis tick={axisTick} tickLine={false} axisLine={false} width={64} domain={[0, Math.max(total * 1.08, 1)]} tickFormatter={(v) => fmtBytes(v, 0)} />
        {total > 0 && <ReferenceLine y={total} stroke="var(--text-3)" strokeDasharray="4 4" label={{ value: `planned ${fmtBytes(total)}`, position: "insideBottomRight", fill: "var(--text-2)", fontSize: 11 }} />}
        <Tooltip
          cursor={{ stroke: "var(--text-3)", strokeWidth: 1 }}
          content={({ active, payload }) =>
            active && payload?.length ? (
              <TipBox>
                <div className="text-fg-3">{fmtClock((payload[0].payload as SpeedSample).t)}</div>
                <div>
                  <b>{fmtBytes((payload[0].payload as SpeedSample).bytes)}</b> transferred
                </div>
              </TipBox>
            ) : null
          }
        />
        <Area type="monotone" dataKey="bytes" stroke="var(--c-newer)" strokeWidth={2} fill="url(#cum)" isAnimationActive={false} dot={false} activeDot={{ r: 4, strokeWidth: 2, stroke: "var(--surface)" }} />
      </AreaChart>
    </ResponsiveContainer>
  );
}

/* ---------------- Class breakdown ---------------- */

export function classRows(byClass: ClassStats, classes: ActionClass[] = CHART_CLASSES) {
  return classes.map((c) => ({ cls: c, label: CLASS_META[c].label, color: CLASS_META[c].color, files: byClass[c].files, bytes: byClass[c].bytes }));
}

export function ClassDonut({ byClass, metric = "bytes", size = 180, classes = CHART_CLASSES }: { byClass: ClassStats; metric?: "bytes" | "files"; size?: number; classes?: ActionClass[] }) {
  const rows = classRows(byClass, classes).filter((r) => r[metric] > 0);
  const total = rows.reduce((a, r) => a + r[metric], 0);
  return (
    <div className="relative" style={{ width: size, height: size }}>
      <ResponsiveContainer width="100%" height="100%">
        <PieChart>
          <Pie data={rows.length ? rows : [{ label: "none", [metric]: 1, color: "var(--surface-3)" }]} dataKey={metric} nameKey="label" innerRadius="68%" outerRadius="100%" paddingAngle={rows.length > 1 ? 1.5 : 0} stroke="var(--surface)" strokeWidth={2} isAnimationActive animationDuration={500}>
            {(rows.length ? rows : [{ color: "var(--surface-3)" }]).map((r, i) => (
              <Cell key={i} fill={r.color} />
            ))}
          </Pie>
          {rows.length > 0 && (
            <Tooltip
              content={({ active, payload }) =>
                active && payload?.length ? (
                  <TipBox>
                    <div className="font-semibold">{(payload[0].payload as { label: string }).label}</div>
                    <div>{metric === "bytes" ? fmtBytes(payload[0].value as number) : `${fmtCount(payload[0].value as number)} files`}</div>
                    <div className="text-fg-3">{(((payload[0].value as number) / total) * 100).toFixed(1)}%</div>
                  </TipBox>
                ) : null
              }
            />
          )}
        </PieChart>
      </ResponsiveContainer>
      <div className="absolute inset-0 flex flex-col items-center justify-center pointer-events-none">
        <div className="num text-[18px] font-semibold">{metric === "bytes" ? fmtBytes(total) : fmtCount(total)}</div>
        <div className="text-[11px] text-fg-3">{metric === "bytes" ? "total delta" : "files"}</div>
      </div>
    </div>
  );
}

/** Legend + table in one: identity never by color alone; doubles as the table view. */
export function ClassLegendTable({ byClass, classes = CHART_CLASSES, onPick, active }: { byClass: ClassStats; classes?: ActionClass[]; onPick?: (c: ActionClass) => void; active?: ActionClass[] }) {
  const rows = classRows(byClass, classes);
  const totalBytes = rows.reduce((a, r) => a + r.bytes, 0) || 1;
  return (
    <table className="w-full text-[12.5px] num">
      <thead>
        <tr className="text-fg-3 text-[11px]">
          <th className="text-left font-medium pb-1.5">Class</th>
          <th className="text-right font-medium pb-1.5">Files</th>
          <th className="text-right font-medium pb-1.5">Size</th>
          <th className="text-right font-medium pb-1.5 w-14">Share</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((r) => (
          <tr
            key={r.cls}
            onClick={() => onPick?.(r.cls)}
            className={`border-t border-line ${onPick ? "cursor-pointer hover:bg-surface-2" : ""} ${active && active.length && !active.includes(r.cls) ? "opacity-45" : ""}`}
          >
            <td className="py-1.5">
              <span className="inline-flex items-center gap-2">
                <span className="h-2.5 w-2.5 rounded-sm" style={{ background: r.color }} />
                {r.label}
              </span>
            </td>
            <td className="text-right">{fmtCount(r.files)}</td>
            <td className="text-right">{fmtBytes(r.bytes)}</td>
            <td className="text-right text-fg-3">{((r.bytes / totalBytes) * 100).toFixed(1)}%</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** Single stacked horizontal bar of bytes by class, with 2px surface gaps. */
export function ClassStackBar({ byClass, classes = CHART_CLASSES, height = 14 }: { byClass: ClassStats; classes?: ActionClass[]; height?: number }) {
  const rows = classRows(byClass, classes).filter((r) => r.bytes > 0);
  const total = rows.reduce((a, r) => a + r.bytes, 0);
  if (!total) return <div className="rounded bg-surface-3" style={{ height }} />;
  return (
    <div className="flex w-full gap-[2px] overflow-hidden rounded" style={{ height }}>
      {rows.map((r) => (
        <div
          key={r.cls}
          className="h-full transition-all duration-500 first:rounded-l last:rounded-r"
          title={`${r.label}: ${fmtBytes(r.bytes)} · ${fmtCount(r.files)} files`}
          style={{ width: `${(r.bytes / total) * 100}%`, minWidth: 3, background: r.color }}
        />
      ))}
    </div>
  );
}

/* ---------------- Top folders ---------------- */

export function TopFoldersChart({ rows, height = 220 }: { rows: { folder: string; bytes: number; files: number }[]; height?: number }) {
  return (
    <ResponsiveContainer width="100%" height={height}>
      <BarChart data={rows} layout="vertical" margin={{ top: 0, right: 12, left: 0, bottom: 0 }} barCategoryGap={4}>
        <CartesianGrid stroke="var(--grid)" horizontal={false} />
        <XAxis type="number" tick={axisTick} tickLine={false} axisLine={false} tickFormatter={(v) => fmtBytes(v, 0)} />
        <YAxis type="category" dataKey="folder" tick={{ ...axisTick, fill: "var(--text-2)" }} tickLine={false} axisLine={false} width={170} tickFormatter={(v: string) => (v.length > 26 ? "…" + v.slice(-25) : v)} />
        <Tooltip
          cursor={{ fill: "var(--surface-3)" }}
          content={({ active, payload }) =>
            active && payload?.length ? (
              <TipBox>
                <div className="font-semibold">{(payload[0].payload as { folder: string }).folder}</div>
                <div>{fmtBytes(payload[0].value as number)}</div>
                <div className="text-fg-3">{fmtCount((payload[0].payload as { files: number }).files)} files</div>
              </TipBox>
            ) : null
          }
        />
        <Bar dataKey="bytes" fill="var(--c-new)" radius={[0, 4, 4, 0]} isAnimationActive animationDuration={500} />
      </BarChart>
    </ResponsiveContainer>
  );
}

/* ---------------- Run history ---------------- */

const statusColor = (s: RunSummary["status"]) =>
  s === "success" ? "var(--s-good)" : s === "warning" ? "var(--s-warn)" : s === "failed" ? "var(--s-crit)" : s === "running" ? "var(--s-run)" : "var(--text-3)";

export function RunHistoryChart({ runs, height = 160, onPick }: { runs: RunSummary[]; height?: number; onPick?: (r: RunSummary) => void }) {
  const data = [...runs].filter((r) => r.kind === "execute").reverse();
  return (
    <ResponsiveContainer width="100%" height={height}>
      <BarChart data={data} margin={{ top: 8, right: 8, left: 0, bottom: 0 }} barCategoryGap="22%">
        <CartesianGrid stroke="var(--grid)" vertical={false} />
        <XAxis dataKey="startedAt" tick={axisTick} tickLine={false} axisLine={false} tickFormatter={(v) => new Date(v).toLocaleDateString(undefined, { month: "short", day: "numeric" })} minTickGap={24} />
        <YAxis tick={axisTick} tickLine={false} axisLine={false} width={64} tickFormatter={(v) => fmtBytes(v, 0)} />
        <Tooltip
          cursor={{ fill: "var(--surface-3)" }}
          content={({ active, payload }) => {
            if (!active || !payload?.length) return null;
            const r = payload[0].payload as RunSummary;
            return (
              <TipBox>
                <div className="font-semibold">{fmtDateTime(r.startedAt)}</div>
                <div>{fmtBytes(r.bytes.copied)} copied · {fmtDuration(r.durationSec)}</div>
                <div className="text-fg-3">
                  {r.status} · {fmtCount(r.files.copied)} files{r.files.failed ? ` · ${fmtCount(r.files.failed)} failed` : ""}
                </div>
              </TipBox>
            );
          }}
        />
        <Bar dataKey="bytes.copied" maxBarSize={56} radius={[4, 4, 0, 0]} onClick={(d) => onPick?.(d as unknown as RunSummary)} className={onPick ? "cursor-pointer" : ""} isAnimationActive animationDuration={400}>
          {data.map((r) => (
            <Cell key={r.id} fill={statusColor(r.status)} />
          ))}
        </Bar>
      </BarChart>
    </ResponsiveContainer>
  );
}

/** Tiny per-run bars for dashboard cards. */
export function RunSpark({ runs }: { runs: RunSummary[] }) {
  const data = [...runs].filter((r) => r.kind === "execute").slice(0, 14).reverse();
  const max = Math.sqrt(Math.max(1, ...data.map((r) => r.bytes.copied)));
  return (
    <div className="flex items-end gap-[2px] h-7" aria-label="Recent runs">
      {data.map((r) => (
        <div
          key={r.id}
          title={`${fmtDateTime(r.startedAt)} · ${r.status} · ${fmtBytes(r.bytes.copied)}`}
          className="w-[6px] rounded-t-[2px] transition-all"
          style={{ height: `${Math.max(12, (Math.sqrt(r.bytes.copied) / max) * 100)}%`, background: statusColor(r.status), opacity: 0.85 }}
        />
      ))}
    </div>
  );
}

export { statusColor };
