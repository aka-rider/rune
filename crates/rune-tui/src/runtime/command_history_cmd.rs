use super::{Cmd, CmdError, Msg, RecentsResult};

pub fn load_command_history_cmd(
    reader: rune_db::ReaderQuery,
    generation: crate::generation::PaletteGen,
) -> Cmd {
    Cmd::search_history(move || {
        let result = load(&reader);
        Some(Msg::RecentsLoaded {
            generation: generation.raw(),
            result: RecentsResult::Palette(result),
        })
    })
}

fn load(reader: &rune_db::ReaderQuery) -> Result<Vec<String>, CmdError> {
    let reply = reader.query(rune_db::ReaderRequestKind::RecentCommands {
        limit: crate::palette::RECENTS_LIMIT,
    })?;
    match reply {
        rune_db::ReaderReply::RecentCommands(names) => Ok(names),
        rune_db::ReaderReply::Pong
        | rune_db::ReaderReply::Blob(_)
        | rune_db::ReaderReply::RecentSearches(_)
        | rune_db::ReaderReply::RecentReplacements(_)
        | rune_db::ReaderReply::RecentDocuments(_)
        | rune_db::ReaderReply::RecentDocSearches(_)
        | rune_db::ReaderReply::UiSetting(_)
        | rune_db::ReaderReply::ExitReports(_) => {
            Err(CmdError::Refused("unexpected reader reply".to_string()))
        }
    }
}
