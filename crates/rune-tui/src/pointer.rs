use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::generation::{DragHold, DragHoldGen, GenCounter};

// A mouse button, decoupled from `termina::event::MouseButton`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

// `Moved` (button-up hover) is dropped by `from_termina` below — mode 1002
// never reports plain hover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Down(MouseButton),
    Up(MouseButton),
    Drag(MouseButton),
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
}

// One mouse event, in zero-based terminal cell coordinates (matching
// `termina::event::MouseEvent`'s own convention) plus the modifier keys
// held at the time (alt-click/shift-click).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseInput {
    pub kind: MouseKind,
    pub column: u16,
    pub row: u16,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

pub fn from_termina(event: termina::event::MouseEvent) -> Option<MouseInput> {
    use termina::event::{Modifiers as TM, MouseButton as TB, MouseEventKind as TK};

    let button = |b: TB| match b {
        TB::Left => MouseButton::Left,
        TB::Right => MouseButton::Right,
        TB::Middle => MouseButton::Middle,
    };

    let kind = match event.kind {
        TK::Down(b) => MouseKind::Down(button(b)),
        TK::Up(b) => MouseKind::Up(button(b)),
        TK::Drag(b) => MouseKind::Drag(button(b)),
        TK::ScrollUp => MouseKind::ScrollUp,
        TK::ScrollDown => MouseKind::ScrollDown,
        TK::ScrollLeft => MouseKind::ScrollLeft,
        TK::ScrollRight => MouseKind::ScrollRight,
        TK::Moved => return None,
    };

    let m = event.modifiers;
    Some(MouseInput {
        kind,
        column: event.column,
        row: event.row,
        shift: m.contains(TM::SHIFT),
        alt: m.contains(TM::ALT),
        ctrl: m.contains(TM::CONTROL),
    })
}

// Answers "what time is it right now?" — a trait rather than a bare
// `Instant::now()` call so `App` can carry the answer source as a field,
// letting the fuzzer inject its own clock and reproduce a gesture
// deterministically.
pub trait Clock: std::fmt::Debug {
    fn now(&self) -> Instant;
}

#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

// `pub`, not `#[cfg(test)]`, so integration tests in a separate crate can
// construct and advance it. `Instant` has no public constructor other than
// `now()`, so this captures one real `Instant` as its epoch and advances a
// `Duration` offset from it rather than fabricating instants directly —
// only the durations between clicks matter, never the absolute time.
#[derive(Debug)]
pub struct ManualClock {
    epoch: Instant,
    elapsed: Mutex<Duration>,
}

impl Default for ManualClock {
    fn default() -> Self {
        ManualClock::new()
    }
}

impl ManualClock {
    pub fn new() -> ManualClock {
        ManualClock {
            epoch: Instant::now(),
            elapsed: Mutex::new(Duration::ZERO),
        }
    }

    pub fn advance(&self, d: Duration) {
        let mut elapsed = self
            .elapsed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *elapsed += d;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        let elapsed = self
            .elapsed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.epoch + *elapsed
    }
}

const MULTI_CLICK_WINDOW: Duration = Duration::from_millis(500);

// Chebyshev, not Euclidean: a straight-line distance would reject a click
// one cell diagonally off the last one, which a real hand produces often
// enough to matter.
const MULTI_CLICK_DIST: i32 = 1;

fn chebyshev(c1: u16, r1: u16, c2: u16, r2: u16) -> i32 {
    let dc = (i32::from(c1) - i32::from(c2)).abs();
    let dr = (i32::from(r1) - i32::from(r2)).abs();
    dc.max(dr)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Splitter {
    LeftColumn,
    ExplorerTabs,
    DiffPanes,
}

#[derive(Clone, Copy, Debug)]
pub struct EditorDrag {
    pub anchor: usize,
    pub doc: crate::document::DocumentId,
    pub buffer_version: u64,
}

#[derive(Clone, Copy, Debug)]
pub enum Drag {
    // The anchor is a byte offset, so the gesture is only meaningful in
    // the document and buffer version it began in.
    Editor(EditorDrag),
    // A drag begun in the messages pane must never bleed into the
    // editor's own selection.
    Messages { anchor: usize },
    // Moving a splitter. `grab_delta` is the offset between the grabbed
    // cell and the splitter's own edge, so the splitter never jumps to
    // the pointer on the first drag event.
    Splitter { which: Splitter, grab_delta: i32 },
    // Dragging across the open command palette's own row list: each tick
    // moves the selection to the row under the pointer, never executing
    // it — only a click (or Enter) does that.
    Palette,
}

#[derive(Debug, Default)]
pub struct PointerState {
    pub last_click: Option<(Instant, u16, u16)>,
    pub click_count: u8,
    pub last_row_index: Option<usize>,
    drag: Option<Drag>,
    held: Option<Held>,
    hold_generation: GenCounter<DragHold>,
}

#[derive(Clone, Copy, Debug)]
struct Held {
    input: MouseInput,
    generation: DragHoldGen,
}

impl PointerState {
    pub fn drag(&self) -> Option<Drag> {
        self.drag
    }

    pub(crate) fn begin_drag(&mut self, drag: Drag) {
        self.drag = Some(drag);
        self.held = None;
    }

    pub(crate) fn end_drag(&mut self) {
        self.drag = None;
        self.held = None;
    }

    // The latest report of a text drag whose pointer rests outside the pane:
    // terminals send no further motion, so the autoscroll tick replays it.
    pub(crate) fn hold(&mut self, input: MouseInput) -> DragHoldGen {
        let generation = self.hold_generation.mint();
        self.held = Some(Held { input, generation });
        generation
    }

    pub(crate) fn release(&mut self) {
        self.held = None;
    }

    pub(crate) fn held_for(&self, generation: DragHoldGen) -> Option<MouseInput> {
        self.held
            .filter(|held| held.generation == generation)
            .map(|held| held.input)
    }

    // Caps at 3: a fourth quick click in place is treated the same as a
    // triple.
    pub fn register_click(&mut self, now: Instant, col: u16, row: u16) -> u8 {
        self.register(now, col, row, None)
    }

    // Also gates on the resolved row index: one cell of hand drift is a
    // stray inside a word, but a different item in a list, so a run
    // continues only while consecutive clicks name the same index.
    pub fn register_row_click(&mut self, now: Instant, col: u16, row: u16, index: usize) -> u8 {
        self.register(now, col, row, Some(index))
    }

    pub fn end_click_run(&mut self) {
        self.last_click = None;
        self.click_count = 0;
        self.last_row_index = None;
    }

    fn register(&mut self, now: Instant, col: u16, row: u16, index: Option<usize>) -> u8 {
        let continues = self.last_row_index == index
            && self.last_click.is_some_and(|(t, c, r)| {
                now.saturating_duration_since(t) <= MULTI_CLICK_WINDOW
                    && chebyshev(c, r, col, row) <= MULTI_CLICK_DIST
            });
        self.click_count = if continues {
            (self.click_count + 1).min(3)
        } else {
            1
        };
        self.last_click = Some((now, col, row));
        self.last_row_index = index;
        self.click_count
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn report() -> MouseInput {
        MouseInput {
            kind: MouseKind::Drag(MouseButton::Left),
            column: 0,
            row: 0,
            shift: false,
            alt: false,
            ctrl: false,
        }
    }

    #[test]
    fn ending_a_drag_forgets_the_pointer_report_it_held() {
        let mut pointer = PointerState::default();
        pointer.begin_drag(Drag::Palette);
        let held = pointer.hold(report());

        pointer.end_drag();

        assert!(pointer.drag().is_none());
        assert!(pointer.held_for(held).is_none());
    }

    #[test]
    fn a_new_drag_never_inherits_the_report_held_by_the_last_one() {
        let mut pointer = PointerState::default();
        pointer.begin_drag(Drag::Palette);
        let held = pointer.hold(report());

        pointer.begin_drag(Drag::Palette);

        assert!(pointer.held_for(held).is_none());
    }

    #[test]
    fn a_newer_hold_makes_the_report_an_older_tick_carries_stale() {
        let mut pointer = PointerState::default();
        pointer.begin_drag(Drag::Palette);
        let older = pointer.hold(report());

        let newer = pointer.hold(report());

        assert!(pointer.held_for(older).is_none());
        assert_eq!(pointer.held_for(newer), Some(report()));
    }

    #[test]
    fn clicks_within_the_window_and_distance_form_a_multi_click_run() {
        let clock = ManualClock::new();
        let mut pointer = PointerState::default();
        assert_eq!(pointer.register_click(clock.now(), 10, 5), 1);
        clock.advance(Duration::from_millis(400));
        assert_eq!(
            pointer.register_click(clock.now(), 10, 5),
            2,
            "400ms apart -> double-click"
        );
        clock.advance(Duration::from_millis(400));
        assert_eq!(
            pointer.register_click(clock.now(), 10, 5),
            3,
            "another quick click -> triple-click"
        );
    }

    #[test]
    fn clicks_past_the_window_reset_to_single_clicks() {
        let clock = ManualClock::new();
        let mut pointer = PointerState::default();
        assert_eq!(pointer.register_click(clock.now(), 10, 5), 1);
        clock.advance(Duration::from_millis(600));
        assert_eq!(
            pointer.register_click(clock.now(), 10, 5),
            1,
            "600ms apart -> two single clicks"
        );
    }

    #[test]
    fn clicks_more_than_one_cell_apart_reset_to_single_clicks() {
        let clock = ManualClock::new();
        let mut pointer = PointerState::default();
        assert_eq!(pointer.register_click(clock.now(), 10, 5), 1);
        clock.advance(Duration::from_millis(100));
        assert_eq!(
            pointer.register_click(clock.now(), 20, 5),
            1,
            "far away -> not a multi-click"
        );
    }

    #[test]
    fn a_neighbouring_row_click_starts_its_own_run() {
        let clock = ManualClock::new();
        let mut pointer = PointerState::default();
        assert_eq!(pointer.register_row_click(clock.now(), 10, 5, 3), 1);
        clock.advance(Duration::from_millis(100));
        assert_eq!(
            pointer.register_row_click(clock.now(), 10, 6, 4),
            1,
            "one row down is a different item, not a double-click"
        );
        clock.advance(Duration::from_millis(100));
        assert_eq!(pointer.register_row_click(clock.now(), 10, 6, 4), 2);
    }

    #[test]
    fn ending_the_run_makes_the_next_click_a_single() {
        let clock = ManualClock::new();
        let mut pointer = PointerState::default();
        assert_eq!(pointer.register_row_click(clock.now(), 10, 5, 3), 1);
        pointer.end_click_run();
        clock.advance(Duration::from_millis(100));
        assert_eq!(pointer.register_row_click(clock.now(), 10, 5, 3), 1);
    }

    #[test]
    fn an_editor_click_never_continues_a_list_run() {
        let clock = ManualClock::new();
        let mut pointer = PointerState::default();
        assert_eq!(pointer.register_row_click(clock.now(), 10, 5, 3), 1);
        clock.advance(Duration::from_millis(100));
        assert_eq!(pointer.register_click(clock.now(), 10, 5), 1);
    }

    #[test]
    fn a_diagonal_neighbor_cell_still_counts_as_the_same_click() {
        let clock = ManualClock::new();
        let mut pointer = PointerState::default();
        assert_eq!(pointer.register_click(clock.now(), 10, 5), 1);
        clock.advance(Duration::from_millis(100));
        assert_eq!(
            pointer.register_click(clock.now(), 11, 6),
            2,
            "Chebyshev distance 1 -> still a double-click"
        );
    }
}
