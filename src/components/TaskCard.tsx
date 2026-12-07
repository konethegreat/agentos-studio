import { ArrowRightLeft, Bot, Ellipsis, FileText, Play, Terminal } from "lucide-react";
import { useState, type ReactNode } from "react";
import { api, errorText, type Task, type TaskState } from "../lib/api";
import { AGENT_COLOR, AGENT_LABEL, PRIORITY_COLOR, relativeTime } from "../lib/format";
import { Badge } from "./ui";
import { useToast } from "./Toasts";

const STATES: { id: TaskState; label: string }[] = [
  { id: "pending", label: "Pending" },
  { id: "in_progress", label: "In Progress" },
  { id: "completed", label: "Completed" },
  { id: "cancelled", label: "Cancelled" },
];

const RUNNERS = ["hermes", "claude-code"] as const;
type Runner = (typeof RUNNERS)[number];

export function TaskCard({ task, running, onOpen }: { task: Task; running: boolean; onOpen: (id: string) => void }) {
  const toast = useToast();
  const [menu, setMenu] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const when = task.completed_at ?? task.cancelled_at ?? task.claimed_at ?? task.timestamp;
  const done = task.state === "completed" || task.state === "cancelled";
  const primary: Runner = task.assigned_to === "claude-code" ? "claude-code" : "hermes";
  const other: Runner = primary === "hermes" ? "claude-code" : "hermes";

  async function run(agent: Runner) {
    setMenu(false);
    setBusy(agent);
    try {
      const w = await api.runNow(task.id, agent);
      toast("ok", `${task.id}: ${AGENT_LABEL[agent]} worker started (pid ${w.pid})`);
      onOpen(task.id);
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(null);
    }
  }

  async function move(to: TaskState) {
    setMenu(false);
    setBusy("move");
    try {
      toast("ok", await api.moveTask(task.id, to));
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className={`group relative rounded-xl border bg-card p-3.5 transition-colors hover:border-slate-600 ${running ? "border-emerald-500/50 shadow-[0_0_0_1px_rgba(16,185,129,0.15)]" : "border-line"}`}>
      <button onClick={() => onOpen(task.id)} className="block w-full text-left">
        <div className="mb-1.5 flex items-center justify-between gap-2">
          <span className="font-mono text-label text-slate-500">{task.id}</span>
          <span className="text-label text-slate-500">{relativeTime(when)}</span>
        </div>
        <div className="mb-2.5 line-clamp-2 text-sm font-medium leading-snug text-slate-100">{task.title}</div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge className="bg-white/5 text-slate-300 ring-white/10">{task.project || "general"}</Badge>
          <Badge className={AGENT_COLOR[task.assigned_to] ?? AGENT_COLOR.human}>
            <Bot className="size-3" />
            {AGENT_LABEL[task.assigned_to] ?? task.assigned_to}
          </Badge>
          <Badge className={PRIORITY_COLOR[task.priority] ?? PRIORITY_COLOR.low}>{task.priority}</Badge>
        </div>
      </button>
      <div className="mt-3 flex items-center gap-1.5 border-t border-line pt-3">
        {running ? (
          <span className="inline-flex h-7 flex-1 items-center justify-center gap-1.5 rounded-md bg-emerald-500/10 text-label font-medium text-emerald-300 ring-1 ring-emerald-500/25">
            <span className="size-1.5 animate-pulse rounded-full bg-emerald-400" /> Running
          </span>
        ) : done ? (
          <button
            onClick={() => onOpen(task.id)}
            className="inline-flex h-7 flex-1 items-center justify-center gap-1.5 rounded-md bg-white/[0.03] px-2 text-label font-medium text-slate-300 ring-1 ring-line hover:bg-white/[0.06] hover:text-slate-100"
          >
            <FileText className="size-3" /> Spec and logs
          </button>
        ) : (
          <button
            onClick={() => void run(primary)}
            disabled={busy !== null}
            title={`Start this task in ${AGENT_LABEL[primary]}`}
            className="inline-flex h-7 flex-1 items-center justify-center gap-1.5 rounded-md bg-emerald-500/15 px-2 text-label font-medium text-emerald-300 ring-1 ring-emerald-500/30 transition-colors hover:bg-emerald-500/20 disabled:opacity-40"
          >
            {busy === primary ? <span className="size-3 animate-spin rounded-full border border-emerald-300 border-t-transparent" /> : <Play className="size-3" />}
            Run in {AGENT_LABEL[primary]}
          </button>
        )}
        <div className="relative">
          <button
            onClick={() => setMenu((m) => !m)}
            aria-label="More actions"
            aria-expanded={menu}
            className="inline-flex size-7 items-center justify-center rounded-md text-slate-400 ring-1 ring-line transition-colors hover:bg-white/[0.06] hover:text-slate-100"
          >
            <Ellipsis className="size-3.5" />
          </button>
          {menu && (
            <>
              <button className="fixed inset-0 z-10 cursor-default" aria-label="Close menu" onClick={() => setMenu(false)} />
              <div className="absolute bottom-9 right-0 z-20 w-52 overflow-hidden rounded-lg border border-line bg-raised py-1 shadow-xl">
                {!done && (
                  <>
                    <MenuItem icon={<Terminal className="size-3.5" />} label={`Run in ${AGENT_LABEL[other]}`} busy={busy === other} onClick={() => void run(other)} />
                    <div className="my-1 border-t border-line" />
                  </>
                )}
                {STATES.filter((s) => s.id !== task.state).map((s) => (
                  <MenuItem key={s.id} icon={<ArrowRightLeft className="size-3.5" />} label={`Move to ${s.label}`} busy={busy === "move"} onClick={() => void move(s.id)} />
                ))}
                <div className="my-1 border-t border-line" />
                <MenuItem icon={<FileText className="size-3.5" />} label="Open spec and logs" onClick={() => { setMenu(false); onOpen(task.id); }} />
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

function MenuItem({ icon, label, onClick, busy, disabled }: { icon: ReactNode; label: string; onClick: () => void; busy?: boolean; disabled?: boolean }) {
  return (
    <button
      onClick={onClick}
      disabled={disabled || busy}
      className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-slate-200 transition-colors hover:bg-white/5 disabled:opacity-40"
    >
      {busy ? <span className="size-3.5 animate-spin rounded-full border border-slate-400 border-t-transparent" /> : icon}
      <span className="truncate">{label}</span>
    </button>
  );
}
