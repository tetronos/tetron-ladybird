//! Sharing the tetron-wm desktop with a page (getDisplayMedia, as "Present
//! now" in Google Meet): the cell stream tetron-wm makes for a Chromecast, read
//! from `tetron-wm cast --url` and handed to the engine line by line. Needs
//! casttui, which serves that stream.
//!
//! The URL is a secret (whoever has it sees the desktop): it goes to no log and
//! to no page. tetron-wm shows its own red CAST sign while the stream runs.

use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Whether there is a desktop to share: this runs in a window of tetron-wm.
pub fn available() -> bool {
    std::env::var_os("TETRON_WM_SESSION").is_some_and(|s| !s.is_empty())
}

/// The running share of one tab. Dropping it stops the stream.
pub struct Share {
    pub tab: u32,
    stop: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<TcpStream>>>,
    thread: Option<JoinHandle<()>>,
}

impl Share {
    /// `event` gets each line of the stream (JSON), then once the end: None, or
    /// what went wrong.
    pub fn start(tab: u32, event: impl Fn(Result<String, Option<String>>) + Send + 'static) -> Share {
        let stop = Arc::new(AtomicBool::new(false));
        let stream = Arc::new(Mutex::new(None));
        let (s, t) = (stop.clone(), stream.clone());
        let thread = std::thread::spawn(move || {
            let end = run(&s, &t, &event).err();
            event(Err(end));
        });
        Share { tab, stop, stream, thread: Some(thread) }
    }

    pub fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn end(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(stream) = self.stream.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Stop, and wait until tetron-wm was told: for the end of the program.
    pub fn finish(mut self) {
        self.end();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.end();
    }
}

fn tetron_wm(args: &[&str]) -> Result<String, String> {
    let out = Command::new("tetron-wm")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("tetron-wm: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
    }
    let error = String::from_utf8_lossy(&out.stderr);
    Err(error.lines().last().unwrap_or("tetron-wm cast failed").to_owned())
}

/// Host with port, and path, of the stream's URL.
fn split_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    (host.contains(':') && path.ends_with('/') && !url.contains(char::is_whitespace)).then_some((host, path))
}

fn run(
    stop: &AtomicBool,
    slot: &Mutex<Option<TcpStream>>,
    event: &impl Fn(Result<String, Option<String>>),
) -> Result<(), String> {
    // A cast that runs already (to a TV) is not ours: this fails, and it goes on.
    let url = tetron_wm(&["cast", "--url"])?;
    // From here on the stream is ours to end, whatever happens.
    let result = read_stream(&url, stop, slot, event);
    let off = tetron_wm(&["cast", "off"]);
    if stop.load(Ordering::SeqCst) {
        return off.map(|_| ());
    }
    result.and(off.map(|_| ()))
}

fn read_stream(
    url: &str,
    stop: &AtomicBool,
    slot: &Mutex<Option<TcpStream>>,
    event: &impl Fn(Result<String, Option<String>>),
) -> Result<(), String> {
    let (host, path) = split_url(url).ok_or("tetron-wm cast gave no address")?;
    let broken = |e: std::io::Error| format!("the desktop stream: {e}");
    let mut stream = TcpStream::connect(host).map_err(broken)?;
    // casttui sends something at least every 15 s.
    stream.set_read_timeout(Some(Duration::from_secs(40))).map_err(broken)?;
    *slot.lock().unwrap() = Some(stream.try_clone().map_err(broken)?);
    if stop.load(Ordering::SeqCst) {
        return Ok(());
    }
    stream.write_all(format!("GET {path}events HTTP/1.0\r\nHost: {host}\r\n\r\n").as_bytes()).map_err(broken)?;
    let mut lines = BufReader::new(stream).lines();
    let status = lines.next().ok_or("the desktop stream ended")?.map_err(broken)?;
    if status.split(' ').nth(1) != Some("200") {
        return Err(format!("the desktop stream: {status}"));
    }
    for line in lines {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Some(data) = line.map_err(broken)?.strip_prefix("data: ") {
            event(Ok(data.to_owned()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_stream_url_and_refuses_anything_else() {
        assert_eq!(split_url("http://10.0.0.2:4711/abc/"), Some(("10.0.0.2:4711", "/abc/")));
        for url in ["", "https://10.0.0.2:1/a/", "http://10.0.0.2/a/", "http://h:1", "http://h:1/a b/", "http://h:1/a/\r\nX: y/"] {
            assert_eq!(split_url(url), None, "{url}");
        }
    }

    #[test]
    fn hands_on_the_lines_of_the_stream_and_stops() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/t/", server.local_addr().unwrap());
        let serve = std::thread::spawn(move || {
            let (mut s, _) = server.accept().unwrap();
            let mut request = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut request).unwrap();
            s.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"t\":\"hello\"}\n\n:\n\ndata: 2\n\n").unwrap();
            request
        });
        let got = Mutex::new(Vec::new());
        read_stream(&url, &AtomicBool::new(false), &Mutex::new(None), &|l| got.lock().unwrap().push(l.unwrap())).unwrap();
        assert_eq!(*got.lock().unwrap(), ["{\"t\":\"hello\"}", "2"]);
        assert_eq!(serve.join().unwrap(), "GET /t/events HTTP/1.0\r\n");
    }
}
