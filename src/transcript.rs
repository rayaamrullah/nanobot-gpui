//! Percakapan sebagai daftar blok, dilipat dari event gateway.
//!
//! Satu giliran agent bisa mengirim ratusan event: tool call, edit berkas, dan
//! potongan teks pendek di antaranya. Yang ingin dibaca orang cuma pertanyaan
//! dan jawabannya, jadi semua proses masuk ke satu blok [`Steps`].
//!
//! Riwayat dan siaran langsung lewat jalur yang sama ([`Transcript::apply`]),
//! supaya sesi yang dibuka ulang terlihat persis seperti saat berlangsung.

use crate::activity;
use crate::protocol::{FileEditEntry, InboundEvent, Media, ToolEvent};

/// Teks sebelum tool call dianggap narasi proses kalau sependek ini. Teks yang
/// lebih panjang kemungkinan besar isi jawaban, jadi tetap tampil.
const NARRATION_LIMIT: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Running,
    Done,
    Failed,
}

/// Nama tool semu untuk penalaran model.
const THOUGHT: &str = "\u{1}penalaran";

#[derive(Debug, Clone)]
pub struct Step {
    pub call_id: String,
    /// Nama tool. Kosong berarti narasi.
    pub tool: String,
    pub text: String,
    pub state: StepState,
    pub added: i64,
    pub deleted: i64,
    pub diff: Option<String>,
    pub error: Option<String>,
    /// Berkas yang dibaca atau ditulis langkah ini.
    pub file: Option<String>,
    pub open: bool,
}

impl Step {
    pub fn is_narration(&self) -> bool {
        self.tool.is_empty()
    }

    pub fn is_thought(&self) -> bool {
        self.tool == THOUGHT
    }
}

#[derive(Debug, Clone, Default)]
pub struct Steps {
    pub items: Vec<Step>,
    pub open: bool,
    pub running: bool,
    pub latency_ms: Option<i64>,
}

impl Steps {
    pub fn tool_count(&self) -> usize {
        self.items.iter().filter(|s| !s.is_narration() && !s.is_thought()).count()
    }

    pub fn failed_count(&self) -> usize {
        self.items.iter().filter(|s| s.state == StepState::Failed).count()
    }
}

#[derive(Debug, Clone)]
pub enum Block {
    User { text: String, media: Vec<Media>, source: Option<String> },
    /// Berkas yang dikirim agent.
    Files(Vec<Media>),
    Steps(Steps),
    Answer { text: String, streaming: bool },
    Notice(String),
}

/// Bagian mana yang perlu digambar ulang.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    None,
    /// Teks ini ditambahkan ke blok jawaban terakhir.
    Append(String),
    /// Blok mulai indeks ini berubah, bertambah, atau hilang.
    From(usize),
}

/// Seberapa penuh konteks model pada panggilan terakhir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUse {
    pub tokens: i64,
    /// 0 kalau gateway tidak menyebutkannya.
    pub window: i64,
    pub cached_percent: Option<i64>,
}

/// Identitas pesan menurut gateway; pesan lama belum punya `input_id`.
fn source_of(event: &InboundEvent) -> Option<String> {
    let InboundEvent::UserMessage { input_id, turn_id, projection_id, .. } = event else { return None };
    let given = |id: &Option<String>| id.clone().filter(|id| !id.is_empty());
    given(input_id).or_else(|| given(turn_id).map(|t| format!("user:{t}"))).or_else(|| given(projection_id))
}

/// Kenapa teks ini tidak bisa dikirim sebagai suntingan. Aturannya milik gateway.
pub fn edit_refusal(text: &str) -> Option<&'static str> {
    if text.trim_start().starts_with(['/', '!']) {
        return Some(tr!("Perintah tidak bisa dipakai saat mengedit. Kirim sebagai pesan baru.", "Commands cannot be used while editing. Send it as a new message."));
    }
    let mention = text.split_whitespace().any(|w| {
        w.strip_prefix('@').and_then(|w| w.chars().next()).is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
    });
    if mention {
        return Some(tr!("Sebutan dengan @ tidak bisa dipakai saat mengedit. Kirim sebagai pesan baru.", "@ mentions cannot be used while editing. Send it as a new message."));
    }
    text.starts_with("> [!QUOTE]").then_some(tr!("Pesan berisi kutipan tidak bisa diedit.", "Messages with a quote cannot be edited."))
}

#[derive(Debug, Default)]
pub struct Transcript {
    pub context: Option<ContextUse>,
    pub blocks: Vec<Block>,
    /// Blok pertama milik giliran agent yang sedang berjalan.
    turn_start: usize,
}

impl Transcript {
    pub fn from_events(events: &[InboundEvent], active: bool) -> Self {
        let mut out = Self::default();
        for event in events {
            match event {
                // Di riwayat tidak ada gema: tiap pesan dihitung, juga yang kembar,
                // karena titik cabang ditentukan dari jumlah pesan.
                InboundEvent::UserMessage { text, media_urls, .. } => {
                    out.push_user(text, media_urls.clone(), source_of(event));
                }
                _ => {
                    out.apply(event);
                }
            }
        }
        if !active {
            out.settle();
        }
        out
    }

    /// Riwayat aplikasi chat tidak punya penanda akhir giliran. Di sana pesan
    /// tanpa `kind` selalu jawaban jadi, jadi giliran ditutup di situ; kalau
    /// tidak, pesan pendek yang beruntun terlipat ke dalam langkah berikutnya.
    pub fn from_channel(events: &[InboundEvent], active: bool) -> Self {
        let mut out = Self::default();
        for chunk in events.split_inclusive(|e| {
            matches!(e, InboundEvent::Message { kind: None, text, tool_events, .. } if !text.trim().is_empty() && tool_events.is_empty())
        }) {
            out.append(Self::from_events(chunk, false));
        }
        if active {
            out.turn_start = out.blocks.iter().rposition(|b| matches!(b, Block::User { .. })).map_or(out.blocks.len(), |i| i + 1);
        }
        out
    }

    fn append(&mut self, next: Self) {
        self.context = next.context.or(self.context);
        self.blocks.extend(next.blocks);
        self.turn_start = self.blocks.len();
    }

    /// Sisipkan halaman yang lebih lama di depan; hasilnya jumlah blok baru.
    pub fn prepend(&mut self, mut older: Transcript) -> usize {
        // Batas halaman bisa jatuh di tengah satu rangkaian langkah.
        if let (Some(Block::Steps(_)), Some(Block::Steps(new))) = (older.blocks.last(), self.blocks.first_mut()) {
            if let Some(Block::Steps(old)) = older.blocks.pop() {
                new.items.splice(0..0, old.items);
            }
        }
        self.context = self.context.or(older.context);
        let added = older.blocks.len();
        self.blocks.splice(0..0, older.blocks);
        self.turn_start += added;
        added
    }

    /// Untuk mencabangkan setelah blok ini: pesan pengguna terakhir sampai di
    /// situ, dan berapa pesan pengguna sesudahnya.
    pub fn fork_point(&self, index: usize) -> (Option<String>, usize) {
        let user = |b: &Block| match b {
            Block::User { text, .. } => Some(text.clone()),
            _ => None,
        };
        let split = (index + 1).min(self.blocks.len());
        (self.blocks[..split].iter().rev().find_map(user), self.blocks[split..].iter().filter_map(user).count())
    }

    /// Jawaban penutup sebuah giliran, bukan teks di tengah pekerjaan.
    pub fn closes_turn(&self, index: usize) -> bool {
        matches!(self.blocks.get(index + 1), None | Some(Block::User { .. }))
    }

    pub fn push_user(&mut self, text: &str, media: Vec<Media>, source: Option<String>) -> Change {
        self.settle();
        self.blocks.push(Block::User { text: text.to_string(), media, source });
        self.turn_start = self.blocks.len();
        Change::From(self.blocks.len().saturating_sub(2))
    }

    pub fn push_notice(&mut self, text: &str) -> Change {
        self.blocks.push(Block::Notice(text.to_string()));
        Change::From(self.blocks.len() - 1)
    }

    pub fn apply(&mut self, event: &InboundEvent) -> Change {
        match event {
            // Pesan yang dikirim dari sini baru punya identitas setelah diterima.
            InboundEvent::MessageAccepted { turn_id, .. } if !turn_id.is_empty() => {
                if let Some(Block::User { source: source @ None, .. }) = self.blocks.last_mut() {
                    *source = Some(format!("user:{turn_id}"));
                }
                Change::None
            }
            InboundEvent::UserMessage { text, media_urls, .. } if !text.trim().is_empty() || !media_urls.is_empty() => {
                // Pesan yang dikirim dari sini sudah ditampilkan lebih dulu.
                if self.turn_start == self.blocks.len() {
                    let at = self.blocks.len().saturating_sub(1);
                    if let Some(Block::User { text: last, media, source }) = self.blocks.last_mut() {
                        if last.trim() == text.trim() && media.len() == media_urls.len() {
                            *source = source_of(event).or(source.take());
                            if media_urls.is_empty() {
                                return Change::None;
                            }
                            // Gema membawa alamat berkas yang tadi belum ada.
                            *media = media_urls.clone();
                            return Change::From(at);
                        }
                    }
                }
                self.push_user(text, media_urls.clone(), source_of(event))
            }
            InboundEvent::Delta { text, .. } if !text.is_empty() => {
                if let Some(Block::Answer { text: old, streaming: true }) = self.blocks.last_mut() {
                    old.push_str(text);
                    return Change::Append(text.clone());
                }
                self.blocks.push(Block::Answer { text: text.clone(), streaming: true });
                Change::From(self.blocks.len() - 1)
            }
            InboundEvent::ReasoningDelta { text, .. } if !text.is_empty() => Change::From(self.think(text, false)),
            InboundEvent::ReasoningEnd { text, .. } => self.end_thought(text.as_deref()),
            InboundEvent::StreamEnd { text, .. } => self.finish_answer(text.as_deref()),
            InboundEvent::Message { text, kind, media_urls, .. } if !media_urls.is_empty() => {
                let first = match kind.as_deref().unwrap_or("") {
                    "" if !text.trim().is_empty() => match self.finish_answer(Some(text)) {
                        Change::From(first) => first,
                        _ => self.blocks.len(),
                    },
                    _ => self.blocks.len(),
                };
                self.blocks.push(Block::Files(media_urls.clone()));
                Change::From(first)
            }
            // Balasan perintah bukan narasi agent, jadi tidak boleh terlipat ke
            // langkah yang masih berjalan.
            InboundEvent::Message { text, kind: None, side_channel: true, render_as, .. } if !text.trim().is_empty() => {
                let text = if render_as.as_deref() == Some("text") { plain(text) } else { broken(text) };
                self.blocks.push(Block::Answer { text, streaming: false });
                self.turn_start = self.blocks.len();
                Change::From(self.blocks.len() - 1)
            }
            InboundEvent::Message { text, kind, tool_events, render_as, .. } => {
                if !tool_events.is_empty() {
                    let mut first = self.blocks.len();
                    for event in tool_events {
                        first = first.min(self.tool(event));
                    }
                    return Change::From(first);
                }
                match kind.as_deref().unwrap_or("") {
                    "" if !text.trim().is_empty() && render_as.as_deref() == Some("text") => self.finish_answer(Some(&plain(text))),
                    "" if !text.trim().is_empty() => self.finish_answer(Some(text)),
                    "reasoning" => self.end_thought(Some(text)),
                    _ => Change::None,
                }
            }
            InboundEvent::FileEdit { edits, .. } if !edits.is_empty() => {
                let mut first = self.blocks.len();
                for edit in edits {
                    first = first.min(self.edit(edit));
                }
                Change::From(first)
            }
            InboundEvent::TurnEnd { outcome, failure_message, latency_ms, usage, context_window_tokens, .. } => {
                if let Some(usage) = usage.as_ref().filter(|u| u.context_tokens > 0) {
                    self.context = Some(ContextUse {
                        tokens: usage.context_tokens,
                        window: context_window_tokens.unwrap_or(0),
                        cached_percent: (usage.prompt_tokens > 0)
                            .then(|| (usage.cached_tokens * 100 / usage.prompt_tokens).clamp(0, 100)),
                    });
                }
                let start = self.turn_start;
                self.end_turn(*latency_ms);
                match outcome.as_deref() {
                    Some("failed") | Some("error") => {
                        let message = failure_message.as_deref().map(str::trim).unwrap_or("");
                        self.push_notice(if message.is_empty() {
                            tr!("Giliran ini gagal. Kirim ulang pesannya untuk mencoba lagi.", "This turn failed. Send the message again to retry.")
                        } else {
                            message
                        });
                    }
                    Some("cancelled") => {
                        self.push_notice(tr!("Dihentikan.", "Stopped."));
                    }
                    _ => {}
                }
                self.turn_start = self.blocks.len();
                Change::From(start)
            }
            _ => Change::None,
        }
    }

    fn finish_answer(&mut self, text: Option<&str>) -> Change {
        let given = text.filter(|t| !t.trim().is_empty());
        if let Some(Block::Answer { text: old, streaming }) = self.blocks.last_mut() {
            if *streaming {
                *streaming = false;
                if let Some(new) = given {
                    *old = new.to_string();
                }
                if old.trim().is_empty() {
                    self.blocks.pop();
                }
                return Change::From(self.blocks.len().saturating_sub(1));
            }
            // `message` penutup kadang mengulang `stream_end` sebelumnya.
            if given.is_some_and(|new| new.trim() == old.trim()) {
                return Change::None;
            }
        }
        match given {
            Some(new) => {
                self.blocks.push(Block::Answer { text: new.to_string(), streaming: false });
                Change::From(self.blocks.len() - 1)
            }
            None => Change::None,
        }
    }

    /// Blok langkah yang aktif. Narasi pendek di ujung ikut masuk ke dalamnya.
    fn steps(&mut self) -> usize {
        let mut narration = Vec::new();
        while self.blocks.len() > self.turn_start {
            match self.blocks.last() {
                Some(Block::Answer { text, .. }) if text.chars().count() <= NARRATION_LIMIT => {
                    if let Some(Block::Answer { text, .. }) = self.blocks.pop() {
                        narration.push(text);
                    }
                }
                _ => break,
            }
        }
        let reuse = self.blocks.len() > self.turn_start
            && matches!(self.blocks.last(), Some(Block::Steps(_)));
        if !reuse {
            self.blocks.push(Block::Steps(Steps { running: true, ..Default::default() }));
        }
        let index = self.blocks.len() - 1;
        if let Block::Steps(steps) = &mut self.blocks[index] {
            steps.running = true;
            for text in narration.into_iter().rev().filter(|t| !t.trim().is_empty()) {
                steps.items.push(Step {
                    call_id: String::new(),
                    tool: String::new(),
                    text: text.trim().to_string(),
                    state: StepState::Done,
                    added: 0,
                    deleted: 0,
                    diff: None,
                    error: None,
                    file: None,
                    open: false,
                });
            }
        }
        index
    }

    /// Penalaran yang masih ditulis, atau langkah baru untuknya.
    fn think(&mut self, text: &str, whole: bool) -> usize {
        let open = match self.blocks.last() {
            Some(Block::Steps(steps)) if self.blocks.len() > self.turn_start => {
                steps.items.last().is_some_and(|s| s.is_thought() && s.state == StepState::Running)
            }
            _ => false,
        };
        let index = if open { self.blocks.len() - 1 } else { self.step("", THOUGHT).0 };
        if let Block::Steps(Steps { items, .. }) = &mut self.blocks[index] {
            if let Some(step) = items.last_mut() {
                if whole {
                    step.text = text.trim().to_string();
                } else {
                    step.text.push_str(text);
                }
            }
        }
        index
    }

    fn end_thought(&mut self, text: Option<&str>) -> Change {
        let running = match self.blocks.last() {
            Some(Block::Steps(steps)) => steps.items.last().is_some_and(|s| s.is_thought() && s.state == StepState::Running),
            _ => false,
        };
        let given = text.filter(|t| !t.trim().is_empty());
        let index = match given {
            Some(text) => self.think(text, true),
            None if running => self.blocks.len() - 1,
            None => return Change::None,
        };
        if let Block::Steps(steps) = &mut self.blocks[index] {
            if let Some(step) = steps.items.last_mut() {
                step.state = StepState::Done;
            }
        }
        Change::From(index)
    }

    /// Langkah dengan `call_id` ini di giliran sekarang, dibuat kalau belum ada.
    fn step(&mut self, call_id: &str, tool: &str) -> (usize, &mut Step) {
        let mut found = None;
        if !call_id.is_empty() {
            for (b, block) in self.blocks.iter().enumerate().skip(self.turn_start) {
                if let Block::Steps(steps) = block {
                    if let Some(s) = steps.items.iter().position(|s| s.call_id == call_id) {
                        found = Some((b, s));
                    }
                }
            }
        }
        let (b, s) = found.unwrap_or_else(|| {
            let b = self.steps();
            let Block::Steps(steps) = &mut self.blocks[b] else { unreachable!() };
            steps.items.push(Step {
                call_id: call_id.to_string(),
                tool: if tool.is_empty() { "tool".into() } else { tool.to_string() },
                text: String::new(),
                state: StepState::Running,
                added: 0,
                deleted: 0,
                diff: None,
                error: None,
                file: None,
                open: false,
            });
            (b, steps.items.len() - 1)
        });
        let Block::Steps(steps) = &mut self.blocks[b] else { unreachable!() };
        (b, &mut steps.items[s])
    }

    fn tool(&mut self, event: &ToolEvent) -> usize {
        let (index, step) = self.step(&event.call_id, &event.name);
        if let Some(summary) = activity::arg_summary(&event.arguments) {
            step.text = summary.lines().next().unwrap_or("").to_string();
        }
        if matches!(event.name.as_str(), "read_file" | "write_file" | "edit_file") {
            if let Some(path) = event.arguments.get("path").and_then(|p| p.as_str()).filter(|p| !p.is_empty()) {
                step.file = Some(path.to_string());
            }
        }
        step.state = match event.phase.as_str() {
            "end" => StepState::Done,
            "error" => StepState::Failed,
            _ => step.state,
        };
        if let Some(error) = event.error.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
            step.state = StepState::Failed;
            step.error = Some(error.lines().take(12).collect::<Vec<_>>().join("\n"));
        }
        index
    }

    fn edit(&mut self, edit: &FileEditEntry) -> usize {
        let (index, step) = self.step(&edit.call_id, &edit.tool);
        if !edit.path.is_empty() {
            step.text = edit.path.clone();
            step.file = Some(edit.absolute_path.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| edit.path.clone()));
        }
        if edit.phase == "end" {
            step.added = edit.added;
            step.deleted = edit.deleted;
            if step.state == StepState::Running {
                step.state = StepState::Done;
            }
            if let Some(diff) = edit.diff.as_ref().filter(|d| !d.text.trim().is_empty()) {
                step.diff = Some(diff.text.clone());
            }
        }
        index
    }

    fn end_turn(&mut self, latency_ms: Option<i64>) {
        let start = self.turn_start.min(self.blocks.len());
        let mut last_steps = None;
        for (index, block) in self.blocks.iter_mut().enumerate().skip(start) {
            match block {
                Block::Steps(steps) => {
                    steps.running = false;
                    for step in &mut steps.items {
                        if step.state == StepState::Running {
                            step.state = StepState::Done;
                        }
                    }
                    last_steps = Some(index);
                }
                Block::Answer { streaming, .. } => *streaming = false,
                _ => {}
            }
        }
        if let Some(index) = last_steps {
            let mut promoted = None;
            if let Block::Steps(steps) = &mut self.blocks[index] {
                steps.latency_ms = latency_ms.or(steps.latency_ms);
            }
            // Giliran tanpa jawaban penutup: kalimat terakhir agent jadi jawabannya.
            if index + 1 == self.blocks.len() {
                if let Block::Steps(steps) = &mut self.blocks[index] {
                    if let Some(at) = steps.items.iter().rposition(Step::is_narration) {
                        promoted = Some(steps.items.remove(at).text);
                    }
                }
            }
            if let Some(text) = promoted {
                self.blocks.push(Block::Answer { text, streaming: false });
            }
        }
    }

    /// Giliran yang terputus tidak boleh terlihat berjalan selamanya.
    pub fn settle(&mut self) {
        self.end_turn(None);
        self.turn_start = self.blocks.len();
    }
}

/// Teks polos dalam markdown: tiap baris tetap barisnya sendiri.
fn plain(text: &str) -> String {
    broken(&text.replace('<', "\\<"))
}

/// Ganti baris yang tetap terlihat; blok kode dibiarkan apa adanya.
fn broken(text: &str) -> String {
    if text.contains("```") {
        return text.to_string();
    }
    text.trim_end().lines().collect::<Vec<_>>().join("  \n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(value: serde_json::Value) -> InboundEvent {
        serde_json::from_value(value).unwrap()
    }
    fn user(t: &str) -> InboundEvent {
        ev(json!({"event":"user_message","text":t}))
    }
    fn end(t: &str) -> InboundEvent {
        ev(json!({"event":"stream_end","text":t}))
    }
    #[test]
    fn thoughts_stream_into_one_step_and_match_history() {
        let mut live = Transcript::default();
        live.push_user("a", vec![], None);
        live.apply(&ev(json!({"event":"reasoning_delta","text":"satu "})));
        live.apply(&ev(json!({"event":"reasoning_delta","text":"dua"})));
        live.apply(&ev(json!({"event":"reasoning_end"})));
        live.apply(&end("jawab"));
        live.apply(&ev(json!({"event":"turn_end"})));
        let stored = Transcript::from_events(
            &[user("a"), ev(json!({"event":"reasoning_end","text":"satu dua"})), end("jawab"), ev(json!({"event":"turn_end"}))],
            false,
        );
        for t in [&live, &stored] {
            assert_eq!(t.blocks.len(), 3);
            let Block::Steps(steps) = &t.blocks[1] else { panic!() };
            assert_eq!((steps.items.len(), steps.tool_count()), (1, 0));
            assert_eq!((steps.items[0].text.as_str(), steps.items[0].state), ("satu dua", StepState::Done));
            assert!(matches!(&t.blocks[2], Block::Answer { text, .. } if text == "jawab"));
        }
    }

    #[test]
    fn an_empty_thought_leaves_no_trace() {
        let mut t = Transcript::default();
        t.push_user("a", vec![], None);
        t.apply(&ev(json!({"event":"reasoning_end"})));
        assert_eq!(t.blocks.len(), 1);
    }

    fn tool(id: &str, phase: &str) -> InboundEvent {
        ev(json!({"event":"message","kind":"tool_hint","text":"","tool_events":[
            {"phase":phase,"call_id":id,"name":"exec","arguments":{"command":"dir"}}]}))
    }
    fn done() -> InboundEvent {
        ev(json!({"event":"turn_end","outcome":"completed","latency_ms":4200}))
    }
    fn shape(t: &Transcript) -> String {
        t.blocks.iter().map(|b| match b {
            Block::User { .. } => 'U', Block::Files(_) => 'F', Block::Steps(_) => 'S', Block::Answer { .. } => 'A', Block::Notice(_) => 'N',
        }).collect()
    }

    #[test]
    fn narration_folds_into_one_steps_block() {
        let t = Transcript::from_events(&[
            user("cek"), end("Aku lihat dulu."), tool("1", "start"), tool("1", "end"),
            end("Lanjut."), tool("2", "start"), tool("2", "end"), end("Selesai, ada tiga."), done(),
        ], false);
        assert_eq!(shape(&t), "USA");
        let Block::Steps(s) = &t.blocks[1] else { panic!() };
        assert_eq!((s.items.len(), s.tool_count(), s.running, s.latency_ms), (4, 2, false, Some(4200)));
        assert!(matches!(&t.blocks[2], Block::Answer { text, .. } if text == "Selesai, ada tiga."));
    }

    #[test]
    fn long_text_before_a_tool_stays_visible() {
        let t = Transcript::from_events(&[user("x"), end(&"isi ".repeat(200)), tool("1", "end"), end("ok"), done()], false);
        assert_eq!(shape(&t), "UASA");
    }

    #[test]
    fn turn_without_closing_answer_promotes_last_narration() {
        let t = Transcript::from_events(&[user("x"), end("Sudah kusimpan."), tool("1", "end"), done()], false);
        assert_eq!(shape(&t), "USA");
    }

    #[test]
    fn deltas_append_and_final_message_does_not_duplicate() {
        let mut t = Transcript::default();
        t.push_user("halo", Vec::new(), None);
        assert_eq!(t.apply(&user("halo")), Change::None);
        assert_eq!(t.apply(&ev(json!({"event":"delta","text":"ha"}))), Change::From(1));
        assert_eq!(t.apply(&ev(json!({"event":"delta","text":"i"}))), Change::Append("i".into()));
        t.apply(&end("hai"));
        assert_eq!(t.apply(&ev(json!({"event":"message","text":"hai"}))), Change::None);
        t.apply(&done());
        assert_eq!(shape(&t), "UA");
    }

    #[test]
    fn steps_never_cross_turns() {
        let t = Transcript::from_events(&[user("a"), tool("1", "end"), done(), user("b"), tool("1", "end"), end("ok"), done()], false);
        assert_eq!(shape(&t), "USUSA");
    }

    #[test]
    fn failure_and_interruption_stop_running() {
        let t = Transcript::from_events(&[user("a"), tool("1", "start"),
            ev(json!({"event":"turn_end","outcome":"failed","failure_message":"kuota habis"}))], true);
        assert_eq!(shape(&t), "USN");
        let cut = Transcript::from_events(&[user("a"), tool("1", "start")], false);
        assert!(matches!(&cut.blocks[1], Block::Steps(s) if !s.running));
    }

    #[test]
    fn edit_attaches_to_its_call() {
        let t = Transcript::from_events(&[user("a"), tool("7", "start"),
            ev(json!({"event":"file_edit","edits":[{"call_id":"7","tool":"edit_file","path":"a.md","phase":"end","added":3,"deleted":1,"diff":{"text":"+x"}}]})),
            tool("7", "end"), end("ok"), done()], false);
        let Block::Steps(s) = &t.blocks[1] else { panic!() };
        assert_eq!((s.items.len(), s.items[0].added, s.items[0].deleted), (1, 3, 1));
        assert!(s.items[0].diff.is_some());
    }

    #[test]
    fn older_page_goes_in_front_and_joins_split_steps() {
        let mut now = Transcript::from_events(&[tool("2", "end"), end("beres"), done()], false);
        let older = Transcript::from_events(&[user("halo"), tool("1", "end")], false);
        assert_eq!(now.prepend(older), 1);
        assert_eq!(now.blocks.len(), 3);
        let Block::Steps(steps) = &now.blocks[1] else { panic!() };
        assert_eq!(steps.items.len(), 2);
        assert_eq!(now.turn_start, now.blocks.len());
    }

    #[test]
    fn channel_messages_without_turn_ends_stay_visible() {
        let note = |t: &str| ev(json!({"event":"message","text":t}));
        let t = Transcript::from_channel(&[note("cadangan ok"), tool("1", "end"), note("tidak berubah"), note("tidak berubah")], false);
        let shown = t.blocks.iter().filter(|b| matches!(b, Block::Answer { .. })).count();
        assert_eq!((shown, t.blocks.len()), (3, 4));
    }

    #[test]
    fn fork_point_counts_repeated_messages() {
        let t = Transcript::from_events(&[user("lanjut"), user("lanjut"), end("ok"), done(), user("lagi")], false);
        assert_eq!(t.fork_point(2), (Some("lanjut".into()), 1));
        assert!(t.closes_turn(2));
        assert_eq!(t.fork_point(9), (Some("lagi".into()), 0));
    }

    #[test]
    fn echo_fills_in_attachment_urls() {
        let media = |url: &str| Media { kind: "image".into(), name: "a.png".into(), url: url.into() };
        let mut t = Transcript::default();
        t.push_user("", vec![media("")], None);
        let echo = ev(json!({"event":"user_message","text":"","media_urls":[{"kind":"image","name":"a.png","url":"/api/media/x/y"}]}));
        assert_eq!(t.apply(&echo), Change::From(0));
        assert_eq!(t.blocks.len(), 1);
        assert!(matches!(&t.blocks[0], Block::User { media: m, .. } if m[0] == media("/api/media/x/y")));
    }

    #[test]
    fn files_from_the_agent_follow_its_text() {
        let t = Transcript::from_events(
            &[user("kirim"), ev(json!({"event":"message","text":"ini","media_urls":[{"kind":"file","name":"a.pdf"}]})), done()],
            false,
        );
        assert_eq!(t.blocks.len(), 3);
        assert!(matches!(t.blocks[2], Block::Files(_)));
    }

    #[test]
    fn context_use_comes_from_the_last_turn() {
        let end = ev(json!({"event":"turn_end","usage":{"prompt_tokens":200,"cached_tokens":150,"context_tokens":90},"context_window_tokens":1000}));
        let mut t = Transcript::from_events(&[user("a"), end], false);
        let want = Some(ContextUse { tokens: 90, window: 1000, cached_percent: Some(75) });
        assert_eq!(t.context, want);
        t.prepend(Transcript::default());
        assert_eq!(t.context, want);
    }

    #[test]
    fn a_user_message_knows_how_the_gateway_calls_it() {
        let id = |t: &Transcript| match t.blocks.last() { Some(Block::User { source, .. }) => source.clone(), _ => None };
        let mut t = Transcript::default();
        t.push_user("halo", Vec::new(), None);
        assert_eq!(id(&t), None);
        t.apply(&ev(json!({"event":"message_accepted","turn_id":"t1"})));
        assert_eq!(id(&t).as_deref(), Some("user:t1"));
        for (event, want) in [
            (json!({"event":"user_message","text":"a","input_id":"user:x","projection_id":"p"}), "user:x"),
            (json!({"event":"user_message","text":"a","turn_id":"y","projection_id":"p"}), "user:y"),
            (json!({"event":"user_message","text":"a","projection_id":"p"}), "p"),
        ] {
            assert_eq!(id(&Transcript::from_events(&[ev(event)], false)).as_deref(), Some(want));
        }
    }

    #[test]
    fn edits_the_gateway_would_refuse_are_caught_first() {
        assert!(edit_refusal("/model").is_some());
        assert!(edit_refusal("tanya @aljam3 dulu").is_some());
        assert!(edit_refusal("surel a@b.id tidak masalah").is_none());
        assert!(edit_refusal("harga @ 5000").is_none());
    }

    #[test]
    fn command_replies_keep_their_lines() {
        let event = ev(json!({"event":"message","text":"Model: a\nTugas: <0>","side_channel":true,"render_as":"text"}));
        assert!(matches!(&event, InboundEvent::Message { side_channel: true, .. }));
        let shown = Transcript::from_events(&[event], false);
        assert!(matches!(&shown.blocks[..], [Block::Answer { text, .. }] if text == "Model: a  \nTugas: \\<0>"));
    }

    #[test]
    fn command_replies_stay_out_of_running_steps() {
        let status = ev(json!({"event":"message","text":"Tasks: 1\nUptime: 2","side_channel":true}));
        let t = Transcript::from_events(&[user("a"), tool("1", "start"), user("/status"), status, tool("1", "end"), end("ok"), done()], false);
        assert_eq!(shape(&t), "USUASA");
        assert!(matches!(&t.blocks[3], Block::Answer { text, .. } if text == "Tasks: 1  \nUptime: 2"));
    }
}
