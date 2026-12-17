// Screenshot QA audit for design_qa missions. Runs without any npm dependency: it launches the
// system Chrome or Edge headless, drives it over the Chrome DevTools Protocol with Node's built in
// WebSocket, visits every configured route at each viewport, measures overflow, clipped text and
// element overlap, captures a screenshot per route and viewport, and writes report.md.
//
// Usage: node audit.mjs <config.json> <outDir> <repoDir>
// Config (.agentos/qa.json):
//   {
//     "url": "http://127.0.0.1:5173",
//     "command": "npm run dev -- --port 5173",
//     "routes": ["/", "/goals"],
//     "viewports": [{"name": "desktop", "width": 1440, "height": 900}, {"name": "mobile", "width": 390, "height": 844}],
//     "readyTimeoutMs": 90000,
//     "settleMs": 350
//   }

import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const [, , configArg, outArg, repoArg] = process.argv;
const outDir = path.resolve(outArg || ".");
const repoDir = path.resolve(repoArg || process.cwd());
const configPath = path.resolve(configArg || "");

const DEFAULT_VIEWPORTS = [
  { name: "desktop", width: 1440, height: 900 },
  { name: "mobile", width: 390, height: 844 },
];

const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const tail = (text, n) => (text.length > n ? text.slice(text.length - n) : text);

function readConfig(file) {
  let raw;
  try {
    raw = fs.readFileSync(file, "utf8");
  } catch (e) {
    throw new Error(`cannot read ${file}: ${e.message}`);
  }
  let cfg;
  try {
    cfg = JSON.parse(raw);
  } catch (e) {
    throw new Error(`invalid JSON in ${file}: ${e.message}`);
  }
  if (!cfg || typeof cfg !== "object" || Array.isArray(cfg)) {
    throw new Error(`${file} must hold a JSON object`);
  }
  const url = typeof cfg.url === "string" ? cfg.url.trim() : "";
  if (!/^https?:\/\//i.test(url)) {
    throw new Error("url must be an http or https address");
  }
  const routes = Array.isArray(cfg.routes) && cfg.routes.length ? cfg.routes : ["/"];
  if (routes.length > 30) throw new Error("routes is capped at 30");
  for (const r of routes) {
    if (typeof r !== "string" || !r.trim()) throw new Error("every route must be a non-empty string");
  }
  const viewports = Array.isArray(cfg.viewports) && cfg.viewports.length ? cfg.viewports : DEFAULT_VIEWPORTS;
  if (viewports.length > 4) throw new Error("viewports is capped at 4");
  const cleanViewports = viewports.map((v, i) => {
    const width = Number(v?.width);
    const height = Number(v?.height);
    if (!Number.isInteger(width) || width < 240 || width > 5000) throw new Error(`viewport ${i} width must be 240 to 5000`);
    if (!Number.isInteger(height) || height < 240 || height > 5000) throw new Error(`viewport ${i} height must be 240 to 5000`);
    const name = String(v?.name || `view-${i + 1}`).replace(/[^a-zA-Z0-9_-]+/g, "_").slice(0, 40);
    return { name, width, height };
  });
  const command = typeof cfg.command === "string" ? cfg.command.trim() : "";
  const readyTimeoutMs = Math.min(Math.max(Number(cfg.readyTimeoutMs) || 90000, 1000), 300000);
  const settleMs = Math.min(Math.max(Number(cfg.settleMs) || 350, 0), 5000);
  return { url, routes: routes.map((r) => r.trim()), viewports: cleanViewports, command, readyTimeoutMs, settleMs };
}

function browserCandidates() {
  const out = [];
  if (process.env.QA_BROWSER) out.push(process.env.QA_BROWSER);
  if (process.platform === "win32") {
    const roots = [process.env.PROGRAMFILES, process.env["PROGRAMFILES(X86)"], "C:\\Program Files", "C:\\Program Files (x86)"].filter(Boolean);
    for (const root of roots) {
      out.push(path.join(root, "Google", "Chrome", "Application", "chrome.exe"));
      out.push(path.join(root, "Microsoft", "Edge", "Application", "msedge.exe"));
    }
  } else if (process.platform === "darwin") {
    out.push("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
    out.push("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge");
    out.push("/Applications/Chromium.app/Contents/MacOS/Chromium");
  } else {
    out.push("/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/microsoft-edge");
  }
  return [...new Set(out)];
}

function findBrowser() {
  for (const p of browserCandidates()) {
    try {
      if (fs.statSync(p).isFile()) return p;
    } catch {
      // not installed at this path
    }
  }
  return null;
}

function killTree(child) {
  if (!child || child.exitCode !== null || !child.pid) return;
  try {
    if (process.platform === "win32") {
      const tk = spawn("taskkill", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore", windowsHide: true });
      tk.unref();
    } else {
      child.kill("SIGTERM");
    }
  } catch {
    // best effort cleanup
  }
}

async function waitForFile(file, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const text = fs.readFileSync(file, "utf8").trim();
      if (text) return text;
    } catch {
      // not written yet
    }
    await delay(150);
  }
  return "";
}

async function waitForServer(url, child, timeoutMs, stderrTail) {
  const deadline = Date.now() + timeoutMs;
  let lastError = "";
  while (Date.now() < deadline) {
    if (child && child.exitCode !== null) {
      throw new Error(`the start command exited with code ${child.exitCode} before ${url} answered. ${tail(stderrTail(), 800)}`);
    }
    try {
      const res = await fetch(url, { signal: AbortSignal.timeout(3000) });
      if (res.status < 500) return;
      lastError = `HTTP ${res.status}`;
    } catch (e) {
      lastError = e.message;
    }
    await delay(400);
  }
  throw new Error(`${url} did not answer within ${Math.round(timeoutMs / 1000)}s (${lastError})`);
}

class Cdp {
  constructor(wsUrl) {
    this.ws = new WebSocket(wsUrl);
    this.seq = 0;
    this.pending = new Map();
    this.handlers = new Map();
    this.ready = new Promise((resolve, reject) => {
      this.ws.addEventListener("open", () => resolve());
      this.ws.addEventListener("error", () => reject(new Error("CDP websocket failed to open")));
    });
    this.ws.addEventListener("message", (event) => {
      let msg;
      try {
        msg = JSON.parse(String(event.data));
      } catch {
        return;
      }
      if (msg.id && this.pending.has(msg.id)) {
        const item = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        clearTimeout(item.timer);
        if (msg.error) item.reject(new Error(`${item.method}: ${msg.error.message || "CDP error"}`));
        else item.resolve(msg.result ?? {});
        return;
      }
      if (msg.method && this.handlers.has(msg.method)) {
        for (const fn of [...this.handlers.get(msg.method)]) fn(msg.params ?? {});
      }
    });
  }

  async send(method, params = {}) {
    await this.ready;
    const id = ++this.seq;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this.pending.delete(id)) reject(new Error(`${method} timed out`));
      }, 30000);
      this.pending.set(id, { resolve, reject, timer, method });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  once(method, timeoutMs) {
    return new Promise((resolve, reject) => {
      const list = this.handlers.get(method) || [];
      const timer = setTimeout(() => {
        const now = this.handlers.get(method) || [];
        this.handlers.set(method, now.filter((f) => f !== handler));
        reject(new Error(`${method} timed out`));
      }, timeoutMs);
      const handler = (params) => {
        clearTimeout(timer);
        const now = this.handlers.get(method) || [];
        this.handlers.set(method, now.filter((f) => f !== handler));
        resolve(params);
      };
      list.push(handler);
      this.handlers.set(method, list);
    });
  }

  close() {
    try {
      this.ws.close();
    } catch {
      // already closed
    }
  }
}

function auditInPage() {
  const findings = [];
  const describe = (el) => {
    if (!el || !el.tagName) return "element";
    const tag = el.tagName.toLowerCase();
    const id = el.id ? `#${el.id}` : "";
    const cls =
      typeof el.className === "string"
        ? el.className
            .trim()
            .split(/\s+/)
            .filter(Boolean)
            .slice(0, 2)
            .map((c) => `.${c}`)
            .join("")
        : "";
    return `${tag}${id}${cls}`.slice(0, 90);
  };
  const rectOf = (el) => {
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) return null;
    const cs = getComputedStyle(el);
    if (cs.visibility === "hidden" || cs.display === "none" || Number(cs.opacity) < 0.05) return null;
    return r;
  };
  const hidden = (el) => Boolean(el.closest("[aria-hidden='true'], [hidden], [inert], [data-qa-ignore]"));
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const doc = document.documentElement;
  if (doc.scrollWidth > vw + 1) {
    findings.push({
      type: "overflow",
      detail: `page is ${doc.scrollWidth}px wide in a ${vw}px viewport (${doc.scrollWidth - vw}px horizontal overflow)`,
      element: "html",
    });
  }
  let wide = 0;
  for (const el of document.querySelectorAll("body *")) {
    if (wide >= 8) break;
    if (!(el instanceof HTMLElement) || hidden(el)) continue;
    const r = rectOf(el);
    if (!r) continue;
    if (r.right > vw + 2 || r.left < -2) {
      const cs = getComputedStyle(el);
      if (cs.position === "fixed" && el.getAttribute("role") === "dialog") continue;
      wide++;
      findings.push({
        type: "overflow",
        detail: `element spans ${Math.round(r.left)}..${Math.round(r.right)}px outside the ${vw}px viewport`,
        element: describe(el),
      });
    }
  }
  let clipped = 0;
  for (const el of document.querySelectorAll("body *")) {
    if (clipped >= 12) break;
    if (!(el instanceof HTMLElement) || hidden(el)) continue;
    const hasText = Array.from(el.childNodes).some(
      (n) => n.nodeType === 3 && n.textContent && n.textContent.trim().length > 0,
    );
    if (!hasText) continue;
    const r = rectOf(el);
    if (!r) continue;
    if (el.scrollWidth <= el.clientWidth + 1 && el.scrollHeight <= el.clientHeight + 1) continue;
    const cs = getComputedStyle(el);
    const clipX = ["hidden", "clip"].includes(cs.overflowX) || (cs.textOverflow === "ellipsis" && cs.whiteSpace !== "normal");
    const clipY = ["hidden", "clip"].includes(cs.overflowY);
    const cutX = clipX && el.scrollWidth > el.clientWidth + 1;
    const cutY = clipY && el.scrollHeight > el.clientHeight + 1 && el.clientHeight > 0;
    if (!cutX && !cutY) continue;
    if (el.clientWidth < 2 || el.clientHeight < 2) continue;
    const what = cutX && cutY ? "on both axes" : cutX ? "horizontally" : "vertically";
    clipped++;
    findings.push({
      type: "clipped_text",
      detail: `text is clipped ${what} (${el.scrollWidth}x${el.scrollHeight} content in ${el.clientWidth}x${el.clientHeight} box)`,
      element: describe(el),
    });
  }
  const selector =
    "button, a[href], input:not([type='hidden']), select, textarea, h1, h2, h3, h4, summary, [role='button'], [role='link'], [role='tab'], [role='menuitem']";
  const nodes = [];
  for (const el of document.querySelectorAll(selector)) {
    if (!(el instanceof HTMLElement) || hidden(el)) continue;
    const r = rectOf(el);
    if (!r) continue;
    if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) continue;
    const w = Math.min(r.right, vw) - Math.max(r.left, 0);
    const h = Math.min(r.bottom, vh) - Math.max(r.top, 0);
    if (w < 4 || h < 4) continue;
    nodes.push({ el, r });
    if (nodes.length >= 140) break;
  }
  let overlaps = 0;
  for (let i = 0; i < nodes.length && overlaps < 12; i++) {
    for (let j = i + 1; j < nodes.length && overlaps < 12; j++) {
      const a = nodes[i];
      const b = nodes[j];
      if (a.el.contains(b.el) || b.el.contains(a.el)) continue;
      const w = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left);
      const h = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top);
      if (w <= 2 || h <= 2 || w * h < 12) continue;
      const aContains = a.r.left <= b.r.left && a.r.right >= b.r.right && a.r.top <= b.r.top && a.r.bottom >= b.r.bottom;
      const bContains = b.r.left <= a.r.left && b.r.right >= a.r.right && b.r.top <= a.r.top && b.r.bottom >= a.r.bottom;
      if (aContains || bContains) continue;
      overlaps++;
      findings.push({
        type: "overlap",
        detail: `${Math.round(w)}x${Math.round(h)}px overlap between ${describe(a.el)} and ${describe(b.el)}`,
        element: `${describe(a.el)} / ${describe(b.el)}`,
      });
    }
  }
  return { findings: findings.slice(0, 60) };
}

function routeSlug(route) {
  return (route.replace(/[^a-zA-Z0-9]+/g, "_").replace(/^_+|_+$/g, "") || "root").slice(0, 40);
}

function renderReport(info) {
  const lines = [
    "# Screenshot QA report",
    "",
    `- Repository: ${repoDir}`,
    `- URL: ${info.url}`,
    `- Routes: ${info.routes.join(", ")}`,
    `- Viewports: ${info.viewports.map((v) => `${v.name} ${v.width}x${v.height}`).join(", ")}`,
    `- Result: ${info.findings.length} finding(s) across ${info.captures.length} capture(s)`,
    "",
    "## Findings",
    "",
  ];
  if (!info.findings.length) {
    lines.push("No overflow, clipped text or overlap findings.");
  } else {
    for (const f of info.findings) {
      lines.push(`- [${f.type}] ${f.route} (${f.viewport}, ${f.width}x${f.height}): ${f.detail}; element: ${f.element}`);
    }
  }
  lines.push("", "## Captures", "");
  for (const c of info.captures) {
    lines.push(`- ${c.route} at ${c.viewport} ${c.width}x${c.height}: ${c.count} finding(s); ${c.file}`);
  }
  if (info.notes.length) {
    lines.push("", "## Notes", "");
    for (const n of info.notes) lines.push(`- ${n}`);
  }
  lines.push("");
  return lines.join("\n");
}

function writeReport(text) {
  try {
    fs.mkdirSync(outDir, { recursive: true });
    fs.writeFileSync(path.join(outDir, "report.md"), text, "utf8");
  } catch {
    // the parent still reads stderr and the exit code
  }
}

async function run() {
  const notes = [];
  const captures = [];
  const findings = [];
  let config;
  try {
    config = readConfig(configPath);
  } catch (e) {
    writeReport(`# Screenshot QA report\n\nCould not run: ${e.message}\n`);
    throw e;
  }
  const info = { url: config.url, routes: config.routes, viewports: config.viewports, findings, captures, notes };
  let server = null;
  let serverErrTail = "";
  let browser = null;
  let profileDir = "";
  let cdp = null;
  try {
    if (config.command) {
      server = spawn(config.command, {
        cwd: repoDir,
        shell: true,
        env: process.env,
        stdio: ["ignore", "pipe", "pipe"],
        windowsHide: true,
      });
      server.stderr?.on("data", (b) => {
        serverErrTail = tail(serverErrTail + String(b), 4000);
      });
      server.stdout?.on("data", () => {});
    }
    await waitForServer(config.url, server, config.readyTimeoutMs, () => serverErrTail);
    const browserPath = findBrowser();
    if (!browserPath) {
      throw new Error("no Chrome or Edge found; install one or set QA_BROWSER to the browser executable");
    }
    profileDir = fs.mkdtempSync(path.join(os.tmpdir(), "agentos-qa-"));
    browser = spawn(
      browserPath,
      [
        "--headless=new",
        "--disable-gpu",
        "--disable-extensions",
        "--disable-background-networking",
        "--no-first-run",
        "--no-default-browser-check",
        "--hide-scrollbars",
        "--remote-debugging-port=0",
        `--user-data-dir=${profileDir}`,
        "about:blank",
      ],
      { stdio: "ignore", windowsHide: true },
    );
    const portFile = path.join(profileDir, "DevToolsActivePort");
    const active = await waitForFile(portFile, 20000);
    if (!active) throw new Error("the headless browser did not open its debugging port");
    const port = active.split(/\r?\n/)[0].trim();
    let wsUrl = "";
    for (let tries = 0; tries < 40 && !wsUrl; tries++) {
      try {
        const res = await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(2000) });
        const list = await res.json();
        const page = Array.isArray(list) ? list.find((t) => t.type === "page" && t.webSocketDebuggerUrl) : null;
        if (page) wsUrl = page.webSocketDebuggerUrl;
      } catch {
        // browser still starting
      }
      if (!wsUrl) await delay(200);
    }
    if (!wsUrl) throw new Error("the headless browser did not expose a page target");
    cdp = new Cdp(wsUrl);
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    const shotDir = path.join(outDir, "screenshots");
    fs.mkdirSync(shotDir, { recursive: true });
    let index = 0;
    for (const viewport of config.viewports) {
      await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: viewport.width,
        height: viewport.height,
        deviceScaleFactor: 1,
        mobile: false,
      });
      for (const route of config.routes) {
        index++;
        const url = new URL(route, config.url.endsWith("/") ? config.url : `${config.url}/`).href;
        const before = findings.length;
        let routeNotes = [];
        try {
          const loaded = cdp.once("Page.loadEventFired", 20000).catch(() => null);
          await cdp.send("Page.navigate", { url });
          await loaded;
          await delay(config.settleMs);
          const result = await cdp.send("Runtime.evaluate", {
            expression: `(${auditInPage.toString()})()`,
            returnByValue: true,
            awaitPromise: true,
          });
          if (result.exceptionDetails) {
            routeNotes.push(`page script error: ${result.exceptionDetails.text || "audit failed"}`);
          } else {
            const found = result.result?.value?.findings || [];
            for (const f of found) {
              findings.push({ ...f, route, viewport: viewport.name, width: viewport.width, height: viewport.height });
            }
          }
          const shot = await cdp.send("Page.captureScreenshot", { format: "png" });
          const name = `${String(index).padStart(2, "0")}-${routeSlug(route)}-${viewport.name}.png`;
          fs.writeFileSync(path.join(shotDir, name), Buffer.from(shot.data, "base64"));
          captures.push({
            route,
            viewport: viewport.name,
            width: viewport.width,
            height: viewport.height,
            count: findings.length - before,
            file: `screenshots/${name}`,
          });
        } catch (e) {
          routeNotes.push(`route ${route} at ${viewport.name}: ${e.message}`);
          captures.push({
            route,
            viewport: viewport.name,
            width: viewport.width,
            height: viewport.height,
            count: findings.length - before,
            file: "not captured",
          });
        }
        notes.push(...routeNotes);
      }
    }
  } catch (e) {
    notes.push(e.message);
    writeReport(renderReport(info));
    throw e;
  } finally {
    cdp?.close();
    killTree(browser);
    killTree(server);
    if (profileDir) {
      await delay(200);
      try {
        fs.rmSync(profileDir, { recursive: true, force: true });
      } catch {
        // Windows may still hold a browser handle briefly
      }
    }
  }
  writeReport(renderReport(info));
  if (notes.length) {
    process.stderr.write(`${notes.join("\n")}\n`);
  }
}

run().catch((e) => {
  process.stderr.write(`${e.stack || e.message || e}\n`);
  process.exitCode = 1;
});
