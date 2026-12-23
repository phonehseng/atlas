//! what downloads need: the vpn, the programs and the sites
use super::{
    ACCENT, ADD, ALERT, DONE, EDGE, FOLDER, GAP, GET, GLOW_SETTING, PANEL, RAISED, ROUND, SOFT, TEXT, TOP, button,
    column, mix, prefs, quiet_button,
};
use crate::app::{App, Do};
use crate::gfx::{Canvas, Rect, font, icon};
use crate::tunnel;

const GLOW_SOURCE: u64 = 6 << 32;

/// the vpn only downloads use: which one it is, and how to use another
pub(super) fn vpn(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let wide = usable.min(640.0);
    let mut y = TOP + 8.0 - app.scroll;
    canvas.text("VPN", Rect::new(left, y, usable, 34.0), font(24).bold(), TEXT);
    y += 42.0;
    let now = app.tunnel.clone();
    let own = app.own_vpn.clone();
    let whole = app.settings.flag("vpn_whole_pc", false);
    let words = match &now {
        _ if whole => match &own {
            Some((name, true)) => format!(
                "Downloads go through {name}, which covers everything on this PC. Atlas \
                turns it on when it is off, and leaves it on."
            ),
            Some((name, false)) => format!(
                "Downloads go through {name}, which covers everything on this PC. Atlas \
                can't turn it on, so connect it before you get something."
            ),
            None => "Downloads wait for a VPN that covers everything on this PC, but there is none here now.".into(),
        },
        Some(name) => format!(
            "Downloads go through {name}. Everything else on this PC keeps its normal connection. \
            Atlas turns it on when you get something and off when it is done."
        ),
        None => "A VPN hides your downloads from your internet provider and from strangers. Choose the one you have. \
            Only downloads go through it, and the rest of your PC keeps its normal connection."
            .into(),
    };
    canvas.text(&words, Rect::new(left, y, wide, 200.0), font(15).wrap(), 0xdcdce2);
    y += canvas.measure(&words, font(15).wrap(), wide).1 + 20.0;
    if app.asking {
        canvas.text(
            "Setting it up and trying it out. This can take a minute\u{2026}",
            Rect::new(left, y, usable, 22.0),
            font(15).bold(),
            TEXT,
        );
        return 0.0;
    }
    if let Some(words) = &app.tunnel_words {
        canvas.text(words, Rect::new(left, y, wide, 60.0), font(15).wrap(), ALERT);
        y += canvas.measure(words, font(15).wrap(), wide).1 + 18.0;
    }
    if whole {
        if now.is_some() {
            button(app, canvas, left, y, DONE, "Only for downloads", Do::WholeVpn(false));
            y += 62.0;
        }
        canvas.text(
            "Only for downloads, with",
            Rect::new(left, y, usable, 26.0),
            font(17).bold(),
            TEXT,
        );
        y += 36.0;
    } else if now.is_some() {
        canvas.text(
            "Use another one",
            Rect::new(left, y, usable, 26.0),
            font(17).bold(),
            TEXT,
        );
        y += 36.0;
    }
    for (n, one) in tunnel::PROVIDERS.iter().enumerate() {
        let open = app.provider == Some(n);
        let row = Rect::new(left, y, wide, if open { 126.0 } else { 64.0 });
        let head = Rect { h: 64.0, ..row };
        let glow = app.glow(
            GLOW_SETTING + 100 + n as u64,
            head.holds(app.mouse.0, app.mouse.1) && app.mouse.1 > TOP,
        );
        canvas.round(row, ROUND, if open { PANEL } else { mix(PANEL, RAISED, glow) });
        canvas.text(
            one.name,
            Rect::new(left + 20.0, y + 11.0, wide - 40.0, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            one.about,
            Rect::new(left + 20.0, y + 33.0, wide - 40.0, 20.0),
            font(13),
            SOFT,
        );
        app.zones.push((head, Do::Provider(n)));
        if open {
            let (at, line) = (left + 20.0, y + 70.0);
            if n == 0 {
                button(app, canvas, at, line, DONE, "Set up", Do::ProviderFile);
            } else if one.page.is_empty() {
                button(app, canvas, at, line, FOLDER, "Choose the file", Do::ProviderFile);
            } else {
                let width = button(app, canvas, at, line, GET, "1. Get the file", Do::ProviderPage);
                quiet_button(
                    app,
                    canvas,
                    at + width + 8.0,
                    line,
                    "2. Choose the file",
                    Do::ProviderFile,
                );
            }
        }
        y += row.h + 10.0;
    }
    if let Some((name, _)) = own.filter(|_| !whole) {
        canvas.text(
            "Or for the whole PC",
            Rect::new(left, y + 16.0, usable, 26.0),
            font(17).bold(),
            TEXT,
        );
        y += 52.0;
        let row = Rect::new(left, y, wide, 64.0);
        let glow = app.glow(
            GLOW_SETTING + 150,
            row.holds(app.mouse.0, app.mouse.1) && app.mouse.1 > TOP,
        );
        canvas.round(row, ROUND, mix(PANEL, RAISED, glow));
        canvas.text(
            &format!("Use {name} for everything"),
            Rect::new(left + 20.0, y + 11.0, wide - 40.0, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            "It stays on, also for websites and games. Some of them can get slower.",
            Rect::new(left + 20.0, y + 33.0, wide - 40.0, 20.0),
            font(13),
            SOFT,
        );
        app.zones.push((row, Do::WholeVpn(true)));
        y += 74.0;
    }
    y + app.scroll + EDGE
}

/// the programs behind the downloads: one switch, and their names for whoever wants to know
pub(super) fn programs(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let wide = usable.min(640.0);
    let mut y = TOP + 8.0 - app.scroll;
    canvas.text(
        "Download programs",
        Rect::new(left, y, usable, 34.0),
        font(24).bold(),
        TEXT,
    );
    y += 42.0;
    let state = app.autostart.clone();
    let names = state.names.join(", ");
    let (words, names, change) = match state.on {
        None => ("One moment\u{2026}", String::new(), None),
        Some(_) if names.is_empty() => (
            "Atlas uses a few free programs to find and download things. The setup installs them and connects them for \
                you.",
            String::new(),
            None,
        ),
        Some(false) => (
            "The programs that find and download things start with Windows and always run. Atlas can open them only \
                when you get something, \
             and close them when it is done. Your PC stays quicker, and other devices can't use them while they are \
             closed.",
            format!("Starts with Windows now: {names}"),
            Some(true),
        ),
        Some(true) => (
            "The programs that find and download things only run while Atlas needs them.",
            format!("No longer starts with Windows: {names}"),
            Some(false),
        ),
    };
    canvas.text(words, Rect::new(left, y, wide, 200.0), font(15).wrap(), 0xdcdce2);
    y += canvas.measure(words, font(15).wrap(), wide).1 + 18.0;
    canvas.text(&names, Rect::new(left, y, wide, 200.0), font(13).wrap(), SOFT);
    y += canvas.measure(&names, font(13).wrap(), wide).1 + 22.0;
    match change {
        _ if app.asking => canvas.text(
            "One moment\u{2026}",
            Rect::new(left, y + 10.0, usable, 22.0),
            font(15).bold(),
            TEXT,
        ),
        Some(true) => {
            button(app, canvas, left, y, DONE, "Only when needed", Do::OnlyWhenNeeded(true));
        }
        Some(false) => quiet_button(
            app,
            canvas,
            left - 16.0,
            y,
            "Start with Windows again",
            Do::OnlyWhenNeeded(false),
        ),
        None if state.on.is_some() => {
            button(app, canvas, left, y - 18.0, ADD, "Set up", Do::SetUp);
        }
        None => {}
    }
    canvas.text(
        &state.words,
        Rect::new(left, y + 58.0, wide, 60.0),
        font(15).wrap(),
        ALERT,
    );
    if state.on.is_none() || state.names.is_empty() {
        return 0.0;
    }
    y += if state.words.is_empty() { 74.0 } else { 122.0 };
    canvas.text("New episodes", Rect::new(left, y, usable, 28.0), font(20).bold(), TEXT);
    y += 34.0;
    let words = if state.looks {
        "While these programs run, they look for new episodes and films of everything you follow, and download them."
    } else {
        "New episodes and films are only looked for when you ask. What you get in Atlas still downloads."
    };
    canvas.text(words, Rect::new(left, y, wide, 200.0), font(15).wrap(), 0xdcdce2);
    y += canvas.measure(words, font(15).wrap(), wide).1 + 18.0;
    if state.looks {
        button(app, canvas, left, y, DONE, "Only when I ask", Do::LookAlone(false));
    } else {
        let width = button(app, canvas, left, y, ADD, "Look now", Do::LookNow);
        quiet_button(
            app,
            canvas,
            left + width + 8.0,
            y,
            "Look by themselves again",
            Do::LookAlone(true),
        );
    }
    let looked = app.new_episodes.clone();
    canvas.text(&looked, Rect::new(left, y + 54.0, wide, 44.0), font(15).wrap(), TEXT);
    prefs::doors(app, canvas, (left, y + 110.0, wide)) + app.scroll + EDGE
}

/// the sites downloads come from: a tick for the ones that are on, a click to change that
pub(super) fn sources(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let mut y = TOP + 8.0 - app.scroll;
    canvas.text(
        "Where downloads come from",
        Rect::new(left, y, usable, 34.0),
        font(24).bold(),
        TEXT,
    );
    canvas.text(
        "Atlas looks for films and shows on the sites you turn on here.",
        Rect::new(left, y + 38.0, usable, 22.0),
        font(15),
        SOFT,
    );
    y += 76.0;
    let words = if app.asking && app.sources.is_empty() {
        "Getting the list\u{2026}".into()
    } else if app.asking {
        "One moment\u{2026}".into()
    } else {
        app.notice.clone()
    };
    if !words.is_empty() {
        canvas.text(
            &words,
            Rect::new(left, y, usable, 22.0),
            font(15).bold(),
            if app.asking { TEXT } else { ACCENT },
        );
    }
    y += 34.0;
    if app.sources.is_empty() {
        return 0.0;
    }
    let width = button(app, canvas, left, y, FOLDER, "Load a list", Do::SourcesFile(false));
    quiet_button(
        app,
        canvas,
        left + width + 8.0,
        y,
        "Save my list",
        Do::SourcesFile(true),
    );
    y += 66.0;
    let (on, off): (Vec<_>, Vec<_>) = app.sources.clone().into_iter().partition(|one| one.on.is_some());
    let across = ((usable + GAP) / (300.0 + GAP)).floor().max(1.0);
    let width = ((usable - GAP * (across - 1.0)) / across).floor();
    let mut number = 0;
    for (heading, list) in [("On", on), ("More sites", off)] {
        if list.is_empty() {
            continue;
        }
        canvas.text(heading, Rect::new(left, y, usable, 26.0), font(17).bold(), TEXT);
        y += 36.0;
        for (n, one) in list.iter().enumerate() {
            let column = n % across as usize;
            let place = Rect::new(
                left + column as f32 * (width + GAP),
                y + (n / across as usize) as f32 * 58.0,
                width,
                48.0,
            );
            let glow = app.glow(
                GLOW_SOURCE + number,
                place.holds(app.mouse.0, app.mouse.1) && app.mouse.1 > TOP,
            );
            number += 1;
            canvas.round(place, ROUND, mix(PANEL, RAISED, glow));
            canvas.text(
                if one.on.is_some() { DONE } else { ADD },
                Rect::new(place.x + 15.0, place.y + 16.0, 18.0, 18.0),
                icon(15),
                if one.on.is_some() { ACCENT } else { SOFT },
            );
            canvas.text(
                &one.name,
                Rect::new(place.x + 44.0, place.y + 13.0, width - 100.0, 22.0),
                font(15).bold(),
                TEXT,
            );
            let language = one.language.to_uppercase();
            if language != "EN" {
                canvas.text(
                    &language,
                    Rect::new(place.right() - 40.0, place.y + 15.0, 34.0, 18.0),
                    font(13),
                    SOFT,
                );
            }
            if !app.asking {
                app.zones.push((
                    place,
                    one.on
                        .map(Do::RemoveSource)
                        .unwrap_or_else(|| Do::AddSource(one.site.clone())),
                ));
            }
        }
        y += list.len().div_ceil(across as usize) as f32 * 58.0 + 18.0;
    }
    y + app.scroll + EDGE
}
