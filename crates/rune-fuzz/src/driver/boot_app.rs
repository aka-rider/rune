use std::sync::Arc;

use rune_tui::app::App;
use rune_tui::db::Db;
use rune_tui::launch::launch_untitled;
use rune_vfs::Vfs;

pub(super) fn boot_app(vfs: &Arc<dyn Vfs + Send + Sync>, db: Option<Db>) -> Result<App, String> {
    let Some(db) = db else {
        return Ok(App::new_untitled(Arc::clone(vfs), None));
    };
    let launch = launch_untitled(vfs, db, None);
    if launch.app.db.is_none() {
        return Err(format!(
            "the launch dropped the recovery store: {}",
            launch.banner.unwrap_or_default()
        ));
    }
    Ok(launch.app)
}
