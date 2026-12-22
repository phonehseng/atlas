//! a small web proxy on this pc whose only way out is atlas's own vpn tunnel. prowlarr and its helpers can't be tied to a
//! network adapter the way qbittorrent can, so they are told to go through this instead. without the tunnel it answers
//! with an error, it never falls back to the home connection
use crate::vpn;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::OnceLock;
use std::time::Duration;

/// only programs on this pc reach it
pub const PORT: u16 = 8797;
/// longer than any browser or indexer needs to say what it wants
const LONGEST_HEAD: usize = 64 * 1024;
const CONNECT: Duration = Duration::from_secs(15);
/// a connection nobody uses is given up after this
const QUIET: Duration = Duration::from_secs(180);

/// true once it listens. it stays for as long as atlas is open: with the tunnel closed it leads nowhere
pub fn start() -> bool {
    static LISTENING: OnceLock<bool> = OnceLock::new();
    *LISTENING.get_or_init(|| {
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)) {
            Ok(listener) => listener,
            Err(why) => {
                crate::log::write(&format!("the way through the vpn for searches did not open: {why}"));
                return false;
            }
        };
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let _ = serve(client, vpn::private_address());
                });
            }
        });
        true
    })
}

fn serve(mut client: TcpStream, tunnel: Option<Ipv4Addr>) -> Result<()> {
    client.set_read_timeout(Some(QUIET))?;
    let (head, rest) = read_head(&mut client)?;
    let Some(wish) = Wish::read(&head) else {
        return client.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    };
    let site = tunnel.ok_or(Error::from(ErrorKind::NotConnected)).and_then(|tunnel| reach(&wish.host, wish.port, tunnel));
    let Ok(mut site) = site else {
        return client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    };
    site.set_read_timeout(Some(QUIET))?;
    match &wish.head {
        Some(head) => site.write_all(head.as_bytes())?,
        None => client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?,
    }
    site.write_all(&rest)?;
    let (from, to) = (client.try_clone()?, site.try_clone()?);
    let up = std::thread::spawn(move || pass(from, to));
    pass(site, client);
    let _ = up.join();
    Ok(())
}

/// everything up to the empty line, and what already came after it
fn read_head(client: &mut TcpStream) -> Result<(String, Vec<u8>)> {
    let mut got = Vec::new();
    let mut piece = [0; 4096];
    loop {
        let size = client.read(&mut piece)?;
        got.extend_from_slice(&piece[..size]);
        if let Some(end) = got.windows(4).position(|four| four == b"\r\n\r\n") {
            let rest = got.split_off(end + 4);
            return Ok((String::from_utf8_lossy(&got).into_owned(), rest));
        }
        if size == 0 || got.len() > LONGEST_HEAD {
            return Err(ErrorKind::InvalidData.into());
        }
    }
}

struct Wish {
    host: String,
    port: u16,
    /// what the site itself is sent. None: the two only want a line to each other
    head: Option<String>,
}

impl Wish {
    fn read(head: &str) -> Option<Self> {
        let (first, fields) = head.split_once("\r\n")?;
        let mut words = first.split(' ');
        let (method, target) = (words.next()?, words.next()?);
        if method == "CONNECT" {
            let (host, port) = target.rsplit_once(':')?;
            return Some(Self { host: host.into(), port: port.parse().ok()?, head: None });
        }
        let target = target.strip_prefix("http://")?;
        let (place, path) = target.find('/').map(|at| target.split_at(at)).unwrap_or((target, "/"));
        let (host, port) = match place.rsplit_once(':') {
            Some((host, port)) => (host, port.parse().ok()?),
            None => (place, 80),
        };
        // one request for each connection, so the next one can be for another site
        let kept = fields.split("\r\n").filter(|line| {
            let name = line.split(':').next().unwrap_or_default().to_ascii_lowercase();
            !line.is_empty() && name != "connection" && !name.starts_with("proxy-")
        });
        let head = kept.fold(format!("{method} {path} HTTP/1.1\r\n"), |head, line| head + line + "\r\n") + "Connection: close\r\n\r\n";
        Some(Self { host: host.into(), port, head: Some(head) })
    }
}

/// a line to the site that starts at the tunnel's own address, which windows can only send through the tunnel
fn reach(host: &str, port: u16, tunnel: Ipv4Addr) -> Result<TcpStream> {
    let mut why = Error::from(ErrorKind::AddrNotAvailable);
    for place in (host, port).to_socket_addrs()? {
        let SocketAddr::V4(place) = place else { continue };
        if !public(*place.ip()) {
            continue; // nothing at home is reached through a vpn
        }
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        socket.bind(&SockAddr::from(SocketAddrV4::new(tunnel, 0)))?;
        match socket.connect_timeout(&SockAddr::from(place), CONNECT) {
            Ok(()) => return Ok(socket.into()),
            Err(failed) => why = failed,
        }
    }
    Err(why)
}

fn public(address: Ipv4Addr) -> bool {
    !(address.is_loopback() || address.is_private() || address.is_link_local() || address.is_unspecified() || address.is_broadcast())
}

fn pass(mut from: TcpStream, mut to: TcpStream) {
    let _ = std::io::copy(&mut from, &mut to);
    let _ = to.shutdown(Shutdown::Write);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_both_kinds_of_requests() {
        let line = Wish::read("CONNECT example.org:443 HTTP/1.1\r\nHost: example.org:443\r\n\r\n").unwrap();
        assert!(line.host == "example.org" && line.port == 443 && line.head.is_none());
        let page = Wish::read("GET http://example.org/a?b=c HTTP/1.1\r\nHost: example.org\r\nProxy-Connection: keep-alive\r\nAccept: */*\r\n\r\n").unwrap();
        assert!(page.host == "example.org" && page.port == 80);
        assert_eq!(page.head.unwrap(), "GET /a?b=c HTTP/1.1\r\nHost: example.org\r\nAccept: */*\r\nConnection: close\r\n\r\n");
        assert!(Wish::read("GET /only/a/path HTTP/1.1\r\n\r\n").is_none());
    }

    #[test]
    fn without_the_tunnel_nothing_leaves() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut asking = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let answering = std::thread::spawn(move || serve(listener.accept().unwrap().0, None));
        asking.write_all(b"CONNECT example.org:443 HTTP/1.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        asking.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 502"));
        answering.join().unwrap().unwrap();
    }

    #[test]
    fn nothing_at_home_is_reached() {
        assert!(!public(Ipv4Addr::new(192, 168, 2, 1)) && !public(Ipv4Addr::LOCALHOST) && public(Ipv4Addr::new(1, 1, 1, 1)));
    }
}
