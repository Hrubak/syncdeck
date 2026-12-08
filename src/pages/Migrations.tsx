import { useEffect, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { ArrowRightLeft, Plus } from "lucide-react";
import { api } from "../api";
import { useApp } from "../store/app";
import { PageHeader } from "../components/PageHeader";
import { Button, Card, Empty, PathText } from "../components/ui";
import { PrereqCard } from "../components/PrereqCard";
import { checklist } from "../lib/migration";
import type { Migration } from "../lib/types";

export default function MigrationsPage() {
  const nav = useNavigate();
  const jobs = useApp((s) => s.jobs);
  const live = useApp((s) => s.live);
  const [list, setList] = useState<Migration[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.listMigrations().then(setList, (e) => setError(String(e)));
  }, []);

  return (
    <div>
      <PageHeader
        title="Migrations"
        subtitle="DFS file server moves: pre-seed the new server, then cut over"
        actions={
          <Button variant="primary" icon={<Plus size={14} />} onClick={() => nav("/migrations/new")}>
            New migration
          </Button>
        }
      />
      <div className="p-7 max-w-[960px] space-y-5">
        {error && <div className="text-[12px] text-crit">{error}</div>}
        <Card pad={false}>
          {list && list.length === 0 && (
            <Empty icon={<ArrowRightLeft size={28} />} title="No migrations yet">
              A migration links a share on the old file server to a folder on this server, creates the DFSR pre-seed job and tracks the cutover.
            </Empty>
          )}
          {list && list.length > 0 && (
            <ul className="divide-y divide-line">
              {list.map((m) => {
                const job = jobs.find((j) => j.id === m.seedJobId);
                const running = Object.values(live).some((p) => p.jobId === m.seedJobId);
                const c = checklist(m, job, running);
                const done = c.steps.filter((s) => s.state === "done").length;
                return (
                  <li key={m.id}>
                    <Link to={`/migrations/${m.id}`} className="flex items-center gap-4 px-4 py-3 hover:bg-surface-2">
                      <div className="min-w-0 flex-1">
                        <div className="text-[13.5px] font-medium truncate">{m.name}</div>
                        <div className="flex items-center gap-2 text-fg-2 mt-0.5 min-w-0">
                          <PathText path={m.sourceShare} />
                          <span className="text-fg-3">→</span>
                          <PathText path={m.targetPath} />
                        </div>
                      </div>
                      <div className="text-[12px] text-fg-2 num shrink-0">{c.safeToRemoveOld ? <span className="text-good-text font-medium">Safe to remove old server</span> : `${done} / ${c.steps.length} steps`}</div>
                    </Link>
                  </li>
                );
              })}
            </ul>
          )}
        </Card>
        <PrereqCard />
      </div>
    </div>
  );
}
