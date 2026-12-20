import { ArrowUpCircle, BellOff, Clock, X } from "lucide-react";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { errorText } from "../lib/api";
import { studio, studioEvents, type BackupManifest, type Product, type ProductUpdate, type UpdateJob, type UpdatePolicy, type UpdateProgress } from "../lib/studio";
import { ApprovalDeclined, useGuarded } from "./ApprovalProvider";
import { useToast } from "./Toasts";

interface UpdatesApi {
  products: ProductUpdate[];
  checkedAt: number | null;
  checking: boolean;
  checkError: string | null;
  check: () => Promise<void>;
  apply: (p: Product) => Promise<void>;
  skip: (p: ProductUpdate) => Promise<void>;
  snooze: (p: Product, hours: number) => Promise<void>;
  clear: (p: Product) => Promise<void>;
  rollback: (b: BackupManifest) => Promise<void>;
  backups: BackupManifest[];
  backupsError: string | null;
  reloadBackups: () => void;
  jobs: UpdateJob[];
  jobsError: string | null;
  log: UpdateProgress[];
  busy: Product | null;
  alerts: ProductUpdate[];
  policy: UpdatePolicy | null;
  policyError: string | null;
  reloadPolicy: () => void;
  setPolicy: (p: UpdatePolicy) => Promise<void>;
}

const Ctx = createContext<UpdatesApi | null>(null);

export function useUpdates(): UpdatesApi {
  const v = useContext(Ctx);
  if (!v) throw new Error("useUpdates outside UpdatesProvider");
  return v;
}

export function UpdatesProvider({ children }: { children: ReactNode }) {
  const toast = useToast();
  const guarded = useGuarded();
  const [products, setProducts] = useState<ProductUpdate[]>([]);
  const [checkedAt, setCheckedAt] = useState<number | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkError, setCheckError] = useState<string | null>(null);
  const [backups, setBackups] = useState<BackupManifest[]>([]);
  const [backupsError, setBackupsError] = useState<string | null>(null);
  const [jobs, setJobs] = useState<UpdateJob[]>([]);
  const [jobsError, setJobsError] = useState<string | null>(null);
  const [log, setLog] = useState<UpdateProgress[]>([]);
  const [busy, setBusy] = useState<Product | null>(null);
  const [policy, setPolicyState] = useState<UpdatePolicy | null>(null);
  const [policyError, setPolicyError] = useState<string | null>(null);
  const lastCheck = useRef(0);
  const checkingRef = useRef(false);
  const checkRef = useRef<() => Promise<void>>(async () => undefined);

  const loadBackups = useCallback(() => {
    studio.updates
      .backups()
      .then((list) => {
        setBackups(list);
        setBackupsError(null);
      })
      .catch((e) => setBackupsError(errorText(e)));
  }, []);

  const loadPolicy = useCallback(() => {
    studio.updates
      .policy()
      .then((p) => {
        setPolicyState(p);
        setPolicyError(null);
      })
      .catch((e) => setPolicyError(errorText(e)));
  }, []);

  const check = useCallback(async () => {
    checkingRef.current = true;
    setChecking(true);
    try {
      const r = await studio.updates.check();
      setProducts(r.products);
      setCheckedAt(r.checked_at);
      setCheckError(null);
      lastCheck.current = Date.now();
    } catch (e) {
      setCheckError(errorText(e));
      toast("error", `Update check failed: ${errorText(e)}`);
    } finally {
      checkingRef.current = false;
      setChecking(false);
    }
  }, [toast]);
  checkRef.current = check;

  useEffect(() => {
    void studio.updates
      .last()
      .then((r) => {
        if (r && r.products.length) {
          setProducts(r.products);
          if (r.checked_at) {
            setCheckedAt(r.checked_at);
            lastCheck.current = Math.max(lastCheck.current, r.checked_at * 1000);
          }
        }
      })
      .catch((e) => setCheckError(errorText(e)));
    loadBackups();
    void studio.updates
      .jobs()
      .then((list) => {
        setJobs(list);
        setJobsError(null);
        const running = list.find((j) => j.state === "running");
        if (running) {
          setBusy(running.product);
          setLog(
            running.lines.map((l) => ({
              job: running.id,
              product: running.product,
              level: l.level as UpdateProgress["level"],
              line: l.line,
              done: false,
            })),
          );
        }
      })
      .catch((e) => setJobsError(errorText(e)));
    const un3 = studioEvents.updateJob((j) => {
      setJobs((list) => [j, ...list.filter((x) => x.id !== j.id)]);
    });
    const un1 = studioEvents.updates((r) => {
      setProducts(r.products);
      setCheckedAt(r.checked_at);
    });
    const un2 = studioEvents.updateProgress((e) => {
      setLog((l) => [...l.slice(-1500), e]);
      if (e.done) {
        setBusy(null);
        toast(e.ok ? "ok" : "error", e.line);
        loadBackups();
        void check();
      }
    });
    loadPolicy();
    // A window that has been in the background hears about a release soon after it is looked at,
    // but a focus cannot spend the anonymous GitHub quota more than once every 10 minutes.
    const focus = () => {
      if (checkingRef.current || Date.now() - lastCheck.current < 10 * 60_000) return;
      void checkRef.current();
    };
    window.addEventListener("focus", focus);
    return () => {
      window.removeEventListener("focus", focus);
      void un1.then((f) => f());
      void un2.then((f) => f());
      void un3.then((f) => f());
    };
  }, [check, loadBackups, loadPolicy, toast]);

  const apply = useCallback(
    async (p: Product) => {
      try {
        setLog([]);
        setBusy(p);
        await studio.updates.apply(p);
      } catch (e) {
        setBusy(null);
        toast("error", errorText(e));
      }
    },
    [toast],
  );

  const setPolicy = useCallback(
    async (p: UpdatePolicy) => {
      try {
        await studio.updates.setPolicy(p);
        setPolicyState(p);
        setPolicyError(null);
        toast("ok", p === "off" ? "Updates wait for your click." : p === "all" ? "Everything updates itself at the check." : "The CLI tools update themselves at the check; Studio waits for your click.");
      } catch (e) {
        toast("error", errorText(e));
      }
    },
    [toast],
  );

  const rollback = useCallback(
    async (b: BackupManifest) => {
      try {
        setLog([]);
        setBusy(b.product);
        await guarded((a) => studio.updates.rollback(b.id, a));
      } catch (e) {
        setBusy(null);
        if (!(e instanceof ApprovalDeclined)) toast("error", errorText(e));
      }
    },
    [guarded, toast],
  );

  const skip = useCallback(
    async (p: ProductUpdate) => {
      const version = p.latest ?? p.pending_key;
      if (!version) {
        toast("error", `${p.label} has no pending version to skip. Check again first.`);
        return;
      }
      try {
        await studio.updates.skip(p.product, version);
      } catch (e) {
        toast("error", errorText(e));
        return;
      }
      setProducts((list) => list.map((x) => (x.product === p.product ? { ...x, skipped: true, alert: false } : x)));
      toast("info", p.latest ? `${p.label} ${p.latest} skipped. You will be told about the next version.` : `${p.label} skipped. You will be told when the pending set changes.`);
    },
    [toast],
  );

  const snooze = useCallback(
    async (p: Product, hours: number) => {
      try {
        const until = await studio.updates.snooze(p, hours);
        setProducts((list) => list.map((x) => (x.product === p ? { ...x, snoozed_until: until, alert: false } : x)));
      } catch (e) {
        toast("error", errorText(e));
      }
    },
    [toast],
  );

  const clear = useCallback(
    async (p: Product) => {
      await studio.updates.clear(p).catch((e) => toast("error", errorText(e)));
      await check();
    },
    [check, toast],
  );

  const alerts = useMemo(() => products.filter((p) => p.alert), [products]);

  return (
    <Ctx.Provider value={{ products, checkedAt, checking, checkError, check, apply, skip, snooze, clear, rollback, backups, backupsError, reloadBackups: loadBackups, jobs, jobsError, log, busy, alerts, policy, policyError, reloadPolicy: loadPolicy, setPolicy }}>{children}</Ctx.Provider>
  );
}

/** The in-app alert shown above every view while an update is waiting. */
export function UpdateBanner({ onOpen }: { onOpen: () => void }) {
  const u = useUpdates();
  const [hidden, setHidden] = useState<string>("");
  const first = u.alerts[0];
  const key = u.alerts.map((a) => `${a.product}@${a.latest ?? a.pending_key ?? ""}`).join(",");
  if (!first || hidden === key) return null;
  const more = u.alerts.length - 1;
  return (
    <div className="flex shrink-0 items-center gap-3 border-b border-emerald-500/20 bg-emerald-500/[0.07] px-5 py-2 text-xs" role="status">
      <ArrowUpCircle className="size-4 shrink-0 text-emerald-300" />
      <div className="min-w-0 flex-1 truncate text-slate-200">
        <span className="font-semibold text-emerald-200">
          {first.latest ? `${first.label} ${first.latest}` : first.label}
        </span>{" "}
        {first.latest ? `is available (you have ${first.current ?? "an older version"}).` : "has pending updates."}{" "}
        <span className="text-slate-400">{first.changelog?.highlights[0] ?? first.detail}</span>
        {more > 0 && <span className="text-slate-400"> Plus {more} more.</span>}
      </div>
      <button onClick={onOpen} className="rounded-md bg-emerald-500 px-2.5 py-1 font-semibold text-emerald-950 hover:bg-emerald-400" title="Open the Update Center to read the changes and update">
        Review update
      </button>
      <button onClick={() => void u.snooze(first.product, 24)} className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-slate-300 hover:bg-white/5" title="Hide this alert for 24 hours">
        <Clock className="size-3.5" /> Remind me later
      </button>
      <button onClick={() => void u.skip(first)} className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-slate-300 hover:bg-white/5" title="Do not alert again for this version">
        <BellOff className="size-3.5" /> Skip this version
      </button>
      <button onClick={() => setHidden(key)} className="rounded p-1 text-slate-500 hover:bg-white/5 hover:text-slate-200" title="Hide until next launch" aria-label="Dismiss">
        <X className="size-3.5" />
      </button>
    </div>
  );
}
