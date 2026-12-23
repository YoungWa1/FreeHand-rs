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
// Projects past the first few dozen, and the sessions of a project past its first few dozen, are asked for when the
// person asks to see them ("Show more"): the list is complete, and what is polled stays small.
async function loadOverview(cwd: any, current = () => true) {
  const req = ((loadOverview as any).req = ((loadOverview as any).req || 0) + 1);
  const where = cwd === undefined ? view.cwd : cwd;
  const query = new URLSearchParams();
  if (where === null) query.set("no_project", "1");
  else if (where) query.set("cwd", where);
  if (view.projectsShown) query.set("projects", String(view.projectsShown));
  if (view.unfolded.size) query.set("all", [...view.unfolded].filter((p) => p !== null).join("\n"));
  if (view.unfolded.has(null)) query.set("all_no_project", "1");
  const data = await api("/api/state" + (String(query) ? `?${query}` : ""));
  if (req !== (loadOverview as any).req || !current()) return data;
  noticeFinished(data);
  if (view.cwd !== data.cwd) loadCommands(data.cwd);
  const previousName = pickerName();
  view.overview = data;
  if (view.next?.model && view.next.models_scope !== data.models_scope) {
    delete view.next.model;                          // a draft's model belongs to the connection it was picked on
    delete view.next.models_scope;
    keep("next", view.next);
  }
  syncModels();
  const moved = view.cwd !== data.cwd;
  view.cwd = data.cwd;
  if (moved) queueMicrotask(() => dispatchEvent(new Event("freehand-state")));
  if (!view.models) prefetchModels();               // so the model picker opens with its list
  try { localStorage.setItem("freehand.cwd", data.cwd); } catch { /* not kept */ }
  applyTheme(data.theme);
  if (!view.state || pickerName() !== previousName) drawModel();
  $("about").textContent = "";                        // the version is in Settings, About
  drawSessions();
  return data;
}

function sessionGroups(data: any) {
  return [...(data?.no_project ? [data.no_project] : []), ...(data?.projects || [])];
}

// Sessions that worked when the sidebar was last drawn and do not now: finished, here or elsewhere. The open one
// says so itself (its turn_end); the others, with notifications on, through the system.
function noticeFinished(data: any) {
  const rows = sessionGroups(data).flatMap((p) => p.sessions);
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
async function loadCommands(cwd = view.cwd) {
  const query = new URLSearchParams(cwd === null ? { no_project: "1" } : { cwd: cwd || "" });
  if (view.session) query.set("session", view.session);
  try {
    view.commands = (await api(`/api/commands?${query}`)).commands || [];
  } catch {
    view.commands = [];
  }
}

const SHOWN = 6;                                      // leave room for both conversations and projects

// Which sessions the person has seen finished, kept in this browser: a session that ends while they are elsewhere
// gets a green dot until they open it. One met for the first time counts as seen as it is.
const seen = (() => { try { return JSON.parse(localStorage.getItem("freehand.seen") || "{}"); } catch { return {}; } })();
function markSeen(id: any, at: any) {
  seen[id] = Math.max(seen[id] || 0, at || Date.now() / 1000);
  try { localStorage.setItem("freehand.seen", JSON.stringify(seen)); } catch { /* private mode: in memory only */ }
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
const unreadRow = (s: any) => !s.busy && s.id in seen && !readingSession(s.id)
  && (seen[s.id] === MANUAL_UNREAD || s.updated > seen[s.id] + 1);

// Something left in a session's input, kept in this browser (the server does not know of it)
function hasDraft(id: any) {
  return Boolean((drafts[id] || "").trim() || draftImages[id]?.length || draftFiles[id]?.length);
}

// Status takes precedence over recency, so a finished or reviewed session cannot split the working ones.
// Within each status, keep pinned sessions first and otherwise retain the server's order.
function orderSessions(sessions: any) {
  const rank = (s: any) => s.busy ? 0 : unreadRow(s) ? 1 : hasDraft(s.id) ? 2 : 3;
  return [...sessions].sort((a, b) => rank(a) - rank(b) || Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)));
}

function sessionRow(s: any, meta: any) {
  if (!(s.id in seen) || readingSession(s.id)) markSeen(s.id, s.updated);
  const unread = unreadRow(s);
  const drafted = !s.busy && !unread && hasDraft(s.id);
  const row = el("div", "row" + (s.id === view.session ? " current" : "") + (s.busy ? " busy" : "")
    + (s.pinned ? " pinned" : ""));
  row.setAttribute("role", "button");
  if (s.id === view.session) row.setAttribute("aria-current", "page");
  row.classList.toggle("unread", unread);
  row.tabIndex = 0;
  if (s.busy || unread) {
    const dot = el("span", "dot " + (s.busy ? "working" : "unread"));
    // the sidebar is drawn again every few seconds: the flow keeps its phase from the clock, so it never jumps
    if (s.busy) dot.style.animationDelay = `-${(Date.now() % 5200) / 1000}s`;
    dot.title = s.busy ? "working" : "Needs review";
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
  const name = el("span", "name", s.title || "(no title)");
  if (s.pinned) {
    const pin = icon("pin");
    pin.setAttribute("aria-label", "pinned");
    pin.setAttribute("role", "img");
    name.prepend(pin);
  }
  // the dot already says a conversation is working: the row keeps its time rather than repeating it in words
  row.append(name, el("span", "meta", s.archived ? `archived · ${meta}` : meta), more);
  const open = async () => {
    $("app").classList.remove("nav");
    drawSideButtons();
    row.setAttribute("aria-busy", "true");
    try { await guard(openSession)(s.id); }
    finally { row.removeAttribute("aria-busy"); }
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
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {    // through the list, as in a menu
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
  const working = sessions.filter((s: any) => s.busy).length;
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

function projectHead(p: any, open: any) {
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
    ...(p.missing ? [] : [["New conversation here", () => openFolder(p.path)]]),
    ["Copy its path", () => copy(p.path, "path copied")],
    ...(p.archived ? [[`Archived sessions (${p.archived})…`, () => showArchived(p)]] : []),
    "-", ["Remove from the sidebar", () => removeProject(p)],
  ]));
  tools.querySelector("button").dataset.menu = `project:${p.path}`;
  if (!p.missing) tool("plus", `New conversation in ${p.name}`, () => openFolder(p.path));
  // a closed folder for a folded project, an open one for a project whose conversations show
  const mark = icon(open ? "folderOpen" : "folder");
  mark.classList.add("fold-mark");
  head.append(mark, el("span", "name", p.name), tools);
  if (!open) addFoldedDot(head.querySelector(".name"), p.sessions);
  const fold = () => {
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
    if ((event.key === "Enter" || event.key === " ") && event.target === head) { event.preventDefault(); fold(); }
  });
  return head;
}

function appendSessions(box: any, group: any) {
  const sessions = orderSessions(group.sessions);
  const at = sessions.findIndex((s) => s.id === view.session);
  const count = view.unfolded.has(group.path) ? sessions.length : Math.max(SHOWN, at + 1);
  for (const s of sessions.slice(0, count)) box.append(sessionRow(s, when(s.updated)));
  if (!group.sessions.length) {
    const kind = group.path === null ? "conversations" : "sessions";
    box.append(el("div", "none", group.archived ? `Only archived ${kind}` : `No ${kind} yet`));
  }
  if (group.count > count) {
    const all = el("button", "all", `Show ${group.count - count} more`);
    all.type = "button";
    all.addEventListener("click", guard(async () => {
      const had = view.unfolded.has(group.path);
      view.unfolded.add(group.path);
      if (had || group.sessions.length >= group.count) drawSessions();
      else { all.disabled = true; await (loadOverview as any)(); }      // the rest of them, from the server
    }));
    box.append(all);
  } else if (view.unfolded.has(group.path) && group.count > SHOWN) {
    const fewer = el("button", "all", "Show fewer");
    fewer.type = "button";
    fewer.addEventListener("click", () => { view.unfolded.delete(group.path); drawSessions(); });
    box.append(fewer);
  }
}

function drawSessions() {
  const active = document.activeElement, root = $("sessions"), scroll = root.scrollTop;
  const focused = root.contains(active) ? active!.closest?.(".row") : null;
  const menu = (focused?.querySelector("[data-menu]") as any)?.dataset.menu;
  drawSessionLists();
  if (menu) {
    const button = [...root.querySelectorAll("[data-menu]")].find((b) => b.dataset.menu === menu);
    const target = active!.tagName === "BUTTON" ? button : button?.closest(".row");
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
    const named = found ? found.projects : projects.filter((p: any) => p.name.toLowerCase().includes(q) && !p.missing);
    for (const p of named) {
      const row = el("div", "row project");
      row.setAttribute("role", "button");
      row.tabIndex = 0;
      row.title = short(p.path);
      row.append(icon("chev"), el("span", "name", p.name), el("span", "meta", plural(p.count || 0, "session")));
      const go = () => { search(false); openFolder(p.path); };
      row.addEventListener("click", go);
      row.addEventListener("keydown", (event: any) => { if (event.key === "Enter") { event.preventDefault(); go(); } });
      results.append(row);
    }
    const hits = found ? found.hits.map((s: any) => [s, s.project])
      : sessionGroups(view.overview).flatMap((p) => p.sessions.filter((s: any) => (s.title || "").toLowerCase().includes(q)
        || p.name.toLowerCase().includes(q)).map((s: any) => [s, p.name])).sort((a, b) => b[0].asked - a[0].asked);
    for (const [s, name] of hits) {
      const row = results.appendChild(sessionRow(s, name));
      if (s.line) { row.classList.add("hit"); row.querySelector(".name").after(hitLine(s.line, q, 12)); }
    }
    if (!hits.length && !named.length) results.append(el("div", "empty", found ? "No session matches." : "Searching…"));
    drawActivity();
    return;
  }
  for (const s of orderSessions(pinned)) pinnedList.append(sessionRow(s, s.project));
  if (!none) appendSessions(conversations, loose);
  drawConversationDot();
  for (const p of projects) {
    const open = !view.folded.has(p.path);
    const box = el("section", "proj" + (open ? " open" : "") + (p.path === view.cwd ? " here" : ""));
    box.append(projectHead(p, open));
    if (open) appendSessions(box, p);
    list.append(box);
  }
  if (!projects.length) list.append(el("div", "none", "No projects yet"));
  const more = (view.overview?.projects_total || 0) - projects.length;
  if (more > 0) {                                     // the projects past the first ones
    const all = el("button", "all projects", `Show ${plural(more, "more project")}`);
    all.type = "button";
    all.addEventListener("click", guard(async () => {
      all.disabled = true;
      view.projectsShown = projects.length + 60;
      await (loadOverview as any)();
    }));
    list.append(all);
  }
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
  let running = 0, unread = 0;
  for (const s of [...sessionGroups(view.overview).flatMap((g) => g.sessions), ...(view.overview?.pinned || [])]) {
    if (counted.has(s.id)) continue;
    counted.add(s.id);
    if (s.busy) running++;
    else if (unreadRow(s)) unread++;
  }
  const link = $("inbox");
  link.classList.toggle("quiet-nav", !running && !unread);
  link.classList.toggle("live", running > 0);
  const badge = (kind: any, label: any, count: any) => {
    const node = link.querySelector(`.badge.${kind}`);
    node.hidden = !count;
    node.textContent = count > 99 ? "99+" : String(count || "");
    node.title = `${label}: ${count}`;
    node.setAttribute("aria-label", node.title);
  };
  badge("running", "Running", running);
  badge("unread", "Needs review", unread);
}

// Archived sessions stay out of both lists until restored from their menu.
const showArchived = guard(async (p: any) => {
  const { hits } = await api(p.path === null ? "/api/archived?no_project=1"
    : `/api/archived?path=${encodeURIComponent(p.path)}`);
  const title = p.path === null ? "Archived conversations" : `Archived in ${p.name}`;
  const id = await choose(title, "Open one, then Unarchive it from its menu to list it again.",
    hits.map((s: any) => ({ value: s.id, label: s.title || "(no title)", detail: when(s.updated) })));
  if (id) await (openSession as any)(id);
});

function sessionMenu(id: any, title: any, flags = {}, anchor = $("more"), extra: any[] = []) {
  const markUnread = () => {
    unmarkSeen(id, MANUAL_UNREAD);
    drawSessions();
    dispatchEvent(new Event("freehand-read-change"));
  };
  return [
    ["Rename", () => renameSession(id, title)],
    ...((flags as any).archived ? [] : [[(flags as any).pinned ? "Unpin" : "Pin to the top", () => flagSession(id, "pinned",
                                                                                         !(flags as any).pinned)]]),
    ...((flags as any).archived || atWork(flags) || unreadRow(flags) ? [] : [["Mark as unread", markUnread]]),
    [(flags as any).archived ? "Unarchive" : "Archive", () => flagSession(id, "archived", !(flags as any).archived)],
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
  await (loadOverview as any)();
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
  await (loadOverview as any)();
});

const deleteSession = guard(async (id: any, title: any) => {
  const sure = await confirmDialog("Delete this session?", `“${title || id}”\nIt is moved to the trash folder in `
    + "FreeHand-rs's home, not erased. The files it changed stay as they are.", "Delete", { danger: true });
  if (!sure) return;
  view.deleting = id;                                 // its "deleted" event is this tab's own doing
  await api(`/api/sessions/${id}/delete`, {});
  const wasOpen = id === view.session;
  if (wasOpen) clearSession();
  await (loadOverview as any)();
  toast("moved to the trash", ["Undo", guard(async () => {
    const back = await api("/api/workbench/restore", { session: null, id });
    await (loadOverview as any)();
    if (wasOpen && !view.session) await (openSession as any)(back.id);
    toast("restored");
  })]);
});

const NEEDS_MODEL = "Connect a model to send this. Your message stays here until you do.";

// *still*: the same page drawn again in place (after Settings changed), not a new session arriving: it does not write
// itself again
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
    box.append(el("h2", "welcome-title", "Welcome to FreeHand-rs"));
    // the services as Models offers them, each with its brand; one opens Models on adding it
    const setup = el("div", "setup");
    setup.append(el("p", "setup-lede", "Pick the service you have an account with to start."));
    const tiles = el("div", "setup-tiles");
    for (const [name, detail, tab] of [
      ["ChatGPT", "Use your ChatGPT plan", "chatgpt"],
      ["OpenAI", "API key", "openai"],
      ["Anthropic", "Claude models", "anthropic"],
      ["More services", "DeepSeek, OpenRouter, Gemini, Kimi, Qwen…", "more"]]) {
      const tile = el("button", "setup-tile");
      tile.type = "button";
      tile.dataset.service = tab;
      let mark;
      if (tab === "more") {
        mark = el("span", "svc-mark");
        mark.append(icon("plus"));
      } else mark = serviceTile(tab, name.slice(0, 1));
      const words = el("span", "words");
      words.append(el("b", "", name), el("span", "", detail));
      tile.append(mark, words, icon("chev"));
      tile.addEventListener("click", () => connect(tab));
      tiles.append(tile);
    }
    setup.append(tiles, el("p", "setup-note", "FreeHand-rs talks to the service directly, with your own account or key."));
    box.append(setup);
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
    where.title = view.cwd === null ? "Each conversation has its own local folder" : short(view.cwd);
    // no project is just a conversation, not a place to "work in"
    if (view.cwd === null) where.append(icon("folder"), el("b", "", "Conversation"), icon("chev"));
    else where.append(icon("folder"), el("span", "", "Work in"), el("b", "", baseName(view.cwd)), icon("chev"));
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
  let shown: any = [], at = -1;
  const pick = (p: any) => { closeMenus(); openFolder(p.path); };
  const mark = () => list.querySelectorAll("button").forEach((b: any, i: any) => {
    b.classList.toggle("on", i === at);
    if (i === at) b.scrollIntoView({ block: "nearest" });
  });
  const draw = () => {
    const q = search.value.trim().toLowerCase();
    shown = projects.filter((p) => !q || `${p.name} ${p.path || ""}`.toLowerCase().includes(q));
    list.replaceChildren();
    shown.forEach((p: any, i: any) => {
      const current = p.path === view.cwd;
      const row = el("button", (current ? "current" : "") + (p.path === null ? " loose" : ""));
      row.type = "button";
      row.tabIndex = -1;
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(current));
      row.title = p.path === null ? "Each conversation has its own local folder" : p.path;
      const text = el("span", "project-text");
      text.append(el("span", "menu-label", p.path === null ? "Conversation" : p.name),
                  el("span", "overview-hint", p.path === null ? "Its own folder" : short(p.path)));
      row.append(icon("folder"), text);
      if (current) row.append(icon("check"));
      row.addEventListener("click", () => pick(p));
      row.addEventListener("pointermove", () => { if (at !== i) { at = i; mark(); } });
      list.append(row);
    });
    if (!shown.length) list.append(el("p", "empty", "No project matches"));
    at = q ? (shown.length ? 0 : -1) : shown.findIndex((p: any) => p.path === view.cwd);
    mark();
  };
  const keys: any = (event: any) => {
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
