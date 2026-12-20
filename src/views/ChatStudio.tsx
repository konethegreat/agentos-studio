import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { Activity, ArrowUp, Brain, ChevronRight, ClipboardList, Cloud, Code2, FolderOpen, GitFork, GitPullRequest, Loader2, MessageSquarePlus, PanelLeft, Paperclip, Plug, Sparkles, Square, SquareTerminal, Stethoscope, Undo2, Workflow, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { api, errorText, events, type HermesStatus, type MemoryEntry, type RepoInfo, type Skill } from "../lib/api";
import { studio, type Folder, type OrgSnapshot, type PermissionOption, type PlacedChat } from "../lib/studio";
import { ApprovalDeclined, useGuarded } from "../components/ApprovalProvider";
import { WorkspaceTree } from "../components/WorkspaceTree";
import { applyEvent, forkPoint, fromHistory, newId, type ChatItem } from "../lib/chat";
import { basename } from "../lib/format";
import { useCli } from "../components/CliDrawer";
import { Markdown } from "../components/Markdown";
import { ProviderSwitcher } from "../components/ProviderSwitcher";
import { ToolCard } from "../components/ToolCard";
import { ChatEvidence, ToolEvidenceDialog } from "../components/ChatEvidence";
import { UsageBar } from "../components/UsageBar";
import { Modal } from "../components/ui";
import { useToast } from "../components/Toasts";
import { Guide, useGuides, useReportGuides } from "../components/Guides";
import { chatGuides } from "../lib/guides";
import { goTo } from "../lib/nav";
import { exploreFolder } from "../lib/explorer";

type Backend = "hermes" | "claude-code";

const SLASH = [
  { cmd: "/doctor", label: "doctor", icon: Stethoscope, hint: "Run hermes doctor in the terminal" },
  { cmd: "/mcp-test", label: "mcp-test", icon: Plug, hint: "Ping every MCP server and list its tools" },
  { cmd: "/delegate-to-kanban", label: "delegate-to-kanban", icon: Workflow, hint: "Queue the text as a task on the Agent Bus" },
  { cmd: "/sync-notion", label: "sync-notion", icon: Cloud, hint: "Have Hermes update your AgentOS Command Center in Notion" },
  { cmd: "/gh", label: "gh", icon: GitPullRequest, hint: "Run a GitHub CLI command in the terminal, for example /gh pr list" },
] as const;

/** Same text as org::context_preamble in Rust: the agent reads attached files itself. */
function contextPreamble(files: string[]) {
  if (!files.length) return "";
  return `Attached context files (read the ones relevant to this message with your file tools):\n${files.map((f) => `- ${f}`).join("\n")}\n\n`;
}

/** The prompt without the attachment preamble, so a forked draft does not carry it twice. */
function withoutPreamble(text: string) {
  const m = /^Attached context files \(read the ones relevant to this message with your file tools\):\n(?:- .*\n)*\n/.exec(text);
  return m ? text.slice(m[0].length) : text;
}

const STARTERS = [
  "Summarize what changed in this repository this week and what is left to do.",
  "Call agentos-hub fetch_pending_tasks and plan how to clear the queue.",
  "Search shared memory for our architecture decisions and explain them briefly.",
  "Review the README in this folder and suggest the three most valuable fixes.",
];

const SYNC_NOTION_PROMPT =
  "Sync my AgentOS state to Notion. 1) Call agentos-hub fetch_pending_tasks with agent_name all and search_shared_memory for 'release'. 2) Using the Notion MCP tools, find my page titled 'AgentOS Command Center' and append a short dated 'Status sync' section listing open tasks (id, title, assignee) and the latest release notes. Do not remove existing content. 3) Reply with what you changed.";

function ls<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v === null ? fallback : (JSON.parse(v) as T);
  } catch {
    return fallback;
  }
}

export type ChatIntent =
  | { kind: "open"; id: string; cwd: string; title: string; nonce: number }
  | { kind: "new"; cwd: string; projectSlug: string | null; parent: string | null; nonce: number };

export function ChatStudio({
  repos,
  hermes,
  home,
  intent,
  onStatusChanged,
  onOpenControl,
  incoming,
  active = true,
}: {
  repos: RepoInfo[];
  hermes: HermesStatus | null;
  home: string;
  /** Open a session, or start a branch with a known parent, from Projects. */
  intent: ChatIntent | null;
  onStatusChanged: () => void;
  onOpenControl: (tab: "providers" | "mcp") => void;
  /** A hand-off from another view: start a new chat with this draft (and folder). */
  incoming: { text: string; cwd?: string; nonce: number } | null;
  /** Whether the chat view is on screen; it stays mounted while hidden. */
  active?: boolean;
}) {
  const toast = useToast();
  const cli = useCli();
  const guarded = useGuarded();
  const [snapshot, setSnapshot] = useState<OrgSnapshot | null>(null);
  const [query, setQuery] = useState("");
  const [loadingList, setLoadingList] = useState(false);
  const [current, setCurrent] = useState<string | null>(null);
  const [claudeSession, setClaudeSession] = useState<string | null>(null);
  const [items, setItems] = useState<ChatItem[]>([]);
  const [workspaceOpen, setWorkspaceOpen] = useState(() => window.innerWidth >= 1024);
  const [evidenceOpen, setEvidenceOpen] = useState(() => window.innerWidth >= 1280);
  const workspaceToggle = useRef<HTMLButtonElement>(null);
  const evidenceToggle = useRef<HTMLButtonElement>(null);
  const closeWorkspace = () => { setWorkspaceOpen(false); workspaceToggle.current?.focus(); };
  const closeEvidence = () => { setEvidenceOpen(false); evidenceToggle.current?.focus(); };
  const [inspectedToolId, setInspectedToolId] = useState<string | null>(null);
  const inspectedTool = items.find((item) => item.kind === "tool" && item.id === inspectedToolId);
  const [loadingHistory, setLoadingHistory] = useState(false);
  const [streaming, setStreaming] = useState(false);
  // Plan mode: the turn runs as Hermes' /plan (read-only, writes .hermes/plans/), and the plan
  // only runs after the user approves it.
  const [planFirst, setPlanFirst] = useState<boolean>(() => ls<boolean>("chat-plan-first", false));
  const [plan, setPlan] = useState<{ path: string; body: string } | null>(null);
  const planTurn = useRef<{ since: number; cwd: string } | null>(null);
  const forceRun = useRef(false);
  useEffect(() => {
    localStorage.setItem("chat-plan-first", JSON.stringify(planFirst));
  }, [planFirst]);
  const [statusLine, setStatusLine] = useState("");
  const [backend, setBackend] = useState<Backend>(() => ls<Backend>("chat-backend", "hermes"));
  const [workingDir, setWorkingDir] = useState<string>(() => ls("chat-cwd", ""));
  const [draft, setDraft] = useState("");
  const [skills, setSkills] = useState<string[]>(() => ls<string[]>("chat-skills", []));
  const [skillList, setSkillList] = useState<Skill[] | null>(null);
  const [skillPicker, setSkillPicker] = useState(false);
  const [pendingBranch, setPendingBranch] = useState<{ parent: string; projectSlug: string | null; title: string } | null>(null);
  const pendingFolder = useRef<Folder | null>(null);
  const runRef = useRef<string | null>(null);
  const streamingRef = useRef(false);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const textarea = useRef<HTMLTextAreaElement>(null);

  const cwd = workingDir || home;

  // Signals for the contextual guides: how long the current reply has run, and how full the chat is.
  const guides = useGuides();
  const [usageSig, setUsageSig] = useState<{ contextPct: number | null; compacted: number } | null>(null);
  const [streamStart, setStreamStart] = useState<number | null>(null);
  const [permission, setPermission] = useState<{ requestId: string; title: string; options: PermissionOption[] } | null>(null);
  const [answering, setAnswering] = useState(false);
  const [nowTick, setNowTick] = useState(0);
  useEffect(() => {
    if (!streaming) {
      setStreamStart(null);
      return;
    }
    setStreamStart((s) => s ?? Date.now());
    const t = window.setInterval(() => setNowTick(Date.now()), 5000);
    return () => window.clearInterval(t);
  }, [streaming]);
  useEffect(() => { localStorage.setItem("chat-backend", JSON.stringify(backend)); }, [backend]);
  useEffect(() => {
    localStorage.setItem("chat-cwd", JSON.stringify(workingDir));
    if (workingDir) void api.setWorkingDir(workingDir).catch(() => undefined);
  }, [workingDir]);

  // The stored folder is not trusted: a saved System32 value would bypass the resolver entirely.
  // Ask Rust on every mount and overwrite whatever the browser remembered.
  useEffect(() => {
    void api
      .workingDirDefault()
      .then((d) => {
        if (d.path && d.path !== workingDir) {
          setWorkingDir(d.path);
          if (d.forbidden_process_cwd && d.source === "home") {
            toast("info", `Started in ${basename(d.path)}; the saved folder was a system directory.`);
          }
        }
      })
      .catch(() => undefined);
    // First mount only.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => { localStorage.setItem("chat-skills", JSON.stringify(skills)); }, [skills]);

  const loadSessions = useCallback(
    async (q = query) => {
      setLoadingList(true);
      try {
        setSnapshot(await studio.org.snapshot(q.trim().startsWith("#") ? null : q.trim() || null));
      } catch (e) {
        toast("error", errorText(e));
      } finally {
        setLoadingList(false);
      }
    },
    [query, toast],
  );

  useEffect(() => {
    const t = window.setTimeout(() => void loadSessions(query), 200);
    return () => window.clearTimeout(t);
  }, [query, loadSessions]);

  const backendRef = useRef(backend);
  backendRef.current = backend;
  const pendingRef = useRef(pendingBranch);
  pendingRef.current = pendingBranch;
  const [ledger, setLedger] = useState<MemoryEntry[]>([]);
  const pendingBranchRef = useRef(pendingBranch);
  pendingBranchRef.current = pendingBranch;
  const skillsRef = useRef(skills);
  skillsRef.current = skills;
  const reloadRef = useRef(loadSessions);
  reloadRef.current = loadSessions;

  useEffect(() => {
    if (backend === "hermes") void studio.chat.warm().catch(() => undefined);
  }, [backend]);

  useEffect(() => {
    void api.activeChat().then((id) => {
      if (id) {
        runRef.current = id;
        streamingRef.current = true;
        setStreaming(true);
        setStatusLine("A reply started earlier is still streaming");
      }
    });
  }, []);

  useEffect(() => {
    const un = events.chat((e) => {
      if (!streamingRef.current) return;
      if (runRef.current && e.run_id !== runRef.current) return;
      runRef.current = e.run_id;
      if ((e.kind === "status" || e.kind === "stderr") && e.text) setStatusLine(e.text);
      if (e.kind === "tool_start") setStatusLine(`Calling ${e.server ? `${e.server.replace(/_/g, "-")} / ` : ""}${e.tool_name}`);
      if (e.kind === "token") setStatusLine("Writing");
      if (e.kind === "permission_closed") {
        setPermission((p) => (p && p.requestId === e.tool_id ? null : p));
        return;
      }
      if (e.kind === "permission" && e.tool_id) {
        setPermission({ requestId: e.tool_id, title: e.text ?? "Hermes asks for permission", options: Array.isArray(e.input) ? (e.input as PermissionOption[]) : [] });
        setStatusLine("Waiting for your approval");
        return;
      }
      if ((e.kind === "session" || e.kind === "complete") && e.session_id) {
        if (backendRef.current === "hermes") {
          setCurrent(e.session_id);
          const f = pendingFolder.current;
          if (f) {
            pendingFolder.current = null;
            void studio.org.placeChat(e.session_id, f.id, null).catch(() => undefined);
          }
          const branch = pendingBranchRef.current;
          if (branch) {
            pendingBranchRef.current = null;
            void api
              .linkBranch(branch.parent, branch.projectSlug, branch.title || "Branch", e.session_id)
              .catch(() => undefined);
            setPendingBranch(null);
          }
          void api.setChatSkills(e.session_id, skillsRef.current).catch(() => undefined);
        } else setClaudeSession(e.session_id);
      }
      setItems((prev) => applyEvent(prev, e));
      if (e.kind === "complete") {
        setPermission(null);
        streamingRef.current = false;
        runRef.current = null;
        setStreaming(false);
        setStatusLine(e.stopped ? "Stopped" : e.duration_ms ? `Done in ${(e.duration_ms / 1000).toFixed(1)}s` : "Done");
        void reloadRef.current();
        const pt = planTurn.current;
        planTurn.current = null;
        if (pt && !e.stopped)
          void studio.plans
            .latest(pt.cwd, pt.since)
            .then((p) => (p ? setPlan({ path: p.path, body: p.body }) : setStatusLine("No plan file was written; the reply above is the answer")))
            .catch(() => undefined);
      }
    });
    return () => void un.then((f) => f());
  }, []);

  useEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [items]);

  useEffect(() => {
    const el = textarea.current;
    if (!el) return;
    el.style.height = "0px";
    el.style.height = `${Math.min(el.scrollHeight, 280)}px`;
  }, [draft]);

  async function openSession(s: PlacedChat) {
    if (streaming) return toast("info", "Wait for the reply to finish or press Stop");
    setCurrent(s.id);
    pendingFolder.current = null;
    setClaudeSession(null);
    setBackend("hermes");
    setLoadingHistory(true);
    setStatusLine("");
    try {
      setItems(fromHistory(await api.sessionMessages(s.id)));
      if (s.cwd && !workingDir) setWorkingDir(s.cwd);
      stick.current = true;
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setLoadingHistory(false);
    }
  }

  useEffect(() => {
    if (!incoming) return;
    if (streamingRef.current) {
      toast("info", "Wait for the reply to finish, then try again");
      return;
    }
    newChat();
    if (incoming.cwd) setWorkingDir(incoming.cwd);
    setDraft(incoming.text);
    window.setTimeout(() => textarea.current?.focus(), 30);
    // Only a new nonce starts a hand-off.
  }, [incoming?.nonce]);

  // Reload the ledger for this session shortly after a turn settles.
  useEffect(() => {
    if (!current) {
      setLedger([]);
      return;
    }
    const t = window.setTimeout(() => {
      void api.memoryLedger(current).then(setLedger).catch(() => undefined);
    }, 500);
    return () => window.clearTimeout(t);
  }, [current, items]);

  useEffect(() => {
    const onUse = (e: Event) => {
      const name = (e as CustomEvent<string>).detail;
      if (name) setSkills((cur) => (cur.includes(name) ? cur : [...cur, name]));
    };
    window.addEventListener("agentos:use-skill", onUse);
    return () => window.removeEventListener("agentos:use-skill", onUse);
  }, []);

  // Intents from Projects: open a session, or start a branch with a known parent.
  useEffect(() => {
    if (!intent) return;
    if (intent.kind === "open") {
      setWorkingDir(intent.cwd);
      setBackend("hermes");
      setCurrent(intent.id);
      setClaudeSession(null);
      setLoadingHistory(true);
      setStatusLine("");
      api
        .sessionMessages(intent.id)
        .then((m) => setItems(fromHistory(m)))
        .catch((e) => toast("error", errorText(e)))
        .finally(() => setLoadingHistory(false));
    } else {
      setWorkingDir(intent.cwd);
      setBackend("hermes");
      setCurrent(null);
      setClaudeSession(null);
      setItems([]);
      setStatusLine("");
      setPendingBranch(intent.parent ? { parent: intent.parent, projectSlug: intent.projectSlug, title: "" } : null);
      textarea.current?.focus();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [intent?.nonce]);

  function newChat(folder: Folder | null = null) {
    if (streaming) return toast("info", "Wait for the reply to finish or press Stop");
    pendingFolder.current = folder;
    if (folder?.path) setWorkingDir(folder.path);
    setCurrent(null);
    setClaudeSession(null);
    setItems([]);
    setStatusLine("");
    textarea.current?.focus();
  }

  async function send(text: string, overrideBackend?: Backend) {
    const prompt = text.trim();
    if (!prompt || streaming) return;
    const active = overrideBackend ?? backend;
    if (prompt.startsWith("/")) {
      const [cmd, ...rest] = prompt.split(/\s+/);
      if (SLASH.some((s) => s.cmd === cmd)) {
        setDraft("");
        return runSlash(cmd, rest.join(" "));
      }
    }
    setItems((prev) => [...prev, { kind: "user", id: newId("u"), text: prompt }]);
    setDraft("");
    // Files attached to this chat and its folders are listed for the agent, and shown here.
    let full = prompt;
    if (active === "hermes") {
      try {
        const folderId = chats.find((c) => c.id === current)?.folder_id ?? pendingFolder.current?.id ?? null;
        const files = await studio.org.contextFiles(current, folderId);
        if (files.length) {
          full = contextPreamble(files) + prompt;
          setItems((prev) => [...prev, { kind: "notice", id: newId("n"), level: "info", text: `Attached for the agent: ${files.join(", ")}` }]);
        }
      } catch {
        // attachments are optional context
      }
    }
    const planning = active === "hermes" && planFirst && !forceRun.current && !prompt.startsWith("/");
    forceRun.current = false;
    if (planning) {
      full = await studio.plans.prompt(full, cwd);
      planTurn.current = { since: Math.floor(Date.now() / 1000) - 2, cwd };
      setPlan(null);
    }
    stick.current = true;
    streamingRef.current = true;
    runRef.current = null;
    setStreaming(true);
    setStatusLine(planning ? "Planning (read-only)" : active === "hermes" ? "Starting Hermes" : "Starting Claude Code");
    try {
      const turn = items.filter((i) => i.kind === "user").length + 1;
      const started = await api.sendChat(active === "hermes" ? current : claudeSession, full, cwd, active, null, skills, turn);
      runRef.current = started.run_id;
    } catch (e) {
      streamingRef.current = false;
      setStreaming(false);
      setStatusLine("");
      setItems((prev) => [...prev, { kind: "notice", id: newId("n"), level: "error", text: errorText(e) }]);
    }
  }

  async function runSlash(cmd: string, arg: string) {
    const note = (level: "info" | "error" | "ok", text: string) => setItems((prev) => [...prev, { kind: "notice", id: newId("n"), level, text }]);
    try {
      if (cmd === "/doctor") {
        await cli.run("hermes doctor", cwd);
        note("info", "hermes doctor is running in the terminal below.");
      } else if (cmd === "/mcp-test") {
        note("info", "Testing every MCP server...");
        const servers = await api.mcpServers();
        const results = await Promise.all(servers.map((s) => api.testMcpServer(s.name).catch((e) => ({ name: s.name, ok: false, error: errorText(e), latency_ms: 0, tools: [], via: "native" as const }))));
        const lines = results.map((r) =>
          r.ok ? `- **${r.name}**: ${r.latency_ms} ms, ${r.tools.length} tools (${r.via === "native" ? "native Rust client" : "via Hermes"})` : `- **${r.name}**: failed, ${r.error}`,
        );
        setItems((prev) => [...prev, { kind: "assistant", id: newId("a"), text: `MCP check\n\n${lines.join("\n")}`, thinking: "", streaming: false }]);
      } else if (cmd === "/delegate-to-kanban") {
        const goal = arg;
        if (!goal.trim()) return note("error", "Type the task after /delegate-to-kanban, for example: /delegate-to-kanban Audit the auth flow");
        const r = await api.dispatch(goal, workingDir || null, "auto", true);
        note("ok", `${r.task.id} queued on the Agent Bus for ${r.agent}.`);
      } else if (cmd === "/sync-notion") {
        setBackend("hermes");
        backendRef.current = "hermes";
        await send(SYNC_NOTION_PROMPT, "hermes");
      } else if (cmd === "/gh") {
        if (!arg.trim()) return note("info", "Type a GitHub CLI command after /gh, for example: /gh pr list, /gh run list, /gh issue view 12. The GitHub view has buttons for all of these.");
        await cli.run(`gh ${arg}`, cwd);
        note("info", `gh ${arg} is running in the terminal below.`);
      }
    } catch (e) {
      note("error", errorText(e));
    }
  }

  async function answerPermission(optionId: string | null) {
    if (!permission) return;
    setAnswering(true);
    try {
      await studio.chat.answerPermission(permission.requestId, optionId);
      setStatusLine(optionId && permission.options.find((o) => o.id === optionId)?.kind.startsWith("allow") ? "Approved, running" : "Denied");
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setAnswering(false);
      setPermission(null);
    }
  }

  async function stop() {
    try {
      await api.stopChat();
      setStatusLine("Stopping");
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  function onKey(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void send(draft);
    }
  }

  // Branch this chat at one message into a new Hermes session (imported through Hermes).
  const [forking, setForking] = useState(false);
  async function forkAt(index: number) {
    if (streaming || forking) return toast("info", "Wait for the reply to finish, then fork");
    if (backend !== "hermes" || !current) return;
    const parent = current;
    setForking(true);
    try {
      const at = forkPoint(items, index, await api.sessionMessages(parent));
      if (at === null) return toast("error", "This message is not stored in Hermes yet, so it cannot be forked");
      const r = await api.forkSession(parent, at);
      if (r.cwd) setWorkingDir(r.cwd);
      if (r.session_id) {
        setCurrent(r.session_id);
        setItems(fromHistory(await api.sessionMessages(r.session_id)));
        setPendingBranch(null);
        guides.done("chat.fork");
        toast("ok", `Forked into "${r.title}" with ${r.turns} turn${r.turns === 1 ? "" : "s"}. The original chat is unchanged.`);
      } else {
        setCurrent(null);
        setItems([]);
        setPendingBranch({ parent: r.parent_id, projectSlug: null, title: r.title });
        toast("info", "Nothing came before this message, so the fork starts as a new chat with it as the draft");
      }
      setDraft(r.draft ? withoutPreamble(r.draft) : "");
      stick.current = true;
      void loadSessions();
      window.setTimeout(() => textarea.current?.focus(), 30);
    } catch (e) {
      toast("error", errorText(e));
    } finally {
      setForking(false);
    }
  }
  const canFork = backend === "hermes" && !!current && !streaming && !forking;
  const forkButton = (index: number, label: string) =>
    canFork ? (
      <button
        onClick={() => void forkAt(index)}
        title={label}
        aria-label={label}
        className="invisible grid size-6 shrink-0 place-items-center rounded-md bg-card text-slate-500 ring-1 ring-line hover:bg-white/5 hover:text-slate-200 group-hover:visible focus-visible:visible"
      >
        <GitFork className="size-3.5" />
      </button>
    ) : null;

  async function rename(id: string, title: string) {
    try {
      await api.renameSession(id, title);
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  async function exportSession(id: string) {
    try {
      toast("ok", `Exported to ${await api.exportSession(id)}`);
    } catch (e) {
      toast("error", errorText(e));
    }
  }

  async function remove(id: string) {
    try {
      await guarded((a) => api.deleteSession(id, a.approved));
      toast("ok", "Session deleted");
      if (current === id) newChat();
      void loadSessions();
    } catch (e) {
      if (!(e instanceof ApprovalDeclined)) toast("error", errorText(e));
    }
  }

  async function continueInTerminal() {
    const sid = backend === "hermes" ? current : claudeSession;
    if (!sid) return toast("info", "Send a message first, then continue the conversation in a terminal");
    const t = await cli.openPty({ profile: backend === "hermes" ? "hermes-resume" : "claude-resume", session_id: sid, cwd });
    if (t) toast("ok", `${t.title} is open in the terminal panel. The chat stays here too.`);
  }

  /** Undo through Hermes' own checkpoints: the Ink TUI serves /rollback, the gateway refuses it
   *  for single-query turns. It opens on this session with the command typed, not sent. */
  async function undoInTui() {
    if (backend !== "hermes" || !current) return;
    const t = await cli.openPty({ profile: "hermes-tui-resume", session_id: current, cwd, type_when_ready: "/rollback" });
    if (t)
      toast(
        "info",
        "The Hermes TUI is open on this chat with /rollback typed. Press Enter to list checkpoints, then /rollback <number> to restore one. Files and the conversation go back together.",
      );
  }

  async function browse() {
    const dir = await openDialog({ directory: true, title: "Working directory for this chat" });
    if (typeof dir === "string") setWorkingDir(dir);
  }

  const chats = useMemo(() => snapshot?.chats ?? [], [snapshot]);
  const currentChat = chats.find((c) => c.id === current);
  const title = useMemo(() => {
    if (backend === "claude-code") return claudeSession ? "Claude Code session" : "New Claude Code chat";
    return currentChat?.title ?? (current ? "Hermes session" : pendingFolder.current ? `New chat in ${pendingFolder.current.name}` : "New chat");
  }, [backend, claudeSession, current, currentChat]);
  const folderName = currentChat?.folder_id ? snapshot?.folders.find((f) => f.id === currentChat.folder_id)?.name : undefined;
  const attachedCount = currentChat
    ? (snapshot?.attachments ?? []).filter((a) => a.owner_kind === "chat" && a.owner_id === currentChat.id).length
    : 0;

  const repoOptions = useMemo(() => {
    const list = repos.map((r) => ({ path: r.path, name: r.name }));
    if (workingDir && !list.some((r) => r.path === workingDir)) list.unshift({ path: workingDir, name: basename(workingDir) });
    return list;
  }, [repos, workingDir]);

  const userTurns = items.filter((i) => i.kind === "user").length;
  const streamingForMs = streaming && streamStart ? Math.max(1, (nowTick || Date.now()) - streamStart) : 0;
  useReportGuides(
    "chat",
    chatGuides({
      backend,
      hasSession: !!current,
      inHomeFolder: !workingDir || workingDir === home,
      userTurns,
      streamingForMs,
      contextPct: current ? usageSig?.contextPct ?? null : null,
      compacted: current ? usageSig?.compacted ?? 0 : 0,
    }),
    active,
  );

  return (
    <div className="relative flex h-full min-h-0">
      <aside aria-label="Chat workspace" className={`${workspaceOpen ? "flex" : "hidden"} absolute inset-y-0 left-0 z-20 w-64 shrink-0 flex-col border-r border-line bg-inset lg:static`}>
        <div className="space-y-2 p-3">
          <div className="flex items-center justify-between pb-1 text-label font-semibold uppercase tracking-wide text-slate-500">
            Conversations
            <button type="button" onClick={closeWorkspace} aria-label="Close conversations" className="grid size-7 place-items-center rounded hover:bg-white/5"><X className="size-3.5" /></button>
          </div>
          <button
            onClick={() => newChat()}
            title="Start a new conversation (Ctrl+K, then New chat)"
            className="flex h-9 w-full items-center justify-center gap-2 rounded-lg bg-emerald-500 text-sm font-semibold text-emerald-950 hover:bg-emerald-400"
          >
            <MessageSquarePlus className="size-4" /> New Chat
          </button>
          <div className="flex items-center gap-1.5">
            <select
              value={workingDir}
              onChange={(e) => setWorkingDir(e.target.value)}
              className="h-8 min-w-0 flex-1 rounded-lg border border-line bg-card px-2 text-xs text-slate-300 outline-none"
              aria-label="Working directory"
              title={cwd}
            >
              <option value="">Home ({basename(home) || "~"})</option>
              {repoOptions.map((r) => (
                <option key={r.path} value={r.path}>
                  {r.name}
                </option>
              ))}
            </select>
            <button onClick={() => void browse()} title="Pick any folder" aria-label="Pick folder" className="grid size-8 place-items-center rounded-lg ring-1 ring-line text-slate-400 hover:bg-white/5 hover:text-slate-100">
              <FolderOpen className="size-3.5" />
            </button>
          </div>
        </div>
        <WorkspaceTree
          snapshot={snapshot}
          loading={loadingList}
          query={query}
          setQuery={setQuery}
          current={current}
          reload={() => void loadSessions()}
          actions={{
            onOpen: (c) => void openSession(c),
            onRename: rename,
            onExport: (id) => void exportSession(id),
            onDelete: remove,
            onNewChatIn: (f) => newChat(f),
          }}
        />
      </aside>

      <section className="flex min-w-0 flex-1 flex-col">
        <header className="flex shrink-0 flex-wrap items-center gap-2 border-b border-line px-4 py-3">
          <button ref={workspaceToggle} type="button" onClick={() => setWorkspaceOpen((open) => !open)} aria-label="Toggle conversations" aria-expanded={workspaceOpen} className="grid size-8 shrink-0 place-items-center rounded-lg text-slate-400 hover:bg-white/5 hover:text-slate-100"><PanelLeft className="size-4" /></button>
          <div className="min-w-24 flex-1">
            <div className="truncate text-sm font-semibold text-slate-100">{title}</div>
            <div className="flex items-center gap-1.5 truncate text-label text-slate-500" title={cwd}>
              {folderName && <span className="rounded bg-white/5 px-1 text-slate-400">{folderName}</span>}
              {attachedCount > 0 && (
                <span className="inline-flex items-center gap-0.5 text-slate-400" title="Files attached to this chat are listed for the agent with every message">
                  <Paperclip className="size-3" />
                  {attachedCount}
                </span>
              )}
              <span className="truncate">{cwd}</span>
            </div>
          </div>
          <button
            onClick={() => exploreFolder(cwd)}
            title="Browse this chat's folder in the Explorer: files, code and what changed"
            aria-label="Browse files"
            className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-full bg-white/[0.04] px-2.5 text-small text-slate-400 ring-1 ring-line hover:text-slate-200"
          >
            <Code2 className="size-3.5" />
            <span className="hidden 2xl:inline">Files</span>
          </button>
          <button
            onClick={() => {
              setSkillPicker(true);
              if (!skillList) void api.skills().then(setSkillList).catch((e) => toast("error", errorText(e)));
            }}
            title="Skills preloaded on the next turn"
            className={`inline-flex h-8 shrink-0 items-center gap-1.5 rounded-full px-3 text-small ring-1 ${skills.length ? "bg-emerald-500/10 text-emerald-300 ring-emerald-500/30" : "bg-white/[0.04] text-slate-400 ring-line hover:text-slate-200"}`}
          >
            <Sparkles className="size-3.5" /> Skills {skills.length || ""}
          </button>
          {pendingBranch && (
            <span className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-full bg-sky-500/10 px-3 text-small text-sky-300 ring-1 ring-sky-500/30" title="This chat will be recorded as a branch of another session">
              Branch
            </span>
          )}
          <div className="flex rounded-full bg-white/[0.04] p-0.5 ring-1 ring-line">
            {(["hermes", "claude-code"] as Backend[]).map((b) => (
              <button
                key={b}
                disabled={streaming}
                onClick={() => {
                  if (b === backend) return;
                  setBackend(b);
                  setCurrent(null);
                  setClaudeSession(null);
                  setItems([]);
                }}
                className={`h-7 rounded-full px-3 text-small font-medium ${backend === b ? "bg-emerald-500/15 text-emerald-300" : "text-slate-400 hover:text-slate-200"}`}
              >
                {b === "hermes" ? "Hermes" : "Claude Code"}
              </button>
            ))}
          </div>
          <button
            onClick={() => void continueInTerminal()}
            disabled={streaming || !(backend === "hermes" ? current : claudeSession)}
            title={`Continue this conversation in a real terminal (${backend === "hermes" ? "hermes --resume" : "claude --resume"}), with live reasoning and typed approvals`}
            aria-label="Continue in terminal"
            className="inline-flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-small text-slate-300 ring-1 ring-line hover:bg-white/5 hover:text-slate-100 disabled:opacity-40"
          >
            <SquareTerminal className="size-3.5" /> <span className="hidden 2xl:inline">Continue in terminal</span>
          </button>
          {backend === "hermes" && (
            <button
              onClick={() => void undoInTui()}
              disabled={streaming || !current}
              title="Undo file changes from a turn: opens the Hermes TUI on this chat with /rollback typed in"
              aria-label="Undo last turn"
              className="inline-flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-small text-slate-300 ring-1 ring-line hover:bg-white/5 hover:text-slate-100 disabled:opacity-40"
            >
              <Undo2 className="size-3.5" /> <span className="hidden 2xl:inline">Undo last turn</span>
            </button>
          )}
          <ProviderSwitcher backend={backend} hermes={hermes} onSwitched={onStatusChanged} onOpenControl={() => onOpenControl("providers")} />
          <button ref={evidenceToggle} type="button" onClick={() => setEvidenceOpen((open) => !open)} aria-expanded={evidenceOpen} className={`inline-flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-small ring-1 ${evidenceOpen ? "bg-sky-500/10 text-info ring-sky-500/30" : "text-slate-400 ring-line hover:bg-white/5"}`}><Activity className="size-3.5" /> Evidence</button>
        </header>

        <div className="relative flex min-h-0 flex-1">
        <div className="flex min-w-0 flex-1 flex-col">
        <UsageBar sessionId={current} refresh={streaming ? 0 : items.length} onUsage={setUsageSig} />
        <div
          ref={scroller}
          onScroll={(e) => {
            const el = e.currentTarget;
            stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          }}
          className="min-h-0 flex-1 overflow-y-auto"
        >
          <div className="mx-auto max-w-3xl px-6 py-6">
            {loadingHistory && <Loader2 className="mx-auto mt-10 size-5 animate-spin text-slate-500" />}
            {!loadingHistory && items.length === 0 && (
              <div className="mt-16 text-center">
                <div className="mx-auto mb-4 grid size-12 place-items-center rounded-2xl bg-emerald-500/10 ring-1 ring-emerald-500/25">
                  <Brain className="size-6 text-emerald-300" />
                </div>
                <h2 className="text-lg font-semibold text-slate-100">What should the fleet do?</h2>
                {(backend === "hermes" ? hermes && !hermes.installed : hermes && !hermes.claude_path) && (
                  <div className="mx-auto mt-3 flex max-w-md items-center justify-center gap-3 rounded-xl bg-amber-500/10 px-4 py-2.5 text-small text-amber-200 ring-1 ring-amber-500/25">
                    {backend === "hermes" ? "Hermes is not installed yet." : "Claude Code is not installed yet."}
                    <button onClick={() => goTo("setup")} className="font-medium text-amber-100 underline-offset-2 hover:underline">
                      Open Setup
                    </button>
                  </div>
                )}
                <p className="mt-1 text-xs text-slate-500">
                  {backend === "hermes" ? "Hermes" : "Claude Code"} works inside <span className="text-slate-300">{basename(cwd) || cwd}</span> with every MCP server you have connected.
                </p>
                <div className="mx-auto mt-6 grid max-w-2xl grid-cols-2 gap-2 text-left">
                  {STARTERS.map((s) => (
                    <button key={s} onClick={() => setDraft(s)} className="rounded-xl border border-line bg-card/60 px-3.5 py-3 text-xs leading-relaxed text-slate-300 hover:border-slate-600 hover:bg-card">
                      {s}
                    </button>
                  ))}
                </div>
              </div>
            )}
            {(() => {
              let turn = 0;
              return items.map((it, index) => {
              if (it.kind === "user") turn += 1;
              if (it.kind === "user")
                return (
                  <div key={it.id} className="group my-4 flex items-start justify-end gap-2">
                    {forkButton(index, "Fork here: new session with everything before this message, and this message back in the composer to edit")}
                    <div className="max-w-[85%] whitespace-pre-wrap break-words rounded-2xl rounded-br-md bg-emerald-500/10 px-4 py-2.5 text-chat leading-relaxed text-slate-100 ring-1 ring-emerald-500/20">
                      {it.text}
                    </div>
                  </div>
                );
              if (it.kind === "assistant")
                return (
                  <div key={it.id} className="group relative my-3">
                    {!it.streaming && <div className="absolute right-0 top-0">{forkButton(index, "Fork here: new session with the conversation up to and including this reply")}</div>}
                    {it.thinking && (
                      <details className="mb-2 rounded-lg bg-white/[0.02] px-3 py-1.5 text-xs text-slate-500 ring-1 ring-white/5">
                        <summary className="cursor-pointer select-none">
                          <ChevronRight className="mr-1 inline size-3" />
                          Thinking
                        </summary>
                        <div className="mt-1.5 whitespace-pre-wrap">{it.thinking}</div>
                      </details>
                    )}
                    {it.text.trim() && <Markdown text={it.text.replace(/^\s+/, "")} workingDir={cwd} />}
                    {it.streaming && <span className="ml-0.5 inline-block h-4 w-1.5 animate-pulse rounded-sm bg-emerald-400 align-middle" />}
                    <MemoryUsed entries={ledger.filter((e) => e.turn === turn)} />
                  </div>
                );
              if (it.kind === "tool") return <ToolCard key={it.id} tool={it} />;
              return (
                <div
                  key={it.id}
                  className={`my-3 whitespace-pre-wrap rounded-lg px-3 py-2 text-xs ring-1 ${
                    it.level === "error" ? "bg-red-500/10 text-red-200 ring-red-500/25" : it.level === "ok" ? "bg-emerald-500/10 text-emerald-200 ring-emerald-500/25" : "bg-white/[0.03] text-slate-400 ring-white/10"
                  }`}
                >
                  {it.text}
                </div>
              );
              });
            })()}
          </div>
        </div>

        <div className="shrink-0 px-6 pb-5">
          <div className="mx-auto max-w-3xl">
            <Guide id="chat.context-full" className="mb-2" action={{ label: "Start a new chat", run: () => newChat() }} />
            <Guide id="chat.long-turn" className="mb-2" action={{ label: "Continue in terminal", run: () => void continueInTerminal() }} />
            <Guide id="chat.pick-folder" className="mb-2" action={{ label: "Pick a folder", run: () => void browse() }} />
            <Guide id="chat.fork" className="mb-2" />
            {plan && (
              <div className="mb-2 rounded-xl border border-sky-500/30 bg-sky-500/[0.05]">
                <div className="flex items-center gap-2 border-b border-sky-500/20 px-3 py-2">
                  <ClipboardList className="size-4 text-sky-300" />
                  <span className="text-small font-medium text-slate-100">Plan ready for approval</span>
                  <span className="truncate font-mono text-caption text-slate-500" title={plan.path}>
                    {plan.path.split(/[\\/]/).pop()}
                  </span>
                  <div className="ml-auto flex gap-1.5">
                    <button
                      onClick={() => {
                        const p = plan.path;
                        setPlan(null);
                        forceRun.current = true;
                        void studio.plans.runPrompt(p).then((t) => send(t));
                      }}
                      disabled={streaming}
                      className="h-7 rounded-lg bg-emerald-500 px-2.5 text-label font-medium text-emerald-950 hover:bg-emerald-400 disabled:opacity-40"
                    >
                      Approve and run
                    </button>
                    <button
                      onClick={() => {
                        setDraft("Revise the plan: ");
                        textarea.current?.focus();
                      }}
                      className="h-7 rounded-lg px-2.5 text-label text-slate-300 ring-1 ring-line hover:bg-white/5"
                    >
                      Revise
                    </button>
                    <button onClick={() => setPlan(null)} className="h-7 rounded-lg px-2.5 text-label text-slate-500 hover:text-slate-300">
                      Dismiss
                    </button>
                  </div>
                </div>
                <div className="max-h-72 overflow-y-auto px-4 py-2 text-small">
                  <Markdown text={plan.body} workingDir={cwd} />
                </div>
              </div>
            )}
            <div className="mb-2 flex flex-wrap items-center gap-1.5">
              {SLASH.map((s) => (
                <button
                  key={s.cmd}
                  title={s.hint}
                  disabled={streaming}
                  onClick={() => {
                    const goal = s.cmd === "/delegate-to-kanban" ? draft.trim().replace(/^\/delegate-to-kanban\b\s*/, "") : "";
                    void runSlash(s.cmd, goal).then(() => s.cmd === "/delegate-to-kanban" && setDraft(""));
                  }}
                  className="inline-flex h-6 items-center gap-1 rounded-full bg-white/[0.04] px-2.5 text-label text-slate-400 ring-1 ring-white/5 hover:bg-white/[0.08] hover:text-slate-100 disabled:opacity-40"
                >
                  <s.icon className="size-3" />/{s.label}
                </button>
              ))}
              {backend === "hermes" && (
                <button
                  onClick={() => setPlanFirst((v) => !v)}
                  aria-pressed={planFirst}
                  title="Plan first: Hermes writes a plan without changing files (/plan); you approve it before anything runs"
                  className={`inline-flex h-6 items-center gap-1 rounded-full px-2.5 text-label ring-1 ${planFirst ? "bg-sky-500/15 text-sky-300 ring-sky-500/30" : "bg-white/[0.04] text-slate-400 ring-white/5 hover:text-slate-100"}`}
                >
                  <ClipboardList className="size-3" /> Plan first {planFirst ? "on" : "off"}
                </button>
              )}
              <span className="ml-auto truncate text-label text-slate-500">
                {streaming && <Loader2 className="mr-1 inline size-3 animate-spin" />}
                {statusLine}
              </span>
            </div>
            <div className="flex items-end gap-2 rounded-2xl border border-line bg-card p-2 focus-within:border-emerald-500/50 focus-within:ring-2 focus-within:ring-emerald-500/10">
              <textarea
                ref={textarea}
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={onKey}
                rows={1}
                placeholder={`Message ${backend === "hermes" ? "Hermes" : "Claude Code"} (Enter to send, Shift+Enter for a new line, / for commands)`}
                className="max-h-72 min-h-9 flex-1 resize-none bg-transparent px-2 py-2 text-chat leading-relaxed text-slate-100 outline-none placeholder:text-slate-600"
              />
              {streaming ? (
                <button onClick={() => void stop()} title="Stop" aria-label="Stop" className="grid size-9 shrink-0 place-items-center rounded-xl bg-red-500/15 text-red-300 ring-1 ring-red-500/30 hover:bg-red-500/25">
                  <Square className="size-4" />
                </button>
              ) : (
                <button
                  onClick={() => void send(draft)}
                  disabled={!draft.trim()}
                  title="Send"
                  aria-label="Send"
                  className="grid size-9 shrink-0 place-items-center rounded-xl bg-emerald-500 text-emerald-950 hover:bg-emerald-400 disabled:opacity-40"
                >
                  <ArrowUp className="size-4" />
                </button>
              )}
            </div>
          </div>
        </div>
        </div>
        {evidenceOpen && <aside className="absolute inset-y-0 right-0 z-10 flex w-80 max-w-full flex-col border-l border-line bg-panel shadow-xl xl:static xl:shrink-0 xl:shadow-none">
          <div className="flex justify-end border-b border-line px-3 py-1"><button type="button" onClick={closeEvidence} aria-label="Close evidence" className="grid size-7 place-items-center rounded text-slate-500 hover:bg-white/5"><X className="size-3.5" /></button></div>
          <ChatEvidence items={items} streaming={streaming} backend={backend === "hermes" ? "Hermes" : "Claude Code"} onInspect={(tool) => setInspectedToolId(tool.id)} />
        </aside>}
        </div>
      </section>
      {inspectedTool?.kind === "tool" && <ToolEvidenceDialog tool={inspectedTool} onClose={() => setInspectedToolId(null)} />}
      {permission && (
        <Modal
          title="Hermes asks to run this"
          onClose={() => void answerPermission(null)}
          footer={
            <>
              {permission.options
                .filter((o) => o.kind.startsWith("reject"))
                .map((o) => (
                  <button key={o.id} disabled={answering} onClick={() => void answerPermission(o.id)} className={`rounded-lg px-3 py-2 text-sm ring-1 ring-line hover:bg-white/[0.05] ${o.kind === "reject_once" ? "text-slate-200" : "text-slate-400"}`} autoFocus={o.kind === "reject_once"}>
                    {o.name}
                  </button>
                ))}
              <span className="flex-1" />
              {permission.options
                .filter((o) => o.kind.startsWith("allow"))
                .map((o) => (
                  <button key={o.id} disabled={answering} onClick={() => void answerPermission(o.id)} className={o.kind === "allow_once" ? "rounded-lg bg-amber-500 px-3 py-2 text-sm font-semibold text-amber-950 hover:bg-amber-400" : "rounded-lg px-3 py-2 text-sm text-amber-200 ring-1 ring-amber-500/30 hover:bg-amber-500/10"}>
                    {o.name}
                  </button>
                ))}
            </>
          }
        >
          <p className="mb-2 text-small leading-relaxed text-slate-400">Hermes flagged this as dangerous and is waiting for you. Nothing runs until you choose; closing this window denies it, and so does no answer within the timeout set in Providers &gt; Hermes &gt; Chat transport.</p>
          <pre className="whitespace-pre-wrap break-words rounded-lg bg-inset px-3 py-2 font-mono text-xs text-slate-200 ring-1 ring-line">{permission.title}</pre>
        </Modal>
      )}
      {skillPicker && (
        <Modal
          title="Skills for this chat"
          onClose={() => setSkillPicker(false)}
          footer={
            <>
              <button onClick={() => setSkills([])} className="mr-auto text-small text-slate-500 hover:text-slate-300">
                Clear all
              </button>
              <button onClick={() => setSkillPicker(false)} className="rounded-lg bg-emerald-500 px-4 py-2 text-sm font-semibold text-emerald-950 hover:bg-emerald-400">
                Done
              </button>
            </>
          }
        >
          <p className="mb-3 text-small leading-relaxed text-slate-500">
            Selected skills are passed to Hermes as <span className="font-mono">-s</span> on every turn in this chat, so the agent starts with that knowledge loaded.
          </p>
          {!skillList && <Loader2 className="mx-auto size-4 animate-spin text-slate-500" />}
          <div className="max-h-72 space-y-0.5 overflow-y-auto">
            {(skillList ?? []).map((sk) => {
              const on = skills.includes(sk.name);
              return (
                <label key={sk.name} className="flex cursor-pointer items-start gap-2 rounded-lg px-2 py-1.5 hover:bg-white/[0.04]">
                  <input
                    type="checkbox"
                    checked={on}
                    onChange={(e) => setSkills((cur) => (e.target.checked ? [...cur, sk.name] : cur.filter((x) => x !== sk.name)))}
                    className="mt-0.5 accent-emerald-500"
                  />
                  <span className="min-w-0">
                    <span className="block text-body-sm text-slate-200">{sk.name}</span>
                    <span className="block line-clamp-1 text-caption text-slate-500">{sk.description || sk.category}</span>
                  </span>
                </label>
              );
            })}
          </div>
        </Modal>
      )}
    </div>
  );
}

/** What this turn read from and wrote to memory, from the tool events themselves. */
function MemoryUsed({ entries }: { entries: MemoryEntry[] }) {
  if (entries.length === 0) return null;
  const reads = entries.filter((e) => e.op === "read").length;
  const writes = entries.length - reads;
  return (
    <details className="mt-2 rounded-lg bg-white/[0.02] px-3 py-1.5 text-small text-slate-500 ring-1 ring-white/5">
      <summary className="cursor-pointer select-none">
        <ChevronRight className="mr-1 inline size-3" />
        Memory used: {reads} read{reads === 1 ? "" : "s"}
        {writes > 0 ? `, ${writes} write${writes === 1 ? "" : "s"}` : ""}
      </summary>
      <ul className="mt-1.5 space-y-1">
        {entries.map((e, i) => (
          <li key={`${e.tool}-${i}`} className="flex gap-2">
            <span className={e.op === "write" ? "text-amber-300" : "text-sky-300"}>{e.op}</span>
            <span className="text-slate-400">{e.target}</span>
            <span className="truncate font-mono text-label text-slate-300" title={e.path || e.tool}>
              {e.path || e.tool}
            </span>
          </li>
        ))}
      </ul>
    </details>
  );
}
