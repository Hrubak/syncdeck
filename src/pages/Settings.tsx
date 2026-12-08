import { useEffect, useState } from "react";
import { api } from "../api";
import { useApp } from "../store/app";
import { PageHeader } from "../components/PageHeader";
import { SmbCredentials } from "../components/SmbCredentials";
import { Card, Toggle } from "../components/ui";
import type { AppSettings } from "../lib/types";

export default function SettingsPage() {
  const schedulesPaused = useApp((s) => s.schedulesPaused);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.getSettings().then(setSettings, (e) => setError(String(e)));
  }, []);

  const update = async (next: AppSettings) => {
    setSettings(next);
    try {
      setSettings(await api.saveSettings(next));
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <div>
      <PageHeader title="Settings" subtitle="Applies to the whole app" />
      <div className="p-7 max-w-[720px] space-y-5">
        <Card title="Background">
          {settings && (
            <Toggle
              checked={settings.runInBackground}
              onChange={(v) => update({ ...settings, runInBackground: v })}
              label="Run in background when window is closed"
              hint="Closing the window keeps Syncdeck in the tray so scheduled jobs still run. Use Exit in the tray menu to quit. When off, closing the window exits Syncdeck."
            />
          )}
          <Toggle
            checked={schedulesPaused}
            onChange={(v) => api.setSchedulesPaused(v)}
            label="Pause schedules"
            hint="No scheduled job starts while paused. Manual runs still work. Resets when Syncdeck restarts. Also in the tray menu."
          />
          {error && <div className="text-[12px] text-crit mt-2">{error}</div>}
        </Card>
        <SmbCredentials />
      </div>
    </div>
  );
}
