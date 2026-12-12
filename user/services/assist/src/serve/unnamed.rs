//! What a program reads of the sentence about its question ([`super::program`]): why the AI did not answer, never who
//! the AI is. Every provider's id, model, address and the address's host are taken out as whole words wherever they
//! stand (in „…“, in a list of ids, in a setting's name), and so is every web address and every IP address (a name
//! the settings hold resolves to one, which a sentence may say). The provider's own words stand in no sentence of a
//! program's question (`Session::unnamed`: the engine keeps them in the log), and the key in no sentence at all.

use crate::config::{self, Config};
use std::net::{IpAddr, SocketAddr};

/// What stands where a name or an address was.
pub const HIDDEN: &str = "***";

/// `why` without the names `cfg` holds, web addresses and IP addresses.
pub fn sentence(cfg: &Config, why: &str) -> String {
    let mut names: Vec<&str> = cfg.ids.iter().chain(cfg.entries.keys()).map(String::as_str).collect();
    let hosts: Vec<String> = cfg.entries.values().filter_map(|e| config::provider_url(&e.address).ok()).map(|u| u.host).collect();
    names.extend(cfg.entries.values().flat_map(|e| [e.model.as_str(), e.address.as_str()]));
    names.extend(hosts.iter().map(String::as_str));
    names.retain(|n| !n.trim().is_empty());
    names.sort_unstable();
    names.dedup();
    // The longest first: a name inside a longer one (an id inside its host) leaves no piece of that one.
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let out = names.iter().fold(why.to_string(), |s, n| whole_words(&s, n));
    addresses(&out)
}

/// A character that continues a word: a name is taken out only where it stands as a word of its own.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn whole_words(text: &str, name: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(name) {
        let (before, after) = (&rest[..i], &rest[i + name.len()..]);
        let alone = !before.chars().next_back().is_some_and(in_word) && !after.chars().next().is_some_and(in_word);
        out.push_str(before);
        out.push_str(if alone { HIDDEN } else { name });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// A character between the words of a sentence: an address never holds one.
fn between(c: char) -> bool {
    c.is_whitespace() || "„“”\"'(),;<>".contains(c)
}

/// `text` with every web address and IP address (with or without a port) taken out.
fn addresses(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    for c in text.chars() {
        if between(c) {
            out.push_str(&hidden(&word));
            word.clear();
            out.push(c);
        } else {
            word.push(c);
        }
    }
    out.push_str(&hidden(&word));
    out
}

/// One word, [`HIDDEN`] in place of an address (the sentence's own stop after it stays).
fn hidden(word: &str) -> String {
    let bare = word.trim_end_matches(['.', ':', '!', '?']);
    let web = bare.starts_with("http://") || bare.starts_with("https://");
    if web || bare.parse::<IpAddr>().is_ok() || bare.parse::<SocketAddr>().is_ok() {
        format!("{HIDDEN}{}", &word[bare.len()..])
    } else {
        word.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whole words only, and every kind of address: without the word rule an id that is part of a German word would
    /// tear it, without the address rule a resolved IP would reach the program.
    #[test]
    fn names_go_as_whole_words_and_addresses_whatever_they_are() {
        assert_eq!(whole_words("Eingerichtet sind: abo, lokal.", "abo"), "Eingerichtet sind: ***, lokal.");
        assert_eq!(whole_words("ai.provider.abo.model und abonniert", "abo"), "ai.provider.***.model und abonniert");
        assert_eq!(addresses("führt hinaus (8.8.8.8). Nimm https://x.example/v1."), "führt hinaus (***). Nimm ***.");
        assert_eq!(addresses("an [::1]:8080 und fe80::1, nicht 3 oder 12:30."), "an *** und ***, nicht 3 oder 12:30.");
    }
}
