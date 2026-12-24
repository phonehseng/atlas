//! web requests, with the same questions and answers as the windows version
use std::io::Read;
use std::sync::LazyLock;
use std::time::Duration;

/// more than any answer here is long, so a broken site can't fill the memory
const LARGEST: u64 = 64 * 1024 * 1024;

/// a tv channel takes up to half a minute until it begins
const BEGINS: Duration = Duration::from_secs(60);
const STANDS_STILL: Duration = Duration::from_secs(30);

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(90)))
        .http_status_as_error(false)
        .user_agent("Atlas")
        .build()
        .into()
});

#[derive(Clone, Default)]
pub struct Server {
    pub address: String,
    /// a person's sign-in at jellyfin
    pub token: String,
    /// what sonarr, radarr and prowlarr ask for
    pub key: String,
}

/// an answer that is still arriving
pub struct Open {
    pub status: u16,
    /// what it says it is
    pub kind: String,
    pub length: Option<usize>,
    pub body: Box<dyn Read + Send>,
}

impl Server {
    /// a site anyone may read, which has no business knowing who asks
    pub fn public(address: &str) -> Self {
        Self {
            address: address.to_string(),
            ..Self::default()
        }
    }

    pub fn get(&self, path: &str) -> Result<Vec<u8>, String> {
        self.call("GET", path, None)
    }

    pub fn call(&self, method: &str, path: &str, json: Option<&str>) -> Result<Vec<u8>, String> {
        self.send(method, path, json.map(|json| ("application/json", json)))
    }

    /// begins to read something, to pass it on while it still arrives. it isn't followed to another place
    pub fn open(&self, path: &str) -> Result<Open, String> {
        let request = ureq::http::Request::builder()
            .uri(format!("{}{path}", self.address.trim_end_matches('/')))
            .body(())
            .map_err(|why| why.to_string())?;
        let request = AGENT
            .configure_request(request)
            .max_redirects(0)
            .max_redirects_will_error(false)
            // whoever reads it decides how long that takes
            .timeout_global(None)
            .timeout_recv_response(Some(BEGINS))
            .timeout_per_read(Some(STANDS_STILL))
            .build();
        let answer = AGENT.run(request).map_err(|why| why.to_string())?;
        let kind = answer
            .headers()
            .get("content-type")
            .and_then(|kind| kind.to_str().ok())
            .unwrap_or_default()
            .to_string();
        Ok(Open {
            status: answer.status().as_u16(),
            kind,
            length: answer.body().content_length().map(|length| length as usize),
            body: Box::new(answer.into_body().into_reader()),
        })
    }

    /// the way qbittorrent wants its questions
    pub fn form(&self, path: &str, fields: &str) -> Result<Vec<u8>, String> {
        self.send("POST", path, Some(("application/x-www-form-urlencoded", fields)))
    }

    /// body: what kind it is, and the body itself
    fn send(&self, method: &str, path: &str, body: Option<(&str, &str)>) -> Result<Vec<u8>, String> {
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.address.trim_end_matches('/')));
        if !self.token.is_empty() {
            request = request.header("Authorization", format!("MediaBrowser Token=\"{}\"", self.token));
        }
        if !self.key.is_empty() {
            request = request.header("X-Api-Key", &self.key);
        }
        if let Some((kind, _)) = body {
            request = request.header("Content-Type", kind);
        }
        let failed = |why: ureq::Error| why.to_string();
        let answer = match body {
            Some((_, body)) => AGENT.run(request.body(body.to_string()).map_err(|why| why.to_string())?),
            None => AGENT.run(request.body(()).map_err(|why| why.to_string())?),
        };
        let mut answer = answer.map_err(failed)?;
        let status = answer.status().as_u16();
        let mut body = Vec::new();
        answer
            .body_mut()
            .as_reader()
            .take(LARGEST)
            .read_to_end(&mut body)
            .map_err(|why| why.to_string())?;
        if (200..300).contains(&status) {
            Ok(body)
        } else {
            Err(format!("the server answered {status}"))
        }
    }
}

/// reads one public address
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    Server::public(url).get("")
}

/// makes a text safe inside an address
pub fn escape(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// and back again
pub fn plain(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while at < bytes.len() {
        let code = bytes
            .get(at + 1..at + 3)
            .and_then(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok());
        match (bytes[at], code) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 3;
                continue;
            }
            (b'+', _) => out.push(b' '),
            (byte, _) => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        for text in ["Am\u{e9}lie & 50% off", "a+b/c?d=e", ""] {
            assert_eq!(plain(&escape(text)), text);
        }
        assert_eq!(
            (plain("a+b"), plain("100%"), plain("%zz")),
            ("a b".into(), "100%".into(), "%zz".into())
        );
    }
}
