// Local mock of the GitHub Releases API used by tools/release-tests.
// No external network access; only listens on 127.0.0.1.
//
// Endpoints (mirroring the subset tools/release.ps1 uses):
//   GET   /repos/:owner/:repo/releases/tags/:tag
//   POST  /repos/:owner/:repo/releases
//   PATCH /repos/:owner/:repo/releases/:id
//   POST  /uploads/repos/:owner/:repo/releases/:id/assets?name=<name>   (URL comes from upload_url)
//   GET   /repos/:owner/:repo/releases/assets/:id
//   GET   /repos/:owner/:repo/releases/:id
//   GET   /__state                                                      (debug/state snapshot)
//
// Options:
//   existingRelease: true        -> GET /releases/tags/:tag returns 200 (existing release)
//   corruptAsset: '<name>'       -> stored asset readback has wrong digest/size for that name
//   corruptMode: 'digest'|'size' -> which readback field is corrupted (default 'digest')
//   expectedToken: 'test-token'  -> require `Authorization: Bearer <expectedToken>` (null disables)
//   minAssetsForPublish: 2       -> refuse PATCH draft=false before that many assets exist
import http from 'node:http';
import crypto from 'node:crypto';
import { pathToFileURL } from 'node:url';

function sha256Hex(buf) {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

async function readBody(req) {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  return Buffer.concat(chunks);
}

function sendJson(res, status, value) {
  const body = JSON.stringify(value);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
  });
  res.end(body);
}

export async function startMockGitHub(options = {}) {
  const opts = {
    existingRelease: false,
    corruptAsset: null,
    corruptMode: 'digest',
    expectedToken: 'test-token',
    minAssetsForPublish: 2,
    ...options,
  };
  const state = {
    requests: [],
    releases: [],
    assets: [],
    uploads: [],
    patches: [],
    createPayloads: [],
    options: opts,
  };
  let nextReleaseId = 1;
  let nextAssetId = 100;
  let baseUrl = '';

  const publicRelease = (r) => ({
    id: r.id,
    tag_name: r.tag_name,
    name: r.name,
    body: r.body,
    draft: r.draft,
    prerelease: r.prerelease,
    upload_url: r.upload_url,
    html_url: r.html_url,
    assets: r.assets,
  });

  const server = http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url, baseUrl || 'http://127.0.0.1');
      const record = {
        method: req.method,
        path: url.pathname,
        query: url.search,
        authorization: req.headers.authorization || '',
      };
      state.requests.push(record);

      const authOk = opts.expectedToken === null ||
        req.headers.authorization === `Bearer ${opts.expectedToken}`;
      if (!authOk) {
        sendJson(res, 401, { message: 'Bad credentials' });
        return;
      }

      if (req.method === 'GET' && url.pathname === '/__state') {
        sendJson(res, 200, {
          requests: state.requests,
          releases: state.releases.map(publicRelease),
          assets: state.assets.map(({ content, ...rest }) => rest),
          uploads: state.uploads.map(({ content, ...rest }) => rest),
          patches: state.patches,
          createPayloads: state.createPayloads,
        });
        return;
      }

      let m = url.pathname.match(/^\/repos\/([^/]+)\/([^/]+)\/releases\/tags\/(.+)$/);
      if (m && req.method === 'GET') {
        const tag = decodeURIComponent(m[3]);
        if (opts.existingRelease) {
          sendJson(res, 200, {
            id: 999,
            tag_name: tag,
            html_url: `${baseUrl}/existing/releases/${tag}`,
            draft: false,
          });
        } else {
          sendJson(res, 404, { message: 'Not Found' });
        }
        return;
      }

      m = url.pathname.match(/^\/repos\/([^/]+)\/([^/]+)\/releases$/);
      if (m && req.method === 'POST') {
        const raw = await readBody(req);
        let payload;
        try {
          payload = JSON.parse(raw.toString('utf8'));
        } catch {
          sendJson(res, 400, { message: 'invalid JSON' });
          return;
        }
        state.createPayloads.push(payload);
        if (payload.draft !== true) {
          sendJson(res, 422, { message: 'release must be created as draft' });
          return;
        }
        const id = nextReleaseId++;
        const [owner, repo] = [m[1], m[2]];
        const release = {
          id,
          owner,
          repo,
          tag_name: payload.tag_name,
          name: payload.name,
          body: payload.body,
          draft: true,
          prerelease: !!payload.prerelease,
          upload_url: `${baseUrl}/uploads/repos/${owner}/${repo}/releases/${id}/assets{?name,label}`,
          html_url: `${baseUrl}/${owner}/${repo}/releases/tag/${payload.tag_name}`,
          assets: [],
        };
        state.releases.push(release);
        sendJson(res, 201, publicRelease(release));
        return;
      }

      m = url.pathname.match(/^\/repos\/([^/]+)\/([^/]+)\/releases\/(\d+)$/);
      if (m && req.method === 'GET') {
        const release = state.releases.find((r) => r.id === Number(m[3]));
        if (!release) return sendJson(res, 404, { message: 'Not Found' });
        sendJson(res, 200, publicRelease(release));
        return;
      }
      if (m && req.method === 'PATCH') {
        const release = state.releases.find((r) => r.id === Number(m[3]));
        if (!release) return sendJson(res, 404, { message: 'Not Found' });
        const raw = await readBody(req);
        let payload;
        try {
          payload = JSON.parse(raw.toString('utf8'));
        } catch {
          sendJson(res, 400, { message: 'invalid JSON' });
          return;
        }
        state.patches.push({
          releaseId: release.id,
          body: payload,
          assetCount: release.assets.length,
          assetNames: release.assets.map((a) => a.name),
        });
        if (payload.draft === false && release.assets.length < opts.minAssetsForPublish) {
          sendJson(res, 422, {
            message: `cannot publish with only ${release.assets.length} assets (min ${opts.minAssetsForPublish})`,
          });
          return;
        }
        if (typeof payload.draft === 'boolean') release.draft = payload.draft;
        if (typeof payload.name === 'string') release.name = payload.name;
        if (typeof payload.body === 'string') release.body = payload.body;
        sendJson(res, 200, publicRelease(release));
        return;
      }

      m = url.pathname.match(/^\/uploads\/repos\/([^/]+)\/([^/]+)\/releases\/(\d+)\/assets$/);
      if (m && req.method === 'POST') {
        const release = state.releases.find((r) => r.id === Number(m[3]));
        if (!release) return sendJson(res, 404, { message: 'Not Found' });
        const name = url.searchParams.get('name');
        if (!name) return sendJson(res, 422, { message: 'name is required' });
        if (release.assets.some((a) => a.name === name)) {
          sendJson(res, 422, { message: `asset ${name} already exists` });
          return;
        }
        const content = await readBody(req);
        const actualSha = sha256Hex(content);
        let size = content.length;
        let digest = `sha256:${actualSha}`;
        if (opts.corruptAsset === name) {
          if (opts.corruptMode === 'size') {
            size = content.length + 13;
          } else {
            digest = `sha256:${sha256Hex(Buffer.from(`corrupted:${actualSha}`))}`;
          }
        }
        const asset = {
          id: nextAssetId++,
          release_id: release.id,
          name,
          size,
          digest,
          content_type: 'application/octet-stream',
          state: 'uploaded',
        };
        state.assets.push(asset);
        release.assets.push(asset);
        state.uploads.push({
          name,
          size: content.length,
          sha256: actualSha,
          assetId: asset.id,
          content,
        });
        const { content: _omit, ...assetJson } = asset;
        sendJson(res, 201, assetJson);
        return;
      }

      m = url.pathname.match(/^\/repos\/([^/]+)\/([^/]+)\/releases\/assets\/(\d+)$/);
      if (m && req.method === 'GET') {
        const asset = state.assets.find((a) => a.id === Number(m[3]));
        if (!asset) return sendJson(res, 404, { message: 'Not Found' });
        const { content: _omit, ...assetJson } = asset;
        sendJson(res, 200, assetJson);
        return;
      }

      sendJson(res, 404, { message: 'Not Found' });
    } catch (err) {
      sendJson(res, 500, { message: String(err && err.stack || err) });
    }
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(opts.port || 0, '127.0.0.1', resolve);
  });
  const addr = server.address();
  baseUrl = `http://127.0.0.1:${addr.port}`;

  return {
    url: baseUrl,
    state,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) {
  const mock = await startMockGitHub({
    port: Number(process.env.PORT || 0),
    existingRelease: process.env.MOCK_EXISTING === '1',
    corruptAsset: process.env.MOCK_CORRUPT_ASSET || null,
    corruptMode: process.env.MOCK_CORRUPT_MODE || 'digest',
    expectedToken: process.env.MOCK_TOKEN ?? 'test-token',
  });
  console.log(mock.url);
  const shutdown = async () => { await mock.close(); process.exit(0); };
  process.on('SIGINT', shutdown);
  process.on('SIGTERM', shutdown);
}
