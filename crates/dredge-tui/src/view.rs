//! Drawing: `draw(frame, state, theme)` turns a [`State`] into cells. No input, no queries.
//!
//! Rows carry the color (RFC 0004): every folder row has a bar whose length is its share of
//! the folder and whose cells are colored by what kind of data it holds.

use dredge_render::Ink;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget, Wrap};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::state::{
    fmt_count, progress_text, Cat, Entry, Insight, Level, Overview, Progress, Scan, State, View,
    HINT_MIN_HEIGHT, INSIGHT_LINES, MIN_HEIGHT, MIN_WIDTH,
};

/// How colors are emitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    TrueColor,
    Ansi256,
    /// `NO_COLOR`: bars drawn with one plain glyph per kind, and no colors.
    Plain,
}

impl Theme {
    /// `NO_COLOR` turns color off; `COLORTERM` picks 24-bit color, else the 256-color palette.
    pub fn detect() -> Theme {
        let env = |k: &str| std::env::var(k).ok();
        Theme::from_env(
            std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
            env("COLORTERM").as_deref(),
        )
    }

    pub fn from_env(no_color: bool, colorterm: Option<&str>) -> Theme {
        if no_color {
            Theme::Plain
        } else if matches!(colorterm, Some("truecolor" | "24bit")) {
            Theme::TrueColor
        } else {
            Theme::Ansi256
        }
    }

    fn ink(self, ink: Ink) -> Color {
        match self {
            Theme::TrueColor => {
                let (r, g, b) = ink.rgb();
                Color::Rgb(r, g, b)
            }
            Theme::Ansi256 => Color::Indexed(ink.xterm256()),
            Theme::Plain => Color::Reset,
        }
    }

    fn accent(self, rgb: (u8, u8, u8), xterm: u8) -> Style {
        match self {
            Theme::TrueColor => Style::new().fg(Color::Rgb(rgb.0, rgb.1, rgb.2)),
            Theme::Ansi256 => Style::new().fg(Color::Indexed(xterm)),
            Theme::Plain => Style::new(),
        }
    }

    /// One accent per meaning, as in the CLI: orange marks a cleanup hint, amber a warning.
    fn hint(self) -> Style {
        self.accent((234, 88, 12), 208)
    }

    fn warn(self) -> Style {
        self.accent((229, 165, 10), 214)
    }

    /// The empty part of a bar: a faint line the filled cells grow along.
    fn track(self) -> Style {
        self.accent((51, 54, 60), 237)
    }

    fn ink_style(self, ink: Ink) -> Style {
        match self {
            Theme::Plain => Style::new(),
            t => Style::new().fg(t.ink(ink)),
        }
    }
}

const DIM: Style = Style::new().fg(Color::DarkGray);
const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
const ERROR: Style = Style::new().fg(Color::Red).add_modifier(Modifier::BOLD);

/// Cells in a row's bar on a wide enough terminal.
pub const BAR_CELLS: usize = 24;
const MARKER: &str = "\u{258c} ";
const PARTIAL: [char; 7] = [
    '\u{258f}', '\u{258e}', '\u{258d}', '\u{258c}', '\u{258b}', '\u{258a}', '\u{2589}',
];

pub fn draw(f: &mut Frame, s: &State, theme: Theme) {
    let area = f.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let msg = Paragraph::new(format!(
            "Terminal too small (need {MIN_WIDTH}x{MIN_HEIGHT})"
        ))
        .wrap(Wrap { trim: true });
        f.render_widget(msg, area);
        return;
    }
    let w = area.width;
    let body = inset(Rect::new(0, 1, w, area.height - 2));
    let edge = inset(Rect::new(0, 0, w, 1));
    let buf = f.buffer_mut();
    header(buf, s, edge, theme);
    if s.help {
        help(buf, body);
    } else {
        match s.view {
            View::Browse => browse(buf, s, body, theme),
            View::Kinds => kinds(buf, s, body, theme),
            View::Insights => insights(buf, s, body),
        }
    }
    status(
        buf,
        s,
        Rect::new(edge.x, area.height - 1, edge.width, 1),
        theme,
    );
    if theme == Theme::Plain {
        for cell in &mut buf.content {
            cell.set_fg(Color::Reset).set_bg(Color::Reset);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Text helpers (widths count display columns)

pub const CONTROL_MARKER: &str = "(contains control characters)";

fn fit(s: &str, width: usize) -> String {
    let owned = dredge_render::sanitize(s);
    let s = owned.as_str();
    if UnicodeWidthStr::width(s) <= width {
        return s.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let n = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + n > width - 1 {
            break;
        }
        out.push(c);
        used += n;
    }
    out.push('…');
    out
}

fn fit_tail(s: &str, width: usize) -> String {
    let owned = dredge_render::sanitize(s);
    let s = owned.as_str();
    if UnicodeWidthStr::width(s) <= width {
        return s.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut tail = Vec::new();
    let mut used = 0;
    for c in s.chars().rev() {
        let n = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + n > width - 1 {
            break;
        }
        tail.push(c);
        used += n;
    }
    format!("…{}", tail.into_iter().rev().collect::<String>())
}

fn lpad(s: &str, w: usize) -> String {
    format!(
        "{}{s}",
        " ".repeat(w.saturating_sub(UnicodeWidthStr::width(s)))
    )
}

fn pad(s: &str, w: usize) -> String {
    format!(
        "{s}{}",
        " ".repeat(w.saturating_sub(UnicodeWidthStr::width(s)))
    )
}

fn width_of(spans: &[Span]) -> usize {
    spans
        .iter()
        .map(|sp| UnicodeWidthStr::width(sp.content.as_ref()))
        .sum()
}

/// Last line of defense: no control character from file-derived text reaches the terminal.
fn clean(mut line: Line<'_>) -> Line<'static> {
    for span in &mut line.spans {
        span.content = dredge_render::sanitize(&span.content).into();
    }
    Line {
        spans: line
            .spans
            .into_iter()
            .map(|sp| Span::styled(sp.content.into_owned(), sp.style))
            .collect(),
        style: line.style,
        alignment: line.alignment,
    }
}

fn put(buf: &mut Buffer, rect: Rect, row: usize, line: Line) {
    if row < usize::from(rect.height) {
        buf.set_line(rect.x, rect.y + row as u16, &clean(line), rect.width);
    }
}

/// `~` for the home folder, as the CLI prints paths. Display only.
fn tilde(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if h.len() > 1 && path.starts_with(&h) => {
            let rest = &path[h.len()..];
            if rest.is_empty() {
                "~".into()
            } else if rest.starts_with('/') {
                format!("~{rest}")
            } else {
                path.to_string()
            }
        }
        _ => path.to_string(),
    }
}

/// A path as two spans, faint parent and plain leaf, cut in the parent's middle to fit `max`.
/// `dir` adds the trailing `/` a folder gets everywhere else.
fn path_spans(p: &str, dir: bool, max: usize) -> (Vec<Span<'static>>, usize) {
    let home = std::env::var("HOME").ok();
    let (parent, leaf) = dredge_render::human::fit_path(p, home.as_deref(), dir, max);
    let w = UnicodeWidthStr::width(parent.as_str()) + UnicodeWidthStr::width(leaf.as_str());
    (vec![Span::styled(parent, DIM), Span::raw(leaf)], w)
}

/// Left text and a right-aligned note on one line; the note is dropped when it does not fit.
fn split_line(left: Vec<Span<'static>>, right: Span<'static>, w: usize) -> Line<'static> {
    let lw = width_of(&left);
    let rw = UnicodeWidthStr::width(right.content.as_ref());
    let mut spans = left;
    if lw + 2 + rw <= w {
        spans.push(Span::raw(" ".repeat(w - lw - rw)));
        spans.push(right);
    }
    Line::from(spans)
}

/// Two columns of margin on each side once the terminal is wide enough to spare them.
fn inset(body: Rect) -> Rect {
    let m = if body.width >= 40 { 2 } else { 0 };
    Rect::new(body.x + m, body.y, body.width - 2 * m, body.height)
}

fn share_text(p: Option<f64>) -> String {
    match p {
        None => String::new(),
        Some(p) if p > 0.0 && p < 1.0 => "<1%".into(),
        Some(p) => format!("{p:.0}%"),
    }
}

// ---------------------------------------------------------------------------------------------
// Header and footer

/// Snapshots older than this are flagged in amber, the same week the CLI uses.
const STALE_SECS: u64 = dredge_render::human::STALE_SECS;

/// `dredge › ~/Development/nebula` on the left; scan progress or the snapshot's age on the right.
fn header(buf: &mut Buffer, s: &State, rect: Rect, theme: Theme) {
    let w = usize::from(rect.width);
    let (right, right_style) = match (&s.scan, &s.overview) {
        (Scan::Running(p), _) => (format!("scanning \u{b7} {}", progress_text(p)), DIM),
        (Scan::Idle, Some(o)) => {
            let mut parts: Vec<String> = Vec::new();
            if let Some(l) = &o.label {
                parts.push(l.clone());
            }
            if let Some(f) = &o.fs {
                parts.push(f.clone());
            }
            let age = dredge_render::human::age(o.age_secs);
            if o.age_secs > STALE_SECS {
                parts.push(format!("! scanned {age} ago"));
                (parts.join(" \u{b7} "), theme.warn())
            } else {
                parts.push(format!("scanned {age} ago"));
                (parts.join(" \u{b7} "), DIM)
            }
        }
        (Scan::Idle, None) if s.loaded => ("no snapshot".into(), DIM),
        (Scan::Idle, None) => (String::new(), DIM),
    };
    let here = match (s.view, s.current()) {
        (View::Browse, Some(l)) => l.listing.path.as_str(),
        _ => s.root.as_str(),
    };
    let lead = "dredge \u{203a} ";
    let rw = UnicodeWidthStr::width(right.as_str());
    let path_w = w
        .saturating_sub(lead.len() + if rw > 0 { rw + 2 } else { 0 })
        .max(8);
    let left = vec![
        Span::styled("dredge", BOLD),
        Span::styled(" \u{203a} ", DIM),
        Span::styled(fit_tail(&tilde(here), path_w), BOLD),
    ];
    put(
        buf,
        rect,
        0,
        split_line(left, Span::styled(right, right_style), w),
    );
}

type Keys = &'static [(&'static str, &'static str)];

/// Key hints for the footer: the view's own keys on the left, help and quit on the right.
fn hints(s: &State) -> (Keys, Keys) {
    const END: Keys = &[("?", "help"), ("q", "quit")];
    if s.help {
        return (&[("esc", "close help")], &[("q", "quit")]);
    }
    let file = s
        .current()
        .and_then(Level::selected)
        .is_some_and(|e| !e.is_dir);
    let left: Keys = match s.view {
        View::Browse if s.stack.is_empty() && s.scanning() => &[("esc", "cancel scan")],
        View::Browse if s.stack.is_empty() => &[("r", "scan")],
        View::Browse if file => &[
            ("\u{2190}", "back"),
            ("/", "filter"),
            ("tab", "kinds"),
            ("i", "insights"),
            ("y", "copy path"),
        ],
        View::Browse => &[
            ("\u{21b5}", "open"),
            ("\u{2190}", "back"),
            ("/", "filter"),
            ("tab", "kinds"),
            ("i", "insights"),
            ("y", "copy"),
        ],
        View::Kinds => &[
            ("\u{21b5}", "show in folder"),
            ("y", "copy path"),
            ("esc", "back"),
        ],
        View::Insights => &[
            ("\u{21b5}", "show in folder"),
            ("y", "copy command"),
            ("esc", "back"),
        ],
    };
    (left, END)
}

/// Bold keys and dim labels. Pairs that do not fit are dropped from the end, never cut.
fn key_spans(keys: Keys, w: usize) -> (Vec<Span<'static>>, usize) {
    let mut spans = Vec::new();
    let mut used = 0;
    for (k, label) in keys {
        let gap = if spans.is_empty() { 0 } else { 3 };
        let n = gap + UnicodeWidthStr::width(*k) + 1 + UnicodeWidthStr::width(*label);
        if used + n > w {
            break;
        }
        if gap > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(*k, BOLD));
        spans.push(Span::styled(format!(" {label}"), DIM));
        used += n;
    }
    (spans, used)
}

fn hint_line(s: &State, w: usize) -> Line<'static> {
    let (left, right) = hints(s);
    // Help and quit stay visible; the view's own keys give way first.
    let (r, rw) = key_spans(right, w);
    let room = if w >= rw + 4 + 12 { w - rw - 4 } else { w };
    let (mut spans, lw) = key_spans(left, room);
    if lw + 4 + rw <= w {
        spans.push(Span::raw(" ".repeat(w - lw - rw)));
        spans.extend(r);
    }
    Line::from(spans)
}

/// The prompt line while `/` owns the keyboard.
fn prompt(s: &State, w: usize, theme: Theme) -> Option<Line<'static>> {
    if !s.filtering || s.view != View::Browse || s.help {
        return None;
    }
    let level = s.current()?;
    let shown = level.visible().len();
    let total = level.listing.entries.len();
    Some(split_line(
        vec![
            Span::styled("/ ", BOLD.patch(theme.hint())),
            Span::raw(fit(&level.filter, w.saturating_sub(4))),
            Span::styled("\u{258f}", BOLD),
        ],
        Span::styled(format!("{shown} of {total}  Enter keep  Esc clear"), DIM),
        w,
    ))
}

fn status(buf: &mut Buffer, s: &State, rect: Rect, theme: Theme) {
    let w = usize::from(rect.width);
    let line = if let Some(p) = prompt(s, w, theme) {
        p
    } else {
        match &s.status {
            Some(st) => Line::styled(
                fit(&st.text, w),
                if st.error { ERROR } else { Style::new() },
            ),
            None => hint_line(s, w),
        }
    };
    put(buf, rect, 0, line);
}

// ---------------------------------------------------------------------------------------------
// Bars

/// The cells of a bar `cells` wide filled to `frac`, split by `mix` (largest first): a glyph
/// and its kind for each filled cell, then `None` for the empty track. The last filled cell
/// may be a partial block, and anything above zero shows at least a sliver.
pub fn mix_cells(mix: &[(Ink, u64)], frac: f64, cells: usize) -> Vec<Option<(char, Ink)>> {
    let frac = if frac.is_finite() {
        frac.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut eighths = (frac * cells as f64 * 8.0).round() as usize;
    if frac > 0.0 && cells > 0 {
        eighths = eighths.max(1);
    }
    let (full, rem) = (eighths / 8, eighths % 8);
    let filled = full + usize::from(rem > 0);
    let total: u64 = mix.iter().map(|(_, b)| b).sum();
    // Each cell takes the kind found at its middle, so a kind's cells follow its share.
    let ink_at = |i: usize| -> Ink {
        if total == 0 {
            return Ink::Other;
        }
        let at = (i as f64 + 0.5) / filled as f64 * total as f64;
        let mut seen = 0u64;
        for (ink, b) in mix {
            seen += b;
            if at < seen as f64 {
                return *ink;
            }
        }
        mix.last().map_or(Ink::Other, |(ink, _)| *ink)
    };
    (0..cells)
        .map(|i| {
            if i < full {
                Some(('\u{2588}', ink_at(i)))
            } else if i == full && rem > 0 {
                Some((PARTIAL[rem - 1], ink_at(i)))
            } else {
                None
            }
        })
        .collect()
}

/// A bar as spans: runs of one kind share a span. In the plain theme each kind draws its own
/// glyph and a partial cell rounds to a whole one, so the split still reads without color.
fn bar_spans(mix: &[(Ink, u64)], frac: f64, cells: usize, theme: Theme) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run = String::new();
    let mut run_style = Style::new();
    for cell in mix_cells(mix, frac, cells) {
        let (ch, style) = match cell {
            Some((_, ink)) if theme == Theme::Plain => (ink.plain_glyph(), Style::new()),
            Some((ch, ink)) => (ch, theme.ink_style(ink)),
            None if theme == Theme::Plain => (' ', Style::new()),
            None => ('\u{2500}', theme.track()),
        };
        if style != run_style && !run.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut run), run_style));
        }
        run_style = style;
        run.push(ch);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, run_style));
    }
    spans
}

/// The kinds present in some rows, largest first, as `█ developer  █ other`.
fn key_line(mix: &[(Ink, u64)], w: usize, theme: Theme) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for (ink, _) in mix {
        let swatch = if theme == Theme::Plain {
            ink.plain_glyph()
        } else {
            '\u{2588}'
        };
        let n = usize::from(!spans.is_empty()) * 3 + 2 + ink.name().len();
        if used + n > w {
            break;
        }
        if !spans.is_empty() {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(format!("{swatch} "), theme.ink_style(*ink)));
        spans.push(Span::styled(ink.name(), DIM));
        used += n;
    }
    Line::from(spans)
}

/// Bytes by kind across `entries`, largest first.
fn kinds_in<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<(Ink, u64)> {
    let mut totals: Vec<(Ink, u64)> = Vec::new();
    for e in entries {
        for &(ink, b) in &e.mix {
            match totals.iter_mut().find(|(i, _)| *i == ink) {
                Some(t) => t.1 += b,
                None => totals.push((ink, b)),
            }
        }
    }
    totals.retain(|(_, b)| *b > 0);
    totals.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.name().cmp(b.0.name())));
    totals
}

/// Column widths shared by every row of a list: marker, size, share, bar, then the name.
#[derive(Clone, Copy)]
struct Cols {
    size: usize,
    bar: usize,
}

const SHARE_W: usize = 4;
const NAME_MIN: usize = 16;

impl Cols {
    fn new(w: usize, size: usize) -> Cols {
        let size = size.max(4);
        let fixed = 2 + size + 2 + SHARE_W + 2;
        let bar = w.saturating_sub(fixed + 2 + NAME_MIN).min(BAR_CELLS);
        Cols {
            size,
            bar: if bar >= 8 { bar } else { 0 },
        }
    }

    /// Where the name starts.
    fn name_at(self) -> usize {
        2 + self.size + 2 + SHARE_W + 2 + if self.bar > 0 { self.bar + 2 } else { 0 }
    }

    /// Marker, size, share and bar as spans.
    fn lead(
        self,
        selected: bool,
        size: &str,
        share: &str,
        bar: Vec<Span<'static>>,
        strong: Style,
    ) -> Vec<Span<'static>> {
        let mut spans = vec![
            Span::styled(if selected { MARKER } else { "  " }, BOLD),
            Span::styled(lpad(size, self.size), strong),
            Span::styled(format!("  {}  ", lpad(share, SHARE_W)), DIM),
        ];
        if self.bar > 0 {
            spans.extend(bar);
            spans.push(Span::raw("  "));
        }
        spans
    }
}

// ---------------------------------------------------------------------------------------------
// Browse

fn browse(buf: &mut Buffer, s: &State, body: Rect, theme: Theme) {
    let w = usize::from(body.width);
    let Some(level) = s.current() else {
        if let Scan::Running(p) = &s.scan {
            return scanning(buf, s, p, body, theme);
        }
        let msg = if s.loaded && s.overview.is_none() {
            format!(
                "No snapshot for {} yet.\nPress r to scan it.",
                tilde(&s.root)
            )
        } else {
            "Loading\u{2026}".to_string()
        };
        for (i, l) in msg.lines().enumerate() {
            put(buf, body, i + 1, Line::raw(fit(l, w)));
        }
        return;
    };
    let l = &level.listing;
    let visible = level.visible();
    put(buf, body, 0, lead(s, level, visible.len(), w));
    put(
        buf,
        body,
        1,
        key_line(&kinds_in(visible.iter().map(|&i| &l.entries[i])), w, theme),
    );
    let tall = s.size.1 >= HINT_MIN_HEIGHT;
    let rows = Rect::new(
        body.x,
        body.y + 3,
        body.width,
        body.height.saturating_sub(3 + if tall { 2 } else { 0 }),
    );
    if tall {
        put(
            buf,
            body,
            usize::from(body.height) - 1,
            hint_row(s, w, theme),
        );
    }
    let cols = Cols::new(
        w,
        l.entries
            .iter()
            .map(|e| UnicodeWidthStr::width(e.human.as_str()))
            .max()
            .unwrap_or(0),
    );
    let up = usize::from(level.up_row());
    if visible.is_empty() {
        if up == 1 {
            put(buf, rows, 0, up_line(s, level, level.on_up(), cols));
        }
        let msg = if l.entries.is_empty() {
            "Empty folder. \u{2190} goes back.".to_string()
        } else {
            format!(
                "Nothing here matches \u{201c}{}\u{201d}. Esc clears the filter.",
                level.filter
            )
        };
        put(
            buf,
            rows,
            up,
            Line::styled(fit(&format!("  {msg}"), w), DIM),
        );
        return;
    }
    let end = (level.offset + usize::from(rows.height)).min(up + visible.len());
    for r in level.offset..end {
        let selected = r == level.sel;
        let line = if r < up {
            up_line(s, level, selected, cols)
        } else {
            entry_line(&l.entries[visible[r - up]], selected, cols, w, theme)
        };
        put(buf, rows, r - level.offset, line);
    }
}

/// `316.1 GiB · 8 items, largest first`, with the volume's free space at the scan root.
fn lead(s: &State, level: &Level, shown: usize, w: usize) -> Line<'static> {
    let l = &level.listing;
    let n = l.entries.len();
    let mut facts = if level.filter.is_empty() {
        format!(
            " \u{b7} {n} {}, largest first",
            if n == 1 { "item" } else { "items" }
        )
    } else {
        format!(
            " \u{b7} {shown} of {n} match \u{201c}{}\u{201d}",
            level.filter
        )
    };
    if l.remaining > 0 {
        facts.push_str(&format!(" (+{} more)", fmt_count(l.remaining as u64)));
    }
    let left = vec![
        Span::styled(l.human.clone(), BOLD),
        Span::styled(facts, DIM),
    ];
    let at_root = std::path::Path::new(&l.path) == std::path::Path::new(&s.root);
    let right = match &s.overview {
        Some(o) if at_root => volume_text(o),
        _ => String::new(),
    };
    if width_of(&left) > w {
        return Line::styled(fit(&format!("{}{}", l.human, left[1].content), w), DIM);
    }
    split_line(left, Span::styled(right, DIM), w)
}

/// `82.1 GiB free of 494.4 GiB` when the root is a volume.
fn volume_text(o: &Overview) -> String {
    match (o.free_bytes, o.total_bytes.filter(|t| *t > 0)) {
        (Some(f), Some(t)) => format!(
            "{} free of {}",
            dredge_core::util::human_bytes(f),
            dredge_core::util::human_bytes(t)
        ),
        _ => String::new(),
    }
}

fn entry_line(e: &Entry, selected: bool, cols: Cols, w: usize, theme: Theme) -> Line<'static> {
    let faint = !e.is_dir || e.bytes == 0;
    let strong = if selected { BOLD } else { Style::new() };
    let name_style = match (selected, faint) {
        (true, _) => BOLD,
        (false, true) => DIM,
        (false, false) => Style::new(),
    };
    let frac = e.pct_of_parent.unwrap_or(0.0) / 100.0;
    let mut spans = cols.lead(
        selected,
        &e.human,
        &share_text(e.pct_of_parent),
        bar_spans(&e.mix, frac, cols.bar, theme),
        strong,
    );
    let name = if e.is_dir {
        format!("{}/", e.name)
    } else {
        e.name.clone()
    };
    spans.push(Span::styled(
        fit(&name, w.saturating_sub(cols.name_at())),
        name_style,
    ));
    Line::from(spans)
}

/// `../  parent`: the row that goes up a level, in the name lane.
fn up_line(s: &State, level: &Level, selected: bool, cols: Cols) -> Line<'static> {
    let parent = std::path::Path::new(&level.listing.path)
        .parent()
        .map(|p| tilde(&p.to_string_lossy()))
        .unwrap_or_default();
    let _ = s;
    Line::from(vec![
        Span::styled(if selected { MARKER } else { "  " }, BOLD),
        Span::raw(" ".repeat(cols.name_at() - 2)),
        Span::styled("../", if selected { BOLD } else { Style::new() }),
        Span::styled(format!("  {parent}"), DIM),
    ])
}

/// The last body row: the largest cleanup hint inside this folder.
fn hint_row(s: &State, w: usize, theme: Theme) -> Line<'static> {
    if s.insights.is_none() {
        return Line::styled("\u{25c6} looking for cleanup hints\u{2026}", DIM);
    }
    let Some((top, n)) = s.hint_here() else {
        return Line::default();
    };
    let here = s
        .current()
        .map_or(s.root.as_str(), |l| l.listing.path.as_str());
    let rel = std::path::Path::new(&top.path)
        .strip_prefix(here)
        .ok()
        .filter(|r| !r.as_os_str().is_empty())
        .map_or_else(|| top.path.clone(), |r| r.to_string_lossy().into_owned());
    // `n` counts the hints in this folder; `i` lists every hint under the root.
    let right = format!("{n} here \u{b7} i all");
    let lead = format!("{} reclaimable in ", top.human);
    let room = w.saturating_sub(2 + UnicodeWidthStr::width(lead.as_str()) + right.len() + 3);
    let (path, _) = path_spans(&rel, true, room.max(8));
    let mut left = vec![
        Span::styled("\u{25c6} ", theme.hint()),
        Span::styled(top.human.clone(), BOLD),
        Span::styled(" reclaimable in ", DIM),
    ];
    left.extend(path);
    split_line(left, Span::styled(right, DIM), w)
}

/// The scanning screen before there is anything to browse: what has been read so far, and a
/// percentage only when there is an honest total to compare against.
fn scanning(buf: &mut Buffer, s: &State, p: &Progress, area: Rect, theme: Theme) {
    let w = usize::from(area.width);
    let h = usize::from(area.height);
    let mut row = usize::from(h >= 12);
    put(
        buf,
        area,
        row,
        Line::from(vec![
            Span::styled("Scanning ", DIM),
            Span::styled(fit_tail(&tilde(&s.root), w.saturating_sub(9)), BOLD),
        ]),
    );
    row += 1 + usize::from(h >= 12);
    put(
        buf,
        area,
        row,
        Line::from(vec![
            Span::styled(dredge_core::util::human_bytes(p.bytes), BOLD),
            Span::styled("  read so far", DIM),
        ]),
    );
    row += 1;
    let secs = p.elapsed_ms as f64 / 1000.0;
    let mut facts = format!(
        "{} files \u{b7} {} folders \u{b7} {}",
        fmt_count(p.files),
        fmt_count(p.dirs),
        elapsed(p.elapsed_ms)
    );
    if secs >= 1.0 {
        facts.push_str(&format!(
            " \u{b7} {} files/s",
            fmt_count((p.files as f64 / secs) as u64)
        ));
    }
    put(buf, area, row, Line::styled(fit(&facts, w), DIM));
    row += 1;
    if p.errors > 0 {
        put(
            buf,
            area,
            row,
            Line::styled(
                format!(
                    "! {} {} could not be read so far",
                    fmt_count(p.errors),
                    if p.errors == 1 { "folder" } else { "folders" }
                ),
                theme.warn(),
            ),
        );
        row += 1;
    }
    row += 1;
    match p.expected_bytes.filter(|e| *e > 0) {
        Some(total) => {
            let frac = (p.bytes as f64 / total as f64).min(0.99);
            let cells = w.saturating_sub(24).min(48);
            let mut spans = bar_spans(&[(Ink::Caches, 1)], frac, cells, theme);
            spans.push(Span::styled(format!("  {:.0}%", frac * 100.0), BOLD));
            // An estimate only once the rate has settled.
            if secs >= 2.0 && frac >= 0.02 {
                let left = (secs / frac - secs).max(1.0);
                spans.push(Span::styled(
                    format!("  about {} left", elapsed((left * 1000.0) as u64)),
                    DIM,
                ));
            }
            put(buf, area, row, Line::from(spans));
            row += 1;
            put(
                buf,
                area,
                row,
                Line::styled(fit("measured against the volume's used space", w), DIM),
            );
        }
        None => put(
            buf,
            area,
            row,
            Line::styled(
                fit(
                    "no percentage: a folder's size is only known once it has been read",
                    w,
                ),
                DIM,
            ),
        ),
    }
    row += 2;
    row = live_rows(buf, p, area, row, theme);
    let threads = match p.threads {
        0 => String::new(),
        1 => "reading with 1 thread, low priority so the machine stays usable".into(),
        n => format!("reading with {n} threads, low priority so the machine stays usable"),
    };
    put(buf, area, row, Line::styled(fit(&threads, w), DIM));
    row += 1;
    put(
        buf,
        area,
        row,
        Line::styled(
            fit(
                if p.live.is_empty() {
                    "folders appear when the scan finishes"
                } else {
                    "\u{2026} still counting \u{b7} colors and Enter come when the scan finishes"
                },
                w,
            ),
            DIM,
        ),
    );
}

/// The root's children as the scan reads them, largest first, from row `row`. Returns the row
/// after them. Bars are grey: a folder's kinds are only known once the scan has finished.
fn live_rows(buf: &mut Buffer, p: &Progress, area: Rect, mut row: usize, theme: Theme) -> usize {
    let w = usize::from(area.width);
    // Keep a blank line, the threads line and the note below the rows.
    let room = usize::from(area.height).saturating_sub(row + 3);
    if p.live.is_empty() || room < 3 {
        return row;
    }
    let fits = if p.live.len() + usize::from(p.live_more > 0) <= room {
        p.live.len()
    } else {
        room - 1
    };
    let shown = &p.live[..fits];
    let rest = p.live.len() - fits + p.live_more;
    let sizes: Vec<String> = shown
        .iter()
        .map(|l| dredge_core::util::human_bytes(l.bytes))
        .collect();
    let cols = Cols::new(
        w,
        sizes
            .iter()
            .map(|t| UnicodeWidthStr::width(t.as_str()))
            .max()
            .unwrap_or(0),
    );
    let total = p.bytes.max(1) as f64;
    for (l, size) in shown.iter().zip(&sizes) {
        let pct = (l.bytes as f64 / total * 100.0).min(100.0);
        let frac = pct / 100.0;
        let size_style = if l.done { Style::new() } else { DIM };
        let mut spans = cols.lead(
            false,
            size,
            &share_text(Some(pct)),
            bar_spans(&[(Ink::Other, 1)], frac, cols.bar, theme),
            size_style,
        );
        let mut name = if l.is_dir {
            format!("{}/", l.name)
        } else {
            l.name.clone()
        };
        if !l.done {
            name.push_str(" \u{2026}");
        }
        spans.push(Span::styled(
            fit(&name, w.saturating_sub(cols.name_at())),
            if l.done { Style::new() } else { DIM },
        ));
        put(buf, area, row, Line::from(spans));
        row += 1;
    }
    if rest > 0 {
        put(
            buf,
            area,
            row,
            Line::styled(format!("  + {} more", fmt_count(rest as u64)), DIM),
        );
        row += 1;
    }
    row + 1
}

fn elapsed(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..=9 => format!("{:.1}s", ms as f64 / 1000.0),
        10..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs / 60 % 60),
    }
}

// ---------------------------------------------------------------------------------------------
// Kinds

/// One screen row of Kinds: a kind, or one of its largest paths.
enum KindRow<'a> {
    Kind(&'a Cat),
    Path(&'a Cat, usize),
}

fn kinds(buf: &mut Buffer, s: &State, body: Rect, theme: Theme) {
    let w = usize::from(body.width);
    let Some(o) = &s.overview else { return };
    let n = o.cats.len();
    let left = vec![
        Span::styled(o.used_human.clone(), BOLD),
        Span::styled(
            format!(
                " in {} \u{b7} {n} {}, largest paths of each",
                tilde(&s.root),
                if n == 1 { "kind" } else { "kinds" }
            ),
            DIM,
        ),
    ];
    put(
        buf,
        body,
        0,
        split_line(left, Span::styled(volume_text(o), DIM), w),
    );
    let area = Rect::new(
        body.x,
        body.y + 2,
        body.width,
        body.height.saturating_sub(2),
    );
    if o.cats.is_empty() {
        put(
            buf,
            area,
            0,
            Line::styled("  No space used under this path.", DIM),
        );
        return;
    }
    let mut rows: Vec<KindRow> = Vec::new();
    for c in &o.cats {
        rows.push(KindRow::Kind(c));
        rows.extend((0..c.top.len()).map(|p| KindRow::Path(c, p)));
    }
    let selected_path = s.kind_path();
    let sel_row = rows
        .iter()
        .position(|r| matches!(r, KindRow::Path(c, p) if Some(c.top[*p].as_str()) == selected_path))
        .unwrap_or(0);
    let offset = sel_row.saturating_sub(usize::from(area.height).saturating_sub(1));
    let sizes: Vec<String> = o
        .cats
        .iter()
        .flat_map(|c| {
            std::iter::once(c.human.clone()).chain(
                c.top_bytes
                    .iter()
                    .map(|b| dredge_core::util::human_bytes(*b)),
            )
        })
        .collect();
    let cols = Cols::new(
        w,
        sizes
            .iter()
            .map(|x| UnicodeWidthStr::width(x.as_str()))
            .max()
            .unwrap_or(0),
    );
    let used = o.used_bytes.max(1) as f64;
    for (i, row) in rows.iter().enumerate().skip(offset) {
        let line = match row {
            KindRow::Kind(c) => {
                let mut spans = cols.lead(
                    false,
                    &c.human,
                    &share_text(Some(c.share)),
                    bar_spans(&[(c.ink, 1)], c.share / 100.0, cols.bar, theme),
                    BOLD,
                );
                spans.push(Span::styled(
                    c.ink.name(),
                    BOLD.patch(theme.ink_style(c.ink)),
                ));
                Line::from(spans)
            }
            KindRow::Path(c, p) => {
                let selected = i == sel_row;
                let bytes = c.top_bytes.get(*p).copied().unwrap_or(0);
                let size = if bytes > 0 {
                    dredge_core::util::human_bytes(bytes)
                } else {
                    String::new()
                };
                let share = (bytes > 0).then(|| bytes as f64 / used * 100.0);
                let mut spans = cols.lead(
                    selected,
                    &size,
                    &share_text(share),
                    bar_spans(&[(c.ink, 1)], bytes as f64 / used, cols.bar, theme),
                    if selected { BOLD } else { Style::new() },
                );
                let room = w.saturating_sub(cols.name_at() + 2);
                let (mut path, _) = path_spans(&c.top[*p], true, room);
                if selected {
                    path = path.into_iter().map(|sp| sp.patch_style(BOLD)).collect();
                }
                spans.push(Span::raw("  "));
                spans.extend(path);
                Line::from(spans)
            }
        };
        put(buf, area, i - offset, line);
    }
}

// ---------------------------------------------------------------------------------------------
// Insights

/// The command as displayed: control characters made visible, with a marker when there were any.
fn command_shown(cmd: &str) -> String {
    if cmd.chars().any(dredge_render::is_unsafe_char) {
        format!("{}  {CONTROL_MARKER}", dredge_render::sanitize(cmd))
    } else {
        cmd.to_string()
    }
}

fn insight_lines(i: &Insight, selected: bool, w: usize) -> [Line<'static>; INSIGHT_LINES] {
    let head = if selected { BOLD } else { Style::new() };
    [
        Line::from(vec![
            Span::styled(if selected { MARKER } else { "  " }, BOLD),
            Span::styled(
                fit(&format!("{}  {}", i.human, i.message), w.saturating_sub(2)),
                head,
            ),
        ]),
        Line::styled(
            format!("  {}", fit_tail(&tilde(&i.path), w.saturating_sub(2))),
            DIM,
        ),
        Line::from(vec![
            Span::styled("  $ ", DIM),
            Span::raw(fit(
                &command_shown(&i.suggested_command),
                w.saturating_sub(4),
            )),
        ]),
    ]
}

fn insights(buf: &mut Buffer, s: &State, body: Rect) {
    let w = usize::from(body.width);
    put(
        buf,
        body,
        0,
        Line::styled(
            fit(
                "Cleanup hints: y copies a command to the clipboard, dredge never runs it",
                w,
            ),
            DIM,
        ),
    );
    let area = Rect::new(
        body.x,
        body.y + 1,
        body.width,
        body.height.saturating_sub(1),
    );
    let Some(list) = &s.insights else {
        put(buf, area, 0, Line::styled("Loading\u{2026}", DIM));
        return;
    };
    if list.is_empty() {
        put(
            buf,
            area,
            0,
            Line::styled("No cleanup hints under this path.", DIM),
        );
        return;
    }
    let slots = usize::from(area.height) / INSIGHT_LINES;
    for (k, ins) in list
        .iter()
        .enumerate()
        .skip(s.insight_offset)
        .take(slots.max(1))
    {
        let base = (k - s.insight_offset) * INSIGHT_LINES;
        for (j, line) in insight_lines(ins, k == s.insight_sel, w)
            .into_iter()
            .enumerate()
        {
            put(buf, area, base + j, line);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Help

fn help(buf: &mut Buffer, body: Rect) {
    Clear.render(body, buf);
    let rows = [
        ("\u{2191} \u{2193} j k", "move; PgUp PgDn Home End jump"),
        (
            "\u{21b5} \u{2192} l",
            "open a folder, or show a path in its folder",
        ),
        (
            "\u{2190} h \u{232b} Esc",
            "back up one folder (Esc clears a filter first)",
        ),
        ("/", "filter this folder by name"),
        ("~", "back to the scan root"),
        ("Tab", "space by kind, with the largest paths of each"),
        ("i", "cleanup hints"),
        ("y", "copy the selected path, or a hint's command"),
        ("r", "rescan in the background (Esc at the root cancels)"),
        ("?", "this help"),
        ("q Ctrl-C", "quit"),
    ];
    let w = usize::from(body.width);
    put(buf, body, 0, Line::styled("Keys", BOLD));
    for (i, (k, d)) in rows.iter().enumerate() {
        put(
            buf,
            body,
            i + 1,
            Line::from(vec![
                Span::styled(pad(k, 14), BOLD),
                Span::raw(fit(d, w.saturating_sub(14))),
            ]),
        );
    }
    put(
        buf,
        body,
        rows.len() + 2,
        Line::styled(
            fit(
                "dredge only reads: it never deletes, moves or runs anything.",
                w,
            ),
            DIM,
        ),
    );
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    use super::*;
    use crate::state::{update, Event, Key, Listing, Live, Progress, State};

    fn cat(ink: Ink, bytes: u64, top: &[&str]) -> Cat {
        Cat {
            ink,
            bytes,
            human: dredge_core::util::human_bytes(bytes),
            share: bytes as f64 / (600 << 20) as f64 * 100.0,
            files: 12,
            top: top.iter().map(|s| s.to_string()).collect(),
            top_bytes: top.iter().map(|_| bytes / 2).collect(),
        }
    }

    fn overview() -> Overview {
        Overview {
            path: "/data".into(),
            used_bytes: 600 << 20,
            used_human: "600.0 MiB".into(),
            total_bytes: Some(1000 << 20),
            free_bytes: Some(400 << 20),
            label: Some("Data".into()),
            fs: Some("apfs".into()),
            age_secs: 7300,
            cats: vec![
                cat(
                    Ink::Developer,
                    300 << 20,
                    &["/data/proj/node_modules", "/data/proj/target"],
                ),
                cat(Ink::Photos, 200 << 20, &["/data/pics"]),
                cat(Ink::Caches, 100 << 20, &[]),
            ],
        }
    }

    fn entry(dir: &str, name: &str, is_dir: bool, bytes: u64, mix: &[(Ink, u64)]) -> Entry {
        Entry {
            name: name.into(),
            path: format!("{dir}/{name}"),
            is_dir,
            bytes,
            human: dredge_core::util::human_bytes(bytes),
            pct_of_parent: Some(bytes as f64 / (600 << 20) as f64 * 100.0),
            mix: mix.to_vec(),
        }
    }

    fn root_listing() -> Listing {
        Listing {
            path: "/data".into(),
            human: "600.0 MiB".into(),
            entries: vec![
                entry(
                    "/data",
                    "proj",
                    true,
                    400 << 20,
                    &[(Ink::Developer, 300 << 20), (Ink::Other, 100 << 20)],
                ),
                entry(
                    "/data",
                    "pics",
                    true,
                    200 << 20,
                    &[(Ink::Photos, 200 << 20)],
                ),
                entry("/data", "notes.txt", false, 4096, &[(Ink::Documents, 4096)]),
                entry("/data", "empty", true, 0, &[]),
            ],
            remaining: 0,
        }
    }

    fn home(size: (u16, u16)) -> State {
        let s = update(
            State::new("/data", size),
            Event::Overview(Ok(Some(overview()))),
        )
        .0;
        update(s, Event::Browsed(Ok(root_listing()))).0
    }

    fn render(s: &State, theme: Theme) -> Buffer {
        let mut t = Terminal::new(TestBackend::new(s.size.0, s.size.1)).unwrap();
        t.draw(|f| draw(f, s, theme)).unwrap();
        t.backend().buffer().clone()
    }

    fn text(b: &Buffer) -> String {
        (0..b.area.height)
            .map(|y| {
                (0..b.area.width)
                    .map(|x| b[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn row_with(b: &Buffer, needle: &str) -> Option<(u16, String)> {
        text(b)
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains(needle))
            .map(|(y, l)| (y as u16, l.to_string()))
    }

    fn press(s: State, k: Key) -> State {
        update(s, Event::Key(k)).0
    }

    fn insights(n: usize) -> Vec<Insight> {
        (0..n)
            .map(|i| Insight {
                human: format!("{i} GiB"),
                message: format!("message number {i}"),
                path: format!("/data/proj/p{i}"),
                suggested_command: format!("rm -rf /data/proj/p{i}"),
            })
            .collect()
    }

    #[test]
    fn browse_at_80x24_follows_the_board() {
        let s = update(home((80, 24)), Event::Insights(Ok(insights(3)))).0;
        let b = render(&s, Theme::TrueColor);
        let t = text(&b);
        for want in [
            "dredge \u{203a} /data",
            "Data \u{b7} apfs \u{b7} scanned 2 h ago",
            "600.0 MiB \u{b7} 4 items, largest first",
            "400.0 MiB free of 1000.0 MiB",
            "developer   \u{2588} photos   \u{2588} other   \u{2588} documents",
            "proj/",
            "pics/",
            "notes.txt",
            "empty/",
            "\u{25c6} 0 GiB reclaimable in proj/p0/",
            "3 here \u{b7} i all",
            "\u{21b5} open",
            "tab kinds",
            "i insights",
            "? help",
            "q quit",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
        assert!(!t.contains("NAME"), "no column header");
        // The selected row is marked, and its name starts after the bar.
        let (y, line) = row_with(&b, "proj/").unwrap();
        assert!(line.starts_with(&format!("  {MARKER}")), "{line}");
        assert!(line.contains("400.0 MiB   67%  "), "{line}");
        let col = |l: &str, needle: &str| UnicodeWidthStr::width(&l[..l.find(needle).unwrap()]);
        let name_x = col(&line, "proj/");
        assert_eq!(name_x, 2 + Cols::new(76, 9).name_at(), "{line}");
        // Files and empty folders are faint.
        let (fy, fline) = row_with(&b, "notes.txt").unwrap();
        let fx = col(&fline, "notes.txt") as u16;
        assert_eq!(b[(fx, fy)].fg, Color::DarkGray);
        assert_ne!(b[(name_x as u16, y)].fg, Color::DarkGray);
    }

    #[test]
    fn row_bars_are_colored_by_kind() {
        let b = render(&home((80, 24)), Theme::TrueColor);
        let (y, _) = row_with(&b, "proj/").unwrap();
        let start = 2 + 2 + 9 + 2 + SHARE_W as u16 + 2;
        let cells: Vec<_> = (0..BAR_CELLS as u16)
            .map(|i| b[(start + i, y)].clone())
            .collect();
        let dev = Theme::TrueColor.ink(Ink::Developer);
        let other = Theme::TrueColor.ink(Ink::Other);
        // 67% of 24 cells: 16 cells, three quarters Developer, then Other, then the track.
        assert!(cells[..12]
            .iter()
            .all(|c| c.fg == dev && c.symbol() == "\u{2588}"));
        assert!(cells[12..16].iter().all(|c| c.fg == other));
        assert!(cells[16..].iter().all(|c| c.symbol() == "\u{2500}"));
    }

    #[test]
    fn mix_cells_fill_split_and_round() {
        let mix = [(Ink::Developer, 3), (Ink::Photos, 1)];
        let c = mix_cells(&mix, 1.0, 8);
        let inks: Vec<_> = c.iter().map(|x| x.unwrap().1).collect();
        assert_eq!(&inks[..6], &[Ink::Developer; 6]);
        assert_eq!(&inks[6..], &[Ink::Photos; 2]);
        // A partial last cell.
        let c = mix_cells(&mix, 0.625, 4);
        assert_eq!(c[2].unwrap().0, '\u{258c}');
        assert_eq!(c[3], None);
        // Anything above zero shows a sliver; zero shows none.
        assert_eq!(mix_cells(&mix, 1e-9, 24)[0].unwrap().0, '\u{258f}');
        assert!(mix_cells(&mix, 0.0, 24).iter().all(Option::is_none));
        assert!(mix_cells(&[], 0.5, 4)[0].is_some_and(|(_, i)| i == Ink::Other));
        assert!(mix_cells(&mix, f64::NAN, 4).iter().all(Option::is_none));
        assert_eq!(mix_cells(&mix, 2.0, 4).len(), 4);
    }

    #[test]
    fn plain_theme_draws_kind_glyphs_and_no_colors() {
        let b = render(&home((80, 24)), Theme::Plain);
        assert!(b
            .content
            .iter()
            .all(|c| c.fg == Color::Reset && c.bg == Color::Reset));
        let (_, line) = row_with(&b, "proj/").unwrap();
        assert!(line.contains("============!!!!"), "{line}");
        let t = text(&b);
        assert!(t.contains("= developer"), "{t}");
    }

    #[test]
    fn narrow_terminals_drop_the_bar_before_the_name() {
        let b = render(&home((40, 12)), Theme::TrueColor);
        let (_, line) = row_with(&b, "proj/").unwrap();
        assert!(!line.contains('\u{2588}'), "{line}");
        assert!(row_with(&b, "notes.txt").is_some());
    }

    #[test]
    fn header_shows_the_folder_and_flags_stale_snapshots() {
        let s = press(home((80, 24)), Key::Enter);
        let s = update(
            s,
            Event::Browsed(Ok(Listing {
                path: "/data/proj".into(),
                human: "400.0 MiB".into(),
                entries: vec![entry("/data/proj", "src", true, 1, &[(Ink::Developer, 1)])],
                remaining: 0,
            })),
        )
        .0;
        let t = text(&render(&s, Theme::TrueColor));
        assert!(
            t.lines()
                .next()
                .unwrap()
                .contains("dredge \u{203a} /data/proj"),
            "{t}"
        );
        assert!(t.contains("../  /data"), "{t}");
        assert!(
            !t.contains("free of"),
            "volume totals only at the root: {t}"
        );
        let mut o = overview();
        o.age_secs = 9 * 86_400;
        let mut s = home((80, 24));
        s.overview = Some(o);
        let head = text(&render(&s, Theme::TrueColor))
            .lines()
            .next()
            .unwrap()
            .to_string();
        assert!(head.contains("! scanned 9 days ago"), "{head}");
    }

    #[test]
    fn kinds_list_each_kind_with_its_largest_paths() {
        let s = press(home((90, 24)), Key::Tab);
        let b = render(&s, Theme::TrueColor);
        let t = text(&b);
        for want in [
            "600.0 MiB in /data \u{b7} 3 kinds, largest paths of each",
            "300.0 MiB   50%",
            "developer",
            "photos",
            "caches",
            "150.0 MiB   25%",
            "/data/proj/node_modules/",
            "/data/pics/",
            "\u{21b5} show in folder",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
        let (_, line) = row_with(&b, "node_modules").unwrap();
        assert!(line.contains(MARKER), "{line}");
        let s = press(press(s, Key::Down), Key::Down);
        let (_, line) = row_with(&render(&s, Theme::TrueColor), "/data/pics").unwrap();
        assert!(line.contains(MARKER), "{line}");
    }

    #[test]
    fn scanning_screen_is_honest_about_progress() {
        let scan = |expected: Option<u64>| {
            let (s, _) = update(State::new("/data", (80, 24)), Event::Overview(Ok(None)));
            let p = Progress {
                files: 120_000,
                dirs: 9_000,
                bytes: 300 << 20,
                errors: 2,
                elapsed_ms: 4_000,
                threads: 2,
                expected_bytes: expected,
                ..Progress::default()
            };
            text(&render(&update(s, Event::Progress(p)).0, Theme::TrueColor))
        };
        let t = scan(Some(600 << 20));
        for want in [
            "Scanning /data",
            "300.0 MiB  read so far",
            "120,000 files \u{b7} 9,000 folders \u{b7} 4.0s \u{b7} 30,000 files/s",
            "! 2 folders could not be read so far",
            "50%",
            "about 4.0s left",
            "reading with 2 threads",
            "folders appear when the scan finishes",
            "esc cancel scan",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
        let t = scan(None);
        assert!(t.contains("no percentage") && !t.contains("50%"), "{t}");
        // Past the expected total the bar holds at 99% instead of claiming done.
        let t = scan(Some(100 << 20));
        assert!(t.contains("99%"), "{t}");
    }

    #[test]
    fn scanning_fills_in_the_root_folders() {
        let live = |name: &str, bytes: u64, done: bool| Live {
            name: name.into(),
            is_dir: true,
            bytes,
            done,
        };
        let p = Progress {
            bytes: 400 << 20,
            live: vec![
                live("Projects", 300 << 20, false),
                live("Pictures", 80 << 20, true),
                live("Music", 20 << 20, true),
            ],
            live_more: 4,
            ..Progress::default()
        };
        let at = |size: (u16, u16)| {
            let (s, _) = update(State::new("/data", size), Event::Overview(Ok(None)));
            text(&render(
                &update(s, Event::Progress(p.clone())).0,
                Theme::TrueColor,
            ))
        };
        let t = at((80, 24));
        let line = |name: &str| t.lines().find(|l| l.contains(name)).unwrap().to_string();
        assert!(line("Projects/").contains("300.0 MiB") && line("Projects/").contains("75%"));
        assert!(line("Projects/").contains("Projects/ \u{2026}"), "{t}");
        assert!(!line("Pictures/").contains('\u{2026}'), "{t}");
        assert!(t.contains("+ 4 more"), "{t}");
        assert!(
            t.contains("colors and Enter come when the scan finishes"),
            "{t}"
        );
        // Too short for rows: the counters stay, the rows go.
        let t = at((80, 12));
        assert!(t.contains("read so far") && !t.contains("Projects/"), "{t}");
    }

    #[test]
    fn a_cancelled_first_scan_offers_r() {
        let (s, _) = update(State::new("/data", (80, 24)), Event::Overview(Ok(None)));
        let t = text(&render(&press(s, Key::Esc), Theme::TrueColor));
        assert!(
            t.contains("No snapshot for /data yet.") && t.contains("press r to scan"),
            "{t}"
        );
    }

    #[test]
    fn insights_list_shows_message_and_command_and_scrolls() {
        let s = press(home((80, 24)), Key::Char('i'));
        let mut s = update(s, Event::Insights(Ok(insights(30)))).0;
        let t = text(&render(&s, Theme::TrueColor));
        assert!(
            t.contains("message number 0") && t.contains("$ rm -rf /data/proj/p0"),
            "{t}"
        );
        assert!(t.contains("dredge never runs it"), "{t}");
        for _ in 0..15 {
            s = press(s, Key::Down);
        }
        let t = text(&render(&s, Theme::TrueColor));
        assert!(t.contains("message number 15"), "{t}");
        assert!(!t.contains("number 0 "), "{t}");
    }

    #[test]
    fn insights_show_sanitized_command_with_marker() {
        let mut s = home((100, 24));
        s.view = View::Insights;
        s.insights = Some(vec![Insight {
            human: "1 GiB".into(),
            message: "m\x1b[2Jx".into(),
            path: "/p\x07q".into(),
            suggested_command: "rm -rf '/p\x1b]52;c;AA\x07'".into(),
        }]);
        let b = render(&s, Theme::TrueColor);
        let t = text(&b);
        assert!(t.contains(CONTROL_MARKER), "{t}");
        assert!(t.contains("\\u{1b}"), "{t}");
        for y in 0..b.area.height {
            for x in 0..b.area.width {
                let sym = b.cell((x, y)).unwrap().symbol();
                assert!(sym.chars().all(|c| !c.is_control()), "{sym:?}");
            }
        }
    }

    #[test]
    fn filter_prompt_and_empty_states() {
        let s = press(home((80, 24)), Key::Char('/'));
        let s = press(press(s, Key::Char('p')), Key::Char('i'));
        let t = text(&render(&s, Theme::TrueColor));
        assert!(t.contains("/ pi") && t.contains("1 of 4"), "{t}");
        assert!(t.contains("1 of 4 match \u{201c}pi\u{201d}"), "{t}");
        let s = press(s, Key::Char('z'));
        let t = text(&render(&s, Theme::TrueColor));
        assert!(t.contains("Nothing here matches"), "{t}");
        let s = press(press(s, Key::Esc), Key::Enter);
        let s = update(
            s,
            Event::Browsed(Ok(Listing {
                path: "/data/proj".into(),
                human: "0 B".into(),
                entries: vec![],
                remaining: 0,
            })),
        )
        .0;
        let t = text(&render(&s, Theme::TrueColor));
        assert!(t.contains("Empty folder.") && t.contains("../"), "{t}");
    }

    #[test]
    fn long_browse_list_scrolls_with_the_selection() {
        let mut l = root_listing();
        l.entries = (0..200)
            .map(|i| {
                entry(
                    "/data",
                    &format!("d{i:03}"),
                    true,
                    1 << 20,
                    &[(Ink::Other, 1)],
                )
            })
            .collect();
        let mut s = update(home((80, 24)), Event::Browsed(Ok(l))).0;
        s.stack.remove(0);
        for _ in 0..150 {
            s = press(s, Key::Down);
        }
        let b = render(&s, Theme::TrueColor);
        let (_, line) = row_with(&b, "d150/").unwrap();
        assert!(line.contains(MARKER), "{line}");
        assert!(row_with(&b, "d000/").is_none());
    }

    #[test]
    fn error_status_shows_in_red() {
        let s = update(home((80, 24)), Event::Browsed(Err("boom: gone".into()))).0;
        let b = render(&s, Theme::TrueColor);
        let last: String = (0..80).map(|x| b[(x, 23)].symbol().to_string()).collect();
        assert!(last.contains("boom: gone"));
        assert_eq!(b[(2, 23)].fg, Color::Red);
    }

    #[test]
    fn help_lists_the_keys() {
        let t = text(&render(
            &press(home((80, 24)), Key::Char('?')),
            Theme::TrueColor,
        ));
        for want in [
            "Tab",
            "space by kind",
            "cleanup hints",
            "never deletes",
            "esc close help",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
    }

    #[test]
    fn every_view_survives_every_size() {
        let h = update(home((80, 24)), Event::Insights(Ok(insights(4)))).0;
        let (scan, _) = update(State::new("/data", (80, 24)), Event::Overview(Ok(None)));
        let views = [
            h.clone(),
            press(h.clone(), Key::Tab),
            press(h.clone(), Key::Char('i')),
            press(h.clone(), Key::Char('?')),
            press(h.clone(), Key::Char('/')),
            scan,
            State::new("/data", (80, 24)),
        ];
        for v in views {
            for w in [1, 19, 20, 21, 30, 39, 40, 41, 60, 79, 120, 300] {
                for ht in [1, 5, 6, 7, 10, 13, 14, 24, 60] {
                    let (s, _) = update(v.clone(), Event::Resize(w, ht));
                    for theme in [Theme::TrueColor, Theme::Ansi256, Theme::Plain] {
                        render(&s, theme);
                    }
                }
            }
        }
    }

    #[test]
    fn unicode_fitting_uses_display_columns() {
        for width in 0..10 {
            for text in ["界界界abc", "e\u{301}界界xyz"] {
                assert!(UnicodeWidthStr::width(fit(text, width).as_str()) <= width);
                assert!(UnicodeWidthStr::width(fit_tail(text, width).as_str()) <= width);
            }
        }
    }

    #[test]
    fn theme_from_env() {
        assert_eq!(Theme::from_env(true, Some("truecolor")), Theme::Plain);
        assert_eq!(Theme::from_env(false, Some("24bit")), Theme::TrueColor);
        assert_eq!(Theme::from_env(false, None), Theme::Ansi256);
    }
}
