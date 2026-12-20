import { ArchiveRestore, BellOff, CheckCircle2, Clock, ExternalLink as ExternalIcon, HelpCircle, Loader2, RefreshCw, TriangleAlert, Undo2, XCircle } from "lucide-react";
import { useState } from "react";
import { Badge, Button, Card, ExternalLink } from "../components/ui";
import { useUpdates } from "../components/Updates";
import { useCli } from "../components/CliDrawer";
import type { BackupManifest, ProductUpdate, UpdateComponent, UpdateJob, UpdatePolicy } from "../lib/studio";

function componentPending(c: UpdateComponent): boolean {
  return c.pending ?? c.note !== "Up to date";
}

function when(ts: number | null | undefined) {
  if (!ts) return "never";
  return new Date(ts * 1000).toLocaleString();
}

function StateBadge({ p }: { p: ProductUpdate }) {
  if (p.state === "available") return <Badge className="bg-emerald-500/10 text-emerald-300 ring-emerald-500/30">Update available</Badge>;
  if (p.state === "up_to_date") return <Badge className="bg-white/5 text-slate-300 ring-white/10">Up to date</Badge>;
  if (p.state === "not_installed") return <Badge className="bg-white/5 text-slate-400 ring-white/10">Not installed</Badge>;
  return <Badge className="bg-amber-500/10 text-amber-300 ring-amber-500/30">Could not check</Badge>;
}

function ProductCard({ p }: { p: ProductUpdate }) {
  const u = useUpdates();
  const [open, setOpen] = useState(p.state === "available");
  const cl = p.changelog;
  return (
    <Card className="p-5">
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h3 className="text-sm font-semibold text-slate-100">{p.label}</h3>
            <StateBadge p={p} />
            {p.skipped && <Badge className="bg-white/5 text-slate-400 ring-white/10">{p.latest ? `Skipped ${p.latest}` : "Skipped"}</Badge>}
            {p.snoozed_until && <Badge className="bg-white/5 text-slate-400 ring-white/10">Reminding {when(p.snoozed_until)}</Badge>}
          </div>
          {(p.current || p.latest) && (
            <div className="mt-1 text-xs text-slate-400">
              {p.current && (
                <>
                  Installed <span className="font-mono text-slate-200">{p.current}</span>
                </>
              )}
              {p.current && p.latest && " · "}
              {p.latest && (
                <>
                  latest <span className="font-mono text-slate-200">{p.latest}</span>
                </>
              )}
            </div>
          )}
          <div className="mt-1 text-label text-slate-500">{p.detail}</div>
        </div>
        <div className="flex shrink-0 flex-wrap justify-end gap-1.5">
          {p.state === "available" && (
            <>
              <Button size="sm" variant="primary" busy={u.busy === p.product} disabled={!p.can_update || u.busy !== null} onClick={() => void u.apply(p.product)} title={p.update_note}>
                Update
              </Button>
              <Button size="sm" icon={<BellOff className="size-3.5" />} onClick={() => void u.skip(p)} title="Do not alert again for this version">
                Skip this version
              </Button>
              <Button size="sm" icon={<Clock className="size-3.5" />} onClick={() => void u.snooze(p.product, 24)} title="Hide the alert for 24 hours">
                Remind me later
              </Button>
            </>
          )}
          {(p.skipped || p.snoozed_until) && (
            <Button size="sm" variant="ghost" onClick={() => void u.clear(p.product)} title="Forget the skip or reminder for this product">
              Reset
            </Button>
          )}
        </div>
      </div>
      <p className="mt-3 text-label leading-relaxed text-slate-500">{p.update_note}</p>
      {p.components && p.components.length > 0 && (
        <div className="mt-3 max-h-64 overflow-y-auto rounded-lg border border-line bg-canvas/60 px-3 py-2">
          <div className="mb-1 text-label font-semibold uppercase tracking-wide text-slate-500">
            {p.components.filter(componentPending).length} of {p.components.length} item{p.components.length === 1 ? "" : "s"} with updates
          </div>
          {p.components.map((c) => (
            <div key={c.name} className="flex items-baseline gap-2 py-0.5 text-xs">
              <span className={componentPending(c) ? "text-slate-200" : "text-slate-400"}>{c.name}</span>
              {(c.current || c.latest) && (
                <span className="font-mono text-label text-slate-500">
                  {c.current ?? "unknown"}
                  {c.latest && c.latest !== c.current ? ` -> ${c.latest}` : ""}
                </span>
              )}
              <span className={`ml-auto shrink-0 text-label ${componentPending(c) ? "text-amber-300" : "text-slate-600"}`}>{c.note}</span>
            </div>
          ))}
        </div>
      )}
      {cl && (
        <div className="mt-3 rounded-lg border border-line bg-canvas/60">
          <button onClick={() => setOpen((o) => !o)} className="flex w-full items-center justify-between px-3 py-2 text-left text-xs font-medium text-slate-200" aria-expanded={open}>
            <span>What changed{cl.versions.length ? ` (${cl.versions.join(", ")})` : ""}</span>
            <span className="text-slate-500">{open ? "Hide" : "Show"}</span>
          </button>
          {open && (
            <div className="space-y-3 border-t border-line px-3 py-3 text-xs">
              {cl.highlights.length > 0 && (
                <ul className="list-disc space-y-1 pl-4 text-slate-200">
                  {cl.highlights.map((h, i) => (
                    <li key={i}>{h}</li>
                  ))}
                </ul>
              )}
              {cl.groups.map((g) => (
                <div key={g.title}>
                  <div className="mb-1 text-label font-semibold uppercase tracking-wide text-slate-500">{g.title}</div>
                  <ul className="list-disc space-y-0.5 pl-4 text-slate-400">
                    {g.items.map((it, i) => (
                      <li key={i}>{it}</li>
                    ))}
                  </ul>
                </div>
              ))}
              {cl.url && (
                <ExternalLink href={cl.url} className="inline-flex items-center gap-1 no-underline">
                  Full release notes <ExternalIcon className="size-3" />
                </ExternalLink>
              )}
            </div>
          )}
        </div>
      )}
    </Card>
  );
}

function BackupRow({ b }: { b: BackupManifest }) {
  const u = useUpdates();
  const cli = useCli();
  const canRollback = ["hermes", "claude-code", "studio"].includes(b.product);
  return (
    <div className="flex items-start gap-3 border-b border-line px-4 py-3 last:border-0">
      <ArchiveRestore className="mt-0.5 size-4 shrink-0 text-slate-500" />
      <div className="min-w-0 flex-1 text-xs">
        <div className="text-slate-200">
          {b.product} <span className="font-mono">{b.from_version}</span> before updating to <span className="font-mono">{b.to_version}</span>
        </div>
        <div className="text-label text-slate-500">
          {when(b.created_at)}
          {b.hermes_commit && <> · commit {b.hermes_commit.slice(0, 10)}</>}
          {b.hermes_snapshot && <> · state snapshot {b.hermes_snapshot}</>}
        </div>
        <div className="text-label text-slate-500">{b.note}</div>
      </div>
      <div className="flex shrink-0 gap-1.5">
        {b.hermes_snapshot && (
          <Button
            size="sm"
            variant="ghost"
            title="Opens a Hermes terminal with the restore command typed in. Press Enter there to run it."
            onClick={() => {
              void cli.openPty({ profile: "hermes" }).then((t) => {
                if (t) window.setTimeout(() => cli.typeInto(t.id, `/snapshot restore ${b.hermes_snapshot}`), 4000);
              });
            }}
          >
            Restore state
          </Button>
        )}
        {canRollback && (
          <Button size="sm" icon={<Undo2 className="size-3.5" />} disabled={u.busy !== null} onClick={() => void u.rollback(b)} title={`Roll back to ${b.from_version}`}>
            Roll back
          </Button>
        )}
      </div>
    </div>
  );
}

function JobRow({ j }: { j: UpdateJob }) {
  const [open, setOpen] = useState(false);
  const u = useUpdates();
  const name = u.products.find((p) => p.product === j.product)?.label ?? j.product;
  const action = j.action === "update.rollback" ? "Rollback" : "Update";
  const took = j.finished_at ? Math.max(0, j.finished_at - j.started_at) : null;
  const last = j.lines[j.lines.length - 1]?.line ?? "";
  return (
    <div className="border-b border-line last:border-0">
      <button onClick={() => setOpen((o) => !o)} className="flex w-full items-center gap-2 px-4 py-2 text-left text-xs hover:bg-white/[0.02]" aria-expanded={open}>
        {j.state === "running" ? (
          <Loader2 className="size-3.5 shrink-0 animate-spin text-sky-300" />
        ) : j.state === "done" ? (
          <CheckCircle2 className="size-3.5 shrink-0 text-emerald-300" />
        ) : j.state === "partial" ? (
          <TriangleAlert className="size-3.5 shrink-0 text-amber-300" />
        ) : (
          <XCircle className="size-3.5 shrink-0 text-rose-300" />
        )}
        <span className="shrink-0 font-medium text-slate-200">
          {action} {name}
        </span>
        <span className="shrink-0 text-label text-slate-500">
          {when(j.started_at)}
          {took !== null ? ` · ${took}s` : ""}
        </span>
        <span className="min-w-0 flex-1 truncate text-right text-label text-slate-500">{last}</span>
      </button>
      {open && (
        <div className="max-h-56 overflow-y-auto border-t border-line bg-canvas/60 px-4 py-2 font-mono text-small leading-relaxed">
          {j.lines.length === 0 && <div className="text-slate-600">No output recorded.</div>}
          {j.lines.map((l, i) => (
            <div
              key={i}
              className={
                l.level === "error" ? "text-red-300" : l.level === "ok" ? "text-emerald-300" : l.level === "cmd" || l.level === "step" ? "text-sky-300" : l.level === "err" ? "text-amber-300/90" : "text-slate-300"
              }
            >
              {l.line || "\u00a0"}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export function UpdateCenter() {
  const u = useUpdates();
  const order = ["hermes", "claude-code", "antigravity", "qoder", "hermes-plugins", "studio"];
  const products = [...u.products].sort((a, b) => order.indexOf(a.product) - order.indexOf(b.product));
  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto max-w-4xl space-y-5 px-6 py-6">
        <div className="flex items-center gap-3">
          <div className="flex-1">
            <h1 className="text-lg font-semibold text-slate-100">Update Center</h1>
            <p className="text-xs text-slate-500">
              Hermes, Claude Code, the Antigravity and Qoder CLIs, every Hermes plugin and AgentOS Studio are checked at start, every 3 hours and when the window regains focus. Updates are backed up first where a rollback exists.
            </p>
            <div className="mt-2 flex flex-wrap items-center gap-2">
              <label htmlFor="update-policy" className="text-label text-slate-500">
                When an update is found
              </label>
              <select
                id="update-policy"
                value={u.policy ?? "cli"}
                disabled={u.policy === null}
                onChange={(e) => void u.setPolicy(e.target.value as UpdatePolicy)}
                className="h-7 rounded-lg border border-line bg-canvas px-2 text-label text-slate-300"
              >
                <option value="cli">The CLI tools update themselves; Studio waits for a click</option>
                <option value="all">Everything updates itself; Studio installs and restarts on its own</option>
                <option value="off">Nothing auto-applies; every product waits for a click</option>
              </select>
              {u.policyError && (
                <span className="flex items-center gap-1.5 text-label text-amber-300">
                  Update policy could not be read: {u.policyError}
                  <button onClick={u.reloadPolicy} className="text-amber-200 underline hover:text-amber-100">
                    Retry
                  </button>
                </span>
              )}
              {u.checkedAt && (
                <span className="text-label text-slate-600">
                  as of {new Date(u.checkedAt * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })}
                </span>
              )}
            </div>
          </div>
          <Button icon={u.checking ? <Loader2 className="size-4 animate-spin" /> : <RefreshCw className="size-4" />} disabled={u.checking} onClick={() => void u.check()} title="Check every tool now">
            Check now
          </Button>
        </div>
        {u.checkError && (
          <div className="flex items-center justify-between gap-3 rounded-lg bg-amber-500/[0.06] px-3 py-2 text-small text-amber-200 ring-1 ring-amber-500/25">
            <span>{u.products.length > 0 ? "Check failed; showing the last known versions" : "The update check failed"}: {u.checkError}</span>
            <Button size="sm" variant="ghost" disabled={u.checking} onClick={() => void u.check()}>Retry</Button>
          </div>
        )}
        {products.length === 0 && (
          <Card className="flex items-center gap-3 p-5 text-xs text-slate-400">
            {u.checking ? <Loader2 className="size-4 animate-spin" /> : <HelpCircle className="size-4" />}
            {u.checking ? "Checking versions..." : u.checkError ? "No check has succeeded yet. Fix the error above, then press Check now." : "No check has run yet. Press Check now."}
          </Card>
        )}
        {products.map((p) => (
          <ProductCard key={p.product} p={p} />
        ))}

        {u.log.length > 0 && (
          <Card className="p-0">
            <div className="flex items-center gap-2 border-b border-line px-4 py-2 text-xs font-medium text-slate-200">
              {u.busy ? <Loader2 className="size-3.5 animate-spin" /> : <CheckCircle2 className="size-3.5 text-emerald-300" />}
              Progress
            </div>
            <div className="max-h-80 overflow-y-auto px-4 py-2 font-mono text-small leading-relaxed">
              {u.log.map((l, i) => (
                <div
                  key={i}
                  className={
                    l.level === "error" ? "text-red-300" : l.level === "ok" ? "text-emerald-300" : l.level === "cmd" || l.level === "step" ? "text-sky-300" : l.level === "err" ? "text-amber-300/90" : "text-slate-300"
                  }
                >
                  {l.line || "\u00a0"}
                </div>
              ))}
            </div>
          </Card>
        )}

        {u.jobsError && (
          <div className="rounded-lg bg-amber-500/[0.06] px-3 py-2 text-small text-amber-200 ring-1 ring-amber-500/25">
            Recent update jobs could not be read: {u.jobsError}
          </div>
        )}
        {u.jobs.length > 0 && (
          <Card className="p-0">
            <div className="border-b border-line px-4 py-2 text-xs font-medium text-slate-200">Recent jobs</div>
            <div className="max-h-72 overflow-y-auto">
              {u.jobs.slice(0, 10).map((j) => (
                <JobRow key={j.id} j={j} />
              ))}
            </div>
          </Card>
        )}

        <Card className="p-0">
          <div className="border-b border-line px-4 py-3">
            <h2 className="text-sm font-semibold text-slate-100">Backups and rollback</h2>
            <p className="text-label text-slate-500">Made automatically before every update. Rolling back asks for approval first.</p>
          </div>
          {u.backupsError && u.backups.length === 0 ? (
            <div className="flex items-center justify-between gap-3 px-4 py-4 text-small text-amber-200">
              <span>Backups could not be read: {u.backupsError}</span>
              <Button size="sm" variant="ghost" onClick={u.reloadBackups}>
                Retry
              </Button>
            </div>
          ) : u.backups.length === 0 ? (
            <div className="px-4 py-6 text-center text-xs text-slate-600">No backups yet. One is made the first time you update.</div>
          ) : (
            <>
              {u.backupsError && (
                <div className="flex items-center justify-between gap-3 border-b border-line px-4 py-2 text-small text-amber-200">
                  <span>Refresh failed; showing the last loaded backups: {u.backupsError}</span>
                  <button onClick={u.reloadBackups} className="shrink-0 text-amber-100 underline hover:text-amber-50">
                    Retry
                  </button>
                </div>
              )}
              {u.backups.map((b) => (
                <BackupRow key={`${b.product}/${b.id}`} b={b} />
              ))}
            </>
          )}
        </Card>
      </div>
    </div>
  );
}
