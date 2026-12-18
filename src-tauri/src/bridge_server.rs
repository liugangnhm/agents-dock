use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, oneshot, Mutex, RwLock};
use uuid::Uuid;

use crate::core::settings::dock_home_dir;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshWireSession {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub blank: bool,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub pending_interaction: bool,
    #[serde(default)]
    pub completion_unread: bool,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshLiveEnvelope {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub client_count: usize,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub snapshot_at: i64,
    #[serde(default)]
    pub active_session_id: Option<String>,
    #[serde(default)]
    pub sessions: Vec<DshWireSession>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeCommand {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSessionAck {
    pub request_id: Option<String>,
    pub session_id: Option<String>,
    pub ok: bool,
    pub error: Option<String>,
}

pub struct BridgeHub {
    pub port: u16,
    token: String,
    cmd_tx: broadcast::Sender<BridgeCommand>,
    connected_hosts: AtomicUsize,
    latest_dsh: RwLock<Option<DshLiveEnvelope>>,
    pending_acks: Mutex<HashMap<String, oneshot::Sender<OpenSessionAck>>>,
    on_snapshot_notify: tokio::sync::Notify,
}

impl BridgeHub {
    pub async fn start() -> Result<Arc<Self>, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("bind loopback bridge failed: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("get local addr failed: {e}"))?
            .port();
        let token = Uuid::new_v4().to_string();

        let (cmd_tx, _) = broadcast::channel(64);
        let hub = Arc::new(Self {
            port,
            token: token.clone(),
            cmd_tx,
            connected_hosts: AtomicUsize::new(0),
            latest_dsh: RwLock::new(None),
            pending_acks: Mutex::new(HashMap::new()),
            on_snapshot_notify: tokio::sync::Notify::new(),
        });

        write_bridge_file(port, &token)?;

        let accept_hub = Arc::clone(&hub);
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _addr)) => {
                        let conn_hub = Arc::clone(&accept_hub);
                        tokio::spawn(async move {
                            let _ = handle_connection(stream, conn_hub).await;
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });

        Ok(hub)
    }

    pub fn is_dsh_connected(&self) -> bool {
        self.connected_hosts.load(Ordering::Relaxed) > 0
    }

    pub async fn latest_dsh_snapshot(&self) -> Option<DshLiveEnvelope> {
        self.latest_dsh.read().await.clone()
    }

    pub async fn wait_for_snapshot(&self) {
        self.on_snapshot_notify.notified().await;
    }

    pub async fn send_open_session(
        &self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<OpenSessionAck, String> {
        if !self.is_dsh_connected() {
            return Err("DSH 桥接插件未连接".to_string());
        }
        let req_id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending_acks.lock().await;
            guard.insert(req_id.clone(), tx);
        }

        let cmd = BridgeCommand {
            kind: "openSession".to_string(),
            session_id: Some(session_id.to_string()),
            request_id: Some(req_id.clone()),
        };
        let _ = self.cmd_tx.send(cmd);

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(ack)) => Ok(ack),
            Ok(Err(_)) => Err("桥接应答通道意外关闭".to_string()),
            Err(_) => {
                let mut guard = self.pending_acks.lock().await;
                guard.remove(&req_id);
                Err("等待 DSH 客户端响应超时".to_string())
            }
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn write_bridge_file(port: u16, token: &str) -> Result<(), String> {
    let dir = dock_home_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("create dock home dir failed: {e}"))?;
    let path = dir.join("bridge.json");
    let tmp = dir.join("bridge.json.tmp");
    let payload = serde_json::json!({
        "host": "127.0.0.1",
        "port": port,
        "token": token,
        "pid": std::process::id(),
        "updatedAt": now_ms(),
    });
    fs::write(
        &tmp,
        serde_json::to_string_pretty(&payload).unwrap_or_default(),
    )
    .map_err(|e| format!("write bridge.json.tmp failed: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("rename bridge.json failed: {e}"))?;
    Ok(())
}

async fn write_json_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

async fn handle_connection(mut stream: TcpStream, hub: Arc<BridgeHub>) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(8192);
    let mut temp = [0u8; 4096];

    let header_end = loop {
        let n = stream.read(&mut temp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&temp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            write_json_response(&mut stream, 431, "Header Too Large", r#"{"ok":false}"#).await?;
            return Ok(());
        }
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_str.lines();
    let Some(req_line) = lines.next() else {
        return Ok(());
    };
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0].to_string();
    let path = parts[1].split('?').next().unwrap_or(parts[1]).to_string();

    let mut content_length: usize = 0;
    let mut req_token = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if kl == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if kl == "x-agents-dock-token" {
                req_token = val.to_string();
            }
        }
    }

    if req_token != hub.token {
        write_json_response(&mut stream, 403, "Forbidden", r#"{"ok":false,"error":"invalid token"}"#).await?;
        return Ok(());
    }

    let body_start = header_end + 4;
    if content_length > 2 * 1024 * 1024 {
        write_json_response(&mut stream, 413, "Payload Too Large", r#"{"ok":false}"#).await?;
        return Ok(());
    }
    while buf.len() < body_start + content_length {
        let n = stream.read(&mut temp).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&temp[..n]);
    }
    let body_bytes = &buf[body_start..(body_start + content_length).min(buf.len())];

    match (method.as_str(), path.as_str()) {
        ("GET", "/bridge/dsh/commands") => {
            let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: connected\n\n";
            stream.write_all(header.as_bytes()).await?;
            stream.flush().await?;

            hub.connected_hosts.fetch_add(1, Ordering::Relaxed);
            hub.on_snapshot_notify.notify_waiters();

            let mut rx = hub.cmd_tx.subscribe();
            let mut ping_interval = tokio::time::interval(Duration::from_secs(20));
            ping_interval.tick().await;

            loop {
                tokio::select! {
                    cmd_res = rx.recv() => {
                        match cmd_res {
                            Ok(cmd) => {
                                let json = serde_json::to_string(&cmd).unwrap_or_default();
                                let frame = format!("event: command\ndata: {json}\n\n");
                                if stream.write_all(frame.as_bytes()).await.is_err() {
                                    break;
                                }
                                let _ = stream.flush().await;
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    _ = ping_interval.tick() => {
                        if stream.write_all(b": ping\n\n").await.is_err() {
                            break;
                        }
                        let _ = stream.flush().await;
                    }
                }
            }

            hub.connected_hosts.fetch_sub(1, Ordering::Relaxed);
            hub.on_snapshot_notify.notify_waiters();
            Ok(())
        }
        ("POST", "/bridge/dsh/snapshot") => {
            match serde_json::from_slice::<DshLiveEnvelope>(body_bytes) {
                Ok(mut env) => {
                    if env.updated_at == 0 {
                        env.updated_at = now_ms();
                    }
                    {
                        let mut guard = hub.latest_dsh.write().await;
                        *guard = Some(env);
                    }
                    hub.on_snapshot_notify.notify_waiters();
                    write_json_response(&mut stream, 200, "OK", r#"{"ok":true}"#).await
                }
                Err(_) => {
                    write_json_response(&mut stream, 400, "Bad Request", r#"{"ok":false,"error":"bad json"}"#).await
                }
            }
        }
        ("POST", "/bridge/dsh/ack") => {
            if let Ok(ack) = serde_json::from_slice::<OpenSessionAck>(body_bytes) {
                if let Some(ref req_id) = ack.request_id {
                    let tx = {
                        let mut guard = hub.pending_acks.lock().await;
                        guard.remove(req_id)
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(ack);
                    }
                }
                write_json_response(&mut stream, 200, "OK", r#"{"ok":true}"#).await
            } else {
                write_json_response(&mut stream, 400, "Bad Request", r#"{"ok":false}"#).await
            }
        }
        ("GET", "/bridge/health") => {
            let body = serde_json::json!({
                "ok": true,
                "dshConnected": hub.is_dsh_connected(),
            })
            .to_string();
            write_json_response(&mut stream, 200, "OK", &body).await
        }
        _ => write_json_response(&mut stream, 404, "Not Found", r#"{"ok":false}"#).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bridge_hub_auth_snapshot_and_command_ack_roundtrip() {
        let hub = BridgeHub::start().await.expect("start bridge hub");
        let addr = format!("127.0.0.1:{}", hub.port);

        // 1. Wrong token rejected with 403
        {
            let mut s = TcpStream::connect(&addr).await.unwrap();
            s.write_all(b"GET /bridge/health HTTP/1.1\r\nHost: 127.0.0.1\r\nx-agents-dock-token: wrong\r\n\r\n")
                .await
                .unwrap();
            let mut resp = String::new();
            s.read_to_string(&mut resp).await.unwrap();
            assert!(resp.starts_with("HTTP/1.1 403"));
        }

        // 2. Connect SSE client with valid token
        let mut sse = TcpStream::connect(&addr).await.unwrap();
        let sse_req = format!(
            "GET /bridge/dsh/commands HTTP/1.1\r\nHost: 127.0.0.1\r\nx-agents-dock-token: {}\r\n\r\n",
            hub.token
        );
        sse.write_all(sse_req.as_bytes()).await.unwrap();
        let mut head = [0u8; 256];
        let n = sse.read(&mut head).await.unwrap();
        assert!(String::from_utf8_lossy(&head[..n]).contains("200 OK"));
        assert!(hub.is_dsh_connected());

        // 3. Push snapshot
        let body = r#"{"source":"dsh-bridge","clientCount":1,"sessions":[{"id":"s1","parentId":null,"title":"Test DSH","cwd":"D:\\repo","state":"attention","updatedAt":1234}]}"#;
        {
            let mut s = TcpStream::connect(&addr).await.unwrap();
            let req = format!(
                "POST /bridge/dsh/snapshot HTTP/1.1\r\nHost: 127.0.0.1\r\nx-agents-dock-token: {}\r\nContent-Length: {}\r\n\r\n{}",
                hub.token,
                body.len(),
                body
            );
            s.write_all(req.as_bytes()).await.unwrap();
            let mut resp = String::new();
            s.read_to_string(&mut resp).await.unwrap();
            assert!(resp.starts_with("HTTP/1.1 200"));
        }
        let snap = hub.latest_dsh_snapshot().await.expect("snapshot stored");
        assert_eq!(snap.sessions.len(), 1);
        assert_eq!(snap.sessions[0].state, "attention");

        // 4. Send openSession command and verify SSE receives it + ack resolves
        let hub_clone = Arc::clone(&hub);
        let send_fut = tokio::spawn(async move {
            hub_clone
                .send_open_session("s1", Duration::from_secs(2))
                .await
        });

        let mut cmd_buf = [0u8; 512];
        let cn = sse.read(&mut cmd_buf).await.unwrap();
        let frame = String::from_utf8_lossy(&cmd_buf[..cn]);
        let data_line = frame
            .lines()
            .find(|l| l.starts_with("data:"))
            .expect("SSE data line");
        let cmd: BridgeCommand = serde_json::from_str(data_line.trim_start_matches("data:").trim()).unwrap();
        assert_eq!(cmd.session_id.as_deref(), Some("s1"));

        let ack_body = serde_json::json!({
            "requestId": cmd.request_id,
            "sessionId": "s1",
            "ok": true,
            "error": null
        })
        .to_string();
        {
            let mut s = TcpStream::connect(&addr).await.unwrap();
            let req = format!(
                "POST /bridge/dsh/ack HTTP/1.1\r\nHost: 127.0.0.1\r\nx-agents-dock-token: {}\r\nContent-Length: {}\r\n\r\n{}",
                hub.token,
                ack_body.len(),
                ack_body
            );
            s.write_all(req.as_bytes()).await.unwrap();
            let mut resp = String::new();
            s.read_to_string(&mut resp).await.unwrap();
            assert!(resp.starts_with("HTTP/1.1 200"));
        }

        let ack = send_fut.await.unwrap().expect("ack resolved");
        assert!(ack.ok);
    }
}
