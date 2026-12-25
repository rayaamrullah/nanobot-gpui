//! Gateway transport: bootstrap over HTTP, then a WebSocket carrying JSON frames.
//!
//! The socket is also the only mutation channel. `Connection::request` sends a
//! `webui_request` envelope and waits for the matching `webui_response`; the
//! reader task below routes those frames into the waiter map instead of
//! dropping them. See `crate::mutate` for the envelope and the parse.

use anyhow::{anyhow, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::mutate::{self, Pending, Transport};

use crate::protocol::{parse_inbound, BootstrapResponse, InboundEvent, OutboundEvent};

pub type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Handle for pushing frames at the gateway. Dropping it closes the socket task.
#[derive(Clone)]
pub struct Connection {
    outbound: UnboundedSender<Value>,
    pending: Pending,
}

impl Connection {
    pub fn send(&self, event: OutboundEvent) -> Result<()> {
        let value = serde_json::to_value(&event).context("encoding outbound frame")?;
        self.send_json(value)
    }

    /// Send an already-built frame. Used for `webui_request` and for the frame
    /// types that are not mutations (`fork_chat`, `attach`, ...).
    pub fn send_json(&self, value: Value) -> Result<()> {
        self.outbound
            .send(value)
            .map_err(|_| anyhow!("websocket connection is closed"))
    }

    /// Run one WebUI mutation and return its `result`.
    ///
    /// The waiter is registered *before* the frame is queued, so a reply that
    /// arrives immediately cannot be missed. On timeout the waiter is dropped
    /// and the error names the action, because "timed out" alone is useless.
    pub async fn request(
        &self,
        action: &str,
        payload: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let (request_id, frame) = mutate::envelope(action, payload);
        let waiter = self.pending.register(&request_id);

        if let Err(err) = self.send_json(frame) {
            self.pending.forget(&request_id);
            return Err(err.context(format!("sending {action}")));
        }

        match tokio::time::timeout(timeout, waiter).await {
            Ok(Ok(response)) => match mutate::parse_response(&response) {
                Some(Ok(result)) => Ok(result),
                Some(Err(message)) => Err(anyhow!("{action} failed: {message}")),
                None => Err(anyhow!(
                    "{action}: gateway answered with a frame that is not a webui_response"
                )),
            },
            Ok(Err(_)) => Err(anyhow!(
                "{action}: websocket closed before the gateway answered"
            )),
            Err(_) => {
                self.pending.forget(&request_id);
                Err(anyhow!(
                    "{action} timed out after {}s waiting for webui_response",
                    timeout.as_secs_f32()
                ))
            }
        }
    }
}

impl Transport for Connection {
    fn request(
        &self,
        action: &str,
        payload: Value,
        timeout: Duration,
    ) -> impl std::future::Future<Output = Result<Value>> + Send {
        async move { Connection::request(self, action, payload, timeout).await }
    }
}

/// `GET {base_url}/webui/bootstrap` with the token-issue secret.
pub async fn bootstrap(base_url: &str, secret: &str) -> Result<BootstrapResponse> {
    let url = format!("{}/webui/bootstrap", base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .context("building HTTP client")?;

    let response = client
        .get(&url)
        .header("X-Nanobot-Auth", secret)
        .send()
        .await
        .with_context(|| format!("GET {url} failed (is the gateway running?)"))?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        let body = body.trim();
        let body = if body.len() > 300 { &body[..300] } else { body };
        return Err(anyhow!("bootstrap returned {status}: {body}"));
    }

    let parsed: BootstrapResponse = response
        .json()
        .await
        .context("bootstrap response was not the expected JSON")?;
    if parsed.ws_url.trim().is_empty() {
        return Err(anyhow!("bootstrap response has no ws_url"));
    }
    Ok(parsed)
}

/// Append the one-time token and a client id to the advertised WebSocket URL.
pub fn build_ws_url(boot: &BootstrapResponse, client_id: &str) -> String {
    let base = boot.ws_url.trim();
    let mut url = base.to_string();
    let mut sep = if base.contains('?') { '&' } else { '?' };
    if let Some(token) = boot.token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        url.push(sep);
        url.push_str("token=");
        url.push_str(token);
        sep = '&';
    }
    url.push(sep);
    url.push_str("client_id=");
    url.push_str(client_id);
    url
}

/// Open the WebSocket. The handshake token is single-use, so this is called once per connect.
pub async fn connect(ws_url: &str) -> Result<WsStream> {
    let (stream, _response) = tokio_tungstenite::connect_async(ws_url)
        .await
        .with_context(|| format!("websocket handshake failed for {ws_url}"))?;
    Ok(stream)
}

/// Own the socket in a background task: forward outbound frames, decode inbound ones
/// into `inbound`. Unparseable frames are logged and skipped; the connection stays up.
///
/// `webui_response` frames are consumed here: they belong to a waiting mutation,
/// not to the UI event stream.
pub fn spawn(stream: WsStream, inbound: UnboundedSender<InboundEvent>) -> Connection {
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    let pending = Pending::new();
    let reader_pending = pending.clone();

    tokio::spawn(async move {
        let (mut sink, mut source) = stream.split();

        loop {
            tokio::select! {
                outgoing = out_rx.recv() => {
                    let Some(value) = outgoing else { break };
                    let payload = match serde_json::to_string(&value) {
                        Ok(payload) => payload,
                        Err(err) => {
                            eprintln!("[gateway] cannot encode outbound frame: {err}");
                            continue;
                        }
                    };
                    if let Err(err) = sink.send(WsMessage::Text(payload.into())).await {
                        eprintln!("[gateway] send failed: {err}");
                        break;
                    }
                }
                frame = source.next() => {
                    match frame {
                        Some(Ok(WsMessage::Text(text))) => {
                            let answered = match serde_json::from_str::<Value>(text.as_str()) {
                                Ok(value) => reader_pending.resolve(&value),
                                Err(_) => false,
                            };
                            if answered {
                                continue;
                            }
                            if std::env::var_os("NANOBOT_GUI_DEBUG").is_some() {
                                let head: String = text.chars().take(160).collect();
                                eprintln!("[frame] {head}");
                            }
                            match parse_inbound(text.as_str()) {
                                Ok(event) => {
                                    if inbound.send(event).is_err() {
                                        break;
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[gateway] skipping unparsed frame ({err}): {text}");
                                }
                            }
                        }
                        Some(Ok(WsMessage::Binary(_))) | Some(Ok(WsMessage::Ping(_))) | Some(Ok(WsMessage::Pong(_))) => {}
                        Some(Ok(WsMessage::Close(reason))) => {
                            eprintln!("[gateway] closed by server: {reason:?}");
                            break;
                        }
                        Some(Ok(WsMessage::Frame(_))) => {}
                        Some(Err(err)) => {
                            eprintln!("[gateway] socket error: {err}");
                            break;
                        }
                        None => break,
                    }
                }
            }
        }

        // No more frames will arrive: release every waiting mutation instead of
        // letting it sit until its timeout.
        reader_pending.fail_all();
        // Dropping `inbound` here lets the UI side notice the disconnect.
    });

    Connection {
        outbound: out_tx,
        pending,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// End-to-end smoke test against a live gateway. Run with:
    /// `cargo test -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "needs a running nanobot gateway"]
    async fn live_roundtrip() {
        let (base_url, secret) = crate::config::load().expect("config");
        let boot = bootstrap(&base_url, &secret).await.expect("bootstrap");
        let ws_url = build_ws_url(&boot, "nanobot-gui-smoke");
        let stream = connect(&ws_url).await.expect("connect");

        let (tx, mut rx) = mpsc::unbounded_channel();
        let connection = spawn(stream, tx);

        let mut chat_id = None;
        while let Some(event) = rx.recv().await {
            if let InboundEvent::Ready { chat_id: id, .. } = event {
                chat_id = Some(id);
                break;
            }
        }
        let chat_id = chat_id.expect("ready event");

        connection
            .send(OutboundEvent::Message {
                chat_id,
                content: "Reply with exactly: pong".to_string(),
                turn_id: "smoke-1".to_string(),
                webui: true,
            })
            .expect("send");

        let mut saw_delta = false;
        let outcome = tokio::time::timeout(Duration::from_secs(90), async {
            while let Some(event) = rx.recv().await {
                match event {
                    InboundEvent::Delta { .. } => saw_delta = true,
                    InboundEvent::StreamEnd { .. } | InboundEvent::Message { .. } => break,
                    InboundEvent::Error { detail, reason } => {
                        panic!("gateway error: {detail:?} {reason:?}")
                    }
                    _ => {}
                }
            }
        })
        .await;

        assert!(outcome.is_ok(), "timed out waiting for the reply");
        assert!(saw_delta, "no delta frames arrived");
    }
}
