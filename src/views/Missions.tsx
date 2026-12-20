import { useEffect, useState } from "react";
import { ChevronDown, ChevronRight, ClipboardCheck, GitMerge, Pause, Play, Plus, Search, ShieldCheck, Sparkles, Zap } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { api, errorText, type AutomationStatus, type BudgetStatus, type InstalledAgent, type Mission } from "../lib/api";
import { useToast } from "../components/Toasts";
import { Guide, useReportGuides } from "../components/Guides";
import { missionGuides } from "../lib/guides";
import { useRecordTarget, type RecordTarget } from "../lib/nav";

const STATUS_STYLE: Record<string, string> = {
  queued: "bg-slate-500/10 text-slate-300 ring-slate-500/25",
  running: "bg-sky-500/10 text-sky-300 ring-sky-500/25",
  paused: "bg-amber-500/10 text-amber-200 ring-amber-500/25",
  review: "bg-amber-500/10 text-amber-300 ring-amber-500/25",
  blocked: "bg-orange-500/10 text-orange-300 ring-orange-500/25",
  done: "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25",
  failed: "bg-red-500/10 text-red-300 ring-red-500/25",
};

const ROLES = ["planner", "implementer", "reviewer", "gatekeeper", "memory"];

type MissionFilter = "all" | "waiting" | "running" | "review" | "blocked" | "done";

/** A queued mission explains itself: the deferral the scheduler recorded, or what it waits on. */
function waitNote(m: Mission, automationsOn: boolean | null): { text: string; title: string; waiting: boolean } | null {
  if (m.status !== "queued" || automationsOn === null) return null;
  if (m.wait_until && m.wait_until * 1000 > Date.now()) {
    const at = new Date(m.wait_until * 1000);
    const today = at.toDateString() === new Date().toDateString();
    const when = at.toLocaleString(undefined, today ? { hour: "2-digit", minute: "2-digit" } : { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
    const reason = m.wait_reason ?? "the scheduler deferred it";
    return { text: `waiting until ${when}: ${reason}`, title: reason, waiting: true };
  }
  if (automationsOn) {
    return {
      text: "queued, the scheduler is trying it",
      title: "The scheduler tries queued missions on each pass, about once a minute. A mission that cannot start gets a deferral with its reason.",
      waiting: false,
    };
  }
  return { text: "automations off", title: "Automations are off, so this mission starts only when you dispatch it or run a pass.", waiting: false };
}

/**
 * Missions are the unit that may authorise a merge. A chat never can: a second agent has to
 * approve, and the gate refuses when the reviewer is the implementer.
 */
export function Missions({ repos, target = null }: { repos: string[]; target?: RecordTarget | null }) {
  const toast = useToast();
  const source = useRecordTarget(target, api.missionDetail);
  const [rows, setRows] = useState<Mission[]>([]);
  const listed = source.record ? [source.record, ...rows.filter((row) => row.id !== source.record?.id)] : rows;
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [auto, setAuto] = useState<AutomationStatus | null>(null);
  const [ideWait, setIdeWait] = useState("");
  const [budget, setBudgetState] = useState<BudgetStatus | null>(null);
  const [budgetLimit, setBudgetLimit] = useState("");
  const [allowMerge, setAllowMerge] = useState(false);
  const [router, setRouter] = useState<{ role: string; pick: { provider: string; model: string; score: number; reason: string } | null; decline: string | null }[]>([]);
  const [providers, setProviders] = useState<{ id: string; label: string; models: string[]; active: boolean }[]>([]);
  const [agyModels, setAgyModels] = useState<[string, string][]>([]);
  const [form, setForm] = useState({
    repo: repos[0] ?? "",
    goal: "",
    acceptance: "",
    role: "implementer",
    agent: "hermes",
    provider: "claude-subscription",
    model: "",
    budget: "0",
    decision: false,
    designQa: false,
    urgent: false,
    pack: "",
  });
  const [packs, setPacks] = useState<InstalledAgent[]>([]);
  useEffect(() => {
    void api.agentPacksInstalled().then(setPacks).catch(() => undefined);
  }, []);
  const [kinds, setKinds] = useState<Record<string, string>>({});
  const [choices, setChoices] = useState<Record<string, { model: string; label: string; source: string; reason: string }>>({});
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<MissionFilter>("all");
  const q = query.trim().toLowerCase();
  const matches = (m: Mission) => !q || [m.id, m.goal, m.repo, m.agent].some((v) => (v ?? "").toLowerCase().includes(q));
  const inFilter = (m: Mission) =>
    filter === "all" ||
    (filter === "waiting" ? m.status === "queued" : filter === "done" ? m.status === "done" || m.status === "failed" : m.status === filter);
  const shown = listed.filter((m) => inFilter(m) && matches(m));
  const count = (s: Mission["status"]) => listed.filter((m) => m.status === s).length;
  const filters: { id: MissionFilter; label: string; n: number }[] = [
    { id: "all", label: "All", n: listed.length },
    { id: "waiting", label: "Waiting", n: count("queued") },
    { id: "running", label: "Running", n: count("running") },
    { id: "review", label: "Review", n: count("review") },
    { id: "blocked", label: "Blocked", n: count("blocked") },
    { id: "done", label: "Finished", n: count("done") + count("failed") },
  ];

  const [loaded, setLoaded] = useState(false);
  const [listErr, setListErr] = useState<string | null>(null);
  const [controlErr, setControlErr] = useState<string | null>(null);
  const [pins, setPins] = useState<Record<string, { provider: string; model: string; source: string; reason: string; shadow?: string }>>({});
  const [routerAuto, setRouterAuto] = useState(false);
  const [authors, setAuthors] = useState<Record<string, string>>({});
  async function load() {
    source.refresh();
    try {
      const list = await api.missions();
      setRows(list);
      void invoke<Record<string, { provider: string; model: string; source: string; reason: string; shadow?: string }>>("mission_pins", { ids: list.map((m) => m.id) })
        .then(setPins)
        .catch(() => undefined);
      void invoke<Record<string, string>>("mission_kinds", { ids: list.map((m) => m.id) })
        .then(setKinds)
        .catch(() => undefined);
      void invoke<Record<string, { model: string; label: string; source: string; reason: string }>>("mission_model_choices", {
        ids: list.map((m) => m.id),
      })
        .then(setChoices)
        .catch(() => undefined);
      const blocked = list.filter((m) => m.status === "blocked").map((m) => m.id);
      if (blocked.length)
        void invoke<Record<string, string>>("mission_notion_authors", { ids: blocked })
          .then(setAuthors)
          .catch(() => undefined);
      setListErr(null);
    } catch (e) {
      const text = errorText(e);
      setListErr(text);
      toast("error", text);
    } finally {
      setLoaded(true);
    }
  }

  async function loadControls() {
    const failures: string[] = [];
    const soft = <T,>(label: string, p: Promise<T>, apply: (v: T) => void): Promise<void> =>
      p.then(apply).catch((err: unknown) => {
        failures.push(`${label}: ${errorText(err)}`);
      });
    await Promise.all([
      soft("automations", api.automationStatus(), (a) => {
        setAuto(a);
        setIdeWait(String(a.ide_wait_minutes));
      }),
      soft("budget", api.budgetStatus(), (b) => {
        setBudgetState(b);
        setBudgetLimit(b.limit_usd > 0 ? b.limit_usd.toFixed(2) : "");
      }),
      soft("providers", api.modelCatalog(), (c) => setProviders(c.providers)),
      soft("antigravity models", api.agyModel(), ([, list]) => setAgyModels(list)),
      soft("router verdicts", api.routerVerdicts(), setRouter),
      soft("router setting", invoke<boolean>("router_auto"), setRouterAuto),
    ]);
    setControlErr(failures.length ? failures.join("; ") : null);
  }

  useEffect(() => {
    void load();
    void loadControls();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // While automations are on, the scheduler runs in Rust; this keeps the board current.
  useEffect(() => {
    if (!auto?.enabled) return;
    const t = window.setInterval(() => void load(), 12_000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [auto?.enabled]);

  async function toggleAuto() {
    const next = !(auto?.enabled ?? false);
    try {
      setAuto(await api.setAutomation(next, auto?.max_concurrent));
      toast(next ? "ok" : "info", next ? "Automations on: queued missions start within a minute" : "Automations off: running missions still finish and go to review");
      await load();
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  // Saved on blur, and only when the value really changed, so tabbing through never rewrites it.
  async function saveIdeWait() {
    const n = Math.round(Number(ideWait));
    if (!auto || !Number.isFinite(n) || n === auto.ide_wait_minutes) {
      setIdeWait(auto ? String(auto.ide_wait_minutes) : "");
      return;
    }
    try {
      const next = await api.setAutomation(auto.enabled, auto.max_concurrent, n);
      setAuto(next);
      setIdeWait(String(next.ide_wait_minutes));
      toast("ok", `Agents without a headless CLI now get ${next.ide_wait_minutes} minutes before a mission is reassigned`);
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  // Saved on blur or a period change, only when something changed; empty or 0 means no limit.
  async function saveBudget(period?: string) {
    if (!budget) return;
    const n = budgetLimit.trim() === "" ? 0 : Math.round(Number(budgetLimit) * 100) / 100;
    const p = period ?? budget.period;
    if (!Number.isFinite(n) || n < 0) {
      setBudgetLimit(budget.limit_usd > 0 ? budget.limit_usd.toFixed(2) : "");
      return;
    }
    if (n === budget.limit_usd && p === budget.period) return;
    try {
      const next = await api.setBudget(n, p);
      setBudgetState(next);
      setBudgetLimit(next.limit_usd > 0 ? next.limit_usd.toFixed(2) : "");
      toast(
        "ok",
        next.limit_usd > 0
          ? `Global metered budget: $${next.limit_usd.toFixed(2)} per ${next.period}`
          : "No global metered budget: goal and mission budgets still apply",
      );
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  async function tickNow() {
    try {
      const r = await api.automationTick();
      toast("info", `${r.dispatched.length} started, ${r.moved_to_review.length} moved to review`);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  async function create() {
    if (!form.repo.trim() || !form.goal.trim() || !form.acceptance.trim()) {
      toast("error", "Repo, goal and acceptance criteria are required");
      return;
    }
    setBusy(true);
    try {
      const made = await api.createMission({
        repo: form.repo.trim(),
        goal: form.goal.trim(),
        acceptance: form.acceptance.trim(),
        role: form.role,
        agent: form.agent.trim(),
        provider: form.provider,
        model: form.model,
        budgetUsd: Number(form.budget) || 0,
        agentPack: form.pack,
      });
      if (form.decision) await invoke<void>("set_mission_kind", { id: made.id, kind: "decision" });
      else if (form.designQa) await invoke<void>("set_mission_kind", { id: made.id, kind: "design_qa" });
      if (form.urgent) await invoke<void>("set_mission_urgent", { id: made.id, urgent: true });
      setForm({ ...form, goal: "", acceptance: "", decision: false, designQa: false, urgent: false });
      setOpen(false);
      toast("ok", "Mission queued. Dispatch it to put it on the bus.");
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function approve(id: string, trust: boolean) {
    setBusy(true);
    try {
      await invoke("approve_mission", { id, trustAuthor: trust });
      toast("ok", trust ? `${id} approved; this Notion author is now trusted` : `${id} is back in the queue`);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function dispatch(id: string) {
    setBusy(true);
    try {
      await api.dispatchMission(id);
      toast("ok", "Mission dispatched to the Agent Bus");
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function pauseRun(id: string) {
    setBusy(true);
    try {
      await api.pauseMission(id);
      toast("ok", `${id} paused; worktree kept`);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function resumeRun(id: string) {
    setBusy(true);
    try {
      await api.resumeMission(id);
      toast("ok", `${id} resumed`);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function agentReview(m: Mission) {
    setBusy(true);
    try {
      const reviewer = await api.suggestReviewer(m.id);
      const r = await api.reviewWithAgent(m.id, reviewer);
      toast("ok", `${reviewer} judged ${r.id}: ${r.review_verdict}`);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function merge(m: Mission) {
    setBusy(true);
    try {
      const out = await api.mergeMission(m.id, allowMerge);
      toast("ok", out || `${m.id} merged`);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function judge(m: Mission, verdict: "approve" | "reject") {
    const reviewer = "owner";
    const note = window.prompt(
      verdict === "approve" ? "Why is this good enough to merge?" : "What must change?",
      verdict === "approve" ? "Acceptance criteria met, tests pass" : "",
    );
    if (!note) return;
    setBusy(true);
    try {
      await api.reviewMission(m.id, reviewer, verdict, note);
      toast(verdict === "approve" ? "ok" : "info", `Mission ${m.id} ${verdict}d`);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  useReportGuides(
    "missions",
    loaded
      ? missionGuides({
          total: rows.length,
          queued: rows.filter((r) => r.status === "queued").length,
          awaitingReview: rows.filter((r) => r.status === "review" && !r.review_verdict).length,
          automationsOn: auto ? auto.enabled : null,
        })
      : [],
  );

  return (
    <section className="border-b border-line bg-sunken">
      <div className="flex items-center gap-2 px-4 py-2">
        <ClipboardCheck className="size-4 text-emerald-300" />
        <span className="text-body-sm font-semibold text-slate-200">Missions</span>
        <span className="text-label text-slate-500">
          {listErr
            ? "could not be read"
            : rows.length === 0
              ? "none yet"
              : `${rows.filter((r) => r.status !== "done" && r.status !== "failed").length} open`}
        </span>
        <button
          onClick={() => void toggleAuto()}
          title="Start queued missions automatically, one per repository"
          className={`ml-auto inline-flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-small ring-1 transition-colors ${
            auto?.enabled
              ? "bg-emerald-500/10 text-emerald-300 ring-emerald-500/30"
              : "text-slate-400 ring-line hover:bg-white/[0.04]"
          }`}
        >
          <Zap className="size-3.5" /> Automations {auto?.enabled ? "on" : "off"}
        </button>
        <label
          className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-lg px-2 text-label text-slate-400 ring-1 ring-line"
          title="Merging also requires an approving review from another agent, green CI and budget left"
        >
          <input type="checkbox" checked={allowMerge} onChange={(e) => setAllowMerge(e.target.checked)} className="size-3 accent-emerald-500" />
          Allow merge
        </label>
        <button
          onClick={() => void tickNow()}
          title="Run one scheduler pass now"
          className="inline-flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-small text-slate-300 ring-1 ring-line hover:bg-white/[0.04]"
        >
          Run now
        </button>
        <button
          onClick={() => setOpen((v) => !v)}
          className="inline-flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-small text-slate-300 ring-1 ring-line hover:bg-white/[0.04]"
        >
          {open ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
          <Plus className="size-3.5" /> New mission
        </button>
      </div>

      {(listErr || controlErr) && (
        <div className="mx-4 mb-2 flex items-center justify-between gap-3 rounded-lg border border-amber-500/25 bg-amber-500/10 px-3 py-2 text-small text-amber-200">
          <span>{listErr ? `Missions could not be read: ${listErr}` : `Automation and budget status could not be read: ${controlErr}`}</span>
          <button
            onClick={() => {
              void load();
              void loadControls();
            }}
            className="shrink-0 rounded-md px-2 py-1 text-label text-amber-100 ring-1 ring-amber-500/30 hover:bg-amber-500/10"
          >
            Retry
          </button>
        </div>
      )}

      <div className="px-4 empty:hidden">
        <Guide id="missions.first" className="mb-2" action={{ label: "New mission", run: () => setOpen(true) }} />
        <Guide id="missions.queued-off" className="mb-2" action={{ label: "Turn Automations on", run: () => void toggleAuto() }} />
        <Guide id="missions.review" className="mb-2" />
      </div>

      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 pb-2 text-label text-slate-500">
        <label
          className="flex cursor-pointer items-center gap-1.5 text-slate-400"
          title={`Off: the router only shows its pick. On: a new Hermes mission with no model of its own and no .agentos/routing.json entry for its role takes the router's pick, when that pick has at least ${5} decided missions and leads the next by ${5} points. The reason is shown on the mission. Missions already pinned are never changed.`}
        >
          <input
            type="checkbox"
            checked={routerAuto}
            onChange={(e) => {
              const on = e.target.checked;
              void invoke<void>("set_router_auto", { on })
                .then(() => {
                  setRouterAuto(on);
                  toast("ok", on ? "The router picks models for new Hermes missions when its evidence is strong" : "Router back to shadow mode");
                })
                .catch((err) => toast("error", errorText(err)));
            }}
            className="accent-emerald-500"
          />
          Let the router pick
        </label>
        <label
          className="flex items-center gap-1.5 text-slate-400"
          title="Agents with no headless CLI (or IDE-only agents) are offered their missions first; if none picks one up after this many minutes, the mission goes to the best headless agent (Claude Code, then Antigravity, then Hermes) with a note."
        >
          Pickup wait
          <input
            type="number"
            min={1}
            max={1440}
            value={ideWait}
            onChange={(e) => setIdeWait(e.target.value)}
            onBlur={() => void saveIdeWait()}
            aria-label="Minutes an agent with no headless CLI has to pick up a mission"
            className="h-6 w-14 rounded-md border border-line bg-card px-1.5 text-label text-slate-200 outline-none focus:border-emerald-500/50"
          />
          min
        </label>
        {budget && (
          <label
            className="flex items-center gap-1.5 text-slate-400"
            title="One ceiling on metered spend (OpenRouter and other paid API keys) across every Hermes session, read from Hermes. When it is reached, metered missions stop and do not start; Claude Code, Antigravity and subscriptions keep working. You get one question per period to raise it. Empty means no limit."
          >
            Metered budget $
            <input
              type="number"
              min={0}
              step={1}
              value={budgetLimit}
              placeholder="none"
              onChange={(e) => setBudgetLimit(e.target.value)}
              onBlur={() => void saveBudget()}
              aria-label="Global metered budget in dollars"
              className="h-6 w-16 rounded-md border border-line bg-card px-1.5 text-label text-slate-200 outline-none focus:border-emerald-500/50"
            />
            per
            <select
              value={budget.period}
              onChange={(e) => void saveBudget(e.target.value)}
              aria-label="Budget period"
              className="h-6 rounded-md border border-line bg-card px-1 text-label text-slate-200 outline-none"
            >
              <option value="day">day</option>
              <option value="week">week</option>
              <option value="month">month</option>
            </select>
            <span className={budget.exhausted ? "text-rose-300" : "text-slate-500"}>
              ${budget.spent_usd.toFixed(2)} spent{budget.exhausted ? ", metered work stopped" : ""}
            </span>
          </label>
        )}
        {router.length > 0 && (
          <span>
            <span className="text-slate-400">{routerAuto ? "Router:" : "Router (shadow, changes nothing):"}</span>{" "}
            {router.map((v, i) => (
              <span key={v.role}>
                {i > 0 && "; "}
                {v.pick ? (
                  <>
                    {v.role} would use <span className="font-mono text-slate-300">{v.pick.provider}</span>
                    {" / "}
                    <span className="font-mono text-slate-300">{v.pick.model}</span> ({v.pick.reason})
                  </>
                ) : (
                  <>{v.decline}</>
                )}
              </span>
            ))}
          </span>
        )}
      </div>

      {open && (
        <div className="grid grid-cols-1 gap-2 px-4 pb-3 md:grid-cols-2">
          <label className="text-label text-slate-400">
            Repository
            <input
              list="mission-repos"
              value={form.repo}
              onChange={(e) => setForm({ ...form, repo: e.target.value })}
              className="mt-1 h-8 w-full rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line focus:ring-emerald-500/40"
            />
            <datalist id="mission-repos">
              {repos.map((r) => (
                <option key={r} value={r} />
              ))}
            </datalist>
          </label>
          <label className="text-label text-slate-400">
            Role and agent
            <div className="mt-1 flex gap-2">
              <select
                value={form.role}
                onChange={(e) => setForm({ ...form, role: e.target.value })}
                className="h-8 flex-1 rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line"
              >
                {ROLES.map((r) => (
                  <option key={r} value={r}>
                    {r}
                  </option>
                ))}
              </select>
              <input
                value={form.agent}
                onChange={(e) => setForm({ ...form, agent: e.target.value, pack: "", model: "" })}
                title="Agent that does the work, or auto: Studio picks by tools, measured success and quota headroom when it starts"
                list="mission-agents"
                className="h-8 w-32 rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line"
              />
            </div>
          </label>
          <label className="text-label text-slate-400" title="A tailored agent from an installed agent pack: its persona, its tool ceiling (enforced by Studio, never wider than the repository and your tool policy allow) and its model policy">
            Agent pack
            <select
              value={form.pack}
              onChange={(e) => setForm({ ...form, pack: e.target.value })}
              className="mt-1 h-8 w-full rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line"
            >
              <option value="">None: the agent as configured</option>
              {packs
                .filter((p) => p.status === "ok" && p.spec.agents.includes(form.agent.trim()))
                .map((p) => (
                  <option key={p.entry.id} value={p.entry.id}>
                    {p.entry.name} ({p.entry.tier}, {p.spec.permission_mode})
                  </option>
                ))}
            </select>
          </label>
          <label className="text-label text-slate-400 md:col-span-2">
            Goal
            <input
              value={form.goal}
              onChange={(e) => setForm({ ...form, goal: e.target.value })}
placeholder="What should the agent do? One clear outcome."
              className="mt-1 h-8 w-full rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line focus:ring-emerald-500/40"
            />
          </label>
          <label className="text-label text-slate-400 md:col-span-2">
            Acceptance criteria (the reviewer judges against these)
            <textarea
              value={form.acceptance}
              onChange={(e) => setForm({ ...form, acceptance: e.target.value })}
              rows={2}
              className="mt-1 w-full rounded-lg bg-white/[0.03] px-2 py-1.5 text-xs text-slate-200 outline-none ring-1 ring-line focus:ring-emerald-500/40"
            />
          </label>
          <label className="text-label text-slate-400">
            Provider
            <select
              value={form.provider}
              onChange={(e) => setForm({ ...form, provider: e.target.value, model: "" })}
              className="mt-1 h-8 w-full rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line"
            >
              {form.provider && !providers.some((p) => p.id === form.provider) && (
                <option value={form.provider}>{form.provider}</option>
              )}
              {providers.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.label}
                  {p.active ? " (active)" : ""}
                </option>
              ))}
            </select>
          </label>
          {form.agent.trim() === "antigravity" ? (
            <label className="text-label text-slate-400" title="Auto picks the best Antigravity model for this task when the mission starts, using the live catalog, quota headroom and recorded outcomes. Pick a model to pin it.">
              Model (Auto picks the best for the task)
              <select
                value={form.model}
                onChange={(e) => setForm({ ...form, model: e.target.value })}
                className="mt-1 h-8 w-full rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line"
              >
                <option value="">Auto (best for this task)</option>
                {agyModels.map(([id, label]) => (
                  <option key={id} value={id}>
                    {label}
                  </option>
                ))}
              </select>
            </label>
          ) : (
            <label className="text-label text-slate-400">
              Model (empty means the active model)
              <select
                value={form.model}
                onChange={(e) => setForm({ ...form, model: e.target.value })}
                className="mt-1 h-8 w-full rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line"
              >
                <option value="">Inherit active model</option>
                {(providers.find((p) => p.id === form.provider)?.models ?? []).map((m) => (
                  <option key={m} value={m}>
                    {m}
                  </option>
                ))}
              </select>
            </label>
          )}
          <label className="text-label text-slate-400">
            Budget in USD (0 means no OpenRouter spend)
            <input
              value={form.budget}
              onChange={(e) => setForm({ ...form, budget: e.target.value })}
              inputMode="decimal"
              className="mt-1 h-8 w-full rounded-lg bg-white/[0.03] px-2 text-xs text-slate-200 outline-none ring-1 ring-line"
            />
          </label>
          <label className="flex items-center gap-2 text-label text-slate-400 md:col-span-2" title="Two or three agents on different providers answer the question, a synthesizer writes an ADR, and it goes through review as a pull request">
            <input
              type="checkbox"
              checked={form.decision}
              onChange={(e) => setForm({ ...form, decision: e.target.checked, ...(e.target.checked ? { designQa: false } : {}) })}
            />
            Design decision: run a council of agents and write an ADR instead of one worker
          </label>
          <label className="flex items-center gap-2 text-label text-slate-400 md:col-span-2" title="On review, runs the browser layout audit from .agentos/qa.json (routes at two viewports, overflow, clipped text, overlap) and gives the reviewer its report">
            <input
              type="checkbox"
              checked={form.designQa}
              onChange={(e) => setForm({ ...form, designQa: e.target.checked, ...(e.target.checked ? { decision: false } : {}) })}
            />
            Screenshot QA: run the browser layout audit on review (needs .agentos/qa.json)
          </label>
          {form.agent.trim() === "auto" && (
            <label className="flex items-center gap-2 text-label text-slate-400 md:col-span-2" title="Without this, an auto mission waits for a subscription window to reset instead of spending metered money">
              <input type="checkbox" checked={form.urgent} onChange={(e) => setForm({ ...form, urgent: e.target.checked })} />
              Urgent: may use a metered provider when the flat subscriptions are out of headroom
            </label>
          )}
          <datalist id="mission-agents">
            {["auto", "hermes", "claude-code", "antigravity", "qoder"].map((a) => (
              <option key={a} value={a} />
            ))}
          </datalist>
          <div className="md:col-span-2">
            <button
              onClick={() => void create()}
              disabled={busy}
              className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-emerald-500/15 px-3 text-xs font-medium text-emerald-300 ring-1 ring-emerald-500/30 hover:bg-emerald-500/20 disabled:opacity-50"
            >
              Queue mission
            </button>
          </div>
        </div>
      )}

      {target && (
        <div ref={source.ref} tabIndex={-1} className="mx-4 my-3 rounded-lg border border-emerald-500/30 bg-emerald-500/5 p-3 text-small outline-none focus:ring-2 focus:ring-emerald-500/40">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-mono text-label text-slate-400">{target.id}</span>
            <span className="text-label text-slate-500">Opened from a notification</span>
          </div>
          {source.loading ? <p role="status">Loading mission...</p> : source.error ? (
            <div role="alert"><p>Could not load this mission: {source.error}</p><button className="mt-2 underline" onClick={source.refresh}>Retry</button></div>
          ) : source.record ? (
            <>
              <div className="mt-2 flex flex-wrap items-center gap-2"><span className={`rounded-full px-2 py-0.5 text-label ${STATUS_STYLE[source.record.status]}`}>{source.record.status}</span><span>{source.record.repo}</span></div>
              <p className="mt-2 whitespace-pre-wrap break-words text-slate-200">{source.record.goal}</p>
              {source.record.review_note && <p className="mt-2 whitespace-pre-wrap break-words text-slate-400">{source.record.review_note}</p>}
              <p className="mt-2 text-label text-slate-500">Assigned to {source.record.agent}. Current record, not the notification snapshot.</p>
            </>
          ) : <p>This mission no longer exists.</p>}
        </div>
      )}

      {listed.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 px-4 pb-2">
          <label className="relative mr-1">
            <Search className="pointer-events-none absolute left-2 top-1/2 size-3.5 -translate-y-1/2 text-slate-500" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search missions"
              aria-label="Search missions"
              className="h-7 w-48 rounded-lg border border-line bg-card pl-7 pr-2 text-small text-slate-200 outline-none focus:border-emerald-500/50"
            />
          </label>
          {filters.map((f) => (
            <button
              key={f.id}
              onClick={() => setFilter(f.id)}
              className={`inline-flex h-7 items-center gap-1.5 rounded-full px-2.5 text-caption ring-1 transition-colors ${
                filter === f.id ? "bg-emerald-500/10 text-emerald-300 ring-emerald-500/30" : "text-slate-400 ring-line hover:bg-white/[0.04]"
              }`}
            >
              {f.label}
              <span className="font-mono text-2xs text-slate-500">{f.n}</span>
            </button>
          ))}
        </div>
      )}
      {listed.length > 0 && shown.length === 0 && (
        <p className="px-4 pb-3 text-small text-slate-500">No mission matches this search or filter.</p>
      )}

      {shown.length > 0 && (
        <ul className="max-h-64 overflow-y-auto border-t border-line/60">
          {shown.map((m) => {
            const wait = waitNote(m, auto ? auto.enabled : null);
            return (
            <li key={m.id} className={`flex flex-wrap items-center gap-2 px-4 py-1.5 text-small ${m.id === target?.id ? "bg-emerald-500/5" : ""}`}>
              <span className="font-mono text-caption text-slate-500">{m.id}</span>
              <span className={`rounded-full px-1.5 py-0.5 text-2xs font-medium ring-1 ${STATUS_STYLE[m.status] ?? STATUS_STYLE.queued}`}>
                {m.status}
              </span>
              <span className="truncate text-slate-200" title={m.goal}>
                {m.goal}
              </span>
              {wait && (
                <span className={`min-w-0 max-w-[22rem] truncate text-caption ${wait.waiting ? "text-amber-200/90" : "text-slate-500"}`} title={wait.title}>
                  {wait.text}
                </span>
              )}
              <span className="hidden shrink-0 text-slate-500 md:inline">{m.repo}</span>
              {kinds[m.id] === "decision" && (
                <span className="shrink-0 rounded-full bg-indigo-500/10 px-1.5 py-0.5 text-2xs text-indigo-200 ring-1 ring-indigo-500/25" title="Decided by a council of agents">
                  council
                </span>
              )}
              {kinds[m.id] === "design_qa" && (
                <span className="shrink-0 rounded-full bg-sky-500/10 px-1.5 py-0.5 text-2xs text-sky-200 ring-1 ring-sky-500/25" title="Reviewed with the browser layout audit">
                  design QA
                </span>
              )}
              {pins[m.id] && (pins[m.id].source !== "inherit" || pins[m.id].reason) && (
                <span className={`shrink-0 text-2xs ${pins[m.id].source === "router" ? "text-sky-300" : "text-slate-500"}`} title={[pins[m.id].reason, pins[m.id].shadow ? `Router: ${pins[m.id].shadow}` : ""].filter(Boolean).join("\n")}>
                  {pins[m.id].source === "inherit" ? "default model" : `${pins[m.id].model || pins[m.id].provider} via ${pins[m.id].source}`}
                </span>
              )}
              {choices[m.id] ? (
                <span
                  className={`shrink-0 text-2xs ${choices[m.id].source === "measured" ? "text-emerald-300" : "text-slate-400"}`}
                  title={choices[m.id].reason}
                >
                  {choices[m.id].label || choices[m.id].model} via {choices[m.id].source}
                </span>
              ) : (
                m.agent.trim().toLowerCase() === "antigravity" &&
                m.model && (
                  <span className="shrink-0 text-2xs text-slate-500" title="Model pinned on this mission">
                    {m.model} pinned
                  </span>
                )
              )}
              {m.pr_url && (
                <a
                  href={m.pr_url}
                  target="_blank"
                  rel="noreferrer"
                  className="shrink-0 text-2xs text-sky-300 hover:underline"
                  onClick={(e) => e.stopPropagation()}
                >
                  PR
                </a>
              )}
              {m.review_verdict && (
                <span className="shrink-0 text-2xs text-slate-500">
                  {m.review_verdict} by {m.reviewer}
                </span>
              )}
              <VerifyBadge json={m.verify} />
              {m.task_id?.startsWith("kanban:") && (
                <span className="shrink-0 font-mono text-2xs text-slate-500" title="Runs on Hermes' kanban board (hermes kanban --board agentos-studio)">
                  {m.task_id.slice(7)}
                </span>
              )}
              {m.spent_usd > 0 && (
                <span className={`shrink-0 text-2xs ${m.budget_usd > 0 && m.spent_usd > m.budget_usd ? "text-rose-300" : "text-slate-500"}`} title="Metered spend from Hermes usage data; subscriptions count zero">
                  ${m.spent_usd.toFixed(2)}
                  {m.budget_usd > 0 ? ` / $${m.budget_usd.toFixed(2)}` : ""}
                </span>
              )}
              {m.usage && m.usage.total_tokens > 0 && (
                <span
                  className="shrink-0 text-2xs text-slate-500"
                  title={`${m.usage.input_tokens.toLocaleString()} input, ${m.usage.output_tokens.toLocaleString()} output (${m.usage.thinking_tokens.toLocaleString()} thinking), ${m.usage.cache_read_tokens.toLocaleString()} cache read`}
                >
                  {m.usage.total_tokens.toLocaleString()} tokens
                </span>
              )}
              <div className="ml-auto flex shrink-0 gap-1">
                {m.status === "blocked" && (
                  <>
                    <button
                      onClick={() => void approve(m.id, false)}
                      disabled={busy}
                      title={m.review_note ?? "Release this mission to the queue"}
                      className="inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-caption text-emerald-300 ring-1 ring-emerald-500/25 hover:bg-emerald-500/10 disabled:opacity-50"
                    >
                      <ShieldCheck className="size-3" /> {authors[m.id] ? "Approve" : "Requeue"}
                    </button>
                    {authors[m.id] && (
                      <button
                        onClick={() => void approve(m.id, true)}
                        disabled={busy}
                        title={`Approve, and queue future proposals from Notion user ${authors[m.id]} without asking`}
                        className="inline-flex h-6 items-center rounded-md px-1.5 text-caption text-slate-300 ring-1 ring-line hover:bg-white/[0.04] disabled:opacity-50"
                      >
                        Approve and trust author
                      </button>
                    )}
                  </>
                )}
                {m.status === "running" && (
                  <button
                    onClick={() => void pauseRun(m.id)}
                    disabled={busy}
                    title="Pause this mission without cancelling it; worktree and progress stay"
                    className="inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-caption text-amber-200 ring-1 ring-amber-500/25 hover:bg-amber-500/10 disabled:opacity-50"
                  >
                    <Pause className="size-3" /> Pause
                  </button>
                )}
                {m.status === "paused" && (
                  <button
                    onClick={() => void resumeRun(m.id)}
                    disabled={busy}
                    title="Resume this paused mission in its existing worktree"
                    className="inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-caption text-emerald-300 ring-1 ring-emerald-500/25 hover:bg-emerald-500/10 disabled:opacity-50"
                  >
                    <Play className="size-3" /> Resume
                  </button>
                )}
                {m.status === "queued" && (
                  <button
                    onClick={() => void dispatch(m.id)}
                    disabled={busy}
                    title={m.agent === "hermes" ? "Put this mission on Hermes' kanban board" : "Put this mission on the Agent Bus"}
                    className="inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-caption text-sky-300 ring-1 ring-sky-500/25 hover:bg-sky-500/10 disabled:opacity-50"
                  >
                    <Play className="size-3" /> Dispatch
                  </button>
                )}
                {m.status === "done" && m.review_verdict === "approve" && m.pr_url && (
                  <button
                    onClick={() => void merge(m)}
                    disabled={busy || !allowMerge}
                    title={allowMerge ? "Merge the approved pull request" : "Tick Allow merge first"}
                    className="inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-caption text-emerald-300 ring-1 ring-emerald-500/25 hover:bg-emerald-500/10 disabled:opacity-40"
                  >
                    <GitMerge className="size-3" /> Merge PR
                  </button>
                )}
                {m.status === "review" && (
                  <>
                    <button
                      onClick={() => void agentReview(m)}
                      disabled={busy}
                      title="Ask another agent that can take work right now to judge the diff"
                      className="inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-caption text-violet-300 ring-1 ring-violet-500/25 hover:bg-violet-500/10 disabled:opacity-50"
                    >
                      <Sparkles className="size-3" /> Agent review
                    </button>
                    <button
                      onClick={() => void judge(m, "approve")}
                      disabled={busy}
                      className="inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-caption text-emerald-300 ring-1 ring-emerald-500/25 hover:bg-emerald-500/10"
                    >
                      <ShieldCheck className="size-3" /> Approve
                    </button>
                    <button
                      onClick={() => void judge(m, "reject")}
                      disabled={busy}
                      className="inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-caption text-amber-300 ring-1 ring-amber-500/25 hover:bg-amber-500/10"
                    >
                      Reject
                    </button>
                  </>
                )}
              </div>
            </li>
          );
          })}
        </ul>
      )}
    </section>
  );
}

/** The recorded `hermes verify` result: passed, failed (blocks merge) or not applicable. */
function VerifyBadge({ json }: { json: string | null }) {
  if (!json) return null;
  let v: { ok?: boolean; error?: string; phases?: { phase: string; ok: boolean; command: string }[] } = {};
  try {
    v = JSON.parse(json);
  } catch {
    return null;
  }
  if (v.error === "no-recipe") return <span className="shrink-0 text-2xs text-slate-500" title="hermes verify found no build or test recipe in this repository">verify n/a</span>;
  const failed = v.phases?.find((p) => !p.ok);
  return v.ok ? (
    <span className="shrink-0 text-2xs text-emerald-300" title={(v.phases ?? []).map((p) => `${p.phase}: ${p.command}`).join("\n")}>
      verified
    </span>
  ) : (
    <span className="shrink-0 text-2xs text-rose-300" title={failed ? `${failed.phase}: ${failed.command}` : (v.error ?? "failed")}>
      verify failed
    </span>
  );
}
