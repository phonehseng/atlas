//! windows' own menu for the player's options, so they look and behave like every other menu on the pc
use crate::upscale::Wish;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// "sub" or "audio", the number of the track or "no", and its name
    Track(String, String, String),
    SubtitleSize(f64),
    /// seconds to move the subtitles by; None: back to where they were
    SubtitleTiming(Option<f64>),
    SubtitleFile,
    Speed(f64),
    Upscaling(Wish),
}

pub enum Entry {
    /// words, whether it is the one in use, and what it does
    Choice(String, bool, Pick),
    /// words that can't be chosen
    Words(String),
    Line,
    More(String, Vec<Entry>),
}

/// shows the menu at the mouse and waits for an answer. windows runs its own message loop meanwhile, so the app must
/// not be held by the caller
pub fn show(window: HWND, entries: Vec<Entry>) -> Option<Pick> {
    let mut picks = Vec::new();
    unsafe {
        let menu = build(entries, &mut picks)?;
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let picked = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
            at.x,
            at.y,
            None,
            window,
            None,
        )
        .0;
        let _ = DestroyMenu(menu); // takes the menus inside it along
        (picked as usize)
            .checked_sub(1)
            .filter(|n| *n < picks.len())
            .map(|n| picks.swap_remove(n))
    }
}

/// a choice is numbered by its place in the list, from 1: windows answers 0 when nothing was chosen
fn build(entries: Vec<Entry>, picks: &mut Vec<Pick>) -> Option<HMENU> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for entry in entries {
            // an ampersand would underline the letter after it
            let safe = |words: String| HSTRING::from(words.replace('&', "&&"));
            let _ = match entry {
                Entry::Choice(words, chosen, pick) => {
                    picks.push(pick);
                    AppendMenuW(
                        menu,
                        MF_STRING | if chosen { MF_CHECKED } else { MF_UNCHECKED },
                        picks.len(),
                        &safe(words),
                    )
                }
                Entry::Words(words) => AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &safe(words)),
                Entry::Line => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
                Entry::More(words, inside) => {
                    AppendMenuW(menu, MF_POPUP, build(inside, picks)?.0 as usize, &safe(words))
                }
            };
        }
        Some(menu)
    }
}

/// what choosing this entry would answer; writes the menu to the log
#[cfg(debug_assertions)]
pub fn answer(entries: Vec<Entry>, number: usize) -> Option<Pick> {
    fn read(entries: Vec<Entry>, depth: usize, picks: &mut Vec<Pick>) {
        for entry in entries {
            let indent = "  ".repeat(depth);
            match entry {
                Entry::Choice(words, chosen, pick) => {
                    picks.push(pick);
                    crate::log::write(&format!(
                        "menu {indent}{} {}{words}",
                        picks.len(),
                        if chosen { "* " } else { "" }
                    ));
                }
                Entry::Words(words) => crate::log::write(&format!("menu {indent}- {words}")),
                Entry::Line => {}
                Entry::More(words, inside) => {
                    crate::log::write(&format!("menu {indent}> {words}"));
                    read(inside, depth + 1, picks);
                }
            }
        }
    }
    let mut picks = Vec::new();
    read(entries, 0, &mut picks);
    number
        .checked_sub(1)
        .filter(|n| *n < picks.len())
        .map(|n| picks.swap_remove(n))
}
