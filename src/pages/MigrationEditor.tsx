import { useEffect, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { api } from "../api";
import { PageHeader } from "../components/PageHeader";
import { Button, Card, Field, inputCls } from "../components/ui";
import type { MigrationDraft } from "../lib/types";

const empty = (): MigrationDraft => ({
  name: "",
  sourceShare: "",
  targetPath: "",
  namespacePath: "",
  seedJobId: null,
  checklist: { dfsrHealthyOverride: null, shareCreatedOverride: null, namespaceOnNewTargetOverride: null, oldTargetRemovedOverride: null, noOldDriveMapsOverride: null, noOldGpoPathsOverride: null },
});

export default function MigrationEditor() {
  const { id } = useParams();
  const nav = useNavigate();
  const [d, setD] = useState<MigrationDraft | null>(id ? null : empty());
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (id) api.getMigration(id).then((m) => setD({ ...m, namespacePath: m.namespacePath ?? "" }), (e) => setError(String(e)));
  }, [id]);

  const save = async () => {
    if (!d) return;
    setSaving(true);
    setError(null);
    try {
      const m = await api.saveMigration(d);
      nav(`/migrations/${m.id}`);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const set = (patch: Partial<MigrationDraft>) => setD((x) => (x ? { ...x, ...patch } : x));

  return (
    <div>
      <PageHeader title={id ? "Edit migration" : "New migration"} crumbs={[{ label: "Migrations", to: "/migrations" }, { label: id ? "Edit" : "New" }]} />
      {d && (
        <div className="p-7 max-w-[720px] space-y-5">
          <Card title="Migration">
            <div className="space-y-4">
              <Field label="Name">
                <input className={inputCls} value={d.name} onChange={(e) => set({ name: e.target.value })} placeholder="Projects (FS01 → FS02)" />
              </Field>
              <Field label="Source share (old server)" hint="UNC path of the share on the old file server. For another domain or a workgroup, add a saved network credential in Settings.">
                <input className={`${inputCls} font-mono`} value={d.sourceShare} onChange={(e) => set({ sourceShare: e.target.value })} placeholder="\\fs01\Projects" />
              </Field>
              <Field label="Target folder (this server)" hint="The folder that becomes the replicated folder on the new server.">
                <input className={`${inputCls} font-mono`} value={d.targetPath} onChange={(e) => set({ targetPath: e.target.value })} placeholder="D:\Shares\Projects" />
              </Field>
              <Field label="DFS namespace folder (optional)" hint="Read by the namespace check. Syncdeck changes its targets only when you confirm a change in Switch the namespace.">
                <input className={`${inputCls} font-mono`} value={d.namespacePath ?? ""} onChange={(e) => set({ namespacePath: e.target.value })} placeholder="\\corp.local\files\Projects" />
              </Field>
            </div>
          </Card>
          {error && <div className="text-[12px] text-crit">{error}</div>}
          <div className="flex gap-2">
            <Button variant="primary" onClick={save} disabled={saving}>
              {id ? "Save" : "Create migration"}
            </Button>
            <Button variant="ghost" onClick={() => nav(id ? `/migrations/${id}` : "/migrations")}>
              Cancel
            </Button>
          </div>
        </div>
      )}
      {!d && error && <div className="p-7 text-[12px] text-crit">{error}</div>}
    </div>
  );
}
