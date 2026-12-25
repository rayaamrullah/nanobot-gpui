//! Jadwal (cron) di gateway: bentuk data, dan kalimat untuk waktunya.

use chrono::{DateTime, Datelike, Local, TimeZone};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Job {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    /// Jadwal bawaan nanobot; gateway menolak perubahannya.
    #[serde(default)]
    pub protected: bool,
    /// Jadwal sekali jalan hilang begitu dijalankan, juga kalau dijalankan manual.
    #[serde(default)]
    pub delete_after_run: bool,
    /// `local_trigger` dijalankan perintah dari luar, bukan jam.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub schedule: Schedule,
    #[serde(default)]
    pub payload: Payload,
    #[serde(default)]
    pub state: State,
    #[serde(default)]
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Schedule {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub at_ms: Option<i64>,
    #[serde(default)]
    pub every_ms: Option<i64>,
    #[serde(default)]
    pub expr: Option<String>,
    #[serde(default)]
    pub tz: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Payload {
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct State {
    #[serde(default)]
    pub next_run_at_ms: Option<i64>,
    #[serde(default)]
    pub last_status: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub pending: bool,
    #[serde(default)]
    pub run_history: Vec<Run>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Run {
    #[serde(default)]
    pub run_at_ms: i64,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub duration_ms: Option<i64>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Origin {
    #[serde(default)]
    pub session_key: Option<String>,
    #[serde(default)]
    pub channel: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Failed,
    Active,
    Paused,
    System,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Failed, Group::Active, Group::Paused, Group::System];

    pub fn title(self) -> &'static str {
        match self {
            Group::Failed => "Gagal terakhir kali",
            Group::Active => "Aktif",
            Group::Paused => "Dijeda",
            Group::System => "Bawaan nanobot",
        }
    }
}

/// Jadwal yang baru saja gagal dibanding daftar sebelumnya.
pub fn new_failures<'a>(old: &[Job], new: &'a [Job]) -> Vec<&'a Job> {
    let last = |job: &Job| job.state.run_history.iter().map(|r| r.run_at_ms).max().unwrap_or(0);
    new.iter()
        .filter(|job| job.failed())
        .filter(|job| old.iter().any(|before| before.id == job.id && last(before) < last(job)))
        .collect()
}

impl Job {
    pub fn group(&self) -> Group {
        if self.protected {
            Group::System
        } else if !self.enabled {
            Group::Paused
        } else if self.failed() {
            Group::Failed
        } else {
            Group::Active
        }
    }

    pub fn failed(&self) -> bool {
        self.state.last_status.as_deref() == Some("error")
    }

    pub fn is_trigger(&self) -> bool {
        self.kind == "local_trigger"
    }

    pub fn session_key(&self) -> Option<&str> {
        self.origin.as_ref()?.session_key.as_deref()
    }

    pub fn when(&self) -> String {
        if self.is_trigger() {
            return "Dijalankan lewat perintah".into();
        }
        let s = &self.schedule;
        match s.kind.as_str() {
            "at" => s.at_ms.map_or_else(|| "Sekali".into(), |ms| format!("Sekali, {}", moment(ms, Local::now()))),
            "every" => format!("Setiap {}", span(s.every_ms.unwrap_or(0))),
            _ => {
                let expr = s.expr.as_deref().unwrap_or("").trim();
                cron(expr).unwrap_or_else(|| format!("Cron {expr}"))
            }
        }
    }
}

/// Terurut: yang paling dekat waktunya di atas, yang tanpa waktu di bawah.
pub fn parse(value: &Value) -> Vec<Job> {
    let mut jobs: Vec<Job> = value
        .get("jobs")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(|row| serde_json::from_value(row.clone()).ok()).collect())
        .unwrap_or_default();
    jobs.sort_by_key(|job| (job.state.next_run_at_ms.unwrap_or(i64::MAX), job.name.to_lowercase()));
    jobs
}

const DAYS: [&str; 7] = ["Minggu", "Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"];

/// Pola yang lazim jadi kalimat. Selain itu `None`, dan ekspresinya ditampilkan apa adanya.
fn cron(expr: &str) -> Option<String> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    let [minute, hour, day, month, week] = parts[..] else { return None };
    if month != "*" {
        return None;
    }
    let every = |field: &str| field.strip_prefix("*/")?.parse::<u32>().ok().filter(|n| *n > 0);
    let any_day = day == "*" && week == "*";
    if any_day && hour == "*" {
        if minute == "*" {
            return Some("Setiap menit".into());
        }
        if let Some(n) = every(minute) {
            return Some(format!("Setiap {n} menit"));
        }
        let m: u32 = minute.parse().ok().filter(|m| *m < 60)?;
        return Some(if m == 0 { "Setiap jam".into() } else { format!("Setiap jam di menit {m}") });
    }
    let m: u32 = minute.parse().ok().filter(|m| *m < 60)?;
    if let (true, Some(n)) = (any_day, every(hour)) {
        return Some(if m == 0 { format!("Setiap {n} jam") } else { format!("Setiap {n} jam di menit {m}") });
    }
    let hours = hour
        .split(',')
        .map(|h| h.parse::<u32>().ok().filter(|h| *h < 24).map(|h| format!("{h:02}.{m:02}")))
        .collect::<Option<Vec<_>>>()?;
    let hours = join(&hours);
    if any_day {
        return Some(format!("Setiap hari {hours}"));
    }
    if day == "*" {
        return Some(format!("Setiap {} {hours}", weekdays(week)?));
    }
    if week == "*" {
        let day: u32 = day.parse().ok().filter(|d| (1..=31).contains(d))?;
        return Some(format!("Tanggal {day} tiap bulan {hours}"));
    }
    None
}

fn weekdays(field: &str) -> Option<String> {
    let index = |name: &str| -> Option<usize> {
        let names = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
        let at = names.iter().position(|n| name.eq_ignore_ascii_case(n)).or_else(|| name.parse().ok())?;
        (at <= 7).then_some(at % 7)
    };
    if let Some((from, to)) = field.split_once('-') {
        return Some(format!("{} sampai {}", DAYS[index(from)?], DAYS[index(to)?]));
    }
    Some(join(&field.split(',').map(|d| Some(DAYS[index(d)?].to_string())).collect::<Option<Vec<_>>>()?))
}

fn join(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} dan {last}", rest.join(", ")),
    }
}

fn span(ms: i64) -> String {
    let minutes = ms / 60_000;
    match minutes {
        0 => format!("{} detik", ms / 1000),
        m if m % 1440 == 0 => format!("{} hari", m / 1440),
        m if m % 60 == 0 => format!("{} jam", m / 60),
        m => format!("{m} menit"),
    }
}

/// Waktu setempat, sependek mungkin tanpa jadi rancu.
pub fn moment(ms: i64, now: DateTime<Local>) -> String {
    let Some(at) = Local.timestamp_millis_opt(ms).single() else { return String::new() };
    let clock = at.format("%H.%M");
    let days = (at.date_naive() - now.date_naive()).num_days();
    match days {
        0 => format!("hari ini {clock}"),
        1 => format!("besok {clock}"),
        -1 => format!("kemarin {clock}"),
        2..=6 => format!("{} {clock}", DAYS[at.weekday().num_days_from_sunday() as usize]),
        _ => {
            let date = format!("{} {}", at.day(), MONTHS[at.month0() as usize]);
            if at.year() != now.year() {
                format!("{date} {} {clock}", at.year())
            } else {
                format!("{date} {clock}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_schedules_become_sentences() {
        for (expr, want) in [
            ("0 * * * *", "Setiap jam"),
            ("*/15 * * * *", "Setiap 15 menit"),
            ("0 8,20 * * *", "Setiap hari 08.00 dan 20.00"),
            ("0 21 * * 0", "Setiap Minggu 21.00"),
            ("30 7 * * 1-5", "Setiap Senin sampai Jumat 07.30"),
            ("0 8 1 * *", "Tanggal 1 tiap bulan 08.00"),
            ("0 */6 * * *", "Setiap 6 jam"),
        ] {
            assert_eq!(cron(expr).as_deref(), Some(want), "{expr}");
        }
        for expr in ["0 8 1 1 *", "0 8 1 * 1", "0-30 8 * * *", "61 * * * *", "ngawur"] {
            assert_eq!(cron(expr), None, "{expr}");
        }
        assert_eq!(span(1_800_000), "30 menit");
        assert_eq!(span(7_200_000), "2 jam");
    }

    #[test]
    fn times_read_relative_to_today() {
        let now = Local.with_ymd_and_hms(2026, 12, 25, 17, 0, 0).unwrap();
        let ms = |d: u32, m: u32, y: i32| Local.with_ymd_and_hms(y, m, d, 8, 5, 0).unwrap().timestamp_millis();
        assert_eq!(moment(ms(25, 12, 2026), now), "hari ini 08.05");
        assert_eq!(moment(ms(26, 12, 2026), now), "besok 08.05");
        assert_eq!(moment(ms(27, 12, 2026), now), "Minggu 08.05");
        assert_eq!(moment(ms(20, 12, 2026), now), "20 Des 08.05");
        assert_eq!(moment(ms(6, 1, 2027), now), "6 Jan 2027 08.05");
    }

    #[test]
    fn jobs_sort_and_group() {
        let jobs = parse(&serde_json::json!({"jobs": [
            {"id":"b","enabled":true,"state":{"next_run_at_ms":20,"last_status":"error"}},
            {"id":"a","enabled":true,"protected":true,"state":{"next_run_at_ms":10}},
            {"id":"c","enabled":false,"kind":"local_trigger","state":{"last_status":"error"},"payload":{"message":null}}
        ]}));
        assert_eq!(jobs.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(jobs.iter().map(Job::group).collect::<Vec<_>>(), [Group::System, Group::Failed, Group::Paused]);
    }

    #[test]
    fn only_a_fresh_failure_is_news() {
        let job = |id: &str, status: &str, at: i64| -> Job {
            serde_json::from_value(serde_json::json!({"id": id, "state": {"last_status": status,
                "run_history": [{"run_at_ms": at, "status": status}]}})).unwrap()
        };
        let old = [job("a", "error", 1), job("b", "ok", 1), job("c", "ok", 1)];
        let new = [job("a", "error", 1), job("b", "error", 2), job("c", "ok", 2), job("d", "error", 2)];
        let ids: Vec<_> = new_failures(&old, &new).iter().map(|j| j.id.clone()).collect();
        assert_eq!(ids, ["b"]);
    }
}
