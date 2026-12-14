#!/usr/bin/env node
import { createHash } from "node:crypto";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const TESTS_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(TESTS_DIR, "../../..");
const DEMO_ROOT = path.join(REPO_ROOT, "prototypes/macos-three-column-ui");
const V1_SOURCE_PATH = "prototypes/macos-three-column-ui/index.html";
const V1_ARCHIVE_PATH = "prototypes/macos-three-column-ui/v1/index.html";
const V1_MANIFEST = {
  commit: "4231706",
  sourceSHA256: "7f6b3333b768e2ff4ea45e6c0e8bdabfc1dac840756f7a4fc02d9f6ee358a7b2",
  archiveSHA256: "a5b86e294f64bfbc196bcdbc9adbf03e511eb6eb0ccf56abddcc7aa3d4b237aa",
};
const VIEWPORTS = [
  [1280, 800],
  [1440, 960],
  [1600, 1020],
];
const WINDOW_IDS = [
  "gitWindow",
  "documentWindow",
  "mindmapWindow",
  "agentWindow",
  "propertyWindow",
];
const MAIN_REQUIRED_LABELS = [
  "NAVIGATION SIDEBAR",
  "EXTENSION / STAGING",
  "FILE WORKSPACE",
  "FILE TABS",
  "WORKSPACE TOOLBAR",
  "PATH + FILE CANVAS",
  "INSPECTOR",
  "STATUS",
];
const INDEPENDENT_REQUIRED_LABELS = [
  "GIT WORKSPACE",
  "COMMIT INFO",
  "DIFF PREVIEW",
  "DOCUMENT TABS",
  "DOCUMENT TOOLBAR",
  "CANVAS + INSPECTOR",
  "SHEET TABS",
  "MINDMAP TOOLBAR",
  "MINDMAP CANVAS",
  "TOPIC INSPECTOR",
  "AGENT WORKSPACE",
  "WORKSPACES + SESSIONS + CHAT",
  "PROPERTIES WORKSPACE",
  "TREEMAP + SELECTION",
];

let passed = 0;
let failed = 0;

function check(name, condition, details) {
  if (condition) {
    passed += 1;
    console.log(`PASS ${name}`);
    return;
  }
  failed += 1;
  console.error(`FAIL ${name}`);
  if (details !== undefined) {
    console.error(typeof details === "string" ? details : JSON.stringify(details, null, 2));
  }
}

function sha256(value) {
  return createHash("sha256").update(value).digest("hex");
}

function gitOutput(args) {
  return execFileSync("git", args, {
    cwd: REPO_ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
}

async function verifyV1Freeze() {
  const source = gitOutput(["show", `${V1_MANIFEST.commit}:${V1_SOURCE_PATH}`]);
  const archive = await readFile(path.join(REPO_ROOT, V1_ARCHIVE_PATH), "utf8");
  const versions = await readFile(path.join(DEMO_ROOT, "VERSIONS.md"), "utf8");
  const sourceHash = sha256(source);
  const archiveHash = sha256(archive);
  const sourceLines = source.split("\n");
  const archiveLines = archive.split("\n");
  const changes = [];

  if (sourceLines.length === archiveLines.length) {
    sourceLines.forEach((line, index) => {
      if (line !== archiveLines[index]) {
        changes.push({
          line: index + 1,
          source: line,
          archive: archiveLines[index],
        });
      }
    });
  }

  const titleOnly = changes.some(({ source: before, archive: after }) =>
    before.includes("<title>") &&
    after.includes("<title>") &&
    after.includes("Interaction V1")
  );
  const brandOnly = changes.some(({ source: before, archive: after }) =>
    before.includes('class="brand-kicker"') &&
    after.includes('class="brand-kicker"') &&
    after.includes("INTERACTION V1")
  );
  const privacyPathOnly = changes.some(({ source: before, archive: after }) =>
    before.includes("/Users/") &&
    after.includes("~/Kite/")
  );

  check("V1 source SHA-256 matches manifest", sourceHash === V1_MANIFEST.sourceSHA256, { sourceHash });
  check("V1 archive SHA-256 matches manifest", archiveHash === V1_MANIFEST.archiveSHA256, { archiveHash });
  check(
    "VERSIONS.md publishes the same V1 freeze manifest",
    versions.includes(V1_MANIFEST.commit) &&
      versions.includes(V1_MANIFEST.sourceSHA256) &&
      versions.includes(V1_MANIFEST.archiveSHA256)
  );
  check(
    "V1 differs only by archive labels and privacy-sanitized demo path",
    changes.length === 3 && titleOnly && brandOnly && privacyPathOnly,
    changes
  );
}

function findChrome() {
  const candidates = [
    process.env.CHROME_BIN,
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
  ].filter(Boolean);
  for (const candidate of candidates) {
    if (existsSync(candidate)) return candidate;
  }
  for (const command of ["google-chrome", "chromium", "chromium-browser"]) {
    try {
      const resolved = execFileSync("which", [command], { encoding: "utf8" }).trim();
      if (resolved) return resolved;
    } catch {
      // Try the next candidate.
    }
  }
  throw new Error("Chrome/Chromium was not found. Set CHROME_BIN to a compatible executable.");
}

async function startStaticServer() {
  const server = createServer(async (request, response) => {
    try {
      const requestURL = new URL(request.url || "/", "http://127.0.0.1");
      const pathname = decodeURIComponent(requestURL.pathname);
      let filePath = path.resolve(DEMO_ROOT, `.${pathname}`);
      if (filePath !== DEMO_ROOT && !filePath.startsWith(`${DEMO_ROOT}${path.sep}`)) {
        response.writeHead(403);
        response.end("Forbidden");
        return;
      }
      if ((await stat(filePath)).isDirectory()) filePath = path.join(filePath, "index.html");
      const body = await readFile(filePath);
      const extension = path.extname(filePath);
      const contentType = extension === ".html" ? "text/html; charset=utf-8" : "application/octet-stream";
      response.writeHead(200, { "content-type": contentType, "cache-control": "no-store" });
      response.end(body);
    } catch {
      response.writeHead(404);
      response.end("Not found");
    }
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  return server;
}

class CDPClient {
  static async connect(url) {
    const socket = new WebSocket(url);
    await new Promise((resolve, reject) => {
      socket.addEventListener("open", resolve, { once: true });
      socket.addEventListener("error", reject, { once: true });
    });
    return new CDPClient(socket);
  }

  constructor(socket) {
    this.socket = socket;
    this.nextID = 0;
    this.pending = new Map();
    this.onEvent = null;
    socket.addEventListener("message", (event) => {
      const message = JSON.parse(event.data);
      if (message.id && this.pending.has(message.id)) {
        const pending = this.pending.get(message.id);
        this.pending.delete(message.id);
        if (message.error) pending.reject(new Error(JSON.stringify(message.error)));
        else pending.resolve(message.result);
        return;
      }
      this.onEvent?.(message);
    });
  }

  send(method, params = {}) {
    return new Promise((resolve, reject) => {
      const id = ++this.nextID;
      this.pending.set(id, { resolve, reject });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }

  close() {
    this.socket.close();
  }
}

async function launchChrome() {
  const profile = await mkdtemp(path.join(tmpdir(), "kite-interaction-v2-"));
  const child = spawn(findChrome(), [
    "--headless=new",
    "--remote-debugging-port=0",
    `--user-data-dir=${profile}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--disable-gpu",
    "--metrics-recording-only",
    "--mute-audio",
    "about:blank",
  ], { stdio: ["ignore", "ignore", "pipe"] });

  let stderr = "";
  const websocketURL = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`Chrome did not expose CDP.\n${stderr}`)), 12_000);
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
      const match = stderr.match(/DevTools listening on (ws:\/\/[^\s]+)/);
      if (match) {
        clearTimeout(timer);
        resolve(match[1]);
      }
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`Chrome exited before CDP was ready (code ${code}).\n${stderr}`));
    });
    child.once("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
  });

  return { child, profile, websocketURL };
}

async function connectPage(browserWebSocketURL) {
  const browser = await CDPClient.connect(browserWebSocketURL);
  const { targetId } = await browser.send("Target.createTarget", { url: "about:blank" });
  const endpoint = new URL(browserWebSocketURL);
  let pageInfo;
  for (let attempt = 0; attempt < 50; attempt += 1) {
    const targets = await (await fetch(`http://${endpoint.host}/json/list`)).json();
    pageInfo = targets.find((target) => target.id === targetId);
    if (pageInfo?.webSocketDebuggerUrl) break;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  if (!pageInfo?.webSocketDebuggerUrl) throw new Error("Could not attach to the Chrome page target.");
  const page = await CDPClient.connect(pageInfo.webSocketDebuggerUrl);
  await page.send("Page.enable");
  await page.send("Runtime.enable");
  await page.send("Log.enable");
  await page.send("Accessibility.enable");
  return { browser, page };
}

function sleep(milliseconds) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

async function waitFor(predicate, timeout = 8_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) return;
    } catch {
      // Retry while navigation is in flight.
    }
    await sleep(50);
  }
  throw new Error(`Timed out after ${timeout}ms waiting for browser state.`);
}

async function main() {
  if (typeof WebSocket === "undefined") {
    throw new Error("Node 22+ with the built-in WebSocket is required.");
  }

  await verifyV1Freeze();

  const server = await startStaticServer();
  const origin = `http://127.0.0.1:${server.address().port}`;
  const chrome = await launchChrome();
  const { browser, page } = await connectPage(chrome.websocketURL);
  const pageErrors = [];

  page.onEvent = (message) => {
    if (message.method === "Runtime.exceptionThrown") {
      pageErrors.push({
        type: "exception",
        text: message.params.exceptionDetails?.text,
        description: message.params.exceptionDetails?.exception?.description,
      });
    } else if (message.method === "Log.entryAdded" && message.params.entry.level === "error") {
      pageErrors.push({ type: "log", text: message.params.entry.text, source: message.params.entry.source });
    } else if (message.method === "Runtime.consoleAPICalled" && message.params.type === "error") {
      pageErrors.push({
        type: "console",
        text: message.params.args?.map((arg) => arg.value ?? arg.description).join(" "),
      });
    }
  };

  async function evaluate(expression) {
    const result = await page.send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
      userGesture: true,
    });
    if (result.exceptionDetails) {
      throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
    }
    return result.result.value;
  }

  async function navigate(url, width, height, readyExpression = 'document.readyState === "complete" && !!document.getElementById("mainWindow")') {
    pageErrors.length = 0;
    await page.send("Emulation.setDeviceMetricsOverride", {
      width,
      height,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await page.send("Page.navigate", { url });
    await waitFor(() => evaluate(readyExpression));
    await sleep(300);
  }

  async function dispatchKey(properties) {
    await evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", ${JSON.stringify({
      bubbles: true,
      cancelable: true,
      ...properties,
    })}))`);
    await sleep(100);
  }

  try {
    await page.send("Emulation.setEmulatedMedia", { features: [] });
    await navigate(
      `${origin}/?theme=light&glass=off&annotate=1&window=documentWindow#interaction-audit`,
      1440,
      960,
      'location.pathname === "/v2/" && document.readyState === "complete" && !document.getElementById("documentWindow").hidden'
    );
    const route = await evaluate(`({
      path: location.pathname,
      search: location.search,
      hash: location.hash,
      theme: document.body.className,
      annotate: document.body.classList.contains("annotate"),
      glassOff: document.body.classList.contains("glass-off"),
      documentVisible: !document.getElementById("documentWindow").hidden
    })`);
    check(
      "root preserves query/hash and redirects to V2",
      route.path === "/v2/" &&
        route.search === "?theme=light&glass=off&annotate=1&window=documentWindow" &&
        route.hash === "#interaction-audit" &&
        route.theme.includes("theme-light") &&
        route.annotate &&
        route.glassOff &&
        route.documentVisible,
      route
    );
    check("root/V2 boot has no page errors", pageErrors.length === 0, pageErrors);

    for (const [width, height] of VIEWPORTS) {
      await navigate(`${origin}/v2/?annotate=1`, width, height);
      const layout = await evaluate(`(() => {
        const rect = (selector) => {
          const element = document.querySelector(selector);
          if (!element) return null;
          const bounds = element.getBoundingClientRect();
          return {
            x: bounds.x, y: bounds.y, right: bounds.right, bottom: bounds.bottom,
            width: bounds.width, height: bounds.height
          };
        };
        const labels = [...document.querySelectorAll("[data-label]")]
          .filter((element) => element.getClientRects().length)
          .map((element) => element.dataset.label);
        const colors = {
          sidebar: getComputedStyle(document.querySelector("#mainSidebar")).getPropertyValue("--annotation-color").trim(),
          extension: getComputedStyle(document.querySelector("#extensionWorkspace")).getPropertyValue("--annotation-color").trim(),
          workspace: getComputedStyle(document.querySelector(".workspace")).getPropertyValue("--annotation-color").trim(),
          inspector: getComputedStyle(document.querySelector(".inspector")).getPropertyValue("--annotation-color").trim()
        };
        return {
          viewport: [innerWidth, innerHeight],
          page: [document.documentElement.scrollWidth, document.documentElement.scrollHeight],
          main: rect("#mainWindow"),
          tabs: rect(".content-tab-bar"),
          toolbar: rect("#mainToolbar"),
          canvas: rect("#contentCanvas"),
          status: rect(".status-bar"),
          search: rect(".search-island"),
          sidebar: rect("#mainSidebar"),
          inspector: rect(".inspector"),
          labels: [...new Set(labels)],
          colors
        };
      })()`);
      const prefix = `${width}x${height}`;
      check(
        `${prefix} page and main window stay inside viewport`,
        layout.page[0] <= width &&
          layout.page[1] <= height &&
          layout.main.x >= 0 &&
          layout.main.y >= 0 &&
          layout.main.right <= width + 0.5 &&
          layout.main.bottom <= height + 0.5,
        layout
      );
      check(
        `${prefix} tabs, toolbar, canvas and status follow the vertical contract`,
        layout.tabs.bottom <= layout.toolbar.y + 0.5 &&
          layout.toolbar.bottom <= layout.canvas.y + 0.5 &&
          Math.abs(layout.status.bottom - layout.main.bottom) <= 1.5,
        { tabs: layout.tabs, toolbar: layout.toolbar, canvas: layout.canvas, status: layout.status, main: layout.main }
      );
      check(
        `${prefix} sidebar spans the full column and search stays right-aligned`,
        Math.abs(layout.sidebar.y - layout.main.y) <= 1.5 &&
          Math.abs(layout.sidebar.bottom - layout.main.bottom) <= 1.5 &&
          layout.search.right <= layout.toolbar.right + 1,
        { sidebar: layout.sidebar, search: layout.search, toolbar: layout.toolbar }
      );
      check(
        `${prefix} four-region layout annotations are complete`,
        MAIN_REQUIRED_LABELS.every((label) => layout.labels.includes(label)) &&
          layout.colors.sidebar === "#6e9dff" &&
          layout.colors.extension === "#ef7730" &&
          layout.colors.workspace === "#58cf98" &&
          layout.colors.inspector === "#b598ff",
        { missing: MAIN_REQUIRED_LABELS.filter((label) => !layout.labels.includes(label)), colors: layout.colors }
      );

      await evaluate(`(() => {
        for (const id of ${JSON.stringify(WINDOW_IDS)}) {
          if (document.getElementById(id).hidden) openWindow(id);
        }
        return true;
      })()`);
      await sleep(350);
      const independentLabels = await evaluate(`[...new Set([...document.querySelectorAll("[data-label]")]
        .filter((element) => element.getClientRects().length)
        .map((element) => element.dataset.label))]`);
      check(
        `${prefix} independent-window annotations are complete`,
        INDEPENDENT_REQUIRED_LABELS.every((label) => independentLabels.includes(label)),
        { missing: INDEPENDENT_REQUIRED_LABELS.filter((label) => !independentLabels.includes(label)) }
      );
      const windows = await evaluate(`(() => Object.fromEntries(${JSON.stringify(WINDOW_IDS)}.map((id) => {
        const windowElement = document.getElementById(id);
        const bounds = windowElement.getBoundingClientRect();
        const sidebar = windowElement.querySelector("[data-editor-sidebar]")?.getBoundingClientRect();
        const workspace = windowElement.querySelector(".editor-workspace")?.getBoundingClientRect();
        return [id, {
          hidden: windowElement.hidden,
          ariaHidden: windowElement.getAttribute("aria-hidden"),
          rect: { x: bounds.x, y: bounds.y, right: bounds.right, bottom: bounds.bottom, width: bounds.width, height: bounds.height },
          overflow: [windowElement.scrollWidth - windowElement.clientWidth, windowElement.scrollHeight - windowElement.clientHeight],
          sidebarWidth: sidebar?.width || 0,
          workspaceWidth: workspace?.width || 0
        }];
      })))()`);
      for (const windowID of WINDOW_IDS) {
        const value = windows[windowID];
        check(
          `${prefix} ${windowID} stays inside viewport without clipping`,
          !value.hidden &&
            value.ariaHidden === "false" &&
            value.rect.x >= 0 &&
            value.rect.y >= 0 &&
            value.rect.right <= width + 0.5 &&
            value.rect.bottom <= height + 0.5 &&
            value.overflow[0] <= 1 &&
            value.overflow[1] <= 1 &&
            value.sidebarWidth > 0 &&
            value.workspaceWidth > 0,
          value
        );
      }
      check(`${prefix} demo has no page errors`, pageErrors.length === 0, pageErrors);
    }

    await page.send("Emulation.setEmulatedMedia", {
      features: [
        { name: "prefers-reduced-motion", value: "reduce" },
        { name: "prefers-reduced-transparency", value: "reduce" },
      ],
    });
    await navigate(`${origin}/v2/?window=documentWindow`, 1440, 960);
    const reduced = await evaluate(`(() => {
      const appWindow = document.querySelector(".app-window");
      const island = document.querySelector(".island");
      const editorWindow = document.getElementById("documentWindow");
      return {
        motionMatches: matchMedia("(prefers-reduced-motion: reduce)").matches,
        transparencyMatches: matchMedia("(prefers-reduced-transparency: reduce)").matches,
        animationDuration: getComputedStyle(editorWindow).animationDuration,
        transitionDuration: getComputedStyle(editorWindow).transitionDuration,
        appBackdrop: getComputedStyle(appWindow).backdropFilter,
        webkitAppBackdrop: getComputedStyle(appWindow).webkitBackdropFilter,
        islandBackdrop: getComputedStyle(island).backdropFilter,
        webkitIslandBackdrop: getComputedStyle(island).webkitBackdropFilter
      };
    })()`);
    check(
      "prefers-reduced-motion disables animation and transition",
      reduced.motionMatches &&
        Number.parseFloat(reduced.animationDuration) === 0 &&
        Number.parseFloat(reduced.transitionDuration) === 0,
      reduced
    );
    check(
      "prefers-reduced-transparency removes backdrop filters",
      reduced.transparencyMatches &&
        reduced.appBackdrop === "none" &&
        reduced.islandBackdrop === "none" &&
        (reduced.webkitAppBackdrop ?? "none") === "none" &&
        (reduced.webkitIslandBackdrop ?? "none") === "none",
      reduced
    );
    await page.send("Emulation.setEmulatedMedia", { features: [] });

    await navigate(`${origin}/v2/`, 1440, 960);
    let activeTab = await evaluate('document.querySelector(`[data-tab-id][aria-selected="true"] .tab-label`).textContent');
    check("keyboard tab baseline is Design System", activeTab === "Design System", activeTab);
    await dispatchKey({ key: "2", ctrlKey: true });
    activeTab = await evaluate('document.querySelector(`[data-tab-id][aria-selected="true"] .tab-label`).textContent');
    check("Ctrl+2 switches to the Kite tab", activeTab === "Kite", activeTab);
    await dispatchKey({ key: "Tab", metaKey: true });
    activeTab = await evaluate('document.querySelector(`[data-tab-id][aria-selected="true"] .tab-label`).textContent');
    check("Command+Tab switches tabs in the demo event model", activeTab === "Design System", activeTab);
    await dispatchKey({ key: "Tab", metaKey: true, shiftKey: true });
    activeTab = await evaluate('document.querySelector(`[data-tab-id][aria-selected="true"] .tab-label`).textContent');
    check("Command+Shift+Tab reverses tabs in the demo event model", activeTab === "Kite", activeTab);
    await dispatchKey({ key: "1", metaKey: true });
    activeTab = await evaluate('document.querySelector(`[data-tab-id][aria-selected="true"] .tab-label`).textContent');
    check("Command+1 selects the first tab", activeTab === "Design System", activeTab);

    await dispatchKey({ key: "t", metaKey: true });
    const curtain = await evaluate(`({
      hidden: document.getElementById("tabCurtain").hidden,
      focus: document.activeElement?.id,
      rows: document.querySelectorAll('#tabCurtainList [role="option"]').length
    })`);
    check("Command+T opens the recent-directory curtain with search focus", !curtain.hidden && curtain.focus === "tabCurtainSearch" && curtain.rows > 0, curtain);
    await dispatchKey({ key: "Escape" });
    const curtainClosed = await evaluate(`({
      hidden: document.getElementById("tabCurtain").hidden,
      focus: document.activeElement?.id
    })`);
    check("Escape closes the curtain and restores focus", curtainClosed.hidden && curtainClosed.focus === "newTabButton", curtainClosed);

    await dispatchKey({ key: "l", metaKey: true });
    const pathEditor = await evaluate(`({
      exists: !!document.getElementById("pathEdit"),
      focus: document.activeElement?.id,
      value: document.getElementById("pathEdit")?.value || ""
    })`);
    check("Command+L enters path editing", pathEditor.exists && pathEditor.focus === "pathEdit" && pathEditor.value.includes("~/Kite/"), pathEditor);

    await navigate(`${origin}/v2/`, 1440, 960);
    await evaluate('setView("columns")');
    await sleep(150);
    const wheel = await evaluate(`(() => {
      const view = document.getElementById("columnsView");
      view.scrollLeft = 0;
      view.dispatchEvent(new WheelEvent("wheel", {
        deltaY: 180, shiftKey: true, bubbles: true, cancelable: true
      }));
      return { left: view.scrollLeft, scrollWidth: view.scrollWidth, clientWidth: view.clientWidth };
    })()`);
    check("Shift+wheel scrolls the column view horizontally", wheel.left > 0 && wheel.scrollWidth > wheel.clientWidth, wheel);

    await navigate(`${origin}/v2/`, 1440, 960);
    await dispatchKey({ key: "g", metaKey: true, shiftKey: true });
    await dispatchKey({ key: "m", metaKey: true, shiftKey: true });
    await dispatchKey({ key: "e", metaKey: true, shiftKey: true });
    const routedWindows = await evaluate(`({
      git: !document.getElementById("gitWindow").hidden,
      mindmap: !document.getElementById("mindmapWindow").hidden,
      document: !document.getElementById("documentWindow").hidden,
      active: state.activeWindow
    })`);
    check(
      "Command+Shift+G/M/E route to independent windows",
      routedWindows.git && routedWindows.mindmap && routedWindows.document && routedWindows.active === "documentWindow",
      routedWindows
    );

    await navigate(`${origin}/v2/?window=documentWindow`, 1440, 960);
    await evaluate('document.querySelector(`[data-doc-setting="auto-save"]`).click()');
    const marker = "PROGRAMMATIC-LIVE-AUDIT-363";
    await evaluate(`(() => {
      const editor = document.getElementById("markdownEditor");
      editor.value += "\\n\\n## Programmatic Live Audit\\n\\n**${marker}**";
      editor.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: "audit" }));
      return true;
    })()`);
    await sleep(120);
    const programmaticLive = await evaluate(`({
      saveText: document.getElementById("docSaveState").textContent,
      dirty: !document.querySelector(".doc-tab.active .dirty").hidden,
      liveText: document.getElementById("markdownLiveEditor").innerText,
      liveHTML: document.getElementById("markdownLiveEditor").innerHTML,
      source: document.getElementById("markdownEditor").value
    })`);
    check(
      "programmatic source updates rerender the live Markdown canvas",
      programmaticLive.liveText.includes("Programmatic Live Audit") &&
        programmaticLive.liveText.includes(marker) &&
        programmaticLive.liveHTML.includes("<strong>"),
      programmaticLive
    );
    check(
      "Markdown source changes enter dirty state",
      programmaticLive.saveText === "未保存" && programmaticLive.dirty,
      programmaticLive
    );
    await sleep(850);
    const dirtyAfterWait = await evaluate(`({
      saveText: document.getElementById("docSaveState").textContent,
      dirty: !document.querySelector(".doc-tab.active .dirty").hidden
    })`);
    check("disabled auto-save preserves dirty state", dirtyAfterWait.saveText === "未保存" && dirtyAfterWait.dirty, dirtyAfterWait);
    await evaluate('document.getElementById("docSaveCommand").click()');
    await sleep(50);
    const saved = await evaluate(`({
      saveText: document.getElementById("docSaveState").textContent,
      dirty: !document.querySelector(".doc-tab.active .dirty").hidden
    })`);
    check("manual save clears dirty state", saved.saveText === "已保存" && !saved.dirty, saved);
    await evaluate('setDocumentMode("split")');
    await sleep(150);
    const split = await evaluate(`(() => {
      const editor = document.getElementById("markdownEditor").getBoundingClientRect();
      const preview = document.getElementById("markdownPreview").getBoundingClientRect();
      return {
        mode: document.getElementById("documentCanvas").className,
        editorVisible: editor.width > 0 && editor.height > 0,
        previewVisible: preview.width > 0 && preview.height > 0,
        previewHasMarker: document.getElementById("markdownPreview").innerText.includes("${marker}")
      };
    })()`);
    check(
      "split mode shows source and rendered preview together",
      split.mode.includes("mode-split") && split.editorVisible && split.previewVisible && split.previewHasMarker,
      split
    );
    await evaluate('setDocumentMode("live")');
    await evaluate(`(() => {
      const live = document.getElementById("markdownLiveEditor");
      live.insertAdjacentHTML("beforeend", "<p><strong>DIRECT-LIVE-AUDIT-363</strong></p>");
      live.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: "direct" }));
      return true;
    })()`);
    const directLive = await evaluate(`({
      source: document.getElementById("markdownEditor").value,
      live: document.getElementById("markdownLiveEditor").innerText
    })`);
    check(
      "direct live-canvas edits synchronize back to Markdown source",
      directLive.source.includes("DIRECT-LIVE-AUDIT-363") && directLive.live.includes("DIRECT-LIVE-AUDIT-363"),
      directLive
    );

    const accessibilityTree = await page.send("Accessibility.getFullAXTree");
    const accessibilityNodes = accessibilityTree.nodes.map((node) => ({
      role: node.role?.value,
      name: node.name?.value,
    }));
    const requiredAccessibilityNodes = [
      ["application", "Kite 主窗口"],
      ["dialog", "Markdown 文档编辑器独立窗口"],
      ["tablist", "文档视图模式"],
      ["article", "实时 Markdown 编辑画布"],
    ];
    check(
      "Chrome accessibility tree exposes the main application and live editor",
      requiredAccessibilityNodes.every(([role, name]) => accessibilityNodes.some((node) => node.role === role && node.name === name)),
      requiredAccessibilityNodes.filter(([role, name]) => !accessibilityNodes.some((node) => node.role === role && node.name === name))
    );

    await navigate(`${origin}/v2/?window=agentWindow`, 1440, 960);
    const agentWorkspaceLayout = await evaluate(`(() => ({
      workspaceRail: Boolean(document.querySelector(".agent-workspace-rail")),
      sessionRail: Boolean(document.querySelector(".agent-session-rail")),
      chat: Boolean(document.querySelector(".agent-window-chat")),
      navigatorWidth: document.querySelector("#agentWindow .editor-window-sidebar")?.getBoundingClientRect().width || 0,
      workspaceCount: document.querySelectorAll("[data-agent-select-folder]").length,
      hasOpenProject: Boolean(document.querySelector("[data-agent-open-project]")),
      hasArchiveAction: Boolean(document.querySelector("[data-agent-archive-folder]"))
    }))()`);
    check(
      "Agent window exposes dedicated workspace, session, chat, and workspace actions",
      agentWorkspaceLayout.workspaceRail &&
        agentWorkspaceLayout.sessionRail &&
        agentWorkspaceLayout.chat &&
        agentWorkspaceLayout.navigatorWidth >= 180 &&
        agentWorkspaceLayout.navigatorWidth <= 212 &&
        agentWorkspaceLayout.workspaceCount >= 2 &&
        agentWorkspaceLayout.hasOpenProject &&
        agentWorkspaceLayout.hasArchiveAction,
      agentWorkspaceLayout
    );
    const ime = await evaluate(`(() => {
      const input = document.querySelector("[data-agent-input]");
      const count = () => document.querySelectorAll("[data-agent-message-id]").length;
      const before = count();
      input.focus();
      input.value = "中文输入";
      input.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
      input.dispatchEvent(new InputEvent("input", {
        bubbles: true, data: "中文输入", inputType: "insertCompositionText", isComposing: true
      }));
      input.dispatchEvent(new KeyboardEvent("keydown", {
        key: "Enter", code: "Enter", bubbles: true, cancelable: true, isComposing: true, keyCode: 229
      }));
      const during = count();
      input.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "中文输入" }));
      input.dispatchEvent(new KeyboardEvent("keydown", {
        key: "Enter", code: "Enter", bubbles: true, cancelable: true, isComposing: false
      }));
      return { before, during, after: count() };
    })()`);
    check(
      "Agent IME composition Enter is suppressed before committed Enter sends",
      ime.during === ime.before && ime.after > ime.before,
      ime
    );
    check("Agent window has no page errors", pageErrors.length === 0, pageErrors);
  } finally {
    page.close();
    browser.close();
    chrome.child.kill("SIGTERM");
    await Promise.race([once(chrome.child, "exit").catch(() => {}), sleep(1_500)]);
    await new Promise((resolve) => server.close(resolve));
    await rm(chrome.profile, { recursive: true, force: true }).catch(() => {});
  }

  console.log(`SUMMARY ${passed} passed, ${failed} failed`);
  if (failed > 0) process.exitCode = 1;
}

main().catch((error) => {
  console.error(error.stack || error);
  process.exitCode = 1;
});
