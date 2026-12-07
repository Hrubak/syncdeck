import type { Schedule } from "./types";

/** Next run time for a schedule, from `from` (or last run). Mirrors scheduler.rs. */
export function nextRun(s: Schedule, lastRunAt: string | null | undefined, from = new Date()): Date | null {
  if (!s.enabled || s.kind === "none") return null;
  if (s.kind === "interval") {
    const mins = Math.max(1, s.intervalMinutes);
    if (!lastRunAt) return new Date(from.getTime() + 60_000);
    let t = new Date(lastRunAt).getTime() + mins * 60_000;
    if (t < from.getTime()) t = from.getTime() + 60_000;
    return new Date(t);
  }
  const [hh, mm] = s.dailyTime.split(":").map((x) => parseInt(x, 10));
  for (let add = 0; add < 8; add++) {
    const d = new Date(from);
    d.setDate(d.getDate() + add);
    d.setHours(hh || 0, mm || 0, 0, 0);
    if (d.getTime() <= from.getTime()) continue;
    if (s.days.length && !s.days.includes(d.getDay())) continue;
    return d;
  }
  return null;
}

export function describeSchedule(s: Schedule): string {
  if (!s.enabled || s.kind === "none") return "Manual";
  if (s.kind === "interval") {
    const m = s.intervalMinutes;
    return m % 60 === 0 ? `Every ${m / 60}h` : `Every ${m}m`;
  }
  const days = s.days.length === 0 || s.days.length === 7 ? "Daily" : s.days.map((d) => "SMTWTFS"[d]).join(" ");
  return `${days} at ${s.dailyTime}`;
}
