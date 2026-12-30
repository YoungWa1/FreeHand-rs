// Contract types for the classic scripts of crates/freehand-server/web-src: what crosses the page's boundary with
// the outside world (the session event stream, the /api answers, the desktop shell's preload bridge) and the few
// objects the scripts hand to each other through `window`. Declarations only: build.mjs skips *.d.ts, nothing here
// changes what the page runs. A field renamed on the Rust side or in desktop/src/preload.ts is meant to surface as
// a type error in these files instead of as an `undefined` read at run time.
//
// The internals are still largely `any` (view, the DOM helpers): these types describe the boundary, not the whole
// page. `unknown` is used only where a value is checked before use (parseSseEvent in app.ts).

// ---- the /api surface ---------------------------------------------------------------------------------------------

/** What a failing /api answer says: the server's message plus the fields it attaches (`code`, `project`, ...). */
interface ApiError {
  error?: string;
  /** e.g. "needs_trust" when POST /api/sessions refuses a folder the page has not been told to trust. */
  code?: string;
  httpStatus?: number;
  project?: string;
}

/** POST /api/sessions */
interface SessionCreated {
  id: string;
}

/** GET /api/ticket?scope=...&held=...: the short-lived, path-scoped ticket for images, PDFs and EventSource. */
interface TicketResponse {
  ticket: string;
  /** Seconds the ticket stays valid; the page renews it at half its life (app.ts scheduleAssetTicket). */
  expires_in?: number;
}

/** GET /api/sessions/:id?history=recent|sent: the opening state of one conversation (app.ts openSession). */
interface SessionLoad {
  state: SessionState;
  /** Emit cursor of the history snapshot: the event stream starts after it (`after=<seq>`). */
  seq?: number | null;
  history?: SseEvent[];
  older?: boolean | null;
  previews?: unknown[];
  /** The reply still being written, when the conversation is opened mid-turn. */
  said?: string;
  said_turn?: number;
  asset_ticket?: string;
  asset_ticket_expires_in?: number;
}

/**
 * The session state the page draws from: `state` of GET /api/sessions/:id and of the `hello` / `external` events.
 * Only the fields the page reaches through a typed path are listed; the rest is still read through `view.state`
 * (any), so an unlisted field cannot cause a false error here.
 */
interface SessionState {
  busy?: boolean;
  elsewhere?: boolean;
  cwd?: string;
  project?: string | null;
  title?: string;
  retry?: unknown;
  transport_notice?: unknown;
  next_question?: unknown;
  suggestion_turn?: unknown;
}

// ---- the session event stream (GET /api/sessions/:id/events, text/event-stream) -----------------------------------

/** Every `type` the stream (and the journal replay on history) carries; see showEvent() in app.ts. */
type SseEventType =
  | "deleted" | "suggestion" | "hello" | "idle" | "user" | "returned" | "queue_changed" | "unqueued"
  | "shared" | "title" | "shell_start" | "shell" | "model_call" | "text" | "assistant" | "reasoning"
  | "thought" | "block_end" | "tool_start" | "tool_output" | "tool_end" | "tool" | "compaction_start"
  | "compaction" | "context_edit" | "finish" | "changes" | "external" | "flags" | "interrupt" | "stopping"
  | "retry" | "retry_end" | "transport_fallback" | "turn_end" | "questions_changed" | "question_drafts"
  | "turn_resume";

/**
 * One event of the stream, as app.ts show()/showEvent() read it. The server sends a flat JSON object per event and
 * only the fields of that event's `type` are present, so everything but `type` is optional. Fields whose type
 * differs between events (`images`: a count on `user`, an array on `done`; `state`: only on hello/external) are
 * left `any`, as before — the point of this interface is the discriminant and the names of the fields in use.
 */
interface SseEvent {
  type: SseEventType;
  seq?: number;
  /** Wall clock of the event, in seconds since the epoch (the page keeps view.clock in ms). */
  at?: number;
  /** Turn number of a `user` message (history and live echo of one message share it). */
  n?: number;
  queued?: boolean;
  status?: string;
  text?: string;
  delta?: string;
  texts?: string[];
  args?: Record<string, unknown>;
  name?: string;
  command?: string;
  output?: string;
  rc?: number;
  shared?: boolean;
  note?: string;
  viewed?: boolean;
  you?: boolean;
  summary?: string;
  cut?: string;
  kept?: boolean;
  done?: boolean;
  problem?: string;
  title?: string;
  message?: string;
  detail?: string;
  commit?: string;
  to?: string;
  queue_id?: string;
  /** Retry countdown shared by `retry` / `retry_end`. */
  attempt?: number;
  retry_at?: number;
  wait_s?: number;
  /** `changes`: one row per changed file, with its line counts. */
  files?: { added?: number; deleted?: number; [key: string]: unknown }[];
  /** `user` / `returned`: attachments; the count on some events is a number instead (see above, hence any). */
  images?: any;
  /** `returned`: the id of the queued message coming back to the input (ackReturns in state.ts). */
  return_id?: string;
  pics?: string[];
  pictures?: string[];
  returned_images?: unknown[];
  /** `turn_end`: what could not be sent back to the input. */
  not_sent?: string[];
  give_back?: string[];
  /** `hello` / `external`: the state the page should draw (see SessionState). */
  state?: SessionState;
  snapshot?: Record<string, unknown>;
  resumed?: boolean;
  history?: SseEvent[];
  /** `turn_end`: the journal snapshot could not be written beside the turn's end. */
  snapshot_warning?: string;
  /** turn number of a turn_end / model_call / assistant text, and of the resume ("continue from the last step") answer. */
  turn?: number;
  /** `tool` / `tool_end`: when a blocking question was asked (seconds since the epoch). */
  asked_at?: number;
  /** `text`: buffered history followed `hello` before `bufferedThrough`; shown at once. */
  buffered?: boolean;
  /** `question_drafts`: the check token echoed back to POST /api/sessions/:id/question-draft. */
  check?: string;
  /** `tool` / `tool_end`: the question request id; `question_drafts` answer ids; `answer` pairs. */
  request?: string;
  answers?: unknown;
  questions?: unknown;
  draft?: unknown;
}

// ---- the desktop shell's preload bridge (desktop/src/preload.ts -> window.freehandDesktop) ------------------------

/** The page look passed with a notification, so the notice window matches the page (desktop/src/notice-page.ts). */
interface DesktopLook {
  ok?: boolean;
  dark?: boolean;
  lang?: string;
}

/** What `check-updates` answers: desktop/src/updates.ts CheckResult, or the { ok: false, error } failure shape. */
interface UpdateCheckResult {
  ok?: boolean;
  error?: string;
  available?: boolean;
  version?: string;
  latest?: string;
  url?: string;
  notes?: string;
  sha256?: string;
  signed?: boolean;
  message?: string;
}

/** What `install-update` answers: desktop/src/updates.ts InstallResult. */
interface UpdateInstallResult {
  ok: boolean;
  error?: string;
}

/**
 * `window.freehandDesktop`, exposed by desktop/src/preload.ts. Every member is optional on purpose: the page talks
 * to whatever shell build it was loaded by (`desktop && desktop.notify`, `desktop?.setShortcuts?.(...)`), and an
 * older shell simply lacks the newer members. `platform` is the one member always there.
 */
interface DesktopBridge {
  /** process.platform: "darwin", "win32" or "linux". */
  readonly platform: string;
  pickFolder?(): Promise<string | null>;
  lastFolder?(): Promise<string | null>;
  rememberFolder?(folder: string | null): void;
  /** Keyboard chords by action name ("new": "Mod+N", ...); main.ts validates them against its own allow-list. */
  setShortcuts?(keys: Record<string, string>): Promise<unknown>;
  saveAs?(name: string): Promise<string | null>;
  restartService?(): Promise<{ ok: boolean }>;
  checkUpdates?(): Promise<UpdateCheckResult | null>;
  installUpdate?(url: string): Promise<UpdateInstallResult | null>;
  /** Draft recovery in the shell: the changes made while the local service was unreachable (desktop/src/recovery.ts). */
  saveUIState?(changes: Record<string, unknown>): Promise<void>;
  ackUIState?(changes: Record<string, unknown>): Promise<void>;
  attention?(): void;
  focus?(): void;
  notify?(title: string, body: string, id: string, look: DesktopLook): void;
  /** The file's path on disk, "" for one that has none (a pasted image, for instance). */
  pathFor?(file: File): string;
  /** A data: URL thumbnail of the file, "" when the shell has none. */
  thumbnailFor?(file: File): Promise<string>;
  /** Menu commands: (name, value) such as ("new", null) or ("workbench", "files"). */
  onCommand?(listener: (name: string, value: unknown) => void): void;
  /** Windows title bar overlay colour (desktop/src/main.ts), follows the page's theme. */
  setTitleBar?(color: string): void;
  automaticUpdates?(value?: boolean): Promise<boolean>;
  quitFreehand?(): Promise<unknown>;
}

// ---- what the scripts hand each other through `window` ------------------------------------------------------------

/** window.freehandAuthHeaders (auth.ts): the Authorization header of the one-time address token. */
type FreehandAuthHeaders = () => Record<string, string>;

/** window.freehandLanguage (i18n.ts): the interface language ("zh" or "en") chosen in the workbench. */
type FreehandLanguage = (value: string) => Promise<void> | void;

/** window.freehandI18n (i18n.ts): the locale packs and the page's translation helpers. */
interface FreehandI18n {
  languages: Map<string, string>;
  browserLanguage(): string;
  dateLocale(): string | undefined;
  translate(source: string): string;
  tr(english: string, ...values: unknown[]): string;
}

/** window.freehandNewSession (panels.ts): the extra fields POST /api/sessions takes for a new conversation. */
type FreehandNewSession = () => { worktree?: string };

/** window.freehandPen (pen.ts): the stroke of one closed outline, written up to the fraction k in [0, 1]. */
type FreehandPen = (path: Element, step?: number) => { length: number; at(k: number): string };

/** window.freehandOutline (pen.ts): the outline's points, or null when the path is not one outline pen can read. */
type FreehandOutline = (d: string, step?: number) => number[][] | null;

/** window.freehandWelcomeMotion (welcome-motion.ts): whether the welcome page's opening animation plays. */
type FreehandWelcomeMotion = (box: Element) => boolean;

/** window.freehandStorage (state.ts): the draft store mirrored to the local service and the desktop shell. */
interface FreehandStorage {
  /** Send what is pending; false while it cannot be saved (see `error`). */
  flush(leaving?: boolean): Promise<boolean>;
  /** A queued message came back to the input: keep the draft and tell the service the return arrived (state.ts). */
  ackReturns(sid: string | null, ids: string[], draft: Record<string, unknown>): void;
  /** Whether this browser's stored draft is what the page just imported, so the return may be skipped for it. */
  importedReturn(id: string | undefined, key: string, sid: string | null, current: unknown): boolean;
  readonly error: string;
}

/** window.freehandSuggestions (suggestions.ts): the follow-up question offered under the input. */
interface FreehandSuggestions {
  sync(): void;
  cancel(): void;
  /** True when the suggestion was written into the input. */
  accept(): boolean;
  display(result: any, item?: any): void;
  draftChanged(): void;
  editing(): void;
  leave(): void;
  resume(): void;
}

/** window.freehandPanels (panels.ts): the side panel, the terminal drawer and the project scripts. */
interface FreehandPanels {
  drawTabs(kind: string | null): void;
  openPanel(key: string): unknown;
  togglePanel(): void;
  refresh(options?: { pr?: boolean }): Promise<void>;
  /** The last fetched git summary, or null. */
  summary(): any;
  terminal: {
    show(): unknown;
    hide(): void;
    toggle(): unknown;
    start(command?: string | null, label?: string | null, version?: number): Promise<unknown>;
    sessionChanged(): void;
    screen: any;
  };
}

/** window.freehandWorkbench (workbench.ts): the settings window and the tabs of the side panel. */
interface FreehandWorkbench {
  open(key?: string): Promise<void>;
  render(key: string, host: Element, options?: Record<string, unknown>): Promise<void>;
  feedback(path: string, lines?: string, line?: string): void;
  editor(path?: string, line?: number, sid?: string | null): Promise<unknown>;
  resetModels(adding?: string | null): void;
  selected(): string;
  actions(): { label: string; detail: string; run(): void }[];
}

/** window.FreehandTerminal (terminal.ts): the xterm-like screen kept apart from the DOM. */
interface FreehandTerminalApi {
  Screen: any;
  keyInput(event: KeyboardEvent, screen: any): string;
  render(screen: any, node: HTMLElement): void;
  wide(char: string | number): number;
}

interface Window {
  /** desktop/src/preload.ts: absent in the browser. */
  freehandDesktop?: DesktopBridge;
  /** auth.ts, set before app.js runs (web/index.html loads it first); the page calls it without a guard. */
  freehandAuthHeaders: FreehandAuthHeaders;
  /** i18n.ts. */
  freehandLanguage?: FreehandLanguage;
  /** i18n.ts, set when the script runs. */
  freehandI18n: FreehandI18n;
  /** panels.ts. */
  freehandNewSession?: FreehandNewSession;
  freehandOutline?: FreehandOutline;
  /** pen.ts, loaded before splash.js and welcome-motion.js. */
  freehandPen?: FreehandPen;
  freehandWelcomeMotion?: FreehandWelcomeMotion;
  /** state.ts, set before app.js/workbench.js run. */
  freehandStorage: FreehandStorage;
  freehandSuggestions?: FreehandSuggestions;
  /** panels.ts. */
  freehandPanels?: FreehandPanels;
  /** workbench.ts, loaded before panels.js; the page calls it without a guard. */
  freehandWorkbench: FreehandWorkbench;
  /** GET /api/workbench/bootstrap.js (auth.ts): the UI state the desktop shell recovered before the page loaded. */
  freehandSavedState?: Record<string, unknown>;
  /** terminal.ts. */
  FreehandTerminal: FreehandTerminalApi;
}
