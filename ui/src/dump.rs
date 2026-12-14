//! Options of `--dump URL` (print a page as text) and `--search WORDS` (print
//! search results), which exit when done. The engine side is
//! frontend/Dump.cpp; this only reads the command line.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};

use crate::profile::Profile;

#[derive(Debug, PartialEq)]
pub struct Options {
    pub url: String,
    /// The engine profile, None for a temporary one.
    pub profile: Option<String>,
    /// Columns to wrap at, 0 for no wrapping.
    pub width: u32,
    /// How long the page must stay unchanged after loading.
    pub wait_ms: u32,
    pub timeout_s: u32,
    pub links: bool,
    /// `--search`: `url` is a results page, printed as a list of its results.
    pub search: bool,
}

/// DuckDuckGo's page without scripts: its results are easy to tell apart.
const SEARCH_URL: &str = "https://html.duckduckgo.com/html/?q=";

fn query_url(words: &[String]) -> String {
    let mut url = SEARCH_URL.to_owned();
    for b in words.join(" ").bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => url.push(b.into()),
            b' ' => url.push('+'),
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    url
}

/// None without `--dump` or `--search`. Unlike the browser, they use a temporary
/// profile unless `--profile` names one.
pub fn parse(args: &[String], columns: u32) -> Option<Result<Options, String>> {
    args.iter().any(|a| a == "--dump" || a == "--search").then(|| options(args, columns))
}

fn options(args: &[String], columns: u32) -> Result<Options, String> {
    let search = args.iter().any(|a| a == "--search");
    if search && args.iter().any(|a| a == "--dump") {
        return Err("--dump and --search can not be used together".into());
    }
    // A results page has no scripts to wait for.
    let wait_ms = if search { 200 } else { 750 };
    let mut o = Options { url: String::new(), profile: None, width: columns, wait_ms, timeout_s: 30, links: true, search };
    let mut words = Vec::new();
    let mut rest = args.iter().skip(1);
    while let Some(arg) = rest.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_owned())),
            _ => (arg.as_str(), None),
        };
        let mut value = || inline.clone().or_else(|| rest.next().cloned()).ok_or(format!("{name} needs a value"));
        let number = |v: String| v.parse::<u32>().map_err(|_| format!("{name}: not a number: {v}"));
        match name {
            "--dump" | "--search" => {}
            "--no-links" if !search => o.links = false,
            "--private" => o.profile = None,
            "--width" => o.width = number(value()?)?,
            "--wait" => o.wait_ms = number(value()?)?,
            "--timeout" => o.timeout_s = number(value()?)?.clamp(1, 3600),
            "--profile" => o.profile = Profile::from_args(&["--profile".into(), value()?], None)?.engine_name(),
            _ if name.starts_with('-') => return Err(format!("{name} does not go with {}", if search { "--search" } else { "--dump" })),
            _ if search => words.push(arg.clone()),
            _ if o.url.is_empty() => o.url = arg.clone(),
            _ => return Err("--dump takes one URL".into()),
        }
    }
    if search {
        if words.iter().all(|w| w.trim().is_empty()) {
            return Err("--search needs words to search for".into());
        }
        o.url = query_url(&words);
    } else if o.url.is_empty() {
        return Err("--dump needs a URL".into());
    }
    Ok(o)
}

/// Columns of the output: the terminal's, else $COLUMNS, else 80.
fn columns() -> u32 {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) } == 0 && size.ws_col > 0 {
        return size.ws_col.into();
    }
    std::env::var("COLUMNS").ok().and_then(|c| c.parse().ok()).unwrap_or(80)
}

#[repr(C)]
pub struct CDump {
    url: *const c_char,
    profile: *const c_char,
    width: u32,
    wait_ms: u32,
    timeout_s: u32,
    links: c_int,
    search: c_int,
}

/// -1 without `--dump`, 0 with `out` filled, else the exit status.
/// The strings in `out` live as long as the process.
#[no_mangle]
pub extern "C" fn tetron_ui_dump_options(argc: c_int, argv: *const *const c_char, out: *mut CDump) -> c_int {
    let args: Vec<String> = (0..argc as isize)
        .map(|i| unsafe { *argv.offset(i) })
        .map(|a| unsafe { CStr::from_ptr(a) }.to_string_lossy().into_owned())
        .collect();
    let o = match parse(&args, columns()) {
        None => return -1,
        Some(Err(e)) => {
            eprintln!("tetron-ladybird: {e}");
            return 2;
        }
        Some(Ok(o)) => o,
    };
    let keep = |s: String| CString::new(s).map_or(std::ptr::null(), |c| c.into_raw().cast_const());
    let dump = CDump {
        url: keep(o.url),
        profile: o.profile.map_or(std::ptr::null(), keep),
        width: o.width,
        wait_ms: o.wait_ms,
        timeout_s: o.timeout_s,
        links: o.links.into(),
        search: o.search.into(),
    };
    unsafe { out.write(dump) };
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        std::iter::once("tetron-ladybird").chain(a.iter().copied()).map(str::to_owned).collect()
    }

    #[test]
    fn options_and_defaults() {
        assert!(parse(&args(&["example.com"]), 80).is_none());
        let o = parse(&args(&["--dump", "example.com"]), 100).unwrap().unwrap();
        assert_eq!((o.url.as_str(), o.profile.as_deref(), o.width, o.wait_ms, o.links), ("example.com", None, 100, 750, true));
        let o = parse(&args(&["--width=0", "--dump", "--wait", "2000", "--no-links", "--profile", "work", "a?b=c"]), 80).unwrap().unwrap();
        assert_eq!((o.url.as_str(), o.profile.as_deref(), o.width, o.wait_ms, o.links), ("a?b=c", Some("tetron-ladybird-work"), 0, 2000, false));
    }

    #[test]
    fn search_words() {
        let o = parse(&args(&["--search", "c++ & rust", "--width", "60", "docs"]), 80).unwrap().unwrap();
        assert_eq!((o.url.as_str(), o.search, o.width, o.wait_ms), ("https://html.duckduckgo.com/html/?q=c%2B%2B+%26+rust+docs", true, 60, 200));
        for bad in [&["--search"][..], &["--search", "--dump", "a"], &["--search", "--no-links", "a"]] {
            assert!(parse(&args(bad), 80).unwrap().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn errors() {
        for bad in [&["--dump"][..], &["--dump", "a", "b"], &["--dump", "--width", "x", "a"], &["--dump", "--kitty", "a"], &["--dump", "a", "--wait"]] {
            assert!(parse(&args(bad), 80).unwrap().is_err(), "{bad:?}");
        }
    }
}
