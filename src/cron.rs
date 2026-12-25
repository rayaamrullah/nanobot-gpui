//! Kapan sebuah jadwal jalan pada rentang tanggal tertentu, untuk kalender.

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Days, Local, NaiveDate, TimeZone, Timelike};

use crate::jobs::Job;

/// Jadwal satu tugas pada satu hari.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub job: String,
    pub first_ms: i64,
    pub count: usize,
    /// Hasil jalan yang sudah lewat; `None` berarti belum jalan.
    pub status: Option<String>,
}

pub type Calendar = BTreeMap<NaiveDate, Vec<Slot>>;

/// Bit ke-n menyala kalau nilai n cocok.
struct Pattern {
    minute: u64,
    hour: u64,
    day: u64,
    month: u64,
    week: u64,
    /// Kalau tanggal dan hari sama-sama dibatasi, cukup salah satu yang cocok.
    either: bool,
}

const WEEK: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const MONTH: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn field(text: &str, low: u32, high: u32, names: &[&str], base: u32) -> Option<u64> {
    let value = |t: &str| -> Option<u32> {
        let named = names.iter().position(|n| t.eq_ignore_ascii_case(n)).map(|i| i as u32 + base);
        named.or_else(|| t.parse().ok()).filter(|n| (low..=high).contains(n))
    };
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, step.parse::<u32>().ok().filter(|n| *n > 0)?),
            None => (part, 1),
        };
        let (from, to) = match range.split_once('-') {
            _ if range == "*" => (low, high),
            Some((a, b)) => (value(a)?, value(b)?),
            None => (value(range)?, if part.contains('/') { high } else { value(range)? }),
        };
        if from > to {
            return None;
        }
        for n in (from..=to).step_by(step as usize) {
            bits |= 1 << n;
        }
    }
    Some(bits)
}

impl Pattern {
    fn parse(expr: &str) -> Option<Self> {
        let parts: Vec<&str> = expr.split_whitespace().collect();
        let [minute, hour, day, month, week] = parts[..] else { return None };
        let mut days = field(week, 0, 7, &WEEK, 0)?;
        if days & (1 << 7) != 0 {
            days |= 1;
        }
        Some(Self {
            minute: field(minute, 0, 59, &[], 0)?,
            hour: field(hour, 0, 23, &[], 0)?,
            day: field(day, 1, 31, &[], 0)?,
            month: field(month, 1, 12, &MONTH, 1)?,
            week: days,
            either: !day.starts_with('*') && !week.starts_with('*'),
        })
    }

    fn on(&self, date: NaiveDate) -> bool {
        let has = |bits: u64, n: u32| bits & (1 << n) != 0;
        let (day, week) = (has(self.day, date.day()), has(self.week, date.weekday().num_days_from_sunday()));
        has(self.month, date.month()) && if self.either { day || week } else { day && week }
    }
}

fn cron_times<Z: TimeZone>(expr: &str, zone: &Z, from: NaiveDate, to: NaiveDate, mut each: impl FnMut(i64)) {
    let Some(pattern) = Pattern::parse(expr) else { return };
    // Selisih zona waktu bisa menggeser tanggal satu hari ke dua arah.
    let start = from - Days::new(1);
    for date in start.iter_days().take_while(|d| *d <= to + Days::new(1)).filter(|d| pattern.on(*d)) {
        for hour in (0..24).filter(|h| pattern.hour & (1 << h) != 0) {
            for minute in (0..60).filter(|m| pattern.minute & (1 << m) != 0) {
                let at = date.and_hms_opt(hour, minute, 0).and_then(|t| zone.from_local_datetime(&t).earliest());
                if let Some(at) = at {
                    each(at.timestamp_millis());
                }
            }
        }
    }
}

/// Jadwal dari tanggal `from` sampai `to`, keduanya ikut. Yang lewat diambil
/// dari riwayat jalan, yang akan datang dihitung dari polanya.
pub fn calendar(jobs: &[Job], from: NaiveDate, to: NaiveDate, now: DateTime<Local>) -> Calendar {
    let mut out = Calendar::new();
    for job in jobs.iter().filter(|j| !j.protected) {
        let mut days: BTreeMap<(NaiveDate, bool), Slot> = BTreeMap::new();
        let mut add = |ms: i64, status: Option<&str>| {
            let Some(at) = Local.timestamp_millis_opt(ms).single() else { return };
            let date = at.date_naive();
            if date < from || date > to {
                return;
            }
            let slot = days.entry((date, status.is_none())).or_insert_with(|| Slot {
                job: job.id.clone(),
                first_ms: ms,
                count: 0,
                status: status.map(str::to_string),
            });
            slot.count += 1;
            slot.first_ms = slot.first_ms.min(ms);
            // Satu yang gagal lebih penting daripada yang berhasil.
            if status == Some("error") {
                slot.status = Some("error".into());
            }
        };
        for run in &job.state.run_history {
            add(run.run_at_ms, Some(&run.status));
        }
        if job.enabled && !job.is_trigger() {
            let after = now.timestamp_millis();
            let mut next = |ms: i64| {
                if ms > after {
                    add(ms, None);
                }
            };
            let s = &job.schedule;
            match s.kind.as_str() {
                "at" => s.at_ms.into_iter().for_each(&mut next),
                "every" => {
                    let step = s.every_ms.unwrap_or(0).max(60_000);
                    let end = (to + Days::new(1)).and_hms_opt(0, 0, 0).and_then(|t| Local.from_local_datetime(&t).earliest());
                    if let (Some(first), Some(end)) = (job.state.next_run_at_ms, end) {
                        (first..end.timestamp_millis()).step_by(step as usize).take(100_000).for_each(&mut next);
                    }
                }
                _ => {
                    let expr = s.expr.as_deref().unwrap_or("");
                    match s.tz.as_deref().and_then(|tz| tz.parse::<chrono_tz::Tz>().ok()) {
                        Some(zone) => cron_times(expr, &zone, from, to, &mut next),
                        None => cron_times(expr, &Local, from, to, &mut next),
                    }
                }
            }
        }
        for ((date, _), slot) in days {
            out.entry(date).or_default().push(slot);
        }
    }
    for slots in out.values_mut() {
        // Yang jalan berkali-kali sehari ditaruh di bawah supaya tidak menutupi yang lain.
        slots.sort_by_key(|s| (s.count > 4, s.first_ms));
    }
    out
}

/// Senin pertama yang terlihat di halaman bulan ini, dan jumlah minggunya.
pub fn grid(month: NaiveDate) -> (NaiveDate, u32) {
    let first = month.with_day(1).unwrap_or(month);
    let lead = first.weekday().num_days_from_monday();
    let next = first.checked_add_months(chrono::Months::new(1)).unwrap_or(first);
    let days = (next - first).num_days() as u32;
    (first - Days::new(lead as u64), (lead + days).div_ceil(7))
}

pub fn clock(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map(|t| format!("{:02}.{:02}", t.hour(), t.minute())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn matches(expr: &str, days: u32) -> Vec<u32> {
        let p = Pattern::parse(expr).unwrap();
        (1..=days).filter(|d| p.on(date(2026, 12, *d))).collect()
    }

    #[test]
    fn patterns_follow_cron_rules() {
        assert_eq!(matches("0 21 * * 0", 31), [6, 13, 20, 27]);
        assert_eq!(matches("0 21 * * 7", 31), [6, 13, 20, 27]);
        assert_eq!(matches("0 8 1 * *", 31), [1]);
        assert_eq!(matches("0 8 1 * mon", 14), [1, 7, 14]);
        assert_eq!(matches("0 8 * jan *", 31), Vec::<u32>::new());
        assert_eq!(matches("0 8 */10 * *", 31), [1, 11, 21, 31]);
        assert!(Pattern::parse("0 8 * *").is_none());
        assert!(Pattern::parse("61 8 * * *").is_none());
        assert!(Pattern::parse("x 8 * * *").is_none());
    }

    #[test]
    fn times_use_the_zone_of_the_job() {
        let mut at = Vec::new();
        cron_times("30 8 * * *", &chrono_tz::Asia::Riyadh, date(2026, 12, 25), date(2026, 12, 25), |ms| at.push(ms));
        let hours: Vec<_> = at.iter().map(|ms| chrono::Utc.timestamp_millis_opt(*ms).unwrap().format("%d %H:%M").to_string()).collect();
        assert_eq!(hours, ["24 05:30", "25 05:30", "26 05:30"]);
    }

    #[test]
    fn past_runs_and_coming_ones_share_a_day() {
        let now = Local.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap();
        let ran = Local.with_ymd_and_hms(2026, 12, 25, 8, 0, 0).unwrap().timestamp_millis();
        let list = jobs::parse(&serde_json::json!({"jobs": [
            {"id":"a","enabled":true,"schedule":{"kind":"cron","expr":"0 * * * *"},
             "state":{"run_history":[{"run_at_ms":ran,"status":"error"}]}},
            {"id":"b","enabled":false,"schedule":{"kind":"cron","expr":"0 9 * * *"}},
            {"id":"c","enabled":true,"protected":true,"schedule":{"kind":"cron","expr":"0 9 * * *"}}
        ]}));
        let cal = calendar(&list, date(2026, 12, 24), date(2026, 12, 26), now);
        assert!(!cal.contains_key(&date(2026, 12, 24)));
        let today = &cal[&date(2026, 12, 25)];
        assert_eq!(today.len(), 2);
        assert_eq!((today[0].status.as_deref(), today[0].count), (Some("error"), 1));
        assert_eq!((today[1].status.as_deref(), today[1].count), (None, 11));
        assert_eq!(cal[&date(2026, 12, 26)][0].count, 24);
    }

    #[test]
    fn grid_starts_on_monday() {
        assert_eq!(grid(date(2026, 12, 25)), (date(2026, 11, 30), 5));
        assert_eq!(grid(date(2027, 2, 1)), (date(2027, 2, 1), 4));
    }
}
