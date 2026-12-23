// Shared declarations for the browser-side TypeScript sources. The pages are classic scripts (no modules), so
// top-level declarations in one .ts are visible to the others; there is no Window index signature any more: every
// `window.freehand*` the scripts install is declared in contracts.d.ts, so a name that is not declared (a typo, a
// script that is not in web/index.html) is a type error instead of `any`.
//
// The terminal screen also runs under Node's test harness (`module.exports`).
declare const module: { exports?: unknown };
