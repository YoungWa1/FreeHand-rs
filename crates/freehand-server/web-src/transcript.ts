// What one session event asks of the open conversation, apart from the page that draws it. The transcript used to
// be "DOM is state": show()/showEvent() in app.ts read and wrote the page, so the ordering rules below (a live
// echo of a history message is not drawn twice, content read while scrolled up is marked unseen, a data-bearing
// event drops a stale retry countdown, when a turn folds into the live box, what an ended turn leaves as a
// receipt) could only be tested through the DOM. They are plain functions over plain values here: `view` is a typed
// ViewState (was `any`) declared once, and app.ts applies the decisions they return to `view` and to the DOM.
// Loaded before app.js (index.html); installed on the single `window.freehandApp` namespace.
"use strict";

/** The display state of the open conversation in app.ts. Fields are as wide as app.ts uses them: the DOM nodes
 *  and the server payloads keep their shape, but no property is invisible to tsc any more (a renamed field or a
 *  typo is a type error instead of `undefined` at run time). Fields created after the initial object are optional. */
interface ViewState {
  cwd?: string | null;
  overview: any;
  session: string | null;
  state: any;
  stream: EventSource | null;
  text: any;
  tool: any;
  group: any;
  working: any;
  pendingRender: boolean;
  paced: Set<any>;
  waiting: any[];
  images: any[];
  turnStart: number;
  label: string;
  workDescription: string;
  filter: string;
  editing: any;
  popupItems: any[];
  popupAt: number;
  popupPick: any;
  drawer: string | null;
  userMessages: Set<string>;
  sending: boolean;
  diag: any[];
  sent: any[];
  files: any[];
  commands: any[];
  /** The sidebar's own page (a project's sessions, all projects, all conversations), or null for the tree. */
  sidebar?: any;
  /** The project being opened, so a second choice can wait for the first (loadOverview in sessions-panel.ts). */
  going?: any;
  /** The events of the journal on screen, as the last history snapshot described them (appendHistory in app.ts). */
  replayed?: any;
  /** Blocking / proactive question requests: request id -> question titles (see lateReply in app.ts). */
  asks: Map<string, string[]>;
  /** Timer for `settleRetry`: a retried request that answered without text yet (app.ts). */
  retrySettle?: any;
  /** Turn number of the reply being written (app.ts replyTurn / sayNode). */
  replyTurn?: number;
  /** A project lookup just started by opening a session (openSession in app.ts). */
  sessionProject?: any;
  busyIds: Set<string> | null;
  changes: any;
  retry: any;
  retryTimer: any;
  callNodes: Set<any>;
  assetTicket: string;
  assetTimer: any;
  latestSettle: number;
  folded: Set<string>;
  sectionsFolded: Set<string>;
  next: any;
  replaying: boolean;
  clock: number;
  relist: boolean;
  sentAt: number;
  seq: number;
  settingInput: boolean;
  unseenContent: boolean;
  reconnecting: boolean;
  arriving?: any;
  asked?: { n?: number; text?: string } | null;
  replayRoot?: any;
  deleting?: any;
  found?: any;
  menuFrom?: any;
  modelEfforts?: any;
  models?: any;
  modelsContext?: any;
  modelsError?: any;
  modelsLoading?: any;
  nextWorktree?: any;
  notify?: any;
  opening?: any;
  sentPics?: any;
  shelling?: any;
  stuck?: boolean;
  thinking?: any;
  drawerCommit?: any;
}

/** What the reducer helpers below need to read of the view. */
type SeenState = Pick<ViewState, "userMessages" | "replaying" | "stuck" | "retry" | "state">;

/** What show() decides before the event is drawn: drop a duplicate, remember the message, flag unseen content, and
 *  clear a stale retry countdown. Pure: the caller applies the returned flags to `view`. */
interface ShowStep {
  skip: boolean;
  /** Key to record in view.userMessages (a person's message drawn for the first time). */
  record: string | null;
  /** Content arrived while the person was reading further up. */
  unseen: boolean;
  /** A data-bearing event arrived: the retry countdown (if any) no longer applies. */
  clearRetry: boolean;
}

/** What show() does once the event has been drawn, against the state the page holds then. */
interface AfterEvent {
  /** Open the live turn box: a message or a model call while the model works (a model call opens it either way). */
  ensureLive: boolean;
  /** Fold what follows into the live turn box. */
  foldLive: boolean;
}

/** What an ended turn leaves behind: whether the call is rolled back, whether the reply keeps its place marked as
 *  cut, the receipt text, and whether an unsent message goes back to the input. */
interface TurnOutcome {
  status: string;
  /** The turn ended normally (replied/done): no receipt. */
  good: boolean;
  rollback: boolean;
  /** The interrupted reply keeps what it wrote, marked as cut (the caller takes view.text.node before closing). */
  cut: boolean;
  /** Receipt text; "" when the turn succeeded. */
  text: string;
  /** The message that was not sent goes back to the input (only live, never while replaying history). */
  giveBack: boolean;
}

interface FreehandTranscript {
  /** Whether the model works on this session: here, or in another FreeHand-rs process (the terminal, another window). */
  atWork(state: any): boolean;
  /** The key naming a person's message: its turn when sent, else its stream position. */
  userMessageKey(ev: SseEvent): string | null;
  showStep(seen: SeenState, ev: SseEvent, atBottom: boolean): ShowStep;
  afterEvent(state: any, ev: SseEvent): AfterEvent;
  turnOutcome(ev: SseEvent, replaying: boolean, hasText: boolean): TurnOutcome;
}

interface FreehandApp {
  transcript: FreehandTranscript;
}

interface Window {
  freehandApp: FreehandApp;
}

(() => {
  function atWork(state: any): boolean {
    return Boolean(state && (state.busy || state.elsewhere));
  }

  // Events that belong to the live turn and fold into its box while the model works.
  const FOLDS_LIVE = new Set(["model_call", "tool_start", "tool_end", "context_edit"]);

  // Events that carry something the turn said (or did): a pending retry countdown is stale from the first of them on.
  const TURN_DATA = new Set(["reasoning", "text", "tool_start", "assistant", "context_edit", "turn_end", "interrupt",
    "retry_end", "transport_fallback"]);

  // Events whose content, arriving while the person is scrolled up, is marked unseen.
  const UNSEEN_TYPES = new Set(["text", "assistant", "user", "tool_start", "tool_end", "tool_output", "reasoning"]);

  // How a turn that did not end normally is explained in its receipt (turn_end.summary wins when the server sends one).
  const ENDINGS: Record<string, string> = {
    interrupted: "Stopped",
    stopped_refusal: "The provider's safety classifier stopped this response; nothing from it was kept.",
    context_full: "The conversation no longer fits the model's context window.",
    stopped_usage_limit: "Usage limit reached.",
    stopped_max_turns: "Stopped at the limit of model calls for one turn.",
    stopped_max_cost: "Stopped at this session's cost limit.",
  };

  // Statuses that mean the model call in flight did not happen and its "being called" row must go.
  const ROLLBACK_STATUS = new Set(["error", "stopped_usage_limit", "stopped_refusal", "context_full"]);

  /* History and a live echo can name the same message; identical text in another turn is still a new one. */
  function userMessageKey(ev: SseEvent): string | null {
    if (ev.type !== "user") return null;
    return !ev.queued && Number.isSafeInteger(ev.n) ? `turn:${ev.n}`
      : Number.isSafeInteger(ev.seq) ? `event:${ev.seq}` : null;
  }

  function showStep(seen: SeenState, ev: SseEvent, atBottom: boolean): ShowStep {
    const record = userMessageKey(ev);
    if (record !== null && seen.userMessages.has(record)) {
      return { skip: true, record: null, unseen: false, clearRetry: false };
    }
    const unseen = !seen.replaying && !atBottom && Boolean(ev.delta || ev.text || ev.type.startsWith("tool_"))
      && UNSEEN_TYPES.has(ev.type);
    return { skip: false, record, unseen, clearRetry: Boolean(seen.retry) && TURN_DATA.has(ev.type) };
  }

  function afterEvent(state: any, ev: SseEvent): AfterEvent {
    const busy = atWork(state);
    return {
      ensureLive: (ev.type === "user" || ev.type === "model_call") && (busy || ev.type === "model_call"),
      foldLive: FOLDS_LIVE.has(ev.type) && busy,
    };
  }

  function turnOutcome(ev: SseEvent, replaying: boolean, hasText: boolean): TurnOutcome {
    const status = ev.status || "";
    const good = status === "replied" || status === "done";
    return {
      status,
      good,
      rollback: ROLLBACK_STATUS.has(status),
      cut: status === "interrupted" && hasText && !replaying,
      text: good ? "" : ev.summary || ENDINGS[status] || "The turn failed.",
      giveBack: !replaying && Boolean(ev.give_back && ev.give_back.length),
    };
  }

  window.freehandApp = {
    transcript: { atWork, userMessageKey, showStep, afterEvent, turnOutcome },
  };
})();
