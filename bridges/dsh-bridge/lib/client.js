window.__ModuleLoader__.load({
	id: "dsh-agents-dock-bridge",
	factory(require) {
		const React = require("react");

		const DONE_WINDOW_MS = 45000;
		const RUNNING_HOLD_MS = 1500;
		const KEEPALIVE_MS = 15000;

		function directoryBase(rawBase) {
			try {
				const u = new URL(rawBase);
				u.search = "";
				u.hash = "";
				if (!u.pathname.endsWith("/")) {
					const idx = u.pathname.lastIndexOf("/");
					u.pathname = idx >= 0 ? u.pathname.slice(0, idx + 1) : "/";
				}
				return u.href;
			} catch {
				return "http://127.0.0.1/";
			}
		}

		function hostRouteUrl(relPath) {
			const pageBase =
				(typeof document !== "undefined" && typeof document.baseURI === "string" && document.baseURI) ||
				(typeof window !== "undefined" && window.location && window.location.href) ||
				"http://127.0.0.1/";
			return new URL(relPath.replace(/^\/+/, ""), directoryBase(pageBase)).href;
		}

		function sessionRunning(summary, status) {
			return (summary && summary.running === true) || (status && status.running === true);
		}

		function deriveState(summary, status, locallyDone, heldRunning) {
			if (status && status.pendingInteraction) return "attention";
			if (status && status.completionUnread) return "done";
			if (sessionRunning(summary, status) || heldRunning) return "running";
			if (locallyDone) return "done";
			return "idle";
		}

		function buildSnapshotSessions(list, statusMap, localDone, runningHoldUntil) {
			if (!list || !list.byId) return [];
			const now = Date.now();
			const out = [];
			const seen = new Set();

			const emitOne = (id, summary) => {
				if (!summary || seen.has(id)) return;
				seen.add(id);
				const status = statusMap && typeof statusMap.get === "function" ? statusMap.get(id) : undefined;
				const rawRunning = sessionRunning(summary, status);
				if (rawRunning) runningHoldUntil.set(id, now + RUNNING_HOLD_MS);
				const heldRunning = rawRunning || (runningHoldUntil.get(id) || 0) > now;
				if (!heldRunning) runningHoldUntil.delete(id);

				const rawParent = typeof summary.parentId === "string" ? summary.parentId : "";
				const isChild =
					rawParent !== "" &&
					rawParent !== id &&
					(summary.origin === "subagent" || list.byId[rawParent] !== undefined);

				const state = deriveState(summary, status, (localDone.get(id) || 0) > now, heldRunning);
				out.push({
					id: String(id),
					parentId: isChild ? rawParent : null,
					title: summary.displayTitle || String(id),
					cwd: typeof summary.cwd === "string" ? summary.cwd : "",
					blank: summary.blank === true,
					state,
					pendingInteraction: !!(status && status.pendingInteraction),
					completionUnread: !!(status && status.completionUnread),
					running: heldRunning && !(status && status.completionUnread),
					updatedAt: typeof summary.updatedAt === "number" ? summary.updatedAt : 0,
				});
			};

			for (const id of list.ids || []) {
				emitOne(id, list.byId[id]);
			}
			for (const id of Object.keys(list.byId)) {
				emitOne(id, list.byId[id]);
			}
			return out;
		}

		function snapshotSignature(sessions, activeSessionId) {
			let sig = String(activeSessionId || "") + "|";
			for (const s of sessions) {
				sig += `${s.id}:${s.parentId || ""}:${s.state}:${s.updatedAt}:${s.title};`;
			}
			return sig;
		}

		return {
			name: "agents-dock-bridge",
			inject: ["slots", "sessions", "uiWorkspace", "uiSession", "uiSession.sessionStatus"],
			_test: { buildSnapshotSessions, deriveState, hostRouteUrl },
			apply(ctx) {
				const safeGet = (key) => {
					try {
						return typeof ctx.get === "function" ? ctx.get(key) || null : null;
					} catch {
						return null;
					}
				};

				const getSessionStatusService = () => {
					try {
						const direct = safeGet("uiSession.sessionStatus");
						if (direct) return direct;
						const uiSessionSvc = safeGet("uiSession");
						if (uiSessionSvc && uiSessionSvc.sessionStatus) {
							return uiSessionSvc.sessionStatus;
						}
					} catch {}
					return null;
				};

				const readSessionsList = () => {
					try {
						const sessionsSvc = safeGet("sessions");
						if (sessionsSvc && sessionsSvc.list && typeof sessionsSvc.list.getSnapshot === "function") {
							return sessionsSvc.list.getSnapshot() || null;
						}
					} catch {}
					return null;
				};

				const readStatusMap = () => {
					try {
						const statusSvc = getSessionStatusService();
						if (statusSvc && typeof statusSvc.getSnapshot === "function") {
							return statusSvc.getSnapshot() || null;
						}
					} catch {}
					return null;
				};

				let fallbackList = null;
				let fallbackStatus = null;
				const localDone = new Map();
				const runningHoldUntil = new Map();
				const previousRunning = new Map();
				const unsubscribes = [];
				let lastSig = "";
				let lastSentAt = 0;
				let lastPushError = "";
				let disposed = false;
				let pollController = null;

				function getActiveSessionId() {
					const ws = safeGet("uiWorkspace");
					try {
						if (ws && typeof ws.getActiveSessionId === "function") {
							return ws.getActiveSessionId() || null;
						}
						if (ws && ws.activeSessionId) {
							return String(ws.activeSessionId);
						}
					} catch {}
					return null;
				}

				function postJson(relPath, payload) {
					try {
						if (typeof fetch !== "function") return;
						fetch(hostRouteUrl(relPath), {
							method: "POST",
							headers: { "content-type": "application/json" },
							credentials: "same-origin",
							body: JSON.stringify(payload),
						}).catch(() => {});
					} catch {}
				}

				// Boot diagnostic ping so Host immediately knows client half loaded
				postJson("agents-dock-bridge/api/diag", {
					stage: "apply",
					hasSlots: !!(ctx && ctx.slots),
					hasUiWorkspace: !!safeGet("uiWorkspace"),
					hasSessions: !!safeGet("sessions"),
					hasUiSession: !!safeGet("uiSession"),
					hasSessionStatus: !!getSessionStatusService(),
					baseURI: typeof document !== "undefined" ? String(document.baseURI || "") : "",
				});

				function pushSnapshot(force) {
					if (disposed) return;
					try {
						const list = readSessionsList() || fallbackList;
						const statusMap = readStatusMap() || fallbackStatus;
						if (!list || !list.byId) return;

						const now = Date.now();
						for (const id of Object.keys(list.byId)) {
							const summary = list.byId[id];
							if (!summary) continue;
							const running = summary.running === true;
							const prev = previousRunning.get(id);
							previousRunning.set(id, running);
							if (prev === true && running === false) {
								localDone.set(id, now + DONE_WINDOW_MS);
							}
						}

						const projected = buildSnapshotSessions(list, statusMap, localDone, runningHoldUntil);
						if (list.phase === "pending" && projected.length === 0) return;

						const activeSessionId = getActiveSessionId();
						const sig = snapshotSignature(projected, activeSessionId);
						if (!force && sig === lastSig && now - lastSentAt < KEEPALIVE_MS) return;

						lastSig = sig;
						lastSentAt = now;
						postJson("agents-dock-bridge/api/snapshot", {
							generatedAt: now,
							activeSessionId,
							sessions: projected,
						});
					} catch (err) {
						const msg = String((err && err.message) || err);
						if (msg !== lastPushError) {
							lastPushError = msg;
							postJson("agents-dock-bridge/api/diag", {
								stage: "push-error",
								error: msg,
							});
						}
					}
				}

				function handleOpenSession(sessionId, requestId) {
					localDone.delete(sessionId);
					const ws = safeGet("uiWorkspace");
					let ok = false;
					let error = null;
					try {
						if (ws && typeof ws.openSession === "function") {
							ws.openSession(sessionId);
							ok = true;
						} else {
							error = "uiWorkspace.openSession unavailable";
						}
					} catch (err) {
						error = String((err && err.message) || err);
					}
					try {
						if (typeof window !== "undefined" && typeof window.focus === "function") {
							window.focus();
						}
					} catch {}
					postJson("agents-dock-bridge/api/ack", {
						requestId: requestId || null,
						sessionId,
						ok,
						error,
					});
					pushSnapshot(true);
				}

				async function startCommandPollLoop() {
					if (typeof fetch !== "function") return;
					while (!disposed) {
						try {
							pollController = typeof AbortController !== "undefined" ? new AbortController() : null;
							const res = await fetch(hostRouteUrl("agents-dock-bridge/api/poll"), {
								method: "POST",
								headers: { "content-type": "application/json" },
								credentials: "same-origin",
								body: "{}",
								signal: pollController ? pollController.signal : undefined,
							});
							if (disposed) break;
							if (res && res.ok) {
								const data = await res.json();
								if (data && Array.isArray(data.commands)) {
									for (const cmd of data.commands) {
										if (cmd && cmd.type === "openSession" && cmd.sessionId) {
											handleOpenSession(String(cmd.sessionId), cmd.requestId);
										}
									}
								}
							} else {
								await new Promise((r) => setTimeout(r, 2000));
							}
						} catch {
							if (disposed) break;
							await new Promise((r) => setTimeout(r, 2500));
						}
					}
				}

				function makeSilentMount(slotName) {
					let reported = false;
					return function SilentBridgeMount(props) {
						const sessionsView =
							typeof props.useSessions === "function" ? props.useSessions((value) => value) : null;
						const statusView =
							typeof props.useSessionStatus === "function" ? props.useSessionStatus((value) => value) : null;

						React.useEffect(() => {
							if (!reported) {
								reported = true;
								postJson("agents-dock-bridge/api/diag", {
									stage: "slot-mount",
									slotName,
									hasUseSessions: typeof props.useSessions === "function",
									hasUseSessionStatus: typeof props.useSessionStatus === "function",
									sessionIdsCount: sessionsView && Array.isArray(sessionsView.ids) ? sessionsView.ids.length : -1,
									hasById: !!(sessionsView && sessionsView.byId),
									byIdCount: sessionsView && sessionsView.byId ? Object.keys(sessionsView.byId).length : -1,
								});
							}
							if (sessionsView) fallbackList = sessionsView;
							if (statusView) fallbackStatus = statusView;
							if (sessionsView || statusView) pushSnapshot(false);
						}, [sessionsView, statusView]);

						return null;
					};
				}

				try {
					const sessionsSvc = safeGet("sessions");
					if (sessionsSvc && sessionsSvc.list && typeof sessionsSvc.list.subscribe === "function") {
						unsubscribes.push(sessionsSvc.list.subscribe(() => pushSnapshot(false)));
					}
				} catch {}
				try {
					const statusSvc = getSessionStatusService();
					if (statusSvc && typeof statusSvc.subscribe === "function") {
						unsubscribes.push(statusSvc.subscribe(() => pushSnapshot(false)));
					}
				} catch {}

				ctx.slots.inject("shell.overlay", () =>
					ctx.slots.register(
						{
							name: "shell.overlay",
							id: "agents-dock-bridge-overlay",
							order: 99,
						},
						makeSilentMount("shell.overlay"),
					),
				);
				ctx.slots.inject("sidebar.footer.action", () =>
					ctx.slots.register(
						{
							name: "sidebar.footer.action",
							id: "agents-dock-bridge-footer",
							order: 99,
						},
						makeSilentMount("sidebar.footer.action"),
					),
				);

				pushSnapshot(false);
				startCommandPollLoop();
				const keepalive = setInterval(() => pushSnapshot(true), KEEPALIVE_MS);

				ctx.effect(
					() => () => {
						disposed = true;
						for (const unsubscribe of unsubscribes) {
							try {
								unsubscribe();
							} catch {}
						}
						unsubscribes.length = 0;
						clearInterval(keepalive);
						if (pollController) {
							try {
								pollController.abort();
							} catch {}
						}
					},
					"agents-dock-bridge: lifetime",
				);
			},
		};
	},
});
