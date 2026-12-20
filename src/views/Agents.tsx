import { useEffect, useState } from "react";
import { Bot, CheckCircle2, CircleAlert, Gauge, Pencil, RefreshCw, Terminal } from "lucide-react";
import { api, errorText, type AgentCard } from "../lib/api";
import { Badge, Button, Card, Empty, Modal, inputClass } from "../components/ui";
import { useToast } from "../components/Toasts";
import { QuotaGridCard } from "../components/QuotaGridCard";

const HEALTH_STYLE: Record<string, string> = {
  ready: "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25",
  "ide only": "bg-sky-500/10 text-sky-300 ring-sky-500/25",
  "low quota": "bg-amber-500/10 text-amber-300 ring-amber-500/25",
  "read-only on the hub": "bg-orange-500/10 text-orange-300 ring-orange-500/25",
  "not installed": "bg-slate-500/10 text-slate-400 ring-slate-500/25",
  unavailable: "bg-rose-500/10 text-rose-300 ring-rose-500/25",
};

const COST_LABEL: Record<string, string> = {
  flat: "Flat subscription",
  metered: "Metered",
  local: "Local",
};

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function resetTime(rfc3339: string | null): string {
  if (!rfc3339) return "";
  const d = new Date(rfc3339);
  if (Number.isNaN(d.getTime())) return rfc3339;
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${DAYS[d.getDay()]} ${String(d.getDate()).padStart(2, "0")} ${MONTHS[d.getMonth()]} ${hh}:${mm}`;
}

/**
 * Fleet > Agents: the agent registry. Every card here is what the `agents` hub tool returns, so
 * an agent choosing who to hand work to sees exactly what the owner sees.
 */
export function Agents() {
  const toast = useToast();
  const [cards, setCards] = useState<AgentCard[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState<AgentCard | null>(null);
  const [draft, setDraft] = useState("");
  const [agy, setAgy] = useState<{ model: string; models: [string, string][] } | null>(null);
  const [agyErr, setAgyErr] = useState<string | null>(null);
  const loadAgy = () => {
    void api
      .agyModel()
      .then(([model, models]) => {
        setAgy({ model: model ?? "", models });
        setAgyErr(null);
      })
      .catch((e) => setAgyErr(errorText(e)));
  };
  const [quotaTick, setQuotaTick] = useState(0);

  async function load(refresh = false) {
    setBusy(true);
    try {
      setCards(await api.agentCards(refresh));
      setErr(null);
    } catch (e) {
      setErr(errorText(e));
      toast("error", errorText(e));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    loadAgy();
  }, []);

  async function saveAgyModel(model: string) {
    if (agy?.model === model) return;
    try {
      await api.setAgyModel(model);
      setAgy((a) => (a ? { ...a, model } : a));
      toast("ok", model ? `Antigravity fallback default set to ${model}` : "Antigravity missions pick the best model per task");
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function saveStrengths() {
    if (!editing) return;
    try {
      const list = draft.split(",").map((s) => s.trim()).filter(Boolean);
      await api.setAgentStrengths(editing.name, list);
      toast("ok", list.length ? `Saved strengths for ${editing.label}` : `${editing.label} is back on its default strengths`);
      setEditing(null);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  return (
    <div className="flex h-full flex-col gap-4 overflow-y-auto p-6">
      <div className="flex items-start justify-between gap-4">
        <div>
          <h1 className="flex items-center gap-2 text-lg font-semibold text-slate-100">
            <Bot className="size-5 text-indigo-300" /> Agents
          </h1>
          <p className="mt-1 max-w-3xl text-sm text-slate-400">
            Who can take work, how each one starts, what it costs and how much quota it has left. Agents read the same
            registry through the <code className="text-slate-300">agents</code> hub tool before they hand work or a question
            to each other.
          </p>
        </div>
        <Button
          onClick={() => {
            setQuotaTick((t) => t + 1);
            void load(true);
          }}
          disabled={busy}
        >
          <RefreshCw className={`size-4 ${busy ? "animate-spin" : ""}`} /> Read quota again
        </Button>
      </div>

      <QuotaGridCard tick={quotaTick} />

      {err && cards !== null && (
        <div className="flex items-center justify-between gap-3 rounded-lg bg-amber-500/[0.06] px-3 py-2 text-small text-amber-200 ring-1 ring-amber-500/25">
          <span>Refresh failed: {err}. Showing the last loaded registry.</span>
          <Button size="sm" variant="ghost" onClick={() => void load(true)}>
            Retry
          </Button>
        </div>
      )}

      {cards === null ? (
        err ? (
          <Card className="flex items-center justify-between gap-3 p-4 text-small text-amber-200">
            <span>The agent registry could not be read: {err}</span>
            <Button size="sm" onClick={() => void load()}>
              Retry
            </Button>
          </Card>
        ) : (
          <p className="text-sm text-slate-500">Reading the registry...</p>
        )
      ) : cards.length === 0 ? (
        <Empty icon={<Bot className="size-6" />} title="No agents" hint="Install Hermes or Claude Code in Setup." />
      ) : (
        <div className="grid gap-4 lg:grid-cols-2">
          {cards.map((c) => (
            <Card key={c.name} className="flex flex-col gap-3 p-4">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  {c.health === "ready" ? (
                    <CheckCircle2 className="size-4 text-emerald-400" />
                  ) : (
                    <CircleAlert className="size-4 text-amber-400" />
                  )}
                  <span className="font-medium text-slate-100">{c.label}</span>
                  <span className="text-xs text-slate-500">{c.name}</span>
                </div>
                <Badge className={HEALTH_STYLE[c.health] ?? HEALTH_STYLE["not installed"]}>{c.health}</Badge>
              </div>
              <p className="text-xs text-slate-400">{c.health_detail}</p>

              <div className="flex items-start gap-2 text-xs text-slate-300">
                <Terminal className="mt-0.5 size-3.5 shrink-0 text-slate-500" />
                <code className="break-all">{c.start}</code>
              </div>

              <div className="grid grid-cols-2 gap-3 text-xs">
                <div>
                  <div className="text-slate-500">Cost model</div>
                  <div className="text-slate-200">{COST_LABEL[c.cost_model] ?? c.cost_model}</div>
                  {c.provider && <div className="truncate text-slate-500">{c.provider}</div>}
                </div>
                <div>
                  <div className="flex items-center gap-1 text-slate-500">
                    <Gauge className="size-3.5" /> Quota
                  </div>
                  <div className="text-slate-200">{c.quota.summary}</div>
                </div>
              </div>

              {c.quota.windows.length > 0 && (
                <div className="space-y-1">
                  <div className="text-xs text-slate-500">Quota windows</div>
                  {c.quota.windows.map((w) => {
                    const left = Math.max(0, Math.min(100, 100 - w.used_percent));
                    const reset = resetTime(w.resets_at);
                    return (
                      <div
                        key={w.label}
                        className="flex items-center gap-2 text-xs"
                        title={`${left.toFixed(0)}% left in ${w.label}${reset ? `, resets ${reset}` : ""}`}
                      >
                        <span className="w-36 shrink-0 truncate text-slate-400">{w.label}</span>
                        <span className="h-1.5 flex-1 overflow-hidden rounded-full bg-slate-700/60" aria-hidden="true">
                          <span
                            className={`block h-full ${left < 10 ? "bg-amber-400" : "bg-emerald-400"}`}
                            style={{ width: `${Math.max(2, left)}%` }}
                          />
                        </span>
                        <span className="w-14 shrink-0 text-right tabular-nums text-slate-200">{left.toFixed(0)}% left</span>
                        <span className="w-36 shrink-0 truncate text-right text-slate-500">{reset ? `resets ${reset}` : ""}</span>
                      </div>
                    );
                  })}
                </div>
              )}

              {c.name === "antigravity" && agyErr && !agy && (
                <div className="flex items-center justify-between gap-3 rounded-lg bg-amber-500/10 px-3 py-2 text-small text-amber-200 ring-1 ring-amber-500/25">
                  <span>Antigravity model list could not be read: {agyErr}</span>
                  <Button size="sm" variant="ghost" onClick={loadAgy}>
                    Retry
                  </Button>
                </div>
              )}

              {c.name === "antigravity" && agy && (
                <label className="block text-xs">
                  <span className="text-slate-500">Fallback default model (used when a mission does not pick one)</span>
                  <select
                    className={`${inputClass} mt-1`}
                    value={agy.model}
                    onChange={(e) => void saveAgyModel(e.target.value)}
                    title="Antigravity missions pick the best model for each task at start. This default covers missions pinned to nothing, asks and reviews."
                  >
                    <option value="">Auto: Studio picks per mission</option>
                    {agy.model && !agy.models.some(([id]) => id === agy.model) && <option value={agy.model}>{agy.model}</option>}
                    {agy.models.map(([id, label]) => (
                      <option key={id} value={id}>
                        {label}
                      </option>
                    ))}
                  </select>
                </label>
              )}

              <div className="text-xs">
                <div className="flex items-center justify-between text-slate-500">
                  <span>Strengths ({c.strengths_source === "settings" ? "your settings" : "defaults"}, then measured)</span>
                  <button
                    className="flex items-center gap-1 text-slate-400 hover:text-slate-200"
                    aria-label={`Edit strengths for ${c.label}`}
                    onClick={() => {
                      setEditing(c);
                      setDraft(c.strengths.filter((s) => !s.endsWith("(measured)")).join(", "));
                    }}
                  >
                    <Pencil className="size-3" /> Edit
                  </button>
                </div>
                <div className="mt-1 flex flex-wrap gap-1">
                  {c.strengths.map((s) => (
                    <Badge key={s} className="bg-indigo-500/10 text-indigo-200 ring-indigo-500/25">
                      {s}
                    </Badge>
                  ))}
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-3 text-xs text-slate-400">
                <span>
                  Missions: {c.measured.approvals} approved of {c.measured.attempts} decided
                  {c.measured.attempts > 0 && <> (score {c.measured.score.toFixed(0)})</>}
                  {c.measured.salvaged > 0 && <> ({c.measured.salvaged} exited without completing)</>}
                  {c.measured.goals_done > 0 && <> ({c.measured.goals_done} finished goal{c.measured.goals_done === 1 ? "" : "s"})</>}
                </span>
                <span>Tools: {c.tools.join(", ")}</span>
                <span>Hub identity: {c.hub_identity ? "yes" : "no"}</span>
              </div>
            </Card>
          ))}
        </div>
      )}

      {editing && (
        <Modal
          title={`Strengths for ${editing.label}`}
          onClose={() => setEditing(null)}
          footer={
            <>
              <Button onClick={() => setEditing(null)}>Cancel</Button>
              <Button variant="primary" onClick={() => void saveStrengths()}>
                Save
              </Button>
            </>
          }
        >
          <p className="mb-2 text-xs text-slate-400">
            Comma separated. Leave empty to go back to the defaults. Measured strengths are added from mission outcomes.
          </p>
          <input className={inputClass} value={draft} onChange={(e) => setDraft(e.target.value)} autoFocus />
        </Modal>
      )}
    </div>
  );
}
