//! Bookmarks: kept in a Netscape bookmark file (the format every browser
//! imports and exports), `<config>/tetron-ladybird/bookmarks.html`, where
//! `<config>` is `$XDG_CONFIG_HOME` or `~/.config`. The start page is made
//! from it (`start_page`).
//!
//! Format: `<DT><A HREF="url" ADD_DATE="secs">Title</A>` for a bookmark,
//! `<DT><H3>Name</H3>` followed by `<DL><p> ... </DL><p>` for a folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Link { title: String, url: String, added: i64 },
    Folder { name: String, items: Vec<Item> },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bookmarks {
    pub items: Vec<Item>,
}

/// `$XDG_CONFIG_HOME` or `~/.config`.
pub fn config_dir() -> Option<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")),
    }
}

pub fn default_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("tetron-ladybird").join("bookmarks.html"))
}

/// tetron-browser's bookmarks, imported once on the first run.
pub fn tetron_browser_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("tetron-browser").join("bookmarks.html"))
}

fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Value of attribute `name` in the tag text `tag` (case-insensitive name).
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[at..];
    let value = match rest.chars().next()? {
        q @ ('"' | '\'') => rest[1..].split(q).next()?,
        _ => rest.split(|c: char| c.is_whitespace() || c == '>').next()?,
    };
    Some(unescape(value))
}

impl Bookmarks {
    /// Parse a Netscape bookmark file. Unknown markup is skipped, so any
    /// browser's export reads.
    pub fn parse(html: &str) -> Bookmarks {
        // A stack of open folders; the root is the bottom one.
        let mut stack: Vec<(String, Vec<Item>)> = vec![(String::new(), Vec::new())];
        let mut pending_folder: Option<String> = None;
        let mut rest = html;

        while let Some(start) = rest.find('<') {
            rest = &rest[start..];
            // Comments can mention tags (tetron-browser's file explains its
            // format in one): skip them whole.
            if rest.starts_with("<!--") {
                rest = rest.find("-->").map_or("", |end| &rest[end + 3..]);
                continue;
            }
            let Some(end) = rest.find('>') else { break };
            let tag = &rest[1..end];
            let name = tag.split(|c: char| c.is_whitespace() || c == '/').find(|s| !s.is_empty()).unwrap_or("").to_ascii_lowercase();
            let closing = tag.starts_with('/');
            rest = &rest[end + 1..];

            match (name.as_str(), closing) {
                ("a", false) => {
                    let text_end = rest.to_ascii_lowercase().find("</a").unwrap_or(rest.len());
                    let title = unescape(rest[..text_end].trim());
                    if let Some(url) = attribute(tag, "href") {
                        let added = attribute(tag, "add_date").and_then(|v| v.parse().ok()).unwrap_or(0);
                        stack.last_mut().unwrap().1.push(Item::Link { title, url, added });
                    }
                    rest = &rest[text_end..];
                }
                ("h3", false) => {
                    let text_end = rest.to_ascii_lowercase().find("</h3").unwrap_or(rest.len());
                    pending_folder = Some(unescape(rest[..text_end].trim()));
                    rest = &rest[text_end..];
                }
                ("dl", false) => {
                    // The list after a folder name holds that folder; the first
                    // list of the file is the root itself.
                    if let Some(name) = pending_folder.take() {
                        stack.push((name, Vec::new()));
                    } else if stack.len() > 1 || !stack[0].1.is_empty() {
                        stack.push((String::new(), Vec::new()));
                    }
                }
                ("dl", true) if stack.len() > 1 => {
                    let (name, items) = stack.pop().unwrap();
                    stack.last_mut().unwrap().1.push(Item::Folder { name, items });
                }
                _ => (),
            }
        }
        while stack.len() > 1 {
            let (name, items) = stack.pop().unwrap();
            stack.last_mut().unwrap().1.push(Item::Folder { name, items });
        }
        Bookmarks { items: stack.pop().unwrap().1 }
    }

    /// The Netscape bookmark file.
    pub fn to_html(&self) -> String {
        fn write(items: &[Item], depth: usize, out: &mut String) {
            let pad = "    ".repeat(depth);
            for item in items {
                match item {
                    Item::Link { title, url, added } => {
                        out.push_str(&format!("{pad}<DT><A HREF=\"{}\" ADD_DATE=\"{added}\">{}</A>\n", escape(url), escape(title)))
                    }
                    Item::Folder { name, items } => {
                        out.push_str(&format!("{pad}<DT><H3>{}</H3>\n{pad}<DL><p>\n", escape(name)));
                        write(items, depth + 1, out);
                        out.push_str(&format!("{pad}</DL><p>\n"));
                    }
                }
            }
        }
        let mut out = String::from(
            "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n",
        );
        write(&self.items, 1, &mut out);
        out.push_str("</DL><p>\n");
        out
    }

    pub fn load(path: &Path) -> io::Result<Bookmarks> {
        Ok(Self::parse(&fs::read_to_string(path)?))
    }

    /// Write through a temporary file and a rename, so a crash never leaves
    /// half a file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("html.tmp");
        fs::write(&tmp, self.to_html())?;
        fs::rename(&tmp, path)
    }

    fn links(&self) -> Vec<(&str, &str)> {
        fn walk<'a>(items: &'a [Item], out: &mut Vec<(&'a str, &'a str)>) {
            for item in items {
                match item {
                    Item::Link { title, url, .. } => out.push((title, url)),
                    Item::Folder { items, .. } => walk(items, out),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, &mut out);
        out
    }

    /// Whether `url` is a bookmark. A trailing slash does not count:
    /// `https://example.org` and `https://example.org/` are one page.
    pub fn contains(&self, url: &str) -> bool {
        self.links().iter().any(|(_, u)| same_url(u, url))
    }

    pub fn add(&mut self, title: &str, url: &str, added: i64) {
        if !self.contains(url) {
            let title = if title.is_empty() { url } else { title };
            self.items.push(Item::Link { title: title.to_owned(), url: url.to_owned(), added });
        }
    }

    pub fn remove(&mut self, url: &str) {
        fn walk(items: &mut Vec<Item>, url: &str) {
            items.retain(|item| !matches!(item, Item::Link { url: u, .. } if same_url(u, url)));
            for item in items.iter_mut() {
                if let Item::Folder { items, .. } = item {
                    walk(items, url);
                }
            }
        }
        walk(&mut self.items, url);
    }

    /// Add the page, or remove it when it is already a bookmark. True if added.
    pub fn toggle(&mut self, title: &str, url: &str, added: i64) -> bool {
        if self.contains(url) {
            self.remove(url);
            false
        } else {
            self.add(title, url, added);
            true
        }
    }

    /// Add every bookmark of `other` that is not here yet, folders kept.
    pub fn merge(&mut self, other: Bookmarks) {
        fn walk(items: Vec<Item>, into: &mut Bookmarks, out: &mut Vec<Item>) {
            for item in items {
                match item {
                    Item::Link { ref url, .. } if into.contains(url) => (),
                    Item::Link { .. } => out.push(item),
                    Item::Folder { name, items } => {
                        let mut sub = Vec::new();
                        walk(items, into, &mut sub);
                        if !sub.is_empty() {
                            out.push(Item::Folder { name, items: sub });
                        }
                    }
                }
            }
        }
        let mut new = Vec::new();
        walk(other.items, self, &mut new);
        self.items.extend(new);
    }

    /// The start page: a search box for `search` (the engine's name and its
    /// query URL with %s, see `search_form`) and the bookmarks by folder,
    /// styled to read well in a terminal (light, as tetron-wm's Start Page).
    pub fn start_page(&self, search: Option<(&str, &str)>) -> String {
        fn list(items: &[Item], out: &mut String) {
            let links: Vec<&Item> = items.iter().filter(|i| matches!(i, Item::Link { .. })).collect();
            if !links.is_empty() {
                out.push_str("<ul>\n");
                for item in links {
                    if let Item::Link { title, url, .. } = item {
                        out.push_str(&format!("<li><a href=\"{}\">{}</a></li>\n", escape(url), escape(title)));
                    }
                }
                out.push_str("</ul>\n");
            }
            for item in items {
                if let Item::Folder { name, items } = item {
                    out.push_str(&format!("<section><h2>{}</h2>\n", escape(name)));
                    list(items, out);
                    out.push_str("</section>\n");
                }
            }
        }
        let mut body = String::new();
        if self.items.is_empty() {
            body.push_str("<p class=\"empty\">No bookmarks yet: ☆ in the top bar or Ctrl+D bookmarks a page.</p>\n");
        } else {
            list(&self.items, &mut body);
        }
        let form = search.and_then(|(name, url)| search_form(name, url)).unwrap_or_else(|| {
            "<p class=\"empty\">No search engine: choose one in <a href=\"about:settings\">about:settings</a> (Search).</p>".into()
        });
        format!(
            "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>Start</title><style>\n\
             body {{ background: #fff; color: #222; margin: 2em 4em; }}\n\
             form {{ margin: 0 0 2em 0; }} input {{ width: 60%; padding: 0.3em; }}\n\
             button {{ background: #1a55c4; color: #fff; border: 0; padding: 0.3em 1em; }}\n\
             h2 {{ font-size: 1em; color: #555; margin: 1.5em 0 0.5em 0; }}\n\
             ul {{ list-style: none; padding: 0; margin: 0; columns: 2; }} li {{ margin: 0.2em 0; }}\n\
             a {{ color: #1a55c4; text-decoration: none; }} .empty {{ color: #777; }}\n\
             nav {{ margin: 0 0 1em 0; }} nav a {{ margin-right: 1.5em; }}\n\
             </style></head><body>\n\
             <nav><a href=\"about:settings\">Settings</a> <a href=\"about:history\">History</a> <a href=\"https://tetronos.github.io/\">tetronos</a></nav>\n\
             {form}\n\
             {body}</body></html>\n"
        )
    }
}

/// A GET form for a search engine's query URL, such as
/// `https://www.qwant.com/?q=%s&t=web`: the part before `?` is the action,
/// the parameter whose value is `%s` the search field, the others hidden
/// fields. None when %s is not a whole parameter value.
pub fn search_form(name: &str, url: &str) -> Option<String> {
    let (action, query) = url.split_once('?')?;
    let mut field = None;
    let mut hidden = String::new();
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if value == "%s" {
            field = Some(key);
        } else if !value.contains("%s") {
            hidden.push_str(&format!("<input type=\"hidden\" name=\"{}\" value=\"{}\">", escape(key), escape(value)));
        } else {
            return None;
        }
    }
    let field = field?;
    Some(format!(
        "<form action=\"{}\"><input name=\"{}\" placeholder=\"Search {}\" autofocus> <button type=\"submit\">Search</button>{hidden}</form>",
        escape(action),
        escape(field),
        escape(name)
    ))
}

/// Where the start page is written: `$XDG_CACHE_HOME/tetron-ladybird/start.html`.
pub fn start_page_path(name: &str) -> Option<PathBuf> {
    let cache = match std::env::var_os("XDG_CACHE_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    Some(cache.join("tetron-ladybird").join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIREFOX: &str = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks Menu</H1>
<!-- A <DT><H3> starts a folder, a <DT><A HREF> is one bookmark. -->
<DL><p>
    <DT><A HREF="https://ladybird.org/" ADD_DATE="1700000000" ICON="data:x">Ladybird &amp; friends</A>
    <DT><H3 ADD_DATE="1">News</H3>
    <DL><p>
        <DT><A HREF="https://news.ycombinator.com/">HN</A>
        <DT><H3>Deep</H3>
        <DL><p>
            <DT><A HREF='https://lwn.net/'>LWN</A>
        </DL><p>
    </DL><p>
    <DT><A HREF="https://wikipedia.org/">Wikipedia</A>
</DL>
"#;

    #[test]
    fn parses_another_browsers_export() {
        let b = Bookmarks::parse(FIREFOX);
        assert_eq!(b.items.len(), 3);
        assert_eq!(b.items[0], Item::Link { title: "Ladybird & friends".into(), url: "https://ladybird.org/".into(), added: 1700000000 });
        let Item::Folder { name, items } = &b.items[1] else { panic!("folder") };
        assert_eq!(name, "News");
        assert!(matches!(&items[1], Item::Folder { name, items } if name == "Deep" && items.len() == 1));
        assert!(b.contains("https://lwn.net/"));
    }

    #[test]
    fn round_trip() {
        let b = Bookmarks::parse(FIREFOX);
        assert_eq!(Bookmarks::parse(&b.to_html()), b);
    }

    #[test]
    fn toggle_and_merge() {
        let mut b = Bookmarks::default();
        assert!(b.toggle("Example", "https://example.org/", 5));
        assert!(b.contains("https://example.org/"));
        b.merge(Bookmarks::parse(FIREFOX));
        b.merge(Bookmarks::parse(FIREFOX));
        assert_eq!(b.links().len(), 5, "merge adds each bookmark once");
        assert!(b.contains("https://lwn.net"), "trailing slash does not count");
        assert!(!b.toggle("", "https://lwn.net/", 0));
        assert!(!b.contains("https://lwn.net/"));
    }

    #[test]
    fn save_is_atomic_and_readable() {
        let dir = std::env::temp_dir().join(format!("tetron-ladybird-bm-{}", std::process::id()));
        let path = dir.join("bookmarks.html");
        let b = Bookmarks::parse(FIREFOX);
        b.save(&path).unwrap();
        assert_eq!(Bookmarks::load(&path).unwrap(), b);
        assert!(!dir.join("bookmarks.html.tmp").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn start_page_lists_folders() {
        let page = Bookmarks::parse(FIREFOX).start_page(None);
        assert!(page.contains("<h2>News</h2>") && page.contains("href=\"https://lwn.net/\""));
    }

    #[test]
    fn start_page_links_settings_history_and_tetronos() {
        let page = Bookmarks::default().start_page(None);
        for href in ["about:settings", "about:history", "https://tetronos.github.io/"] {
            assert!(page.contains(&format!("<a href=\"{href}\">")), "{href}");
        }
    }

    #[test]
    fn start_page_search_has_a_button() {
        let page = Bookmarks::default().start_page(Some(("DuckDuckGo", "https://duckduckgo.com/?q=%s")));
        assert!(page.contains("<form action=\"https://duckduckgo.com/\"><input name=\"q\" placeholder=\"Search DuckDuckGo\" autofocus> <button type=\"submit\">Search</button></form>"));
        assert!(Bookmarks::default().start_page(None).contains("about:settings"));
    }

    #[test]
    fn search_forms_from_query_urls() {
        let qwant = search_form("Qwant", "https://www.qwant.com/?q=%s&t=web").unwrap();
        assert!(qwant.contains("action=\"https://www.qwant.com/\"") && qwant.contains("name=\"q\""));
        assert!(qwant.contains("<input type=\"hidden\" name=\"t\" value=\"web\">"));
        assert!(search_form("Yandex", "https://yandex.com/search/?text=%s").unwrap().contains("name=\"text\""));
        assert_eq!(search_form("Odd", "https://example.com/search/%s"), None);
        assert_eq!(search_form("Odd", "https://example.com/?q=x%s"), None);
    }
}
