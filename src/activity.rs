//! Turning tool and file-edit frames into the one grey line the transcript shows.
//!
//! The gateway sends the same call twice — a `start` with no result, then an
//! `end` with the observation — so the row for a call is written once and then
//! rewritten in place. Everything here is pure: the caller owns the row model.

use crate::protocol::{FileEditEntry, ToolEvent, Usage};

/// Arguments worth showing, in the order they are tried. A tool that names its
/// target with `path` should not be summarised by its `content`.
const ARG_KEYS: [&str; 8] = [
    "path",
    "file_path",
    "file",
    "command",
    "query",
    "pattern",
    "url",
    "prompt",
];

/// Longest argument summary kept before the tail is cut.
const ARG_LIMIT: usize = 56;

/// One line for a tool call: glyph, name, and the target it touched.
///
/// `start` is a promise, `end` is a fact, `error` is a failure. The glyph is the
/// only thing that distinguishes them at a glance, so it is never dropped.
pub fn tool_row(event: &ToolEvent) -> String {
    let glyph = match event.phase.as_str() {
        "end" => "✓",
        "error" => "×",
        _ => "►",
    };
    let name = if event.name.is_empty() { "tool" } else { event.name.as_str() };
    let mut row = format!("{glyph} {name}");
    if let Some(detail) = arg_summary(&event.arguments) {
        row.push(' ');
        row.push_str(&detail);
    }
    if let Some(error) = event.error.as_deref().map(first_line).filter(|line| !line.is_empty()) {
        row.push_str(" · ");
        row.push_str(&truncate(&error, ARG_LIMIT));
    }
    row
}

/// The most telling argument, shortened. `None` when the call has no arguments
/// worth naming, so the row stays `► tool` instead of trailing a brace.
pub fn arg_summary(arguments: &serde_json::Value) -> Option<String> {
    let object = arguments.as_object()?;
    for key in ARG_KEYS {
        let Some(value) = object.get(key) else { continue };
        let text = match value {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Null => continue,
            other => other.to_string(),
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        return Some(truncate(&short_path(text), ARG_LIMIT));
    }
    None
}

/// Keep the last two path components: the full path is noise in a one-liner.
fn short_path(text: &str) -> String {
    let looks_like_path = text.contains('\\') || text.contains('/');
    if !looks_like_path || text.contains(' ') {
        return text.to_string();
    }
    let parts: Vec<&str> = text.rsplit(['\\', '/']).filter(|part| !part.is_empty()).collect();
    match parts.len() {
        0 | 1 => text.to_string(),
        _ => format!("{}/{}", parts[1], parts[0]),
    }
}

/// One line for a file the agent wrote. The `end` phase carries the counts, so
/// the row says how much changed instead of only that something did.
pub fn edit_row(edit: &FileEditEntry) -> String {
    let path = if edit.path.is_empty() { "file" } else { edit.path.as_str() };
    if edit.phase != "end" {
        return format!("± {path} · menulis");
    }
    let verb = match edit.operation.as_deref() {
        Some("create") => "dibuat",
        Some("delete") => "dihapus",
        _ => "diubah",
    };
    format!("± {path} · {verb} +{} −{}", edit.added, edit.deleted)
}

/// The `+3 −0` tail a finished edit adds to its call row.
pub fn edit_suffix(edit: &FileEditEntry) -> String {
    if edit.phase != "end" {
        return String::new();
    }
    format!(" +{} −{}", edit.added, edit.deleted)
}

/// Split a unified diff into typed lines for the viewer.
///
/// The kind is what the viewer colours by, so it is decided here rather than in
/// the UI: `add`, `del`, `hunk`, `meta` (the `---`/`+++` header) or `ctx`.
pub fn diff_lines(text: &str) -> Vec<(String, String)> {
    // Kepala berkas hanya ada sebelum hunk pertama. Setelah itu `---` adalah
    // baris terhapus yang isinya diawali `--`, misalnya komentar SQL.
    let mut in_hunk = false;
    text.lines()
        .map(|line| {
            in_hunk |= line.starts_with("@@");
            let kind = if !in_hunk && (line.starts_with("+++") || line.starts_with("---")) {
                "meta"
            } else if line.starts_with("@@") {
                "hunk"
            } else if line.starts_with('+') {
                "add"
            } else if line.starts_with('-') {
                "del"
            } else {
                "ctx"
            };
            (kind.to_string(), line.to_string())
        })
        .collect()
}

/// The status line after a turn: what it cost, how long it took, how full the
/// context is. Empty when the gateway reported nothing, so the caller can keep
/// its own wording.
pub fn usage_line(usage: Option<&Usage>, latency_ms: Option<i64>, context_window: Option<i64>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(usage) = usage {
        if usage.total_tokens > 0 {
            parts.push(format!("{} token", thousands(usage.total_tokens)));
        }
        if usage.request_count > 1 {
            parts.push(format!("{} ronde", usage.request_count));
        }
        if let (Some(window), true) = (context_window, usage.context_tokens > 0) {
            if window > 0 {
                let percent = (usage.context_tokens as f64 / window as f64 * 100.0).round();
                parts.push(format!("konteks {percent:.0}%"));
            }
        }
    }
    if let Some(ms) = latency_ms.filter(|ms| *ms > 0) {
        parts.push(format!("{:.1}s", ms as f64 / 1000.0));
    }
    parts.join(" · ")
}

/// `46513` -> `46.5k`. Token counts are read at a glance, not audited.
fn thousands(value: i64) -> String {
    if value < 1000 {
        return value.to_string();
    }
    let thousands = value as f64 / 1000.0;
    if thousands < 100.0 {
        format!("{thousands:.1}k")
    } else {
        format!("{thousands:.0}k")
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_string()
}

/// Cut on a character boundary and mark the cut, so a long path never silently
/// looks complete.
fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit.saturating_sub(1)).collect();
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(phase: &str, name: &str, arguments: serde_json::Value) -> ToolEvent {
        ToolEvent {
            phase: phase.into(),
            name: name.into(),
            call_id: "call_1".into(),
            arguments,
            ..Default::default()
        }
    }

    #[test]
    fn start_row_names_the_target() {
        let row = tool_row(&event(
            "start",
            "write_file",
            json!({"path": "C:\\w\\evidence\\v14_project\\catatan.md", "content": "satu\ndua\ntiga\n"}),
        ));
        // The path is shortened to its last two parts; the content is ignored.
        assert_eq!(row, "► write_file v14_project/catatan.md");
    }

    #[test]
    fn end_row_keeps_the_same_shape() {
        let row = tool_row(&event("end", "read_file", json!({"path": "C:/w/catatan.md"})));
        assert_eq!(row, "✓ read_file w/catatan.md");
    }

    #[test]
    fn error_row_carries_the_first_line_of_the_error() {
        let mut failed = event("error", "exec", json!({"command": "ping -n 45 127.0.0.1"}));
        failed.error = Some("timeout\nsecond line".into());
        assert_eq!(tool_row(&failed), "× exec ping -n 45 127.0.0.1 · timeout");
    }

    #[test]
    fn a_call_without_arguments_stays_bare() {
        assert_eq!(tool_row(&event("start", "list_dir", json!({}))), "► list_dir");
        // A null argument is not a target.
        assert_eq!(tool_row(&event("start", "x", json!({"path": null}))), "► x");
    }

    #[test]
    fn long_arguments_are_cut_and_marked() {
        let long = "a".repeat(200);
        let row = tool_row(&event("start", "search", json!({"query": long})));
        assert!(row.ends_with('…'), "row was {row}");
        // "► search " is nine characters, then the cut argument.
        assert!(row.chars().count() <= 9 + ARG_LIMIT, "row was {row}");
    }

    #[test]
    fn edit_rows_report_the_change() {
        let mut edit = FileEditEntry {
            path: "catatan.md".into(),
            phase: "end".into(),
            added: 3,
            deleted: 0,
            operation: Some("create".into()),
            ..Default::default()
        };
        assert_eq!(edit_row(&edit), "± catatan.md · dibuat +3 −0");
        assert_eq!(edit_suffix(&edit), " +3 −0");

        edit.operation = None;
        edit.added = 2;
        edit.deleted = 5;
        assert_eq!(edit_row(&edit), "± catatan.md · diubah +2 −5");

        // The start phase has no counts yet, so it must not claim any.
        edit.phase = "start".into();
        assert_eq!(edit_row(&edit), "± catatan.md · menulis");
        assert!(edit_suffix(&edit).is_empty());
    }

    #[test]
    fn a_deleted_line_starting_with_dashes_is_not_a_header() {
        let lines = diff_lines("--- a.sql\n+++ a.sql\n@@ -1 +1 @@\n--- lama\n+-- baru");
        let kinds: Vec<&str> = lines.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(kinds, ["meta", "meta", "hunk", "del", "add"]);
    }

    #[test]
    fn diff_lines_are_typed_for_colouring() {
        let text = "--- catatan.md\n+++ catatan.md\n@@ -0,0 +1,3 @@\n+satu\n-dua\n tiga";
        let lines = diff_lines(text);
        let kinds: Vec<&str> = lines.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(kinds, ["meta", "meta", "hunk", "add", "del", "ctx"]);
        assert_eq!(lines[3].1, "+satu");
    }

    #[test]
    fn usage_line_reads_like_a_footer() {
        let usage = Usage {
            total_tokens: 46513,
            context_tokens: 15552,
            request_count: 3,
            ..Default::default()
        };
        assert_eq!(
            usage_line(Some(&usage), Some(5044), Some(131072)),
            "46.5k token · 3 ronde · konteks 12% · 5.0s"
        );
    }

    #[test]
    fn usage_line_is_empty_without_numbers() {
        assert_eq!(usage_line(None, None, None), "");
        // A single round is not worth a word.
        let usage = Usage { total_tokens: 900, request_count: 1, ..Default::default() };
        assert_eq!(usage_line(Some(&usage), None, None), "900 token");
    }

    #[test]
    fn thousands_switches_scale() {
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1.0k");
        assert_eq!(thousands(46513), "46.5k");
        assert_eq!(thousands(131072), "131k");
    }
}
