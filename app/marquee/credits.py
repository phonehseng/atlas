"""when the video may shrink for the credits, and when it has to come back: the rules, kept apart from the player so
they can be tested without a video

an episode is over when its file is over. the credits only decide the size of the picture, never when to move on"""

SHORTEST = 40       # seconds: a marker shorter than this with video behind it is a title card, not the credits
SCENE = 15          # seconds of video after the credits that count as a scene worth coming back for
EARLIEST = 0.6      # credits don't start before this share of the runtime; a marker that says so is wrong
EARLY_END = 20      # seconds: a file that stops this far before its end broke off, it didn't finish


def window(start, end, dur):
    """(when to shrink, when to come back or None) for a credits marker, or None when it isn't to be trusted"""
    if not dur or not start or start < dur * EARLIEST or start >= dur:
        return None
    end = min(end or dur, dur)
    scene = dur - end > SCENE
    if end <= start or (scene and end - start < SHORTEST):
        return None
    return start, (end if scene else None)


def finished(pos, dur):
    """did playback reach the real end? a dropped connection or a damaged file also reports an end"""
    return not dur or pos is None or pos >= dur - max(EARLY_END, dur * 0.02)
