//! Kalender di halaman Automations.

use chrono::{Datelike, Days, Local, Months, NaiveDate};

use super::*;
use crate::cron::{self, Calendar, Slot};

fn months() -> [&'static str; 12] {
    if crate::lang::english() {
        ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"]
    } else {
        ["Januari", "Februari", "Maret", "April", "Mei", "Juni", "Juli", "Agustus", "September", "Oktober", "November", "Desember"]
    }
}

/// Mulai dari hari Senin.
fn week() -> [&'static str; 7] {
    if crate::lang::english() {
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    } else {
        ["Sen", "Sel", "Rab", "Kam", "Jum", "Sab", "Min"]
    }
}

fn days() -> [&'static str; 7] {
    if crate::lang::english() {
        ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]
    } else {
        ["Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu", "Minggu"]
    }
}

pub(super) struct Month {
    /// Tanggal mana pun di bulan yang tampil.
    of: NaiveDate,
    day: NaiveDate,
    slots: Calendar,
}

impl Shell {
    pub(super) fn show_calendar(&mut self, on: bool, cx: &mut Context<Self>) {
        let today = Local::now().date_naive();
        self.jobs.month = on.then(|| Month { of: today, day: today, slots: Calendar::new() });
        self.refresh_calendar();
        cx.notify();
    }

    pub(super) fn refresh_calendar(&mut self) {
        if let Some(month) = &mut self.jobs.month {
            let (from, weeks) = cron::grid(month.of);
            month.slots = cron::calendar(&self.jobs.jobs, from, from + Days::new(weeks as u64 * 7 - 1), Local::now());
        }
    }

    fn turn_month(&mut self, step: i32, cx: &mut Context<Self>) {
        let today = Local::now().date_naive();
        if let Some(month) = &mut self.jobs.month {
            let first = month.of.with_day(1).unwrap_or(month.of);
            month.of = match step {
                0 => today,
                n if n > 0 => first.checked_add_months(Months::new(1)).unwrap_or(first),
                _ => first.checked_sub_months(Months::new(1)).unwrap_or(first),
            };
            let same = (month.of.year(), month.of.month()) == (today.year(), today.month());
            month.day = if same { today } else { month.of };
        }
        self.refresh_calendar();
        cx.notify();
    }

    fn job_name(&self, slot: &Slot) -> SharedString {
        self.jobs.jobs.iter().find(|j| j.id == slot.job).map(|j| one_line(&j.name)).unwrap_or_default()
    }

    pub(super) fn render_calendar(&self, month: &Month, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let today = Local::now().date_naive();
        let (from, weeks) = cron::grid(month.of);
        let step = |id: &'static str, icon: IconName, label: &'static str, n: i32| {
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::from(icon))
                .tooltip(label)
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.turn_month(n, cx)))
        };
        let tint = |slot: &Slot| match slot.status.as_deref() {
            Some("error") => theme.danger,
            Some(_) => theme.muted_foreground,
            None => theme.foreground,
        };
        let cell = |date: NaiveDate| {
            let slots = month.slots.get(&date).map(Vec::as_slice).unwrap_or_default();
            let (inside, on, hover) = (date.month() == month.of.month(), date == month.day, theme.muted.opacity(0.6));
            let more = slots.len().saturating_sub(3);
            div()
                .id(SharedString::from(format!("day-{date}")))
                .flex_1()
                .min_w_0()
                .h(px(86.))
                .p_1p5()
                .border_t_1()
                .border_color(theme.border)
                .cursor_pointer()
                .when(on, |d| d.bg(theme.muted))
                .when(!on, |d| d.hover(move |d| d.bg(hover)))
                .when(!inside, |d| d.opacity(0.45))
                .child(
                    div()
                        .text_xs()
                        .pb_0p5()
                        .text_color(if date == today { theme.primary } else { theme.muted_foreground })
                        .when(date == today, |d| d.font_weight(FontWeight::BOLD))
                        .child(date.day().to_string()),
                )
                .children(slots.iter().take(if more > 0 { 2 } else { 3 }).map(|slot| {
                    div()
                        .truncate()
                        .text_xs()
                        .line_height(px(17.))
                        .text_color(tint(slot))
                        .child(if slot.count > 2 {
                            format!("{}× {}", slot.count, self.job_name(slot))
                        } else {
                            format!("{} {}", cron::clock(slot.first_ms), self.job_name(slot))
                        })
                }))
                .when(more > 0, |d| {
                    d.child(div().text_xs().line_height(px(17.)).text_color(theme.muted_foreground).child(trf!("{} lagi", "{} more", more + 1)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(month) = &mut this.jobs.month {
                        month.day = date;
                    }
                    cx.notify();
                }))
        };
        let mut chosen = month.slots.get(&month.day).cloned().unwrap_or_default();
        chosen.sort_by_key(|slot| slot.first_ms);
        let day = month.day;
        div()
            .pt_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pb_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} {}", months()[month.of.month0() as usize], month.of.year())),
                    )
                    .child(Button::new("month-today").ghost().small().label(tr!("Hari ini", "Today")).on_click(
                        cx.listener(|this, _, _, cx| this.turn_month(0, cx)),
                    ))
                    .child(step("month-prev", IconName::ChevronLeft, tr!("Bulan sebelumnya", "Previous month"), -1))
                    .child(step("month-next", IconName::ChevronRight, tr!("Bulan berikutnya", "Next month"), 1)),
            )
            .child(div().flex().pb_1().text_xs().text_color(theme.muted_foreground).children(
                week().iter().map(|name| div().flex_1().px_1p5().child(*name)),
            ))
            .children((0..weeks).map(|w| {
                div().flex().children((0..7).map(|d| cell(from + Days::new((w * 7 + d) as u64))))
            }))
            .child(
                div()
                    .pt_5()
                    .pb_1()
                    .border_t_1()
                    .border_color(theme.border)
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!(
                        "{}, {} {}",
                        days()[day.weekday().num_days_from_monday() as usize],
                        day.day(),
                        months()[day.month0() as usize]
                    )),
            )
            .when(chosen.is_empty(), |d| {
                d.child(div().text_color(theme.muted_foreground).child(if day < today {
                    tr!("Tidak ada catatan jalan. Gateway hanya menyimpan beberapa jalan terakhir tiap jadwal.", "No runs recorded. The gateway keeps only the last few runs of each schedule.")
                } else {
                    tr!("Tidak ada jadwal.", "No schedules.")
                }))
            })
            .children(chosen.iter().enumerate().map(|(i, slot)| {
                let (id, hover) = (slot.job.clone(), theme.muted.opacity(0.6));
                let state = match slot.status.as_deref() {
                    Some("ok") => tr!("Berhasil", "Succeeded"),
                    Some("error") => tr!("Gagal", "Failed"),
                    Some("skipped") => tr!("Dilewati", "Skipped"),
                    Some(_) => tr!("Sudah jalan", "Already ran"),
                    None => tr!("Akan jalan", "Upcoming"),
                };
                let detail = if slot.count > 1 { trf!("{state} · {} kali", "{state} · {}×", slot.count) } else { state.to_string() };
                div()
                    .id(("slot", i))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(div().w(px(48.)).flex_none().text_color(theme.muted_foreground).child(cron::clock(slot.first_ms)))
                    .child(div().flex_1().min_w_0().truncate().child(self.job_name(slot)))
                    .child(div().flex_none().text_color(if slot.status.as_deref() == Some("error") { theme.danger } else { theme.muted_foreground }).child(detail))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jobs.month = None;
                        this.jobs.selected = Some(id.clone());
                        this.jobs.run = None;
                        this.jobs.result = None;
                        cx.notify();
                    }))
            }))
            .child(
                div().pt_4().text_xs().text_color(theme.muted_foreground).child(
                    tr!("Jam memakai waktu komputer ini. Jadwal bawaan nanobot tidak ditampilkan.", "Times use this computer's clock. Schedules built into nanobot are not shown."),
                ),
            )
    }
}
