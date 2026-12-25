//! Obrolan sementara, goal, dan tugas yang terputus.

use super::*;
use crate::protocol::Recovery;

/// Obrolan sementara dimiliki koneksi ini dan tidak pernah tersimpan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Temporary {
    #[default]
    Off,
    /// Dipilih, tetapi pesan pertamanya belum dikirim.
    Draft,
    Live,
    /// Sambungannya putus, jadi gateway sudah membuangnya.
    Over,
}

/// Isi `message` dari galat yang ditulis sebagai dict Python atau JSON,
/// misalnya `Error: {'message': 'Rate limit reached', ...}`.
fn plain(detail: &str) -> &str {
    let inner = || {
        let rest = detail.split_once("'message':").or_else(|| detail.split_once("\"message\":"))?.1.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let text = rest[1..].split(quote).next()?.trim();
        (!text.is_empty() && !text.ends_with('\\')).then_some(text)
    };
    inner().unwrap_or(detail)
}

/// Apa yang perlu diketahui dan boleh dilakukan pengguna.
pub(super) fn recovery_note(state: &Recovery) -> Option<(String, bool)> {
    let resume = state.can_continue != Some(false);
    let text = match state.status.as_str() {
        "failed" => tr!("Tugas yang terputus gagal dilanjutkan.", "The interrupted task could not be resumed.").to_string(),
        "awaiting_user" if state.reason.as_deref() == Some("model_request_failed") => {
            let detail = state.failure_detail.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(plain);
            let mut text = detail.map_or_else(|| tr!("Model gagal menjawab.", "The model failed to answer.").to_string(), |d| trf!("Model gagal menjawab: {d}", "The model failed to answer: {d}"));
            if state.reply_preserved {
                text.push_str(tr!(" Jawaban yang sempat ditulis tetap tersimpan.", " What it had written so far is kept."));
            }
            text
        }
        "awaiting_user" => tr!("Tugas ini terputus sebelum selesai.", "This task was interrupted before it finished.").to_string(),
        _ => return None,
    };
    Some((text, resume))
}

impl Shell {
    pub(super) fn is_temporary(&self) -> bool {
        self.temporary != Temporary::Off
    }

    /// Dipanggil sebelum percakapan di layar diganti.
    pub(super) fn leave_chat(&mut self) {
        if let (Temporary::Live | Temporary::Over, Some(chat)) = (self.temporary, self.current.clone()) {
            self.queues.remove(&chat);
            self.awaiting.remove(&chat);
            if self.temporary == Temporary::Live {
                self.cmd(Cmd::Discard(chat));
            }
        }
        self.temporary = Temporary::Off;
        self.command = false;
        self.goal = None;
        self.goal_open = false;
        self.recovery = None;
        self.status = Default::default();
        self.aside = None;
    }

    pub(super) fn toggle_temporary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current.is_some() || self.opening {
            return;
        }
        self.temporary = if self.temporary == Temporary::Off { Temporary::Draft } else { Temporary::Off };
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Baris di daftar topik, satu-satunya jalan kembali dari halaman lain.
    pub(super) fn render_temporary_row(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let hover = theme.sidebar_accent.opacity(0.55);
        let on = !self.on_page();
        (self.temporary == Temporary::Live || self.temporary == Temporary::Over).then(|| {
            div()
                .id("temporary-row")
                .h(px(34.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(theme.radius)
                .cursor_pointer()
                .when(on, |d| d.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground))
                .when(!on, |d| d.hover(move |d| d.bg(hover)))
                .child(Icon::from(IconName::MessageCircleDashed).size_4().text_color(theme.muted_foreground))
                .child(div().truncate().child(tr!("Obrolan sementara", "Temporary chat")))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.jobs.open = false;
                    this.shelf_open = false;
                    this.library = None;
                    this.thread = None;
                    this.composer.update(cx, |s, cx| s.focus(window, cx));
                    cx.notify();
                }))
        })
    }

    pub(super) fn set_recovery(&mut self, state: Recovery) {
        if state.status == "resuming" {
            self.working = true;
        }
        self.recovery = (recovery_note(&state).is_some() || state.status == "resuming").then_some(state);
    }

    fn recover(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let (Some(chat_id), Some(state)) = (self.current.clone(), self.recovery.take()) else { return };
        self.error = None;
        self.cmd(Cmd::Recover { chat_id, id: state.recovery_id, action });
        cx.notify();
    }

    /// Hal yang menunggu keputusan atau perlu terus terlihat, di atas kotak pesan.
    pub(super) fn render_strips(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let strip = || div().mb_2().pl_3().pr_1p5().py_1p5().rounded(theme.radius).bg(theme.muted);
        let mut out = Vec::new();
        if let Some(goal) = &self.goal {
            let blocked = goal.status == "blocked";
            let title = if goal.ui_summary.trim().is_empty() { &goal.objective } else { &goal.ui_summary };
            let hover = theme.border.opacity(0.4);
            out.push(
                strip()
                    .child(
                        div()
                            .id("goal")
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(theme.radius)
                            .cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            .child(Icon::from(IconName::Goal).size_4().text_color(if blocked { theme.danger } else { theme.primary }))
                            .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(if blocked { tr!("Tujuan tertahan", "Goal blocked") } else { tr!("Tujuan", "Goal") }))
                            .child(div().flex_1().min_w_0().truncate().text_color(theme.muted_foreground).child(one_line(title)))
                            .child(
                                Icon::from(if self.goal_open { IconName::ChevronDown } else { IconName::ChevronRight })
                                    .size_4()
                                    .text_color(theme.muted_foreground),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.goal_open = !this.goal_open;
                                cx.notify();
                            })),
                    )
                    .when(self.goal_open, |d| {
                        d.child(
                            div()
                                .id("goal-text")
                                .pt_1p5()
                                .pl_6()
                                .pr_2()
                                .max_h(px(180.))
                                .overflow_y_scroll()
                                .line_height(relative(1.5))
                                .child(goal.objective.clone())
                                .when(!goal.recap.trim().is_empty(), |d| {
                                    d.child(div().pt_2().text_color(theme.muted_foreground).child(goal.recap.clone()))
                                }),
                        )
                    })
                    .into_any_element(),
            );
        }
        if let Some((text, resume)) = self.recovery.as_ref().and_then(recovery_note) {
            out.push(
                strip()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().line_clamp(4).child(text))
                    .when(resume, |d| {
                        d.child(
                            Button::new("recover")
                                .small()
                                .label(tr!("Lanjutkan", "Continue"))
                                .tooltip(tr!("Teruskan dari yang sudah tersimpan, tanpa mengirim ulang pesanmu", "Carry on from what was saved, without resending your message"))
                                .on_click(cx.listener(|this, _, _, cx| this.recover("continue", cx))),
                        )
                    })
                    .child(
                        Button::new("recover-dismiss")
                            .ghost()
                            .small()
                            .label(tr!("Abaikan", "Dismiss"))
                            .on_click(cx.listener(|this, _, _, cx| this.recover("dismiss", cx))),
                    )
                    .into_any_element(),
            );
        }
        if self.temporary == Temporary::Over {
            out.push(
                strip()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(tr!("Obrolan sementara ini berakhir karena sambungan ke gateway terputus. Isinya hilang begitu kamu pindah.", "This temporary chat ended because the gateway connection dropped. Its contents are gone once you leave.")))
                    .child(Button::new("temporary-new").small().label(tr!("Topik baru", "New topic")).on_click(cx.listener(
                        |this, _, window, cx| this.new_topic(&NewTopic, window, cx),
                    )))
                    .into_any_element(),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{plain, recovery_note};

    #[test]
    fn model_errors_show_only_their_message() {
        assert_eq!(plain("Error: {'message': 'Rate limit reached', 'type': 'x'}"), "Rate limit reached");
        assert_eq!(plain(r#"Error: {"error": {"message": "can't reach it"}}"#), "can't reach it");
        assert_eq!(plain("Error: {'message': None}"), "Error: {'message': None}");
        assert_eq!(plain("Connection dropped"), "Connection dropped");
    }
    use crate::protocol::Recovery;

    #[test]
    fn only_states_that_need_a_decision_are_shown() {
        let state = |status: &str| Recovery { status: status.into(), ..Default::default() };
        assert!(recovery_note(&state("recovered")).is_none());
        assert!(recovery_note(&state("resuming")).is_none());
        assert_eq!(recovery_note(&state("awaiting_user")), Some(("Tugas ini terputus sebelum selesai.".into(), true)));
        assert!(!recovery_note(&Recovery { can_continue: Some(false), ..state("failed") }).unwrap().1);
    }
}
