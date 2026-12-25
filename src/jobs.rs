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
    /// Perintah lengkap untuk menjalankan pemicu dari luar.
    #[serde(default)]
    pub command: Option<String>,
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
pub enum Kind {
    Every,
    Cron,
    At,
}

impl Kind {
    pub fn all() -> [(Kind, &'static str); 3] {
        [
            (Kind::Every, tr!("Tiap sekian menit", "Every few minutes")),
            (Kind::Cron, tr!("Hari dan jam", "Days and times")),
            (Kind::At, tr!("Sekali", "Once")),
        ]
    }

    pub fn of(schedule: &Schedule) -> Self {
        match schedule.kind.as_str() {
            "every" => Kind::Every,
            "at" => Kind::At,
            _ => Kind::Cron,
        }
    }

    /// Isi kotak waktu untuk jadwal ini; kosong kalau jenisnya lain.
    pub fn text(self, schedule: &Schedule) -> String {
        if self != Kind::of(schedule) {
            return String::new();
        }
        match self {
            Kind::Every => {
                let ms = schedule.every_ms.unwrap_or(0);
                if ms % 60_000 == 0 { (ms / 60_000).to_string() } else { format!("{}", ms as f64 / 60_000.) }
            }
            Kind::Cron => schedule.expr.clone().unwrap_or_default(),
            Kind::At => schedule
                .at_ms
                .and_then(|ms| Local.timestamp_millis_opt(ms).single())
                .map(|at| at.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default(),
        }
    }
}

/// Isian waktu jadi jadwal untuk gateway, dan kalimat yang menjelaskannya.
pub fn schedule_from(kind: Kind, text: &str, tz: Option<&str>, now: DateTime<Local>) -> Result<(Value, String), &'static str> {
    let text = text.trim();
    match kind {
        Kind::Every => {
            let minutes: f64 = text.replace(',', ".").parse().map_err(|_| tr!("Tulis jumlah menitnya, misalnya 30.", "Enter the number of minutes, for example 30."))?;
            let ms = (minutes * 60_000.).round();
            if !(1000. ..=3.2e13).contains(&ms) {
                return Err(tr!("Jumlah menitnya harus lebih dari nol.", "The number of minutes must be greater than zero."));
            }
            Ok((serde_json::json!({ "kind": "every", "every_ms": ms as i64 }), trf!("Setiap {}", "Every {}", span(ms as i64))))
        }
        Kind::Cron => {
            let expr = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !matches!(expr.split(' ').count(), 5 | 6) {
                return Err(tr!("Butuh lima bagian: menit jam tanggal bulan hari. Contoh: 0 8 * * 1-5", "Five parts are needed: minute hour day month weekday. Example: 0 8 * * 1-5"));
            }
            let sentence = cron(&expr).unwrap_or_else(|| tr!("Pola khusus, akan diperiksa gateway saat disimpan", "Custom pattern, checked by the gateway when saved").into());
            let mut value = serde_json::json!({ "kind": "cron", "expr": expr });
            if let Some(tz) = tz.filter(|tz| !tz.is_empty()) {
                value["tz"] = tz.into();
            }
            Ok((value, sentence))
        }
        Kind::At => {
            let at = chrono::NaiveDateTime::parse_from_str(&text.replace('.', ":"), "%Y-%m-%d %H:%M")
                .ok()
                .and_then(|at| Local.from_local_datetime(&at).earliest())
                .ok_or(tr!("Tulis tanggal dan jamnya seperti 2026-12-31 08:00.", "Enter the date and time like 2026-12-31 08:00."))?;
            if at <= now {
                return Err(tr!("Waktunya sudah lewat.", "That time has already passed."));
            }
            let ms = at.timestamp_millis();
            Ok((serde_json::json!({ "kind": "at", "at_ms": ms }), trf!("Sekali, {}", "Once, {}", moment(ms, now))))
        }
    }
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
            Group::Failed => tr!("Gagal terakhir kali", "Failed last time"),
            Group::Active => tr!("Aktif", "Active"),
            Group::Paused => tr!("Dijeda", "Paused"),
            Group::System => tr!("Bawaan nanobot", "Built into nanobot"),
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
            return tr!("Dijalankan lewat perintah", "Run by a command").into();
        }
        let s = &self.schedule;
        match s.kind.as_str() {
            "at" => s.at_ms.map_or_else(|| tr!("Sekali", "Once").into(), |ms| trf!("Sekali, {}", "Once, {}", moment(ms, Local::now()))),
            "every" => trf!("Setiap {}", "Every {}", span(s.every_ms.unwrap_or(0))),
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

/// Mulai dari hari Minggu.
fn days() -> [&'static str; 7] {
    if crate::lang::english() {
        ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"]
    } else {
        ["Minggu", "Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu"]
    }
}

pub fn months() -> [&'static str; 12] {
    if crate::lang::english() {
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
    } else {
        ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"]
    }
}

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
            return Some(tr!("Setiap menit", "Every minute").into());
        }
        if let Some(n) = every(minute) {
            return Some(trf!("Setiap {n} menit", "Every {n} min"));
        }
        let m: u32 = minute.parse().ok().filter(|m| *m < 60)?;
        return Some(if m == 0 { tr!("Setiap jam", "Every hour").into() } else { trf!("Setiap jam di menit {m}", "Every hour at minute {m}") });
    }
    let m: u32 = minute.parse().ok().filter(|m| *m < 60)?;
    if let (true, Some(n)) = (any_day, every(hour)) {
        return Some(if m == 0 { trf!("Setiap {n} jam", "Every {n} hr") } else { trf!("Setiap {n} jam di menit {m}", "Every {n} hr at minute {m}") });
    }
    let hours = hour
        .split(',')
        .map(|h| h.parse::<u32>().ok().filter(|h| *h < 24).map(|h| if crate::lang::english() { format!("{h:02}:{m:02}") } else { format!("{h:02}.{m:02}") }))
        .collect::<Option<Vec<_>>>()?;
    let hours = join(&hours);
    if any_day {
        return Some(trf!("Setiap hari {hours}", "Every day at {hours}"));
    }
    if day == "*" {
        return Some(trf!("Setiap {} {hours}", "Every {} at {hours}", weekdays(week)?));
    }
    if week == "*" {
        let day: u32 = day.parse().ok().filter(|d| (1..=31).contains(d))?;
        return Some(trf!("Tanggal {day} tiap bulan {hours}", "Day {day} of every month at {hours}"));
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
        return Some(trf!("{} sampai {}", "{} to {}", days()[index(from)?], days()[index(to)?]));
    }
    Some(join(&field.split(',').map(|d| Some(days()[index(d)?].to_string())).collect::<Option<Vec<_>>>()?))
}

fn join(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => trf!("{} dan {last}", "{} and {last}", rest.join(", ")),
    }
}

fn span(ms: i64) -> String {
    let minutes = ms / 60_000;
    match minutes {
        0 => trf!("{} detik", "{} sec", ms / 1000),
        m if m % 1440 == 0 => trf!("{} hari", "{} days", m / 1440),
        m if m % 60 == 0 => trf!("{} jam", "{} hr", m / 60),
        m => trf!("{m} menit", "{m} min"),
    }
}

/// Waktu setempat, sependek mungkin tanpa jadi rancu.
pub fn moment(ms: i64, now: DateTime<Local>) -> String {
    let Some(at) = Local.timestamp_millis_opt(ms).single() else { return String::new() };
    let clock = at.format(tr!("%H.%M", "%H:%M"));
    let gap = (at.date_naive() - now.date_naive()).num_days();
    match gap {
        0 => trf!("hari ini {clock}", "today {clock}"),
        1 => trf!("besok {clock}", "tomorrow {clock}"),
        -1 => trf!("kemarin {clock}", "yesterday {clock}"),
        2..=6 => format!("{} {clock}", days()[at.weekday().num_days_from_sunday() as usize]),
        _ => {
            let date = format!("{} {}", at.day(), months()[at.month0() as usize]);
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
    fn typed_schedules_match_the_wire() {
        let now = Local.with_ymd_and_hms(2026, 12, 25, 17, 0, 0).unwrap();
        let ok = |k, t: &str| schedule_from(k, t, Some("Asia/Riyadh"), now).unwrap();
        assert_eq!(ok(Kind::Every, "90"), (serde_json::json!({"kind":"every","every_ms":5_400_000}), "Setiap 90 menit".into()));
        assert_eq!(ok(Kind::Cron, " 0  8 * * 1-5 ").0, serde_json::json!({"kind":"cron","expr":"0 8 * * 1-5","tz":"Asia/Riyadh"}));
        assert_eq!(ok(Kind::At, "2026-12-26 08.00").1, "Sekali, besok 08.00");
        for (kind, text) in [(Kind::Every, "0"), (Kind::Every, "x"), (Kind::Cron, "0 8 *"), (Kind::At, "2026-12-25 08:00"), (Kind::At, "besok")] {
            assert!(schedule_from(kind, text, None, now).is_err(), "{text}");
        }
        for schedule in [Schedule { kind: "every".into(), every_ms: Some(90_000), ..Default::default() }] {
            assert_eq!(Kind::Every.text(&schedule), "1.5");
        }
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
