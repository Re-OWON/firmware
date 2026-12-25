// The app build id of fw/build.rs, as a pure function so a host test of the fw crate can run it
// (src/main.rs includes this file under cfg(test)).

/// `<commit>` or `<commit>.dirty`. `head` = output of `git rev-parse` (None: no git), `status` =
/// output of `git status --porcelain` (None: the command failed). A failing status is never read
/// as clean: it gives the `.dirty` id.
pub fn build_id(head: Option<&str>, status: Option<&str>) -> String {
    match head {
        Some(h) if status.is_some_and(str::is_empty) => h.to_string(),
        Some(h) => format!("{h}.dirty"),
        None => "nogit".to_string(),
    }
}

/// The id of an image built without the `debug-cmds` feature (`--no-default-features`) names it: `<id>.nodebug`. The id of the
/// default feature set (the unit image) is unchanged.
pub fn with_features(id: String, debug_cmds: bool) -> String {
    if debug_cmds { id } else { format!("{id}.nodebug") }
}

#[cfg(test)]
mod tests {
    use super::{build_id, with_features};

    #[test]
    fn the_default_feature_set_keeps_the_id() {
        assert_eq!(with_features("abc123def".into(), true), "abc123def");
        assert_eq!(with_features("abc123def.dirty".into(), true), "abc123def.dirty");
    }

    #[test]
    fn an_image_without_the_debug_commands_names_it() {
        assert_eq!(with_features("abc123def".into(), false), "abc123def.nodebug");
        assert_eq!(with_features("abc123def.dirty".into(), false), "abc123def.dirty.nodebug");
    }

    #[test]
    fn a_failing_git_status_gives_the_dirty_id() {
        assert_eq!(build_id(Some("abc123def"), None), "abc123def.dirty");
    }

    #[test]
    fn a_clean_tree_gives_the_bare_commit() {
        assert_eq!(build_id(Some("abc123def"), Some("")), "abc123def");
    }

    #[test]
    fn a_changed_file_gives_the_dirty_id() {
        assert_eq!(build_id(Some("abc123def"), Some(" M fw/src/main.rs")), "abc123def.dirty");
    }

    #[test]
    fn no_git_gives_nogit() {
        assert_eq!(build_id(None, None), "nogit");
        assert_eq!(build_id(None, Some("")), "nogit");
    }
}
