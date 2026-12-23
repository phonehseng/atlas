//! the small pictures above the timeline: a second mpv that shows and plays nothing opens the same file and takes
//! single frames from it. it starts when the mouse first rests on the timeline and closes itself again soon after
use crate::app::{Note, Post};
use crate::mpv::Stills;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// without a wish for this long the second mpv closes and gives its memory back
const REST: Duration = Duration::from_secs(10);
/// frames kept, about 130 kB each at normal size
const KEEP: usize = 150;
/// the timeline is split into this many pieces, each with one frame
const PIECES: f64 = 300.0;

#[derive(Clone, PartialEq)]
pub struct Spot {
    pub path: String,
    pub piece: u32,
    /// where in the video this piece starts, in seconds
    pub at: f64,
    /// the most room the frame may take, in pixels
    pub room: (u32, u32),
}

#[derive(Clone)]
pub struct Frame {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Spot {
    pub fn new(path: &str, share: f64, duration: f64, room: (u32, u32)) -> Self {
        // short videos have no use for more than one frame a second
        let pieces = PIECES.min(duration).max(1.0);
        let piece = (share.clamp(0.0, 1.0) * pieces).min(pieces - 1.0).floor();
        Self {
            path: path.into(),
            piece: piece as u32,
            at: piece * duration / pieces,
            room,
        }
    }
}

pub fn start(post: Post) -> Sender<Spot> {
    let (sender, wishes) = channel();
    std::thread::spawn(move || work(&wishes, &post));
    sender
}

fn work(wishes: &Receiver<Spot>, post: &Post) {
    let mut stills: Option<Stills> = None;
    let mut kept: HashMap<u32, Frame> = HashMap::new();
    let mut open = (String::new(), (0, 0));
    // a file that can't be read is not tried again for every move of the mouse
    let mut broken = String::new();
    loop {
        let wish = if stills.is_some() {
            wishes.recv_timeout(REST)
        } else {
            wishes.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let mut wish = match wish {
            Ok(wish) => wish,
            Err(RecvTimeoutError::Timeout) => {
                stills = None;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // the mouse moved on while the last frame was fetched: only where it is now counts
        while let Ok(newer) = wishes.try_recv() {
            wish = newer;
        }
        if wish.path == broken {
            continue;
        }
        if open != (wish.path.clone(), wish.room) {
            open = (wish.path.clone(), wish.room);
            kept.clear();
            stills = None;
        }
        if let Some(frame) = kept.get(&wish.piece) {
            post.send(Note::Frame(frame.clone()));
            continue;
        }
        let began = Instant::now();
        let first = stills.is_none();
        if first {
            stills = Stills::open(&wish.path, wish.at, wish.room)
                .map_err(|error| crate::log::write(&format!("no frames for the timeline: {error}")))
                .ok();
        }
        let taken = stills
            .as_mut()
            .and_then(|stills| if first { stills.take() } else { stills.take_at(wish.at) });
        let Some((width, height, pixels)) = taken else {
            if first {
                broken = wish.path;
                stills = None;
            }
            continue;
        };
        if first {
            crate::log::write(&format!(
                "first frame for the timeline after {} ms",
                began.elapsed().as_millis()
            ));
        }
        let frame = Frame {
            path: wish.path,
            width,
            height,
            pixels,
        };
        if kept.len() >= KEEP {
            // the one farthest from the mouse is the least likely to be wanted again
            if let Some(far) = kept.keys().copied().max_by_key(|piece| piece.abs_diff(wish.piece)) {
                kept.remove(&far);
            }
        }
        kept.insert(wish.piece, frame.clone());
        post.send(Note::Frame(frame));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_near_each_other_share_a_frame() {
        let at = |share: f64, duration: f64| {
            let wish = Spot::new("film", share, duration, (240, 135));
            (wish.piece, wish.at)
        };
        assert_eq!(at(0.5, 6000.0), (150, 3000.0));
        assert_eq!(at(0.501, 6000.0), at(0.5, 6000.0));
        assert_eq!(at(1.0, 6000.0), (299, 5980.0));
        assert_eq!(at(1.0, 10.0), (9, 9.0));
        assert_eq!(at(0.7, 0.4), (0, 0.0));
    }
}
