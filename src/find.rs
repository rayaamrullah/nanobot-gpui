//! Cari isi pesan di gateway (`POST /api/session-search`).
//!
//! Percakapan aplikasi chat diperiksa satu per satu: gateway membalas
//! `nextChannel` (dan kadang `channelCursor`) untuk melanjutkan.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde::Deserialize;
use serde_json::{json, Value};

const LIMIT: usize = 40;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub chat_id: String,
    #[serde(default)]
    pub preview: String,
    #[serde(default)]
    pub message_id: String,
}

struct Batch {
    ids: Vec<String>,
    cursor: Option<String>,
}

/// Potongan berikutnya setelah satu balasan.
fn follow_up(batch: &Batch, reply: &Value) -> Vec<Batch> {
    let text = |field: &str| reply.get(field).and_then(Value::as_str).filter(|t| !t.is_empty());
    let cursor = text("channelCursor").map(str::to_string);
    if cursor.is_some() && cursor == batch.cursor {
        return Vec::new();
    }
    let Some(at) = text("nextChannel").and_then(|id| batch.ids.iter().position(|i| i == id)) else {
        return Vec::new();
    };
    // Tanpa kursor, posisinya harus maju; kalau tidak, pencarian berputar terus.
    if cursor.is_none() && at == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let rest = if cursor.is_some() { at + 1 } else { at };
    if cursor.is_some() {
        out.push(Batch { ids: vec![batch.ids[at].clone()], cursor });
    }
    if rest < batch.ids.len() {
        out.push(Batch { ids: batch.ids[rest..].to_vec(), cursor: None });
    }
    out
}

/// `ids` terurut dari topik terbaru; hasilnya mengikuti urutan yang sama.
pub async fn run(http: &reqwest::Client, base: &str, token: &str, query: &str, ids: &[String]) -> Result<Vec<Found>> {
    let started = Instant::now();
    let (channel, native): (Vec<String>, Vec<String>) = ids.iter().cloned().partition(|id| id.starts_with("channel."));
    let mut queue: VecDeque<Batch> =
        [native, channel].into_iter().filter(|ids| !ids.is_empty()).map(|ids| Batch { ids, cursor: None }).collect();
    let mut found: Vec<Found> = Vec::new();
    while let Some(batch) = queue.pop_front() {
        let mut body = json!({ "query": query, "chatIds": batch.ids });
        if let Some(cursor) = &batch.cursor {
            body["channelCursor"] = json!(cursor);
        }
        let reply = http
            .post(format!("{}/api/session-search", base.trim_end_matches('/')))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        if !reply.status().is_success() {
            return Err(anyhow!(trf!("gateway menjawab {}", "the gateway answered {}", reply.status())));
        }
        let reply: Value = reply.json().await?;
        if let Some(items) = reply.get("matches").and_then(Value::as_array) {
            found.extend(items.iter().filter_map(|m| serde_json::from_value(m.clone()).ok()));
        }
        for next in follow_up(&batch, &reply).into_iter().rev() {
            queue.push_front(next);
        }
        if found.len() >= LIMIT || started.elapsed() > Duration::from_secs(8) {
            break;
        }
    }
    found.sort_by_key(|f| ids.iter().position(|id| *id == f.chat_id));
    found.truncate(LIMIT);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch() -> Batch {
        Batch { ids: ["channel.a", "channel.b", "channel.c"].map(String::from).to_vec(), cursor: None }
    }

    #[test]
    fn channels_continue_where_the_gateway_stopped() {
        let next = follow_up(&batch(), &json!({"nextChannel": "channel.b"}));
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].ids, ["channel.b", "channel.c"]);

        let next = follow_up(&batch(), &json!({"nextChannel": "channel.a", "channelCursor": "x"}));
        assert_eq!(next[0].cursor.as_deref(), Some("x"));
        assert_eq!(next[1].ids, ["channel.b", "channel.c"]);
    }

    #[test]
    fn a_stuck_reply_ends_the_search() {
        assert!(follow_up(&batch(), &json!({})).is_empty());
        assert!(follow_up(&batch(), &json!({"nextChannel": "channel.a"})).is_empty());
        let same = Batch { cursor: Some("x".into()), ..batch() };
        assert!(follow_up(&same, &json!({"nextChannel": "channel.a", "channelCursor": "x"})).is_empty());
    }
}
