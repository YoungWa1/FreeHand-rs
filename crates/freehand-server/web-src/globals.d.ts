// Shared declarations for the browser-side TypeScript sources. The pages are classic scripts (no modules), so
// top-level declarations in one .ts are visible to the others; this file only widens the host objects the page
// attaches its own properties to.
interface Window {
  [key: string]: any;
}

// The terminal/model screens also run under Node's test harness (`module.exports`).
declare const module: any;
