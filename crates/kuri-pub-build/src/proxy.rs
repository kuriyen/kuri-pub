//! The agent's one way out (builder.md, "The agent's confinement"): an HTTP
//! `CONNECT` proxy on a Unix socket that lets through only the `host:port`
//! pairs it was given, the model's API, and refuses the rest. The
//! confinement has no network of its own; the socket is bound into it, and
//! the agent's HTTPS goes through it. Every request is recorded.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// The longest request head read before it is refused.
const MAX_HEAD: usize = 8 * 1024;

/// The most lines the record keeps, the newest; a builder runs for months,
/// and an agent can open connections as fast as it likes.
pub const MAX_RECORD: usize = 1000;

/// The most of one line kept.
const MAX_LINE: usize = 256;

/// The most connections served at once; past it a new one is closed and
/// recorded `BUSY`, so an agent cannot tie up the builder's threads.
pub const MAX_CONNECTIONS: usize = 32;

/// How long a connection to an allowed host may take to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// A running proxy. It serves until the process ends; dropping it removes
/// nothing, so a confinement still running keeps its way out.
#[derive(Debug, Clone)]
pub struct Proxy {
    path: PathBuf,
    record: Arc<Mutex<Vec<String>>>,
}

impl Proxy {
    /// Serves at `path`, a socket made there, letting through `allow`, each
    /// `host:port` as the client names it.
    pub fn start(path: &Path, allow: Vec<String>) -> io::Result<Proxy> {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        let record = Arc::new(Mutex::new(Vec::new()));
        let allow = Arc::new(allow);
        let rec = record.clone();
        let open = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                if open.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                    note(&rec, "BUSY".into());
                    drop(conn);
                    continue;
                }
                open.fetch_add(1, Ordering::SeqCst);
                let (allow, rec, open) = (allow.clone(), rec.clone(), open.clone());
                thread::spawn(move || {
                    let _ = serve(conn, &allow, &rec);
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(Proxy {
            path: path.to_owned(),
            record,
        })
    }

    /// Where it listens.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What it let through and refused, one line each, the newest
    /// [`MAX_RECORD`]: `ALLOW host:port`, `DENY <request line>`, `FAIL
    /// host:port`, or `BUSY`; each cut to 256 bytes.
    pub fn record(&self) -> Vec<String> {
        self.record.lock().unwrap().clone()
    }
}

/// Adds `line` to `record`, keeping it within its bounds.
fn note(record: &Mutex<Vec<String>>, mut line: String) {
    if line.len() > MAX_LINE {
        let mut at = MAX_LINE;
        while !line.is_char_boundary(at) {
            at -= 1;
        }
        line.truncate(at);
    }
    let mut record = record.lock().unwrap_or_else(|p| p.into_inner());
    if record.len() >= MAX_RECORD {
        let over = record.len() + 1 - MAX_RECORD;
        record.drain(..over);
    }
    record.push(line);
}

fn serve(mut conn: UnixStream, allow: &[String], record: &Mutex<Vec<String>>) -> io::Result<()> {
    conn.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    // Byte by byte, so nothing after the head is read here and lost.
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD || conn.read(&mut byte)? == 0 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    conn.set_read_timeout(None)?;
    let line =
        String::from_utf8_lossy(head.split(|&b| b == b'\r').next().unwrap_or(&[])).into_owned();
    let mut words = line.split(' ');
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    if method != "CONNECT" || !allow.iter().any(|a| a == target) {
        note(record, format!("DENY {line}"));
        conn.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")?;
        return Ok(());
    }
    let upstream = target
        .to_socket_addrs()?
        .find_map(|addr| TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).ok());
    let Some(upstream) = upstream else {
        note(record, format!("FAIL {target}"));
        conn.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")?;
        return Ok(());
    };
    note(record, format!("ALLOW {target}"));
    conn.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
    let (mut up_r, mut up_w) = (upstream.try_clone()?, upstream);
    let (mut down_r, mut down_w) = (conn.try_clone()?, conn);
    let back = thread::spawn(move || {
        let _ = io::copy(&mut up_r, &mut down_w);
        let _ = down_w.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut down_r, &mut up_w);
    let _ = up_w.shutdown(Shutdown::Write);
    let _ = back.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::TcpListener;

    /// Sends a request head; returns the status line, the connection, and
    /// the reader that has read the whole response head (it may hold more).
    fn ask(proxy: &Proxy, line: &str) -> (String, UnixStream, io::BufReader<UnixStream>) {
        let mut c = UnixStream::connect(proxy.path()).unwrap();
        c.write_all(format!("{line}\r\nHost: x\r\n\r\n").as_bytes())
            .unwrap();
        let mut reader = io::BufReader::new(c.try_clone().unwrap());
        let mut status = String::new();
        reader.read_line(&mut status).unwrap();
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                break;
            }
        }
        (status, c, reader)
    }

    #[test]
    fn only_what_is_allowed_gets_through() {
        let dir = tempfile::tempdir().unwrap();
        // An upstream that echoes one line back.
        let up = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = up.local_addr().unwrap().to_string();
        thread::spawn(move || {
            let (s, _) = up.accept().unwrap();
            let mut line = String::new();
            io::BufReader::new(s.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            (&s).write_all(line.as_bytes()).unwrap();
        });
        let proxy = Proxy::start(&dir.path().join("p.sock"), vec![at.clone()]).unwrap();

        let (status, ..) = ask(&proxy, "CONNECT example.com:443 HTTP/1.1");
        assert!(status.starts_with("HTTP/1.1 403"), "{status}");
        let (status, ..) = ask(&proxy, &format!("GET http://{at}/ HTTP/1.1"));
        assert!(status.starts_with("HTTP/1.1 403"), "{status}");

        let (status, mut c, mut reader) = ask(&proxy, &format!("CONNECT {at} HTTP/1.1"));
        assert!(status.starts_with("HTTP/1.1 200"), "{status}");
        c.write_all(b"ping\n").unwrap();
        let mut echoed = String::new();
        reader.read_line(&mut echoed).unwrap();
        assert_eq!(echoed, "ping\n");

        let record = proxy.record();
        assert_eq!(
            record,
            [
                "DENY CONNECT example.com:443 HTTP/1.1".to_owned(),
                format!("DENY GET http://{at}/ HTTP/1.1"),
                format!("ALLOW {at}"),
            ]
        );
    }

    #[test]
    fn a_head_too_long_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let proxy = Proxy::start(&dir.path().join("p.sock"), vec![]).unwrap();
        let mut c = UnixStream::connect(proxy.path()).unwrap();
        let _ = c.write_all(&vec![b'a'; MAX_HEAD + 1]);
        let mut got = Vec::new();
        let _ = c.read_to_end(&mut got);
        assert!(got.is_empty());
        assert!(proxy.record().is_empty());
    }

    #[test]
    fn past_the_most_connections_one_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let proxy = Proxy::start(&dir.path().join("p.sock"), vec![]).unwrap();
        // Each held open, its head never sent.
        let held: Vec<UnixStream> = (0..MAX_CONNECTIONS)
            .map(|_| UnixStream::connect(proxy.path()).unwrap())
            .collect();
        let mut more = UnixStream::connect(proxy.path()).unwrap();
        more.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut got = Vec::new();
        more.read_to_end(&mut got)
            .expect("closed, not left waiting");
        assert!(got.is_empty());
        assert_eq!(proxy.record(), ["BUSY"]);
        // One let go: room again.
        drop(held);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            // Refused, not closed, once the held ones are let go.
            let mut c = UnixStream::connect(proxy.path()).unwrap();
            let _ = c.write_all(b"CONNECT nowhere.invalid:443 HTTP/1.1\r\n\r\n");
            let mut got = String::new();
            let _ = c.read_to_string(&mut got);
            if got.contains("403") {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "still busy");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn the_record_keeps_the_newest_lines_cut_short() {
        let record = Mutex::new(Vec::new());
        for i in 0..MAX_RECORD + 5 {
            note(&record, format!("DENY {i} {}", "é".repeat(200)));
        }
        let record = record.into_inner().unwrap();
        assert_eq!(record.len(), MAX_RECORD);
        assert!(record[0].starts_with("DENY 5 "), "{}", record[0]);
        assert!(record.iter().all(|l| l.len() <= MAX_LINE));
    }
}
