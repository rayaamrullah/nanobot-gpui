//! Pratinjau tautan. Gateway yang membuka situsnya, jadi hanya diminta kalau
//! pengguna menyalakannya.

use base64::Engine as _;
use markdown::mdast::Node;
use serde_json::Value;

/// Tautan sebanyak ini per jawaban yang diberi kartu.
const LIMIT: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    pub description: String,
    pub domain: String,
    pub jpeg: Option<Vec<u8>>,
}

/// Alamat web di teks ini, urut dan tanpa ulangan. Isi blok kode tidak ikut.
pub fn urls(text: &str) -> Vec<String> {
    if !text.contains("http") {
        return Vec::new();
    }
    let Ok(root) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) else { return Vec::new() };
    let mut found = Vec::new();
    collect(&root, &mut found);
    found
}

fn collect(node: &Node, found: &mut Vec<String>) {
    if found.len() >= LIMIT {
        return;
    }
    if let Node::Link(link) = node {
        if outside(&link.url) && !found.contains(&link.url) {
            found.push(link.url.clone());
        }
    }
    for child in node.children().map(Vec::as_slice).unwrap_or_default() {
        collect(child, found);
    }
}

/// Bukan alamat di komputer atau jaringan sendiri; gateway juga menolaknya.
fn outside(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else { return false };
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() {
        return false;
    }
    url.host_str().is_some_and(|host| host.contains('.') && host.parse::<std::net::Ipv4Addr>().is_err())
}

pub fn parse(value: &Value) -> Option<Card> {
    let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let (title, description, domain) = (text("title"), text("description"), text("domain"));
    if title.is_empty() && description.is_empty() {
        return None;
    }
    let jpeg = value
        .get("image")
        .and_then(Value::as_str)
        .and_then(|data| data.strip_prefix("data:image/jpeg;base64,"))
        .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok());
    Some(Card { title, description, domain, jpeg })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_links_outside_code_get_cards() {
        let text = "Lihat [situs](https://contoh.com/a) dan https://b.id/x serta [lagi](https://contoh.com/a).\n\n\
                    [lokal](http://127.0.0.1:8765/) [mesin](http://localhost/) [berkas](AGENTS.md)\n\n```\nhttps://kode.com\n```";
        assert_eq!(urls(text), ["https://contoh.com/a", "https://b.id/x"]);
        assert!(urls("tanpa tautan").is_empty());
        assert_eq!(urls("https://a.id https://b.id https://c.id https://d.id").len(), LIMIT);
    }

    #[test]
    fn cards_need_some_text() {
        assert!(parse(&serde_json::json!({ "title": " ", "description": "" })).is_none());
        let card = parse(&serde_json::json!({ "title": "Judul", "domain": "a.id", "image": "data:image/jpeg;base64,AAEC" })).unwrap();
        assert_eq!((card.title.as_str(), card.jpeg), ("Judul", Some(vec![0, 1, 2])));
    }
}
