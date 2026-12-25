//! Wire types for the nanobot gateway WebSocket protocol.
//!
//! Outbound frames are internally tagged with `type`, inbound frames with `event`.
//! Inbound parsing is deliberately forgiving: unknown events and missing optional
//! fields must never take the client down.

use serde::{Deserialize, Serialize};

/// `GET /webui/bootstrap` response. Only the fields this client needs are typed;
/// the gateway sends more and serde ignores the rest.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)] // full wire shape; this milestone only dials with ws_url + token
pub struct BootstrapResponse {
    #[serde(default)]
    pub ws_url: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub api_token: Option<String>,
    #[serde(default)]
    pub model_name: Option<String>,
}

/// Client -> gateway envelopes.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(dead_code)] // Attach/NewChat land in milestone 2
pub enum OutboundEvent {
    Attach { chat_id: String },
    NewChat {
        /// Omitted when the chat should open on the gateway's default project.
        #[serde(skip_serializing_if = "Option::is_none")]
        workspace_scope: Option<WorkspaceScope>,
    },
    /// Milik koneksi ini saja; tidak pernah masuk riwayat.
    NewTemporaryChat,
    DiscardTemporaryChat { chat_id: String },
    Message {
        chat_id: String,
        content: String,
        turn_id: String,
        webui: bool,
    },
}

impl OutboundEvent {
    /// A chat on the gateway's default project.
    pub fn new_chat() -> Self {
        OutboundEvent::NewChat {
            workspace_scope: None,
        }
    }

    /// Cancel the running turn.
    ///
    /// The gateway has no cancel frame: `/stop` is a builtin command, so it
    /// travels as an ordinary `message` with a turn id of its own. The gateway
    /// cancels the chat's active tasks and answers `Stopped N task(s).`;
    /// `webui/transcript.py` drops the `/stop` echo, so it never shows up in the
    /// stored history.
    pub fn stop(chat_id: &str, turn_id: &str) -> Self {
        OutboundEvent::Message {
            chat_id: chat_id.to_string(),
            content: "/stop".to_string(),
            turn_id: turn_id.to_string(),
            webui: true,
        }
    }

    /// A chat opened on `project_path`.
    ///
    /// This is the only way the client can move a conversation to another
    /// project: `set_workspace_scope` refuses a different `project_path` once a
    /// session has stored one (`project_locked`, 409), so the switch has to
    /// start a new chat. `access_mode` is `restricted` or `full`.
    pub fn new_chat_in(project_path: &str, access_mode: &str) -> Self {
        OutboundEvent::NewChat {
            workspace_scope: Some(WorkspaceScope {
                project_path: project_path.to_string(),
                access_mode: access_mode.to_string(),
                project_name: String::new(),
            }),
        }
    }
}

/// The project and access mode a chat runs with.
///
/// Same shape in both directions. Inbound it carries `project_name` and the
/// sandbox readout; outbound only `project_path` and `access_mode` are read,
/// so `project_name` is skipped when empty.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceScope {
    #[serde(default)]
    pub project_path: String,
    #[serde(default)]
    pub access_mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_name: String,
}

impl WorkspaceScope {
    /// Folder name, for a UI that has no `project_name` to show.
    pub fn name(&self) -> String {
        if !self.project_name.is_empty() {
            return self.project_name.clone();
        }
        let trimmed = self.project_path.trim_end_matches(['\\', '/']);
        trimmed
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(trimmed)
            .to_string()
    }
}

/// Gateway -> client envelopes.
///
/// Every payload field is optional or defaulted so a single malformed frame
/// degrades to an empty value instead of a parse failure.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
#[allow(dead_code)] // chat_id is carried for milestone 2 multi-chat routing
pub enum InboundEvent {
    Ready {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        client_id: Option<String>,
        /// Izin mengunggah lampiran, berlaku selama soket ini hidup.
        #[serde(default)]
        upload: Option<Upload>,
    },
    Attached {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        temporary: bool,
        #[serde(default)]
        recovery_state: Option<Recovery>,
    },
    GoalState {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        goal_state: Goal,
    },
    /// Giliran yang terputus, misalnya karena gateway dimulai ulang.
    RecoveryState {
        #[serde(default)]
        chat_id: String,
        #[serde(flatten)]
        state: Recovery,
    },
    UserMessage {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        media_urls: Vec<Media>,
        /// Identitas pesan di gateway, dipakai untuk mengeditnya.
        #[serde(default)]
        input_id: Option<String>,
        #[serde(default)]
        turn_id: Option<String>,
        #[serde(default)]
        projection_id: Option<String>,
    },
    /// Riwayat ditulis ulang, misalnya karena sebuah pesan diedit.
    HistoryInvalidated {
        #[serde(default)]
        chat_id: String,
    },
    Delta {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        text: String,
    },
    /// Penalaran model; di riwayat hanya `reasoning_end` dengan teks utuh.
    ReasoningDelta {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        text: String,
    },
    ReasoningEnd {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        text: Option<String>,
    },
    StreamEnd {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        text: Option<String>,
    },
    /// A finished assistant message. `kind` decides what it is: absent means a
    /// real reply, `reasoning`/`tool_hint`/`progress` are process noise that
    /// must never reach the transcript as an answer.
    Message {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        kind: Option<String>,
        /// Structured tool calls. A `tool_hint`/`progress` frame carries an empty
        /// `text` and puts everything here, so this is the only way to see what
        /// the agent actually ran.
        #[serde(default)]
        tool_events: Vec<ToolEvent>,
        /// Berkas yang dikirim agent.
        #[serde(default)]
        media_urls: Vec<Media>,
        /// Balasan perintah seperti `/status`: tidak memulai atau mengakhiri
        /// giliran, jadi tidak pernah disusul `turn_end`.
        #[serde(default)]
        side_channel: bool,
        /// `text` berarti isinya bukan markdown.
        #[serde(default)]
        render_as: Option<String>,
    },
    /// A file the agent wrote, with a unified diff once the write finished.
    FileEdit {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        edits: Vec<FileEditEntry>,
    },
    /// The gateway took the turn. This is the only source of "working".
    MessageAccepted {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        turn_id: String,
    },
    /// The only source of "done". `outcome` is `completed`, `failed`,
    /// `cancelled` or `interrupted`.
    TurnEnd {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        turn_id: Option<String>,
        #[serde(default)]
        outcome: Option<String>,
        #[serde(default)]
        failure_message: Option<String>,
        /// Token totals for the whole turn, summed over every model round.
        #[serde(default)]
        usage: Option<Usage>,
        #[serde(default)]
        latency_ms: Option<i64>,
        #[serde(default)]
        context_window_tokens: Option<i64>,
        #[serde(default)]
        goal_state: Option<Goal>,
    },
    TranscriptionResult {
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        text: String,
    },
    TranscriptionError {
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        detail: String,
    },
    Error {
        #[serde(default)]
        detail: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    },
    /// `{"event":"subagent_task","chat_id":"...","task":{...}}`.
    /// The gateway re-sends the whole task on every phase change, so the last
    /// frame for a `task_id` is the authoritative one.
    SubagentTask {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        task: SubagentTask,
    },
    /// The gateway accepted a metadata change for a chat. Present here because
    /// it is the only confirmation a workspace switch ever gets: the
    /// `set_workspace_scope` frame carries no `request_id`, so the reply is this
    /// event, and a rejection arrives as `error` with `reason`.
    ///
    /// `workspace_scope` is absent on the metadata-only broadcasts.
    SessionUpdated {
        #[serde(default)]
        chat_id: String,
        /// `thread` means the stored conversation changed without live events.
        #[serde(default)]
        scope: Option<String>,
        #[serde(default)]
        workspace_scope: Option<WorkspaceScope>,
    },
    /// Panggilan model gagal dan akan dicoba lagi. `state`: waiting, recovered,
    /// cleared, atau exhausted.
    RetryStatus {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        state: String,
        #[serde(default)]
        attempt: i64,
        #[serde(default)]
        max_attempts: Option<i64>,
        #[serde(default)]
        error_kind: String,
        #[serde(default)]
        retry_after_s: Option<f64>,
    },
    /// Giliran mulai (`running`) atau selesai (`idle`); hanya untuk topik yang
    /// pernah dibuka di koneksi ini.
    GoalStatus {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        status: String,
    },
    TurnModelUpdated {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        model_name: String,
        #[serde(default)]
        fallback: bool,
        #[serde(default)]
        reauth_provider: Option<String>,
    },
    /// Percakapan lama diringkas. `phase`: started, succeeded, failed, cancelled.
    ContextCompaction {
        #[serde(default)]
        chat_id: String,
        #[serde(default)]
        compaction_id: String,
        #[serde(default)]
        phase: String,
    },
    /// Any event this client does not model yet (`model_request`,
    /// `runtime_model_updated`, `pairing_changed`, ...).
    #[serde(other)]
    Unknown,
}

/// A file attached to a message. `url` is empty when the file is gone.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Media {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
}

/// Tujuan jangka panjang yang sedang dikejar agent di topik ini.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Goal {
    #[serde(default)]
    pub active: bool,
    /// `active` atau `blocked`.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub ui_summary: String,
    #[serde(default)]
    pub objective: String,
    #[serde(default)]
    pub recap: String,
}

impl Goal {
    /// Yang tertahan menunggu pengguna, jadi tetap perlu terlihat.
    pub fn shown(&self) -> bool {
        self.active || self.status == "blocked"
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Recovery {
    /// `resuming`, `awaiting_user`, `recovered`, atau `failed`.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub recovery_id: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub can_continue: Option<bool>,
    #[serde(default)]
    pub failure_detail: Option<String>,
    #[serde(default)]
    pub reply_preserved: bool,
}

/// Berkas yang isinya, atau hanya tautannya, ada di konteks model.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct ContextFile {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    /// `loaded` atau `discovered`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub tokens: i64,
}

#[derive(Clone, Default, Deserialize)]
pub struct Upload {
    #[serde(default)]
    pub token: String,
}

/// The token must not end up in a log line.
impl std::fmt::Debug for Upload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Upload(..)")
    }
}

/// One tool call as the gateway reports it.
///
/// The same `call_id` arrives twice: `phase: "start"` with no result, then
/// `phase: "end"` (or `"error"`) with the observation. `arguments` is kept as
/// raw JSON because every tool has its own shape.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)] // `version`/`embeds` are carried but not rendered
pub struct ToolEvent {
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub call_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub working_directory: Option<String>,
}

/// One file the agent touched. `diff` only exists on the `end` phase, and only
/// when both snapshots were text.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)] // `absolute_path`/`approximate` are carried for a later jump-to-file
pub struct FileEditEntry {
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub call_id: String,
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub absolute_path: Option<String>,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub added: i64,
    #[serde(default)]
    pub deleted: i64,
    #[serde(default)]
    pub approximate: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub diff: Option<FileDiff>,
}

/// A unified diff, already clipped by the gateway.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)] // `format`/`context` are carried; only the text is rendered
pub struct FileDiff {
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub context: i64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub text: String,
}

/// Token totals for one turn. Every field defaults: a provider that reports
/// nothing must still parse.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)] // the full shape is kept; the status line uses four of them
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: i64,
    #[serde(default)]
    pub completion_tokens: i64,
    #[serde(default)]
    pub total_tokens: i64,
    #[serde(default)]
    pub cached_tokens: i64,
    #[serde(default)]
    pub context_tokens: i64,
    #[serde(default)]
    pub generation_ms: i64,
    #[serde(default)]
    pub ttft_ms: i64,
    #[serde(default)]
    pub request_count: i64,
    #[serde(default)]
    pub timed_requests: i64,
}

/// One subagent thread as the gateway reports it.
///
/// Every field defaults: a frame that omits `result` or `error` must still
/// parse, and an empty `state` is treated as "not interesting" downstream.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)] // `phase`/`iteration`/`partial` are carried for the detail view
pub struct SubagentTask {
    /// Counts up with every change; an older frame must not win.
    #[serde(default)]
    pub revision: i64,
    /// Seconds since the epoch.
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub tool_events: Vec<serde_json::Value>,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub task_description: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub elapsed_seconds: f64,
    #[serde(default)]
    pub iteration: i64,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub stop_reason: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Parse one text frame. Errors are reported to the caller, never panicked on.
pub fn parse_inbound(raw: &str) -> Result<InboundEvent, serde_json::Error> {
    serde_json::from_str(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbound_shapes() {
        let attach = serde_json::to_string(&OutboundEvent::Attach { chat_id: "c1".into() }).unwrap();
        assert_eq!(attach, r#"{"type":"attach","chat_id":"c1"}"#);

        let new_chat = serde_json::to_string(&OutboundEvent::new_chat()).unwrap();
        assert_eq!(new_chat, r#"{"type":"new_chat"}"#);

        // A project is only sent when the user picked one.
        let scoped =
            serde_json::to_string(&OutboundEvent::new_chat_in(r"C:\Users\Budi", "full")).unwrap();
        assert_eq!(
            scoped,
            r#"{"type":"new_chat","workspace_scope":{"project_path":"C:\\Users\\Budi","access_mode":"full"}}"#
        );

        let msg = serde_json::to_string(&OutboundEvent::Message {
            chat_id: "c1".into(),
            content: "hi".into(),
            turn_id: "t1".into(),
            webui: true,
        })
        .unwrap();
        assert!(msg.contains(r#""type":"message""#));
        assert!(msg.contains(r#""webui":true"#));
    }

    #[test]
    fn temporary_goal_and_recovery_frames_parse() {
        assert_eq!(serde_json::to_string(&OutboundEvent::NewTemporaryChat).unwrap(), r#"{"type":"new_temporary_chat"}"#);
        let attached = parse_inbound(
            r#"{"event":"attached","chat_id":"c","recovery_state":{"status":"awaiting_user","recovery_id":"r","attempts":1}}"#,
        );
        let Ok(InboundEvent::Attached { temporary: false, recovery_state: Some(state), .. }) = attached else { panic!() };
        assert_eq!((state.status.as_str(), state.can_continue), ("awaiting_user", None));
        let state = parse_inbound(r#"{"event":"recovery_state","chat_id":"c","status":"failed","recovery_id":"r","can_continue":false}"#);
        assert!(matches!(state, Ok(InboundEvent::RecoveryState { state, .. }) if state.can_continue == Some(false)));
        let goal = parse_inbound(r#"{"event":"goal_state","chat_id":"c","goal_state":{"active":true,"status":"blocked","objective":"x"}}"#);
        assert!(matches!(goal, Ok(InboundEvent::GoalState { goal_state, .. }) if goal_state.active && goal_state.objective == "x"));
        assert!(matches!(parse_inbound(r#"{"event":"goal_state","chat_id":"c","goal_state":{"active":false}}"#),
            Ok(InboundEvent::GoalState { goal_state, .. }) if !goal_state.active));
    }

    #[test]
    fn stop_is_a_plain_message_with_the_builtin_command() {
        let frame = serde_json::to_value(OutboundEvent::stop("c1", "t9")).unwrap();
        assert_eq!(frame["type"], "message");
        assert_eq!(frame["content"], "/stop");
        assert_eq!(frame["turn_id"], "t9");
        assert_eq!(frame["webui"], true);
    }

    #[test]
    fn session_updated_carries_the_scope_it_landed_on() {
        let event = parse_inbound(
            r#"{"event":"session_updated","chat_id":"c1","scope":"metadata","workspace_scope":{"project_path":"C:\\Users\\Budi","access_mode":"restricted","project_name":"Budi","restrict_to_workspace":true}}"#,
        )
        .unwrap();
        match event {
            InboundEvent::SessionUpdated {
                chat_id,
                workspace_scope: Some(scope), .. } => {
                assert_eq!(chat_id, "c1");
                assert_eq!(scope.project_path, r"C:\Users\Budi");
                assert_eq!(scope.access_mode, "restricted");
                assert_eq!(scope.name(), "Budi");
            }
            other => panic!("unexpected: {other:?}"),
        }

        // The metadata-only broadcast must not look like a scope change.
        assert!(matches!(
            parse_inbound(r#"{"event":"session_updated","chat_id":"c1","scope":"metadata"}"#)
                .unwrap(),
            InboundEvent::SessionUpdated {
                workspace_scope: None,
                ..
            }
        ));
    }

    #[test]
    fn scope_name_falls_back_to_the_folder() {
        let scope = WorkspaceScope {
            project_path: r"C:\Users\Budi\.nanobot\workspace\".to_string(),
            ..Default::default()
        };
        assert_eq!(scope.name(), "workspace");
    }

    #[test]
    fn inbound_tolerates_unknown_and_partial() {
        assert!(matches!(
            parse_inbound(r#"{"event":"model_request","text":"x"}"#).unwrap(),
            InboundEvent::Unknown
        ));
        assert!(matches!(
            parse_inbound(r#"{"event":"delta","chat_id":"c1"}"#).unwrap(),
            InboundEvent::Delta { .. }
        ));
        assert!(matches!(
            parse_inbound(r#"{"event":"stream_end","chat_id":"c1"}"#).unwrap(),
            InboundEvent::StreamEnd { text: None, .. }
        ));
        assert!(matches!(
            parse_inbound(r#"{"event":"error"}"#).unwrap(),
            InboundEvent::Error { .. }
        ));
    }

    #[test]
    fn subagent_task_parses_and_tolerates_missing_fields() {
        let full = parse_inbound(
            r#"{"event":"subagent_task","chat_id":"c1","task":{"task_id":"t1","label":"riset","task_description":"cari","state":"done","phase":"final","elapsed_seconds":12.5,"iteration":3,"result":"ok","partial":false,"stop_reason":"end_turn","error":null}}"#,
        )
        .unwrap();
        match full {
            InboundEvent::SubagentTask { chat_id, task } => {
                assert_eq!(chat_id, "c1");
                assert_eq!(task.task_id, "t1");
                assert_eq!(task.state, "done");
                assert_eq!(task.iteration, 3);
                assert_eq!(task.result.as_deref(), Some("ok"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Only `task_id` present: everything else falls back to a default.
        let sparse = parse_inbound(
            r#"{"event":"subagent_task","task":{"task_id":"t2"}}"#,
        )
        .unwrap();
        match sparse {
            InboundEvent::SubagentTask { task, .. } => {
                assert_eq!(task.task_id, "t2");
                assert!(task.state.is_empty());
                assert_eq!(task.elapsed_seconds, 0.0);
                assert!(task.error.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }

        // No `task` object at all still parses.
        assert!(matches!(
            parse_inbound(r#"{"event":"subagent_task"}"#).unwrap(),
            InboundEvent::SubagentTask { .. }
        ));
    }

    #[test]
    fn message_kind_is_carried() {
        match parse_inbound(r#"{"event":"message","chat_id":"c1","text":"mikir","kind":"reasoning"}"#)
            .unwrap()
        {
            InboundEvent::Message { text, kind, .. } => {
                assert_eq!(text, "mikir");
                assert_eq!(kind.as_deref(), Some("reasoning"));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn message_without_kind_is_a_reply() {
        match parse_inbound(r#"{"event":"message","chat_id":"c1","text":"jawaban"}"#).unwrap() {
            InboundEvent::Message { text, kind, .. } => {
                assert_eq!(text, "jawaban");
                assert!(kind.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn message_accepted_parses() {
        match parse_inbound(r#"{"event":"message_accepted","chat_id":"c1","turn_id":"t1"}"#)
            .unwrap()
        {
            InboundEvent::MessageAccepted { chat_id, turn_id } => {
                assert_eq!(chat_id, "c1");
                assert_eq!(turn_id, "t1");
            }
            other => panic!("unexpected: {other:?}"),
        }
        // Missing fields must not fail the frame.
        assert!(matches!(
            parse_inbound(r#"{"event":"message_accepted"}"#).unwrap(),
            InboundEvent::MessageAccepted { .. }
        ));
    }

    #[test]
    fn turn_end_carries_outcome_and_failure() {
        match parse_inbound(
            r#"{"event":"turn_end","chat_id":"c1","turn_id":"t1","outcome":"failed","failure_message":"model mati"}"#,
        )
        .unwrap()
        {
            InboundEvent::TurnEnd {
                outcome,
                failure_message,
                ..
            } => {
                assert_eq!(outcome.as_deref(), Some("failed"));
                assert_eq!(failure_message.as_deref(), Some("model mati"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // A bare turn_end still parses, with no outcome to interpret.
        match parse_inbound(r#"{"event":"turn_end","chat_id":"c1"}"#).unwrap() {
            InboundEvent::TurnEnd { outcome, failure_message, .. } => {
                assert!(outcome.is_none());
                assert!(failure_message.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    /// Copied from `evidence/v14_frames.log`, a real `write_file` turn.
    const LIVE_TOOL_HINT: &str = r#"{"event":"message","chat_id":"c1","text":"","turn_id":"t1","tool_events":[{"version":1,"phase":"start","call_id":"call_df06","name":"write_file","arguments":{"path":"C:\\w\\catatan.md","content":"satu\ndua\ntiga\n"},"result":null,"error":null,"files":[],"embeds":[],"working_directory":"C:\\w"}],"kind":"tool_hint","turn_phase":"activity","turn_seq":20}"#;

    #[test]
    fn tool_hint_carries_structured_events() {
        match parse_inbound(LIVE_TOOL_HINT).unwrap() {
            InboundEvent::Message { text, kind, tool_events, .. } => {
                // The text is empty on a real frame: the payload is the events.
                assert!(text.is_empty());
                assert_eq!(kind.as_deref(), Some("tool_hint"));
                assert_eq!(tool_events.len(), 1);
                let event = &tool_events[0];
                assert_eq!(event.phase, "start");
                assert_eq!(event.name, "write_file");
                assert_eq!(event.call_id, "call_df06");
                assert_eq!(event.arguments["path"], "C:\\w\\catatan.md");
                assert!(event.result.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    /// Copied from the same log: the `end` phase of that write.
    const LIVE_FILE_EDIT: &str = r#"{"event":"file_edit","chat_id":"c1","edits":[{"version":1,"call_id":"call_df06","tool":"write_file","path":"catatan.md","absolute_path":"C:/w/catatan.md","phase":"end","added":3,"deleted":0,"approximate":false,"status":"done","operation":"create","diff":{"format":"unified","context":3,"truncated":false,"text":"--- catatan.md\n+++ catatan.md\n@@ -0,0 +1,3 @@\n+satu\n+dua\n+tiga"}}],"turn_id":"t1","turn_phase":"activity","turn_seq":22}"#;

    #[test]
    fn file_edit_carries_a_unified_diff() {
        match parse_inbound(LIVE_FILE_EDIT).unwrap() {
            InboundEvent::FileEdit { edits, .. } => {
                assert_eq!(edits.len(), 1);
                let edit = &edits[0];
                assert_eq!(edit.path, "catatan.md");
                assert_eq!(edit.phase, "end");
                assert_eq!((edit.added, edit.deleted), (3, 0));
                assert_eq!(edit.operation.as_deref(), Some("create"));
                let diff = edit.diff.as_ref().expect("diff on the end phase");
                assert_eq!(diff.format, "unified");
                assert!(!diff.truncated);
                assert!(diff.text.contains("@@ -0,0 +1,3 @@"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // The `start` phase has no diff at all.
        let start = r#"{"event":"file_edit","chat_id":"c1","edits":[{"call_id":"c","path":"a.md","phase":"start","status":"editing"}]}"#;
        match parse_inbound(start).unwrap() {
            InboundEvent::FileEdit { edits, .. } => {
                assert!(edits[0].diff.is_none());
                assert_eq!(edits[0].added, 0);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn turn_end_carries_usage_and_latency() {
        let raw = r#"{"event":"turn_end","chat_id":"c1","turn_id":"t1","usage":{"prompt_tokens":46207,"completion_tokens":306,"total_tokens":46513,"cached_tokens":15360,"context_tokens":15552,"generation_ms":997,"ttft_ms":1896,"request_count":3,"timed_requests":2},"context_window_tokens":131072,"latency_ms":5044}"#;
        match parse_inbound(raw).unwrap() {
            InboundEvent::TurnEnd { usage, latency_ms, context_window_tokens, .. } => {
                let usage = usage.expect("usage on a real turn_end");
                assert_eq!(usage.total_tokens, 46513);
                assert_eq!(usage.prompt_tokens, 46207);
                assert_eq!(usage.request_count, 3);
                assert_eq!(latency_ms, Some(5044));
                assert_eq!(context_window_tokens, Some(131072));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
