import { Download, Loader2, Package, RefreshCw, Search, Sparkles, Trash2, Wand2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { api, errorText, type HubSkill, type Skill } from "../lib/api";
import { Markdown } from "../components/Markdown";
import { useToast } from "../components/Toasts";
import { Badge, Button, Card, Empty, inputClass } from "../components/ui";

const FEATURED = ["excel", "github", "notion", "browser", "kubernetes", "figma", "pdf", "testing"];

function trustTone(level: string): string {
  switch (level.toLowerCase()) {
    case "official":
    case "builtin":
      return "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25";
    case "verified":
      return "bg-sky-500/10 text-sky-300 ring-sky-500/25";
    case "community":
      return "bg-amber-500/10 text-amber-300 ring-amber-500/25";
    default:
      return "bg-white/5 text-slate-400 ring-white/10";
  }
}

/**
 * Hermes skills: what the agent can load, read straight from the skills tree, plus hub search
 * and install through the Hermes CLI. Installed is the working list; Discover is the storefront.
 * Selecting a skill attaches it to the next chat turn.
 */
export function Skills({ onUseSkill }: { onUseSkill: (name: string) => void }) {
  const toast = useToast();
  const [tab, setTab] = useState<"installed" | "discover">("installed");
  const [skills, setSkills] = useState<Skill[] | null>(null);
  const [filter, setFilter] = useState("");
  const [category, setCategory] = useState<string>("");
  const [selected, setSelected] = useState<string | null>(null);
  const [body, setBody] = useState<string>("");
  const [loadingBody, setLoadingBody] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [hubQuery, setHubQuery] = useState("");
  const [hub, setHub] = useState<HubSkill[] | null>(null);
  const [searching, setSearching] = useState(false);

  const load = useCallback(async () => {
    try {
      setSkills(await api.skills());
    } catch (e) {
      toast("error", errorText(e));
    }
  }, [toast]);

  useEffect(() => { void load(); }, [load]);

  useEffect(() => {
    if (!selected) {
      setBody("");
      return;
    }
    setLoadingBody(true);
    api
      .readSkill(selected)
      .then(setBody)
      .catch((e) => setBody(errorText(e)))
      .finally(() => setLoadingBody(false));
  }, [selected]);

  const categories = useMemo(() => Array.from(new Set((skills ?? []).map((s) => s.category))).sort(), [skills]);
  const shown = useMemo(() => {
    const f = filter.trim().toLowerCase();
    return (skills ?? []).filter(
      (s) =>
        (!category || s.category === category) &&
        (!f || `${s.name} ${s.description} ${s.tags.join(" ")}`.toLowerCase().includes(f)),
    );
  }, [skills, filter, category]);

  async function searchHub(query = hubQuery) {
    if (!query.trim()) return;
    setSearching(true);
    try {
      setHub(await api.searchSkills(query.trim()));
    } catch (e) {
      toast("error", errorText(e));
      setHub([]);
    } finally {
      setSearching(false);
    }
  }

  async function install(id: string) {
    setBusy(id);
    try {
      toast("ok", await api.installSkill(id));
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(null);
    }
  }

  async function remove(name: string) {
    setBusy(name);
    try {
      toast("ok", await api.removeSkill(name));
      if (selected === name) setSelected(null);
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(null);
    }
  }

  async function updateAll() {
    setBusy("update");
    try {
      toast("ok", await api.updateSkills());
      await load();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setBusy(null);
    }
  }

  const current = skills?.find((s) => s.name === selected) ?? null;
  const installedNames = useMemo(() => new Set((skills ?? []).map((s) => s.name)), [skills]);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex items-center gap-3 border-b border-line px-5 py-3">
        <div className="min-w-0 flex-1">
          <div className="text-sm font-semibold text-slate-100">Skills</div>
          <div className="truncate text-label text-slate-500">
            Installed skills load from the shared Hermes skills tree. Discover installs from the skill registries through the Hermes CLI.
          </div>
        </div>
        <div className="flex shrink-0 rounded-lg bg-card p-0.5 ring-1 ring-line" role="tablist" aria-label="Skills views">
          <button
            role="tab"
            aria-selected={tab === "installed"}
            onClick={() => setTab("installed")}
            className={`rounded-md px-3 py-1 text-xs font-medium ${tab === "installed" ? "bg-white/[0.07] text-slate-100" : "text-slate-400 hover:text-slate-200"}`}
          >
            Installed ({skills?.length ?? 0})
          </button>
          <button
            role="tab"
            aria-selected={tab === "discover"}
            onClick={() => setTab("discover")}
            className={`rounded-md px-3 py-1 text-xs font-medium ${tab === "discover" ? "bg-white/[0.07] text-slate-100" : "text-slate-400 hover:text-slate-200"}`}
          >
            Discover
          </button>
        </div>
      </div>

      {tab === "installed" ? (
        <div className="flex min-h-0 flex-1">
          <aside className="flex w-80 shrink-0 flex-col border-r border-line">
            <div className="space-y-2 p-3">
              <div className="flex items-center gap-2">
                <div className="flex min-w-0 flex-1 items-center gap-2 rounded-lg bg-card px-2 ring-1 ring-line">
                  <Search className="size-3.5 text-slate-500" />
                  <input
                    value={filter}
                    onChange={(e) => setFilter(e.target.value)}
                    placeholder="Filter installed skills"
                    className="h-8 min-w-0 flex-1 bg-transparent text-xs text-slate-100 outline-none placeholder:text-slate-600"
                  />
                </div>
                <Button size="sm" variant="ghost" busy={busy === "update"} onClick={() => void updateAll()} title="Update installed hub skills" icon={<RefreshCw className="size-3.5" />} />
              </div>
              <select value={category} onChange={(e) => setCategory(e.target.value)} className="h-8 w-full rounded-lg border border-line bg-card px-2 text-xs text-slate-300 outline-none" aria-label="Category">
                <option value="">All categories ({skills?.length ?? 0})</option>
                {categories.map((c) => (
                  <option key={c} value={c}>
                    {c}
                  </option>
                ))}
              </select>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
              {!skills && <Loader2 className="mx-auto mt-6 size-4 animate-spin text-slate-500" />}
              {shown.map((s) => (
                <button
                  key={s.name}
                  onClick={() => setSelected(s.name)}
                  className={`mb-0.5 block w-full rounded-lg px-2.5 py-2 text-left ${selected === s.name ? "bg-white/[0.07]" : "hover:bg-white/[0.03]"}`}
                >
                  <div className="flex items-center gap-1.5">
                    <span className="truncate text-body-sm text-slate-200">{s.name}</span>
                    {s.version && <span className="shrink-0 text-2xs text-slate-600">v{s.version}</span>}
                  </div>
                  <div className="line-clamp-2 text-caption leading-relaxed text-slate-500">{s.description || s.category}</div>
                </button>
              ))}
              {skills && shown.length === 0 && <div className="px-3 py-6 text-center text-small text-slate-600">No skills match.</div>}
            </div>
          </aside>

          <section className="flex min-w-0 flex-1 flex-col">
            <div className="flex items-center gap-3 border-b border-line px-5 py-3">
              <div className="min-w-0 flex-1">
                <div className="truncate text-sm font-semibold text-slate-100">{current?.name ?? "Installed skills"}</div>
                <div className="truncate text-label text-slate-500">
                  {current ? `${current.category} · ${current.path}` : "Pick a skill to read it, use it in a chat, or remove it."}
                </div>
              </div>
              {current && (
                <>
                  <Button size="sm" onClick={() => onUseSkill(current.name)} icon={<Sparkles className="size-3.5" />}>
                    Use in a chat
                  </Button>
                  <Button size="sm" variant="danger" busy={busy === current.name} onClick={() => void remove(current.name)} icon={<Trash2 className="size-3.5" />}>
                    Remove
                  </Button>
                </>
              )}
            </div>

            <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
              {current ? (
                loadingBody ? (
                  <Loader2 className="mt-6 size-5 animate-spin text-slate-500" />
                ) : (
                  <div className="mx-auto max-w-3xl">
                    <div className="mb-3 flex flex-wrap gap-1.5">
                      {current.tags.map((t) => (
                        <Badge key={t} className="bg-white/5 text-slate-400 ring-white/10">
                          #{t}
                        </Badge>
                      ))}
                    </div>
                    <Markdown text={body} workingDir={null} />
                  </div>
                )
              ) : !skills?.length ? (
                <div className="mx-auto max-w-3xl">
                  <Empty icon={<Package className="size-5" />} title="No skills installed" hint="Open Discover to search the registries, or run hermes skills install in the terminal." />
                  <div className="mt-3 text-center">
                    <Button size="sm" onClick={() => setTab("discover")} icon={<Wand2 className="size-3.5" />}>
                      Discover skills
                    </Button>
                  </div>
                </div>
              ) : (
                <div className="mx-auto max-w-3xl">
                  <Card className="p-6 text-center">
                    <Package className="mx-auto size-5 text-slate-500" />
                    <div className="mt-2 text-sm font-medium text-slate-200">Pick a skill on the left</div>
                    <div className="mt-1 text-small text-slate-500">Read what it does, attach it to your next chat, or remove it.</div>
                    <Button className="mt-3" size="sm" onClick={() => setTab("discover")} icon={<Wand2 className="size-3.5" />}>
                      Find more skills
                    </Button>
                  </Card>
                </div>
              )}
            </div>
          </section>
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
          <div className="mx-auto max-w-4xl space-y-4">
            <Card className="p-4">
              <div className="mb-2 flex items-center gap-2">
                <Wand2 className="size-4 text-emerald-300" />
                <span className="text-sm font-semibold text-slate-100">Find skills</span>
              </div>
              <div className="flex gap-2">
                <input
                  value={hubQuery}
                  onChange={(e) => setHubQuery(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && void searchHub()}
                  placeholder="Search the skill registries, for example: excel, kubernetes, figma"
                  className={inputClass}
                />
                <Button busy={searching} onClick={() => void searchHub()} icon={<Search className="size-4" />}>
                  Search
                </Button>
              </div>
              <div className="mt-3 flex flex-wrap items-center gap-1.5">
                <span className="text-label text-slate-500">Try:</span>
                {FEATURED.map((q) => (
                  <button
                    key={q}
                    onClick={() => {
                      setHubQuery(q);
                      void searchHub(q);
                    }}
                    className="rounded-full bg-white/5 px-2 py-0.5 text-label text-slate-300 ring-1 ring-white/10 hover:bg-white/[0.08] hover:text-slate-100"
                  >
                    {q}
                  </button>
                ))}
              </div>
            </Card>

            {hub === null ? (
              <Empty icon={<Package className="size-5" />} title="Search the registries" hint="Skills install into the same tree the terminal uses, so Hermes and Studio see the same set." />
            ) : hub.length === 0 ? (
              <div className="text-center text-small text-slate-500">Nothing found for that search.</div>
            ) : (
              <div className="space-y-1.5">
                {hub.map((h) => {
                  const tail = h.identifier.split("/").pop() ?? h.identifier;
                  const done = installedNames.has(h.name) || installedNames.has(tail) || installedNames.has(h.identifier);
                  return (
                    <div key={h.identifier} className="flex items-start gap-3 rounded-lg border border-line bg-card px-3 py-2.5">
                      <Package className="mt-0.5 size-3.5 shrink-0 text-slate-500" />
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-body-sm font-medium text-slate-200">{h.name}</span>
                          <Badge className="bg-white/5 text-slate-400 ring-white/10">{h.source}</Badge>
                          {h.trust_level && <Badge className={trustTone(h.trust_level)}>{h.trust_level}</Badge>}
                        </div>
                        <div className="text-caption leading-relaxed text-slate-500">{h.description}</div>
                        <div className="mt-0.5 font-mono text-2xs text-slate-600">{h.identifier}</div>
                      </div>
                      <Button
                        size="sm"
                        variant={done ? "ghost" : "secondary"}
                        disabled={done}
                        busy={busy === h.identifier}
                        onClick={() => void install(h.identifier)}
                        icon={<Download className="size-3.5" />}
                      >
                        {done ? "Installed" : "Install"}
                      </Button>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
