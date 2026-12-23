//! the languages atlas knows, and the one a person wants: for subtitles, what is spoken, trailers, and which subtitles
//! bazarr looks for
use crate::get::read;
use crate::http::{Server, escape};
use serde_json::{Value, json};

/// the codes files use for a language, and its name
pub const LANGUAGES: [(&[&str], &str); 15] = [
    (&["en", "eng"], "English"),
    (&["ja", "jpn"], "Japanese"),
    (&["es", "spa"], "Spanish"),
    (&["fr", "fre", "fra"], "French"),
    (&["de", "ger", "deu"], "German"),
    (&["it", "ita"], "Italian"),
    (&["pt", "por"], "Portuguese"),
    (&["ko", "kor"], "Korean"),
    (&["zh", "chi", "zho"], "Chinese"),
    (&["ru", "rus"], "Russian"),
    (&["ar", "ara"], "Arabic"),
    (&["hi", "hin"], "Hindi"),
    (&["vi", "vie"], "Vietnamese"),
    (&["th", "tha"], "Thai"),
    (&["my", "bur", "mya"], "Burmese"),
];
pub const USUAL: &str = "English";

/// every code of a language, the way the player wants them; none for a name nobody knows
pub fn codes(name: &str) -> String {
    LANGUAGES
        .iter()
        .find(|(_, known)| *known == name)
        .map(|(codes, _)| codes.join(","))
        .unwrap_or_default()
}

/// the short code of a language, like "en"
pub fn short(name: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(_, known)| *known == name)
        .map_or("en", |(codes, _)| codes[0])
}

/// is it one that can be chosen? it ends up in addresses and settings
pub fn is_known(code: &str) -> bool {
    LANGUAGES.iter().any(|(codes, _)| codes[0] == code)
}

/// the key of bazarr's own pages, out of its settings file. others in that file belong to the programs it talks to
pub fn key_in(settings: &str) -> Option<String> {
    let mut lines = settings
        .lines()
        .skip_while(|line| line.trim_end() != "auth:")
        .skip(1)
        .take_while(|line| line.starts_with(' '));
    let key = lines
        .find_map(|line| line.trim().strip_prefix("apikey:"))?
        .trim()
        .trim_matches(['\'', '"']);
    (!key.is_empty()).then(|| key.to_string())
}

/// bazarr looks for subtitles in this language from now on. everything else about its settings stays.
/// without a language it keeps its own, and only stops leaving out what is spoken in it, which earlier setups chose
pub fn fetch(bazarr: &Server, code: &str) -> Result<(), String> {
    let mut profiles = read(bazarr, "/api/system/languages/profiles")?;
    let own = profiles[0]["items"][0]["language"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    // more than one is somebody's own work
    let ours = profiles.as_array().is_some_and(|list| list.len() == 1);
    let code = if code.is_empty() && ours { &own } else { code };
    let first = &profiles[0]["items"][0];
    if !is_known(code) || first["language"] == code && first["audio_exclude"] == "False" {
        return Ok(());
    }
    turn(&mut profiles, code);
    let known = read(bazarr, "/api/system/languages")?;
    let on = known
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| one["enabled"] == true)
        .filter_map(|one| one["code2"].as_str());
    let mut fields: Vec<String> = on
        .chain([code])
        .map(|one| format!("languages-enabled={}", escape(one)))
        .collect();
    fields.push(format!("languages-profiles={}", escape(&profiles.to_string())));
    bazarr.form("/api/system/settings", &fields.join("&")).map(|_| ())
}

/// the first profile is the one every title has
fn turn(profiles: &mut Value, code: &str) {
    let name = LANGUAGES
        .iter()
        .find(|(codes, _)| codes[0] == code)
        .map_or(USUAL, |(_, name)| name);
    let Some(list) = profiles.as_array_mut() else { return };
    if list.is_empty() {
        list.push(
            json!({"profileId": 1, "cutoff": null, "mustContain": [], "mustNotContain": [],
            "originalFormat": false, "tag": null}),
        );
    }
    let first = &mut list[0];
    let mut item = first["items"].get(0).cloned().unwrap_or(
        json!({"id": 1, "audio_exclude": "False", "audio_only_include": "False", "hi": "False", "forced": "False"}),
    );
    item["language"] = code.into();
    // many read along with their own language too, so also when it is spoken in it
    item["audio_exclude"] = "False".into();
    first["name"] = name.into();
    first["items"] = json!([item]);
    first["cutoff"] = Value::Null;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_language_of_a_profile_changes() {
        let mut profiles = json!([{"profileId": 1, "name": "English", "cutoff": null, "tag": null, "items": [{"id": 1,
            "language": "en", "audio_exclude": "True", "hi": "False"}]}, {"profileId": 2, "name": "Mine"}]);
        turn(&mut profiles, "es");
        assert_eq!(
            profiles[0]["items"][0],
            json!({"id": 1, "language": "es", "audio_exclude": "False", "hi": "False"})
        );
        assert_eq!(
            (&profiles[0]["name"], &profiles[1]["name"]),
            (&json!("Spanish"), &json!("Mine"))
        );
        let mut none = json!([]);
        turn(&mut none, "de");
        assert_eq!(
            (&none[0]["profileId"], &none[0]["items"][0]["language"]),
            (&json!(1), &json!("de"))
        );
    }

    #[test]
    fn bazarrs_own_key_and_no_other() {
        assert_eq!(
            key_in("addic7ed:\n  apikey: wrong\nauth:\n  apikey: 'right'\n  type: form\nsonarr:\n  apikey: other\n")
                .as_deref(),
            Some("right")
        );
        assert_eq!(key_in("auth:\n  type: null\nsonarr:\n  apikey: other\n"), None);
    }

    #[test]
    fn names_and_codes() {
        assert_eq!(
            (
                codes("French").as_str(),
                short("French"),
                codes("Klingon").as_str(),
                short("")
            ),
            ("fr,fre,fra", "fr", "", "en")
        );
        assert!(is_known("ja") && !is_known("jpn") && !is_known("en&x=1"));
    }
}
