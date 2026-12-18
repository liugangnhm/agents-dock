/**
 * Local browser-trust fence for the same-origin Agents Dock bridge API routes.
 *
 * Accepts both loopback web origins (`http://127.0.0.1:*`, `http://localhost:*`)
 * and DeepSeek Harness Desktop's Electron custom scheme (`dsh-app://app`).
 */

function isLoopbackHostname(hostname) {
  return (
    hostname === 'localhost' ||
    hostname === '127.0.0.1' ||
    hostname === '::1' ||
    hostname === '[::1]' ||
    hostname === '0.0.0.0' ||
    /^127\.\d{1,3}(\.\d{1,3}){2}$/.test(hostname)
  );
}

/**
 * Check whether an incoming HTTP request is from loopback / DSH desktop shell.
 * @param {import('node:http').IncomingHttpHeaders} headers
 * @returns {{ ok: boolean, reason?: string }}
 */
export function checkTrustedApiRequest(headers) {
  const host = headers && typeof headers.host === 'string' ? headers.host : undefined;
  if (!host) return { ok: false, reason: 'missing-host' };
  let hostUrl;
  try {
    hostUrl = new URL('http://' + host);
  } catch {
    return { ok: false, reason: 'invalid-host' };
  }
  if (!isLoopbackHostname(hostUrl.hostname)) {
    return { ok: false, reason: `non-loopback-host:${hostUrl.hostname}` };
  }

  const origin = headers.origin;
  const secFetchSite = headers['sec-fetch-site'];

  // DSH Desktop Electron renderer uses custom scheme `dsh-app://app`
  if (typeof origin === 'string' && origin !== '') {
    try {
      const originUrl = new URL(origin);
      if (originUrl.protocol === 'dsh-app:') {
        return { ok: true };
      }
      if (originUrl.host === hostUrl.host) {
        if (secFetchSite === 'cross-site') {
          return { ok: false, reason: 'cross-site-sec-fetch' };
        }
        return { ok: true };
      }
      return { ok: false, reason: `origin-mismatch:${origin}` };
    } catch {
      return { ok: false, reason: `invalid-origin:${origin}` };
    }
  }

  if (secFetchSite === 'cross-site') {
    return { ok: false, reason: 'cross-site-sec-fetch' };
  }
  return { ok: true };
}

/**
 * Boolean convenience wrapper.
 * @param {import('node:http').IncomingHttpHeaders} headers
 * @returns {boolean}
 */
export function isTrustedApiRequest(headers) {
  return checkTrustedApiRequest(headers).ok;
}
