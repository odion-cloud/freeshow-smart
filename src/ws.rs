//! Lightweight native Rust WebSocket broadcast hub (zero tokio/async runtime overhead).
//! Protocol matches FreeShow's `AiRealtimePacket` format so renderer panels & companion
//! clients can subscribe directly to live transcript, status, scripture, and notes streams.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tungstenite::Message;

const MAX_BACKLOG_ACTIVITY: usize = 40;

#[derive(Default)]
struct WsInner {
    clients: Vec<SyncSender<String>>,
    latest_snapshot: HashMap<String, Value>,
    recent_activity: Vec<Value>,
}

#[derive(Clone)]
pub struct WsHub {
    port: u16,
    seq: Arc<AtomicU64>,
    inner: Arc<Mutex<WsInner>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl WsHub {
    pub fn start(preferred_port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", preferred_port))
            .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
            .map_err(|e| format!("WebSocket bind failed: {e}"))?;
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(preferred_port);

        let hub = Self {
            port,
            seq: Arc::new(AtomicU64::new(0)),
            inner: Arc::new(Mutex::new(WsInner::default())),
        };

        let hub_bg = hub.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_nodelay(true);
                let client_hub = hub_bg.clone();
                thread::spawn(move || {
                    let Ok(mut ws) = tungstenite::accept(stream) else {
                        return;
                    };
                    let _ = ws.get_mut().set_read_timeout(Some(Duration::from_millis(80)));
                    let (tx, rx) = mpsc::sync_channel::<String>(128);

                    let init_snapshot = {
                        let mut inner = client_hub.inner.lock().unwrap();
                        inner.clients.push(tx);
                        let snapshots: Vec<Value> = inner.latest_snapshot.values().cloned().collect();
                        if !snapshots.is_empty() || !inner.recent_activity.is_empty() {
                            Some(
                                json!({
                                    "type": "snapshot",
                                    "ts": now_ms(),
                                    "snapshots": snapshots,
                                    "activity": inner.recent_activity,
                                })
                                .to_string(),
                            )
                        } else {
                            None
                        }
                    };

                    if let Some(snap) = init_snapshot {
                        if ws.send(Message::Text(snap)).is_err() {
                            return;
                        }
                    }

                    loop {
                        let mut sent_any = false;
                        while let Ok(payload) = rx.try_recv() {
                            if ws.send(Message::Text(payload)).is_err() {
                                return;
                            }
                            sent_any = true;
                        }
                        match ws.read() {
                            Ok(Message::Text(txt)) => {
                                if let Ok(parsed) = serde_json::from_str::<Value>(&txt) {
                                    if let (Some(ch), Some(data)) = (
                                        parsed.get("type").and_then(Value::as_str),
                                        parsed.get("data"),
                                    ) {
                                        client_hub.broadcast(ch, data.clone());
                                    }
                                }
                            }
                            Ok(Message::Ping(p)) => {
                                if ws.send(Message::Pong(p)).is_err() {
                                    return;
                                }
                            }
                            Ok(Message::Close(_)) => return,
                            Ok(_) => {}
                            Err(tungstenite::Error::Io(ref e))
                                if e.kind() == std::io::ErrorKind::WouldBlock
                                    || e.kind() == std::io::ErrorKind::TimedOut =>
                            {
                                if !sent_any {
                                    thread::sleep(Duration::from_millis(12));
                                }
                            }
                            Err(_) => return,
                        }
                    }
                });
            }
        });

        Ok(hub)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn broadcast(&self, channel: &str, data: Value) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let packet = json!({
            "type": channel,
            "seq": seq,
            "ts": now_ms(),
            "data": data,
        });
        let payload = packet.to_string();

        let mut inner = self.inner.lock().unwrap();
        if channel == "ai_activity" {
            inner.recent_activity.insert(0, packet);
            inner.recent_activity.truncate(MAX_BACKLOG_ACTIVITY);
        } else {
            inner.latest_snapshot.insert(channel.to_string(), packet);
        }
        inner.clients.retain(|tx| match tx.try_send(payload.clone()) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_)) => true,
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        });
    }
}

