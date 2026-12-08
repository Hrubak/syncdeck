import { useEffect, useState } from "react";
import { CheckCircle2, Copy, RefreshCw, XCircle } from "lucide-react";
import { api } from "../api";
import { Button, Card } from "./ui";
import type { PrereqReport } from "../lib/types";

/** RSAT modules the migration tools need (DFSR, DFSN, GroupPolicy). Read-only; never installs. */
export function PrereqCard() {
  const [report, setReport] = useState<PrereqReport | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const check = async () => {
    setBusy(true);
    setError(null);
    try {
      setReport(await api.migrationPrereqs());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    check();
  }, []);

  const copy = async (text: string) => {
    await navigator.clipboard.writeText(text);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };

  return (
    <Card
      title="Prerequisites on this server"
      actions={
        <Button size="sm" variant="ghost" icon={<RefreshCw size={13} className={busy ? "animate-spin" : undefined} />} onClick={check} disabled={busy}>
          Check again
        </Button>
      }
    >
      <p className="text-[12.5px] text-fg-2 mb-3">Later migration steps read DFS Replication, DFS Namespaces and Group Policy through their PowerShell modules (RSAT). Syncdeck only checks; it never installs anything.</p>
      {busy && !report && <div className="text-[12.5px] text-fg-2">Checking modules…</div>}
      {error && <div className="text-[12px] text-crit">{error}</div>}
      {report && (
        <>
          <ul className="space-y-1.5">
            {report.modules.map((m) => (
              <li key={m.name} className="flex items-center gap-2 text-[13px]">
                {m.installed ? <CheckCircle2 size={15} className="text-good-text" /> : <XCircle size={15} className="text-crit" />}
                <span className="font-mono">{m.name}</span>
                <span className="text-fg-3 text-[12px]">{m.installed ? `installed${m.version ? ` · ${m.version}` : ""}` : "missing"}</span>
              </li>
            ))}
          </ul>
          <div className="text-[11.5px] text-fg-3 mt-2">{report.osCaption ?? (report.isServer ? "Windows Server" : "Windows client")}</div>
          {report.installCommand && (
            <div className="mt-3">
              <div className="text-[12px] text-fg-2 mb-1">Run in an elevated PowerShell on this {report.isServer ? "server" : "machine"}:</div>
              <div className="flex items-start gap-2">
                <code className="flex-1 font-mono text-[12px] bg-surface-3 rounded-md px-2.5 py-2 selectable break-all">{report.installCommand}</code>
                <Button size="sm" icon={<Copy size={13} />} onClick={() => copy(report.installCommand!)}>
                  {copied ? "Copied" : "Copy"}
                </Button>
              </div>
            </div>
          )}
        </>
      )}
    </Card>
  );
}
