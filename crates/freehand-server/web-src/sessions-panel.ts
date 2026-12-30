// The sidebar: the session list, its ordering, menus and naming actions, loaded before app.js so the page's
// startup can draw it. Split out of app.js (which had grown past 6,900 lines); classic scripts share one global
// scope, so load order is all that matters: this file only declares things (no DOM work at load), and the few
// top-level wrappers below (guard, seen) are self-contained.

const guard = (fn: any, scoped = false) => async (...args: any[]) => {
  const load = sessionLoad;
  try {
    return await fn(...args);
  } catch (err) {
    recordDiag("ui", (err as any)?.stack || (err as any)?.message || err);
    if (!scoped || load === sessionLoad) {
      notice((err as any)?.message || "Something went wrong.", { copyDiag: !(err && (err as any).code) });
    }
    return undefined;
  }
};

// ---- the sidebar --------------------------------------------------------------------------------------------------
async function loadOverview(cwd: any = undefined, current: any = () => true, refreshSidebar = true): Promise<any> {
  // Another choice can arrive while a refresh waits. Asking about the old project before the last choice
  // settles would make its answer stale and send the first message to the old project.
  while (cwd === undefined && view.opening) await view.opening.catch(() => {});
  const req = ((loadOverview as any).req = ((loadOverview as any).req || 0) + 1);
  const target = view.sessionProject;
  const folder = target ? target.path : view.cwd;
  const where = ((loadOverview as any).where = cwd === undefined ? folder : cwd);
  const query = new URLSearchParams();
  if (where === null) query.set("no_project", "1");
  else if (where) query.set("cwd", where);
  const waiting = ((loadOverview as any).waiting ||= new Map());
  waiting.set(req, Date.now());
  let data;
  try {
    data = await api("/api/state" + (String(query) ? `?${query}` : ""));
  } finally {
    waiting.delete(req);
    if ((loadOverview as any).again) queueMicrotask(() => {
      if ((loadOverview as any).again) pollOverview(true);
    });
  }
  // An answer is left out when a later one is already shown or the page has since asked about another folder, not
  // because a later request was made: where an overview takes seconds, requests overlap, and waiting for the last
  // of them kept a session off the sidebar long after an answer that listed it had arrived (#1083).
  if (req < ((loadOverview as any).shown || 0) || where !== (loadOverview as any).where || !current()) return data;
  // A live reply can request another refresh while its session's first project lookup is still pending.
  if (cwd === undefined && target && target !== view.sessionProject && where !== view.cwd) return data;
  (loadOverview as any).shown = req;
  noticeFinished(data);
  if (view.cwd !== data.cwd && target?.path !== data.cwd) loadCommands(data.cwd);
  const previousName = pickerName();
  if (view.sidebar && !refreshSidebar) {
    // A changed overview (for example, a turn from a second window) invalidates the open list, not every tick.
    const { kind, group } = view.sidebar;
    const summary = (o: any) => kind === "projects"
      ? [o.projects_total, o.projects.map((p: any) => [p.path, p.name, p.count, p.archived, p.missing])]
      : sessionGroups(o).find((p) => p.path === group.path);
    refreshSidebar = JSON.stringify(summary(view.overview)) !== JSON.stringify(summary(data));
  }
  view.overview = data;
  if (view.next?.model && view.next.models_scope !== data.models_scope) {
    delete view.next.model;                          // a draft's model belongs to the connection it was picked on
    delete view.next.models_scope;
    keep("next", view.next);
  }
  syncModels();
  const moved = view.cwd !== data.cwd;
  view.cwd = data.cwd;
  drawProjectName();
  if (moved) queueMicrotask(() => dispatchEvent(new Event("freehand-state")));
  if (!view.models) prefetchModels();               // so the model picker opens with its list
  try { localStorage.setItem("freehand.cwd", data.cwd); } catch { /* not kept */ }
  applyTheme(data.theme);
  if (!view.state || pickerName() !== previousName) drawModel();
  $("about").textContent = "";                        // the version is in Settings, About
  drawSessions();
  if (view.sidebar && refreshSidebar) loadSidebarPage();
  return data;
}

// What the sidebar's timer asks. An answer still on its way is waited for: asking again every three seconds of a
// server that takes longer than that only gives it more to do. Half a minute on, the answer is taken not to be coming.
// Each request is waited for by its own age: one that hangs must not hold the timer back once a later one is answered.
function pollOverview(changed = false) {
  // A burst of session events should leave connections free for typing, saving and opening a session. Unlike
  // a timer tick, a change during a slow request needs one more read after the current answer is shown.
  if (changed) (loadOverview as any).again = true;
  const now = Date.now();
  for (const asked of ((loadOverview as any).waiting || new Map()).values()) if (now - asked < 30000) return;
  const refreshSidebar = Boolean((loadOverview as any).again);
  (loadOverview as any).again = false;
  loadOverview(undefined, undefined, refreshSidebar).catch(() => {});
}

function sessionGroups(data: any) {
  return [...(data?.no_project ? [data.no_project] : []), ...(data?.projects || [])];
}

function activityRows(data: any) {
  return [...sessionGroups(data).flatMap((g) => g.sessions), ...(data?.pinned || []), ...(data?.activity || [])];
}

// Sessions that worked when the sidebar was last drawn and do not now: finished, here or elsewhere. The open one
// says so itself (its turn_end); the others, with notifications on, through the system.
function noticeFinished(data: any) {
  const rows = activityRows(data);
  const busy = new Set(rows.filter((r) => r.busy).map((r) => r.id));
  const before = view.busyIds;
  view.busyIds = busy;
  if (!before) return;
  for (const id of before) {
    const row = rows.find((r) => r.id === id);
    if (!busy.has(id) && row && id !== view.session) ended(id, row.title, "The model is done.");
  }
}

// The slash commands that are messages (the person's own, the project's, the skills), for the / menu.
let commandRequest = 0;
async function loadCommands(cwd = view.cwd) {
  const request = ++commandRequest;
  const query = new URLSearchParams(cwd === null ? { no_project: "1" } : { cwd: cwd || "" });
  if (view.session) query.set("session", view.session);
  const data = await api(`/api/commands?${query}`).catch(() => null);
  if (request === commandRequest) view.commands = data?.commands || [];
}

// Which sessions the person has seen finished, kept in this browser: a session that ends while they are elsewhere
// gets a green dot until they open it. One met for the first time counts as seen as it is.
const seen = (() => { try { return JSON.parse(localStorage.getItem("freehand.seen") || "{}"); } catch { return {}; } })();
function markSeen(id: any, at?: any) {
  const updated = Math.max(seen[id] || 0, at || Date.now() / 1000);
  if (seen[id] === updated) return;
  seen[id] = updated;
  // The storage mirror diffs the entire dictionary. Write once for all the rows drawn together.
  if ((markSeen as any).pending) return;
  (markSeen as any).pending = true;
  queueMicrotask(() => {
    (markSeen as any).pending = false;
    keep("freehand.seen", seen);
  });
}

// Undoing "Mark reviewed" in Activity: the time it was seen goes back to what it was (0, never, makes it unread).
function unmarkSeen(id: any, at: any) {
  seen[id] = at || 0;
  try { localStorage.setItem("freehand.seen", JSON.stringify(seen)); } catch { /* private mode: in memory only */ }
}

// A manual reminder, unlike a completion in the background, survives redraws of the open session.
// Opening it again or marking it reviewed replaces this sentinel with a timestamp via markSeen.
const MANUAL_UNREAD = -1;
const readingSession = (id: any) => id === view.session && !document.hidden && seen[id] !== MANUAL_UNREAD;
// A slow overview can arrive on either side of a turn boundary. Only the open session has a live stream.
const liveRow = (s: any) => s.id === view.session && view.state?.id === s.id;
const rowBusy = (s: any) => liveRow(s) ? atWork(view.state) : s.busy;

function sessionTime(s: any) {
  if (!rowBusy(s)) return when(s.asked || s.updated);
  // Tool updates are not new turns. Either the stream or the saved request can have the newer start.
  const since = liveRow(s) ? view.state.since : null;
  return when(Math.max(since || 0, s.asked || 0) || s.updated);
}

const unreadRow = (s: any) => !rowBusy(s) && s.id in seen && !readingSession(s.id)
  && (seen[s.id] === MANUAL_UNREAD || s.updated > seen[s.id] + 1);

// Something left in a session's input, kept in this browser (the server does not know of it)
function hasDraft(id: any) {
  return Boolean((drafts[id] || "").trim() || draftImages[id]?.length || draftFiles[id]?.length);
}

function sessionRow(s: any, meta: any = sessionTime(s), project = false) {
  if (!(s.id in seen) || readingSession(s.id)) markSeen(s.id, s.updated);
  const busy = rowBusy(s), unread = unreadRow(s);
  const drafted = !busy && !unread && hasDraft(s.id);
  const row = el("div", "row" + (s.id === view.session ? " current" : "") + (busy ? " busy" : "")
    + (s.pinned ? " pinned" : ""));
  row.setAttribute("role", "button");
  if (s.id === view.session) row.setAttribute("aria-current", "page");
  if (typeof historyRequest !== "undefined" && s.id === historyRequest?.id) row.setAttribute("aria-busy", "true");
  row.classList.toggle("unread", unread);
  row.tabIndex = 0;
  if (busy || unread) {
    const dot = el("span", "dot " + (busy ? "working" : "unread"));
    // the sidebar is drawn again every few seconds: the flow keeps its phase from the clock, so it never jumps
    if (busy) dot.style.animationDelay = `-${(Date.now() % 5200) / 1000}s`;
    dot.title = busy ? "working" : "Needs review";
    dot.setAttribute("role", "img");
    dot.setAttribute("aria-label", dot.title);
    row.append(dot);
  } else if (drafted) {                              // in the dot's place: the dots say more, and win
    const pen = icon("pencil");
    pen.classList.add("draft");
    pen.setAttribute("role", "img");
    pen.setAttribute("aria-label", "draft in its input");
    pen.removeAttribute("aria-hidden");
    row.append(pen);
  }
  row.classList.toggle("drafted", drafted);
  const more = el("button", "icon x");
  more.type = "button";
  more.setAttribute("aria-label", `Menu of ${s.title || "this session"}`);
  more.dataset.menu = `session:${s.id}`;
  if (document.querySelector(".pop") && view.menuFrom?.dataset.menu === more.dataset.menu) more.classList.add("open");
  more.append(icon("more"));
  more.addEventListener("click", (event: any) => {
    event.stopPropagation();
    popMenu(more, sessionMenu(s.id, s.title, s, more));
  });
  const name = el("span", s.title ? "name raw" : "name", s.title || "(no title)");
  if (s.pinned) {
    const pin = icon("pin");
    pin.setAttribute("aria-label", "pinned");
    pin.setAttribute("role", "img");
    name.prepend(pin);
  }
  // the dot already says a conversation is working: the row keeps its time rather than repeating it in words
  const info = el("span", "meta", s.archived ? `archived · ${meta}` : meta);
  if (s.question_count && s.id !== view.session) {
    // a label in the time's place: the conversation goes nowhere until its questions are answered
    const many = s.question_count > 1;
    info.textContent = many ? `${s.question_count} to answer` : "To answer";
    info.title = many ? `${s.question_count} questions for you` : "1 question for you";
    info.classList.add("asks");
  } else if (project && meta !== "No project") info.classList.add("raw");
  row.append(name, info, more);
  const open = () => {
    $("app").classList.remove("nav");
    drawSideButtons();
    if (historyRequest?.id !== s.id) guard(openSession)(s.id);
  };
  row.addEventListener("click", open);
  // a right-click (or the keyboard's menu key) opens the row's own menu, where a desktop app has it
  row.addEventListener("contextmenu", (event: any) => {
    event.preventDefault();
    closeMenus();
    popMenu(more, sessionMenu(s.id, s.title, s, more));
  });
  row.title = s.title || "";                          // the whole name, where the row cuts it
  row.addEventListener("keydown", (event: any) => {
    if (event.target !== row) return;
    if (event.key === "Enter" || event.key === " ") { event.preventDefault(); open(); }
    if (!view.sidebar && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      event.preventDefault();
      const rows = [...$("sessions").querySelectorAll(".row")];
      const next = rows[rows.indexOf(row) + (event.key === "ArrowDown" ? 1 : -1)];
      if (next) next.focus(); else if (event.key === "ArrowUp" && !find.parentNode.hidden) find.focus();
    }
  });
  return row;
}

// When the rows are out of sight, working takes priority over finished but unread.
function addFoldedDot(label: any, sessions: any) {
  const working = sessions.filter(rowBusy).length;
  const fresh = sessions.filter(unreadRow).length;
  if (!working && !fresh) return;
  const dot = el("span", "dot " + (working ? "working" : "unread"));
  if (working) dot.style.animationDelay = `-${(Date.now() % 5200) / 1000}s`;
  dot.title = working ? `${plural(working, "conversation")} working`
    : `${plural(fresh, "conversation")} finished since you last looked`;
  dot.setAttribute("role", "img");
  dot.setAttribute("aria-label", dot.title);
  label.after(dot);
}

function drawConversationDot() {
  const label = $("conversations-heading");
  label.parentElement.querySelector(".dot")?.remove();
  if (view.sectionsFolded.has("conversations")) addFoldedDot(label, view.overview?.no_project?.sessions || []);
}

function renameProject(p: any) {
  // A sidebar refresh while the menu was open may have replaced its row.
  const head = document.querySelector(`[data-menu="project:${CSS.escape(p.path)}"]`)?.closest(".proj-head");
  const label = head?.querySelector(".name");
  if (!label) return;
  const field: any = el("input");
  field.setAttribute("aria-label", "Project name");
  field.placeholder = "Use folder name";
  field.value = p.name;
  field.addEventListener("click", (event: any) => event.stopPropagation());
  field.addEventListener("contextmenu", (event: any) => event.stopPropagation());
  field.addEventListener("keydown", (event: any) => {
    if (event.key === "F2") event.preventDefault();  // not the session title while editing a project
    if (composing(event)) return;
    if (event.key === "Enter" || event.key === "Escape") {
      event.preventDefault();
      if (event.key === "Escape") field.value = p.name;
      (head as any).focus();
    }
  });
  field.addEventListener("blur", guard(async () => {
    field.replaceWith(label);
    const name = field.value.trim();
    if (name === p.name) return;
    await api("/api/projects/rename", { path: p.path, name });
    await loadOverview();
  }), { once: true });
  label.replaceWith(field);
  field.focus();
  field.select();
}

function projectHead(p: any, open: any, browse = false) {
  const head = el("div", "proj-head");
  head.setAttribute("role", "button");
  head.tabIndex = 0;
  head.title = short(p.path) + (p.missing ? " (this folder is gone)" : "");
  const tools = el("span", "tools");
  const tool = (name: any, label: any, action: any) => {
    const button = el("button", "icon");
    button.type = "button";
    button.title = label;
    button.setAttribute("aria-label", label);
    button.append(icon(name));
    button.addEventListener("click", (event: any) => { event.stopPropagation(); action(button); });
    tools.append(button);
  };
  tool("more", "Project menu", (button: any) => popMenu(button, [
    ...(p.missing ? [] : [
      ["New conversation here", () => openFolder(p.path)],
      ["Rename…", () => renameProject(p)],
    ]),
    ["Copy its path", () => copy(p.path, "path copied")],
    ...(p.archived ? [[`Archived sessions (${p.archived})…`, () => showArchived(p)]] : []),
    "-", ["Remove from the sidebar", () => removeProject(p)],
  ]));
  tools.querySelector("button").dataset.menu = `project:${p.path}`;
  if (!p.missing) tool("plus", `New conversation in ${p.name}`, () => openFolder(p.path));
  // a closed folder for a folded project, an open one for a project whose conversations show
  const mark = icon(open ? "folderOpen" : "folder");
  mark.classList.add("fold-mark");
  head.append(mark, el("span", "name raw", p.name), tools);
  if (browse) {
    head.classList.add("row", "folder");
    head.classList.toggle("current", open);
    tools.before(el("span", "meta", plural(p.count, "session")));
  } else if (!open) addFoldedDot(head.querySelector(".name"), p.sessions);
  const fold = () => {
    if (browse) { browseSidebar("sessions", p); return; }
    if (open) view.folded.add(p.path); else view.folded.delete(p.path);
    keep("folded", [...view.folded]);
    drawSessions();
  };
  head.addEventListener("click", fold);
  head.addEventListener("contextmenu", (event: any) => {
    event.preventDefault();
    closeMenus();
    tools.querySelector("button").click();
  });
  head.addEventListener("keydown", (event: any) => {
    if (event.target !== head || composing(event)) return;
    if (!p.missing && event.key === "F2") {
      event.preventDefault();
      renameProject(p);
    } else if (event.key === " " || event.key === "Enter") { event.preventDefault(); fold(); }
  });
  return head;
}

// Keep the selected item in a short list without expanding every row before it.
function recent(items: any, kind: any, selected: any) {
  const limit = view.overview?.sidebar_limits?.[kind] ?? 8;
  const rows = items.slice(0, limit);
  const current = items.find(selected);
  if (current && !rows.includes(current)) rows[limit - 1] = current;
  return rows;
}

function appendSessions(box: any, group: any) {
  const kind = group.path === null ? "conversations" : "sessions";
  const rows = recent(group.sessions, kind, (s: any) => s.id === view.session);
  for (const s of rows) box.append(sessionRow(s));
  if (!rows.length) box.append(el("div", "none", group.archived ? `Only archived ${kind}` : `No ${kind} yet`));
  if (group.count > rows.length) box.append(viewAll(kind, group));
}

function viewAll(kind: any, group?: any) {
  const button = el("button", "all", `View all ${kind}`);
  button.append(icon("chev"));
  button.dataset.browse = group?.path || kind;
  button.addEventListener("click", () => browseSidebar(kind, group));
  return button;
}

// A project reached through All projects goes back to the same filtered list, then to the original sidebar.
function browseSidebar(kind: any, group: any) {
  if (!find.parentNode.hidden) search(false);
  const parent = view.sidebar, scroll = $("sessions").scrollTop;
  const total = group?.count ?? view.overview.projects_total;
  // The overview already carries the first page. Show it while checking for edits from another window.
  const rows = kind === "projects" ? view.overview.projects
    : sessionGroups(view.overview).find((p) => p.path === group.path)?.sessions || [];
  if (parent) parent.request = null;
  view.sidebar = { kind, group, parent, scroll, query: "", rows, total, matches: rows.length ? total : undefined };
  showSidebarPage();
  loadSidebarPage();
}

function backSidebar() {
  const { parent, scroll, kind, group } = view.sidebar;
  view.sidebar = parent;
  if (parent) {
    showSidebarPage();
    loadSidebarPage();
  } else {
    drawSessions();
    const target = [...$("sessions").querySelectorAll("[data-browse]")]
      .find((b) => b.dataset.browse === (group?.path || kind));
    target?.focus({ preventScroll: true });
  }
  $("sessions").scrollTop = scroll;
}

function showSidebarPage() {
  const { kind, query } = view.sidebar;
  const field = $("history-find");
  field.value = query;
  field.placeholder = `Search ${kind}`;
  field.setAttribute("aria-label", field.placeholder);
  drawSessions();
  $("sessions").scrollTop = 0;
  $("history-back").focus({ preventScroll: true });
}

async function loadSidebarPage(more = false) {
  const page = view.sidebar;
  // A slow response is still useful. Collapse refreshes into one follow-up rather than discarding every answer.
  if (page.request) {
    page.request.refresh = true;
    return;
  }
  const { kind, group, rows, query } = page;
  const params = new URLSearchParams({ kind, q: query });
  if (group?.path) params.set("path", group.path);
  if (more) params.set("offset", rows.length);
  else if (page.pages) params.set("pages", page.pages);
  const request: any = page.request = {};
  const retry = page.failed;
  page.failed = false;
  try {
    const path = `/api/sidebar?${params}`;
    const data = await api(kind === "projects" ? withCwd(path) : path);
    if (page !== view.sidebar || page.request !== request) return;
    page.pages = more ? page.pages + 1 : page.pages || 1;
    request.unchanged = !more && !retry && page.total === data.total && page.matches === data.matches
      && JSON.stringify(rows) === JSON.stringify(data.rows);
    page.rows = more ? rows.concat(data.rows) : data.rows;
    page.matches = data.matches;
    page.total = data.total;
  } catch {
    if (page !== view.sidebar || page.request !== request) return;
    page.failed = true;
  }
  page.request = null;
  if (!request.unchanged) drawSessions();
  if (request.refresh) loadSidebarPage();
  if (request.scrolled) loadMoreSidebar();
}

function sidebarPeriod(s: any, today: any) {
  if (s.pinned) return "Pinned";
  const days = Math.round((today - new Date(s.asked * 1000).setHours(0, 0, 0, 0)) / 86400000);
  return days <= 0 ? "Today" : days === 1 ? "Yesterday" : days <= 7 ? "Previous 7 days" : "Earlier";
}

function drawSidebarPage(page: any) {
  const { kind, group, rows, total } = page;
  const title = kind === "projects" ? "All projects" : kind === "conversations" ? "Conversations" : group.name;
  const count = kind === "sessions" ? plural(total, "session") : total;
  const name = el("span", kind === "sessions" ? "name raw" : "name", title);
  $("history-back").replaceChildren(icon("back"), name, el("span", "meta", count));
  const list = $("history-list"), today = new Date().setHours(0, 0, 0, 0);
  list.replaceChildren();
  let previous;
  for (const item of rows) {
    const period = kind === "projects" ? "Recently active" : sidebarPeriod(item, today);
    if (period !== previous) list.append(el("div", "period", period));
    previous = period;
    list.append(kind === "projects" ? projectHead(item, item.path === place(), true)
      : sessionRow(item));
  }
  if (page.failed) {
    const retry = el("button", "quiet", "Try again");
    retry.addEventListener("click", () => loadSidebarPage());
    list.append(retry);
  } else if (!rows.length) {
    const empty = page.query ? "No matches" : `No ${kind} yet`;
    list.append(el("div", "empty", page.matches === undefined ? "Loading…" : empty));
  }
}

function drawSessions() {
  const active = document.activeElement, root = $("sessions"), scroll = root.scrollTop;
  if ((active as any)?.matches(".proj-head input")) return;  // polling must not discard a name being edited
  const focused: any = root.contains(active as any) ? (active as any).closest?.(".row, .proj-head") : null;
  const menu = (focused?.querySelector("[data-menu]") as any)?.dataset.menu;
  drawSessionLists();
  if (menu && menu !== view.menuFrom?.dataset.menu) {
    const button = [...root.querySelectorAll("[data-menu]")].find((b) => b.dataset.menu === menu);
    const target = (active as any).tagName === "BUTTON" ? button : button?.closest(".row, .proj-head");
    target?.focus({ preventScroll: true });
    root.scrollTop = scroll;
  }
}

function drawSessionLists() {
  const conversations = $("conversation-list"), list = $("project-list"), results = $("session-search");
  const pinnedList = $("pinned-list");
  pinnedList.replaceChildren();
  conversations.replaceChildren();
  list.replaceChildren();
  results.replaceChildren();
  $("sidebar-history").hidden = !view.sidebar;
  if (view.sidebar) {
    for (const id of SECTIONS) $(id).hidden = true;
    results.hidden = true;
    drawSidebarPage(view.sidebar);
    drawActivity();
    drawTitle();
    return;
  }
  $("history-list").replaceChildren();
  const q = view.filter.trim().toLowerCase();
  // conversations outside a project are listed once there are some: an empty heading is not worth its room
  const loose = view.overview?.no_project;
  const none = !loose || (!loose.sessions.length && !loose.archived);
  const pinned = view.overview?.pinned || [];
  $("pinned").hidden = Boolean(q) || !pinned.length;
  $("conversations").hidden = Boolean(q) || none;
  $("projects").hidden = Boolean(q);
  results.hidden = !q;
  stackHeads();
  const projects = view.overview?.projects || [];
  if (q) {                                            // search spans both lists, including their archived sessions
    const found = view.found && view.found.q === q ? view.found : null;
    const named = found ? found.projects : projects.filter((p: any) => projectMatches(p, q) && !p.missing);
    for (const p of named) {
      const row = el("div", "row project");
      row.setAttribute("role", "button");
      row.tabIndex = 0;
      row.title = short(p.path);
      row.append(icon("chev"), el("span", "name raw", p.name), el("span", "meta", plural(p.count || 0, "session")));
      const go = () => { search(false); openFolder(p.path); };
      row.addEventListener("click", go);
      row.addEventListener("keydown", (event: any) => { if (event.key === "Enter") { event.preventDefault(); go(); } });
      results.append(row);
    }
    const hits = found ? found.hits.map((s: any) => [s, s.project])
      : sessionGroups(view.overview).flatMap((p: any) => p.sessions.filter((s: any) => (s.title || "").toLowerCase().includes(q)
        || projectMatches(p, q)).map((s: any) => [s, p.name])).sort((a: any, b: any) => b[0].asked - a[0].asked);
    for (const [s, name] of hits) {
      const row = results.appendChild(sessionRow(s, name, true));
      if (s.line) { row.classList.add("hit"); row.querySelector(".name").after(hitLine(s.line, q, 12)); }
    }
    if (!hits.length && !named.length) results.append(el("div", "empty", found ? "No session matches." : "Searching…"));
    drawActivity();
    return;
  }
  for (const s of pinned) pinnedList.append(sessionRow(s, s.project, true));
  if (!none) appendSessions(conversations, loose);
  drawConversationDot();
  const shown = recent(projects, "projects", (p: any) => p.path === place());
  for (const p of shown) {
    const open = !view.folded.has(p.path);
    const box = el("section", "proj" + (open ? " open" : "") + (p.path === place() ? " here" : ""));
    box.append(projectHead(p, open));
    if (open) appendSessions(box, p);
    list.append(box);
  }
  if (!projects.length) list.append(el("div", "none", "No projects yet"));
  if ((view.overview?.projects_total ?? projects.length) > shown.length) list.append(viewAll("projects"));
  drawActivity();
  drawTitle();
  markStuck();
}

// The sidebar's three headings stay in sight: one whose list is above the fold stacks at the top, one whose list is
// below it at the bottom. Clicked there it scrolls to its list; in its place it folds the list away.
const SECTIONS = ["pinned", "conversations", "projects"];
function stackHeads() {
  const shown = SECTIONS.filter((id) => !$(id).hidden);
  for (const id of SECTIONS) {
    const head = $(id).querySelector(".side-head"), at = shown.indexOf(id);
    head.style.setProperty("--above", String(Math.max(at, 0)));
    head.style.setProperty("--below", String(Math.max(shown.length - 1 - at, 0)));
  }
}

// where a heading is now against where it would be without sticking: "top", "bottom" or ""
function stuck(id: any) {
  const head = $(id).querySelector(".side-head"), mark = $(id).querySelector(".side-mark");
  if (!mark || $(id).hidden) return "";
  const at = head.getBoundingClientRect().top, natural = mark.getBoundingClientRect().bottom;
  return natural > at + 1 ? "bottom" : natural < at - 1 ? "top" : "";
}

function markStuck() {
  for (const id of SECTIONS) {
    if ($(id).hidden) continue;
    const where = stuck(id), head = $(id).querySelector(".side-head");
    head.classList.toggle("stuck-top", where === "top");
    head.classList.toggle("stuck-bottom", where === "bottom");
  }
}

function setupSection(id: any) {
  const box = $(id), head = box.querySelector(".side-head"), root = $("sessions");
  head.before(el("div", "side-mark"));
  head.querySelector("h2").after(icon("chev"));    // after the name, as a hint: the name keeps its place
  head.setAttribute("role", "button");
  head.tabIndex = 0;
  const fold = (on: any) => {
    box.classList.toggle("folded", on);
    head.setAttribute("aria-expanded", String(!on));
    if (on) view.sectionsFolded.add(id); else view.sectionsFolded.delete(id);
    keep("sectionsFolded", [...view.sectionsFolded]);
    if (id === "conversations") drawConversationDot();
  };
  const act = () => {
    const where = stuck(id);
    if (where) {                                      // out of its place: bring its list into sight, unfolded
      if (box.classList.contains("folded")) fold(false);
      const above = Number(head.style.getPropertyValue("--above") || 0);
      const offset = box.querySelector(".side-mark").getBoundingClientRect().bottom - root.getBoundingClientRect().top;
      root.scrollTo({ top: root.scrollTop + offset - above * head.offsetHeight, behavior: "smooth" });
    } else fold(!box.classList.contains("folded"));
    markStuck();
  };
  head.addEventListener("click", (event: any) => { if (!event.target.closest(".side-tools")) act(); });
  head.addEventListener("keydown", (event: any) => {
    if ((event.key === "Enter" || event.key === " ") && event.target === head) { event.preventDefault(); act(); }
  });
  box.classList.toggle("folded", view.sectionsFolded.has(id));
  head.setAttribute("aria-expanded", String(!view.sectionsFolded.has(id)));
}

// Pinned sessions can appear both in their group and at the top of the sidebar.
function drawActivity() {
  const counted = new Set();
  let answers = 0, running = 0, unread = 0;
  for (const s of activityRows(view.overview)) {
    if (counted.has(s.id)) continue;
    counted.add(s.id);
    // A conversation can still be working, or have finished with a question draft open.
    if (liveRow(s) ? view.state.questions?.length : s.question_count) answers++;
    if (rowBusy(s)) running++;
    else if (unreadRow(s)) unread++;
  }
  const link = $("inbox");
  link.classList.toggle("quiet-nav", !answers && !running && !unread);
  link.classList.toggle("live", running > 0);
  const badge = (kind: any, label: any, count: any) => {
    const node = link.querySelector(`.badge.${kind}`);
    node.hidden = !count;
    node.textContent = count > 99 ? "99+" : String(count || "");
    if (kind === "asks" && count) node.prepend(icon("questionCircle"));
    node.title = `${label}: ${count}`;
    node.setAttribute("aria-label", node.title);
  };
  badge("asks", window.freehandI18n.tr("To answer"), answers);
  badge("running", "Running", running);
  badge("unread", "Needs review", unread);
}

// Archived sessions stay out of both lists until restored from their menu.
const showArchived = guard(async (p: any) => {
  const { hits } = await api(p.path === null ? "/api/archived?no_project=1"
    : `/api/archived?path=${encodeURIComponent(p.path)}`);
  const title = p.path === null ? "Archived conversations" : `Archived in ${p.name}`;
  const id = await choose(title, "Open one, then Unarchive it from its menu to list it again.",
    hits.map((s: any) => ({ value: s.id, label: s.title || "(no title)", detail: sessionTime(s) })));
  if (id) await openSession(id);
});

function sessionMenu(id: any, title: any, flags: any = {}, anchor: any = $("more"), extra: any[] = []) {
  const markUnread = () => {
    unmarkSeen(id, MANUAL_UNREAD);
    drawSessions();
    dispatchEvent(new Event("freehand-read-change"));
  };
  return [
    ["Rename", () => renameSession(id, title)],
    ...(flags.archived ? [] : [[flags.pinned ? "Unpin" : "Pin to the top", () => flagSession(id, "pinned",
                                                                                         !flags.pinned)]]),
    ...(flags.archived || atWork(flags) || unreadRow(flags) ? [] : [["Mark as unread", markUnread]]),
    [flags.archived ? "Unarchive" : "Archive", () => flagSession(id, "archived", !flags.archived)],
    [extra.length ? "More actions…" : "Export…", () => popMenu(anchor, [
      ...extra,
      ["Export as a web page", () => { void exportSession(id); }],
      ["Export as Markdown", () => { void exportSession(id, "md"); }],
    ])],
    "-",
    ["Delete", () => deleteSession(id, title), "danger"],
  ];
}

const flagSession = guard(async (id: any, name: any, on: any, undone = false) => {
  const data = await api(`/api/sessions/${id}/flag`, { name, on });
  if (id === view.session) setState(data.state);
  await loadOverview();
  if (view.found) find.dispatchEvent(new Event("input"));     // a search showing it: found again, as it now is
  // archiving takes the session out of sight: one click brings it back, without a search for it
  toast(name === "pinned" ? (on ? "pinned to the top of the list" : "unpinned")
    : on ? "archived: out of the list, and found by search" : "back in the list",
  name === "archived" && on && !undone ? ["Undo", () => flagSession(id, name, false, true)] : null);
});

const renameSession = guard(async (id: any, title: any) => {
  const name = await askText("Rename", "A title for this session.", title || "", { action: "Rename" });
  if (!name) return;
  const data = await api(`/api/sessions/${id}/title`, { title: name });
  if (id === view.session) setState(data.state);
  await loadOverview();
});

const deleteSession = guard(async (id: any, title: any) => {
  const sure = await confirmDialog("Delete this session?", `“${title || id}”\nIt is moved to the trash folder in `
    + "FreeHand-rs's home, not erased. The files it changed stay as they are.", "Delete", { danger: true });
  if (!sure) return;
  view.deleting = id;                                 // its "deleted" event is this tab's own doing
  await api(`/api/sessions/${id}/delete`, {});
  const wasOpen = id === view.session;
  if (wasOpen) clearSession();
  await loadOverview();
  toast("moved to the trash", ["Undo", guard(async () => {
    const back = await api("/api/workbench/restore", { session: null, id });
    await loadOverview();
    if (wasOpen && !view.session) await openSession(back.id);
    toast("restored");
  })]);
});

const NEEDS_MODEL = "Connect a model to send this. Your message stays here until you do.";

// *still*: the same page drawn again in place (after Settings changed), not a new session arriving: it does not write
// itself again
let setupSeen = false;
function welcome(still = false) {
  const box = el("div", "welcome");
  const brand = el("div", "welcome-brand");
  for (const theme of ["light", "dark"]) {
    const logo = el("img", `on-${theme}`);
    logo.src = `logo-on-${theme}.svg`;
    logo.alt = "FreeHand-rs";
    brand.append(logo);
  }
  box.append(brand);
  const ready = !view.overview || view.overview.ready;
  if (ready && $("notice").querySelector("[data-needs-model]")) notice("");   // connected: said and done
  if (!ready) {
    box.append(el("h2", "welcome-title", "Connect a model to start"));
    // the services as Models offers them, each with its brand; one opens Models on adding it
    const setup = el("div", "setup");
    setup.append(el("p", "setup-lede", "Pick the service you have an account with."));
    const tiles = el("div", "setup-tiles");
    for (const [name, detail, tab] of [
      ["ChatGPT", "Use your ChatGPT plan", "chatgpt"],
      ["OpenAI", "API key", "openai"],
      ["Anthropic", "Claude models", "anthropic"],
      ["More services", "DeepSeek, Gemini, Kimi…", "more"]]) {
      const tile = el("button", "setup-tile");
      tile.type = "button";
      tile.dataset.service = tab;
      let mark;
      if (tab === "more") {
        mark = el("span", "svc-mark");
        mark.append(icon("plus"));
      } else mark = serviceTile(tab, name);
      const words = el("span", "words");
      words.append(el("b", "", name), el("span", "", detail));
      tile.append(mark, words, icon("chev"));
      tile.addEventListener("click", () => connect(tab));
      tiles.append(tile);
    }
    setup.append(tiles, el("p", "setup-note", "FreeHand-rs talks to the service directly, with your own account or key."));
    box.append(setup);
    // The page has just been opened and nothing can be sent yet: the cursor does not wait in the message box, though
    // typing still goes there. Whoever then starts or opens a conversation has it there, as ever.
    if (!setupSeen) setTimeout(() => {
      if (box.isConnected && !view.session && document.activeElement === input && !input.value) input.blur();
    });
    setupSeen = true;
    return box;
  }
  const title = el("h2", "welcome-title welcome-tagline");
  const lettering = el("img");
  lettering.src = "welcome-tagline.svg";
  lettering.alt = "Give the model a freehand!";
  title.append(lettering);
  box.append(title);
  if (!still) window.freehandWelcomeMotion?.(box);
  if (view.overview) {                                // the next session's project, or its own persistent folder
    const where = el("button", "chip where");
    where.type = "button";
    const at = place();
    where.title = at === null ? "Each conversation has its own local folder" : short(at);
    // no project is just a conversation, not a place to "work in"
    if (at === null) where.append(icon("folder"), el("b", "", "Conversation"), icon("chev"));
    else where.append(icon("folder"), el("span", "", "Work in"), el("b", "raw", projectName(at)), icon("chev"));
    // chosen, and its sessions and state still on their way: the name is already its own, and shows it is coming
    if (view.going) { where.classList.add("loading"); where.setAttribute("aria-busy", "true"); }
    where.addEventListener("click", () => pickProject(where));
    box.append(where);
  }
  return box;
}

// The welcome page's project picker: a panel of its own, as the model picker is, so that a long list scrolls under
// a search while "Add a project…" stays in reach, and it opens on whichever side of the chip has room.
function pickProject(anchor: any) {
  if (toggleMenuClosed(anchor)) return;
  closeMenus();
  view.menuFrom = anchor;
  anchor.setAttribute("aria-expanded", "true");
  const projects = sessionGroups(view.overview).filter((p) => !p.missing);
  const pop = el("div", "pop projects-menu");
  pop.setAttribute("role", "dialog");
  pop.setAttribute("aria-label", "Choose a project");
  pop.tabIndex = -1;
  const search = el("input");
  search.type = "search";
  search.placeholder = "Search projects";
  search.setAttribute("aria-label", "Search projects");
  search.autocomplete = "off";
  const list = el("div", "project-list");
  list.setAttribute("role", "listbox");
  list.setAttribute("aria-label", "Projects");
  const add = el("button", "project-add");
  add.type = "button";
  add.append(icon("plus"), el("span", "menu-label", "Add a project…"));
  add.addEventListener("click", () => { closeMenus(); addProject(); });
  const folders = el("button", "project-add");
  folders.type = "button";
  folders.append(icon("folder"), el("span", "menu-label", "Additional folders…"));
  folders.addEventListener("click", () => { closeMenus(); additionalDirectories("manage"); });
  let shown: any[] = [], at = -1;
  const pick = (p: any) => { closeMenus(); openFolder(p.path); };
  const mark = () => list.querySelectorAll("button").forEach((b: any, i: any) => {
    b.classList.toggle("on", i === at);
    if (i === at) b.scrollIntoView({ block: "nearest" });
  });
  const draw = () => {
    const q = search.value.trim().toLowerCase();
    shown = projects.filter((p) => !q || `${p.name} ${p.path || ""}`.toLowerCase().includes(q));
    list.replaceChildren();
    shown.forEach((p, i) => {
      const current = p.path === place();
      const row = el("button", (current ? "current" : "") + (p.path === null ? " loose" : ""));
      row.type = "button";
      row.tabIndex = -1;
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(current));
      row.title = p.path === null ? "Each conversation has its own local folder" : p.path;
      const text = el("span", "project-text");
      const label = p.path === null ? el("span", "menu-label", "Conversation") : el("span", "menu-label raw", p.name);
      text.append(label, el("span", "overview-hint", p.path === null ? "Its own folder" : short(p.path)));
      row.append(icon("folder"), text);
      if (current) row.append(icon("check"));
      row.addEventListener("click", () => pick(p));
      row.addEventListener("pointermove", () => { if (at !== i) { at = i; mark(); } });
      list.append(row);
    });
    if (!shown.length) list.append(el("p", "empty", "No project matches"));
    at = q ? (shown.length ? 0 : -1) : shown.findIndex((p) => p.path === place());
    mark();
  };
  const keys = (event: any) => {
    if (event.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (shown.length) at = (at + (event.key === "ArrowDown" ? 1 : shown.length - 1 + (at < 0 ? 1 : 0)))
        % shown.length;
      mark();
    } else if (event.key === "Enter" && shown[at] && !event.target.closest?.(".project-add")) {
      event.preventDefault();
      pick(shown[at]);
    }
  };
  pop.addEventListener("keydown", keys);
  search.addEventListener("input", draw);
  const searchable = projects.length > 6;             // a handful is read at a glance; a search would only crowd it
  if (searchable) pop.append(search);
  pop.append(list, add);
  if (view.cwd) pop.append(folders);
  draw();
  document.body.append(pop);
  const box = anchor.getBoundingClientRect();
  const chrome = pop.offsetHeight - list.offsetHeight;
  const want = Math.min(list.scrollHeight, 320);
  const roomBelow = innerHeight - box.bottom - 16, roomAbove = box.top - 16;
  // below the chip, as its chevron says, over the composer, when a fair part of the list fits there: above, it
  // would cover the page's title
  const below = roomBelow >= Math.min(want + chrome, 260) || roomBelow >= roomAbove;
  list.style.maxHeight = `${Math.max(96, Math.min(want, (below ? roomBelow : roomAbove) - chrome))}px`;
  const left = Math.min(Math.max(box.left + box.width / 2 - pop.offsetWidth / 2, 8), innerWidth - pop.offsetWidth - 8);
  pop.style.left = `${left}px`;
  pop.style.top = `${below ? box.bottom + 6 : Math.max(box.top - pop.offsetHeight - 6, 8)}px`;
  growFrom(pop, box, left, below);
  mark();
  (searchable ? search : pop).focus({ preventScroll: true });
  watchMenu(pop, anchor);
  return pop;
}
