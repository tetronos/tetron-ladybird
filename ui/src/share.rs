//! Sharing the screen with a page (getDisplayMedia, as "Present now" in Google
//! Meet), handed to the engine as lines of JSON. Two sources:
//!
//! - The whole screen, X11 or macOS: ffmpeg captures it, as `casttui --desktop`
//!   does, and each picture is a line {"t":"jpeg","data":BASE64}.
//! - The tetron-wm desktop, its cells and pictures: the lines of `tetron-wm
//!   share` as they are (the protocol is described there). tetron-wm shows its
//!   own red SHARE sign meanwhile.
//!
//! Both are a program whose output is read until it is stopped.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// The sources, as bits (tetron_screen_source).
pub const TETRON_WM: u32 = 1;
pub const WHOLE_SCREEN: u32 = 2;
/// There is a screen, but ffmpeg is missing: a hint, not a source.
pub const NEEDS_FFMPEG: u32 = 4;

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
    if capture_input(cfg!(target_os = "macos"), var("DISPLAY"), var("WAYLAND_DISPLAY")).is_some() {
        sources |= if on_path("ffmpeg") { WHOLE_SCREEN } else { NEEDS_FFMPEG };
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

/// The running share of one tab. Dropping it stops the stream.
pub struct Share {
    pub tab: u32,
    stop: Arc<AtomicBool>,
    program: Arc<Mutex<Option<Child>>>,
    thread: Option<JoinHandle<()>>,
}

impl Share {
    /// `source` is one of the bits of available(). `event` gets each line of the stream (JSON), then once the end: None, or
    /// what went wrong.
    pub fn start(tab: u32, source: u32, event: impl Fn(Result<String, Option<String>>) + Send + 'static) -> Share {
        let stop = Arc::new(AtomicBool::new(false));
        let program = Arc::new(Mutex::new(None));
        let (s, t) = (stop.clone(), program.clone());
        let thread = std::thread::spawn(move || {
            let end = if source == WHOLE_SCREEN { capture(&s, &t, &event) } else { tetron_wm(&s, &t, &event) }.err();
            event(Err(end));
        });
        Share { tab, stop, program, thread: Some(thread) }
    }

    pub fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn end(&self) {
        self.stop.store(true, Ordering::SeqCst);
        end_program(&self.program);
    }

    /// Stop, and wait until it has ended: for the end of the program.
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
    slot: &Mutex<Option<Child>>,
    event: &impl Fn(Result<String, Option<String>>),
) -> Result<(), String> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let input = capture_input(cfg!(target_os = "macos"), var("DISPLAY"), var("WAYLAND_DISPLAY")).ok_or("no screen to share")?;
    // Even sizes, as video needs. A screen that stands still gives about one
    // picture a second instead of all of them.
    let filter = format!("scale='trunc(min({MAX_WIDTH},iw)/2)*2':-2,mpdecimate=max=14");
    let mut command = Command::new("ffmpeg");
    command
        .args(["-nostdin", "-loglevel", "error", "-fflags", "nobuffer"])
        .args(input)
        .args(["-vf", &filter, "-fps_mode", "passthrough", "-c:v", "mjpeg", "-q:v", "3", "-flush_packets", "1", "-f", "image2pipe", "pipe:1"]);
    follow(command, "ffmpeg", stop, slot, |out| {
        read_jpegs(out, |jpeg| event(Ok(format!("{{\"t\":\"jpeg\",\"data\":\"{}\"}}", base64(jpeg)))));
    })
}

/// The tetron-wm desktop, line by line, until stopped here or there.
fn tetron_wm(
    stop: &AtomicBool,
    slot: &Mutex<Option<Child>>,
    event: &impl Fn(Result<String, Option<String>>),
) -> Result<(), String> {
    let mut command = Command::new("tetron-wm");
    command.arg("share");
    let mut stopped = false;
    follow(command, "tetron-wm", stop, slot, |out| {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            // A click on its SHARE sign: an end as good as one here.
            stopped |= line.contains("\"t\":\"status\"") && line.contains("\"stopped\"");
            event(Ok(line));
        }
    })
    .or_else(|error| if stopped { Ok(()) } else { Err(error) })
}

fn end_program(slot: &Mutex<Option<Child>>) {
    if let Some(mut child) = slot.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Run `command` and `read` its output to the end. An end nobody asked for is
/// an error, with the last line the program wrote about it.
fn follow(
    mut command: Command,
    name: &str,
    stop: &AtomicBool,
    slot: &Mutex<Option<Child>>,
    read: impl FnOnce(ChildStdout),
) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{name}: {e}"))?;
    let (Some(out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else { return Err(format!("{name}: no output")) };
    *slot.lock().unwrap() = Some(child);
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = err.read_to_end(&mut text);
        String::from_utf8_lossy(&text).lines().last().unwrap_or("").to_owned()
    });
    // (Stopped before it was there to be stopped: nothing to read.)
    if !stop.load(Ordering::SeqCst) {
        read(out);
    }
    end_program(slot);
    let error = errors.join().unwrap_or_default();
    match error.strip_prefix("tetron-wm: ").unwrap_or(&error) {
        _ if stop.load(Ordering::SeqCst) => Ok(()),
        "" => Err(format!("{name} ended")),
        error => Err(format!("{name}: {error}")),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn follows_a_program_and_says_why_it_ended() {
        let sh = |script: &str, stop: bool| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            let mut got = String::new();
            let end = follow(command, "it", &AtomicBool::new(stop), &Mutex::new(None), |mut out| {
                let _ = out.read_to_string(&mut got);
            });
            (got, end)
        };
        assert_eq!(sh("echo 1; echo one >&2; echo tetron-wm: two >&2", false), ("1\n".into(), Err("it: two".into())));
        assert_eq!(sh("echo 1", false).1, Err("it ended".into()));
        assert_eq!(sh("sleep 60", true), (String::new(), Ok(())), "stopped: not waited for");
    }
}
