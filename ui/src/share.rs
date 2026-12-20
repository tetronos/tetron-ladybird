//! Sharing the screen with a page (getDisplayMedia, as "Present now" in Google
//! Meet), handed to the engine as lines of JSON. Two sources:
//!
//! - The whole screen, X11 or macOS: ffmpeg captures it, as `casttui --desktop`
//!   does, and each picture is a line {"t":"jpeg","data":BASE64}.
//! - The tetron-wm desktop: the cell stream tetron-wm makes for a Chromecast,
//!   read from `tetron-wm cast --url`. Needs casttui, which serves it.
//!
//! The URL is a secret (whoever has it sees the desktop): it goes to no log and
//! to no page. tetron-wm shows its own red CAST sign while the stream runs.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// The sources, as bits (tetron_screen_source).
pub const TETRON_WM: u32 = 1;
pub const WHOLE_SCREEN: u32 = 2;

/// Pictures per second of the whole screen, and how wide they get at most.
const FPS: &str = "15";
const MAX_WIDTH: u32 = 1920;

/// What can be shared here.
pub fn available() -> u32 {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let mut sources = 0;
    // In a window of tetron-wm.
    if var("TETRON_WM_SESSION").is_some() {
        sources |= TETRON_WM;
    }
    if capture_input(cfg!(target_os = "macos"), var("DISPLAY"), var("WAYLAND_DISPLAY")).is_some() && on_path("ffmpeg") {
        sources |= WHOLE_SCREEN;
    }
    sources
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// ffmpeg's input for the whole screen. None on Wayland, where X11 shows only
/// part of it, without a screen, and over ssh, where the display is another
/// computer's.
fn capture_input(macos: bool, display: Option<String>, wayland: Option<String>) -> Option<Vec<String>> {
    let args = |list: &[&str]| Some(list.iter().map(|s| s.to_string()).collect());
    if macos {
        return args(&["-f", "avfoundation", "-capture_cursor", "1", "-framerate", FPS, "-pixel_format", "nv12", "-i", "Capture screen 0:none", "-r", FPS]);
    }
    let display = display.filter(|d| d.starts_with(':') && wayland.is_none())?;
    args(&["-f", "x11grab", "-framerate", FPS, "-i", &display])
}

/// What a share reads from, to end it from another thread.
enum Source {
    Stream(TcpStream),
    Program(Child),
}

/// The running share of one tab. Dropping it stops the stream.
pub struct Share {
    pub tab: u32,
    stop: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<Source>>>,
    thread: Option<JoinHandle<()>>,
}

impl Share {
    /// `source` is one of the bits of available(). `event` gets each line of the stream (JSON), then once the end: None, or
    /// what went wrong.
    pub fn start(tab: u32, source: u32, event: impl Fn(Result<String, Option<String>>) + Send + 'static) -> Share {
        let stop = Arc::new(AtomicBool::new(false));
        let stream = Arc::new(Mutex::new(None));
        let (s, t) = (stop.clone(), stream.clone());
        let thread = std::thread::spawn(move || {
            let end = if source == WHOLE_SCREEN { capture(&s, &t, &event) } else { run(&s, &t, &event) }.err();
            event(Err(end));
        });
        Share { tab, stop, stream, thread: Some(thread) }
    }

    pub fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn end(&self) {
        self.stop.store(true, Ordering::SeqCst);
        match self.stream.lock().unwrap().take() {
            Some(Source::Stream(stream)) => {
                let _ = stream.shutdown(Shutdown::Both);
            }
            Some(Source::Program(mut child)) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            None => (),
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

/// The whole screen, picture by picture, until stopped.
fn capture(
    stop: &AtomicBool,
    slot: &Mutex<Option<Source>>,
    event: &impl Fn(Result<String, Option<String>>),
) -> Result<(), String> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let input = capture_input(cfg!(target_os = "macos"), var("DISPLAY"), var("WAYLAND_DISPLAY")).ok_or("no screen to share")?;
    // Even sizes, as video needs. A screen that stands still gives about one
    // picture a second instead of all of them.
    let filter = format!("scale='trunc(min({MAX_WIDTH},iw)/2)*2':-2,mpdecimate=max=14");
    let mut child = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-fflags", "nobuffer"])
        .args(input)
        .args(["-vf", &filter, "-fps_mode", "passthrough", "-c:v", "mjpeg", "-q:v", "3", "-flush_packets", "1", "-f", "image2pipe", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    let (out, mut err) = (child.stdout.take().ok_or("ffmpeg: no output")?, child.stderr.take().ok_or("ffmpeg: no output")?);
    *slot.lock().unwrap() = Some(Source::Program(child));
    // Stopped before it was there to be stopped.
    if stop.load(Ordering::SeqCst) {
        if let Some(Source::Program(mut child)) = slot.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        return Ok(());
    }
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = err.read_to_end(&mut text);
        String::from_utf8_lossy(&text).lines().last().unwrap_or("").to_owned()
    });
    read_jpegs(out, |jpeg| event(Ok(format!("{{\"t\":\"jpeg\",\"data\":\"{}\"}}", base64(jpeg)))));
    if let Some(Source::Program(mut child)) = slot.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let error = errors.join().unwrap_or_default();
    if stop.load(Ordering::SeqCst) {
        return Ok(());
    }
    Err(if error.is_empty() { "the screen capture ended".into() } else { format!("ffmpeg: {error}") })
}

/// Cut a stream of JPEG pictures: each ends with FF D9, which is nowhere else
/// in a picture of ffmpeg's (FF in the data is always followed by 00).
fn read_jpegs(mut from: impl Read, mut picture: impl FnMut(&[u8])) {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 1 << 16];
    while let Ok(n) = from.read(&mut chunk) {
        if n == 0 {
            break;
        }
        // The end may lie across two reads.
        let mut look = buf.len().saturating_sub(1);
        buf.extend_from_slice(&chunk[..n]);
        while let Some(i) = buf[look..].windows(2).position(|w| w == [0xFF, 0xD9]) {
            let end = look + i + 2;
            picture(&buf[..end]);
            buf.drain(..end);
            look = 0;
        }
    }
}

fn base64(data: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { DIGITS[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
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
    slot: &Mutex<Option<Source>>,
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
    slot: &Mutex<Option<Source>>,
    event: &impl Fn(Result<String, Option<String>>),
) -> Result<(), String> {
    let (host, path) = split_url(url).ok_or("tetron-wm cast gave no address")?;
    let broken = |e: std::io::Error| format!("the desktop stream: {e}");
    let mut stream = TcpStream::connect(host).map_err(broken)?;
    // casttui sends something at least every 15 s.
    stream.set_read_timeout(Some(Duration::from_secs(40))).map_err(broken)?;
    *slot.lock().unwrap() = Some(Source::Stream(stream.try_clone().map_err(broken)?));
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
    fn finds_the_screen_only_where_all_of_it_can_be_captured() {
        let s = |v: &str| Some(v.to_owned());
        assert!(capture_input(false, s(":0"), None).unwrap().contains(&":0".to_owned()));
        assert_eq!(capture_input(false, s(":0"), s("wayland-0")), None);
        assert_eq!(capture_input(false, s("localhost:10.0"), None), None, "ssh: another computer's screen");
        assert_eq!(capture_input(false, None, None), None, "the console");
        assert!(capture_input(true, None, None).unwrap().contains(&"avfoundation".to_owned()));
    }

    #[test]
    fn cuts_pictures_also_where_a_read_ends_inside_the_end_mark() {
        struct Bytes(Vec<Vec<u8>>);
        impl Read for Bytes {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let Some(part) = (!self.0.is_empty()).then(|| self.0.remove(0)) else { return Ok(0) };
                buf[..part.len()].copy_from_slice(&part);
                Ok(part.len())
            }
        }
        let mut got = Vec::new();
        read_jpegs(Bytes(vec![vec![0xFF, 0xD8, 1, 0xFF], vec![0xD9, 0xFF, 0xD8, 2, 0xFF, 0xD9, 0xFF, 0xD8], vec![3]]), |p| got.push(p.to_vec()));
        assert_eq!(got, [vec![0xFF, 0xD8, 1, 0xFF, 0xD9], vec![0xFF, 0xD8, 2, 0xFF, 0xD9]], "the unfinished one is dropped");
    }

    #[test]
    fn encodes_base64() {
        for (data, text) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg==")] {
            assert_eq!(base64(data.as_bytes()), text);
        }
        assert_eq!(base64(&[0xFB, 0xFF]), "+/8=");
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
