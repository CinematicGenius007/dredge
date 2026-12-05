//! The pure state machine: `update(state, event) -> (state, effects)`. No terminal, no I/O, no
//! engine. Every number shown comes from data the runner fetched from `Engine` and delivered as
//! an [`Event`]; effects are requests the runner carries out.
//!
//! The TUI is folder-first (RFC 0004): it opens on the scan root's folders, largest first, and
//! every screen answers the same keys. `↵ → l` open, `← h ⌫ Esc` go back, `Tab` shows space by
//! kind, `i` shows cleanup hints.

use std::path::Path;

use dredge_render::Ink;

/// A key, already decoded from the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Backspace,
    Esc,
    Tab,
    CtrlC,
    Char(char),
}

/// One kind (category) row, mapped from `Engine::categories`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cat {
    pub ink: Ink,
    pub bytes: u64,
    pub human: String,
    pub share: f64,
    pub files: u64,
    pub top: Vec<String>,
    /// Allocated bytes of each `top` path, in the same order (0 when unknown).
    pub top_bytes: Vec<u64>,
}

/// The scan root's totals and kinds, from `Engine::categories` and `Engine::run(Volumes)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Overview {
    pub path: String,
    pub used_bytes: u64,
    pub used_human: String,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    /// Volume label and file system, when the root is a mount point.
    pub label: Option<String>,
    pub fs: Option<String>,
    pub age_secs: u64,
    /// Non-empty kinds only, largest first.
    pub cats: Vec<Cat>,
}

/// One child row, mapped from `Engine` browse output.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub bytes: u64,
    pub human: String,
    pub pct_of_parent: Option<f64>,
    /// What the entry holds by kind, largest first (`Engine::mix_within`). Colors the row's bar.
    pub mix: Vec<(Ink, u64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub path: String,
    pub human: String,
    pub entries: Vec<Entry>,
    /// Entries not shown because of the row limit.
    pub remaining: usize,
}

/// One cleanup hint, mapped from `Engine::insights`.
#[derive(Clone, Debug, PartialEq)]
pub struct Insight {
    pub human: String,
    pub message: String,
    pub path: String,
    pub suggested_command: String,
}

/// A child of the root while a scan runs: its size so far, and whether that size is final.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub name: String,
    pub is_dir: bool,
    pub bytes: u64,
    pub done: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    /// Folders that could not be read so far.
    pub errors: u64,
    pub elapsed_ms: u64,
    pub threads: usize,
    /// What the scan should reach: the volume's used bytes when the root is a mount point.
    /// `None` means no honest percentage exists, so none is shown.
    pub expected_bytes: Option<u64>,
    /// The root's largest children so far, largest first. Empty until the root is listed.
    pub live: Vec<Live>,
    /// Children of the root not in `live`.
    pub live_more: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scan {
    Idle,
    Running(Progress),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Folders, largest first. Where the TUI opens and where every other view returns.
    Browse,
    /// Space by kind, each with its largest paths (`Tab`).
    Kinds,
    /// Cleanup hints (`i`).
    Insights,
}

/// Something that happened: input, a terminal change, or a result the runner fetched.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Key(Key),
    Resize(u16, u16),
    /// `Ok(None)`: there is no snapshot for the root yet.
    Overview(Result<Option<Overview>, String>),
    Browsed(Result<Listing, String>),
    Insights(Result<Vec<Insight>, String>),
    Progress(Progress),
    ScanDone(Result<(), String>),
}

/// A request for the runner. The state machine never performs I/O itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Browse(String),
    Insights,
    Scan,
    /// Stop the running scan. The previous snapshot is kept.
    CancelScan,
    /// Text for the clipboard (OSC 52). It is only ever copied, never run.
    CopyText(String),
    Quit,
}

/// One level of the browse stack. `sel` and `offset` index the rows on screen: `../` (when
/// shown) and then the visible (filtered) entries.
#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub listing: Listing,
    pub sel: usize,
    pub offset: usize,
    /// Case-insensitive substring filter on entry names; empty shows everything.
    pub filter: String,
    /// The folder has a parent inside the scan root, shown as a `../` row above the entries.
    pub up: bool,
}

impl Level {
    fn new(listing: Listing, up: bool) -> Level {
        let mut l = Level {
            listing,
            sel: 0,
            offset: 0,
            filter: String::new(),
            up,
        };
        l.sel = l.first_entry();
        l
    }

    /// The `../` row is showing: the folder has a parent and no filter is narrowing it.
    pub fn up_row(&self) -> bool {
        self.up && self.filter.is_empty()
    }

    /// Rows the cursor moves over: `../` (when shown) and then the visible entries.
    pub fn row_count(&self) -> usize {
        usize::from(self.up_row()) + self.visible().len()
    }

    /// The cursor is on `../`.
    pub fn on_up(&self) -> bool {
        self.up_row() && self.sel == 0
    }

    /// Row of the first entry, or `../` in an empty folder.
    fn first_entry(&self) -> usize {
        usize::from(self.up_row() && !self.visible().is_empty())
    }

    /// Indices into `listing.entries` of the rows the filter lets through, in order.
    pub fn visible(&self) -> Vec<usize> {
        if self.filter.is_empty() {
            return (0..self.listing.entries.len()).collect();
        }
        let needle = self.filter.to_lowercase();
        self.listing
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    /// The entry under the cursor; `None` on `../`.
    pub fn selected(&self) -> Option<&Entry> {
        let i = self.sel.checked_sub(usize::from(self.up_row()))?;
        self.visible()
            .get(i)
            .and_then(|&i| self.listing.entries.get(i))
    }
}

/// What the next browse result is for. The runner only loads paths; the state machine
/// remembers why it asked.
#[derive(Clone, Debug, PartialEq)]
pub enum Pending {
    /// Opened a child: push it.
    Push,
    /// Went above the bottom of the stack, showed a path in its folder, or reloaded after a
    /// scan: the result becomes the whole stack, with the row on the way to `select` selected.
    Replace { select: Option<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub root: String,
    pub size: (u16, u16),
    /// `None` until loaded, or when there is no snapshot.
    pub overview: Option<Overview>,
    pub loaded: bool,
    pub view: View,
    pub stack: Vec<Level>,
    pub pending: Pending,
    /// `/` owns the keyboard: typing edits the current folder's filter.
    pub filtering: bool,
    /// Folder to show again once a finished scan's snapshot is loaded.
    pub reopen: Option<String>,
    /// Index into [`State::kind_paths`] of the selected path in Kinds.
    pub kind_sel: usize,
    pub insights: Option<Vec<Insight>>,
    pub insight_sel: usize,
    pub insight_offset: usize,
    pub scan: Scan,
    pub status: Option<Status>,
    pub help: bool,
    pub quit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub error: bool,
}

pub const MIN_WIDTH: u16 = 20;
pub const MIN_HEIGHT: u16 = 6;
/// Lines each insight takes in the list: message, path, command.
pub const INSIGHT_LINES: usize = 3;
/// Browse row limit passed to the engine (its maximum).
pub const BROWSE_LIMIT: usize = 1000;
/// From this height Browse keeps a blank line and the cleanup hint line above the footer.
pub const HINT_MIN_HEIGHT: u16 = 14;

impl State {
    pub fn new(root: impl Into<String>, size: (u16, u16)) -> State {
        State {
            root: root.into(),
            size,
            overview: None,
            loaded: false,
            view: View::Browse,
            stack: Vec::new(),
            pending: Pending::Push,
            filtering: false,
            reopen: None,
            kind_sel: 0,
            insights: None,
            insight_sel: 0,
            insight_offset: 0,
            scan: Scan::Idle,
            status: None,
            help: false,
            quit: false,
        }
    }

    pub fn too_small(&self) -> bool {
        self.size.0 < MIN_WIDTH || self.size.1 < MIN_HEIGHT
    }

    pub fn cats(&self) -> &[Cat] {
        self.overview.as_ref().map_or(&[], |o| &o.cats)
    }

    pub fn scanning(&self) -> bool {
        matches!(self.scan, Scan::Running(_))
    }

    /// Rows for a list under one line of text (Kinds, Insights): header, lead and footer are
    /// fixed.
    pub fn list_rows(&self) -> usize {
        usize::from(self.size.1).saturating_sub(3).max(1)
    }

    /// Rows for browse entries: header, lead, key line, a blank line and the footer are fixed,
    /// plus the hint line and its gap on a tall enough terminal.
    pub fn browse_rows(&self) -> usize {
        let hint = if self.size.1 >= HINT_MIN_HEIGHT { 2 } else { 0 };
        usize::from(self.size.1).saturating_sub(5 + hint).max(1)
    }

    /// The folder Browse is showing.
    pub fn current(&self) -> Option<&Level> {
        self.stack.last()
    }

    /// The selectable rows of Kinds: `(kind, path)` index pairs, in screen order.
    pub fn kind_paths(&self) -> Vec<(usize, usize)> {
        self.cats()
            .iter()
            .enumerate()
            .flat_map(|(c, cat)| (0..cat.top.len()).map(move |p| (c, p)))
            .collect()
    }

    /// The path selected in Kinds.
    pub fn kind_path(&self) -> Option<&str> {
        let (c, p) = *self.kind_paths().get(self.kind_sel)?;
        self.cats().get(c)?.top.get(p).map(String::as_str)
    }

    /// The largest cleanup hint inside the folder Browse shows, and how many there are.
    pub fn hint_here(&self) -> Option<(&Insight, usize)> {
        let here = self
            .current()
            .map_or(self.root.as_str(), |l| &l.listing.path);
        let list = self.insights.as_deref()?;
        let mut inside = list.iter().filter(|i| Path::new(&i.path).starts_with(here));
        let first = inside.next()?;
        Some((first, 1 + inside.count()))
    }

    fn insight_slots(&self) -> usize {
        (self.list_rows() / INSIGHT_LINES).max(1)
    }

    fn err(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: true,
        });
    }

    fn note(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: false,
        });
    }
}

/// Keep `sel` inside the window of `slots` items starting at `offset`.
pub fn adjust_offset(sel: usize, offset: usize, slots: usize) -> usize {
    let slots = slots.max(1);
    if sel < offset {
        sel
    } else if sel >= offset + slots {
        sel + 1 - slots
    } else {
        offset
    }
}

fn step(sel: usize, len: usize, key: Key, page: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let last = len - 1;
    match key {
        Key::Up | Key::Char('k') => sel.saturating_sub(1),
        Key::Down | Key::Char('j') => (sel + 1).min(last),
        Key::PageUp => sel.saturating_sub(page),
        Key::PageDown => (sel + page).min(last),
        Key::Home => 0,
        Key::End => last,
        _ => sel,
    }
}

fn is_nav(key: Key) -> bool {
    matches!(
        key,
        Key::Up
            | Key::Down
            | Key::PageUp
            | Key::PageDown
            | Key::Home
            | Key::End
            | Key::Char('j')
            | Key::Char('k')
    )
}

fn is_open(key: Key) -> bool {
    matches!(key, Key::Enter | Key::Right | Key::Char('l'))
}

fn is_back(key: Key) -> bool {
    matches!(key, Key::Left | Key::Char('h') | Key::Backspace | Key::Esc)
}

pub fn fmt_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Human text for a running scan, used by the header.
pub fn progress_text(p: &Progress) -> String {
    format!(
        "{} files, {} dirs, {}",
        fmt_count(p.files),
        fmt_count(p.dirs),
        dredge_core::util::human_bytes(p.bytes)
    )
}

pub fn update(mut s: State, event: Event) -> (State, Vec<Effect>) {
    let mut fx = Vec::new();
    match event {
        Event::Resize(w, h) => {
            s.size = (w, h);
            readjust(&mut s);
        }
        Event::Overview(Ok(Some(o))) => {
            s.loaded = true;
            s.overview = Some(o);
            s.kind_sel = s.kind_sel.min(s.kind_paths().len().saturating_sub(1));
            if s.status.as_ref().is_some_and(|st| st.error) {
                s.status = None;
            }
            // Folders first: show the root (or the folder a finished scan left) right away.
            if s.stack.is_empty() {
                let target = s.reopen.clone().unwrap_or_else(|| s.root.clone());
                open(&mut s, target, Pending::Replace { select: None }, &mut fx);
            }
            // The hint line names the top cleanup hint, so fetch hints once folders show.
            if s.insights.is_none() {
                fx.push(Effect::Insights);
            }
        }
        Event::Overview(Ok(None)) => {
            s.loaded = true;
            s.overview = None;
            // Nothing to show without a snapshot: take one, the way a first run should.
            if !s.scanning() {
                start_scan(&mut s, &mut fx);
            }
        }
        Event::Overview(Err(e)) => {
            s.loaded = true;
            s.err(e);
        }
        Event::Browsed(Ok(listing)) => {
            s.reopen = None;
            // An empty stack means this listing opens a fresh snapshot: keep a note such as
            // "scan complete". Errors, and any note once you move between folders, are cleared.
            let fresh = s.stack.is_empty() && s.status.as_ref().is_some_and(|st| !st.error);
            let under_root = {
                let p = Path::new(&listing.path);
                p != Path::new(&s.root) && p.starts_with(&s.root)
            };
            match std::mem::replace(&mut s.pending, Pending::Push) {
                Pending::Push => {
                    let up = under_root || !s.stack.is_empty();
                    s.stack.push(Level::new(listing, up));
                }
                Pending::Replace { select } => {
                    let mut l = Level::new(listing, under_root);
                    if let Some(target) = select {
                        // The row we came from, or the one on the way to it.
                        if let Some(i) = l
                            .listing
                            .entries
                            .iter()
                            .position(|e| Path::new(&target).starts_with(&e.path))
                        {
                            l.sel = i + usize::from(l.up_row());
                        }
                    }
                    l.offset = adjust_offset(l.sel, 0, s.browse_rows());
                    s.stack = vec![l];
                }
            }
            s.view = View::Browse;
            s.filtering = false;
            if !fresh {
                s.status = None;
            }
        }
        Event::Browsed(Err(e)) => {
            s.pending = Pending::Push;
            // The folder a scan left is gone from the new snapshot: show the root instead.
            if s.stack.is_empty() && s.reopen.take().is_some() {
                let root = s.root.clone();
                open(&mut s, root, Pending::Replace { select: None }, &mut fx);
            } else {
                s.err(e);
            }
        }
        Event::Insights(Ok(list)) => {
            s.insights = Some(list);
            s.insight_sel = 0;
            s.insight_offset = 0;
        }
        Event::Insights(Err(e)) => {
            s.insights = Some(Vec::new());
            s.err(e);
        }
        Event::Progress(p) => {
            // A late update after a cancel must not restart the scan.
            if s.scanning() {
                s.scan = Scan::Running(p);
            }
        }
        Event::ScanDone(r) => {
            s.scan = Scan::Idle;
            match r {
                Ok(()) => {
                    // Everything derived from the old snapshot is stale. Come back to the same
                    // folder once the new snapshot is loaded.
                    s.reopen = s.current().map(|l| l.listing.path.clone());
                    s.stack.clear();
                    s.filtering = false;
                    s.insights = None;
                    s.view = View::Browse;
                    s.note("scan complete");
                }
                Err(e) => s.err(format!("scan failed: {e}")),
            }
        }
        Event::Key(k) => key(&mut s, k, &mut fx),
    }
    (s, fx)
}

fn readjust(s: &mut State) {
    let rows = s.browse_rows();
    let slots = s.insight_slots();
    for l in &mut s.stack {
        l.offset = adjust_offset(l.sel, l.offset, rows);
    }
    s.insight_offset = adjust_offset(s.insight_sel, s.insight_offset, slots);
}

fn start_scan(s: &mut State, fx: &mut Vec<Effect>) {
    s.scan = Scan::Running(Progress::default());
    s.status = None;
    fx.push(Effect::Scan);
}

fn key(s: &mut State, k: Key, fx: &mut Vec<Effect>) {
    if k == Key::CtrlC {
        s.quit = true;
        fx.push(Effect::Quit);
        return;
    }
    // The filter prompt owns every other key, so `q` or `?` can be typed into it.
    if s.filtering && s.view == View::Browse && !s.help {
        filter_key(s, k);
        return;
    }
    if k == Key::Char('q') {
        s.quit = true;
        fx.push(Effect::Quit);
        return;
    }
    if s.help {
        if k == Key::Char('?') || k == Key::Enter || is_back(k) {
            s.help = false;
        }
        return;
    }
    match k {
        Key::Char('?') => s.help = true,
        Key::Char('r') => {
            if s.scanning() {
                s.note("a scan is already running");
            } else {
                start_scan(s, fx);
            }
        }
        Key::Char('i') => toggle(s, View::Insights, fx),
        Key::Tab => toggle(s, View::Kinds, fx),
        Key::Char('y') => copy(s, fx),
        _ => match s.view {
            View::Browse => browse_key(s, k, fx),
            View::Kinds => kinds_key(s, k, fx),
            View::Insights => insights_key(s, k, fx),
        },
    }
}

// ---------------------------------------------------------------------------------------------
// The browse stack

fn open(s: &mut State, path: String, pending: Pending, fx: &mut Vec<Effect>) {
    s.pending = pending;
    s.filtering = false;
    fx.push(Effect::Browse(path));
}

/// Browse is at the scan root, or has nothing loaded yet.
fn at_root(s: &State) -> bool {
    s.current().is_none_or(|l| {
        s.stack.len() == 1 && !l.up && Path::new(&l.listing.path) == Path::new(&s.root)
    })
}

/// One level up. Above the bottom of the stack, load the parent and select the folder we
/// left, until the scan root.
fn go_up(s: &mut State, fx: &mut Vec<Effect>) {
    s.status = None;
    if s.stack.len() > 1 {
        s.stack.pop();
        return;
    }
    let Some(cur) = s.current().map(|l| l.listing.path.clone()) else {
        return;
    };
    let p = Path::new(&cur);
    if p != Path::new(&s.root) && p.starts_with(&s.root) {
        if let Some(parent) = p.parent() {
            let parent = parent.to_string_lossy().into_owned();
            open(s, parent, Pending::Replace { select: Some(cur) }, fx);
        }
    }
}

/// `~`: back to the scan root, restored as it was left when it is still on the stack.
fn go_root(s: &mut State, fx: &mut Vec<Effect>) {
    let Some(cur) = s.current().map(|l| l.listing.path.clone()) else {
        return;
    };
    if Path::new(&cur) == Path::new(&s.root) {
        return;
    }
    s.status = None;
    if let Some(pos) = s
        .stack
        .iter()
        .position(|l| Path::new(&l.listing.path) == Path::new(&s.root))
    {
        s.stack.truncate(pos + 1);
    } else {
        let root = s.root.clone();
        open(s, root, Pending::Replace { select: Some(cur) }, fx);
    }
}

/// Show `path` selected inside its folder, so `←` keeps going up from there.
fn reveal(s: &mut State, path: String, fx: &mut Vec<Effect>) {
    let parent = Path::new(&path)
        .parent()
        .filter(|p| p.starts_with(&s.root))
        .map(|p| p.to_string_lossy().into_owned());
    match parent {
        Some(parent) => open(s, parent, Pending::Replace { select: Some(path) }, fx),
        None => open(s, path, Pending::Push, fx),
    }
}

fn reset_cursor(s: &mut State) {
    if let Some(l) = s.stack.last_mut() {
        l.sel = l.first_entry();
        l.offset = 0;
    }
}

fn move_cursor(s: &mut State, k: Key) {
    let rows = s.browse_rows();
    if let Some(l) = s.stack.last_mut() {
        l.sel = step(l.sel, l.row_count(), k, rows);
        l.offset = adjust_offset(l.sel, l.offset, rows);
    }
}

fn clear_filter(s: &mut State) {
    if let Some(l) = s.stack.last_mut() {
        l.filter.clear();
    }
    reset_cursor(s);
}

fn filter_key(s: &mut State, k: Key) {
    match k {
        Key::Enter => s.filtering = false,
        Key::Esc => {
            clear_filter(s);
            s.filtering = false;
        }
        Key::Backspace => {
            if let Some(l) = s.stack.last_mut() {
                l.filter.pop();
            }
            reset_cursor(s);
        }
        Key::Char(c) if !c.is_control() => {
            if let Some(l) = s.stack.last_mut() {
                l.filter.push(c);
            }
            reset_cursor(s);
        }
        Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
            move_cursor(s, k);
        }
        _ => {}
    }
}

/// `Tab` and `i`: show the view, or go back to Browse when it is already showing.
fn toggle(s: &mut State, view: View, fx: &mut Vec<Effect>) {
    s.filtering = false;
    if s.view == view {
        s.view = View::Browse;
        return;
    }
    if s.overview.is_none() {
        s.note(if s.scanning() {
            "the first scan is still running"
        } else {
            "no snapshot yet: press r to scan"
        });
        return;
    }
    s.status = None;
    s.view = view;
    if view == View::Insights && s.insights.is_none() {
        fx.push(Effect::Insights);
    }
}

/// `y`: the selected path in Browse and Kinds, the selected command in Insights.
fn copy(s: &mut State, fx: &mut Vec<Effect>) {
    let path = match s.view {
        View::Insights => return copy_insight(s, s.insight_sel, fx),
        View::Kinds => s.kind_path().map(str::to_string),
        View::Browse => s
            .current()
            .and_then(Level::selected)
            .map(|e| e.path.clone()),
    };
    match path {
        Some(p) if p.chars().any(dredge_render::is_unsafe_char) => s.note(format!(
            "not copied: path contains control characters: {}",
            dredge_render::sanitize(&p)
        )),
        Some(p) => {
            s.note(format!("copied path: {p}"));
            fx.push(Effect::CopyText(p));
        }
        None => s.note("nothing selected"),
    }
}

fn copy_insight(s: &mut State, idx: usize, fx: &mut Vec<Effect>) {
    match s.insights.as_ref().and_then(|l| l.get(idx)) {
        Some(i) => {
            let cmd = i.suggested_command.clone();
            if cmd.chars().any(dredge_render::is_unsafe_char) {
                s.note(format!(
                    "not copied: command contains control characters: {}",
                    dredge_render::sanitize(&cmd)
                ));
                return;
            }
            s.note(format!("copied (review before running): {cmd}"));
            fx.push(Effect::CopyText(cmd));
        }
        None => s.note("no insight selected"),
    }
}

fn browse_key(s: &mut State, k: Key, fx: &mut Vec<Effect>) {
    // Esc peels one thing at a time: the filter, then the running scan at the root, then a
    // folder level.
    if k == Key::Esc {
        if s.current().is_some_and(|l| !l.filter.is_empty()) {
            return clear_filter(s);
        }
        if s.scanning() && at_root(s) {
            s.scan = Scan::Idle;
            s.note(if s.overview.is_some() {
                "scan cancelled; the last snapshot is unchanged"
            } else {
                "scan cancelled: press r to scan"
            });
            fx.push(Effect::CancelScan);
            return;
        }
    }
    match k {
        k if is_open(k) => {
            if s.current().is_some_and(Level::on_up) {
                return go_up(s, fx);
            }
            let Some(e) = s.current().and_then(Level::selected).cloned() else {
                return;
            };
            if e.is_dir {
                open(s, e.path, Pending::Push, fx);
            } else {
                s.note("a file, so there is nothing to open: y copies its path");
            }
        }
        k if is_back(k) => go_up(s, fx),
        Key::Char('/') if s.current().is_some() => {
            s.filtering = true;
            s.status = None;
        }
        Key::Char('~') => go_root(s, fx),
        k if is_nav(k) => move_cursor(s, k),
        _ => {}
    }
}

fn kinds_key(s: &mut State, k: Key, fx: &mut Vec<Effect>) {
    match k {
        k if is_open(k) => {
            if let Some(p) = s.kind_path().map(str::to_string) {
                reveal(s, p, fx);
            }
        }
        k if is_back(k) => s.view = View::Browse,
        k if is_nav(k) => {
            let len = s.kind_paths().len();
            s.kind_sel = step(s.kind_sel, len, k, s.list_rows());
        }
        _ => {}
    }
}

fn insights_key(s: &mut State, k: Key, fx: &mut Vec<Effect>) {
    let len = s.insights.as_ref().map_or(0, Vec::len);
    let slots = s.insight_slots();
    match k {
        k if is_open(k) => {
            let Some(path) = s
                .insights
                .as_ref()
                .and_then(|l| l.get(s.insight_sel))
                .map(|i| i.path.clone())
            else {
                return;
            };
            reveal(s, path, fx);
        }
        k if is_back(k) => s.view = View::Browse,
        k if is_nav(k) => {
            s.insight_sel = step(s.insight_sel, len, k, slots);
            s.insight_offset = adjust_offset(s.insight_sel, s.insight_offset, slots);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat(ink: Ink, bytes: u64, top: &[&str]) -> Cat {
        Cat {
            ink,
            bytes,
            human: format!("{bytes} B"),
            share: 10.0,
            files: 3,
            top: top.iter().map(|s| s.to_string()).collect(),
            top_bytes: top.iter().map(|_| bytes / 2).collect(),
        }
    }

    fn overview() -> Overview {
        Overview {
            path: "/data".into(),
            used_bytes: 600,
            used_human: "600 B".into(),
            total_bytes: Some(1000),
            free_bytes: Some(400),
            label: None,
            fs: None,
            age_secs: 90,
            cats: vec![
                cat(
                    Ink::Developer,
                    300,
                    &["/data/proj/node_modules", "/data/proj/target"],
                ),
                cat(Ink::Photos, 200, &["/data/pics"]),
                cat(Ink::Caches, 100, &[]),
            ],
        }
    }

    fn entry_at(dir: &str, name: &str, is_dir: bool) -> Entry {
        Entry {
            name: name.into(),
            path: format!("{dir}/{name}"),
            is_dir,
            bytes: 10,
            human: "10 B".into(),
            pct_of_parent: Some(5.0),
            mix: vec![(Ink::Developer, 10)],
        }
    }

    fn listing(path: &str, n: usize) -> Listing {
        Listing {
            path: path.into(),
            human: "1 KiB".into(),
            entries: (0..n)
                .map(|i| entry_at(path, &format!("e{i}"), i % 2 == 0))
                .collect(),
            remaining: 0,
        }
    }

    fn dir(path: &str, names: &[&str]) -> Listing {
        Listing {
            path: path.into(),
            human: "1 KiB".into(),
            entries: names.iter().map(|n| entry_at(path, n, true)).collect(),
            remaining: 0,
        }
    }

    fn insights() -> Vec<Insight> {
        (0..3)
            .map(|i| Insight {
                human: "1 GiB".into(),
                message: format!("m{i}"),
                path: format!("/data/p{i}"),
                suggested_command: format!("rm -rf /data/p{i}"),
            })
            .collect()
    }

    fn press(s: State, k: Key) -> (State, Vec<Effect>) {
        update(s, Event::Key(k))
    }

    fn keys(mut s: State, ks: &[Key]) -> State {
        for &k in ks {
            s = press(s, k).0;
        }
        s
    }

    fn browsed(s: State, l: Listing) -> State {
        update(s, Event::Browsed(Ok(l))).0
    }

    fn loaded() -> State {
        update(
            State::new("/data", (80, 24)),
            Event::Overview(Ok(Some(overview()))),
        )
        .0
    }

    /// The snapshot loaded and the root's folders on screen.
    fn home() -> State {
        browsed(loaded(), listing("/data", 6))
    }

    #[test]
    fn opens_on_the_roots_folders_and_fetches_hints() {
        let s = State::new("/data", (80, 24));
        assert_eq!(s.view, View::Browse);
        let (s, fx) = update(s, Event::Overview(Ok(Some(overview()))));
        assert_eq!(
            fx,
            vec![Effect::Browse("/data".into()), Effect::Insights],
            "folders first, then hints"
        );
        let s = browsed(s, listing("/data", 3));
        assert_eq!(s.stack.len(), 1);
        assert!(!s.stack[0].up_row(), "no ../ above the scan root");
        assert_eq!(s.stack[0].sel, 0);
    }

    #[test]
    fn no_snapshot_starts_a_scan_by_itself() {
        let (s, fx) = update(State::new("/data", (80, 24)), Event::Overview(Ok(None)));
        assert_eq!(fx, vec![Effect::Scan]);
        assert!(s.scanning());
        // Esc cancels it; there is nothing else to go back to.
        let (s, fx) = press(s, Key::Esc);
        assert_eq!(fx, vec![Effect::CancelScan]);
        assert!(!s.scanning());
        assert!(s.status.unwrap().text.contains("press r"));
    }

    #[test]
    fn quit_keys() {
        for k in [Key::Char('q'), Key::CtrlC] {
            let (s, fx) = press(home(), k);
            assert!(s.quit);
            assert_eq!(fx, vec![Effect::Quit]);
        }
    }

    #[test]
    fn help_toggles_and_swallows_other_keys() {
        let s = press(home(), Key::Char('?')).0;
        assert!(s.help);
        let (s, fx) = press(s, Key::Enter);
        assert!(!s.help && fx.is_empty());
        let s = press(s, Key::Char('?')).0;
        let (s, fx) = press(s, Key::Char('i'));
        assert!(s.help && fx.is_empty() && s.view == View::Browse);
        let s = press(s, Key::Esc).0;
        assert!(!s.help);
    }

    #[test]
    fn open_and_back_use_the_same_keys_everywhere() {
        for open_key in [Key::Enter, Key::Right, Key::Char('l')] {
            let (s, fx) = press(home(), open_key);
            assert_eq!(fx, vec![Effect::Browse("/data/e0".into())]);
            let s = browsed(s, listing("/data/e0", 2));
            assert_eq!(s.stack.len(), 2);
            for back in [Key::Left, Key::Char('h'), Key::Backspace, Key::Esc] {
                let (b, fx) = press(s.clone(), back);
                assert!(fx.is_empty());
                assert_eq!(b.stack.len(), 1, "{back:?}");
            }
        }
    }

    #[test]
    fn back_stops_at_the_scan_root() {
        let s = home();
        for k in [Key::Left, Key::Esc, Key::Backspace] {
            let (b, fx) = press(s.clone(), k);
            assert!(fx.is_empty() && !b.quit);
            assert_eq!(b.stack, s.stack);
        }
    }

    #[test]
    fn a_file_does_not_open() {
        let s = press(home(), Key::Down).0;
        let (s, fx) = press(s, Key::Enter);
        assert!(fx.is_empty());
        assert!(s.status.unwrap().text.contains("y copies"));
    }

    #[test]
    fn browse_list_selection_clamps_and_scrolls() {
        let s = browsed(loaded(), listing("/data", 100));
        let rows = s.browse_rows();
        let s = keys(s, &[Key::Down; 30]);
        let l = s.current().unwrap();
        assert_eq!(l.sel, 30);
        assert_eq!(l.offset, 30 + 1 - rows);
        let s = keys(s, &[Key::End]);
        assert_eq!(s.current().unwrap().sel, 99);
        let s = keys(s, &[Key::Home, Key::Up]);
        assert_eq!(s.current().unwrap().sel, 0);
        let s = keys(s, &[Key::PageDown]);
        assert_eq!(s.current().unwrap().sel, rows);
    }

    #[test]
    fn resize_keeps_selection_visible() {
        let s = keys(browsed(loaded(), listing("/data", 100)), &[Key::Down; 15]);
        let (s, _) = update(s, Event::Resize(80, 10));
        let l = s.current().unwrap();
        assert!(l.sel >= l.offset && l.sel < l.offset + s.browse_rows());
    }

    #[test]
    fn back_restores_the_row_and_scroll_you_left() {
        let s = browsed(loaded(), listing("/data", 60));
        let s = keys(s, &[Key::Down; 40]);
        let (sel, offset) = (s.stack[0].sel, s.stack[0].offset);
        let (s, fx) = press(s, Key::Right);
        assert_eq!(fx, vec![Effect::Browse("/data/e40".into())]);
        let s = browsed(s, listing("/data/e40", 3));
        let s = press(s, Key::Left).0;
        assert_eq!(s.stack.len(), 1);
        assert_eq!((s.stack[0].sel, s.stack[0].offset), (sel, offset));
    }

    #[test]
    fn back_loads_parents_above_the_stack_and_selects_where_you_were() {
        let mut s = loaded();
        s.stack = vec![Level::new(listing("/data/a/b", 2), true)];
        let (s, fx) = press(s, Key::Left);
        assert_eq!(fx, vec![Effect::Browse("/data/a".into())]);
        let s = browsed(s, dir("/data/a", &["x", "b", "y"]));
        assert_eq!(s.stack.len(), 1);
        assert_eq!(s.current().unwrap().selected().unwrap().name, "b");
        assert!(s.current().unwrap().up_row());
    }

    #[test]
    fn parent_row_goes_up_and_hides_while_filtering() {
        let s = press(home(), Key::Enter).0;
        let s = browsed(s, listing("/data/e0", 3));
        let l = s.current().unwrap();
        assert!(l.up_row() && l.sel == 1, "the first entry, under ../");
        let s = press(s, Key::Up).0;
        assert!(s.current().unwrap().on_up());
        let s = press(s, Key::Enter).0;
        assert_eq!(s.stack.len(), 1);
        let s = press(s, Key::Enter).0;
        let s = browsed(s, listing("/data/e0", 3));
        let s = keys(s, &[Key::Char('/'), Key::Char('e')]);
        assert!(!s.current().unwrap().up_row());
    }

    #[test]
    fn empty_folder_selects_the_parent_row() {
        let s = browsed(press(home(), Key::Enter).0, listing("/data/e0", 0));
        assert!(s.current().unwrap().on_up());
    }

    #[test]
    fn filter_narrows_keeps_and_clears() {
        let s = browsed(
            loaded(),
            dir("/data", &["@next", "react", "next", "next-auth", "zod"]),
        );
        let s = press(s, Key::Char('/')).0;
        assert!(s.filtering);
        // q and ? are text while typing, not commands.
        let (s, fx) = press(s, Key::Char('q'));
        assert!(!s.quit && fx.is_empty() && s.stack[0].filter == "q");
        let s = keys(
            s,
            &[
                Key::Backspace,
                Key::Char('N'),
                Key::Char('e'),
                Key::Char('x'),
            ],
        );
        let names: Vec<_> = s.stack[0]
            .visible()
            .iter()
            .map(|&i| s.stack[0].listing.entries[i].name.clone())
            .collect();
        assert_eq!(names, ["@next", "next", "next-auth"]);
        let s = press(s, Key::Down).0;
        assert_eq!(s.current().unwrap().selected().unwrap().name, "next");
        // Enter keeps the filter; keys are commands again.
        let s = press(s, Key::Enter).0;
        assert_eq!((s.filtering, s.stack[0].filter.as_str()), (false, "Nex"));
        let (s, fx) = press(s, Key::Right);
        assert_eq!(fx, vec![Effect::Browse("/data/next".into())]);
        let s = browsed(s, dir("/data/next", &["dist"]));
        assert!(
            s.stack[1].filter.is_empty(),
            "a new level starts unfiltered"
        );
        // Back to the filtered level; Esc clears its filter before anything else.
        let s = press(s, Key::Left).0;
        assert_eq!(s.stack[0].filter, "Nex");
        let s = press(s, Key::Esc).0;
        assert!(s.stack[0].filter.is_empty() && s.view == View::Browse);
        assert_eq!(s.stack[0].visible().len(), 5);
        // Esc while typing clears too.
        let s = keys(s, &[Key::Char('/'), Key::Char('z'), Key::Esc]);
        assert!(s.stack[0].filter.is_empty() && !s.filtering);
    }

    #[test]
    fn tilde_goes_back_to_the_root() {
        let s = press(home(), Key::Enter).0;
        let s = browsed(s, listing("/data/e0", 4));
        let s = press(s, Key::Enter).0;
        let s = browsed(s, listing("/data/e0/e0", 4));
        let (s, fx) = press(s, Key::Char('~'));
        assert!(fx.is_empty());
        assert_eq!(s.stack.len(), 1);
        // Not on the stack: loaded, with the way back selected.
        let mut s = loaded();
        s.stack = vec![Level::new(listing("/data/a/b", 1), true)];
        let (s, fx) = press(s, Key::Char('~'));
        assert_eq!(fx, vec![Effect::Browse("/data".into())]);
        let s = browsed(s, dir("/data", &["z", "a"]));
        assert_eq!(s.current().unwrap().selected().unwrap().name, "a");
    }

    #[test]
    fn tab_shows_kinds_and_enter_reveals_a_path() {
        let s = press(home(), Key::Tab).0;
        assert_eq!(s.view, View::Kinds);
        assert_eq!(s.kind_path(), Some("/data/proj/node_modules"));
        let s = keys(s, &[Key::Down, Key::Down, Key::Down]);
        assert_eq!(s.kind_path(), Some("/data/pics"), "clamps at the last path");
        let (s, fx) = press(s, Key::Enter);
        assert_eq!(fx, vec![Effect::Browse("/data".into())]);
        let s = browsed(s, dir("/data", &["proj", "pics"]));
        assert_eq!(s.view, View::Browse);
        assert_eq!(s.current().unwrap().selected().unwrap().name, "pics");
        // Tab and Esc both go back.
        let s = press(press(s, Key::Tab).0, Key::Tab).0;
        assert_eq!(s.view, View::Browse);
        let s = press(press(s, Key::Tab).0, Key::Esc).0;
        assert_eq!(s.view, View::Browse);
    }

    #[test]
    fn insights_toggle_loads_once_and_return_to_browse() {
        let mut s = home();
        s.insights = None;
        let (s, fx) = press(s, Key::Char('i'));
        assert_eq!((s.view, fx), (View::Insights, vec![Effect::Insights]));
        let s = update(s, Event::Insights(Ok(insights()))).0;
        let s = press(s, Key::Char('i')).0;
        assert_eq!(s.view, View::Browse);
        let (s, fx) = press(s, Key::Char('i'));
        assert!(fx.is_empty() && s.view == View::Insights);
        let s = press(s, Key::Left).0;
        assert_eq!(s.view, View::Browse);
    }

    #[test]
    fn insights_open_the_path_inside_its_folder() {
        let s = update(home(), Event::Insights(Ok(insights()))).0;
        let s = keys(s, &[Key::Char('i'), Key::Down]);
        let (s, fx) = press(s, Key::Enter);
        assert_eq!(fx, vec![Effect::Browse("/data".into())]);
        let s = browsed(s, dir("/data", &["p0", "p1", "p2"]));
        assert_eq!(s.view, View::Browse);
        assert_eq!(s.current().unwrap().selected().unwrap().name, "p1");
    }

    #[test]
    fn insight_selection_scrolls_by_whole_items() {
        let mut s = update(home(), Event::Insights(Ok(insights()))).0;
        s.size = (80, 9); // two items fit
        let s = keys(s, &[Key::Char('i'), Key::Down, Key::Down]);
        assert_eq!((s.insight_sel, s.insight_offset), (2, 1));
    }

    #[test]
    fn hint_here_follows_the_folder() {
        let s = update(home(), Event::Insights(Ok(insights()))).0;
        let (top, n) = s.hint_here().unwrap();
        assert_eq!((top.path.as_str(), n), ("/data/p0", 3));
        let s = browsed(press(s, Key::Enter).0, listing("/data/e0", 1));
        assert!(s.hint_here().is_none());
    }

    #[test]
    fn y_copies_paths_and_commands() {
        let (s, fx) = press(home(), Key::Char('y'));
        assert_eq!(fx, vec![Effect::CopyText("/data/e0".into())]);
        let (_, fx) = press(press(s, Key::Tab).0, Key::Char('y'));
        assert_eq!(fx, vec![Effect::CopyText("/data/proj/node_modules".into())]);
        let s = update(home(), Event::Insights(Ok(insights()))).0;
        let s = keys(s, &[Key::Char('i'), Key::Down]);
        let (s, fx) = press(s, Key::Char('y'));
        assert_eq!(fx, vec![Effect::CopyText("rm -rf /data/p1".into())]);
        assert_eq!(s.insight_sel, 1);
    }

    #[test]
    fn y_refuses_control_characters() {
        let mut list = insights();
        list[0].suggested_command = "rm -rf '/x\x1b[2J'".into();
        let s = update(home(), Event::Insights(Ok(list))).0;
        let (s, fx) = press(press(s, Key::Char('i')).0, Key::Char('y'));
        assert!(fx.is_empty());
        assert!(s.status.unwrap().text.contains("control characters"));
        let mut l = listing("/data", 1);
        l.entries[0].path = "/data/\x07bell".into();
        let (s, fx) = press(browsed(loaded(), l), Key::Char('y'));
        assert!(fx.is_empty());
        assert!(s.status.unwrap().text.contains("control characters"));
    }

    #[test]
    fn r_starts_a_scan_once() {
        let (s, fx) = press(home(), Key::Char('r'));
        assert_eq!(fx, vec![Effect::Scan]);
        let (s, fx) = press(s, Key::Char('r'));
        assert!(fx.is_empty());
        assert!(s.status.unwrap().text.contains("already running"));
    }

    #[test]
    fn browsing_continues_while_a_rescan_runs() {
        let s = press(home(), Key::Char('r')).0;
        let (s, fx) = press(s, Key::Enter);
        assert_eq!(fx, vec![Effect::Browse("/data/e0".into())]);
        let s = browsed(s, listing("/data/e0", 2));
        // Esc below the root goes back; it does not cancel.
        let (s, fx) = press(s, Key::Esc);
        assert!(fx.is_empty() && s.scanning());
        let (s, fx) = press(s, Key::Esc);
        assert_eq!(fx, vec![Effect::CancelScan]);
        let s = update(s, Event::Progress(Progress::default())).0;
        assert!(!s.scanning(), "late progress after a cancel is ignored");
    }

    #[test]
    fn a_finished_scan_reopens_the_same_folder() {
        let s = browsed(press(home(), Key::Enter).0, listing("/data/e0", 2));
        let s = press(s, Key::Char('r')).0;
        let p = Progress {
            files: 5,
            ..Progress::default()
        };
        let s = update(s, Event::Progress(p)).0;
        assert!(matches!(&s.scan, Scan::Running(p) if p.files == 5));
        let s = update(s, Event::ScanDone(Ok(()))).0;
        assert!(s.stack.is_empty() && s.insights.is_none());
        let (s, fx) = update(s, Event::Overview(Ok(Some(overview()))));
        assert_eq!(
            fx,
            vec![Effect::Browse("/data/e0".into()), Effect::Insights]
        );
        // Gone from the new snapshot: the root instead.
        let (s, fx) = update(s, Event::Browsed(Err("no such path".into())));
        assert_eq!(fx, vec![Effect::Browse("/data".into())]);
        let s = browsed(s, listing("/data", 2));
        assert_eq!(s.stack.len(), 1);
        assert_eq!(s.status.unwrap().text, "scan complete");
    }

    #[test]
    fn a_finished_scan_says_so_after_reopening() {
        let s = browsed(press(home(), Key::Enter).0, listing("/data/e0", 2));
        let s = update(press(s, Key::Char('r')).0, Event::ScanDone(Ok(()))).0;
        let s = update(s, Event::Overview(Ok(Some(overview())))).0;
        let s = browsed(s, listing("/data/e0", 2));
        assert_eq!(s.status.as_ref().unwrap().text, "scan complete");
        // The note goes once you move.
        let s = browsed(press(s, Key::Enter).0, listing("/data/e0/e0", 1));
        assert!(s.status.is_none());
    }

    #[test]
    fn engine_errors_become_status_not_crashes() {
        let s = update(home(), Event::Browsed(Err("boom".into()))).0;
        assert!(s.status.as_ref().unwrap().error);
        let s = update(s, Event::Insights(Err("bad".into()))).0;
        assert_eq!(s.insights, Some(Vec::new()));
        let s = update(s, Event::ScanDone(Err("disk".into()))).0;
        assert!(s.status.unwrap().text.contains("scan failed: disk"));
        let s = update(State::new("/d", (80, 24)), Event::Overview(Err("x".into()))).0;
        assert!(s.loaded && s.status.unwrap().error);
    }

    #[test]
    fn views_need_a_snapshot() {
        let (s, _) = update(State::new("/d", (80, 24)), Event::Overview(Ok(None)));
        for k in [Key::Tab, Key::Char('i')] {
            let (s, fx) = press(s.clone(), k);
            assert!(fx.is_empty() && s.view == View::Browse);
            assert!(s.status.unwrap().text.contains("first scan"));
        }
    }

    #[test]
    fn every_key_in_every_view_is_safe() {
        let all = [
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::PageUp,
            Key::PageDown,
            Key::Home,
            Key::End,
            Key::Enter,
            Key::Backspace,
            Key::Esc,
            Key::Tab,
            Key::Char('h'),
            Key::Char('j'),
            Key::Char('k'),
            Key::Char('l'),
            Key::Char('i'),
            Key::Char('y'),
            Key::Char('r'),
            Key::Char('?'),
            Key::Char('z'),
            Key::Char('/'),
            Key::Char('~'),
        ];
        let views: Vec<State> = {
            let h = home();
            let ins = update(
                press(h.clone(), Key::Char('i')).0,
                Event::Insights(Ok(insights())),
            )
            .0;
            let empty = browsed(press(h.clone(), Key::Enter).0, listing("/data/e0", 0));
            let (nosnap, _) = update(State::new("/d", (80, 24)), Event::Overview(Ok(None)));
            let mut empty_kinds = press(h.clone(), Key::Tab).0;
            empty_kinds.overview.as_mut().unwrap().cats.clear();
            vec![
                press(h.clone(), Key::Char('r')).0,
                press(h.clone(), Key::Tab).0,
                press(h.clone(), Key::Char('/')).0,
                h,
                ins,
                empty,
                nosnap,
                empty_kinds,
                State::new("/d", (80, 24)),
            ]
        };
        for v in views {
            for k in all {
                let (_, fx) = press(v.clone(), k);
                for e in fx {
                    assert!(matches!(
                        e,
                        Effect::Browse(_)
                            | Effect::Scan
                            | Effect::CancelScan
                            | Effect::Insights
                            | Effect::CopyText(_)
                    ));
                }
            }
        }
    }

    #[test]
    fn progress_text_groups_digits() {
        let p = Progress {
            files: 1_234_567,
            dirs: 12,
            bytes: 2048,
            ..Progress::default()
        };
        assert_eq!(progress_text(&p), "1,234,567 files, 12 dirs, 2.0 KiB");
        assert_eq!(fmt_count(999), "999");
        assert_eq!(fmt_count(1000), "1,000");
    }

    #[test]
    fn adjust_offset_cases() {
        assert_eq!(adjust_offset(0, 5, 10), 0);
        assert_eq!(adjust_offset(12, 0, 10), 3);
        assert_eq!(adjust_offset(5, 2, 10), 2);
        assert_eq!(adjust_offset(3, 0, 0), 3);
    }
}
