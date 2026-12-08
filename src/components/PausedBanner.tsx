import { PauseCircle } from "lucide-react";
import { api } from "../api";
import { useApp } from "../store/app";
import { Button } from "./ui";

/** Shown while schedules are paused (tray menu or Settings). */
export function PausedBanner() {
  const paused = useApp((s) => s.schedulesPaused);
  if (!paused) return null;
  return (
    <div role="status" className="shrink-0 flex items-center gap-2.5 px-7 py-2 border-b border-line text-[12.5px] bg-[color-mix(in_srgb,var(--s-warn)_14%,transparent)] text-warn-text">
      <PauseCircle size={15} className="shrink-0" />
      <span className="flex-1 min-w-0">Schedules are paused. Scheduled jobs won't start until you resume or restart Syncdeck. Manual runs still work.</span>
      <Button size="sm" onClick={() => api.setSchedulesPaused(false)}>
        Resume
      </Button>
    </div>
  );
}
