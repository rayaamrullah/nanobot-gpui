//! Memindahkan jadwal ke percakapan lain.

use serde_json::Value;

use super::*;

pub(super) struct MoveJob {
    pub id: String,
    pub name: SharedString,
    pub message: String,
    pub page: Option<Result<Places, String>>,
    pub picked: Option<String>,
    pub saving: bool,
    query: Entity<InputState>,
    pub error: Option<String>,
}

/// Tujuan yang ditawarkan gateway; `revision` menolak perubahan yang basi.
#[derive(Debug, PartialEq)]
pub(super) struct Places {
    revision: String,
    current: Option<String>,
    chats: Vec<Place>,
}

#[derive(Debug, PartialEq)]
struct Place {
    id: String,
    title: String,
    channel: String,
    available: bool,
}

fn places(value: &Value) -> Places {
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let rows = value.get("chats").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    Places {
        revision: text(value, "revision"),
        current: value.pointer("/current/id").and_then(Value::as_str).map(str::to_string),
        chats: rows
            .iter()
            .map(|c| Place {
                id: text(c, "id"),
                title: text(c, "title"),
                channel: text(c, "channel"),
                available: c.get("unavailable").and_then(Value::as_bool) != Some(true),
            })
            .filter(|c| !c.id.is_empty())
            .collect(),
    }
}

impl MoveJob {
    pub fn ready(&self) -> bool {
        self.picked.is_some() && !self.saving
    }
}

impl Shell {
    pub(super) fn ask_move_job(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.jobs.iter().find(|j| j.id == id) else { return };
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Cari percakapan", "Search conversations")));
        query.update(cx, |s, cx| s.focus(window, cx));
        self._dialog_sub = Some(cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.confirm_dialog(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        }));
        self.dialog = Some(Dialog::MoveJob(MoveJob {
            id: job.id.clone(),
            name: one_line(&job.name),
            message: job.payload.message.clone().unwrap_or_default(),
            page: None,
            picked: None,
            saving: false,
            error: None,
            query,
        }));
        self.cmd(Cmd::JobPlaces(id.to_string()));
        cx.notify();
    }

    pub(super) fn on_job_places(&mut self, id: &str, result: Result<Value, String>) {
        if let Some(Dialog::MoveJob(form)) = self.dialog.as_mut().filter(|d| matches!(d, Dialog::MoveJob(f) if f.id == id)) {
            // ID tujuan dibuat gateway khusus daftar ini, jadi judulnya yang dicocokkan.
            let order = |title: &str| self.sessions.iter().position(|s| s.title == title).unwrap_or(usize::MAX);
            form.page = Some(result.map(|v| {
                let mut page = places(&v);
                // Tempat sekarang di atas, lalu yang terakhir dipakai.
                page.chats.sort_by_key(|c| (Some(&c.id) != page.current.as_ref(), order(&c.title)));
                page
            }));
        }
    }

    pub(super) fn move_job(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::MoveJob(form)) = &mut self.dialog else { return };
        let (Some(target), Some(Ok(page)), false) = (&form.picked, &form.page, form.saving) else { return };
        let values = serde_json::json!({ "target_id": target, "revision": page.revision, "message": form.message });
        let id = form.id.clone();
        form.saving = true;
        form.error = None;
        self.cmd(Cmd::MoveJob { id, values });
        cx.notify();
    }

    pub(super) fn render_move_job(&self, form: &MoveJob, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = |text: String| div().pt_3().text_color(theme.muted_foreground).child(text);
        let head = div()
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Pindahkan jadwal", "Move schedule")))
            .child(div().mt_2().line_height(relative(1.5)).text_color(theme.muted_foreground).child(trf!(
                "\"{}\" akan berjalan dan menjawab di percakapan yang kamu pilih. Yang tampil hanya percakapan dengan proyek dan akses yang sama.",
                "\"{}\" will run and reply in the conversation you choose. Only conversations with the same project and access are listed.",
                form.name
            )));
        let page = match &form.page {
            None => return head.child(muted(tr!("Memuat percakapan", "Loading conversations").into())),
            Some(Err(err)) => return head.child(div().pt_3().text_color(theme.danger).child(err.clone())),
            Some(Ok(page)) => page,
        };
        let query = form.query.read(cx).value().trim().to_lowercase();
        let shown: Vec<&Place> = page.chats.iter().filter(|c| c.title.to_lowercase().contains(&query) || c.channel.contains(&query)).collect();
        let missing = shown.is_empty() && !page.chats.is_empty();
        let others = page.chats.iter().filter(|c| Some(&c.id) != page.current.as_ref()).count();
        head.when(others == 0, |d| d.child(muted(tr!("Tidak ada percakapan lain yang cocok.", "No other conversation fits.").into())))
            .when(others > 5, |d| d.child(div().mt_3().child(Input::new(&form.query).aria_label(tr!("Cari percakapan", "Search conversations")))))
            .when(missing, |d| d.child(muted(tr!("Tidak ada percakapan yang cocok.", "No matching conversations.").into())))
            .child(div().id("places").mt_3().mx(px(-8.)).max_h(px(300.)).overflow_y_scroll().children(shown.into_iter().enumerate().map(|(i, chat)| {
                let here = Some(&chat.id) == page.current.as_ref();
                let on = form.picked.as_ref() == Some(&chat.id);
                let id = chat.id.clone();
                let note = if here {
                    tr!("Tempatnya sekarang", "Current place").to_string()
                } else if !chat.available {
                    tr!("Sedang tidak tersambung", "Not connected").to_string()
                } else if chat.channel != "websocket" {
                    chat.channel.clone()
                } else {
                    String::new()
                };
                list_row(("place", i), on, theme)
                    .child(div().flex_1().min_w_0().truncate().child(one_line(&chat.title)))
                    .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(note))
                    .when(on, |d| d.child(Icon::from(IconName::Check).size_4().text_color(theme.primary)))
                    .map(|d| {
                        if here || !chat.available {
                            return d.opacity(0.6).cursor_default();
                        }
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Dialog::MoveJob(form)) = &mut this.dialog {
                                form.picked = Some(id.clone());
                                form.error = None;
                            }
                            cx.notify();
                        }))
                    })
            })))
            .children(form.error.clone().map(|err| div().pt_3().text_color(theme.danger).child(err)))
    }
}

#[cfg(test)]
mod tests {
    use super::{places};

    #[test]
    fn places_keep_the_current_chat_apart() {
        let page = places(&serde_json::json!({"revision": "r1", "current": {"id": "a"}, "chats": [
            {"id": "a", "title": "Trade", "channel": "websocket"},
            {"id": "b", "title": "Budi", "channel": "signal", "unavailable": true},
            {"title": "rusak"}]}));
        assert_eq!((page.revision.as_str(), page.current.as_deref(), page.chats.len()), ("r1", Some("a"), 2));
        assert!(page.chats[0].available && !page.chats[1].available);
    }
}
