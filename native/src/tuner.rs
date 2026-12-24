//! what a tv channel is doing: about to start, starting, playing, or in trouble. it only decides; the window starts the
//! stream when this says so
use std::time::{Duration, Instant};

/// somebody who looks for something flips past channels, and only the one they stop at is started
const SETTLES: Duration = Duration::from_millis(400);
/// a channel nobody was watching takes up to half a minute to begin, and on a busy nas longer
const OPENS: Duration = Duration::from_secs(70);
/// a picture that stands still this long has died, whatever the player says
const STUCK: Duration = Duration::from_secs(20);
/// how long a channel in trouble is started again and again before somebody has to press something
const PATIENCE: Duration = Duration::from_secs(60);
/// after playing this long it is well again
const WELL: Duration = Duration::from_secs(10);
/// after this long a pause it goes on with what is on now
const LONG_PAUSE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// it is started at this moment
    Waiting(Instant),
    Opening(Instant),
    /// since when, and when the picture moved last
    Playing(Instant, Instant),
    Resting(Instant),
    GaveUp,
}

pub struct Tuner {
    /// the id of the channel
    pub channel: String,
    step: Step,
    /// when this trouble began, and how often it was started again since
    trouble: Option<Instant>,
    tries: u32,
    position: f64,
}

impl Tuner {
    /// a channel somebody picked, which is started right away
    pub fn new(channel: &str, now: Instant) -> Self {
        Self {
            channel: channel.to_string(),
            step: Step::Waiting(now),
            trouble: None,
            tries: 0,
            position: 0.0,
        }
    }

    /// the next one while flipping, which waits whether somebody stays with it
    pub fn passing(channel: &str, now: Instant) -> Self {
        Self {
            step: Step::Waiting(now + SETTLES),
            ..Self::new(channel, now)
        }
    }

    /// called several times a second. true: start the stream now
    pub fn tick(&mut self, now: Instant) -> bool {
        match self.step {
            Step::Waiting(until) if now >= until => {
                self.step = Step::Opening(now);
                return true;
            }
            Step::Opening(since) if now - since > OPENS => self.failed(now),
            Step::Playing(_, moved) if now - moved > STUCK => self.failed(now),
            Step::Playing(since, _) if now - since > WELL => {
                self.trouble = None;
                self.tries = 0;
            }
            _ => {}
        }
        false
    }

    /// the first picture is there
    pub fn showing(&mut self, now: Instant) {
        if matches!(self.step, Step::Opening(_)) {
            self.step = Step::Playing(now, now);
        }
    }

    pub fn moved(&mut self, position: f64, now: Instant) {
        if let Step::Playing(_, moved) = &mut self.step
            && position != self.position
        {
            self.position = position;
            *moved = now;
        }
    }

    /// the stream didn't come, or it stopped. a stream only this channel had before says nothing about it
    pub fn failed(&mut self, now: Instant) {
        if !matches!(self.step, Step::Opening(_) | Step::Playing(..)) {
            return;
        }
        let since = *self.trouble.get_or_insert(now);
        self.step = if now - since > PATIENCE {
            Step::GaveUp
        } else {
            Step::Waiting(now + Duration::from_secs(1 << self.tries.min(3)))
        };
        self.tries += 1;
    }

    pub fn paused(&mut self, paused: bool, now: Instant) {
        self.step = match self.step {
            Step::Playing(..) if paused => Step::Resting(now),
            Step::Resting(_) if !paused => Step::Playing(now, now),
            other => other,
        };
    }

    /// somebody pressed play: does it have to be started anew, because it gave up or was paused for long?
    pub fn starts_anew(&self, now: Instant) -> bool {
        match self.step {
            Step::GaveUp => true,
            Step::Resting(since) => now - since > LONG_PAUSE,
            _ => false,
        }
    }

    /// there is a picture to show
    pub fn plays(&self) -> bool {
        matches!(self.step, Step::Playing(..) | Step::Resting(_))
    }

    pub fn gave_up(&self) -> bool {
        self.step == Step::GaveUp
    }

    /// what stands where the picture will be
    pub fn words(&self, name: &str) -> String {
        match self.step {
            Step::GaveUp => {
                format!(
                    "{name} isn't coming through right now. Try another channel, or press Play to try this one again."
                )
            }
            _ if self.trouble.is_some() => format!("Starting {name} again\u{2026}"),
            _ => format!("Starting {name}\u{2026}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn only_the_channel_somebody_stops_at_is_started() {
        let start = Instant::now();
        let mut now = start;
        for id in ["b", "c", "d"] {
            let mut tuner = Tuner::passing(id, now);
            now += Duration::from_millis(150);
            assert!(!tuner.tick(now), "{id} was only passed");
        }
        let mut tuner = Tuner::passing("e", now);
        assert!(!tuner.tick(now));
        assert!(tuner.tick(now + SETTLES));
        assert!(!tuner.tick(now + SETTLES + SECOND), "it is started once");
        // one that was picked doesn't wait
        assert!(Tuner::new("a", start).tick(start));
    }

    #[test]
    fn a_slow_start_is_no_trouble() {
        let start = Instant::now();
        let mut tuner = Tuner::new("a", start);
        assert!(tuner.tick(start));
        assert!(!tuner.tick(start + SECOND * 30));
        assert!(!tuner.plays());
        assert_eq!(tuner.words("Films"), "Starting Films\u{2026}");
        tuner.showing(start + SECOND * 31);
        assert!(tuner.plays());
    }

    #[test]
    fn a_stream_that_dies_is_started_again_for_a_while() {
        let mut now = Instant::now();
        let mut tuner = Tuner::new("a", now);
        tuner.tick(now);
        tuner.showing(now);
        tuner.failed(now);
        // the player may say it more than once
        tuner.failed(now);
        assert_eq!(tuner.words("Films"), "Starting Films again\u{2026}");
        let mut starts = 0;
        for _ in 0..200 {
            now += SECOND;
            if tuner.tick(now) {
                starts += 1;
                tuner.failed(now);
            }
        }
        assert!(tuner.gave_up());
        assert!((6..15).contains(&starts), "{starts}");
        assert!(tuner.words("Films").contains("press Play"));
        assert!(tuner.starts_anew(now));
    }

    #[test]
    fn a_picture_that_stands_still_counts_as_dead_unless_it_is_paused() {
        let start = Instant::now();
        let playing = || {
            let mut tuner = Tuner::new("a", start);
            tuner.tick(start);
            tuner.showing(start);
            tuner.moved(1.0, start + SECOND);
            tuner
        };
        let mut tuner = playing();
        tuner.moved(1.0, start + SECOND * 15);
        tuner.tick(start + SECOND * 22);
        assert!(!tuner.plays());

        let mut tuner = playing();
        tuner.paused(true, start + SECOND * 2);
        tuner.tick(start + SECOND * 25);
        assert!(tuner.plays());
        assert!(!tuner.starts_anew(start + SECOND * 25));
        // by then something else is on
        assert!(tuner.starts_anew(start + SECOND * 40));
        tuner.paused(false, start + SECOND * 25);
        tuner.tick(start + SECOND * 30);
        assert!(tuner.plays());
    }

    #[test]
    fn trouble_long_ago_is_forgotten() {
        let start = Instant::now();
        let mut tuner = Tuner::new("a", start);
        tuner.tick(start);
        tuner.failed(start);
        assert!(tuner.tick(start + SECOND));
        tuner.showing(start + SECOND * 2);
        tuner.moved(1.0, start + SECOND * 14);
        tuner.tick(start + SECOND * 14);
        assert_eq!((tuner.trouble, tuner.tries), (None, 0));
        // hours later it gets its full patience again
        tuner.failed(start + SECOND * 9000);
        assert!(!tuner.gave_up());
    }
}
