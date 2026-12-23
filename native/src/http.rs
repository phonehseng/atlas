//! web requests through windows itself, so atlas carries no network library of its own
use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

#[derive(Clone, Default)]
pub struct Server {
    pub address: String,
    pub token: String,
    /// what sonarr, radarr and prowlarr ask for
    pub key: String,
}

struct Handle(*mut core::ffi::c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

impl Server {
    /// a site anyone may read, which has no business knowing who asks
    pub fn public(address: &str) -> Self {
        Self { address: address.to_string(), ..Self::default() }
    }

    pub fn get(&self, path: &str) -> Result<Vec<u8>, String> {
        self.call("GET", path, None)
    }

    pub fn call(&self, method: &str, path: &str, json: Option<&str>) -> Result<Vec<u8>, String> {
        self.send(method, path, json.map(|json| ("application/json", json)), "")
    }

    /// the way qbittorrent wants its settings
    pub fn form(&self, path: &str, fields: &str) -> Result<Vec<u8>, String> {
        self.send("POST", path, Some(("application/x-www-form-urlencoded", fields)), "")
    }

    /// body: what kind it is, and the body itself. more: headers only this request has
    fn send(&self, method: &str, path: &str, body: Option<(&str, &str)>, more: &str) -> Result<Vec<u8>, String> {
        let (secure, host, port, base) = parts(&self.address).ok_or("no server is set up")?;
        let mut headers = format!("Accept: */*\r\n{more}");
        if !self.token.is_empty() {
            // the client name is what jellyfin lists under devices
            headers.push_str("Authorization: MediaBrowser Client=\"Atlas\", Device=\"Windows PC\", DeviceId=\"atlas-windows\", Version=\"");
            headers.push_str(env!("CARGO_PKG_VERSION"));
            headers.push_str(&format!("\", Token=\"{}\"\r\n", self.token));
        }
        if !self.key.is_empty() {
            headers.push_str(&format!("X-Api-Key: {}\r\n", self.key));
        }
        if let Some((kind, _)) = body {
            headers.push_str(&format!("Content-Type: {kind}\r\n"));
        }
        let body = body.map(|(_, body)| body).unwrap_or_default().as_bytes();
        let failed = |e: windows::core::Error| e.message();
        let opened = |raw: *mut core::ffi::c_void| if raw.is_null() { Err(windows::core::Error::from_thread().message()) } else { Ok(Handle(raw)) };
        unsafe {
            let session = opened(WinHttpOpen(w!("Atlas"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            WinHttpSetTimeouts(session.0, 3000, 3000, 10_000, 60_000).map_err(failed)?;
            let connection = opened(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
            let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let target = HSTRING::from(format!("{base}{path}"));
            let request = opened(WinHttpOpenRequest(
                connection.0, &HSTRING::from(method), &target, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags,
            ))?;
            let headers: Vec<u16> = headers.encode_utf16().collect();
            WinHttpSendRequest(request.0, Some(&headers), Some(body.as_ptr() as *const _), body.len() as u32, body.len() as u32, 0)
                .map_err(failed)?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(failed)?;
            let (mut status, mut size) = (0u32, 4u32);
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut _),
                &mut size,
                std::ptr::null_mut(),
            )
            .map_err(failed)?;
            let mut answer = Vec::new();
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                let mut got = 0;
                WinHttpReadData(request.0, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut got).map_err(failed)?;
                if got == 0 {
                    break;
                }
                answer.extend_from_slice(&chunk[..got as usize]);
            }
            if (200..300).contains(&status) { Ok(answer) } else { Err(format!("the server answered {status}")) }
        }
    }
}

/// reads one public address, like a picture
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let (site, path) = split(url)?;
    site.get(path)
}

/// can this one byte of a public file be read?
pub fn has_byte(url: &str, at: u64) -> bool {
    split(url).and_then(|(site, path)| site.send("GET", path, None, &format!("Range: bytes={at}-{at}\r\n"))).is_ok()
}

fn split(url: &str) -> Result<(Server, &str), String> {
    let start = url.find("://").ok_or("not an address")? + 3;
    let slash = url[start..].find('/').map(|i| start + i).unwrap_or(url.len());
    Ok((Server::public(&url[..slash]), &url[slash..]))
}

/// makes a text safe inside an address
pub fn escape(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// "http://host:8096/base" -> (secure, host, port, "/base")
fn parts(address: &str) -> Option<(bool, &str, u16, &str)> {
    let (scheme, rest) = address.trim_end_matches('/').split_once("://")?;
    let secure = scheme.eq_ignore_ascii_case("https");
    let (place, base) = rest.find('/').map(|i| rest.split_at(i)).unwrap_or((rest, ""));
    let (host, port) = match place.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (place, if secure { 443 } else { 80 }),
    };
    (!host.is_empty()).then_some((secure, host, port, base))
}

#[cfg(test)]
mod tests {
    use super::parts;

    #[test]
    fn addresses() {
        assert_eq!(parts("http://localhost:8096/"), Some((false, "localhost", 8096, "")));
        assert_eq!(parts("https://tv.example/jellyfin"), Some((true, "tv.example", 443, "/jellyfin")));
        assert_eq!(parts(""), None);
    }
}
