//! Data untuk halaman Memory, Skills, dan pemakaian token. Semuanya hanya dibaca.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use chrono::{Days, NaiveDate};
use serde::Deserialize;
use serde_json::Value;

/// Berkas memori yang lebih besar dari ini tidak dibaca.
const DOC_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    /// Alamat dari folder workspace, dengan garis miring biasa.
    pub path: String,
    pub title: String,
    pub wiki: bool,
    pub modified_ms: i64,
    pub text: String,
}

impl Doc {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// `None` tidak cocok; `Some(baris)` cocok, dengan cuplikan kalau yang cocok isinya.
    pub fn find(&self, query: &str) -> Option<Option<&str>> {
        if query.is_empty() || self.path.to_lowercase().contains(query) || self.title.to_lowercase().contains(query) {
            return Some(None);
        }
        self.text.lines().map(str::trim).find(|line| line.to_lowercase().contains(query)).map(Some)
    }
}

/// Judul pertama di berkas; bagian kepala `---` dilewati.
fn heading(text: &str) -> Option<String> {
    body(text).lines().find_map(|l| l.strip_prefix("# ")).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Isi tanpa kepala YAML di antara dua baris `---`.
pub fn body(text: &str) -> &str {
    let text = text.trim_start_matches('\u{feff}');
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else { return text };
    match rest.find("\n---") {
        Some(end) => rest[end + 4..].split_once('\n').map_or("", |(_, after)| after),
        None => text,
    }
}

/// Berkas inti dulu, lalu wiki menurut abjad. Jurnal `history.jsonl` tidak ikut.
pub fn memory(workspace: &Path) -> Result<Vec<Doc>> {
    if !workspace.is_dir() {
        return Err(anyhow!("{}", workspace.display()));
    }
    let read = |path: PathBuf, wiki: bool| -> Option<Doc> {
        let meta = path.metadata().ok().filter(|m| m.is_file() && m.len() <= DOC_LIMIT)?;
        let text = String::from_utf8_lossy(&std::fs::read(&path).ok()?).into_owned();
        let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        let relative = path.strip_prefix(workspace).ok()?.to_string_lossy().replace('\\', "/");
        let title = heading(&text).unwrap_or_else(|| relative.rsplit('/').next().unwrap_or_default().to_string());
        Some(Doc { path: relative, title, wiki, modified_ms: modified.as_millis() as i64, text })
    };
    let mut docs: Vec<Doc> =
        ["memory/MEMORY.md", "USER.md", "SOUL.md"].iter().filter_map(|p| read(workspace.join(p), false)).collect();
    let mut wiki: Vec<Doc> = std::fs::read_dir(workspace.join("memory/wiki"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")))
        .filter_map(|path| read(path, true))
        .collect();
    wiki.sort_by_key(|d| d.path.to_lowercase());
    docs.append(&mut wiki);
    Ok(docs)
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Skill {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub unavailable_reason: String,
}

pub fn skills(value: &Value) -> Vec<Skill> {
    let rows = value.get("skills").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut list: Vec<Skill> = rows.iter().filter_map(|row| Skill::deserialize(row).ok()).filter(|s| !s.name.is_empty()).collect();
    list.sort_by_key(|s| s.name.to_lowercase());
    list
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub total_tokens: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    /// Masukan yang penyedianya melaporkan cache; pembagi untuk porsi cache.
    pub cache_read_observed_input_tokens: i64,
    pub requests: i64,
}

impl Tokens {
    pub fn cached(&self) -> Option<i64> {
        let base = self.cache_read_observed_input_tokens;
        (base > 0).then(|| (self.cache_read_tokens as f64 / base as f64 * 100.).round() as i64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelUse {
    pub name: String,
    pub total: i64,
    /// Gateway tidak memberi jumlah permintaan per model per hari.
    pub requests: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct Usage {
    /// Tiga puluh hari berurutan sampai hari ini; hari kosong bernilai nol.
    pub days: Vec<(NaiveDate, Tokens)>,
    pub models: Vec<ModelUse>,
    by_day: Vec<(NaiveDate, ModelUse)>,
    pub total: i64,
    pub requests: i64,
    pub failed: i64,
    pub cached: Option<i64>,
    /// Bagian yang ditaksir karena penyedianya tidak melaporkan jumlahnya.
    pub estimated: i64,
}

pub const SPAN: usize = 30;

impl Usage {
    pub fn models_on(&self, day: NaiveDate) -> Vec<ModelUse> {
        merge(self.by_day.iter().filter(|(d, _)| *d == day).map(|(_, m)| m.clone()))
    }
}

/// Model yang sama dari dua penyedia dijadikan satu baris, terbesar dulu.
fn merge(rows: impl Iterator<Item = ModelUse>) -> Vec<ModelUse> {
    let mut out: Vec<ModelUse> = Vec::new();
    for row in rows.filter(|r| r.total > 0 || r.requests.unwrap_or(0) > 0) {
        match out.iter_mut().find(|m| m.name == row.name) {
            Some(same) => {
                same.total += row.total;
                same.requests = same.requests.zip(row.requests).map(|(a, b)| a + b);
            }
            None => out.push(row),
        }
    }
    out.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.name.cmp(&b.name)));
    out
}

pub fn usage(value: &Value) -> Result<Usage> {
    let int = |row: &Value, key: &str| row.get(key).and_then(Value::as_i64);
    let rows = |key: &str| value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let date = |row: &Value, key: &str| {
        row.get(key).and_then(Value::as_str).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
    };
    let end = date(value, "range_end").ok_or_else(|| anyhow!("range_end"))?;
    let known: Vec<(NaiveDate, Tokens)> =
        rows("days").iter().filter_map(|row| Some((date(row, "date")?, Tokens::deserialize(row).ok()?))).collect();
    let days = (0..SPAN as u64)
        .rev()
        .filter_map(|back| end.checked_sub_days(Days::new(back)))
        .map(|day| (day, known.iter().find(|(d, _)| *d == day).map(|(_, t)| *t).unwrap_or_default()))
        .collect();
    let model = |row: &Value| ModelUse {
        name: row.get("model").and_then(Value::as_str).map(|m| m.rsplit('/').next().unwrap_or(m)).filter(|m| !m.is_empty()).unwrap_or("?").to_string(),
        total: int(row, "total_tokens").unwrap_or(0),
        requests: int(row, "requests"),
    };
    Ok(Usage {
        days,
        models: merge(rows("providers_30d").iter().map(model)),
        by_day: rows("model_days_30d").iter().filter_map(|row| Some((date(row, "date")?, model(row)))).collect(),
        total: int(value, "total_tokens_30d").unwrap_or(0),
        requests: int(value, "requests_30d").unwrap_or(0),
        failed: int(value, "failed_requests_30d").unwrap_or(0),
        cached: value.get("cache_read_rate_30d").and_then(Value::as_f64).map(|r| (r * 100.).round() as i64),
        estimated: int(value, "estimated_tokens_30d").unwrap_or(0),
    })
}

/// "2,32 miliar", "539 juta", "45,2 ribu".
pub fn compact(n: i64) -> String {
    let n = n.max(0) as f64;
    // Batasnya sedikit di bawah, supaya 999.999 tidak jadi "1000 ribu".
    let (value, unit) = if n >= 999_500_000. {
        (n / 1e9, tr!(" miliar", "B"))
    } else if n >= 999_500. {
        (n / 1e6, tr!(" juta", "M"))
    } else if n >= 1_000. {
        (n / 1e3, tr!(" ribu", "K"))
    } else {
        return (n as i64).to_string();
    };
    let places = if value < 9.995 { 2 } else if value < 99.95 { 1 } else { 0 };
    let mut text = format!("{value:.places$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    format!("{}{unit}", if crate::lang::english() { text } else { text.replace('.', ",") })
}

/// Jarak garis bantu yang bulat, sehingga paling banyak ada empat garis.
pub fn scale(max: i64) -> (i64, i64) {
    let max = max.max(1);
    let mut unit = 1i64;
    loop {
        for step in [unit, unit * 2, unit * 5] {
            let lines = (max + step - 1) / step;
            if lines <= 4 {
                return (step, lines);
            }
        }
        unit *= 10;
    }
}

#[cfg(test)]
mod tests {
    use super::{body, compact, memory, scale, skills, usage, SPAN};
    use serde_json::json;

    #[test]
    fn usage_fills_empty_days_and_merges_models() {
        let row = |day: &str, model: &str, total: i64| json!({"date": day, "provider": "p", "model": model, "total_tokens": total, "requests": 2});
        let u = usage(&json!({
            "range_end": "2026-12-25", "total_tokens_30d": 60, "requests_30d": 5, "failed_requests_30d": 1, "cache_read_rate_30d": 0.944,
            "days": [
                {"date": "2026-12-25", "total_tokens": 40, "input_tokens": 30, "cache_read_tokens": 15, "cache_read_observed_input_tokens": 30},
                {"date": "2025-12-25", "total_tokens": 999},
            ],
            "providers_30d": [row("x", "a/kecil", 5), row("x", "a/besar", 20), row("x", "b/besar", 30)],
            "model_days_30d": [row("2026-12-25", "a/besar", 40), row("2026-12-24", "a/kecil", 5)],
        }))
        .unwrap();
        assert_eq!(u.days.len(), SPAN);
        assert_eq!(u.days[0].0.to_string(), "2026-11-26");
        assert_eq!(u.days[SPAN - 1].1.total_tokens, 40);
        assert_eq!(u.days[SPAN - 1].1.cached(), Some(50));
        assert_eq!(u.days[SPAN - 2].1.cached(), None);
        assert_eq!(u.days.iter().map(|(_, t)| t.total_tokens).sum::<i64>(), 40);
        assert_eq!((u.models[0].name.as_str(), u.models[0].total, u.models[0].requests), ("besar", 50, Some(4)));
        assert_eq!(u.models_on(u.days[SPAN - 1].0).len(), 1);
        assert_eq!(u.cached, Some(94));
        assert!(usage(&json!({})).is_err());
    }

    #[test]
    fn numbers_stay_short() {
        let shown: Vec<String> = [0, 999, 1_000, 45_210, 999_999, 539_122_694, 999_999_999, 2_319_262_190].into_iter().map(compact).collect();
        assert_eq!(shown, ["0", "999", "1 ribu", "45,2 ribu", "1 juta", "539 juta", "1 miliar", "2,32 miliar"]);
        assert_eq!(scale(539_122_694), (200_000_000, 3));
        assert_eq!(scale(400), (100, 4));
        assert_eq!(scale(0), (1, 1));
    }

    #[test]
    fn front_matter_is_skipped() {
        assert_eq!(body("---\nname: x\n---\n# Judul\n"), "# Judul\n");
        assert_eq!(body("# Judul\n---\nisi"), "# Judul\n---\nisi");
        assert_eq!(body("---\ntanpa penutup"), "---\ntanpa penutup");
    }

    #[test]
    fn memory_lists_core_then_wiki() {
        let dir = std::env::temp_dir().join(format!("nanobot-gpui-memori-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("memory/wiki")).unwrap();
        for (path, text) in [
            ("memory/MEMORY.md", "# Ingatan\n"),
            ("memory/history.jsonl", "{}"),
            ("memory/wiki/vps.md", "tanpa judul\nada Hiddify di sini"),
            ("memory/wiki/Agent.md", "# Agent"),
            ("memory/wiki/gambar.png", "x"),
        ] {
            std::fs::write(dir.join(path), text).unwrap();
        }
        let docs = memory(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(docs.iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["memory/MEMORY.md", "memory/wiki/Agent.md", "memory/wiki/vps.md"]);
        assert_eq!((docs[0].title.as_str(), docs[2].title.as_str()), ("Ingatan", "vps.md"));
        assert_eq!(docs[2].find("hiddify"), Some(Some("ada Hiddify di sini")));
        assert_eq!(docs[2].find("vps"), Some(None));
        assert_eq!(docs[2].find("tidak ada"), None);
        assert!(memory(&dir).is_err());
    }

    #[test]
    fn skills_are_sorted() {
        let list = skills(&json!({"skills": [{"name": "b"}, {"name": ""}, {"name": "A", "enabled": true}]}));
        assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["A", "b"]);
        assert!(list[0].enabled && !list[1].enabled);
    }
}
