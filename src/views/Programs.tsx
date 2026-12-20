import { useEffect, useMemo, useState } from "react";
import { Boxes, CheckCircle2, ChevronDown, ChevronRight, Download, Layers, Loader2, Pause, Pin, PinOff, Play, Plus, RefreshCw, Trash2, X } from "lucide-react";
import { api, errorText, type AutonomyLevel, type GoalCheck, type NewProgram, type ProgramMemory, type ProgramView, type Project } from "../lib/api";
import { Badge, Button, Card, Empty, inputClass } from "../components/ui";
import { useToast } from "../components/Toasts";
import { useRecordTarget, type RecordTarget } from "../lib/nav";

const STATUS_STYLE: Record<string, string> = {
  planning: "bg-slate-500/10 text-slate-300 ring-slate-500/25",
  awaiting: "bg-amber-500/10 text-amber-300 ring-amber-500/25",
  running: "bg-sky-500/10 text-sky-300 ring-sky-500/25",
  verifying: "bg-violet-500/10 text-violet-300 ring-violet-500/25",
  paused: "bg-orange-500/10 text-orange-300 ring-orange-500/25",
  done: "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25",
  failed: "bg-red-500/10 text-red-300 ring-red-500/25",
};

const MISSION_STYLE: Record<string, string> = {
  queued: "text-slate-400",
  running: "text-sky-300",
  paused: "text-orange-300",
  review: "text-amber-300",
  blocked: "text-orange-300",
  done: "text-emerald-300",
  failed: "text-red-300",
};

const KINDS: ProgramMemory["kind"][] = ["brief", "decision", "finding", "gotcha", "result", "note"];

const KIND_STYLE: Record<string, string> = {
  brief: "bg-slate-500/10 text-slate-300 ring-slate-500/25",
  decision: "bg-violet-500/10 text-violet-300 ring-violet-500/25",
  finding: "bg-sky-500/10 text-sky-300 ring-sky-500/25",
  gotcha: "bg-amber-500/10 text-amber-300 ring-amber-500/25",
  result: "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25",
  note: "bg-white/[0.04] text-slate-300 ring-line",
};

const LEVELS: { id: AutonomyLevel; label: string }[] = [
  { id: "watch", label: "Watch" },
  { id: "ask", label: "Ask on risk" },
  { id: "full", label: "Full" },
];

const emptyCheck = (): GoalCheck => ({ kind: "command", target: "", repo: null });

/**
 * Work > Programs: one large job split into independent threads that run in parallel and share
 * one memory ledger every worker prompt carries. The threads are ordinary missions underneath.
 */
export function Programs({ target = null }: { target?: RecordTarget | null }) {
  const toast = useToast();
  const source = useRecordTarget(target, api.programDetail);
  const [rows, setRows] = useState<ProgramView[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [projects, setProjects] = useState<Project[]>([]);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [brief, setBrief] = useState("");
  const [repos, setRepos] = useState<string[]>([]);
  const [checks, setChecks] = useState<GoalCheck[]>([emptyCheck()]);
  const [level, setLevel] = useState<AutonomyLevel | "">("");

  useEffect(() => { if (target) setSelected(target.id); }, [target]);

  async function load() {
    source.refresh();
    try {
      setRows(await api.programs());
      setLoadError(null);
    } catch (e) {
      const text = errorText(e);
      toast("error", text);
      setLoadError(text);
      setRows((r) => r ?? []);
    }
  }

  useEffect(() => {
    void load();
    api
      .projects()
      .then((p) => setProjects(p.filter((x) => !x.archived)))
      .catch(() => setProjects([]));
    const t = window.setInterval(() => void load(), 10000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function create() {
    const program: NewProgram = {
      name: name.trim(),
      brief: brief.trim(),
      repos,
      checks: checks
        .filter((c) => c.target.trim() !== "")
        .map((c) => ({ kind: c.kind, target: c.target.trim(), repo: c.repo || null })),
      autonomy: level || null,
    };
    setBusy(true);
    try {
      const p = await api.createProgram(program);
      toast("ok", `${p.id} created; the planner is splitting it into threads`);
      setName("");
      setBrief("");
      setRepos([]);
      setChecks([emptyCheck()]);
      setLevel("");
      setOpen(false);
      setSelected(p.id);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function act(id: string, what: "plan" | "approve" | "pause" | "resume") {
    setBusy(true);
    try {
      const p =
        what === "plan"
          ? await api.planProgram(id)
          : what === "approve"
            ? await api.approveProgramPlan(id)
            : await api.setProgramStatus(id, what === "pause" ? "paused" : "running");
      toast("ok", `${id} is ${p.status}`);
      await load();
    } catch (e) {
      toast("error", errorText(e));
      await load();
    } finally {
      setBusy(false);
    }
  }

  async function exportProgram(id: string) {
    setBusy(true);
    try {
      const path = await api.programExport(id);
      toast("ok", `Exported to ${path}`);
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  const toggleRepo = (slug: string) => {
    const next = repos.includes(slug) ? repos.filter((x) => x !== slug) : [...repos, slug];
    setRepos(next);
    setChecks((all) => all.map((c) => (c.repo && (next.length < 2 || !next.includes(c.repo)) ? { ...c, repo: null } : c)));
  };
  const setCheck = (i: number, c: Partial<GoalCheck>) => setChecks((all) => all.map((x, j) => (j === i ? { ...x, ...c } : x)));
  const listed = source.record && !rows?.some((row) => row.id === source.record?.id) ? [source.record, ...(rows ?? [])] : rows;
  const detail = selected === target?.id ? source.record : rows?.find((r) => r.id === selected) ?? null;
  const openCount = rows?.filter((r) => r.status !== "done" && r.status !== "failed").length ?? 0;

  return (
    <div className="flex h-full flex-col overflow-y-auto">
      <div className="flex items-center gap-2 border-b border-line px-5 py-3">
        <Boxes className="size-4 text-emerald-300" />
        <h1 className="text-body font-semibold text-slate-100">Programs</h1>
        <span className="text-label text-slate-500">{loadError && rows === null ? "unavailable" : rows === null ? "loading" : rows.length === 0 ? "none yet" : `${openCount} open`}</span>
        <div className="ml-auto flex gap-2">
          <Button size="sm" variant="ghost" icon={<RefreshCw className="size-3.5" />} onClick={() => void load()}>
            Refresh
          </Button>
          <Button size="sm" variant={open ? "secondary" : "primary"} icon={open ? <ChevronDown className="size-3.5" /> : <Plus className="size-3.5" />} onClick={() => setOpen((v) => !v)}>
            New program
          </Button>
        </div>
      </div>

      {loadError && (
        <div className="mx-5 mt-3 flex items-center gap-3 rounded-lg border border-amber-500/25 bg-amber-500/10 px-3 py-2 text-small text-amber-200">
          <span className="min-w-0 flex-1">
            {rows ? `Refresh failed: ${loadError}. Showing the last loaded programs.` : `Programs could not be loaded: ${loadError}.`}
          </span>
          <Button size="sm" variant="ghost" onClick={() => void load()}>
            Retry
          </Button>
        </div>
      )}

      {open && (
        <Card className="mx-5 mt-4 space-y-3 p-4">
          <label className="block text-label text-slate-400">
            Name
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="Search from the vault"
              className={`${inputClass} mt-1`}
            />
          </label>
          <label className="block text-label text-slate-400">
            The whole job, in plain words
            <textarea
              value={brief}
              onChange={(e) => setBrief(e.target.value)}
              rows={3}
              placeholder="Index the vault for full text search: chunker, embeddings, index store, search endpoint, a backfill command, and docs for each piece"
              className={`${inputClass} mt-1`}
            />
          </label>
          <p className="text-label text-slate-500">
            Studio splits the job into 2 to 6 threads that do not touch the same files, gives each one a worktree, and feeds each one the shared memory below.
          </p>
          <div className="text-label text-slate-400">
            Repositories (Hermes projects)
            <div className="mt-1 flex flex-wrap gap-1.5">
              {projects.length === 0 && <span className="text-slate-500">No Hermes projects yet. Add one in Work: Projects.</span>}
              {projects.map((p) => (
                <button
                  key={p.slug}
                  onClick={() => toggleRepo(p.slug)}
                  aria-pressed={repos.includes(p.slug)}
                  className={`h-7 rounded-lg px-2.5 text-small ring-1 transition-colors ${
                    repos.includes(p.slug) ? "bg-emerald-500/10 text-emerald-300 ring-emerald-500/40" : "text-slate-400 ring-line hover:bg-white/[0.04]"
                  }`}
                >
                  {p.name}
                </button>
              ))}
            </div>
          </div>
          <div className="text-label text-slate-400">
            Definition of done: checks Studio runs after the last thread merges
            <div className="mt-1 space-y-1.5">
              {checks.map((c, i) => (
                <div key={i} className="flex gap-2">
                  <select
                    value={c.kind}
                    onChange={(e) => setCheck(i, { kind: e.target.value as GoalCheck["kind"] })}
                    aria-label="Check kind"
                    className="h-9 w-28 rounded-lg border border-line bg-canvas px-2 text-sm text-slate-200"
                  >
                    <option value="command">Command</option>
                    <option value="url">URL</option>
                    <option value="file">File</option>
                  </select>
                  <input
                    value={c.target}
                    onChange={(e) => setCheck(i, { target: e.target.value })}
                    placeholder={c.kind === "command" ? "npm test" : c.kind === "url" ? "https://example.com/probe" : "docs/PROBE.md"}
                    aria-label="Check target"
                    className={inputClass}
                  />
                  {repos.length > 1 && (
                    <select
                      value={c.repo ?? ""}
                      onChange={(e) => setCheck(i, { repo: e.target.value || null })}
                      aria-label="Repository the check runs in"
                      className="h-9 w-40 rounded-lg border border-line bg-canvas px-2 text-sm text-slate-200"
                    >
                      <option value="">{repos[0]}</option>
                      {repos.slice(1).map((r) => (
                        <option key={r} value={r}>
                          {r}
                        </option>
                      ))}
                    </select>
                  )}
                  <Button size="sm" variant="ghost" aria-label="Remove check" icon={<X className="size-3.5" />} onClick={() => setChecks((all) => all.filter((_, j) => j !== i))} disabled={checks.length === 1} />
                </div>
              ))}
              <Button size="sm" variant="ghost" icon={<Plus className="size-3.5" />} onClick={() => setChecks((all) => [...all, emptyCheck()])}>
                Add check
              </Button>
            </div>
          </div>
          <label className="block text-label text-slate-400">
            Autonomy
            <select value={level} onChange={(e) => setLevel(e.target.value as AutonomyLevel | "")} className="mt-1 h-9 w-full rounded-lg border border-line bg-canvas px-2 text-sm text-slate-200">
              <option value="">Repository default</option>
              {LEVELS.map((l) => (
                <option key={l.id} value={l.id}>
                  {l.label}
                </option>
              ))}
            </select>
          </label>
          <div className="flex justify-end">
            <Button variant="primary" busy={busy} disabled={!name.trim() || !brief.trim() || repos.length === 0 || !checks.some((c) => c.target.trim())} icon={<Layers className="size-4" />} onClick={() => void create()}>
              Create program
            </Button>
          </div>
        </Card>
      )}

      <div className="grid min-h-0 flex-1 grid-cols-1 gap-4 p-5 lg:grid-cols-[minmax(0,22rem)_minmax(0,1fr)]">
        <div className="space-y-2">
          {listed !== null && listed.length === 0 && (
            <Empty icon={<Boxes className="size-5" />} title="No programs yet" hint="Give Studio one large job. It splits it into independent threads, runs them in parallel, and keeps their shared memory in one ledger." />
          )}
          {listed?.map((p) => (
            <button
              key={p.id}
              onClick={() => setSelected(p.id)}
              className={`block w-full rounded-xl p-3 text-left ring-1 transition-colors ${selected === p.id ? "bg-white/[0.05] ring-emerald-500/40" : "ring-line hover:bg-white/[0.03]"}`}
            >
              <div className="flex items-center gap-2">
                <span className="font-mono text-label text-slate-500">{p.id}</span>
                <Badge className={STATUS_STYLE[p.status] ?? ""}>{p.status}</Badge>
                <span className="ml-auto text-label text-slate-500">
                  {p.done_threads} of {p.threads.length} threads
                </span>
              </div>
              <div className="mt-1 line-clamp-1 text-small font-medium text-slate-200">{p.name}</div>
              <div className="mt-0.5 line-clamp-2 text-label text-slate-500">{p.brief}</div>
              <div className="mt-1 text-label text-slate-500">{p.repos.join(", ")}</div>
            </button>
          ))}
        </div>

        <div ref={source.ref} tabIndex={-1} className="rounded-xl outline-none focus:ring-2 focus:ring-emerald-500/40">
          {target && selected === target.id && (
            <div className="mb-3 rounded-lg border border-emerald-500/30 p-3 text-small">
              <p className="font-mono text-label text-slate-400">{target.id} · Opened from Today or a notification</p>
              {source.loading ? <p role="status">Loading program...</p> : source.error ? (
                <div role="alert"><p>Could not load this program: {source.error}</p><Button size="sm" variant="ghost" onClick={source.refresh}>Retry</Button></div>
              ) : !source.record ? <p>This program no longer exists.</p> : null}
            </div>
          )}
          {detail ? (
            <ProgramPanel
              view={detail}
              busy={busy}
              onPlan={() => void act(detail.id, "plan")}
              onApprove={() => void act(detail.id, "approve")}
              onPause={() => void act(detail.id, "pause")}
              onResume={() => void act(detail.id, "resume")}
              onExport={() => void exportProgram(detail.id)}
              onChanged={() => void load()}
            />
          ) : (
            rows !== null && rows.length > 0 && <Empty icon={<ChevronRight className="size-5" />} title="Pick a program" hint="Its threads, pull requests and shared memory show here." />
          )}
        </div>
      </div>
    </div>
  );
}

function ProgramPanel({
  view,
  busy,
  onPlan,
  onApprove,
  onPause,
  onResume,
  onExport,
  onChanged,
}: {
  view: ProgramView;
  busy: boolean;
  onPlan: () => void;
  onApprove: () => void;
  onPause: () => void;
  onResume: () => void;
  onExport: () => void;
  onChanged: () => void;
}) {
  const toast = useToast();
  const [kind, setKind] = useState<ProgramMemory["kind"]>("decision");
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [editing, setEditing] = useState<number | null>(null);
  const [editTitle, setEditTitle] = useState("");
  const [editBody, setEditBody] = useState("");
  const [saving, setSaving] = useState(false);

  const pinned = useMemo(() => view.memory.filter((m) => m.pinned), [view.memory]);
  const rest = useMemo(() => view.memory.filter((m) => !m.pinned), [view.memory]);
  const finished = view.status === "done" || view.status === "failed";
  const planError = useMemo(
    () =>
      view.memory
        .filter((m) => m.kind === "gotcha" && m.title === "Planning failed")
        .reduce<ProgramMemory | null>((best, m) => (!best || m.created_at > best.created_at ? m : best), null),
    [view.memory],
  );

  async function addMemory() {
    if (!title.trim()) return;
    setSaving(true);
    try {
      await api.programRemember(view.id, kind, title.trim(), body.trim());
      setTitle("");
      setBody("");
      onChanged();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setSaving(false);
    }
  }

  async function saveEdit(m: ProgramMemory) {
    setSaving(true);
    try {
      await api.programMemoryEdit(m.id, editTitle.trim(), editBody.trim());
      setEditing(null);
      onChanged();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setSaving(false);
    }
  }

  async function pin(m: ProgramMemory) {
    try {
      await api.programMemoryPin(m.id, !m.pinned);
      onChanged();
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  async function forget(m: ProgramMemory) {
    try {
      await api.programMemoryForget(m.id, view.id);
      onChanged();
      toast("ok", `Entry removed from ${view.id}`);
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  return (
    <Card className="space-y-4 p-4">
      <div>
        <div className="flex items-center gap-2">
          <span className="font-mono text-label text-slate-500">{view.id}</span>
          <Badge className={STATUS_STYLE[view.status] ?? ""}>{view.status}</Badge>
          {view.goal_id && <span className="font-mono text-label text-slate-500">goal {view.goal_id}</span>}
          {view.goal_status && view.goal_status !== view.status && <span className="text-label text-slate-500">· goal {view.goal_status}</span>}
        </div>
        <h2 className="mt-1 text-body font-semibold text-slate-100">{view.name}</h2>
        <p className="mt-1 whitespace-pre-wrap text-small text-slate-400">{view.brief}</p>
        {view.status === "planning" && !planError && (
          <p className="mt-1 flex items-center gap-1.5 text-label text-slate-500">
            <Loader2 className="size-3.5 animate-spin" /> Planning: the planner is splitting the brief into independent threads; this takes about half a minute.
          </p>
        )}
        {view.status === "planning" && planError && (
          <div className="mt-2 rounded-lg border border-red-500/25 bg-red-500/10 px-3 py-2 text-small text-red-200">
            Planning failed: {planError.body || planError.title}
          </div>
        )}
        <div className="mt-2 flex flex-wrap gap-2">
          {view.status === "planning" && planError && (
            <Button size="sm" variant="secondary" busy={busy} icon={<RefreshCw className="size-3.5" />} onClick={onPlan}>
              Plan again
            </Button>
          )}
          {view.status === "awaiting" && (
            <Button size="sm" variant="primary" busy={busy} icon={<CheckCircle2 className="size-3.5" />} onClick={onApprove} title="Let the threads start. At Watch each thread still waits for its Start click in Missions.">
              Approve plan
            </Button>
          )}
          {view.status === "running" && (
            <Button size="sm" variant="secondary" busy={busy} icon={<Pause className="size-3.5" />} onClick={onPause}>
              Pause
            </Button>
          )}
          {view.status === "paused" && (
            <Button size="sm" variant="primary" busy={busy} icon={<Play className="size-3.5" />} onClick={onResume}>
              Resume
            </Button>
          )}
          <Button size="sm" variant="ghost" busy={busy} icon={<Download className="size-3.5" />} onClick={onExport} title="Write a Markdown bundle of this program to the vault">
            Export
          </Button>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-3 text-label text-slate-400">
        <span>
          Threads <span className="text-slate-200">{view.done_threads}</span> done, <span className="text-slate-200">{view.open_threads}</span> open
        </span>
        <span>Repositories: {view.repos.join(", ")}</span>
        <span>Autonomy: {LEVELS.find((l) => l.id === view.autonomy)?.label ?? view.autonomy}</span>
      </div>

      <section>
        <h3 className="text-label font-semibold uppercase tracking-wide text-slate-500">Threads</h3>
        {view.threads.length === 0 ? (
          <p className="mt-1 text-small text-slate-500">{view.status === "planning" ? "The planner has not split this program yet." : "None."}</p>
        ) : (
          <ul className="mt-1 divide-y divide-line">
            {view.threads.map((m) => (
              <li key={m.id} className="flex items-start gap-2 py-2 text-small">
                <span className="font-mono text-label text-slate-500">{m.id}</span>
                <span className={`w-16 shrink-0 ${MISSION_STYLE[m.status] ?? ""}`}>{m.status}</span>
                <span className="min-w-0 flex-1 text-slate-200">{m.goal}</span>
                <span className="text-label text-slate-500">{m.agent}</span>
                {m.pr_url && (
                  <a href={m.pr_url} target="_blank" rel="noreferrer" className="text-label text-sky-300 hover:underline">
                    PR
                  </a>
                )}
              </li>
            ))}
          </ul>
        )}
      </section>

      <section>
        <h3 className="text-label font-semibold uppercase tracking-wide text-slate-500">Shared memory</h3>
        <p className="mt-0.5 text-label text-slate-500">Each thread prompt carries the brief, every pinned entry, and the newest results, decisions, gotchas and findings from other threads. Pin what must not be missed; the ledger is also exported to the vault note.</p>
        <div className="mt-2 space-y-1.5 rounded-lg bg-white/[0.02] p-2 ring-1 ring-line">
          {[...pinned, ...rest].length === 0 && <p className="text-small text-slate-500">Nothing yet. The brief is the first entry.</p>}
          {[...pinned, ...rest].map((m) => (
            <div key={m.id} className="rounded-lg p-2 ring-1 ring-line/60">
              <div className="flex flex-wrap items-center gap-2">
                <Badge className={KIND_STYLE[m.kind] ?? ""}>{m.kind}</Badge>
                {m.pinned && <Pin className="size-3 text-amber-300" />}
                {editing === m.id ? (
                  <input
                    value={editTitle}
                    onChange={(e) => setEditTitle(e.target.value)}
                    aria-label="Entry title"
                    className={`${inputClass} h-8 max-w-md`}
                  />
                ) : (
                  <span className="min-w-0 flex-1 text-small font-medium text-slate-200">{m.title}</span>
                )}
                <span className="ml-auto text-label text-slate-500">{m.author}{m.thread_id ? ` · ${m.thread_id}` : ""}</span>
                <button onClick={() => void pin(m)} className="text-slate-400 hover:text-amber-300" title={m.pinned ? "Unpin" : "Pin to the top of every prompt"} aria-label={m.pinned ? "Unpin entry" : "Pin entry"}>
                  {m.pinned ? <PinOff className="size-3.5" /> : <Pin className="size-3.5" />}
                </button>
                {editing === m.id ? (
                  <>
                    <button onClick={() => void saveEdit(m)} disabled={saving} className="text-label text-emerald-300 hover:underline">
                      save
                    </button>
                    <button onClick={() => setEditing(null)} className="text-label text-slate-400 hover:underline">
                      cancel
                    </button>
                  </>
                ) : (
                  <button
                    onClick={() => {
                      setEditing(m.id);
                      setEditTitle(m.title);
                      setEditBody(m.body);
                    }}
                    className="text-label text-slate-400 hover:underline"
                  >
                    edit
                  </button>
                )}
                <button onClick={() => void forget(m)} className="text-slate-500 hover:text-red-300" title="Remove this entry" aria-label="Remove entry">
                  <Trash2 className="size-3.5" />
                </button>
              </div>
              {editing === m.id ? (
                <textarea value={editBody} onChange={(e) => setEditBody(e.target.value)} rows={2} aria-label="Entry body" className={`${inputClass} mt-1`} />
              ) : (
                m.body && <p className="mt-1 whitespace-pre-wrap text-small text-slate-400">{m.body}</p>
              )}
            </div>
          ))}
        </div>
        {!finished && (
          <div className="mt-2 space-y-1.5">
            <div className="flex gap-2">
              <select
                value={kind}
                onChange={(e) => setKind(e.target.value as ProgramMemory["kind"])}
                aria-label="Entry kind"
                className="h-9 w-32 rounded-lg border border-line bg-canvas px-2 text-sm text-slate-200"
              >
                {KINDS.map((k) => (
                  <option key={k} value={k}>
                    {k}
                  </option>
                ))}
              </select>
              <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder="One line every thread should know" aria-label="Entry title" className={inputClass} />
            </div>
            <textarea value={body} onChange={(e) => setBody(e.target.value)} rows={2} placeholder="Detail, the file or command it concerns, what to avoid" aria-label="Entry body" className={inputClass} />
            <div className="flex justify-end">
              <Button size="sm" variant="secondary" busy={saving} disabled={!title.trim()} icon={<Plus className="size-3.5" />} onClick={() => void addMemory()}>
                Add to memory
              </Button>
            </div>
          </div>
        )}
      </section>

      <section>
        <h3 className="text-label font-semibold uppercase tracking-wide text-slate-500">Definition of done</h3>
        <ul className="mt-1 space-y-1">
          {view.checks.map((c, i) => (
            <li key={i} className="flex items-center gap-2 text-small text-slate-300">
              <CheckCircle2 className="size-3.5 text-slate-500" />
              <span className="text-slate-500">{c.kind}</span>
              <code className="font-mono text-slate-200">{c.target}</code>
              {c.repo && <span className="text-slate-500">in {c.repo}</span>}
            </li>
          ))}
        </ul>
      </section>
    </Card>
  );
}
