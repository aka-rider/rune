use std::sync::Arc;

use rune_tui::app::App;
use rune_tui::db::Db;
use rune_tui::launch::launch_untitled;
use rune_vfs::Vfs;

pub(super) fn boot_app(
    vfs: &Arc<dyn Vfs + Send + Sync>,
    db: Option<Db>,
    open_warning: Option<String>,
) -> Result<App, String> {
    let Some(db) = db else {
        return Ok(App::new_untitled(Arc::clone(vfs), None));
    };
    let launch = launch_untitled(vfs, db, open_warning);
    let mut app = launch.app;
    if app.db.is_none() {
        return Err(format!(
            "the launch dropped the recovery store: {}",
            launch.banner.unwrap_or_default()
        ));
    }
    if let Some(banner) = launch.banner {
        rune_tui::messages::error(&mut app, banner.clone());
        app.db_banner = Some(banner);
    }
    Ok(app)
}
