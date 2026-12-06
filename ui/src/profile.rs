//! Profiles: separate sets of cookies, logins, history, settings and
//! bookmarks (`--profile NAME`), and private mode (`--private`), which keeps
//! nothing after it exits.
//!
//! The engine keeps its part in a Ladybird named profile: `tetron-ladybird`
//! for the default, `tetron-ladybird-NAME` for the others, so they never mix
//! with a desktop Ladybird's profiles. Private mode is the engine's
//! temporary profile, removed when it exits. Our own part (bookmarks, the
//! start page made from them) is `~/.config/tetron-ladybird/bookmarks.html`
//! for the default and `~/.config/tetron-ladybird/profiles/NAME/` for the
//! others; private mode shows the default bookmarks and saves none.

use std::path::PathBuf;

use crate::bookmarks::config_dir;

#[derive(Clone, Debug, PartialEq)]
pub enum Profile {
    Default,
    Named(String),
    Private,
}

/// The name `default`, or a name the engine takes: lowercase ASCII letters,
/// digits, `_` and `-`, at most 64 characters.
fn valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Options that take a value in the next argument.
pub const VALUE_OPTIONS: [&str; 3] = ["--profile", "--import-bookmarks", "--export-bookmarks"];

impl Profile {
    /// From `--private`, `--profile NAME` or `--profile=NAME`, else
    /// `$TETRON_LADYBIRD_PROFILE`, else the default. An error says why.
    pub fn from_args(args: &[String], env: Option<String>) -> Result<Profile, String> {
        let private = args.iter().any(|a| a == "--private");
        let given = args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix("--profile") {
            Some("") => Some(args.get(i + 1).cloned().unwrap_or_default()),
            Some(rest) => rest.strip_prefix('=').map(str::to_owned),
            None => None,
        });
        if private {
            return if given.is_some() { Err("--private and --profile can not be used together".into()) } else { Ok(Profile::Private) };
        }
        let Some(name) = given.or(env.filter(|e| !e.is_empty())) else { return Ok(Profile::Default) };
        if !valid(&name) {
            return Err(format!("profile name \"{name}\": use lowercase letters, digits, _ and - only"));
        }
        Ok(if name == "default" { Profile::Default } else { Profile::Named(name) })
    }

    /// The engine's named profile, or None for its temporary one.
    pub fn engine_name(&self) -> Option<String> {
        match self {
            Profile::Default => Some("tetron-ladybird".into()),
            Profile::Named(name) => Some(format!("tetron-ladybird-{name}")),
            Profile::Private => None,
        }
    }

    /// The bookmarks file read (and written, except in private mode).
    pub fn bookmarks_path(&self) -> Option<PathBuf> {
        let dir = config_dir()?.join("tetron-ladybird");
        Some(match self {
            Profile::Named(name) => dir.join("profiles").join(name).join("bookmarks.html"),
            _ => dir.join("bookmarks.html"),
        })
    }

    pub fn saves_bookmarks(&self) -> bool {
        *self != Profile::Private
    }

    /// The start page file, one per profile, so two windows with different
    /// profiles do not overwrite each other's.
    pub fn start_page_name(&self) -> String {
        match self {
            Profile::Default => "start.html".into(),
            Profile::Named(name) => format!("start-{name}.html"),
            Profile::Private => "start-private.html".into(),
        }
    }

    /// What the tab bar shows, None for the default profile.
    pub fn label(&self) -> Option<String> {
        match self {
            Profile::Default => None,
            Profile::Named(name) => Some(name.clone()),
            Profile::Private => Some("private".into()),
        }
    }
}

/// The named profiles made so far (each has a folder in
/// `~/.config/tetron-ladybird/profiles/`), sorted, after `default`.
pub fn list() -> Vec<String> {
    let mut names: Vec<String> = config_dir()
        .map(|d| d.join("tetron-ladybird").join("profiles"))
        .and_then(|d| std::fs::read_dir(d).ok())
        .map(|entries| entries.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| valid(n) && n != "default").collect())
        .unwrap_or_default();
    names.sort();
    names.insert(0, "default".into());
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        std::iter::once("tetron-ladybird").chain(list.iter().copied()).map(str::to_owned).collect()
    }

    #[test]
    fn options_and_environment() {
        assert_eq!(Profile::from_args(&args(&[]), None), Ok(Profile::Default));
        assert_eq!(Profile::from_args(&args(&["--profile", "work"]), None), Ok(Profile::Named("work".into())));
        assert_eq!(Profile::from_args(&args(&["--profile=work"]), None), Ok(Profile::Named("work".into())));
        assert_eq!(Profile::from_args(&args(&[]), Some("home".into())), Ok(Profile::Named("home".into())));
        assert_eq!(Profile::from_args(&args(&["--profile", "work"]), Some("home".into())), Ok(Profile::Named("work".into())), "the option wins");
        assert_eq!(Profile::from_args(&args(&["--profile", "default"]), None), Ok(Profile::Default));
        assert_eq!(Profile::from_args(&args(&["--private"]), Some("home".into())), Ok(Profile::Private));
        assert!(Profile::from_args(&args(&["--profile", "Work"]), None).is_err());
        assert!(Profile::from_args(&args(&["--profile", "a/b"]), None).is_err());
        assert!(Profile::from_args(&args(&["--profile"]), None).is_err());
        assert!(Profile::from_args(&args(&["--private", "--profile", "x"]), None).is_err());
    }

    #[test]
    fn names_and_paths() {
        assert_eq!(Profile::Default.engine_name().as_deref(), Some("tetron-ladybird"));
        assert_eq!(Profile::Named("work".into()).engine_name().as_deref(), Some("tetron-ladybird-work"));
        assert_eq!(Profile::Private.engine_name(), None);
        let work = Profile::Named("work".into()).bookmarks_path().unwrap();
        assert!(work.ends_with("tetron-ladybird/profiles/work/bookmarks.html"));
        assert_eq!(Profile::Private.bookmarks_path(), Profile::Default.bookmarks_path());
        assert!(!Profile::Private.saves_bookmarks());
        assert_eq!(Profile::Named("work".into()).start_page_name(), "start-work.html");
        assert_eq!(Profile::Default.label(), None);
    }
}
