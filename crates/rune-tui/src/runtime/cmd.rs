use super::Msg;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmdKind {
    Save,
    ClipboardRead,
    Rename,
    ReadDir,
    ReadFile,
    OpenExternal,
    Highlight,
    ImageDecode,
    ImageEncode,
    Trash,
    SearchHistory,
    BootstrapView,
    ProjectIndex,
    ProjectQuery,
}

impl CmdKind {
    pub(crate) fn must_finish_before_exit(self) -> bool {
        matches!(self, CmdKind::Save | CmdKind::Rename | CmdKind::Trash)
    }
}

type LostReply = Box<dyn FnOnce(Msg) + Send + 'static>;

pub struct Cmd {
    kind: CmdKind,
    run: Box<dyn FnOnce() -> Option<Msg> + Send + 'static>,
    on_lost_reply: Option<LostReply>,
}

impl Cmd {
    pub fn kind(&self) -> CmdKind {
        self.kind
    }

    pub fn run(self) -> Option<Msg> {
        (self.run)()
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        Box<dyn FnOnce() -> Option<Msg> + Send + 'static>,
        Option<LostReply>,
    ) {
        (self.run, self.on_lost_reply)
    }

    pub fn on_lost_reply(mut self, handler: impl FnOnce(Msg) + Send + 'static) -> Cmd {
        self.on_lost_reply = Some(Box::new(handler));
        self
    }

    fn of(kind: CmdKind, run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Cmd {
            kind,
            run: Box::new(run),
            on_lost_reply: None,
        }
    }

    pub fn save(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::Save, run)
    }

    pub fn clipboard_read(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::ClipboardRead, run)
    }

    pub fn rename(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::Rename, run)
    }

    pub fn read_dir(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::ReadDir, run)
    }

    pub fn read_file(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::ReadFile, run)
    }

    pub fn open_external(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::OpenExternal, run)
    }

    pub fn highlight(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::Highlight, run)
    }

    pub fn image_decode(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::ImageDecode, run)
    }

    pub fn image_encode(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::ImageEncode, run)
    }

    pub fn trash(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::Trash, run)
    }

    pub fn search_history(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::SearchHistory, run)
    }

    pub fn bootstrap_view(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::BootstrapView, run)
    }

    pub fn project_index(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::ProjectIndex, run)
    }

    pub fn project_query(run: impl FnOnce() -> Option<Msg> + Send + 'static) -> Cmd {
        Self::of(CmdKind::ProjectQuery, run)
    }
}
