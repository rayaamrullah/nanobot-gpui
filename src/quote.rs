//! Balasan ke pesan lain. Disimpan di dalam isi pesan dengan bentuk yang sama
//! seperti WebUI, jadi tetap terlihat di riwayat kedua aplikasi:
//!
//! ```text
//! > [!QUOTE]
//! > potongan pesan
//!
//! isi balasan
//! ```
//!
//! Kalau lebih dari satu, atau membalas pesan sendiri, tiap potongan diawali
//! nama penulisnya supaya agent tahu siapa yang bicara. Balasan ganda juga
//! bernomor, sama seperti di layar: "yang kedua" berarti sama bagi keduanya.

const HEAD: &str = "> [!QUOTE]\n";
// WebUI menampilkan kutipan apa adanya, jadi tanpa tanda markdown.
const AGENT: &str = "nanobot:";
const USER: &str = "User:";

/// Batas satu potongan yang dipilih, dan pesan utuh yang dibalas.
const PICKED: usize = 4000;
const WHOLE: usize = 1500;
/// Batas semua balasan dalam satu pesan.
const TOTAL: usize = 12_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    /// Pesan yang dibalas ditulis pengguna, bukan agent.
    pub mine: bool,
    pub text: String,
}

impl Quote {
    pub fn new(mine: bool, text: &str, picked: bool) -> Self {
        let text = text.trim();
        let limit = if picked { PICKED } else { WHOLE };
        let mut short: String = text.chars().take(limit).collect();
        if short.len() < text.len() {
            short.truncate(short.trim_end().len());
            short.push('…');
        }
        Self { mine, text: short }
    }

    /// Pesan ini memuat potongan tadi. Yang dibandingkan hanya huruf dan
    /// angka, karena potongan yang dipilih di layar tidak membawa markdown.
    pub fn is_from(&self, text: &str) -> bool {
        let letters = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        let (needle, hay) = (letters(&self.text), letters(text));
        if needle.is_empty() {
            return self.text.trim() == text.trim();
        }
        // Alamat tautan tidak ikut terpilih, jadi awalnya saja sudah cukup.
        let start: String = needle.chars().take(40).collect();
        hay.contains(&needle) || (start.chars().count() == 40 && hay.contains(&start))
    }
}

/// Tambahkan kalau belum ada. `false` berarti batasnya sudah tercapai.
pub fn add(quotes: &mut Vec<Quote>, quote: Quote) -> bool {
    if quotes.contains(&quote) {
        return true;
    }
    let used: usize = quotes.iter().map(|q| q.text.chars().count()).sum();
    let fits = used + quote.text.chars().count() <= TOTAL;
    if fits {
        quotes.push(quote);
    }
    fits
}

/// Isi pesan yang dikirim.
pub fn join(quotes: &[Quote], text: &str) -> String {
    let body = match quotes {
        [] => return text.to_string(),
        // Bentuk WebUI: kutipan tunggal selalu dari jawaban agent.
        [one] if !one.mine => one.text.clone(),
        many => {
            let part = |(i, q): (usize, &Quote)| {
                let number = if many.len() > 1 { format!("{}. ", i + 1) } else { String::new() };
                format!("{number}{}\n{}", if q.mine { USER } else { AGENT }, q.text)
            };
            many.iter().enumerate().map(part).collect::<Vec<_>>().join("\n\n---\n\n")
        }
    };
    let lines: Vec<String> = body.lines().map(|l| if l.is_empty() { ">".into() } else { format!("> {l}") }).collect();
    let quoted = format!("{HEAD}{}", lines.join("\n"));
    if text.is_empty() { quoted } else { format!("{quoted}\n\n{text}") }
}

/// Kebalikan `join`: balasannya dan teks yang ditulis pengguna.
pub fn split(content: &str) -> (Vec<Quote>, &str) {
    let plain = (Vec::new(), content);
    let Some(rest) = content.strip_prefix(HEAD) else { return plain };
    let (block, text) = rest.split_once("\n\n").unwrap_or((rest, ""));
    let mut lines = Vec::new();
    for line in block.lines() {
        match line.strip_prefix("> ") {
            Some(line) => lines.push(line),
            None if line == ">" => lines.push(""),
            None => return plain,
        }
    }
    let body = lines.join("\n");
    if body.trim().is_empty() {
        return plain;
    }
    let author = |part: &str| {
        // Versi pertama menebalkan namanya dan belum bernomor.
        let (name, text) = part.split_once('\n')?;
        let name = name.strip_prefix("**").and_then(|n| n.strip_suffix("**")).unwrap_or(name);
        let name = name.split_once(". ").filter(|(n, _)| n.parse::<usize>().is_ok()).map_or(name, |(_, name)| name);
        [(true, USER), (false, AGENT)].into_iter().find(|(_, n)| *n == name).map(|(mine, _)| Quote { mine, text: text.to_string() })
    };
    let mut quotes: Vec<Quote> = Vec::new();
    for part in body.split("\n\n---\n\n") {
        match (author(part), quotes.last_mut()) {
            (Some(quote), _) => quotes.push(quote),
            (None, None) => quotes.push(Quote { mine: false, text: part.to_string() }),
            // Garis pemisah milik pesan yang dibalas sendiri.
            (None, Some(last)) => {
                last.text.push_str("\n\n---\n\n");
                last.text.push_str(part);
            }
        }
    }
    (quotes, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(text: &str) -> Quote {
        Quote { mine: false, text: text.into() }
    }

    fn mine(text: &str) -> Quote {
        Quote { mine: true, text: text.into() }
    }

    #[test]
    fn one_answer_uses_the_webui_form() {
        let sent = join(&[agent("baris satu\n\nbaris dua")], "kenapa?");
        assert_eq!(sent, "> [!QUOTE]\n> baris satu\n>\n> baris dua\n\nkenapa?");
        assert_eq!(split(&sent), (vec![agent("baris satu\n\nbaris dua")], "kenapa?"));
    }

    #[test]
    fn several_replies_keep_their_authors() {
        let quotes = vec![agent("a\n\n---\n\nb"), mine("punyaku"), agent("c")];
        let sent = join(&quotes, "bandingkan\n\nketiganya");
        assert!(sent.contains("> 2. User:\n> punyaku\n") && sent.contains("> 3. nanobot:\n> c\n"));
        assert_eq!(split(&sent), (quotes, "bandingkan\n\nketiganya"));
        let own = vec![mine("punyaku")];
        assert!(!join(&own, "").contains("1."), "satu balasan tidak perlu nomor");
        assert_eq!(split(&join(&own, "")), (own, ""));
        let bold = "> [!QUOTE]\n> **User:**\n> punyaku\n>\n> ---\n>\n> **nanobot:**\n> c\n\nlalu?";
        assert_eq!(split(bold), (vec![mine("punyaku"), agent("c")], "lalu?"));
    }

    #[test]
    fn ordinary_messages_are_left_alone() {
        for text in ["halo", "> kutipan biasa\n\nhalo", "> [!QUOTE]\nbukan kutipan", "> [!QUOTE]"] {
            assert_eq!(split(text), (vec![], text));
        }
        assert_eq!(join(&[], "halo"), "halo");
    }

    #[test]
    fn long_messages_are_shortened_and_limited() {
        let whole = Quote::new(false, &"é".repeat(5000), false);
        assert_eq!(whole.text.chars().count(), WHOLE + 1);
        let mut quotes = Vec::new();
        for c in ["a", "b", "c"] {
            assert!(add(&mut quotes, Quote::new(false, &c.repeat(PICKED), true)));
        }
        assert!(add(&mut quotes, Quote::new(false, &"a".repeat(PICKED), true)), "yang sama tidak dihitung lagi");
        assert!(!add(&mut quotes, agent("lebih")));
        assert_eq!(quotes.len(), 3);
    }

    #[test]
    fn finds_the_message_it_came_from() {
        assert!(agent("harga naik 5% hari ini").is_from("## Ringkas\n\nharga **naik 5%** hari ini."));
        assert!(!agent("harga turun").is_from("harga naik"));
        let long = "kata ".repeat(2000);
        assert!(Quote::new(false, &long, false).is_from(&long));
        assert!(mine("👍").is_from("👍"));
        assert!(!mine("👍").is_from("halo"));
    }
}
