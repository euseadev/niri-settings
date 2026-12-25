//! Emoji list, search and recently used.
use std::{fs, path::PathBuf};

pub struct Emoji {
    pub ch: &'static str,
    pub name: &'static str,
    name_f: String,
    keys: Vec<String>,
}

/// Lowercase and strip Turkish diacritics, so "gulen" finds "gülen".
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(|c| if c == 'İ' { 'i' } else { c }.to_lowercase())
        .map(|c| match c {
            'ı' | 'î' => 'i',
            'ş' => 's',
            'ğ' => 'g',
            'ü' | 'û' => 'u',
            'ö' => 'o',
            'ç' => 'c',
            'â' => 'a',
            c => c,
        })
        .collect()
}

pub fn load() -> Vec<Emoji> {
    include_str!("emoji.tsv")
        .lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let (ch, name, keys) = (p.next()?, p.next()?, p.next()?);
            Some(Emoji { ch, name, name_f: fold(name), keys: keys.split('|').map(fold).collect() })
        })
        .collect()
}

/// Everyday emoji that should beat equally good matches ("kalp" is ❤️ before 🫀).
const POPULAR: &str = "😂🤣😭😊😍🥰😘😅😎🤔😢😡😴🥺🙄😉😁👍👎👏🙏💪👋👌🤝❤️💔🔥🎉✨💯⭐✅❌💀👀☀️🌙☕🍕⚽🚀";

/// Lower is better. Matches in the name win over keywords, short names over long ones.
fn score(e: &Emoji, tok: &str) -> Option<u32> {
    let words = e.name_f.split(' ').count().min(9) as u32;
    if e.name_f == tok {
        return Some(10 + words);
    }
    if e.name_f.split(' ').any(|w| w == tok) {
        return Some(10 + words);
    }
    if e.keys.iter().any(|k| k == tok) {
        return Some(20);
    }
    if e.name_f.split(' ').any(|w| w.starts_with(tok)) {
        return Some(30 + words);
    }
    if e.keys.iter().flat_map(|k| k.split(' ')).any(|w| w.starts_with(tok)) {
        return Some(40);
    }
    (tok.chars().count() > 2 && e.keys.iter().any(|k| k.contains(tok))).then_some(50)
}

pub fn search(all: &[Emoji], recent: &[String], query: &str) -> Vec<usize> {
    let rank = |i: usize| recent.iter().position(|r| r == all[i].ch).unwrap_or(usize::MAX);
    let q = fold(query);
    let toks: Vec<&str> = q.split_whitespace().collect();
    let mut hits: Vec<(u32, usize, usize, usize)> = (0..all.len())
        .filter_map(|i| {
            let s = toks.iter().map(|t| score(&all[i], t)).sum::<Option<u32>>()?;
            let popular = POPULAR.find(all[i].ch).filter(|_| !toks.is_empty());
            Some((s.saturating_sub(if popular.is_some() { 5 } else { 0 }), rank(i), popular.unwrap_or(usize::MAX), i))
        })
        .collect();
    hits.sort();
    hits.into_iter().map(|h| h.3).collect()
}

fn recent_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
    });
    base.join("emoji-secici/recent")
}

pub fn load_recent() -> Vec<String> {
    fs::read_to_string(recent_path()).map(|s| s.lines().map(String::from).collect()).unwrap_or_default()
}

pub fn save_recent(mut recent: Vec<String>, ch: &str) {
    recent.retain(|r| r != ch);
    recent.insert(0, ch.into());
    recent.truncate(24);
    let p = recent_path();
    let _ = fs::create_dir_all(p.parent().unwrap());
    let _ = fs::write(p, recent.join("\n"));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn top(q: &str) -> Vec<&'static str> {
        let all = load();
        search(&all, &[], q).into_iter().take(12).map(|i| all[i].ch).collect()
    }
    #[test]
    fn turkish_and_english() {
        assert_eq!(top("kalp")[0], "❤️");
        assert_eq!(top("ates")[0], "🔥");
        assert!(top("ateş").contains(&"🔥"));
        assert!(top("fire").contains(&"🔥"), "{:?}", top("fire"));
        assert!(!top("GÜLEN").is_empty());
        assert!(top("zzzqqq").is_empty());
    }
    #[test]
    fn recent_first() {
        let all = load();
        let r = search(&all, &["🔥".into()], "");
        assert_eq!(all[r[0]].ch, "🔥");
        assert_eq!(r.len(), all.len());
    }
}
