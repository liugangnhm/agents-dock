/**
 * dsh-agents-dock-bridge — Host (Node.js) half.
 *
 * Mounts routes under `/agents-dock-bridge/api/*` on DSH's own `webServer`:
 *   - POST /snapshot : receives live session snapshots from DSH Client
 *   - POST /poll     : long-poll command channel (works cleanly over Electron `dsh-app://app/`)
 *   - GET  /commands : SSE command channel (also supported for standard web deployments)
 *   - POST /ack      : openSession execution acknowledgement
 *   - GET  /health   : diagnostics
 */

import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { checkTrustedApiRequest } from './trust.js';

export const name = 'agents-dock-bridge';

export const API_PREFIX = '/agents-dock-bridge/api';
const SNAPSHOT_PATH = `${API_PREFIX}/snapshot`;
const POLL_PATH = `${API_PREFIX}/poll`;
const COMMANDS_PATH = `${API_PREFIX}/commands`;
const ACK_PATH = `${API_PREFIX}/ack`;
const DIAG_PATH = `${API_PREFIX}/diag`;
const HEALTH_PATH = `${API_PREFIX}/health`;
const MAX_BODY_BYTES = 2 * 1024 * 1024; // 2 MiB
const LONG_POLL_TIMEOUT_MS = 20000;

export function defaultDockDir() {
  return path.join(os.homedir(), '.agents-dock');
}

function respondJson(res, statusCode, payload) {
  if (res.writableEnded) return;
  const body = JSON.stringify(payload);
  res.writeHead(statusCode, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
  });
  res.end(body);
}

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let total = 0;
    req.on('data', (chunk) => {
      total += chunk.length;
      if (total > MAX_BODY_BYTES) {
        reject(new Error('payload too large'));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => {
      try {
        const text = Buffer.concat(chunks).toString('utf8');
        resolve(text ? JSON.parse(text) : {});
      } catch (err) {
        reject(err);
      }
    });
    req.on('error', reject);
  });
}

function atomicWriteJson(filePath, data) {
  try {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    const tmp = `${filePath}.${process.pid}.${Date.now()}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify(data, null, 2), 'utf8');
    fs.renameSync(tmp, filePath);
  } catch {}
}

function readBridgeInfo(bridgeFile) {
  try {
    const raw = fs.readFileSync(bridgeFile, 'utf8');
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed.port !== 'number' || parsed.port <= 0 || parsed.port > 65535) {
      return null;
    }
    return {
      host: typeof parsed.host === 'string' && parsed.host ? parsed.host : '127.0.0.1',
      port: parsed.port,
      token: typeof parsed.token === 'string' ? parsed.token : '',
      pid: typeof parsed.pid === 'number' ? parsed.pid : 0,
    };
  } catch {
    return null;
  }
}

function postToDock(info, urlPath, payload) {
  if (!info) return Promise.resolve(false);
  return new Promise((resolve) => {
    const body = Buffer.from(JSON.stringify(payload), 'utf8');
    const req = http.request(
      {
        hostname: info.host,
        port: info.port,
        path: urlPath,
        method: 'POST',
        headers: {
          'Content-Type': 'application/json; charset=utf-8',
          'Content-Length': body.length,
          'x-agents-dock-token': info.token,
        },
        timeout: 3000,
      },
      (res) => {
        res.resume();
        resolve(res.statusCode >= 200 && res.statusCode < 300);
      },
    );
    req.on('error', () => resolve(false));
    req.on('timeout', () => {
      req.destroy();
      resolve(false);
    });
    req.end(body);
  });
}

/**
 * Create the bridge controller.
 * @param {{ dockDir?: string, logger?: { info?: Function, warn?: Function }, reconnectMs?: number, connection?: any }} [opts]
 */
export function createBridgeRuntime(opts = {}) {
  const dockDir = opts.dockDir || defaultDockDir();
  const bridgeFile = path.join(dockDir, 'bridge.json');
  const liveSnapshotFile = path.join(dockDir, 'sources', 'dsh-live.json');
  const reconnectBaseMs = typeof opts.reconnectMs === 'number' ? opts.reconnectMs : 1500;
  const logger = opts.logger || null;
  const dshConnection = opts.connection || null;

  /** @type {Set<import('node:http').ServerResponse>} */
  const sseClients = new Set();
  /** @type {Set<{ res: import('node:http').ServerResponse, timer: NodeJS.Timeout }>} */
  const pollWaiters = new Set();
  /** @type {Array<{ type: string, sessionId: string, requestId: string | null, ts: number }>} */
  const pendingCommands = [];

  let disposed = false;
  let lastSnapshot = null;
  let lastSnapshotAt = 0;
  let lastClientSeenAt = 0;
  let dockConnected = false;
  let activeDockInfo = null;
  let upstreamReq = null;
  let reconnectTimer = null;
  let heartbeatTimer = null;
  let bridgePollTimer = null;

  // Lightweight diagnostics persisted into dsh-live.json for easy troubleshooting
  let reqCount = 0;
  let rejectedCount = 0;
  let lastRejectReason = null;
  let clientDiag = [];

  function activeClientCount() {
    const recent = Date.now() - lastClientSeenAt < 35000 ? 1 : 0;
    return Math.max(sseClients.size + pollWaiters.size, recent);
  }

  function persistSnapshot() {
    const envelope = {
      source: 'dsh-bridge',
      pid: process.pid,
      clientCount: activeClientCount(),
      updatedAt: Date.now(),
      snapshotAt: lastSnapshotAt,
      sessions: lastSnapshot && Array.isArray(lastSnapshot.sessions) ? lastSnapshot.sessions : [],
      activeSessionId: lastSnapshot ? lastSnapshot.activeSessionId || null : null,
      debug: {
        reqCount,
        rejectedCount,
        lastRejectReason,
        clientDiag: clientDiag.slice(-8),
      },
    };
    atomicWriteJson(liveSnapshotFile, envelope);
    return envelope;
  }

  function checkTrust(req) {
    // Prefer DSH framework's own connection trust fence when available (handles dsh-app://app natively)
    if (dshConnection && typeof dshConnection.requestRejection === 'function') {
      try {
        const rejection = dshConnection.requestRejection(req);
        if (rejection === undefined || rejection === null) return { ok: true };
        return { ok: false, reason: `dsh-connection:${String(rejection)}` };
      } catch {}
    }
    return checkTrustedApiRequest(req.headers);
  }

  function deliverCommandToClients(cmdPayload) {
    let delivered = 0;

    // 1. Deliver to any open SSE clients
    const frame = `event: command\ndata: ${JSON.stringify(cmdPayload)}\n\n`;
    for (const res of [...sseClients]) {
      try {
        res.write(frame);
        delivered += 1;
      } catch {
        sseClients.delete(res);
      }
    }

    // 2. Deliver immediately to any waiting long-poll clients
    for (const waiter of [...pollWaiters]) {
      pollWaiters.delete(waiter);
      clearTimeout(waiter.timer);
      try {
        respondJson(waiter.res, 200, { ok: true, commands: [cmdPayload] });
        delivered += 1;
      } catch {}
    }

    // 3. If a client is between poll cycles, queue briefly (10s TTL)
    if (delivered === 0) {
      pendingCommands.push({ ...cmdPayload, ts: Date.now() });
      if (pendingCommands.length > 16) pendingCommands.shift();
    }

    return delivered;
  }

  function drainPendingCommands() {
    const cutoff = Date.now() - 10000;
    const ready = pendingCommands.filter((c) => c.ts >= cutoff);
    pendingCommands.length = 0;
    return ready.map(({ type, sessionId, requestId }) => ({ type, sessionId, requestId }));
  }

  function handleUpstreamCommand(cmd) {
    if (!cmd || typeof cmd !== 'object') return;
    if (cmd.type === 'openSession' && typeof cmd.sessionId === 'string' && cmd.sessionId) {
      const payload = {
        type: 'openSession',
        sessionId: cmd.sessionId,
        requestId: cmd.requestId || null,
      };
      const delivered = deliverCommandToClients(payload);
      if (delivered === 0 && activeClientCount() === 0 && activeDockInfo) {
        postToDock(activeDockInfo, '/bridge/dsh/ack', {
          requestId: cmd.requestId || null,
          sessionId: cmd.sessionId,
          ok: false,
          error: 'no-dsh-client-connected',
        });
      }
    } else if (cmd.type === 'ping') {
      if (activeDockInfo && lastSnapshot) {
        postToDock(activeDockInfo, '/bridge/dsh/snapshot', persistSnapshot());
      }
    }
  }

  function scheduleReconnect(delayMs = reconnectBaseMs) {
    if (disposed || reconnectTimer) return;
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      connectUpstream();
    }, delayMs);
    if (reconnectTimer.unref) reconnectTimer.unref();
  }

  function disconnectUpstream() {
    dockConnected = false;
    if (upstreamReq) {
      try {
        upstreamReq.destroy();
      } catch {}
      upstreamReq = null;
    }
  }

  function connectUpstream() {
    if (disposed) return;
    const info = readBridgeInfo(bridgeFile);
    if (!info) {
      activeDockInfo = null;
      dockConnected = false;
      scheduleReconnect(Math.min(reconnectBaseMs * 2, 4000));
      return;
    }

    if (
      dockConnected &&
      activeDockInfo &&
      activeDockInfo.port === info.port &&
      activeDockInfo.token === info.token
    ) {
      return;
    }

    disconnectUpstream();
    activeDockInfo = info;

    const req = http.request(
      {
        hostname: info.host,
        port: info.port,
        path: '/bridge/dsh/commands',
        method: 'GET',
        headers: {
          Accept: 'text/event-stream',
          'x-agents-dock-token': info.token,
        },
      },
      (res) => {
        if (res.statusCode !== 200) {
          res.resume();
          dockConnected = false;
          upstreamReq = null;
          scheduleReconnect(Math.min(reconnectBaseMs * 2, 4000));
          return;
        }
        dockConnected = true;
        postToDock(info, '/bridge/dsh/snapshot', persistSnapshot());

        let buffer = '';
        res.setEncoding('utf8');
        res.on('data', (chunk) => {
          buffer += chunk;
          let idx;
          while ((idx = buffer.indexOf('\n\n')) !== -1) {
            const rawEvent = buffer.slice(0, idx);
            buffer = buffer.slice(idx + 2);
            const dataLines = [];
            for (const line of rawEvent.split(/\r?\n/)) {
              if (line.startsWith('data:')) {
                dataLines.push(line.slice(5).trimStart());
              }
            }
            if (dataLines.length > 0) {
              try {
                handleUpstreamCommand(JSON.parse(dataLines.join('\n')));
              } catch {}
            }
          }
        });
        res.on('end', () => {
          if (upstreamReq === req) upstreamReq = null;
          dockConnected = false;
          scheduleReconnect(reconnectBaseMs);
        });
        res.on('error', () => {
          if (upstreamReq === req) upstreamReq = null;
          dockConnected = false;
          scheduleReconnect(reconnectBaseMs);
        });
      },
    );

    req.on('error', () => {
      if (upstreamReq === req) upstreamReq = null;
      dockConnected = false;
      scheduleReconnect(Math.min(reconnectBaseMs * 2, 4000));
    });

    upstreamReq = req;
    req.end();
  }

  heartbeatTimer = setInterval(() => {
    for (const res of [...sseClients]) {
      try {
        res.write(': ping\n\n');
      } catch {
        sseClients.delete(res);
      }
    }
  }, 20000);
  if (heartbeatTimer.unref) heartbeatTimer.unref();

  bridgePollTimer = setInterval(() => {
    if (disposed) return;
    const latest = readBridgeInfo(bridgeFile);
    if (!latest) return;
    if (
      !dockConnected ||
      !activeDockInfo ||
      activeDockInfo.port !== latest.port ||
      activeDockInfo.token !== latest.token
    ) {
      connectUpstream();
    }
  }, 2000);
  if (bridgePollTimer.unref) bridgePollTimer.unref();

  connectUpstream();

  async function handleRequest(req, res) {
    reqCount += 1;
    try {
      const trust = checkTrust(req);
      if (!trust.ok) {
        rejectedCount += 1;
        lastRejectReason = trust.reason || 'forbidden';
        persistSnapshot();
        respondJson(res, 403, { ok: false, error: 'forbidden' });
        return;
      }

      let pathname = '/';
      try {
        pathname = new URL(req.url || '/', 'http://localhost').pathname;
      } catch {}

      if (pathname === HEALTH_PATH && req.method === 'GET') {
        respondJson(res, 200, {
          ok: true,
          clients: activeClientCount(),
          dockConnected,
          lastSnapshotAt,
          reqCount,
          rejectedCount,
          lastRejectReason,
        });
        return;
      }

      if (pathname === POLL_PATH && (req.method === 'POST' || req.method === 'GET')) {
        lastClientSeenAt = Date.now();
        const immediate = drainPendingCommands();
        if (immediate.length > 0) {
          respondJson(res, 200, { ok: true, commands: immediate });
          return;
        }
        const waiter = { res, timer: null };
        waiter.timer = setTimeout(() => {
          pollWaiters.delete(waiter);
          respondJson(res, 200, { ok: true, commands: [] });
        }, LONG_POLL_TIMEOUT_MS);
        if (waiter.timer.unref) waiter.timer.unref();
        pollWaiters.add(waiter);
        req.on('close', () => {
          if (pollWaiters.delete(waiter)) {
            clearTimeout(waiter.timer);
          }
        });
        return;
      }

      if (pathname === COMMANDS_PATH && req.method === 'GET') {
        lastClientSeenAt = Date.now();
        res.writeHead(200, {
          'Content-Type': 'text/event-stream; charset=utf-8',
          'Cache-Control': 'no-cache, no-transform',
          Connection: 'keep-alive',
        });
        res.write(': connected\n\n');
        sseClients.add(res);
        const queued = drainPendingCommands();
        for (const cmd of queued) {
          res.write(`event: command\ndata: ${JSON.stringify(cmd)}\n\n`);
        }
        req.on('close', () => {
          sseClients.delete(res);
          persistSnapshot();
        });
        return;
      }

      if (pathname === SNAPSHOT_PATH && req.method === 'POST') {
        let body;
        try {
          body = await readJsonBody(req);
        } catch {
          respondJson(res, 400, { ok: false, error: 'bad json' });
          return;
        }
        lastClientSeenAt = Date.now();
        lastSnapshot = body;
        lastSnapshotAt = Date.now();
        const envelope = persistSnapshot();
        const info = activeDockInfo || readBridgeInfo(bridgeFile);
        if (info) {
          postToDock(info, '/bridge/dsh/snapshot', envelope);
        }
        respondJson(res, 200, { ok: true, dockConnected });
        return;
      }

      if (pathname === DIAG_PATH && req.method === 'POST') {
        let body;
        try {
          body = await readJsonBody(req);
        } catch {
          respondJson(res, 400, { ok: false, error: 'bad json' });
          return;
        }
        lastClientSeenAt = Date.now();
        clientDiag.push({ at: lastClientSeenAt, ...body });
        if (clientDiag.length > 16) clientDiag = clientDiag.slice(-16);
        persistSnapshot();
        respondJson(res, 200, { ok: true });
        return;
      }

      if (pathname === ACK_PATH && req.method === 'POST') {
        let body;
        try {
          body = await readJsonBody(req);
        } catch {
          respondJson(res, 400, { ok: false, error: 'bad json' });
          return;
        }
        lastClientSeenAt = Date.now();
        const info = activeDockInfo || readBridgeInfo(bridgeFile);
        if (info) {
          await postToDock(info, '/bridge/dsh/ack', body);
        }
        respondJson(res, 200, { ok: true });
        return;
      }

      respondJson(res, 404, { ok: false, error: 'not found' });
    } catch (err) {
      logger?.warn?.(`agents-dock-bridge route error: ${String(err && err.message ? err.message : err)}`);
      if (!res.headersSent) {
        respondJson(res, 500, { ok: false, error: 'internal error' });
      }
    }
  }

  function dispose() {
    disposed = true;
    if (reconnectTimer) clearTimeout(reconnectTimer);
    if (heartbeatTimer) clearInterval(heartbeatTimer);
    if (bridgePollTimer) clearInterval(bridgePollTimer);
    disconnectUpstream();
    for (const waiter of [...pollWaiters]) {
      clearTimeout(waiter.timer);
      try {
        respondJson(waiter.res, 200, { ok: true, commands: [] });
      } catch {}
    }
    pollWaiters.clear();
    for (const res of [...sseClients]) {
      try {
        res.end();
      } catch {}
    }
    sseClients.clear();
  }

  return {
    handleRequest,
    dispose,
    getState: () => ({
      clients: activeClientCount(),
      dockConnected,
      lastSnapshotAt,
      liveSnapshotFile,
      reqCount,
      rejectedCount,
      lastRejectReason,
    }),
  };
}

export function apply(ctx) {
  ctx.inject(['webServer'], (web) => {
    const connection = typeof web.get === 'function' ? web.get('connection') : web.connection;
    const runtime = createBridgeRuntime({ logger: web.logger, connection });
    const disposeRoute = web.webServer.register({
      kind: 'prefix',
      path: API_PREFIX,
      auth: 'required',
      handler: (req, res) => runtime.handleRequest(req, res),
    });
    web.effect(() => () => {
      try {
        if (typeof disposeRoute === 'function') disposeRoute();
      } catch {}
      runtime.dispose();
    });
  });
}
