use super::*;

use crate::db::{Db, DbBridge};
use crate::document::DocumentId;
use crate::runtime::{CmdKind, Msg};
use crate::workspace;
use rune_vfs::VfsTestExt;

struct TwoDocs {
    app: App,
    mem: Arc<Mem>,
    bridge: Arc<DbBridge>,
    broken: DocumentId,
    healthy: DocumentId,
}

impl TwoDocs {
    fn open() -> TwoDocs {
        let mem = Arc::new(Mem::new());
        mem.save_atomic(Path::new("/broken.md"), b"broken")
            .expect("seed broken.md");
        mem.save_atomic(Path::new("/healthy.md"), b"healthy")
            .expect("seed healthy.md");
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(&mem) as Arc<dyn Vfs + Send + Sync>;
        let bridge = DbBridge::bootstrap();
        let clock: rune_db::ClockFn = Arc::new(std::time::SystemTime::now);
        let store = rune_db::Store::open_in_memory(clock, Arc::clone(&vfs), bridge.on_event())
            .expect("open store");
        let mut app = App::new(
            rune_core::buffer::Buffer::new(""),
            None,
            vfs,
            Some(Db::new(store, Arc::clone(&bridge), false)),
        );
        let broken = workspace::open_path(&mut app, Path::new("/broken.md")).expect("open");
        let healthy = workspace::open_path(&mut app, Path::new("/healthy.md")).expect("open");
        let mut docs = TwoDocs {
            app,
            mem,
            bridge,
            broken,
            healthy,
        };
        docs.settle();
        docs
    }

    fn settle(&mut self) {
        let mut effects = Effects::default();
        while !self.app.db_ops.is_empty() {
            let evt = self.bridge.wait_for_bootstrap_event(|_| true);
            crate::app::update(&mut self.app, Msg::Db(evt), &mut effects);
        }
    }

    fn broken_db_id(&self) -> i64 {
        self.app.doc_db_id(self.broken).expect("the doc is bound")
    }

    fn save(&mut self, id: DocumentId, effects: &mut Effects) -> SaveStart {
        crate::commands::edit::insert_char(&mut self.app, id, 'X');
        crate::save::trigger_save(
            &mut self.app,
            id,
            SaveMode::Normal,
            crate::save::SaveOrigin::Interactive,
            effects,
        )
    }

    fn assert_only_the_broken_document_lost_recovery(&mut self) {
        let mut effects = Effects::default();
        assert_eq!(self.save(self.broken, &mut effects), SaveStart::Refused);
        assert!(
            self.app.doc(self.broken).expect("doc").doc_db().is_none(),
            "the inconsistent document is detached from recovery"
        );
        assert!(
            messages::newest_text(&self.app)
                .is_some_and(|text| text.starts_with("crash recovery unavailable for broken.md")),
            "the user is told which document lost recovery: {:?}",
            messages::newest_text(&self.app)
        );
        assert!(
            !self.app.db.as_ref().expect("store").degraded,
            "one document's broken state is not a store failure"
        );
        assert!(self.app.db_banner.is_none());

        assert_eq!(self.save(self.healthy, &mut effects), SaveStart::InFlight);
        assert!(
            self.app.doc(self.healthy).expect("doc").doc_db().is_some(),
            "every other document keeps its recovery binding"
        );
        assert!(
            !self.app.db_ops.is_empty(),
            "the healthy document's save went through the store"
        );
        self.settle();
    }

    fn the_refused_document_saves_directly_on_the_next_press(&mut self) {
        let mut effects = Effects::default();
        assert_eq!(
            crate::save::trigger_save(
                &mut self.app,
                self.broken,
                SaveMode::Normal,
                crate::save::SaveOrigin::Interactive,
                &mut effects,
            ),
            SaveStart::InFlight
        );
        let cmd = effects
            .cmds
            .drain(..)
            .find(|cmd| cmd.kind() == CmdKind::Save)
            .expect("a direct save Cmd");
        assert!(matches!(
            cmd.run(),
            Some(Msg::SaveDone { result: Ok(_), .. })
        ));
        assert_eq!(
            self.mem.read(Path::new("/broken.md")).expect("read"),
            b"Xbroken",
            "the user's words reach the file"
        );
    }
}

#[test]
fn a_document_without_a_file_binding_loses_only_its_own_recovery_when_saved() {
    let mut docs = TwoDocs::open();
    let db_id = docs.broken_db_id();
    docs.app.file_bindings.remove(&db_id);

    docs.assert_only_the_broken_document_lost_recovery();
    docs.the_refused_document_saves_directly_on_the_next_press();
}

#[test]
fn a_document_without_a_baseline_loses_only_its_own_recovery_when_saved() {
    let mut docs = TwoDocs::open();
    let db_id = docs.broken_db_id();
    docs.app
        .file_binding_mut(db_id)
        .expect("the binding exists")
        .expect_obs = None;

    docs.assert_only_the_broken_document_lost_recovery();
    docs.the_refused_document_saves_directly_on_the_next_press();
}
