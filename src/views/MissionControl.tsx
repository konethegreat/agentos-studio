import { CheckCircle2, CircleDashed, Inbox, LoaderCircle, Search, XCircle } from "lucide-react";
import { useState, type ReactNode } from "react";
import type { Board, Task, WorkerInfo } from "../lib/api";
import { TaskCard } from "../components/TaskCard";
import { Button, Empty } from "../components/ui";

export function MissionControl({
  board,
  workers,
  error,
  onRetry,
  onOpen,
}: {
  board: Board | null;
  workers: WorkerInfo[];
  error?: string | null;
  onRetry?: () => void;
  onOpen: (id: string) => void;
}) {
  const [query, setQuery] = useState("");
  const running = new Set(workers.map((w) => w.task_id));
  const q = query.trim().toLowerCase();
  const matches = (t: Task) =>
    !q || [t.id, t.title, t.project, t.assigned_to].some((v) => (v ?? "").toLowerCase().includes(q));
  const columns: { key: keyof Board; title: string; icon: ReactNode; accent: string; empty: string }[] = [
    { key: "pending", title: "Pending", icon: <CircleDashed className="size-4" />, accent: "text-slate-300", empty: "Dispatch a mission or let an agent call delegate_task." },
    { key: "in_progress", title: "In Progress", icon: <LoaderCircle className="size-4" />, accent: "text-sky-300", empty: "Claimed tasks appear here the moment any agent picks one up." },
    { key: "completed", title: "Completed", icon: <CheckCircle2 className="size-4" />, accent: "text-emerald-300", empty: "Finished work with completion summaries." },
    { key: "cancelled", title: "Cancelled", icon: <XCircle className="size-4" />, accent: "text-rose-300", empty: "Attempts that were stopped or replaced never linger here as open work." },
  ];
  return (
    <div className="flex h-full min-h-0 flex-col px-6 pb-6 pt-5">
      <div className="mb-4 flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-lg font-semibold text-slate-100">Agent Bus</h1>
          <p className="text-xs text-muted">The shared queue in your vault: tasks that agents claim and finish, updated live.</p>
        </div>
        <div className="flex items-center gap-2">
          <label className="relative">
            <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-slate-500" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search tasks"
              aria-label="Search Agent Bus tasks"
              className="h-8 w-56 rounded-lg border border-line bg-card pl-8 pr-2 text-small text-slate-200 outline-none focus:border-emerald-500/50"
            />
          </label>
          {workers.length > 0 && (
            <span className="inline-flex items-center gap-2 rounded-lg bg-emerald-500/10 px-3 py-1.5 text-xs font-medium text-emerald-300 ring-1 ring-emerald-500/25">
              <span className="size-1.5 animate-pulse rounded-full bg-emerald-400" />
              {workers.length} worker{workers.length > 1 ? "s" : ""} running
            </span>
          )}
        </div>
      </div>
      {error && (
        <div className="mb-3 flex items-center justify-between gap-3 rounded-lg bg-amber-500/[0.06] px-3 py-2 text-small text-amber-200 ring-1 ring-amber-500/25">
          <span>
            {board === null ? "The Agent Bus could not be read" : "Refresh failed; showing the last loaded board"}: {error}
          </span>
          {onRetry && (
            <Button size="sm" variant="ghost" onClick={onRetry}>
              Retry
            </Button>
          )}
        </div>
      )}
      <div className="grid min-h-0 flex-1 grid-cols-4 gap-4">
        {columns.map((c) => {
          const tasks = (board?.[c.key] ?? []).filter(matches);
          return (
            <section key={c.key} className="flex min-h-0 flex-col rounded-2xl border border-line bg-panel">
              <header className="flex items-center justify-between border-b border-line px-4 py-3">
                <div className={`flex items-center gap-2 text-sm font-semibold ${c.accent}`}>
                  {c.icon}
                  {c.title}
                </div>
                <span className="rounded-md bg-white/5 px-2 py-0.5 font-mono text-xs text-slate-400">{tasks.length}</span>
              </header>
              <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-3">
                {board === null ? (
                  error ? (
                    <div className="text-small text-slate-500">The board is unavailable.</div>
                  ) : (
                    <div className="h-24 animate-pulse rounded-xl bg-white/[0.03]" />
                  )
                ) : tasks.length === 0 ? (
                  <Empty icon={<Inbox className="size-5" />} title={q ? "No match" : `No ${c.title.toLowerCase()} tasks`} hint={q ? "Nothing here matches your search." : c.empty} />
                ) : (
                  tasks.map((t) => <TaskCard key={t.id} task={t} running={running.has(t.id)} onOpen={onOpen} />)
                )}
              </div>
            </section>
          );
        })}
      </div>
    </div>
  );
}
