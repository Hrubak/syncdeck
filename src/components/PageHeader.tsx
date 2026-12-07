import type { ReactNode } from "react";
import { Link } from "react-router-dom";
import { ChevronRight } from "lucide-react";

export function PageHeader({ title, subtitle, crumbs, actions }: { title: ReactNode; subtitle?: ReactNode; crumbs?: { label: string; to?: string }[]; actions?: ReactNode }) {
  return (
    <div className="sticky top-0 z-10 bg-[color-mix(in_srgb,var(--bg)_88%,transparent)] backdrop-blur border-b border-line">
      <div className="px-7 py-3.5 flex items-center justify-between gap-6 min-h-14">
        <div className="min-w-0">
          {crumbs && (
            <div className="flex items-center gap-1 text-[11.5px] text-fg-3 mb-0.5">
              {crumbs.map((c, i) => (
                <span key={i} className="flex items-center gap-1">
                  {c.to ? (
                    <Link to={c.to} className="hover:text-fg">
                      {c.label}
                    </Link>
                  ) : (
                    c.label
                  )}
                  {i < crumbs.length - 1 && <ChevronRight size={12} />}
                </span>
              ))}
            </div>
          )}
          <h1 className="text-[18px] font-semibold tracking-tight truncate">{title}</h1>
          {subtitle && <div className="text-[12.5px] text-fg-2 mt-0.5 truncate">{subtitle}</div>}
        </div>
        <div className="flex items-center gap-2 shrink-0">{actions}</div>
      </div>
    </div>
  );
}
