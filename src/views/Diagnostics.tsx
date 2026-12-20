import { AlertTriangle, Check, CircleDot, FileText, FolderOpen, Loader2, Play, RefreshCw, Wrench, X } from "lucide-react";
import { useCallback, useEffect, useState, type ReactNode } from "react";
import { api, errorText, events, type BootReport, type BootStep, type EnvRepairReport, type HermesStatus, type StackStatus } from "../lib/api";
import { attentionItems } from "../lib/attention";
import { useToast } from "../components/Toasts";
import { Badge, Button, Card, Empty } from "../components/ui";

const TONE: Record<string, { icon: ReactNode; text: string; badge: string }> = {
  ok: { icon: <Check className="size-3.5" />, text: "text-emerald-300", badge: "bg-emerald-500/10 text-emerald-300 ring-emerald-500/25" },
  repaired: { icon: <Wrench className="size-3.5" />, text: "text-sky-300", badge: "bg-sky-500/10 text-sky-300 ring-sky-500/25" },
  warn: { icon: <AlertTriangle className="size-3.5" />, text: "text-amber-300", badge: "bg-amber-500/10 text-amber-300 ring-amber-500/25" },
  failed: { icon: <X className="size-3.5" />, text: "text-red-300", badge: "bg-red-500/10 text-red-300 ring-red-500/25" },
  skipped: { icon: <CircleDot className="size-3.5" />, text: "text-slate-500", badge: "bg-white/5 text-slate-400 ring-white/10" },
};

const REPAIR_BADGE: Record<string, string> = {
  repaired: TONE.repaired.badge,
  deferred: TONE.warn.badge,
  needs_you: TONE.failed.badge,
};

const AREA_LABEL: Record<string, string> = {
  "hermes-marker": "Hermes update lease",
  "ide-plugin": "Antigravity plugin",
};

/**
 * Diagnostics: the startup report, the crash log, and the two log files this app writes.
 * This is the screen that answers "why did it not start" without a terminal.
 */
export function Diagnostics({
  stack,
  hermes,
  onFix,
  onRefreshStatus,
}: {
  stack: StackStatus | null;
  hermes: HermesStatus | null;
  onFix: (view: string) => void;
  onRefreshStatus: () => Promise<void>;
}) {
  const toast = useToast();
  const [report, setReport] = useState<BootReport | null>(null);
  const [reportLoading, setReportLoading] = useState(true);
  const [reportErr, setReportErr] = useState<string | null>(null);
  const [running, setRunning] = useState(false);
  const [checking, setChecking] = useState(false);
  const [logName, setLogName] = useState<"boot.log" | "crash.log">("boot.log");
  const [log, setLog] = useState<string>("");
  const [logQuery, setLogQuery] = useState("");
  const [loadingLog, setLoadingLog] = useState(false);
  const [repair, setRepair] = useState<EnvRepairReport | null>(null);
  const [repairErr, setRepairErr] = useState<string | null>(null);
  const [repairing, setRepairing] = useState(false);
  const attention = attentionItems(stack, hermes);

  const loadLog = useCallback(
    async (name: "boot.log" | "crash.log") => {
      setLoadingLog(true);
      try {
        setLog(await api.bootReadLog(name));
      } catch (e) {
        setLog(`No ${name} yet. ${errorText(e)}`);
      } finally {
        setLoadingLog(false);
      }
    },
    [],
  );

  const loadReport = useCallback(async () => {
    setReportLoading(true);
    try {
      setReport(await api.bootSnapshot());
      setReportErr(null);
    } catch (e) {
      setReportErr(errorText(e));
      toast("error", errorText(e));
    } finally {
      setReportLoading(false);
    }
  }, [toast]);

  const loadRepair = useCallback(() => {
    api
      .envRepairStatus()
      .then((r) => {
        setRepair(r);
        setRepairErr(null);
      })
      .catch((e) => setRepairErr(errorText(e)));
  }, []);

  useEffect(() => {
    void loadReport();
    void loadRepair();
    void loadLog("boot.log");
  }, [loadLog, loadRepair, loadReport, toast]);

  useEffect(() => {
    let stop: (() => void) | undefined;
    let gone = false;
    void events.envRepair(setRepair).then((un) => {
      if (gone) un();
      else stop = un;
    });
    return () => {
      gone = true;
      stop?.();
    };
  }, []);

  async function recheck() {
    setChecking(true);
    try {
      await onRefreshStatus();
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setChecking(false);
    }
  }

  async function rerun() {
    setRunning(true);
    try {
      const r = await api.bootRun();
      setReport(r);
      setReportErr(null);
      await onRefreshStatus();
      toast(r.summary.failed > 0 ? "error" : r.summary.warn > 0 ? "info" : "ok", `Checks finished in ${r.elapsed_ms} ms`);
      void loadLog(logName);
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setRunning(false);
    }
  }

  async function openLogs() {
    try {
      toast("ok", `Opened ${await api.bootOpenLogs()}`);
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  async function repairNow() {
    setRepairing(true);
    try {
      const r = await api.envRepairRunNow();
      setRepair(r);
      toast(r.needsYou > 0 ? "error" : r.repaired > 0 ? "ok" : "info", `Repair pass: ${r.repaired} repaired, ${r.deferred} waiting, ${r.needsYou} need a decision`);
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setRepairing(false);
    }
  }

  const steps: BootStep[] = report?.steps ?? [];
  const problems = steps.filter((s) => s.status === "warn" || s.status === "failed");
  const logLines = log ? log.split("\n") : [];
  const q = logQuery.trim().toLowerCase();
  const shownLines = q ? logLines.filter((l) => l.toLowerCase().includes(q)) : logLines;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex items-end justify-between px-6 pt-5">
        <div>
          <h1 className="text-lg font-semibold text-slate-100">Diagnostics</h1>
          <p className="text-xs text-muted">
            What happened at startup, what was repaired, and the logs. No terminal needed.
          </p>
        </div>
        <div className="flex gap-2">
          <Button onClick={() => void rerun()} busy={running} icon={<Play className="size-4" />}>
            Re-run checks
          </Button>
          <Button variant="ghost" onClick={() => void openLogs()} icon={<FolderOpen className="size-4" />}>
            Logs folder
          </Button>
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-6 pb-8 pt-4">
        <Card className="mb-4 overflow-hidden">
          <div className="flex flex-wrap items-center gap-3 border-b border-line px-5 py-2.5">
            <div className="min-w-0 flex-1">
              <div className="text-label font-semibold uppercase tracking-wide text-slate-500">System checks</div>
              <div className="mt-0.5 text-small text-slate-500">
                {stack
                  ? `${stack.connected} of ${stack.total} pillars connected. These are the live checks behind the top-bar count.`
                  : "Checking the live stack."}
              </div>
            </div>
            {stack && attention.length > 0 && (
              <Badge className={TONE.warn.badge}>{attention.length} need attention</Badge>
            )}
            {stack && attention.length === 0 && <Badge className={TONE.ok.badge}>All clear</Badge>}
            <Button size="sm" variant="ghost" busy={checking} onClick={() => void recheck()} icon={<RefreshCw className="size-3.5" />}>
              Re-check
            </Button>
          </div>
          {attention.length > 0 ? (
            <div className="divide-y divide-line/60">
              {attention.map((item) => (
                <div key={item.key} className="flex items-start gap-3 px-5 py-2.5">
                  <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-amber-300" />
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-body text-slate-200">{item.label}</span>
                      {item.pillar && <span className="text-label text-slate-500">{item.pillar}</span>}
                    </div>
                    <div className="mt-0.5 break-words text-small leading-relaxed text-amber-100/80">{item.detail}</div>
                  </div>
                  <Button size="sm" variant="primary" onClick={() => onFix(item.fix)}>
                    Fix in Setup
                  </Button>
                </div>
              ))}
            </div>
          ) : (
            <div className="px-5 py-3 text-small text-slate-500">
              {stack ? "Every required check passes." : "The live stack check has not finished yet."}
            </div>
          )}
        </Card>

        {!report &&
          (reportErr ? (
            <Card className="flex items-center justify-between gap-3 p-4 text-small text-amber-200">
              <span>The startup report could not be read: {reportErr}</span>
              <Button size="sm" onClick={() => void loadReport()}>
                Retry
              </Button>
            </Card>
          ) : (
            <Empty
              icon={reportLoading ? <Loader2 className="size-5 animate-spin" /> : undefined}
              title={reportLoading ? "Reading the startup report" : "No startup report yet"}
              hint={reportLoading ? "The checks from the last startup load here." : "Press Re-run checks to run them now."}
            />
          ))}

        {report && (
          <>
            <Card className="mb-4 flex flex-wrap items-center gap-4 px-5 py-4">
              <div className="min-w-0 flex-1">
                <div className="text-label uppercase tracking-wide text-slate-500">Last run</div>
                <div className="text-sm font-semibold text-slate-100">
                  v{report.app_version} in {report.elapsed_ms} ms
                </div>
                <div className="text-label text-slate-500">
                  {report.started_at} · vault {report.vault}
                </div>
              </div>
              <div className="flex flex-wrap gap-1.5">
                <Badge className={TONE.ok.badge}>{report.summary.ok} ok</Badge>
                {report.summary.repaired > 0 && <Badge className={TONE.repaired.badge}>{report.summary.repaired} repaired</Badge>}
                {report.summary.warn > 0 && <Badge className={TONE.warn.badge}>{report.summary.warn} warning</Badge>}
                {report.summary.failed > 0 && <Badge className={TONE.failed.badge}>{report.summary.failed} failed</Badge>}
              </div>
            </Card>

            {report.previous_crash && (
              <Card className="mb-4 border-amber-500/30 px-5 py-3">
                <div className="text-label font-semibold uppercase tracking-wide text-amber-300">Last session ended with an error</div>
                <div className="mt-1 font-mono text-small leading-relaxed text-amber-100/80">{report.previous_crash}</div>
              </Card>
            )}

            <Card className="mb-4 overflow-hidden">
              <div className="border-b border-line px-5 py-2.5 text-label font-semibold uppercase tracking-wide text-slate-500">Startup checks</div>
              <div className="divide-y divide-line/60">
                {steps.map((s) => {
                  const tone = TONE[s.status] ?? TONE.skipped;
                  return (
                    <div key={s.id} className="flex items-start gap-3 px-5 py-2.5">
                      <span className={`mt-0.5 shrink-0 ${tone.text}`}>{tone.icon}</span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <span className="text-body text-slate-200">{s.label}</span>
                          <Badge className={tone.badge}>{s.status}</Badge>
                        </div>
                        <div className="mt-0.5 break-words text-small leading-relaxed text-slate-500">{s.detail}</div>
                      </div>
                      <span className="shrink-0 tabular-nums text-label text-slate-600">{s.ms} ms</span>
                      {s.fix_view && (
                        <Button size="sm" variant="ghost" onClick={() => onFix(s.fix_view as string)}>
                          Fix
                        </Button>
                      )}
                    </div>
                  );
                })}
              </div>
            </Card>

            {problems.length > 0 && (
              <div className="mb-4 rounded-lg bg-amber-500/10 px-4 py-3 text-ui text-amber-200 ring-1 ring-amber-500/25">
                Warnings never block startup. Safe repairs (folders, database, PATH, vault structure) run automatically; configuration, installs and sign-ins are left to you.
              </div>
            )}
          </>
        )}

        <Card className="mb-4 overflow-hidden">
          <div className="flex items-center gap-3 border-b border-line px-5 py-2.5">
            <div className="min-w-0 flex-1">
              <div className="text-label font-semibold uppercase tracking-wide text-slate-500">External update state</div>
              <div className="mt-0.5 text-small text-slate-500">
                {repair
                  ? `Checked ${new Date(repair.at * 1000).toLocaleString()}`
                  : repairErr
                    ? "Repair status unavailable"
                    : "Stale Hermes update leases and Antigravity plugin drift. Runs every five minutes."}
              </div>
            </div>
            {repair && (
              <div className="flex flex-wrap gap-1.5">
                <Badge className={TONE.repaired.badge}>{repair.repaired} repaired</Badge>
                {repair.deferred > 0 && <Badge className={TONE.warn.badge}>{repair.deferred} waiting</Badge>}
                {repair.needsYou > 0 && <Badge className={TONE.failed.badge}>{repair.needsYou} need a decision</Badge>}
              </div>
            )}
            <Button size="sm" variant="ghost" onClick={() => void repairNow()} busy={repairing} icon={<Wrench className="size-3.5" />}>
              Repair now
            </Button>
          </div>
          {repair && repair.items.length > 0 ? (
            <div className="divide-y divide-line/60">
              {repair.items.map((item) => (
                <div key={`${item.area}:${item.target}`} className="flex items-start gap-3 px-5 py-2.5">
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="text-body text-slate-200">{AREA_LABEL[item.area] ?? item.area}</span>
                      <span className="font-mono text-label text-slate-400">{item.target}</span>
                      <Badge className={REPAIR_BADGE[item.state] ?? TONE.skipped.badge}>{item.state.replace("_", " ")}</Badge>
                    </div>
                    <div className="mt-0.5 break-words text-small leading-relaxed text-slate-500">{item.detail}</div>
                  </div>
                </div>
              ))}
            </div>
          ) : repairErr && !repair ? (
            <div className="flex items-center justify-between gap-3 px-5 py-3 text-small text-amber-300">
              <span>Repair status could not be read: {repairErr}</span>
              <button onClick={loadRepair} className="shrink-0 text-amber-200 underline hover:text-amber-100">
                Retry
              </button>
            </div>
          ) : (
            <div className="px-5 py-3 text-small text-slate-500">
              {repair ? "Nothing to repair: no stale leases and every plugin record matches its files." : "No repair pass yet."}
            </div>
          )}
        </Card>

        <Card className="overflow-hidden">
          <div className="flex items-center gap-2 border-b border-line px-4 py-2">
            <FileText className="size-3.5 text-slate-500" />
            {(["boot.log", "crash.log"] as const).map((n) => (
              <button
                key={n}
                onClick={() => {
                  setLogName(n);
                  void loadLog(n);
                }}
                className={`rounded-md px-2 py-1 font-mono text-label ${logName === n ? "bg-white/[0.07] text-slate-100" : "text-slate-500 hover:text-slate-300"}`}
              >
                {n}
              </button>
            ))}
            <div className="flex-1" />
            {q && (
              <span className="text-label text-slate-500">
                {shownLines.length} of {logLines.length}
              </span>
            )}
            <input
              value={logQuery}
              onChange={(e) => setLogQuery(e.target.value)}
              placeholder="Filter lines"
              aria-label="Filter log lines"
              className="h-7 w-40 rounded-md border border-line bg-canvas px-2 font-mono text-label text-slate-300 placeholder:text-slate-600"
            />
            {loadingLog && <Loader2 className="size-3.5 animate-spin text-slate-500" />}
            <button onClick={() => void loadLog(logName)} className="rounded-md px-2 py-1 text-label text-slate-400 hover:bg-white/5 hover:text-slate-200">
              Reload
            </button>
          </div>
          <pre className="max-h-[22rem] overflow-auto whitespace-pre-wrap break-words px-4 py-3 font-mono text-label leading-relaxed text-slate-400">
            {shownLines.length ? shownLines.join("\n") : q ? "No line matches." : "Empty."}
          </pre>
        </Card>
      </div>
    </div>
  );
}
