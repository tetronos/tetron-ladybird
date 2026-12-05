//! Paths typed in the file upload dialog, as in a shell: words separated by
//! spaces, `\` and quotes to keep a space in a name, `~` for the home
//! folder, `*` and `?` in the last part of a path to match several files,
//! and Tab to complete the last word.

use std::path::{Path, PathBuf};

/// The words of `text`, with escapes and quotes removed.
pub fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '\\') => {
                in_word = true;
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            (None, '\'' | '"') => {
                in_word = true;
                quote = Some(c);
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                }
                in_word = false;
            }
            (None, c) => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// `name` written so `words` reads it back as one word.
pub fn escape(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_whitespace() || "\\'\"*?".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// `~` and `~/...` to the home folder; a relative path from the working folder.
fn expand_home(word: &str) -> PathBuf {
    match (word.strip_prefix('~'), home()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(word),
    }
}

/// Whether `name` matches `pattern` (`*` any run, `?` one character).
fn matches(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| matches(rest, &name[i..])),
        Some(('?', rest)) => !name.is_empty() && matches(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && matches(rest, &name[1..]),
    }
}

/// The names in `dir`, sorted; hidden ones only when `hidden`.
fn names(dir: &Path, hidden: bool) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(if dir.as_os_str().is_empty() { Path::new(".") } else { dir })
        .map(|entries| entries.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| hidden || !n.starts_with('.')).collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// The files `text` names: each must be a readable regular file. With
/// `multiple` false, exactly one. An error says what is wrong, for the dialog.
pub fn resolve(text: &str, multiple: bool) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for word in words(text) {
        let path = expand_home(&word);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.contains(['*', '?']) {
            let pattern: Vec<char> = name.chars().collect();
            let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
            let found: Vec<PathBuf> = names(&dir, name.starts_with('.'))
                .into_iter()
                .filter(|n| matches(&pattern, &n.chars().collect::<Vec<_>>()))
                .map(|n| dir.join(n))
                .filter(|p| p.is_file())
                .collect();
            if found.is_empty() {
                return Err(format!("no files match {word}"));
            }
            files.extend(found);
        } else if path.is_dir() {
            return Err(format!("{word} is a folder"));
        } else if !path.is_file() {
            return Err(format!("no such file: {word}"));
        } else {
            files.push(path);
        }
    }
    match files.len() {
        0 => Err("type a file name (Tab completes)".into()),
        n if n > 1 && !multiple => Err(format!("{n} files; this page takes one")),
        _ => Ok(files.into_iter().map(|p| std::path::absolute(&p).unwrap_or(p)).collect()),
    }
}

/// Complete the last word of `text` (the cursor is at its end): the new
/// text, and the names that still match when more than one does.
pub fn complete(text: &str, multiple: bool) -> (String, Vec<String>) {
    // The last word as typed starts after the last unescaped space.
    let chars: Vec<char> = text.chars().collect();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            c if c.is_whitespace() => start = i + 1,
            _ => (),
        }
        i += 1;
    }
    let head: String = chars[..start].iter().collect();
    let last: String = chars[start..].iter().collect();
    let word = words(&last).pop().unwrap_or_default();
    // The folder part stays as typed; the name part is completed.
    let (dir_typed, prefix) = match word.rfind('/') {
        Some(i) => (&word[..=i], &word[i + 1..]),
        None => ("", word.as_str()),
    };
    let found: Vec<String> = names(&expand_home(dir_typed), prefix.starts_with('.')).into_iter().filter(|n| n.starts_with(prefix)).collect();
    let Some(first) = found.first() else { return (text.to_owned(), Vec::new()) };
    let common = found.iter().fold(first.clone(), |acc, n| acc.chars().zip(n.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a).collect());
    let mut completed = format!("{head}{}{}", escape(dir_typed), escape(&common));
    if found.len() == 1 {
        if expand_home(dir_typed).join(&common).is_dir() {
            completed.push('/');
        } else if multiple {
            completed.push(' ');
        }
        return (completed, Vec::new());
    }
    (completed, found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/files-test");
        let _ = std::fs::create_dir_all(dir.join("sub dir"));
        for name in ["a.png", "b.png", "notes.txt", "my file.pdf", ".hidden"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        dir
    }

    #[test]
    fn words_and_escapes() {
        assert_eq!(words(r"a\ b 'c d' e"), ["a b", "c d", "e"]);
        assert_eq!(words("  "), Vec::<String>::new());
        assert_eq!(words(&escape("my file*.pdf")), ["my file*.pdf"]);
    }

    #[test]
    fn wildcards() {
        let star: Vec<char> = "*.png".chars().collect();
        assert!(matches(&star, &"a.png".chars().collect::<Vec<_>>()));
        assert!(!matches(&star, &"a.pdf".chars().collect::<Vec<_>>()));
    }

    #[test]
    fn resolves_files_and_patterns() {
        let dir = tree();
        let d = dir.to_str().unwrap();
        assert_eq!(resolve(&format!("{d}/*.png"), true).unwrap().len(), 2);
        assert!(resolve(&format!("{d}/*.png"), false).is_err(), "two files where one is taken");
        assert_eq!(resolve(&format!("{d}/my\\ file.pdf"), false).unwrap(), [dir.join("my file.pdf")]);
        assert!(resolve(&format!("{d}/sub\\ dir"), false).unwrap_err().contains("folder"));
        assert!(resolve(&format!("{d}/nope"), false).unwrap_err().contains("no such file"));
        assert!(resolve("", false).is_err());
    }

    #[test]
    fn completes_names() {
        let dir = tree();
        let d = escape(dir.to_str().unwrap());
        assert_eq!(complete(&format!("{d}/no"), false), (format!("{d}/notes.txt"), vec![]));
        assert_eq!(complete(&format!("{d}/no"), true).0, format!("{d}/notes.txt "));
        assert_eq!(complete(&format!("{d}/su"), false).0, format!("{d}/sub\\ dir/"));
        assert_eq!(complete(&format!("{d}/my"), false).0, format!("{d}/my\\ file.pdf"));
        let (text, found) = complete(&format!("{d}/"), false);
        assert_eq!(text, format!("{d}/"));
        assert_eq!(found, ["a.png", "b.png", "my file.pdf", "notes.txt", "sub dir"], "no hidden files");
        // Earlier words stay as they are.
        assert_eq!(complete(&format!("x\\ y {d}/no"), true).0, format!("x\\ y {d}/notes.txt "));
    }
}
