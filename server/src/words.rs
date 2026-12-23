//! which subtitles a trailer has. youtube shows others when the wanted ones are missing, so the page asks here first
use crate::http::fetch;
use serde_json::{Deserializer, Value};

/// can this trailer be read in this language?
pub fn has(name: &str, language: &str) -> bool {
    let page = fetch(&format!("https://www.youtube.com/watch?v={name}&hl=en")).unwrap_or_default();
    listed(&String::from_utf8_lossy(&page))
        .iter()
        .any(|code| code == language || code.strip_prefix(language).is_some_and(|rest| rest.starts_with('-')))
}

/// their languages. the list stands in the middle of the page's own code
fn listed(page: &str) -> Vec<String> {
    let list = page
        .split_once("\"captionTracks\":")
        .and_then(|(_, rest)| Deserializer::from_str(rest).into_iter::<Value>().next()?.ok());
    list.iter()
        .flat_map(|list| list.as_array().into_iter().flatten())
        .filter_map(|one| one["languageCode"].as_str().map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read_out_of_the_page() {
        assert_eq!(
            listed(r#"x = {"a":1,"captionTracks":[{"languageCode":"en-GB"},{"languageCode":"ja"}],"more":2};"#),
            ["en-GB", "ja"]
        );
        assert!(listed("a trailer without any").is_empty());
    }

    #[test]
    #[ignore = "asks youtube"]
    fn a_real_one() {
        assert!(has("dQw4w9WgXcQ", "en") && !has("dQw4w9WgXcQ", "th"));
    }
}
