//! Apa yang sedang terjadi pada model saat layar tampak diam.

use super::*;
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(super) struct Status {
    retry: Option<Retry>,
    /// Peringkasan konteks yang belum selesai.
    compacting: Option<String>,
    compact_failed: bool,
    /// Model cadangan yang menjawab, dan penyedia yang perlu dimasuki ulang.
    fallback: Option<(String, Option<String>)>,
}

#[derive(Debug)]
struct Retry {
    attempt: i64,
    max: Option<i64>,
    kind: String,
    until: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Line {
    Busy(String),
    Note(String),
}

fn cause(kind: &str) -> &'static str {
    match kind {
        "timeout" => tr!("Model terlalu lama menjawab", "The model took too long to answer"),
        "connection" => tr!("Sambungan ke model terputus", "The connection to the model dropped"),
        "rate_limit" => tr!("Batas permintaan ke model tercapai", "The model's rate limit was reached"),
        "server_error" => tr!("Server model sedang bermasalah", "The model's server is having problems"),
        _ => tr!("Model gagal menjawab", "The model failed to answer"),
    }
}

impl Status {
    pub fn apply(&mut self, event: &InboundEvent, now: Instant) {
        match event {
            InboundEvent::RetryStatus { state, attempt, max_attempts, error_kind, retry_after_s, .. } => {
                self.retry = (state == "waiting").then(|| Retry {
                    attempt: *attempt,
                    max: *max_attempts,
                    kind: error_kind.clone(),
                    until: retry_after_s.and_then(|s| Duration::try_from_secs_f64(s).ok()).and_then(|d| now.checked_add(d)),
                });
            }
            InboundEvent::TurnModelUpdated { model_name, fallback, reauth_provider, .. } => {
                self.fallback = fallback.then(|| (model_name.clone(), reauth_provider.clone()));
            }
            InboundEvent::ContextCompaction { compaction_id, phase, .. } => {
                if phase == "started" {
                    self.compacting = Some(compaction_id.clone());
                    self.compact_failed = false;
                } else if self.compacting.as_ref().is_none_or(|id| id == compaction_id) {
                    self.compacting = None;
                    self.compact_failed = phase == "failed";
                }
            }
            InboundEvent::MessageAccepted { .. } => *self = Self::default(),
            // Model sudah menjawab lagi.
            InboundEvent::Delta { .. } | InboundEvent::ReasoningDelta { .. } => self.retry = None,
            InboundEvent::TurnEnd { .. } => {
                self.retry = None;
                self.compacting = None;
            }
            _ => {}
        }
    }

    /// Hitung mundurnya perlu digambar ulang tiap detik.
    pub fn counting(&self) -> bool {
        self.retry.is_some()
    }

    pub fn line(&self, now: Instant) -> Option<Line> {
        if let Some(retry) = &self.retry {
            let cause = cause(&retry.kind);
            let secs = retry.until.map_or(0, |at| at.saturating_duration_since(now).as_secs_f64().ceil() as u64);
            let count = match retry.max {
                Some(max) if max > 0 => trf!(" (percobaan {} dari {max})", " (attempt {} of {max})", retry.attempt),
                _ if retry.attempt > 1 => trf!(" (percobaan {})", " (attempt {})", retry.attempt),
                _ => String::new(),
            };
            return Some(Line::Busy(if secs == 0 {
                trf!("{cause}. Mencoba lagi{count}", "{cause}. Retrying{count}")
            } else {
                trf!("{cause}. Mencoba lagi dalam {secs} dtk{count}", "{cause}. Retrying in {secs} s{count}")
            }));
        }
        if self.compacting.is_some() {
            return Some(Line::Busy(tr!("Meringkas percakapan supaya muat di konteks model", "Summarizing the conversation to fit the model's context").into()));
        }
        if let Some((model, reauth)) = &self.fallback {
            let mut text = trf!("Dijawab model cadangan: {model}.", "Answered by a fallback model: {model}.");
            if let Some(provider) = reauth.as_deref().filter(|p| !p.is_empty()) {
                text.push_str(&trf!(" Masuk ulang ke {provider} di Settings pada WebUI.", " Sign in to {provider} again in the WebUI Settings."));
            }
            return Some(Line::Note(text));
        }
        self.compact_failed.then(|| Line::Note(tr!("Percakapan gagal diringkas.", "The conversation could not be summarized.").into()))
    }
}

impl Shell {
    pub(super) fn render_status(&self, waiting: bool, cx: &Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        if self.loading || self.on_page() {
            return None;
        }
        let line = match self.status.line(Instant::now()) {
            Some(Line::Note(_)) | None if waiting => Line::Busy(tr!("Memikirkan jawaban", "Thinking about the answer").into()),
            line => line?,
        };
        let (icon, text) = match line {
            Line::Busy(text) => (Spinner::new().small().color(theme.primary).into_any_element(), text),
            Line::Note(text) => (Icon::from(IconName::Info).size_4().into_any_element(), text),
        };
        Some(div().w_full().flex().justify_center().pb_2().child(
            div().w_full().max_w(look::COLUMN).px_6().flex().items_center().gap_2()
                .text_color(theme.muted_foreground)
                .child(div().flex_none().child(icon))
                .child(div().min_w_0().child(text)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Line, Status};
    use crate::protocol::parse_inbound;

    fn feed(status: &mut Status, now: Instant, raw: &str) {
        status.apply(&parse_inbound(raw).unwrap(), now);
    }

    #[test]
    fn retry_counts_down_and_clears_once_the_model_answers() {
        let (mut s, now) = (Status::default(), Instant::now());
        feed(&mut s, now, r#"{"event":"retry_status","chat_id":"c","state":"waiting","attempt":2,"max_attempts":4,"error_kind":"rate_limit","retry_after_s":4.2}"#);
        assert_eq!(s.line(now), Some(Line::Busy("Batas permintaan ke model tercapai. Mencoba lagi dalam 5 dtk (percobaan 2 dari 4)".into())));
        assert_eq!(s.line(now + Duration::from_secs(9)), Some(Line::Busy("Batas permintaan ke model tercapai. Mencoba lagi (percobaan 2 dari 4)".into())));
        feed(&mut s, now, r#"{"event":"retry_status","chat_id":"c","state":"recovered","attempt":2,"error_kind":"unknown"}"#);
        assert_eq!(s.line(now), None);
    }

    #[test]
    fn a_broken_delay_is_ignored() {
        let (mut s, now) = (Status::default(), Instant::now());
        feed(&mut s, now, r#"{"event":"retry_status","chat_id":"c","state":"waiting","attempt":1,"error_kind":"x","retry_after_s":-3}"#);
        assert_eq!(s.line(now), Some(Line::Busy("Model gagal menjawab. Mencoba lagi".into())));
    }

    #[test]
    fn fallback_stays_until_the_next_message() {
        let (mut s, now) = (Status::default(), Instant::now());
        feed(&mut s, now, r#"{"event":"turn_model_updated","chat_id":"c","model_name":"cadangan-1","fallback":true}"#);
        feed(&mut s, now, r#"{"event":"turn_end","chat_id":"c"}"#);
        assert_eq!(s.line(now), Some(Line::Note("Dijawab model cadangan: cadangan-1.".into())));
        feed(&mut s, now, r#"{"event":"message_accepted","chat_id":"c","turn_id":"t"}"#);
        assert_eq!(s.line(now), None);
    }

    #[test]
    fn compaction_is_shown_only_while_it_runs() {
        let (mut s, now) = (Status::default(), Instant::now());
        feed(&mut s, now, r#"{"event":"context_compaction","chat_id":"c","compaction_id":"a","phase":"started"}"#);
        assert!(matches!(s.line(now), Some(Line::Busy(_))));
        feed(&mut s, now, r#"{"event":"context_compaction","chat_id":"c","compaction_id":"a","phase":"succeeded"}"#);
        assert_eq!(s.line(now), None);
    }
}
