import { useEffect, useMemo, useState } from "react";
import { History as HistoryIcon } from "lucide-react";
import { api } from "../api";
import { useApp } from "../store/app";
import { PageHeader } from "../components/PageHeader";
import { Card, Empty, Segmented } from "../components/ui";
import { RunTable } from "../components/RunTable";
import type { RunSummary } from "../lib/types";

type F = "all" | "execute" | "preview" | "problems";

export default function HistoryPage() {
  const lastFinished = useApp((s) => s.lastFinished);
  const [runs, setRuns] = useState<RunSummary[]>([]);
  const [f, setF] = useState<F>("execute");
  useEffect(() => {
    api.listRuns(null, 1000).then(setRuns);
  }, [lastFinished]);
  const shown = useMemo(
    () => runs.filter((r) => (f === "all" ? true : f === "problems" ? r.status === "failed" || r.status === "warning" : r.kind === f)),
    [runs, f],
  );
  return (
    <div>
      <PageHeader title="History" subtitle={`${runs.length} runs recorded`} actions={<Segmented<F> value={f} onChange={setF} options={[{ value: "execute", label: "Syncs" }, { value: "preview", label: "Previews" }, { value: "problems", label: "Problems" }, { value: "all", label: "All" }]} />} />
      <div className="p-7">
        <Card pad={false}>
          {shown.length ? (
            <RunTable runs={shown} showJob />
          ) : (
            <Empty icon={<HistoryIcon size={32} />} title="Nothing here yet" />
          )}
        </Card>
      </div>
    </div>
  );
}
