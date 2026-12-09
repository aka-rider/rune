use crate::app::App;
use crate::pane::Pane;
use crate::runtime::Effects;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    Explorer,
    Tabs,
    Editor,
    Title,
    Find,
    FileSearch,
    Palette,
    Messages,
}

pub fn from_pane(pane: Pane) -> FocusTarget {
    match pane {
        Pane::Explorer => FocusTarget::Explorer,
        Pane::Tabs => FocusTarget::Tabs,
        Pane::Editor => FocusTarget::Editor,
        Pane::Title => FocusTarget::Title,
        Pane::Messages => FocusTarget::Messages,
    }
}

pub fn target(app: &App) -> FocusTarget {
    match &app.overlay {
        crate::overlay::Overlay::Find(state) if state.focused() => FocusTarget::Find,
        crate::overlay::Overlay::FileSearch(_) => FocusTarget::FileSearch,
        crate::overlay::Overlay::Palette(_) => FocusTarget::Palette,
        _ => from_pane(app.focus()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutMode {
    Split { explorer: bool, tabs: bool },
    ExplorerOnly,
    EditorOnly,
}

impl LayoutMode {
    fn before_first_resize(left_shown: bool) -> LayoutMode {
        if left_shown {
            LayoutMode::Split {
                explorer: true,
                tabs: true,
            }
        } else {
            LayoutMode::EditorOnly
        }
    }

    pub fn resolve(app: &App) -> LayoutMode {
        if app.frame.is_none() {
            return LayoutMode::before_first_resize(app.splits.left.is_shown());
        }
        crate::layout::resolve_mode(app.frame_area(), app)
    }

    pub fn focusable(self, pane: Pane, messages_open: bool) -> Option<VisiblePane> {
        let painted = match (self, pane) {
            (_, Pane::Title) => true,
            (_, Pane::Messages) => messages_open,
            (LayoutMode::Split { explorer, .. }, Pane::Explorer) => explorer,
            (LayoutMode::Split { tabs, .. }, Pane::Tabs) => tabs,
            (LayoutMode::Split { .. }, Pane::Editor) => true,
            (LayoutMode::EditorOnly, Pane::Editor) => true,
            (LayoutMode::EditorOnly, Pane::Explorer | Pane::Tabs) => false,
            (LayoutMode::ExplorerOnly, Pane::Explorer | Pane::Tabs) => true,
            (LayoutMode::ExplorerOnly, Pane::Editor) => false,
        };
        painted.then_some(VisiblePane(pane))
    }

    fn default_focus(self) -> VisiblePane {
        match self {
            LayoutMode::Split { .. } | LayoutMode::EditorOnly => VisiblePane(Pane::Editor),
            LayoutMode::ExplorerOnly => VisiblePane(Pane::Explorer),
        }
    }

    pub fn focus_or_default(self, pane: Pane, messages_open: bool) -> VisiblePane {
        self.focusable(pane, messages_open)
            .unwrap_or_else(|| self.default_focus())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisiblePane(Pane);

impl VisiblePane {
    pub fn pane(self) -> Pane {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaneFocus(Pane);

impl Default for PaneFocus {
    fn default() -> Self {
        PaneFocus(Pane::Editor)
    }
}

impl PaneFocus {
    fn pane(self) -> Pane {
        self.0
    }
}

impl App {
    pub fn focus(&self) -> Pane {
        self.focus.pane()
    }

    fn land(&mut self, next: Pane) {
        if self.focus() == next {
            return;
        }
        if self.focus() == Pane::Explorer {
            crate::explorer_search::clear_search(self);
        }
        if next == Pane::Explorer {
            self.explorer.browsing_origin = crate::returnto::ReturnTo::to(self.active);
        }
        self.focus = PaneFocus(next);
        crate::messages::refresh_focused_flag(self);
    }

    pub fn layout_mode(&self) -> LayoutMode {
        LayoutMode::resolve(self)
    }

    pub fn focus_title(&mut self) {
        if self.overlay_owns_focus() {
            crate::messages::warn(
                self,
                format!(
                    "close the overlay first — {}",
                    crate::binding::ESCAPE.label()
                ),
            );
            return;
        }
        if self.refuse_if_read_only(self.active_doc().read_only) {
            return;
        }
        // A rename mid-merge would leave the title mismatched with the
        // merge-suffixed tab, so renaming stays blocked until merge exits.
        if matches!(self.merge, crate::merge::MergeState::Active { doc, .. } if doc == self.active)
        {
            crate::messages::warn(self, crate::merge::hints::rename_blocked());
            return;
        }
        let Some(target) = self
            .layout_mode()
            .focusable(Pane::Title, crate::messages::is_open(self))
        else {
            return;
        };
        let name = crate::title::name_for(self.active_doc());
        self.title.seed(&name);
        self.land(target.pane());
    }

    pub fn refocus_title(&mut self) {
        if self.overlay_owns_focus() {
            return;
        }
        // An async reply can land after the active document changed under
        // it; refuse rather than park focus on a title that can never commit.
        if self.active_doc().is_read_only() {
            return;
        }
        let Some(target) = self
            .layout_mode()
            .focusable(Pane::Title, crate::messages::is_open(self))
        else {
            return;
        };
        self.land(target.pane());
    }

    pub fn set_focus(&mut self, next: VisiblePane, effects: &mut Effects) -> FocusChange {
        let next = next.pane();
        if self.focus() == next {
            return FocusChange::Moved;
        }
        if self.focus() == Pane::Title
            && crate::title::on_blur(self, effects) == crate::rename::Commit::Refused
        {
            return FocusChange::Refused;
        }
        self.land(next);
        FocusChange::Moved
    }

    pub fn set_focus_pane(&mut self, pane: Pane, effects: &mut Effects) -> FocusChange {
        let target = self
            .layout_mode()
            .focus_or_default(pane, crate::messages::is_open(self));
        self.set_focus(target, effects)
    }

    /// Releases the title's keyboard hold, if it has one. Callers that are
    /// about to move the document or a tab must stop on `Refused`.
    pub fn blur_title(&mut self, effects: &mut Effects) -> FocusChange {
        if self.focus() == Pane::Title {
            return self.set_focus_pane(Pane::Editor, effects);
        }
        FocusChange::Moved
    }
}

/// Outcome of a focus request. `Refused` happens only while the title holds
/// the keyboard and its commit vetoes the move. The commit path has already
/// posted the reason, so callers decide only what else still applies.
#[must_use = "a refused focus move means the title kept the keyboard"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusChange {
    Moved,
    Refused,
}

impl FocusChange {
    pub fn ignore_refused(self) {
        match self {
            FocusChange::Moved | FocusChange::Refused => {}
        }
    }
}

pub fn reconcile(app: &mut App, effects: &mut Effects) {
    let messages_open = crate::messages::is_open(app);
    if app
        .layout_mode()
        .focusable(app.focus(), messages_open)
        .is_none()
    {
        app.set_focus_pane(app.focus(), effects).ignore_refused();
    }
}

#[cfg(test)]
mod tests;
