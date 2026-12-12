//! Pre-compaction hook: Claude Code uses its output as instructions for the summary it writes when it compacts the
//! context. It asks the summary to keep the vault the session works in and every decision, fact, lesson or task the
//! owner settled that is not recorded yet, so nothing settled is lost before it reaches the vault. Read-only.

use ydbrain_core::vault;
use ydbrain_host::Place;

use crate::session_start::working_folder;

/// Summary instructions for a working folder.
pub fn instructions_for(place: &Place, cwd: &str) -> String {
    let bound = if cwd.is_empty() {
        None
    } else {
        vault::vault_for_folder(&place.vaults, cwd)
    };
    let vault_line = bound.map_or_else(
        || "If this session used a YDBrain vault, keep its name and scope.".to_string(),
        |info| {
            format!(
                "Keep that this session works in YDBrain vault \"{}\" for the folder {cwd}.",
                info.name
            )
        },
    );
    format!(
        "{vault_line} List every decision, fact, lesson or task the owner settled in this conversation that has not \
         been recorded with the ydbrain tools yet, each with the owner's own words, and say that they must be \
         recorded after compaction. Note that writes need a new token from the ydbrain start tool after compaction."
    )
}

/// The hook's output for this run.
pub fn output(place: &Place) -> String {
    instructions_for(place, &working_folder())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(root: &str) -> Place {
        let root = std::env::temp_dir().join(root);
        Place {
            vaults: root.join("vaults"),
            data: root.join("data"),
        }
    }

    #[test]
    fn asks_the_summary_to_keep_what_was_settled_but_not_recorded() {
        let text = instructions_for(&place("ydbrain-precompact-none"), "");
        assert!(text.contains("not been recorded"));
        assert!(text.contains("owner's own words"));
        assert!(text.contains("new token"));
    }
}
