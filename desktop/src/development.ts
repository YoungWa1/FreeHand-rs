// Source runs need current UI files even while an older service keeps a turn or terminal alive.
import * as fs from "node:fs";
import * as path from "node:path";
import type { Session } from "electron";

const installed = new WeakSet<Session>();
const types: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
};

export function install(session: Session, root: string, origin: () => string): void {
  if (installed.has(session) || !fs.existsSync(path.join(root, "index.html"))) return;
  const files = new Map<string, string>(
    fs
      .readdirSync(root, { withFileTypes: true })
      .filter((entry) => entry.isFile() && Boolean(types[path.extname(entry.name)]))
      .map(({ name }) => [name === "index.html" ? "/" : `/${name}`, path.join(root, name)]),
  );
  session.protocol.handle("http", async (request): Promise<Response> => {
    // Keep service authentication, redirects, API streaming and response security headers in charge.
    const response = await session.fetch(request, { bypassCustomProtocolHandlers: true });
    const url = new URL(request.url);
    const file = url.origin === origin() && request.method === "GET" ? files.get(url.pathname) : null;
    // A 404 comes after the service's sign-in check: the service is older than a file added to the UI since.
    const added = response.status === 404 && url.pathname !== "/";
    if (!file || (response.status !== 200 && !added)) return response;
    let body: Buffer = await fs.promises.readFile(file);
    if (url.pathname === "/") {
      // the service puts the chosen theme on the page; the page from disk keeps it
      const theme = (await response.text()).match(/^<html[^>]*\sdata-theme="(light|dark)"/m)?.[1];
      if (theme) body = Buffer.from(String(body).replace("<html", `<html data-theme="${theme}"`));
    } else {
      await response.body?.cancel();
    }
    const headers = new Headers(response.headers);
    for (const key of ["content-length", "content-encoding", "etag", "last-modified"]) headers.delete(key);
    headers.set("content-type", types[path.extname(file)]);
    headers.set("cache-control", "no-store");
    if (added) headers.delete("content-security-policy"); // the 404's policy is for an error page, not this file
    return new Response(new Uint8Array(body), { status: 200, headers });
  });
  installed.add(session);
}
