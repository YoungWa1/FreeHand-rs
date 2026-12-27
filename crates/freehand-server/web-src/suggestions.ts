/* Suggestions are not drafts. Only accepting one writes to the editor; nothing here ever sends a message. */
(() => {
  const hint = $("next-question"), words = $("next-question-text");
  let job: any = null, navigating = false, inComposition = false;

  const attachments = () => view.images.length || view.files.length || pendingAttachments().length;
  const empty = () => !input.value && !attachments();
  const current = (item: any) => item?.session === view.session && item?.turn === view.state?.suggestion_turn
    && view.state?.next_question && !atWork(view.state);
  // Editing only hides an already-paid-for suggestion; pending requests still get cancelled.
  const restorable: any = () => job?.text && !job.dismissed && current(job) && !attachments();
  const eligible = () => view.session && view.state?.next_question && view.state?.suggestion_turn
    && !atWork(view.state) && !inComposition && !view.popupItems.length && !fileSuggestPending && empty();
  const matches: any = (item: any) => item === job && item.session === view.session
    && item.turn === view.state?.suggestion_turn && eligible();
  const hide: any = () => {
    hint.hidden = true;
    input.removeAttribute("aria-describedby");
  };
  const display: any = (result: any, item = job) => {
    if (!item || !matches(item) || item.dismissed || result.turn !== item.turn) return;
    if (result.status !== "ready" || !result.text) return;
    item.text = result.text;
    words.textContent = result.text;
    words.title = result.text;
    hint.hidden = false;
    input.setAttribute("aria-describedby", "next-question-text");
  };
  const cancel: any = () => {
    hide();
    if (!job || job.dismissed) return;
    job.dismissed = true;
    clearTimeout(job.timer);
    // The turn key also covers cancellation arriving before the request on the server.
    if (job.requested) api(`/api/sessions/${job.session}/suggestion`, {turn: job.turn, cancel: true}).catch(() => {});
  };
  const sync: any = () => {
    if (navigating) return;
    if (!eligible()) {
      if (restorable()) hide(); else cancel();
      return;
    }
    if (job?.session === view.session && job.turn === view.state.suggestion_turn) {
      if (restorable()) display({turn: job.turn, status: "ready", text: job.text});
      return;
    }
    cancel();
    const item: any = job = {session: view.session, turn: view.state.suggestion_turn, dismissed: false};
    item.timer = setTimeout(async () => {
      if (!matches(item) || item.dismissed) return;
      item.requested = true;
      try {
        display(await api(`/api/sessions/${item.session}/suggestion`, {turn: item.turn}), item);
      } catch { /* Optional, and never retry: a failed request may already have incurred a charge. */ }
    }, 250);
  };
  const leave: any = () => {
    navigating = true;
    hide();
    // Navigation is not dismissal. Finished results stay in the server's per-session cache for the return visit.
    if (!job?.text) cancel();
    if (job) clearTimeout(job.timer);
    job = null;
  };
  const resume = () => { navigating = false; sync(); };
  const accept: any = () => {
    if (hint.hidden || !job?.text || !matches(job) || job.dismissed) return false;
    setInput(job.text);
    grow();
    return true;
  };
  const editing = () => { if (restorable()) hide(); else cancel(); };
  const draftChanged: any = () => {
    if (restorable()) {
      if (eligible()) display({turn: job.turn, status: "ready", text: job.text});
      else hide();
    } else if (!empty()) cancel();
  };
  window.freehandSuggestions = {sync, cancel, accept, display, draftChanged, editing, leave, resume};
  input.addEventListener("compositionstart", () => { inComposition = true; editing(); });
  input.addEventListener("compositionend", () => { inComposition = false; draftChanged(); });
  addEventListener("freehand-state", sync);
  addEventListener("pagehide", leave);
  addEventListener("pageshow", resume);
  sync();
})();
