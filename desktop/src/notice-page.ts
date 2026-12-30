// The notice card page: shows cards in the corner, reports their height to the shell, and plays the chime.
"use strict";

declare function chime(ctx: BaseAudioContext, ok?: boolean, at?: number, name?: string): number;

interface NoticeNote {
  title?: string;
  body?: string;
  id?: string;
  ok?: boolean;
  dark?: boolean;
  lang?: string;
  sound?: boolean;
}

interface NoticeBridge {
  onNotice: (listener: (note: NoticeNote) => void) => void;
  onClear: (listener: () => void) => void;
  resize: (height: number) => void;
  open: (id: string) => void;
  pointer: (over: boolean) => void;
}

interface Slot extends HTMLDivElement {
  timer?: ReturnType<typeof setTimeout>;
}

const LIFE = 7000;
const MOST = 3;
const stack = document.getElementById("stack") as HTMLDivElement;
const bridge = (window as unknown as { freehandNotice: NoticeBridge }).freehandNotice;
const WORDS: Record<string, { done: string; now: string; close: string; stopped: string }> = {
  "en": { done: "Reply is ready", now: "now", close: "Dismiss", stopped: "Stopped" },
  "zh-CN": { done: "回复已完成", now: "刚刚", close: "关闭", stopped: "已停止" },
  "zh-TW": { done: "回覆已完成", now: "剛剛", close: "關閉", stopped: "已停止" },
  "fr": { done: "Réponse prête", now: "À l’instant", close: "Fermer", stopped: "Arrêté" },
  "de": { done: "Antwort ist fertig", now: "Gerade eben", close: "Schließen", stopped: "Angehalten" },
  "es": { done: "Respuesta lista", now: "Ahora", close: "Cerrar", stopped: "Detenido" },
  "ja": { done: "返信が届きました", now: "たった今", close: "閉じる", stopped: "停止しました" },
  "ko": { done: "답변이 준비되었습니다", now: "방금", close: "닫기", stopped: "중지됨" },
  "pt-BR": { done: "Resposta pronta", now: "Agora", close: "Fechar", stopped: "Interrompido" },
  "it": { done: "Risposta pronta", now: "Ora", close: "Chiudi", stopped: "Interrotto" },
  "ru": { done: "Ответ готов", now: "Только что", close: "Закрыть", stopped: "Остановлено" },
  "uk": { done: "Відповідь готова", now: "Щойно", close: "Закрити", stopped: "Зупинено" },
  "pl": { done: "Odpowiedź gotowa", now: "Teraz", close: "Zamknij", stopped: "Zatrzymano" },
  "tr": { done: "Yanıt hazır", now: "Şimdi", close: "Kapat", stopped: "Durduruldu" },
  "vi": { done: "Đã có câu trả lời", now: "Vừa xong", close: "Đóng", stopped: "Đã dừng" },
  "id": { done: "Balasan siap", now: "Baru saja", close: "Tutup", stopped: "Dihentikan" },
};
const CHECK =
  '<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"' +
  ' stroke-linejoin="round"><path d="M3 6.4 5.1 8.4 9 3.9"/></svg>';
const BANG =
  '<svg viewBox="0 0 12 12" fill="currentColor"><rect x="5" y="2.4" width="2" height="4.8" rx="1"/>' +
  '<circle cx="6" cy="9.2" r="1.1"/></svg>';
const CROSS =
  '<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round">' +
  '<path d="m3 3 6 6M9 3 3 9"/></svg>';

// Tells the app whether any card is left. "None" waits two frames, so the window hides with nothing painted in it
// and never comes back showing a card that was leaving.
function report(): void {
  if (stack.children.length) {
    bridge.resize(1);
    return;
  }
  requestAnimationFrame(() => requestAnimationFrame(() => {
    if (!stack.children.length) bridge.resize(0);
  }));
}

// Over a card the pointer is the notice's (to hover, to click); anywhere else it passes through to what is under the
// window. Each card leaves after LIFE; all of them wait while the pointer is over one.
let hovered = false;
function hover(over: boolean): void {
  if (over === hovered) return;
  hovered = over;
  bridge.pointer(over);
  for (const slot of stack.children as unknown as Slot[]) if (over) clearTimeout(slot.timer); else arm(slot, LIFE / 2);
}
document.addEventListener("mousemove", (event) => hover(Boolean((event.target as Element | null)?.closest?.(".card"))));
document.documentElement.addEventListener("mouseleave", () => hover(false));
function arm(slot: Slot, wait: number): void {
  clearTimeout(slot.timer);
  if (!hovered && !slot.classList.contains("gone")) slot.timer = setTimeout(() => remove(slot), wait);
}

function remove(slot: Slot | null): void {
  if (!slot || slot.classList.contains("gone")) return;
  clearTimeout(slot.timer);
  slot.classList.add("gone");
  setTimeout(() => {
    slot.remove();
    if (!stack.querySelector(".card:hover")) hover(false); // the card under the pointer went
    report();
  }, 380);
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}

// the chime: one for notices that come together, from a context made once and woken if the system slept it
let audio: AudioContext | null = null;
let rang = 0;
function ring(ok: boolean): void {
  if (Date.now() - rang < 400) return;
  rang = Date.now();
  try {
    audio = audio || new AudioContext();
    if (audio.state === "suspended") void audio.resume();
    chime(audio, ok);
  } catch {
    /* no audio device: the card still shows */
  }
}

function show(note: NoticeNote): void {
  const lang = note.lang === "zh" ? "zh-CN" : note.lang;
  const words = lang && Object.prototype.hasOwnProperty.call(WORDS, lang) ? WORDS[lang] : WORDS.en;
  document.documentElement.classList.toggle("dark", Boolean(note.dark));
  document.documentElement.lang = note.lang || "en";
  for (const slot of [...stack.children] as Slot[]) if (note.id && slot.dataset.id === note.id) remove(slot);
  const slot = el("div", "slot") as Slot;
  const inner = el("div");
  slot.dataset.id = note.id || "";
  const card = el("div", "card" + (note.ok ? "" : " bad"));
  card.setAttribute("role", "button");
  const art = el("div", "art");
  const icon = el("img", "icon");
  const mark = el("span", "mark");
  icon.src = "build/icon.png";
  icon.alt = "";
  mark.innerHTML = note.ok ? CHECK : BANG;
  art.append(icon, mark);
  const text = el("div", "text");
  const head = el("div", "head");
  const status = el("div", "status");
  head.append(el("span", "title", note.title || "FreeHand-rs"), el("span", "when", words.now));
  const detail = note.body && note.body !== "Stopped" ? note.body : words.stopped;
  status.append(el("span", "body", note.ok ? words.done : detail));
  text.append(head, status);
  const close = el("button", "close");
  close.title = words.close;
  close.setAttribute("aria-label", words.close);
  close.innerHTML = CROSS;
  close.addEventListener("click", (event) => {
    event.stopPropagation();
    remove(slot);
  });
  card.append(art, text, close);
  card.addEventListener("click", () => {
    bridge.open(note.id || "");
    remove(slot);
  });
  inner.append(card);
  slot.append(inner);
  stack.prepend(slot); // the newest on top, where the eye lands
  arm(slot, LIFE);
  if (note.sound !== false) ring(Boolean(note.ok));
  const live = ([...stack.children] as Slot[]).filter((s) => !s.classList.contains("gone"));
  for (const old of live.slice(MOST)) remove(old);
  report();
}

bridge.onNotice(show);
bridge.onClear(() => {
  for (const slot of [...stack.children] as Slot[]) remove(slot);
});
