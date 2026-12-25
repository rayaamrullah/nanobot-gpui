//! Halaman Automations dan panel subagent.

use std::time::Instant;

use gpui_kit::component::switch::Switch;

use super::*;
use crate::jobs::{self, Group, Job, Run};
use crate::protocol::SubagentTask;

#[derive(Default)]
pub(super) struct JobsPage {
    pub open: bool,
    pub jobs: Vec<Job>,
    pub loaded: bool,
    /// Terisi kalau yang tampil kalender, bukan daftar.
    pub month: Option<calendar::Month>,
    /// Jadwal yang rinciannya terbuka.
    pub selected: Option<String>,
    /// Hasil satu jalan yang sedang dibaca.
    pub run: Option<(String, i64)>,
    pub result: Option<Result<Entity<TextViewState>, String>>,
}

#[derive(Default)]
pub(super) struct Tasks {
    pub open: bool,
    /// Tugas dan saat datanya diterima, untuk menghitung lama berjalan.
    pub list: Vec<(SubagentTask, Instant)>,
    pub selected: Option<String>,
    pub result: Option<Entity<TextViewState>>,
}

impl Tasks {
    pub fn active(&self) -> usize {
        self.list.iter().filter(|(t, _)| is_active(t)).count()
    }

    pub fn set(&mut self, tasks: Vec<SubagentTask>) {
        self.list.clear();
        for task in tasks {
            self.put(task);
        }
    }

    /// Event bisa datang lebih baru daripada daftar yang sedang dimuat.
    pub fn put(&mut self, task: SubagentTask) {
        if task.task_id.is_empty() {
            return;
        }
        match self.list.iter_mut().find(|(t, _)| t.task_id == task.task_id) {
            Some((old, _)) if old.revision > task.revision => {}
            Some(slot) => *slot = (task, Instant::now()),
            None => self.list.push((task, Instant::now())),
        }
        // Yang berjalan di atas, lalu yang terbaru.
        self.list.sort_by(|(a, _), (b, _)| {
            is_active(b).cmp(&is_active(a)).then(b.created_at.total_cmp(&a.created_at))
        });
    }
}

pub(super) fn is_active(task: &SubagentTask) -> bool {
    matches!(task.state.as_str(), "queued" | "running" | "stopping")
}

fn matches(query: &str, fields: [Option<&str>; 3]) -> bool {
    fields.into_iter().flatten().any(|f| f.to_lowercase().contains(query))
}

fn state_label(task: &SubagentTask) -> &'static str {
    match task.state.as_str() {
        "queued" => tr!("Menunggu giliran", "Queued"),
        "running" => tr!("Berjalan", "Running"),
        "stopping" => tr!("Sedang dihentikan", "Stopping"),
        "done" if task.partial => tr!("Selesai sebagian", "Partly done"),
        "done" => tr!("Selesai", "Done"),
        "incomplete" => tr!("Belum tuntas", "Incomplete"),
        "cancelled" => tr!("Dihentikan", "Stopped"),
        "interrupted" => tr!("Terputus", "Interrupted"),
        "error" => tr!("Gagal", "Failed"),
        _ => tr!("Tidak diketahui", "Unknown"),
    }
}

/// Gateway hanya mengirim kode untuk galat yang dikenalnya.
fn reason(err: &str) -> &str {
    match err {
        "connection" => tr!("sambungan ke model terputus.", "the connection to the model dropped."),
        other => other,
    }
}

impl Shell {
    // ----------------------------------------------------- automations

    pub(super) fn open_jobs(&mut self, cx: &mut Context<Self>) {
        self.jobs.open = true;
        self.thread = None;
        self.shelf_open = false;
        self.library = None;
        self.error = None;
        self.cmd(Cmd::Jobs);
        cx.notify();
    }

    /// Dipanggil tiap detik; tidak melakukan apa-apa kalau tidak ada yang berubah.
    pub(super) fn tick(&mut self, count: u64, cx: &mut Context<Self>) {
        self.tick_voice(cx);
        if !matches!(self.link, Link::Online) {
            return;
        }
        if count % 3 == 0 {
            self.refresh_thread();
        }
        // Gateway tidak mengabari saat agent mulai bekerja di topik yang belum
        // pernah dibuka di sini, misalnya karena jadwal atau dari WebUI.
        if count % 20 == 0 && self.owner.is_none() {
            self.cmd(Cmd::Sessions);
        }
        if self.jobs.open {
            let pending = self.jobs.jobs.iter().any(|j| j.state.pending);
            if count % if pending { 3 } else { 20 } == 0 {
                self.cmd(Cmd::Jobs);
            }
        } else if count % 300 == 0 && self.owner.is_none() {
            // Supaya jadwal yang gagal ketahuan juga saat halamannya tertutup.
            self.cmd(Cmd::Jobs);
        } else if self.tasks.active() > 0 || self.status.counting() {
            cx.notify();
        }
    }

    pub(super) fn on_jobs(&mut self, result: Result<Vec<Job>, String>) {
        self.jobs.loaded = true;
        match result {
            Ok(list) => {
                self.jobs.jobs = list;
                self.refresh_calendar();
            }
            Err(err) if self.jobs.open => self.error = Some(trf!("Jadwal gagal dimuat: {err}", "Schedules could not be loaded: {err}")),
            Err(_) => {}
        }
    }

    pub(super) fn on_job_result(&mut self, id: String, at: i64, result: Result<String, String>, cx: &mut Context<Self>) {
        if self.jobs.run.as_ref() == Some(&(id, at)) {
            self.jobs.result = Some(result.map(|text| {
                let text = if text.trim().is_empty() { tr!("Tidak ada jawaban yang tersimpan.", "No answer was saved.").to_string() } else { text };
                cx.new(|cx| TextViewState::markdown(&text, cx).selectable(true))
            }));
        }
    }

    fn select_job(&mut self, id: &str, cx: &mut Context<Self>) {
        self.jobs.selected = (self.jobs.selected.as_deref() != Some(id)).then(|| id.to_string());
        self.jobs.run = None;
        self.jobs.result = None;
        cx.notify();
    }

    fn select_run(&mut self, job: &Job, at: i64, cx: &mut Context<Self>) {
        let key = (job.id.clone(), at);
        self.jobs.result = None;
        if self.jobs.run.as_ref() == Some(&key) {
            self.jobs.run = None;
        } else {
            self.jobs.run = Some(key);
            self.cmd(Cmd::JobResult { id: job.id.clone(), at, trigger: job.is_trigger() });
        }
        cx.notify();
    }

    /// Jadwal baru dibuat oleh agent, jadi cukup buka topik dengan awal kalimatnya.
    fn draft_job(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_topic(&NewTopic, window, cx);
        if self.composer.read(cx).value().trim().is_empty() {
            self.composer.update(cx, |s, cx| s.insert(tr!("Buatkan jadwal: ", "Create a schedule: ").to_string(), window, cx));
        }
    }

    pub(super) fn render_jobs(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let list = &self.jobs.jobs;
        let column = div().w_full().max_w(look::COLUMN).px_6().pt_4().pb_8().flex().flex_col();
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(div().flex_1().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child("Automations"))
            .child({
                let on = self.jobs.month.is_some();
                Button::new("job-calendar")
                    .ghost()
                    .small()
                    .icon(Icon::from(if on { IconName::List } else { IconName::CalendarDays }))
                    .label(if on { tr!("Daftar", "List") } else { tr!("Kalender", "Calendar") })
                    .on_click(cx.listener(move |this, _, _, cx| this.show_calendar(!on, cx)))
            })
            .child(
                Button::new("new-job")
                    .small()
                    .label(tr!("Buat lewat chat", "Create in chat"))
                    .tooltip(tr!("Buka topik baru untuk meminta agent membuat jadwal", "Open a new topic to ask the agent for a schedule"))
                    .on_click(cx.listener(|this, _, window, cx| this.draft_job(window, cx))),
            );
        let query = self.job_filter.read(cx).value().trim().to_lowercase();
        let shown = |job: &Job| {
            let topic = job.session_key().and_then(|key| self.sessions.iter().find(|s| s.key == key)).map(|s| s.title.as_str());
            matches(&query, [Some(job.name.as_str()), job.payload.message.as_deref(), topic])
        };
        let filter = (list.len() > 3 && self.jobs.month.is_none()).then(|| {
            div().pt_4().child(Input::new(&self.job_filter).small().aria_label(tr!("Saring jadwal", "Filter schedules")))
        });
        let missing = (filter.is_some() && !query.is_empty() && !list.iter().any(|j| shown(j))).then(|| {
            div().pt_6().text_color(theme.muted_foreground).child(tr!("Tidak ada jadwal yang cocok.", "No matching schedules."))
        });
        let error = self.error.clone().map(|message| div().pt_3().text_color(theme.danger).child(message));
        let empty = list.is_empty().then(|| {
            div().pt_6().text_color(theme.muted_foreground).child(if self.jobs.loaded {
                tr!("Belum ada jadwal. Minta agent membuatnya lewat chat, misalnya \"ingatkan aku tiap Senin jam 8\".", "No schedules yet. Ask the agent for one in chat, for example \"remind me every Monday at 8\".")
            } else {
                tr!("Memuat jadwal", "Loading schedules")
            })
        });
        let month = self.jobs.month.as_ref().map(|month| self.render_calendar(month, cx));
        let groups = Group::ALL.into_iter().filter(|_| self.jobs.month.is_none()).filter_map(|group| {
            let rows: Vec<&Job> = list.iter().filter(|j| j.group() == group && shown(j)).collect();
            (!rows.is_empty()).then(|| {
                div()
                    .pt_6()
                    .child(div().pb_1p5().text_xs().text_color(theme.muted_foreground).child(group.title()))
                    .children(rows.into_iter().map(|job| self.render_job(job, cx)))
            })
        });
        div()
            .id("jobs")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(column.child(head).children(filter).children(error).children(empty).children(missing).children(month).children(groups))
            .into_any_element()
    }

    fn render_job(&self, job: &Job, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let open = self.jobs.selected.as_deref() == Some(job.id.as_str());
        let now = chrono::Local::now();
        let hover = theme.muted.opacity(0.6);
        let next = if job.state.pending {
            tr!("Sedang berjalan", "Running now").to_string()
        } else if !job.enabled {
            String::new()
        } else {
            job.state.next_run_at_ms.map(|ms| jobs::moment(ms, now)).unwrap_or_default()
        };
        let id = job.id.clone();
        div()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id(SharedString::from(format!("job-{}", job.id)))
                            .flex_1()
                            .min_w_0()
                            .py_2p5()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            .child(
                                Icon::from(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                                    .size_4()
                                    .text_color(theme.muted_foreground),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(one_line(&job.name)))
                                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(job.when())),
                            )
                            .child(div().flex_none().text_color(theme.muted_foreground).child(next))
                            .on_click(cx.listener(move |this, _, _, cx| this.select_job(&id, cx))),
                    )
                    .when(!job.protected, |d| {
                        let id = job.id.clone();
                        d.child(
                            Switch::new(SharedString::from(format!("job-on-{}", job.id)))
                                .checked(job.enabled)
                                .small()
                                .accessibility_label(trf!("Aktifkan {}", "Turn on {}", job.name))
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    this.error = None;
                                    if let Some(job) = this.jobs.jobs.iter_mut().find(|j| j.id == id) {
                                        job.enabled = *on;
                                    }
                                    let action = if *on { "enable" } else { "disable" };
                                    this.cmd(Cmd::Job { id: id.clone(), action });
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(open, |d| d.child(self.render_job_detail(job, cx)))
    }

    fn render_job_detail(&self, job: &Job, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let now = chrono::Local::now();
        let label = |text: &'static str| div().pt_3().pb_1().text_xs().text_color(theme.muted_foreground).child(text);
        let topic = job.session_key().and_then(|key| self.sessions.iter().find(|s| s.key == key));
        let place = match (&topic, &job.origin) {
            (None, Some(origin)) if origin.channel != "websocket" => Some(trf!("Dikirim ke {}", "Sent to {}", origin.channel)),
            (None, Some(_)) => Some(tr!("Topiknya diarsipkan atau sudah dihapus", "Its topic is archived or deleted").into()),
            _ => None,
        };
        let message = job.payload.message.as_deref().map(str::trim).filter(|m| !m.is_empty());
        let (run_id, edit_id, move_id, delete_id, name) = (job.id.clone(), job.id.clone(), job.id.clone(), job.id.clone(), job.name.clone());
        div()
            .pl_6()
            .pb_4()
            .children(job.state.last_error.as_ref().filter(|_| job.failed()).map(|err| {
                div().pt_1().text_color(theme.danger).child(trf!("Terakhir gagal: {}", "Last failure: {}", reason(err)))
            }))
            .children(message.map(|text| {
                let title = if job.is_trigger() { tr!("Pesan terakhir", "Last message") } else { tr!("Perintah", "Instructions") };
                div().child(label(title)).child(
                    div().id("job-message").max_h(px(180.)).overflow_y_scroll().line_height(relative(1.5)).child(text.to_string()),
                )
            }))
            .children(job.payload.command.clone().filter(|_| job.is_trigger()).map(|command| {
                let copied = command.clone();
                div().child(label(tr!("Perintah untuk menjalankan", "Command to run it"))).child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(div().flex_1().min_w_0().font_family(theme.mono_font_family.clone()).text_xs().line_height(relative(1.5)).child(command))
                        .child(Button::new("job-command-copy").small().label(tr!("Salin", "Copy")).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone())))),
                )
            }))
            .children(job.schedule.tz.as_ref().filter(|_| job.schedule.kind == "cron").map(|tz| {
                div().child(label(tr!("Zona waktu", "Time zone"))).child(tz.clone())
            }))
            .when(!job.state.run_history.is_empty(), |d| {
                d.child(label(tr!("Riwayat terakhir", "Recent runs")))
                    .children(job.state.run_history.iter().rev().map(|run| self.render_run(job, run, now, cx)))
            })
            .when(job.delete_after_run && !job.protected, |d| {
                d.child(
                    div()
                        .pt_3()
                        .text_color(theme.muted_foreground)
                        .child(tr!("Sekali jalan: jadwal ini terhapus setelah dijalankan, termasuk lewat tombol di bawah.", "One-time: this schedule is deleted after it runs, including with the button below.")),
                )
            })
            .when(!job.protected, |d| {
                d.child(
                    div()
                        .pt_3()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .when(!job.is_trigger(), |d| {
                            d.child(
                                Button::new("job-run")
                                    .small()
                                    .label(tr!("Jalankan sekarang", "Run now"))
                                    .disabled(!job.enabled || job.state.pending)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.error = None;
                                        if let Some(job) = this.jobs.jobs.iter_mut().find(|j| j.id == run_id) {
                                            job.state.pending = true;
                                        }
                                        this.cmd(Cmd::Job { id: run_id.clone(), action: "run" });
                                        cx.notify();
                                    })),
                            )
                        })
                        .children(topic.map(|s| {
                            let chat = s.chat_id.clone();
                            Button::new("job-topic")
                                .ghost()
                                .small()
                                .label(tr!("Buka topiknya", "Open its topic"))
                                .on_click(cx.listener(move |this, _, window, cx| this.open(chat.clone(), window, cx)))
                        }))
                        .child(Button::new("job-edit").ghost().small().label("Edit").on_click(cx.listener(
                            move |this, _, window, cx| this.ask_edit_job(&edit_id, window, cx),
                        )))
                        .when(!job.is_trigger() && job.session_key().is_some(), |d| {
                            d.child(Button::new("job-move").ghost().small().label(tr!("Pindahkan", "Move")).on_click(cx.listener(
                                move |this, _, window, cx| this.ask_move_job(&move_id, window, cx),
                            )))
                        })
                        .child(Button::new("job-delete").ghost().small().label(tr!("Hapus", "Delete")).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.dialog = Some(Dialog::DeleteJob { id: delete_id.clone(), name: one_line(&name) });
                                this.dialog_focus.focus(window, cx);
                                cx.notify();
                            },
                        )))
                        .children(place.map(|text| div().text_color(theme.muted_foreground).child(text))),
                )
            })
    }

    fn render_run(&self, job: &Job, run: &Run, now: chrono::DateTime<chrono::Local>, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let at = run.run_at_ms;
        let open = self.jobs.run.as_ref().is_some_and(|(id, run)| *id == job.id && *run == at);
        let failed = run.status == "error";
        let status = match run.status.as_str() {
            "ok" => tr!("Berhasil", "Succeeded"),
            "error" => tr!("Gagal", "Failed"),
            "skipped" => tr!("Dilewati", "Skipped"),
            other => other,
        };
        let (target, hover) = (job.clone(), theme.muted.opacity(0.6));
        div()
            .child(
                div()
                    .id(SharedString::from(format!("run-{at}")))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(150.)).flex_none().child(jobs::moment(at, now)))
                    .child(div().w(px(70.)).flex_none().when(failed, |d| d.text_color(theme.danger)).child(status.to_string()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(run.duration_ms.filter(|ms| *ms > 0).map(duration).unwrap_or_default()),
                    )
                    .when(!job.protected, |d| {
                        d.cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(if open {
                                tr!("Tutup", "Close")
                            } else {
                                tr!("Lihat hasil", "View result")
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| this.select_run(&target, at, cx)))
                    }),
            )
            .when(open, |d| {
                d.children(run.error.as_ref().filter(|e| !e.trim().is_empty()).map(|err| {
                    div().text_color(theme.danger).child(reason(err).to_string())
                }))
                .child(
                    div().my_1().px_3().py_2().rounded(theme.radius).bg(theme.muted.opacity(0.6)).child(match &self.jobs.result {
                        None => div().text_color(theme.muted_foreground).child(tr!("Memuat hasil", "Loading result")).into_any_element(),
                        Some(Err(err)) => div().text_color(theme.danger).child(trf!("Hasilnya gagal dimuat: {err}", "The result could not be loaded: {err}")).into_any_element(),
                        Some(Ok(state)) => TextView::new(state).markdown_extensions(crate::diagram::extensions()).into_any_element(),
                    }),
                )
            })
    }

    // -------------------------------------------------------- subagent

    pub(super) fn select_task(&mut self, id: &str, cx: &mut Context<Self>) {
        self.tasks.selected = (self.tasks.selected.as_deref() != Some(id)).then(|| id.to_string());
        self.refresh_task_text(cx);
        cx.notify();
    }

    /// Hasil subagent yang rinciannya terbuka; dibuat ulang saat datanya berubah.
    pub(super) fn refresh_task_text(&mut self, cx: &mut Context<Self>) {
        let text = self.tasks.selected.as_ref().and_then(|id| {
            let (task, _) = self.tasks.list.iter().find(|(t, _)| t.task_id == *id)?;
            task.result.clone().filter(|r| !r.trim().is_empty())
        });
        self.tasks.result = text.map(|text| cx.new(|cx| TextViewState::markdown(&text, cx).selectable(true)));
    }

    /// Tombol di baris judul; hanya ada kalau topik ini pernah memakai subagent.
    pub(super) fn render_task_button(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let (total, active) = (self.tasks.list.len(), self.tasks.active());
        (total > 0).then(|| {
            Button::new("tasks")
                .ghost()
                .small()
                .icon(Icon::from(IconName::Bot))
                .label(if active > 0 { trf!("{active} subagent berjalan", "Subagents running: {active}") } else { crate::lang::count(trf!("{total} subagent", "{total} subagents")) })
                .when(active > 0, |b| b.text_color(cx.theme().primary))
                .tooltip(tr!("Tampilkan atau sembunyikan daftar subagent", "Show or hide the subagent list"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tasks.open = this.aside.take().is_some() || !this.tasks.open;
                    cx.notify();
                }))
        })
    }

    pub(super) fn render_tasks(&self, floating: bool, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .w(px(320.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme.background)
            .border_l_1()
            .border_color(theme.border)
            // Jendela sempit: panel menumpang di atas percakapan.
            .when(floating, |d| d.absolute().top_0().right_0().occlude().shadow_xl())
            .child(
                div()
                    .h(px(44.))
                    .pl_4()
                    .pr_2()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tr!("Subagent", "Subagents")))
                    .child(
                        Button::new("tasks-close")
                            .ghost()
                            .small()
                            .icon(Icon::from(IconName::X))
                            .accessibility_label(tr!("Tutup daftar subagent", "Close subagent list"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tasks.open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("task-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_4()
                    .children(self.tasks.list.iter().map(|(task, seen)| self.render_task(task, *seen, cx))),
            )
    }

    fn render_task(&self, task: &SubagentTask, seen: Instant, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (active, open) = (is_active(task), self.tasks.selected.as_deref() == Some(task.task_id.as_str()));
        let seconds = task.elapsed_seconds + if active { seen.elapsed().as_secs_f64() } else { 0. };
        let mut meta = state_label(task).to_string();
        if seconds >= 1. {
            meta = format!("{meta} · {}", duration((seconds * 1000.) as i64));
        }
        let failed = task.state == "error";
        let (id, cancel, hover) = (task.task_id.clone(), task.task_id.clone(), theme.muted.opacity(0.6));
        let label = |text: &'static str| div().pt_2p5().pb_0p5().text_xs().text_color(theme.muted_foreground).child(text);
        let (thread_id, thread_title) = (
            task.task_id.clone(),
            one_line(if task.label.is_empty() { &task.task_description } else { &task.label }),
        );
        let step = task.tool_events.last().and_then(|e| e.get("name")).and_then(|n| n.as_str());
        div()
            .rounded(theme.radius)
            .when(open, |d| d.bg(theme.muted.opacity(0.5)))
            .child(
                div()
                    .id(SharedString::from(format!("task-{}", task.task_id)))
                    .px_2()
                    .py_2()
                    .rounded(theme.radius)
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(if active {
                        Spinner::new().small().color(theme.primary).into_any_element()
                    } else {
                        Icon::from(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                            .size_4()
                            .text_color(theme.muted_foreground)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(one_line(if task.label.is_empty() { &task.task_description } else { &task.label })))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(if failed { theme.danger } else { theme.muted_foreground })
                                    .child(meta),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.select_task(&id, cx))),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .px_3()
                        .pb_3()
                        .children(task.error.as_ref().filter(|e| !e.trim().is_empty()).map(|err| {
                            div().pt_1().text_color(theme.danger).child(err.clone())
                        }))
                        .when(task.stop_reason.as_deref() == Some("host_restarted"), |d| {
                            d.child(div().pt_1().text_color(theme.muted_foreground).child(tr!("Gateway dimulai ulang saat tugas ini berjalan.", "The gateway restarted while this task was running.")))
                        })
                        .children(step.filter(|_| active).map(|name| {
                            div().pt_1().text_color(theme.muted_foreground).child(trf!("Langkah terakhir: {name}", "Last step: {name}"))
                        }))
                        .child(label(tr!("Tugas", "Task")))
                        .child(
                            div()
                                .id("task-text")
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .line_height(relative(1.5))
                                .child(task.task_description.clone()),
                        )
                        .children(self.tasks.result.as_ref().map(|state| div().child(label(tr!("Hasil", "Result"))).child(TextView::new(state).markdown_extensions(crate::diagram::extensions()))))
                        .child(
                            div().pt_3().flex().child(
                                Button::new("task-thread").small().label(tr!("Buka percakapan lengkap", "Open full conversation")).on_click(cx.listener(
                                    move |this, _, _, cx| this.open_thread(thread_id.clone(), thread_title.clone(), cx),
                                )),
                            ),
                        )
                        .when(active, |d| {
                            d.child(
                                div().pt_3().flex().child(
                                    Button::new("task-stop")
                                        .small()
                                        .label(tr!("Hentikan", "Stop"))
                                        .disabled(task.state == "stopping")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(chat_id) = this.current.clone() {
                                                this.cmd(Cmd::StopTask { chat_id, task_id: cancel.clone() });
                                            }
                                            cx.notify();
                                        })),
                                ),
                            )
                        }),
                )
            })
    }
}
