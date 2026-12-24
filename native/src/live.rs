//! live tv on this pc: knows which channels there are, from a nas that has them or from a tunarr somebody typed the
//! address of. without either nothing in here runs
use crate::app::{Note, Post};
use crate::http::Server;
use crate::nas;
use crate::tunarr::{self, Channel, Kept};
use serde_json::Value;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::PCWSTR;

/// how often the guide is read again. it reaches hours ahead, and opening the page reads it as well
const EVERY: Duration = Duration::from_secs(300);

pub enum Ask {
    /// now, because somebody looks at it or a stream doesn't come
    Look,
    /// this is where tunarr is, or nowhere when it is empty
    Use(String),
}

/// where the streams come from
#[derive(Clone, Debug, Default, PartialEq)]
pub enum From {
    #[default]
    Nowhere,
    /// atlas on the nas passes them on to whoever has this ticket
    Nas(String),
    Tunarr(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub channels: Vec<Channel>,
    pub from: From,
    /// it is being looked for at a new address
    pub looking: bool,
}

impl State {
    pub fn channel(&self, id: &str) -> Option<&Channel> {
        self.channels.iter().find(|one| one.id == id)
    }

    /// where this channel is played from. None while the nas is away
    pub fn stream(&self, id: &str) -> Option<String> {
        match &self.from {
            From::Nowhere => None,
            From::Nas(ticket) => {
                let link = nas::link()?;
                let address = link.atlas.address.trim_end_matches('/');
                Some(format!("{address}/live/{ticket}/{id}/live.m3u8"))
            }
            From::Tunarr(place) => Some(format!("{place}{}", tunarr::stream(id))),
        }
    }
}

/// the channel so many places further. after the last one comes the first
pub fn further<'a>(channels: &'a [Channel], id: &str, by: isize) -> Option<&'a Channel> {
    let at = channels.iter().position(|one| one.id == id);
    let to = at.map_or(0, |at| (at as isize + by).rem_euclid(channels.len() as isize) as usize);
    channels.get(to)
}

/// "8:30 PM" or "20:30", as this pc writes it, of a moment in the guide
pub fn time_of(moment: i64) -> String {
    // windows counts from 1601, in steps of a ten millionth of a second
    let ticks = ((moment + 11_644_473_600_000) * 10_000) as u64;
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc_parts, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let mut text = [0u16; 32];
    let length = unsafe {
        let _ = FileTimeToSystemTime(&utc, &mut utc_parts);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc_parts, &mut here);
        GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&here), None, Some(&mut text))
    };
    String::from_utf16_lossy(&text[..(length.max(1) - 1) as usize])
}

pub fn start(typed: String, post: Post) -> Sender<Ask> {
    let (sender, asks) = channel();
    std::thread::spawn(move || {
        Worker {
            typed,
            place: None,
            kept: Kept::default(),
            state: State::default(),
            post,
        }
        .work(&asks)
    });
    sender
}

struct Worker {
    typed: String,
    /// where tunarr answered last
    place: Option<String>,
    kept: Kept,
    state: State,
    post: Post,
}

impl Worker {
    fn work(mut self, asks: &Receiver<Ask>) {
        loop {
            self.look();
            // with neither a nas nor an address there is nothing to look at until one of them comes
            let ask = if self.typed.is_empty() && !nas::known() {
                asks.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                asks.recv_timeout(EVERY)
            };
            match ask {
                Ok(ask) => {
                    // many of them at once want the same
                    for ask in std::iter::once(ask).chain(asks.try_iter()) {
                        if let Ask::Use(typed) = ask {
                            self.typed = typed;
                            self.place = None;
                            self.tell(State {
                                looking: true,
                                ..self.state.clone()
                            });
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn look(&mut self) {
        let answer = from_nas().or_else(|| self.from_tunarr());
        let mut from = std::mem::take(&mut self.state.from);
        // what is kept over a hiccup is only good as long as its place still counts
        let left = match &from {
            From::Nowhere => false,
            From::Nas(_) => !nas::known(),
            From::Tunarr(place) => !tunarr::places(&self.typed).contains(place),
        };
        if left {
            self.kept = Kept::default();
            from = From::Nowhere;
        }
        let channels = answer.map(|(source, channels)| {
            from = source;
            channels
        });
        self.kept.learn(channels, Instant::now());
        self.tell(State {
            channels: self.kept.channels().to_vec(),
            from,
            looking: false,
        });
    }

    fn tell(&mut self, state: State) {
        if state != self.state {
            self.state = state.clone();
            self.post.send(Note::Live(state));
        }
    }

    fn from_tunarr(&mut self) -> Option<(From, Vec<Channel>)> {
        let ask = |place: &str| tunarr::channels(&Server::public(place));
        let known = self.place.take();
        if let Some(place) = known
            && let Ok(channels) = ask(&place)
        {
            self.place = Some(place.clone());
            return Some((From::Tunarr(place), channels));
        }
        let place = tunarr::find(tunarr::places(&self.typed))?;
        let channels = ask(&place)
            .inspect_err(|why| crate::log::write(&format!("live tv: tunarr doesn't tell its channels: {why}")))
            .ok()?;
        self.place = Some(place.clone());
        Some((From::Tunarr(place), channels))
    }
}

/// None as well when the nas has no channels, or an atlas that doesn't know about them yet
fn from_nas() -> Option<(From, Vec<Channel>)> {
    let link = nas::link()?;
    let answer = link.atlas.atlas(&link.jellyfin.token, "GET", "/api/live", None).ok()?;
    let answer: Value = serde_json::from_slice(&answer).ok()?;
    let ticket = answer["ticket"].as_str()?.to_string();
    let channels = tunarr::from_json(&answer["channels"]);
    (!channels.is_empty()).then_some((From::Nas(ticket), channels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three() -> Vec<Channel> {
        let one = |(number, id): (usize, &str)| Channel {
            id: id.into(),
            number: number as u32 + 1,
            name: id.to_uppercase(),
            programs: Vec::new(),
        };
        ["a", "b", "c"].into_iter().enumerate().map(one).collect()
    }

    #[test]
    fn after_the_last_channel_comes_the_first() {
        let all = three();
        let to = |id: &str, by| further(&all, id, by).map(|one| one.id.as_str());
        assert_eq!((to("a", 1), to("c", 1), to("a", -1)), (Some("b"), Some("a"), Some("c")));
        // one that was deleted while it played
        assert_eq!(to("gone", 1), Some("a"));
        assert_eq!(further(&[], "a", 1), None);
    }

    #[test]
    fn a_stream_comes_from_where_the_channels_do() {
        let mut state = State {
            channels: three(),
            ..State::default()
        };
        assert_eq!(state.stream("a"), None);
        state.from = From::Tunarr("http://nas:8000".into());
        assert_eq!(
            state.stream("a").unwrap(),
            "http://nas:8000/stream/channels/a.m3u8?streamMode=hls"
        );
        // no nas can be reached in a test
        state.from = From::Nas("ticket".into());
        assert_eq!(state.stream("a"), None);
        assert_eq!(state.channel("b").unwrap().number, 2);
    }

    #[test]
    fn a_moment_is_written_as_a_time() {
        // whatever the clock of this pc is set to, half an hour later is another time and a day later the same
        let noon = 1_798_113_600_000;
        assert!(time_of(noon).contains(':') || time_of(noon).contains('.'));
        assert_ne!(time_of(noon), time_of(noon + 1_800_000));
        assert_eq!(time_of(noon), time_of(noon + 86_400_000));
    }
}
