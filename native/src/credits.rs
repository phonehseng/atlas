//! when the video may shrink for the credits and when it has to come back
//! an episode is over when its file is over: the credits only decide the size of the picture, never when to move on

/// a marker shorter than this with video behind it is a title card, not the credits
const SHORTEST: f64 = 40.0;
/// this much video after the credits counts as a scene worth coming back for
const SCENE: f64 = 15.0;
/// credits don't start before this share of the runtime
const EARLIEST: f64 = 0.6;
/// a file that stops this far before its end broke off, it didn't finish
const EARLY_END: f64 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub shrink_at: f64,
    pub back_at: Option<f64>,
}

/// what a credits marker means for the picture, or None when the marker isn't to be trusted
pub fn window(start: f64, end: f64, duration: f64) -> Option<Window> {
    if duration <= 0.0 || start < duration * EARLIEST || start >= duration {
        return None;
    }
    let end = if end > 0.0 { end.min(duration) } else { duration };
    let scene = duration - end > SCENE;
    if end <= start || (scene && end - start < SHORTEST) {
        return None;
    }
    Some(Window {
        shrink_at: start,
        back_at: scene.then_some(end),
    })
}

/// an intro worth a button to skip it, or None when the marker isn't to be trusted
pub fn intro(start: f64, end: f64, duration: f64) -> Option<(f64, f64)> {
    let length = end - start;
    (duration > 0.0 && start < duration * 0.5 && (15.0..=240.0).contains(&length)).then_some((start, end))
}

/// did playback reach the real end? a dropped connection or a damaged file also reports an end
pub fn finished(position: f64, duration: f64) -> bool {
    duration <= 0.0 || position >= duration - EARLY_END.max(duration * 0.02)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_to_the_end_stay_small() {
        assert_eq!(
            window(1300.0, 1420.0, 1425.0),
            Some(Window {
                shrink_at: 1300.0,
                back_at: None
            })
        );
    }

    #[test]
    fn a_scene_after_the_credits_brings_the_picture_back() {
        // initial d: 125 s of credits, then 27 s of story
        assert_eq!(
            window(1268.0, 1393.0, 1420.0),
            Some(Window {
                shrink_at: 1268.0,
                back_at: Some(1393.0)
            })
        );
    }

    #[test]
    fn a_short_marker_with_story_behind_it_is_ignored() {
        // cyberpunk edgerunners: a 27 s "outro" with more than three minutes of episode after it
        assert_eq!(window(1277.0, 1304.0, 1500.0), None);
    }

    #[test]
    fn a_marker_in_the_middle_is_ignored() {
        assert_eq!(window(500.0, 620.0, 1400.0), None);
    }

    #[test]
    fn only_a_believable_intro_can_be_skipped() {
        assert_eq!(intro(60.0, 150.0, 1420.0), Some((60.0, 150.0)));
        assert_eq!(intro(0.0, 5.0, 1420.0), None);
        assert_eq!(intro(0.0, 900.0, 1420.0), None);
        assert_eq!(intro(1200.0, 1290.0, 1420.0), None);
    }

    #[test]
    fn a_dropped_stream_is_not_the_end() {
        assert!(finished(1419.9, 1420.0));
        assert!(!finished(700.0, 1420.0));
    }
}
