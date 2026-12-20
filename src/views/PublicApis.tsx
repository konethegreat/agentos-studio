import { ArrowUpRight, ClipboardCopy, Database, Loader2, RefreshCw, Search } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { api, errorText, type PublicApiCatalog, type PublicApiEntry } from "../lib/api";
import { studio } from "../lib/studio";
import { useToast } from "../components/Toasts";
import { Badge, Button, Card, Empty, ExternalLink } from "../components/ui";

const SHOWN = 150;

function ago(at: number): string {
  const s = Math.max(0, Math.floor(Date.now() / 1000) - at);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

function corsTone(cors: string): string {
  const c = cors.toLowerCase();
  if (c === "yes") return "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25";
  if (c === "no") return "bg-red-500/10 text-red-300 ring-red-500/25";
  return "bg-white/5 text-slate-400 ring-white/10";
}

function authTone(auth: string): string {
  return auth.trim().toLowerCase() === "no"
    ? "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25"
    : "bg-amber-500/10 text-amber-300 ring-amber-500/25";
}

function prompt(entry: PublicApiEntry): string {
  return `Use the ${entry.name} API (${entry.link}) in this project. ${entry.description} Auth: ${entry.auth}. HTTPS: ${entry.https ? "yes" : "no"}. CORS: ${entry.cors}. Explain how to call it from the current stack, then add a working example.`;
}

/**
 * The public-apis catalog: the curated free-API list from github.com/public-apis/public-apis,
 * cached by the backend and searchable here. Agents read the same cache through the hub tool
 * `search_public_apis`, so picking an API here and picking one in a chat see the same list.
 */
export function PublicApis() {
  const toast = useToast();
  const [catalog, setCatalog] = useState<PublicApiCatalog | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [category, setCategory] = useState("");
  const [auth, setAuth] = useState("");
  const [httpsOnly, setHttpsOnly] = useState(false);

  const load = useCallback(
    async (refresh: boolean) => {
      if (refresh) setRefreshing(true);
      else setLoading(true);
      try {
        const data = await api.publicApis(refresh);
        setCatalog(data);
        setError(null);
      } catch (e) {
        setError(errorText(e));
      } finally {
        setLoading(false);
        setRefreshing(false);
      }
    },
    [],
  );

  useEffect(() => {
    void load(false);
  }, [load]);

  const categories = useMemo(() => {
    const counts = new Map<string, number>();
    for (const e of catalog?.entries ?? []) counts.set(e.category, (counts.get(e.category) ?? 0) + 1);
    return [...counts.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  }, [catalog]);

  const auths = useMemo(
    () => Array.from(new Set((catalog?.entries ?? []).map((e) => e.auth))).sort(),
    [catalog],
  );

  const shown = useMemo(() => {
    const f = filter.trim().toLowerCase();
    return (catalog?.entries ?? []).filter(
      (e) =>
        (!category || e.category === category) &&
        (!auth || e.auth === auth) &&
        (!httpsOnly || e.https) &&
        (!f ||
          `${e.name} ${e.description} ${e.category}`.toLowerCase().includes(f)),
    );
  }, [catalog, filter, category, auth, httpsOnly]);

  async function copyPrompt(entry: PublicApiEntry) {
    await navigator.clipboard.writeText(prompt(entry));
    toast("ok", `${entry.name}: prompt copied. Paste it in a chat.`);
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-center gap-3 border-b border-line px-5 py-3">
        <div className="min-w-0 flex-1">
          <h1 className="text-sm font-semibold text-slate-100">Public APIs</h1>
          <div className="truncate text-label text-slate-500">
            {catalog
              ? `${catalog.entries.length} APIs across ${categories.length} categories, updated ${ago(catalog.fetched_at)}. Source: `
              : "The curated free-API list, cached here and searchable by agents. Source: "}
            <ExternalLink href={catalog?.source_repo ?? "https://github.com/public-apis/public-apis"}>
              public-apis
            </ExternalLink>
          </div>
        </div>
        <Button
          size="sm"
          busy={refreshing}
          onClick={() => void load(true)}
          icon={<RefreshCw className="size-3.5" />}
        >
          Refresh from GitHub
        </Button>
      </div>

      <div className="flex flex-wrap items-center gap-2 border-b border-line px-5 py-2.5">
        <div className="flex min-w-56 flex-1 items-center gap-2 rounded-lg bg-card px-2 ring-1 ring-line">
          <Search className="size-3.5 text-slate-500" />
          <input
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="Search by name, description or category"
            className="h-8 min-w-0 flex-1 bg-transparent text-xs text-slate-100 outline-none placeholder:text-slate-600"
          />
        </div>
        <select
          value={category}
          onChange={(e) => setCategory(e.target.value)}
          className="h-8 rounded-lg border border-line bg-card px-2 text-xs text-slate-300 outline-none"
          aria-label="Category"
        >
          <option value="">All categories ({categories.length})</option>
          {categories.map(([c, n]) => (
            <option key={c} value={c}>
              {c} ({n})
            </option>
          ))}
        </select>
        <select
          value={auth}
          onChange={(e) => setAuth(e.target.value)}
          className="h-8 rounded-lg border border-line bg-card px-2 text-xs text-slate-300 outline-none"
          aria-label="Authentication"
        >
          <option value="">Any auth</option>
          {auths.map((a) => (
            <option key={a} value={a}>
              {a}
            </option>
          ))}
        </select>
        <label className="flex items-center gap-1.5 text-xs text-slate-400">
          <input
            type="checkbox"
            checked={httpsOnly}
            onChange={(e) => setHttpsOnly(e.target.checked)}
            className="size-3.5 rounded border-line bg-canvas accent-emerald-500"
          />
          HTTPS only
        </label>
        <span className="ml-auto text-label text-slate-500">
          {shown.length} match{shown.length === 1 ? "" : "es"}
        </span>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
        {loading && !catalog && <Loader2 className="mx-auto mt-8 size-5 animate-spin text-slate-500" />}
        {!loading && error && !catalog && (
          <Card className="mx-auto max-w-2xl p-5">
            <div className="mb-1 flex items-center gap-2 text-sm font-semibold text-slate-100">
              <Database className="size-4 text-amber-300" /> The catalog is not cached yet
            </div>
            <p className="text-small leading-relaxed text-slate-400">{error}</p>
            <Button className="mt-3" size="sm" busy={refreshing} onClick={() => void load(true)} icon={<RefreshCw className="size-3.5" />}>
              Fetch from GitHub
            </Button>
          </Card>
        )}
        {!loading && error && catalog && (
          <div className="mx-auto mb-3 flex max-w-5xl items-center justify-between gap-3 rounded-lg border border-amber-500/25 bg-amber-500/10 px-3 py-2 text-small text-amber-200">
            <span>Refresh failed: {error}. Showing the cached catalog.</span>
            <Button size="sm" variant="ghost" onClick={() => void load(true)}>Retry</Button>
          </div>
        )}
        {!loading && shown.length === 0 && (!error || catalog) && (
          <Empty icon={<Database className="size-5" />} title="No APIs match" hint="Clear the filters or search a different word." />
        )}
        {!loading && shown.length > 0 && (          <div className="mx-auto max-w-5xl space-y-1.5">
            {shown.slice(0, SHOWN).map((e) => (
              <div key={`${e.category}:${e.link}`} className="flex items-start gap-3 rounded-lg border border-line bg-card px-3 py-2.5">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <ExternalLink href={e.link} className="text-body-sm font-medium">
                      {e.name}
                    </ExternalLink>
                    <Badge className="bg-white/5 text-slate-400 ring-white/10">{e.category}</Badge>
                    <Badge className={authTone(e.auth)}>{e.auth === "No" ? "no key" : e.auth}</Badge>
                    <Badge className={e.https ? "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25" : "bg-red-500/10 text-red-300 ring-red-500/25"}>
                      {e.https ? "HTTPS" : "no HTTPS"}
                    </Badge>
                    <Badge className={corsTone(e.cors)}>CORS {e.cors.toLowerCase()}</Badge>
                  </div>
                  <div className="mt-0.5 text-caption leading-relaxed text-slate-500">{e.description}</div>
                </div>
                <div className="flex shrink-0 items-center gap-1">
                  <Button
                    size="sm"
                    variant="ghost"
                    title="Copy a prompt that asks an agent to wire this API in"
                    onClick={() => void copyPrompt(e)}
                    icon={<ClipboardCopy className="size-3.5" />}
                  />
                  <Button
                    size="sm"
                    variant="ghost"
                    title="Open the API home page in the browser"
                    onClick={() => void studio.os.openExternal(e.link).catch((err: unknown) => toast("error", errorText(err)))}
                    icon={<ArrowUpRight className="size-3.5" />}
                  />
                </div>
              </div>
            ))}
            {shown.length > SHOWN && (
              <div className="py-2 text-center text-small text-slate-500">
                Showing the first {SHOWN} of {shown.length}. Narrow the search to see the rest.
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
