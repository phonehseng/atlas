//! the settings file shared with atlas 1.x, so an update keeps the sign-in and preferences
//! secrets in it are encrypted by windows for this account only
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData};

pub struct Settings {
    pub folder: PathBuf,
    values: Map<String, Value>,
}

impl Settings {
    pub fn load() -> Self {
        let folder = std::env::var_os("MARQUEE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Marquee"));
        let _ = std::fs::create_dir_all(&folder);
        let values = read(&folder.join("settings.json"));
        Self { folder, values }
    }

    /// None: nobody ever chose
    pub fn value(&self, key: &str) -> Option<&Value> {
        self.values.get(key).filter(|value| !value.is_null())
    }

    pub fn text(&self, key: &str) -> String {
        self.values
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    pub fn flag(&self, key: &str, default: bool) -> bool {
        self.values.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    pub fn number(&self, key: &str, default: f64) -> f64 {
        self.values.get(key).and_then(Value::as_f64).unwrap_or(default)
    }

    pub fn list(&self, key: &str) -> Vec<Value> {
        self.values
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub fn map(&self, key: &str) -> Map<String, Value> {
        self.values
            .get(key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    /// where the person said the films and shows are
    pub fn folders(&self) -> Vec<PathBuf> {
        self.list("library_folders")
            .iter()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
            .collect()
    }

    pub fn secret(&self, key: &str) -> String {
        decode_base64(&self.text(key))
            .and_then(|sealed| unprotect(&sealed))
            .unwrap_or_default()
    }

    /// empty: forgets it
    pub fn set_secret(&mut self, key: &str, secret: &str) {
        let sealed = if secret.is_empty() { None } else { protect(secret) };
        self.set(
            key,
            sealed.map(|sealed| encode_base64(&sealed)).unwrap_or_default().into(),
        );
    }

    /// back to how it is for somebody who never chose anything
    pub fn forget(&mut self, keys: &[&str]) {
        for key in keys {
            self.set(key, Value::Null);
        }
    }

    /// changes one value and leaves everything else in the file alone, also what another version put there
    pub fn set(&mut self, key: &str, value: Value) {
        let file = self.folder.join("settings.json");
        let on_disk = read(&file);
        if !on_disk.is_empty() {
            self.values = on_disk;
        }
        self.values.insert(key.to_string(), value);
        let part = file.with_extension("tmp");
        if let Ok(text) = serde_json::to_string_pretty(&self.values)
            && std::fs::write(&part, text).is_ok()
        {
            let _ = std::fs::rename(&part, &file);
        }
    }
}

fn read(file: &Path) -> Map<String, Value> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0);
    for byte in text.bytes().filter(|b| *b != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | value as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn encode_base64(bytes: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let sign = |bits: u32, place: usize| SIGNS[(bits >> (18 - 6 * place) & 63) as usize] as char;
    bytes
        .chunks(3)
        .flat_map(|three| {
            let bits = three
                .iter()
                .enumerate()
                .fold(0, |bits, (n, byte)| bits | (*byte as u32) << (16 - 8 * n));
            (0..4).map(move |place| if place <= three.len() { sign(bits, place) } else { '=' })
        })
        .collect()
}

fn protect(secret: &str) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: secret.len() as u32,
        pbData: secret.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&input, None, None, None, None, 0, &mut output).ok()?;
        let sealed = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData as *mut _)));
        Some(sealed)
    }
}

fn unprotect(sealed: &[u8]) -> Option<String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: sealed.len() as u32,
        pbData: sealed.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, 0, &mut output).ok()?;
        let text = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData as *mut _)));
        String::from_utf8(text).ok()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64() {
        assert_eq!(super::decode_base64("QXRsYXM=").unwrap(), b"Atlas");
        assert_eq!(super::decode_base64("not base64!"), None);
        for text in ["A", "At", "Atl", "Atlas"] {
            assert_eq!(
                super::decode_base64(&super::encode_base64(text.as_bytes())).unwrap(),
                text.as_bytes()
            );
        }
        assert_eq!(super::encode_base64(b"Atlas"), "QXRsYXM=");
    }

    #[test]
    fn a_secret_only_opens_for_this_account() {
        let sealed = super::protect("a made up token").unwrap();
        assert!(!sealed.windows(4).any(|part| part == b"made"));
        assert_eq!(super::unprotect(&sealed).as_deref(), Some("a made up token"));
    }
}
