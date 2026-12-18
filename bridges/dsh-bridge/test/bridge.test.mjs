import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import vm from 'node:vm';
import { createBridgeRuntime, API_PREFIX } from '../lib/index.js';

function startHttpServer(handler) {
  return new Promise((resolve) => {
    const server = http.createServer(handler);
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address();
      resolve({ server, port: addr.port });
    });
  });
}

function httpRequest(port, method, urlPath, headers = {}, body = null) {
  return new Promise((resolve, reject) => {
    const req = http.request(
      {
        hostname: '127.0.0.1',
        port,
        path: urlPath,
        method,
        headers,
      },
      (res) => {
        const chunks = [];
        res.on('data', (c) => chunks.push(c));
        res.on('end', () => {
          resolve({
            status: res.statusCode,
            body: Buffer.concat(chunks).toString('utf8'),
          });
        });
      },
    );
    req.on('error', reject);
    if (body !== null) req.write(body);
    req.end();
  });
}

async function waitFor(predicate, timeoutMs = 4000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return true;
    await new Promise((r) => setTimeout(r, 30));
  }
  return false;
}

async function runTests() {
  // 1. Test Client half projection logic in an isolated VM
  const clientCode = fs.readFileSync(new URL('../lib/client.js', import.meta.url), 'utf8');
  let loadedModule = null;
  const sandbox = {
    window: {
      __ModuleLoader__: {
        load(def) {
          loadedModule = def.factory((modName) => {
            if (modName === 'react') return { useEffect: () => {} };
            throw new Error(`unexpected require: ${modName}`);
          });
        },
      },
    },
    console,
    Date,
    Map,
    Set,
  };
  vm.runInNewContext(clientCode, sandbox);
  assert.ok(loadedModule && loadedModule._test, 'client module should register cleanly');

  const statusMap = new Map([
    ['s-attn', { pendingInteraction: true, running: false }],
    ['s-child', { running: true }],
    ['s-done', { completionUnread: true }],
  ]);
  const list = {
    ids: ['s-attn', 's-parent', 's-done'],
    byId: {
      's-attn': { id: 's-attn', displayTitle: 'Need Approval', cwd: 'D:\\repo', running: false, updatedAt: 300 },
      's-parent': { id: 's-parent', displayTitle: 'Parent Task', cwd: 'D:\\repo', running: false, updatedAt: 200 },
      's-child': {
        id: 's-child',
        parentId: 's-parent',
        origin: 'subagent',
        displayTitle: 'Subagent Worker',
        cwd: 'D:\\repo',
        running: true,
        updatedAt: 250,
      },
      's-done': { id: 's-done', displayTitle: 'Finished Task', cwd: 'D:\\repo', running: false, updatedAt: 100 },
    },
  };
  const projected = loadedModule._test.buildSnapshotSessions(list, statusMap, new Map(), new Map());
  const byId = Object.fromEntries(projected.map((s) => [s.id, s]));
  assert.equal(byId['s-attn'].state, 'attention');
  assert.equal(byId['s-child'].state, 'running');
  assert.equal(byId['s-child'].parentId, 's-parent');
  assert.equal(byId['s-done'].state, 'done');
  assert.equal(byId['s-parent'].state, 'idle');
  console.log('[PASS] Client projection: 4 states + subagent parentId');

  // 2. Test full Host <-> Mock Agents Dock <-> Mock DSH Client SSE round-trip
  const tmpDockDir = fs.mkdtempSync(path.join(os.tmpdir(), 'agents-dock-test-'));
  const token = 'test-secret-token-123';
  const dockReceivedSnapshots = [];
  const dockReceivedAcks = [];
  let dockSseRes = null;

  const mockDock = await startHttpServer((req, res) => {
    assert.equal(req.headers['x-agents-dock-token'], token, 'token must match');
    if (req.url === '/bridge/dsh/commands' && req.method === 'GET') {
      res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache' });
      res.write(': welcome\n\n');
      dockSseRes = res;
      return;
    }
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      const parsed = JSON.parse(Buffer.concat(chunks).toString('utf8') || '{}');
      if (req.url === '/bridge/dsh/snapshot') dockReceivedSnapshots.push(parsed);
      if (req.url === '/bridge/dsh/ack') dockReceivedAcks.push(parsed);
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end('{"ok":true}');
    });
  });

  fs.writeFileSync(
    path.join(tmpDockDir, 'bridge.json'),
    JSON.stringify({ host: '127.0.0.1', port: mockDock.port, token, pid: process.pid }),
    'utf8',
  );

  const runtime = createBridgeRuntime({ dockDir: tmpDockDir, reconnectMs: 100 });
  const mockDshServer = await startHttpServer((req, res) => runtime.handleRequest(req, res));

  try {
    // Wait for Host -> Mock Dock SSE handshake
    assert.ok(await waitFor(() => dockSseRes !== null), 'Host should connect to Mock Agents Dock SSE');

    // Open a simulated DSH Client SSE listener on DSH's same-origin route
    const clientReceivedCmds = [];
    const clientSseReq = http.request({
      hostname: '127.0.0.1',
      port: mockDshServer.port,
      path: `${API_PREFIX}/commands`,
      method: 'GET',
      headers: { host: `127.0.0.1:${mockDshServer.port}` },
    });
    let clientConnected = false;
    clientSseReq.on('response', (res) => {
      assert.equal(res.statusCode, 200);
      clientConnected = true;
      let buf = '';
      res.setEncoding('utf8');
      res.on('data', (chunk) => {
        buf += chunk;
        let idx;
        while ((idx = buf.indexOf('\n\n')) !== -1) {
          const ev = buf.slice(0, idx);
          buf = buf.slice(idx + 2);
          const dataLine = ev.split(/\r?\n/).find((l) => l.startsWith('data:'));
          if (dataLine) clientReceivedCmds.push(JSON.parse(dataLine.slice(5).trim()));
        }
      });
    });
    clientSseReq.end();
    assert.ok(await waitFor(() => clientConnected), 'Mock DSH client should open SSE stream');

    // Client posts snapshot -> Host writes dsh-live.json AND forwards to Mock Agents Dock
    const snapRes = await httpRequest(
      mockDshServer.port,
      'POST',
      `${API_PREFIX}/snapshot`,
      {
        host: `127.0.0.1:${mockDshServer.port}`,
        'content-type': 'application/json',
      },
      JSON.stringify({ generatedAt: Date.now(), activeSessionId: 's-attn', sessions: projected }),
    );
    assert.equal(snapRes.status, 200);

    assert.ok(
      await waitFor(() => dockReceivedSnapshots.some((s) => s.sessions && s.sessions.length === 4)),
      'Mock Agents Dock should receive forwarded snapshot',
    );
    const liveFile = path.join(tmpDockDir, 'sources', 'dsh-live.json');
    assert.ok(fs.existsSync(liveFile), 'Atomic dsh-live.json should exist');
    const saved = JSON.parse(fs.readFileSync(liveFile, 'utf8'));
    assert.equal(saved.sessions.length, 4);
    console.log('[PASS] Snapshot push: DSH Client -> DSH Host -> dsh-live.json + Agents Dock HTTP');

    // Mock Agents Dock sends openSession command -> Host relays -> Client receives -> Client sends ack
    dockSseRes.write(
      `event: command\ndata: ${JSON.stringify({ type: 'openSession', sessionId: 's-attn', requestId: 'req-42' })}\n\n`,
    );
    assert.ok(
      await waitFor(() => clientReceivedCmds.some((c) => c.sessionId === 's-attn' && c.requestId === 'req-42')),
      'DSH Client should receive openSession command via SSE',
    );

    const ackRes = await httpRequest(
      mockDshServer.port,
      'POST',
      `${API_PREFIX}/ack`,
      {
        host: `127.0.0.1:${mockDshServer.port}`,
        'content-type': 'application/json',
      },
      JSON.stringify({ requestId: 'req-42', sessionId: 's-attn', ok: true }),
    );
    assert.equal(ackRes.status, 200);
    assert.ok(
      await waitFor(() => dockReceivedAcks.some((a) => a.requestId === 'req-42' && a.ok === true)),
      'Mock Agents Dock should receive openSession ack',
    );
    console.log('[PASS] Jump command relay: Agents Dock SSE -> DSH Host -> DSH Client -> Ack');

    // Cross-site request must be blocked by trust fence
    const blocked = await httpRequest(mockDshServer.port, 'GET', `${API_PREFIX}/health`, {
      host: `127.0.0.1:${mockDshServer.port}`,
      'sec-fetch-site': 'cross-site',
    });
    assert.equal(blocked.status, 403);

    // Electron DSH Desktop origin (dsh-app://app) must be allowed by trust fence
    const desktopOriginOk = await httpRequest(mockDshServer.port, 'GET', `${API_PREFIX}/health`, {
      host: `127.0.0.1:${mockDshServer.port}`,
      origin: 'dsh-app://app',
    });
    assert.equal(desktopOriginOk.status, 200);
    console.log('[PASS] Trust fence allows dsh-app://app desktop origin & blocks cross-site');

    // Long-poll command delivery works cleanly over POST /poll (used by Electron dsh-app://app)
    clientSseReq.destroy();
    const pollPromise = httpRequest(
      mockDshServer.port,
      'POST',
      `${API_PREFIX}/poll`,
      {
        host: `127.0.0.1:${mockDshServer.port}`,
        origin: 'dsh-app://app',
        'content-type': 'application/json',
      },
      '{}',
    );
    await new Promise((r) => setTimeout(r, 80));
    dockSseRes.write(
      `event: command\ndata: ${JSON.stringify({ type: 'openSession', sessionId: 's-parent', requestId: 'req-poll-1' })}\n\n`,
    );
    const pollRes = await pollPromise;
    assert.equal(pollRes.status, 200);
    const pollJson = JSON.parse(pollRes.body);
    assert.equal(pollJson.commands.length, 1);
    assert.equal(pollJson.commands[0].sessionId, 's-parent');
    console.log('[PASS] Long-poll POST /poll delivers openSession command under dsh-app://app');
  } finally {
    runtime.dispose();
    if (dockSseRes) dockSseRes.end();
    mockDshServer.server.close();
    mockDock.server.close();
    fs.rmSync(tmpDockDir, { recursive: true, force: true });
  }
}

runTests().catch((err) => {
  console.error(err);
  process.exit(1);
});
