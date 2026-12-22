//! One question to the agent: ACP (Agent Client Protocol), JSON-RPC 2.0 over
//! a WebSocket to `goose serve`, as the other programs of the LFS build speak
//! it.
//!
//! What is asked about is mail, and anybody can write in it. So the agent
//! gets no tools at all here: the session is made without extensions, files
//! and terminal are not lent out, every wish to use something is refused, and
//! a try at it ends the question. Each question has a session of its own, that
//! is deleted afterwards, so nothing in one letter can reach into the next.

use std::time::Duration;

use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Error, Message as Ws};

use crate::tr;

/// Where goose works: the agent's own home, not the user's.
const PLACE: &str = "/var/lib/ai";
/// Between two signs of life.
const PATIENCE: Duration = Duration::from_secs(180);
const LONGEST: usize = 200_000;

#[derive(Default)]
struct Talk {
    last: u64,
    session: Option<String>,
    answer: String,
}

enum Heard {
    Nothing,
    Say(Value),
    Text(String),
    Done,
}

const HELLO: u64 = 1;
const SESSION: u64 = 2;
const PROMPT: u64 = 3;

impl Talk {
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.last += 1;
        json!({"jsonrpc": "2.0", "id": self.last, "method": method, "params": params})
    }

    fn hello(&mut self) -> Value {
        self.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                "clientInfo": {"name": "kuvert", "version": env!("CARGO_PKG_VERSION")},
            }),
        )
    }

    fn heard(&mut self, m: &Value, prompt: &str) -> Result<Heard, String> {
        let params = m.get("params").unwrap_or(&Value::Null);
        match (m.get("method").and_then(Value::as_str), m.get("id")) {
            (Some("session/update"), None) => {
                let u = params.get("update").unwrap_or(&Value::Null);
                match u.get("sessionUpdate").and_then(Value::as_str) {
                    Some("agent_message_chunk") => {
                        let t = u.pointer("/content/text").and_then(Value::as_str).unwrap_or_default().to_string();
                        self.answer.push_str(&t);
                        if self.answer.len() > LONGEST {
                            return Err(tr("Svaret blev för långt.", "The answer became too long.").into());
                        }
                        Ok(Heard::Text(t))
                    }
                    Some("tool_call") => Err(tr(
                        "Agenten försökte använda ett verktyg, så Kuvert avbröt. Det kan bero på något som står i mejlet.",
                        "The agent tried to use a tool, so Kuvert stopped it. Something in the message may be the reason.",
                    )
                    .into()),
                    _ => Ok(Heard::Nothing),
                }
            }
            (Some("session/request_permission"), Some(id)) => {
                Ok(Heard::Say(json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": {"outcome": "cancelled"}}})))
            }
            (Some(method), Some(id)) => {
                let error = json!({"code": -32601, "message": format!("method not supported: {method}")});
                Ok(Heard::Say(json!({"jsonrpc": "2.0", "id": id, "error": error})))
            }
            (None, Some(id)) => {
                if let Some(e) = m.get("error").filter(|_| id.as_u64().is_some_and(|i| i <= PROMPT)) {
                    return Err(format!("goose: {}", error_text(e)));
                }
                match id.as_u64() {
                    Some(HELLO) => Ok(Heard::Say(self.request(
                        "session/new",
                        // An empty list, and not none: then goose starts the
                        // extensions of its own settings
                        json!({"cwd": PLACE, "mcpServers": [], "_meta": {"enabledExtensions": [], "hidden": true, "sessionTitle": "Kuvert"}}),
                    ))),
                    Some(SESSION) => {
                        let s = m.pointer("/result/sessionId").and_then(Value::as_str).ok_or("goose: sessionId")?;
                        self.session = Some(s.into());
                        let p = json!({"sessionId": s, "prompt": [{"type": "text", "text": prompt}]});
                        Ok(Heard::Say(self.request("session/prompt", p)))
                    }
                    Some(PROMPT) => Ok(Heard::Done),
                    _ => Ok(Heard::Nothing),
                }
            }
            _ => Ok(Heard::Nothing),
        }
    }
}

fn error_text(e: &Value) -> String {
    let text = e.get("message").and_then(Value::as_str).unwrap_or("error");
    match e.get("data").filter(|d| !d.is_null()) {
        Some(d) => format!("{text}: {}", d.as_str().map_or_else(|| d.to_string(), String::from)),
        None => text.into(),
    }
}

/// Asks, and gives the whole answer. The parts of it go to `parts` as they
/// come. When `stop` is told, or dropped, it ends.
pub async fn ask(
    url: &str,
    secret: &str,
    prompt: &str,
    parts: UnboundedSender<String>,
    mut stop: oneshot::Receiver<()>,
) -> Result<String, String> {
    let gone = || tr("Kontakten med agenten bröts.", "The connection to the agent was lost.").to_string();
    let asleep = || {
        tr("Agenten svarar inte. Kör den? systemctl status ai-goose", "The agent does not answer. Is it running? systemctl status ai-goose")
            .to_string()
    };
    let (Ok(mut request), Ok(secret)) = (url.into_client_request(), HeaderValue::from_str(secret)) else { return Err(asleep()) };
    request.headers_mut().insert("X-Secret-Key", secret);
    let ws = match tokio::time::timeout(Duration::from_secs(10), connect_async(request)).await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(Error::Http(r))) if r.status().as_u16() == 401 => {
            return Err(tr(
                "Agenten godtog inte nyckeln. Kör system/install-agent.sh som root.",
                "The agent refused the key. Run system/install-agent.sh as root.",
            )
            .into());
        }
        _ => return Err(asleep()),
    };
    let (mut sink, mut incoming) = ws.split();
    let mut t = Talk::default();
    let mut say = Some(t.hello());
    let result = loop {
        if let Some(m) = say.take()
            && sink.send(Ws::Text(m.to_string().into())).await.is_err()
        {
            return Err(gone());
        }
        let raw = tokio::select! {
            _ = &mut stop => break Err(tr("Avbrutet.", "Stopped.").to_string()),
            m = tokio::time::timeout(PATIENCE, incoming.next()) => match m {
                Err(_) => break Err(tr("Agenten slutade svara.", "The agent stopped answering.").to_string()),
                Ok(Some(Ok(Ws::Text(raw)))) => raw,
                Ok(Some(Ok(Ws::Close(_)) | Err(_)) | None) => return Err(gone()),
                Ok(Some(Ok(_))) => continue,
            }
        };
        let Ok(m) = serde_json::from_str::<Value>(raw.as_str()) else { continue };
        match t.heard(&m, prompt) {
            Ok(Heard::Nothing) => {}
            Ok(Heard::Say(v)) => say = Some(v),
            Ok(Heard::Text(s)) => {
                let _ = parts.send(s);
            }
            Ok(Heard::Done) => break Ok(std::mem::take(&mut t.answer)),
            Err(e) => break Err(e),
        }
    };
    // Nothing of the mail is left with the agent
    if let Some(s) = t.session.clone() {
        if result.is_err() {
            let cancel = json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": s}});
            let _ = sink.send(Ws::Text(cancel.to_string().into())).await;
        }
        let bye = t.request("session/delete", json!({"sessionId": s}));
        let id = bye["id"].clone();
        let _ = sink.send(Ws::Text(bye.to_string().into())).await;
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(Ok(m)) = incoming.next().await {
                if let Ws::Text(raw) = m
                    && serde_json::from_str::<Value>(raw.as_str()).is_ok_and(|v| v["id"] == id && v.get("method").is_none())
                {
                    break;
                }
            }
        })
        .await;
    }
    let _ = sink.close().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> Talk {
        let mut t = Talk::default();
        let hello = t.hello();
        assert_eq!(hello.pointer("/params/clientCapabilities/terminal"), Some(&json!(false)));
        let Ok(Heard::Say(new)) = t.heard(&json!({"id": 1, "result": {}}), "Hej") else { panic!() };
        assert_eq!((new["method"].as_str(), new.pointer("/params/_meta/enabledExtensions")), (Some("session/new"), Some(&json!([]))));
        let Ok(Heard::Say(p)) = t.heard(&json!({"id": 2, "result": {"sessionId": "s"}}), "Hej") else { panic!() };
        assert_eq!(p.pointer("/params/prompt/0/text"), Some(&json!("Hej")));
        t
    }

    fn news(u: &Value) -> Value {
        json!({"method": "session/update", "params": {"update": u}})
    }

    #[test]
    fn a_question() {
        let mut t = opened();
        for s in ["Sva", "r"] {
            let m = news(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": s}}));
            assert!(matches!(t.heard(&m, ""), Ok(Heard::Text(x)) if x == s));
        }
        assert!(matches!(t.heard(&json!({"id": 3, "result": {"stopReason": "end_turn"}}), ""), Ok(Heard::Done)));
        assert_eq!(t.answer, "Svar");
    }

    #[test]
    fn it_gets_nothing_to_work_with() {
        let mut t = opened();
        let ask =
            json!({"id": 9, "method": "session/request_permission", "params": {"options": [{"optionId": "a", "kind": "allow_once"}]}});
        let Ok(Heard::Say(no)) = t.heard(&ask, "") else { panic!() };
        assert_eq!(no.pointer("/result/outcome/outcome"), Some(&json!("cancelled")));
        let Ok(Heard::Say(no)) = t.heard(&json!({"id": "x", "method": "fs/read_text_file", "params": {"path": "/a"}}), "") else {
            panic!()
        };
        assert_eq!(no["error"]["code"], -32601);
        assert!(t.heard(&news(&json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "shell"})), "").is_err());
        assert!(
            t.heard(&json!({"id": 3, "error": {"message": "Internal error", "data": "no model"}}), "")
                .is_err_and(|e| e == "goose: Internal error: no model")
        );
    }
}
