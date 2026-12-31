//! The bridge against a Kavita of the test's own: an HTTP server on
//! loopback that answers the calls the bridge makes, as two users, and
//! notes every request it gets.
//!
//! `ana` may read series 3: chapter 7 (a PDF of two pages: one a JPEG, one
//! not), in no volume, and chapter 8 (a comic archive) in volume 1; `bo`
//! may read nothing.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kuri_link::{AppError, Caller, Duplex, NodeKey, Origin, Person, Service, Value};
use kuri_pub::Code;
use kuri_pub::access::{self, MethodKind};
use kuri_pub::library::{
    self, ChapterArgs, Collection, ContinueArgs, Format, Found, ListItem, PageArgs, Paging,
    ReadingList, ReadingListArgs, SearchArgs, SeriesArgs, SeriesPage, SetProgressArgs, VolumesArgs,
    WantArgs, WantedArgs,
};
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::Persons;
use kuri_pub_library::disk::Disk;
use kuri_pub_library::kavita::{ApiKey, Kavita};
use kuri_pub_library::pdf::Image;
use kuri_pub_library::service::Bridge;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const ANA_KEY: &str = "ANA-SECRET-KEY-1234";
const BO_KEY: &str = "BO-SECRET-KEY-5678";
const DI_KEY: &str = "DI-SECRET-KEY-9012";
/// A reader of the same library as ana, whose age rating hides the series
/// there: Kavita refuses her the series, its volumes and its chapters, and
/// her search does not find it, as Kavita 0.9.1.4 was seen to do.
const EL_KEY: &str = "EL-SECRET-KEY-3456";
const PDF_CHAPTER: i64 = 7;
const ARCHIVE_CHAPTER: i64 = 8;
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";

/// What the test's Kavita does.
#[derive(Default)]
struct Fake {
    /// Every request: `user method path`, the user being who its key or
    /// token is, or `-`.
    seen: Vec<String>,
    /// The body of each progress written.
    progress: Vec<serde_json::Value>,
    /// The PDF it serves for chapter 7.
    pdf: Vec<u8>,
    /// Whether it breaks off a PDF halfway.
    break_pdf: bool,
    /// Tokens it gave before this many restarts are no longer taken.
    restarts: u32,
    /// The PDF it serves for chapter 7 once its database is rebuilt, which
    /// makes chapter 7 another book.
    rebuilt: Option<Vec<u8>>,
    /// Whether it sends a request for a PDF elsewhere.
    redirect: bool,
    /// Whether it sends half a PDF, then takes its time over the rest.
    slow: bool,
    /// The series on each user's want-to-read list.
    wanted: std::collections::BTreeSet<(&'static str, i64)>,
    /// What it answers for series 3 in place of the series, as some other
    /// version of Kavita might to a user who may not see it.
    series_3: Option<(&'static str, Vec<u8>)>,
    /// The filter of each list of series asked for.
    filters: Vec<serde_json::Value>,
    /// Whether it answers a range of a PDF with just that range, as the
    /// real one does; otherwise it sends the whole file.
    ranges: bool,
    /// The bytes it sent in answer to ranges.
    served: u64,
    /// The Content-Range of each range it is answering, by the Range asked
    /// for: ranges are asked for several at once.
    content_range: BTreeMap<String, String>,
    /// After this many ranges, it sends half of each and takes its time.
    slow_after: Option<usize>,
    /// How many ranges it answered.
    ranges_answered: usize,
    /// Where it says chapter 7's file is, and its size if not the PDF's
    /// (`u64::MAX`: none given).
    file_path: String,
    file_bytes: Option<u64>,
    /// The format it says chapter 7's file is, if not a PDF's.
    file_format: Option<i32>,
    /// Whether it says no to anyone asking where chapter 7's file is.
    path_refused: bool,
    /// Whether it answers for a chapter and its volume to anyone, as a
    /// Kavita might that checks the person only on the series.
    lookups_open: bool,
}

type Shared = Arc<Mutex<Fake>>;

/// A Kavita on loopback; its address.
async fn kavita(fake: Shared) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let fake = fake.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut read = BufReader::new(read);
                let mut line = String::new();
                if read.read_line(&mut line).await.is_err() {
                    return;
                }
                let mut headers = BTreeMap::new();
                loop {
                    let mut h = String::new();
                    if read.read_line(&mut h).await.unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = h.trim_end().split_once(": ") {
                        headers.insert(k.to_ascii_lowercase(), v.to_owned());
                    }
                }
                let length: usize = headers
                    .get("content-length")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0; length];
                let _ = read.read_exact(&mut body).await;
                let mut words = line.split_whitespace();
                let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                let slow = target.starts_with("/api/Reader/pdf") && fake.lock().unwrap().slow;
                let (status, kind, bytes, cut) = answer(
                    &fake,
                    method,
                    target,
                    headers.get("authorization"),
                    headers.get("range"),
                    &body,
                );
                let (slow, location) = if status.starts_with("206") {
                    let mut f = fake.lock().unwrap();
                    f.ranges_answered += 1;
                    let late = f.slow_after.is_some_and(|n| f.ranges_answered > n);
                    let asked = headers.get("range").cloned().unwrap_or_default();
                    let range = f.content_range.get(&asked).cloned().unwrap_or_default();
                    (slow || late, format!("Content-Range: {range}\r\n"))
                } else if status.starts_with("302") {
                    (slow, "Location: /api/elsewhere\r\n".to_owned())
                } else {
                    (slow, String::new())
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                     Pagination: {{\"currentPage\":1,\"itemsPerPage\":50,\"totalItems\":1,\"totalPages\":1}}\r\n\
                     {}Connection: close\r\n\r\n",
                    bytes.len(),
                    location
                );
                let _ = write.write_all(head.as_bytes()).await;
                let end = if cut { bytes.len() / 2 } else { bytes.len() };
                if slow {
                    // Half the file, then a long pause: a download under way.
                    let _ = write.write_all(&bytes[..end / 2]).await;
                    let _ = write.flush().await;
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    let _ = write.write_all(&bytes[end / 2..end]).await;
                } else {
                    let _ = write.write_all(&bytes[..end]).await;
                }
                let _ = write.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

fn query(target: &str) -> BTreeMap<String, String> {
    target
        .split_once('?')
        .map(|(_, q)| q)
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// Kavita's answer: status, content type, body, and whether to cut it off.
fn answer(
    fake: &Shared,
    method: &str,
    target: &str,
    auth: Option<&String>,
    range: Option<&String>,
    body: &[u8],
) -> (&'static str, &'static str, Vec<u8>, bool) {
    let path = target.split('?').next().unwrap_or("");
    let q = query(target);
    let by_key = |k: Option<&String>| match k.map(String::as_str) {
        Some(ANA_KEY) => "ana",
        Some(BO_KEY) => "bo",
        Some(DI_KEY) => "di",
        Some(EL_KEY) => "el",
        _ => "-",
    };
    let mut fake = fake.lock().unwrap();
    let restarts = fake.restarts;
    let token = |who: &str| format!("token-{who}-{restarts}");
    let user = match auth.map(|a| a.trim_start_matches("Bearer ")) {
        Some(t) if t == token("ana") => "ana",
        Some(t) if t == token("bo") => "bo",
        Some(t) if t == token("di") => "di",
        Some(t) if t == token("el") => "el",
        Some(_) => "-",
        None => by_key(q.get("apiKey")),
    };
    // A range is noted as one, so that a whole file's fetches are counted
    // apart.
    let ranged = if range.is_some() { " range" } else { "" };
    fake.seen.push(format!("{user} {method} {path}{ranged}"));
    let json = |v: serde_json::Value| {
        (
            "200 OK",
            "application/json",
            v.to_string().into_bytes(),
            false,
        )
    };
    let missing = ("404 Not Found", "application/json", b"{}".to_vec(), false);
    let chapter: i64 = q.get("chapterId").and_then(|c| c.parse().ok()).unwrap_or(0);
    let ana_may = user == "ana" && (chapter == PDF_CHAPTER || chapter == ARCHIVE_CHAPTER);
    let looks_up =
        ana_may || (fake.lookups_open && (chapter == PDF_CHAPTER || chapter == ARCHIVE_CHAPTER));
    match (method, path) {
        ("POST", "/api/Plugin/authenticate") => match by_key(q.get("apiKey")) {
            "-" => ("401 Unauthorized", "text/plain", b"no".to_vec(), false),
            who => json(serde_json::json!({ "token": token(who) })),
        },
        (_, _) if user == "-" => ("401 Unauthorized", "text/plain", b"no".to_vec(), false),
        ("GET", "/api/Server/server-info-slim") => {
            json(serde_json::json!({ "kavitaVersion": "0.9.1.4", "installId": "x" }))
        }
        // Made by hand, each of them.
        ("GET", "/api/Account") => json(serde_json::json!({
            "username": user, "email": format!("{user}@example.org"),
        })),
        ("GET", "/api/Library/libraries") => {
            json(serde_json::json!([{ "id": 1, "name": "Scans", "type": 2 }]))
        }
        ("POST", "/api/Series/all-v2") => {
            let filter: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            // A name asked for is matched as Kavita does, on any part of it,
            // and only in what the user may read: here, ana alone.
            let name = filter["statements"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["field"] == 1 && s["comparison"] == 7)
                .map(|s| s["value"].as_str().unwrap_or_default().to_owned());
            fake.filters.push(filter);
            match name {
                Some(n) if user != "ana" || !"樣書".contains(n.as_str()) => {
                    json(serde_json::json!([]))
                }
                _ => json(serde_json::json!([{
                    "id": 3, "name": "樣書", "libraryId": 1, "pages": 2, "format": 4,
                    "folderPath": "/media/scans/樣書"
                }])),
            }
        }
        ("GET", "/api/Series/3") if fake.series_3.is_some() => {
            let (status, body) = fake.series_3.clone().unwrap();
            (status, "application/json", body, false)
        }
        ("GET", "/api/Series/3") if user == "ana" || user == "di" => {
            json(serde_json::json!({ "id": 3, "libraryId": 1, "name": "樣書", "format": 4 }))
        }
        // Kavita's search looks only in libraries marked to be searched;
        // the bridge never asks it.
        ("GET", "/api/Search/search") => (
            "400 Bad Request",
            "text/plain",
            b"no library to search".to_vec(),
            false,
        ),
        ("POST", "/api/want-to-read/add-series" | "/api/want-to-read/remove-series") => {
            let ids: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            for id in ids["seriesIds"].as_array().into_iter().flatten() {
                let id = id.as_i64().unwrap_or(0);
                if user == "bo" {
                    // Kavita takes it without a word, as the real one does.
                } else if path.ends_with("add-series") {
                    fake.wanted.insert((user, id));
                } else {
                    fake.wanted.remove(&(user, id));
                }
            }
            ("200 OK", "application/json", Vec::new(), false)
        }
        ("GET", "/api/want-to-read") => {
            let id: i64 = q.get("seriesId").and_then(|v| v.parse().ok()).unwrap_or(0);
            json(serde_json::json!(fake.wanted.contains(&(user, id))))
        }
        ("POST", "/api/want-to-read/v2") => {
            let wanted: Vec<_> = if user != "bo" {
                fake.wanted
                    .iter()
                    .filter(|(who, _)| *who == user)
                    .map(|(_, id)| {
                        serde_json::json!({ "id": id, "name": "樣書", "libraryId": 1,
                        "pages": 2, "format": 4 })
                    })
                    .collect()
            } else {
                Vec::new()
            };
            json(serde_json::Value::Array(wanted))
        }
        ("GET", "/api/Collection") => json(if user == "ana" {
            serde_json::json!([{ "id": 1, "title": "四庫", "itemCount": 2, "owner": "admin" }])
        } else {
            serde_json::json!([])
        }),
        ("POST", "/api/ReadingList/lists") => json(if user == "ana" {
            serde_json::json!([{ "id": 1, "title": "先讀", "itemCount": 2 }])
        } else {
            serde_json::json!([])
        }),
        ("GET", "/api/ReadingList/items")
            if user == "ana" && q.get("readingListId").is_some_and(|l| l == "1") =>
        {
            // Out of order, as nothing promises they come in it.
            json(serde_json::json!([
                { "order": 1, "chapterId": ARCHIVE_CHAPTER, "seriesId": 4, "seriesName": "Sample",
                  "title": null, "pagesTotal": 1, "seriesFormat": 1 },
                { "order": 0, "chapterId": PDF_CHAPTER, "seriesId": 3, "seriesName": "樣書",
                  "title": "樣書 第一冊", "pagesTotal": 2, "seriesFormat": 4 }
            ]))
        }
        // Kavita's Reader/chapter-info copies a PDF whole into its cache
        // before it answers: the bridge never asks it.
        ("GET", "/api/Reader/chapter-info") => (
            "500 Internal Server Error",
            "text/plain",
            b"asked".to_vec(),
            false,
        ),
        ("GET", "/api/Series/chapter")
            if looks_up && chapter == PDF_CHAPTER && !fake.path_refused =>
        {
            // u64::MAX stands for none given.
            let bytes = match fake.file_bytes.unwrap_or(fake.pdf.len() as u64) {
                u64::MAX => serde_json::Value::Null,
                n => n.into(),
            };
            // Once the database is rebuilt, chapter 7 is another book: only
            // its file is another, the rest may well be the same.
            let path = if fake.rebuilt.is_some() {
                "/media/Scans/另一本.pdf".to_owned()
            } else {
                fake.file_path.clone()
            };
            json(serde_json::json!({
                "id": PDF_CHAPTER, "pages": 2, "volumeId": 5, "range": null,
                "files": [{ "id": 1, "filePath": path, "bytes": bytes,
                            "format": fake.file_format.unwrap_or(4), "extension": ".pdf" }]
            }))
        }
        ("GET", "/api/Series/chapter") if looks_up && chapter == ARCHIVE_CHAPTER => {
            json(serde_json::json!({
                "id": ARCHIVE_CHAPTER, "pages": 1, "volumeId": 6, "range": "",
                "files": [{ "id": 2, "filePath": "/media/Scans/Sample.cbz", "bytes": 100,
                            "format": 1, "extension": ".cbz" }]
            }))
        }
        ("GET", "/api/Series/volume") if user == "ana" || user == "di" || fake.lookups_open => {
            match q.get("volumeId").map(String::as_str) {
                Some("5") => json(serde_json::json!({ "id": 5, "seriesId": 3, "name": "-100000" })),
                Some("6") => json(serde_json::json!({ "id": 6, "seriesId": 4, "name": "1" })),
                _ => missing,
            }
        }
        ("GET", "/api/Series/4") if user == "ana" => {
            json(serde_json::json!({ "id": 4, "libraryId": 1, "name": "Sample", "format": 1 }))
        }
        ("GET", "/api/Reader/pdf") if fake.redirect => {
            ("302 Found", "text/plain", Vec::new(), false)
        }
        ("GET", "/api/Reader/pdf") if ana_may && chapter == PDF_CHAPTER => {
            let cut = fake.break_pdf;
            let pdf = fake.rebuilt.clone().unwrap_or_else(|| fake.pdf.clone());
            match range
                .filter(|_| fake.ranges)
                .and_then(|r| Some((r, span(r, pdf.len())?)))
            {
                Some((r, (first, last))) => {
                    fake.served += (last + 1 - first) as u64;
                    let value = format!("bytes {first}-{last}/{}", pdf.len());
                    fake.content_range.insert(r.clone(), value);
                    let part = pdf[first..=last].to_vec();
                    ("206 Partial Content", "application/pdf", part, false)
                }
                None => ("200 OK", "application/pdf", pdf, cut),
            }
        }
        ("GET", "/api/Reader/image") if ana_may && chapter == ARCHIVE_CHAPTER => {
            ("200 OK", "image/gif", GIF.to_vec(), false)
        }
        // Kavita's shapes, with the nulls it sends for empty properties.
        ("GET", "/api/Series/volumes")
            if user == "ana" && q.get("seriesId").is_some_and(|s| s == "3") =>
        {
            json(serde_json::json!([
                { "id": 9, "name": "100000", "minNumber": 100000.0, "chapters": [
                    { "id": PDF_CHAPTER, "title": null, "range": "樣書 第一冊",
                      "number": "-100000", "pages": 2, "files": [{ "format": 4 }] }
                ]},
                { "id": 5, "name": "1", "minNumber": 1.0, "chapters": [
                    { "id": ARCHIVE_CHAPTER, "title": "", "range": "", "number": "1",
                      "pages": 1, "files": null }
                ]}
            ]))
        }
        ("GET", "/api/Reader/continue-point")
            if user == "ana" && q.get("seriesId").is_some_and(|s| s == "3") =>
        {
            json(
                serde_json::json!({ "id": ARCHIVE_CHAPTER, "title": null, "range": null,
                "number": "1", "pages": 1, "files": [{ "format": 1 }] }),
            )
        }
        ("GET", "/api/Reader/get-progress") if ana_may => {
            json(serde_json::json!({ "chapterId": chapter, "pageNum": 1 }))
        }
        ("POST", "/api/Reader/progress") if user == "ana" => {
            fake.progress
                .push(serde_json::from_slice(body).unwrap_or_default());
            ("200 OK", "application/json", Vec::new(), false)
        }
        _ => missing,
    }
}

/// The bytes a `Range` header asks for, first and last, in a file of `len`.
fn span(range: &str, len: usize) -> Option<(usize, usize)> {
    let spec = range.strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    if a.is_empty() {
        let n: usize = b.parse().ok()?;
        return Some((len.saturating_sub(n), len - 1));
    }
    let first: usize = a.parse().ok()?;
    let last: usize = if b.is_empty() {
        len - 1
    } else {
        b.parse().ok()?
    };
    (first <= last && last < len).then_some((first, last))
}

/// A small JPEG, as a scan's page would hold one.
fn jpeg() -> Vec<u8> {
    jpeg_of(0)
}

/// A small JPEG, a different one for each `seed`.
fn jpeg_of(seed: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let pixels: Vec<u8> = (0..16 * 16 * 3)
        .map(|i| ((i + seed * 97) % 251) as u8)
        .collect();
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(&pixels, 16, 16, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

/// A PDF of two pages: the first is `jpeg` and nothing else, the second an
/// uncompressed image plus a line, which must be drawn.
fn pdf(jpeg: &[u8]) -> Vec<u8> {
    pdf_with(jpeg, 0)
}

/// [`pdf`], with a stream of `filler` bytes after its pages: a big scan.
fn pdf_with(jpeg: &[u8], filler: usize) -> Vec<u8> {
    let mut flat = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    flat.write_all(&[200u8; 8 * 8 * 3]).unwrap();
    let flat = flat.finish().unwrap();
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let stream = |dict: String, data: &[u8]| {
        let mut o = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        o.extend_from_slice(data);
        o.extend_from_slice(b"\nendstream");
        o
    };
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>".to_vec());
    objects.push(
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] \
          /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"
            .to_vec(),
    );
    objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Filter /DCTDecode"
            .into(),
        jpeg,
    ));
    objects.push(stream(String::new(), b"q 16 0 0 16 0 0 cm /Im0 Do Q"));
    objects.push(
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] \
          /Resources << /XObject << /Im1 7 0 R >> >> /Contents 8 0 R >>"
            .to_vec(),
    );
    objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Filter /FlateDecode"
            .into(),
        &flat,
    ));
    objects.push(stream(
        String::new(),
        b"q 16 0 0 16 0 0 cm /Im1 Do Q 0 0 m 16 16 l S",
    ));
    if filler > 0 {
        objects.push(stream(String::new(), &vec![7u8; filler]));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (n, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", n + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn persons() -> Persons {
    [
        (Person::new("ana").unwrap(), ApiKey::new(ANA_KEY)),
        (Person::new("bo").unwrap(), ApiKey::new(BO_KEY)),
        (Person::new("di").unwrap(), ApiKey::new(DI_KEY)),
        (Person::new("el").unwrap(), ApiKey::new(EL_KEY)),
    ]
    .into()
}

/// A caller the gateway says is `person`'s, an adult's, or no one's. Kavita
/// alone says here what each may read.
fn caller(person: Option<&str>) -> Caller {
    Caller {
        origin: Origin::Peer(NodeKey::generate().public()),
        claims: match person {
            Some(name) => Value::Map(vec![
                (Value::Text("person".into()), Value::Text(name.into())),
                (Value::Text("household".into()), Value::Bool(true)),
                (Value::Text("minor".into()), Value::Bool(false)),
            ]),
            None => Value::Null,
        },
    }
}

struct Setup {
    bridge: Bridge,
    fake: Shared,
    jpeg: Vec<u8>,
    _dir: tempfile::TempDir,
}

async fn setup() -> Setup {
    let jpeg = jpeg();
    let fake = Arc::new(Mutex::new(Fake {
        pdf: pdf(&jpeg),
        ..Fake::default()
    }));
    let at = kavita(fake.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(&dir.path().join("cache"), 1 << 30).unwrap();
    let bridge = Bridge::new(Kavita::new(&at).unwrap(), persons(), cache, 64);
    Setup {
        bridge,
        fake,
        jpeg,
        _dir: dir,
    }
}

fn seen(fake: &Shared) -> Vec<String> {
    fake.lock().unwrap().seen.clone()
}

#[tokio::test]
async fn a_device_that_is_no_ones_or_whose_person_is_unknown_is_refused() {
    let s = setup().await;
    for who in [None, Some("cy")] {
        let e = s.bridge.libraries(&caller(who)).await.unwrap_err();
        assert_eq!(e.code, Code::NoPerson, "{who:?}: {e}");
    }
    assert!(seen(&s.fake).is_empty(), "Kavita is not asked for no one");
    let found = s.bridge.libraries(&caller(Some("ana"))).await.unwrap();
    assert_eq!(found[0].name, "Scans");
}

#[tokio::test]
async fn a_jpeg_page_is_the_stored_jpeg_and_another_is_drawn() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    let page = |page| PageArgs {
        chapter: PDF_CHAPTER,
        page,
    };
    let first = s.bridge.page(&ana, page(0)).await.unwrap();
    assert_eq!(
        first,
        Image::Jpeg(s.jpeg.clone()),
        "as stored, byte for byte"
    );
    let second = s.bridge.page(&ana, page(1)).await.unwrap();
    assert!(matches!(second, Image::Png(_)), "drawn");
    let e = s.bridge.page(&ana, page(2)).await.unwrap_err();
    assert_eq!(e.code, Code::BadRange, "{e}");
    let pdfs = seen(&s.fake)
        .iter()
        .filter(|r| r.ends_with("/api/Reader/pdf"))
        .count();
    assert_eq!(pdfs, 1, "the PDF is fetched once");
    let archived = s
        .bridge
        .page(
            &ana,
            PageArgs {
                chapter: ARCHIVE_CHAPTER,
                page: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(archived, Image::Archived(GIF.to_vec()), "Kavita's, as is");
}

/// The cache is shared, so it never decides who may read: Kavita is asked
/// as the person first, every time.
#[tokio::test]
async fn a_page_in_the_cache_is_refused_to_whom_kavita_does_not_show_it() {
    let s = setup().await;
    let page = PageArgs {
        chapter: PDF_CHAPTER,
        page: 0,
    };
    s.bridge
        .page(&caller(Some("ana")), page.clone())
        .await
        .unwrap();
    s.bridge
        .page(&caller(Some("ana")), page.clone())
        .await
        .unwrap();
    let e = s
        .bridge
        .page(&caller(Some("bo")), page.clone())
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    let asked: Vec<String> = seen(&s.fake)
        .into_iter()
        .filter(|r| r.ends_with("/api/Series/chapter"))
        .collect();
    assert_eq!(
        asked,
        [
            "ana GET /api/Series/chapter",
            "ana GET /api/Series/chapter",
            "bo GET /api/Series/chapter"
        ],
        "asked each time, as each person, the cached page included"
    );
}

/// Whether the person may read a chapter is the series' to say: a chapter
/// and its volume that any user is told of still give no page, cached, on
/// disk or not yet read, and take no progress, unless Kavita shows that very
/// series to the person.
#[tokio::test]
async fn a_chapter_is_read_only_if_kavita_shows_its_series() {
    let (s, _mount) = on_disk(pdf(&jpeg())).await;
    s.fake.lock().unwrap().lookups_open = true;
    let ana = caller(Some("ana"));
    let page = |page| PageArgs {
        chapter: PDF_CHAPTER,
        page,
    };
    // Page 0 is kept in the cache; page 1 is on disk, not yet drawn.
    s.bridge.page(&ana, page(0)).await.unwrap();
    let bo = caller(Some("bo"));
    for p in [0, 1] {
        let e = s.bridge.page(&bo, page(p)).await.unwrap_err();
        assert_eq!(e.code, Code::NotFound, "page {p}: {e}");
    }
    let e = s
        .bridge
        .set_progress(
            &bo,
            SetProgressArgs {
                chapter: PDF_CHAPTER,
                page: 0,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(
        seen(&s.fake).contains(&"bo GET /api/Series/3".to_owned()),
        "the series asked as bo"
    );
    assert!(
        s.fake.lock().unwrap().progress.is_empty(),
        "no progress written"
    );
    // Nor for ana, when what Kavita answers for the series is not it.
    for body in [&b"null"[..], b"", br#"{ "id": 4 }"#, b"[3]", b"{}"] {
        s.fake.lock().unwrap().series_3 = Some(("200 OK", body.to_vec()));
        for p in [0, 1] {
            let e = s.bridge.page(&ana, page(p)).await.unwrap_err();
            let shown = String::from_utf8_lossy(body);
            assert_eq!(e.code, Code::NotFound, "{shown:?}, page {p}: {e}");
        }
    }
}

/// A series hidden from a reader by its age rating, not by its library,
/// is hidden from her everywhere: no page, cached or on disk, no progress,
/// no want, not found by a search. And so it stays where Kavita would tell
/// her of its chapter and volume, as the series alone decides.
#[tokio::test]
async fn a_series_hidden_by_age_rating_gives_its_reader_nothing() {
    let (s, _mount) = on_disk(pdf(&jpeg())).await;
    let page = |page| PageArgs {
        chapter: PDF_CHAPTER,
        page,
    };
    // Page 0 is kept in the cache; page 1 is on disk, not yet drawn.
    s.bridge.page(&caller(Some("ana")), page(0)).await.unwrap();
    let el = caller(Some("el"));
    for open in [false, true] {
        s.fake.lock().unwrap().lookups_open = open;
        for p in [0, 1] {
            let e = s.bridge.page(&el, page(p)).await.unwrap_err();
            assert_eq!(e.code, Code::NotFound, "lookups open {open}, page {p}: {e}");
        }
        let e = s
            .bridge
            .set_progress(
                &el,
                SetProgressArgs {
                    chapter: PDF_CHAPTER,
                    page: 0,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::NotFound, "lookups open {open}: {e}");
    }
    assert!(
        s.fake.lock().unwrap().progress.is_empty(),
        "no progress written"
    );
    let e = s
        .bridge
        .want(
            &el,
            WantArgs {
                series: 3,
                want: true,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    let found = s
        .bridge
        .search(
            &el,
            SearchArgs {
                query: "樣書".into(),
            },
        )
        .await
        .unwrap();
    assert!(found.is_empty(), "not found by her search");
}

#[tokio::test]
async fn no_error_shows_a_key_whatever_breaks() {
    // Kavita hangs up at once: the first call already carries a key in its
    // address.
    let hangs_up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", hangs_up.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((stream, _)) = hangs_up.accept().await {
            drop(stream);
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), 1 << 20).unwrap();
    let gone = Bridge::new(Kavita::new(&at).unwrap(), persons(), cache, 64);
    let page = PageArgs {
        chapter: PDF_CHAPTER,
        page: 0,
    };
    let e = gone
        .page(&caller(Some("ana")), page.clone())
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert!(!e.to_string().contains(ANA_KEY), "{e}");

    // A PDF broken off halfway, fetched with the key in its address.
    let s = setup().await;
    s.fake.lock().unwrap().break_pdf = true;
    let e = s.bridge.page(&caller(Some("ana")), page).await.unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert!(!e.to_string().contains(ANA_KEY), "{e}");
    assert!(!e.to_string().contains("token-ana"), "{e}");
    let left = std::fs::read_dir(s._dir.path().join("cache"))
        .unwrap()
        .count();
    assert_eq!(left, 0, "the broken file is not kept");
}

#[tokio::test]
async fn progress_is_read_and_written_as_the_person_in_kavitas_terms() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    let here = s
        .bridge
        .progress(
            &ana,
            ChapterArgs {
                chapter: PDF_CHAPTER,
            },
        )
        .await
        .unwrap();
    assert_eq!(here.page, 1);
    s.bridge
        .set_progress(
            &ana,
            SetProgressArgs {
                chapter: PDF_CHAPTER,
                page: 1,
            },
        )
        .await
        .unwrap();
    let written = s.fake.lock().unwrap().progress.clone();
    assert_eq!(
        written,
        [serde_json::json!({
            "volumeId": 5, "chapterId": PDF_CHAPTER, "pageNum": 1,
            "seriesId": 3, "libraryId": 1
        })]
    );
    let e = s
        .bridge
        .set_progress(
            &caller(Some("bo")),
            SetProgressArgs {
                chapter: PDF_CHAPTER,
                page: 0,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    s.bridge
        .set_progress(
            &ana,
            SetProgressArgs {
                chapter: PDF_CHAPTER,
                page: 2,
            },
        )
        .await
        .expect("one past the last page is read through");
    let written = s.fake.lock().unwrap().progress.clone();
    assert_eq!(written[1]["pageNum"], 2);
    let e = s
        .bridge
        .set_progress(
            &ana,
            SetProgressArgs {
                chapter: PDF_CHAPTER,
                page: 3,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::BadRange, "{e}");
}

#[tokio::test]
async fn series_say_their_format_and_whether_more_follow() {
    let s = setup().await;
    let page = s
        .bridge
        .series(&caller(Some("ana")), SeriesArgs::default())
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].format, Format::Pdf);
    assert!(!page.more);
}

#[tokio::test]
async fn volumes_hide_kavitas_placeholder_and_read_its_nulls() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    let volumes = s
        .bridge
        .volumes(&ana, VolumesArgs { series: 3 })
        .await
        .unwrap();
    let shown: Vec<_> = volumes
        .iter()
        .map(|v| {
            let c = &v.chapters[0];
            (v.name.as_str(), c.id, c.title.as_str(), c.pages, c.format)
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("", PDF_CHAPTER, "樣書 第一冊", 2, Format::Pdf),
            ("1", ARCHIVE_CHAPTER, "1", 1, Format::Other),
        ],
        "no volume name for chapters in none; a title from the range or number"
    );
    let next = s
        .bridge
        .continue_at(&ana, ContinueArgs { series: 3 })
        .await
        .unwrap();
    assert_eq!(
        (next.id, next.title.as_str(), next.format),
        (ARCHIVE_CHAPTER, "1", Format::Images)
    );
    let e = s
        .bridge
        .volumes(&caller(Some("bo")), VolumesArgs { series: 3 })
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
}

#[tokio::test]
async fn a_token_kavita_no_longer_takes_is_replaced_once() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    s.bridge.libraries(&ana).await.unwrap();
    s.fake.lock().unwrap().restarts += 1;
    s.bridge.libraries(&ana).await.unwrap();
    let asked: Vec<String> = seen(&s.fake);
    assert_eq!(
        asked,
        [
            "ana POST /api/Plugin/authenticate",
            "ana GET /api/Account",
            "ana GET /api/Library/libraries",
            "- GET /api/Library/libraries",
            "ana POST /api/Plugin/authenticate",
            "ana GET /api/Library/libraries",
        ]
    );
}

/// A field the library does not know is refused by every method a reader
/// calls, those that take no arguments as well.
#[tokio::test]
async fn a_field_the_library_does_not_know_is_refused() {
    let s = setup().await;
    let bridge = Arc::new(s.bridge);
    let ana = caller(Some("ana"));
    let readers = [MethodKind::Read, MethodKind::Member];
    for method in access::LIBRARY.iter().filter(|m| readers.contains(&m.kind)) {
        let method = method.name;
        let more = Value::Map(vec![("unread".into(), true.into())]);
        let (bridge, ana) = (bridge.clone(), ana.clone());
        let refused = if library::OPENS.contains(&method) {
            bridge.accept_open(ana, method.into(), more).await.err()
        } else {
            bridge.call(ana, method.into(), more).await.err()
        };
        let e = refused.unwrap_or_else(|| panic!("{method} took it"));
        assert!(matches!(e, AppError::BadArgs(_)), "{method}: {e}");
        assert!(e.to_string().contains("unread"), "{method}: {e}");
    }
}

/// What the front sees: the app's calls by name, and a page on a stream.
#[tokio::test]
async fn the_app_answers_by_name_and_refuses_a_page_before_the_stream() {
    let s = setup().await;
    let bridge = Arc::new(s.bridge);
    let ana = caller(Some("ana"));
    let found = bridge
        .clone()
        .call(ana.clone(), library::SERIES.into(), Value::Null)
        .await
        .unwrap();
    let found: SeriesPage = kuri_link::from_value(found).unwrap();
    assert_eq!(found.items[0].id, 3, "series with no arguments");
    let e = bridge
        .clone()
        .call(ana.clone(), "shelves".into(), Value::Null)
        .await
        .unwrap_err();
    assert!(matches!(e, AppError::NoSuchMethod(_)), "{e}");

    let page = kuri_link::to_value(&PageArgs {
        chapter: PDF_CHAPTER,
        page: 0,
    })
    .unwrap();
    let refused = bridge
        .clone()
        .accept_open(caller(Some("bo")), library::PAGE.into(), page.clone())
        .await;
    match refused {
        Err(AppError::Failed(detail)) => assert!(detail.starts_with("not_found"), "{detail}"),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("a stream opened for bo"),
    }
    let run = bridge
        .clone()
        .accept_open(ana, library::PAGE.into(), page)
        .await
        .unwrap();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (ours_recv, ours_send) = tokio::io::split(ours);
    let (mut theirs_recv, theirs_send) = tokio::io::split(theirs);
    run(Duplex {
        send: Box::new(ours_send),
        recv: Box::new(ours_recv),
    })
    .await;
    drop(theirs_send);
    let mut got = Vec::new();
    theirs_recv.read_to_end(&mut got).await.unwrap();
    assert_eq!(got, s.jpeg, "the page, then the end of the stream");
}

/// A chapter's id names another book once Kavita's database is rebuilt: what
/// the cache holds for the old one is not answered for the new one.
#[tokio::test]
async fn the_same_chapter_id_in_a_rebuilt_kavita_is_not_answered_from_the_cache() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    let page = PageArgs {
        chapter: PDF_CHAPTER,
        page: 0,
    };
    let old = s.bridge.page(&ana, page.clone()).await.unwrap();
    assert_eq!(old, Image::Jpeg(s.jpeg.clone()));
    let other = jpeg_of(1);
    s.fake.lock().unwrap().rebuilt = Some(pdf(&other));
    let new = s.bridge.page(&ana, page).await.unwrap();
    assert_eq!(new, Image::Jpeg(other), "the new book's page");
    let pdfs = seen(&s.fake)
        .iter()
        .filter(|r| r.ends_with("/api/Reader/pdf"))
        .count();
    assert_eq!(pdfs, 2, "the new book is fetched");
}

#[tokio::test]
async fn kavitas_version_is_asked() {
    let s = setup().await;
    let version = s.bridge.check_version().await.unwrap();
    assert_eq!(version.as_deref(), Some("0.9.1.4"));
}

#[tokio::test]
async fn a_chapter_asked_for_twice_at_once_is_fetched_once_and_leaves_no_lock() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    let page = |page| PageArgs {
        chapter: PDF_CHAPTER,
        page,
    };
    let (a, b) = tokio::join!(s.bridge.page(&ana, page(0)), s.bridge.page(&ana, page(1)));
    assert!(matches!(a, Ok(Image::Jpeg(_))) && matches!(b, Ok(Image::Png(_))));
    let pdfs = seen(&s.fake)
        .iter()
        .filter(|r| r.ends_with("/api/Reader/pdf"))
        .count();
    assert_eq!(pdfs, 1);
    assert_eq!(s.bridge.fetch_locks(), 0, "no lock left behind");
}

/// A request for a file carries a person's key: Kavita, or anything in
/// between, cannot send it on.
#[tokio::test]
async fn a_redirect_from_kavita_is_not_followed() {
    let s = setup().await;
    s.fake.lock().unwrap().redirect = true;
    let e = s
        .bridge
        .page(
            &caller(Some("ana")),
            PageArgs {
                chapter: PDF_CHAPTER,
                page: 0,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert!(
        !seen(&s.fake).iter().any(|r| r.contains("elsewhere")),
        "{:?}",
        seen(&s.fake)
    );
}

/// A request given up while its book is fetched, as when a device goes
/// away, leaves no lock behind either.
#[tokio::test]
async fn a_request_given_up_mid_fetch_leaves_no_lock() {
    let s = setup().await;
    s.fake.lock().unwrap().slow = true;
    let ana = caller(Some("ana"));
    let page = PageArgs {
        chapter: PDF_CHAPTER,
        page: 0,
    };
    let cache = s._dir.path().join("cache");
    let files = || -> Vec<String> {
        std::fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };
    let mut fetch = Box::pin(s.bridge.page(&ana, page));
    // Run the request until its half file is on disk, then give it up.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        tokio::select! {
            done = &mut fetch => panic!("finished while the PDF was half sent: {done:?}"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(10)) => {}
        }
        if files().iter().any(|f| f.ends_with(".part")) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "no download began");
    }
    drop(fetch);
    assert_eq!(s.bridge.fetch_locks(), 0);
    assert!(
        files().is_empty(),
        "nothing half-fetched is left: {:?}",
        files()
    );
}

#[tokio::test]
async fn search_finds_what_the_person_may_read_and_nothing_of_the_server() {
    let s = setup().await;
    let search = |who: &str, query: &str| {
        let (who, query, bridge) = (caller(Some(who)), query.to_owned(), &s.bridge);
        async move { bridge.search(&who, SearchArgs { query }).await }
    };
    let found = search("ana", " 樣書 ").await.unwrap();
    assert_eq!(
        found,
        [Found {
            id: 3,
            name: "樣書".into(),
            library: 1,
            format: Format::Pdf
        }]
    );
    assert_eq!(search("ana", "書").await.unwrap().len(), 1, "any part");
    assert!(search("ana", "無").await.unwrap().is_empty());
    assert!(search("bo", "樣書").await.unwrap().is_empty());
    for query in ["", "   ", &"字".repeat(library::MAX_QUERY + 1)] {
        let e = search("ana", query).await.unwrap_err();
        assert_eq!(e.code, Code::BadRange, "{e}");
    }
    assert!(
        search("ana", &"字".repeat(library::MAX_QUERY))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn want_to_read_takes_only_what_kavita_shows_the_person() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    let want = |who: &str, want: bool| {
        let (who, bridge) = (caller(Some(who)), &s.bridge);
        async move { bridge.want(&who, WantArgs { series: 3, want }).await }
    };
    let wanted = |who: &str| {
        let (who, bridge) = (caller(Some(who)), &s.bridge);
        async move { bridge.wanted(&who, WantedArgs { series: 3 }).await }
    };
    assert!(!wanted("ana").await.unwrap());
    want("ana", true).await.unwrap();
    assert!(wanted("ana").await.unwrap());
    assert!(
        !wanted("di").await.unwrap(),
        "di sees the series too, but ana's wanting it is not di's"
    );
    want("di", true).await.unwrap();
    let listed = |who: &str| {
        let (who, bridge) = (caller(Some(who)), &s.bridge);
        async move {
            let page = bridge.want_to_read(&who, Paging::default()).await;
            page.unwrap().items.iter().map(|i| i.id).collect::<Vec<_>>()
        }
    };
    assert!(wanted("di").await.unwrap());
    assert_eq!(listed("di").await, [3]);
    want("di", false).await.unwrap();
    assert!(!wanted("di").await.unwrap());
    assert!(listed("di").await.is_empty());
    assert!(wanted("ana").await.unwrap(), "di's change is not ana's");
    assert_eq!(listed("ana").await, [3]);
    let e = wanted("bo").await.unwrap_err();
    assert_eq!(e.code, Code::NotFound, "a series bo may not see: {e}");
    let listed = s
        .bridge
        .want_to_read(&ana, Paging::default())
        .await
        .unwrap();
    assert_eq!(listed.items.iter().map(|i| i.id).collect::<Vec<_>>(), [3]);
    let e = want("bo", true).await.unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(
        !seen(&s.fake)
            .iter()
            .any(|r| r.starts_with("bo POST /api/want-to-read")),
        "Kavita is not asked to list what bo may not see"
    );
    want("ana", false).await.unwrap();
    assert!(!wanted("ana").await.unwrap());
    let listed = s
        .bridge
        .want_to_read(&ana, Paging::default())
        .await
        .unwrap();
    assert!(listed.items.is_empty());
}

#[tokio::test]
async fn a_collections_series_are_the_series_list_filtered_by_it() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    let found = s.bridge.collections(&ana).await.unwrap();
    assert_eq!(
        found,
        [Collection {
            id: 1,
            title: "四庫".into(),
            count: 2
        }]
    );
    assert!(
        s.bridge
            .collections(&caller(Some("bo")))
            .await
            .unwrap()
            .is_empty()
    );
    let args = SeriesArgs {
        library: Some(1),
        collection: Some(1),
        ..SeriesArgs::default()
    };
    s.bridge.series(&ana, args).await.unwrap();
    let filter = s.fake.lock().unwrap().filters.last().cloned().unwrap();
    assert_eq!(
        filter["statements"],
        serde_json::json!([
            { "comparison": 0, "field": 19, "value": "1" },
            { "comparison": 0, "field": 7, "value": "1" }
        ]),
        "in the library and in the collection"
    );
}

#[tokio::test]
async fn a_reading_list_is_read_in_its_order_and_only_by_its_reader() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    let lists = s
        .bridge
        .reading_lists(&ana, Paging::default())
        .await
        .unwrap();
    assert_eq!(
        lists.items,
        [ReadingList {
            id: 1,
            title: "先讀".into(),
            count: 2
        }]
    );
    let items = s
        .bridge
        .reading_list(&ana, ReadingListArgs { list: 1 })
        .await
        .unwrap();
    assert_eq!(
        items,
        [
            ListItem {
                chapter: PDF_CHAPTER,
                series: 3,
                series_name: "樣書".into(),
                title: "樣書 第一冊".into(),
                pages: 2,
                format: Format::Pdf
            },
            ListItem {
                chapter: ARCHIVE_CHAPTER,
                series: 4,
                series_name: "Sample".into(),
                title: String::new(),
                pages: 1,
                format: Format::Images
            },
        ]
    );
    let e = s
        .bridge
        .reading_list(&caller(Some("bo")), ReadingListArgs { list: 1 })
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
}

#[tokio::test]
async fn the_lists_answer_by_name_with_or_without_arguments() {
    let s = setup().await;
    let bridge = Arc::new(s.bridge);
    let ana = caller(Some("ana"));
    for method in [
        library::WANT_TO_READ,
        library::READING_LISTS,
        library::COLLECTIONS,
    ] {
        bridge
            .clone()
            .call(ana.clone(), method.into(), Value::Null)
            .await
            .unwrap_or_else(|e| panic!("{method}: {e}"));
    }
    let found = bridge
        .clone()
        .call(
            ana,
            library::SEARCH.into(),
            kuri_link::to_value(&SearchArgs {
                query: "樣書".into(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let found: Vec<Found> = kuri_link::from_value(found).unwrap();
    assert_eq!(found.len(), 1);
    let wanted = bridge
        .clone()
        .call(
            caller(Some("ana")),
            library::WANTED.into(),
            kuri_link::to_value(&WantedArgs { series: 3 }).unwrap(),
        )
        .await
        .unwrap();
    assert!(!kuri_link::from_value::<bool>(wanted).unwrap());
}

#[tokio::test]
async fn a_series_is_shown_only_if_kavita_answers_with_that_series() {
    let s = setup().await;
    let ana = caller(Some("ana"));
    for (status, body, code) in [
        ("200 OK", &b"null"[..], Code::NotFound),
        ("200 OK", b"", Code::NotFound),
        ("204 No Content", b"", Code::NotFound),
        ("200 OK", br#"{ "id": 4 }"#, Code::NotFound),
        ("200 OK", b"[3]", Code::NotFound),
        ("200 OK", br#"[{ "id": 3 }]"#, Code::NotFound),
        ("200 OK", br#"{ "id": 4, "id": 3 }"#, Code::Storage),
        ("200 OK", b"{}", Code::NotFound),
        ("200 OK", br#"{ "id": null }"#, Code::NotFound),
        (
            "200 OK",
            b"<!doctype html><title>Kavita</title>",
            Code::Storage,
        ),
    ] {
        s.fake.lock().unwrap().series_3 = Some((status, body.to_vec()));
        let want = s
            .bridge
            .want(
                &ana,
                WantArgs {
                    series: 3,
                    want: true,
                },
            )
            .await;
        let wanted = s.bridge.wanted(&ana, WantedArgs { series: 3 }).await;
        for got in [want.map(|_| false), wanted] {
            let e = got.unwrap_err();
            let shown = String::from_utf8_lossy(body);
            assert_eq!(e.code, code, "{status} {shown:?}: {e}");
        }
    }
    assert!(
        !seen(&s.fake)
            .iter()
            .any(|r| r.starts_with("ana POST /api/want-to-read")),
        "nothing is written for a series not shown"
    );
}

/// A big scan: over the size the bridge reads by range.
const BIG: usize = 20 << 20;

fn ranges_of(fake: &Shared) -> Vec<String> {
    seen(fake)
        .into_iter()
        .filter(|r| r.ends_with("/api/Reader/pdf range"))
        .collect()
}

fn wholes_of(fake: &Shared) -> usize {
    seen(fake)
        .iter()
        .filter(|r| r.ends_with("/api/Reader/pdf"))
        .count()
}

#[tokio::test]
async fn a_big_scans_jpeg_page_comes_by_range_as_its_reader_and_the_file_stays_where_it_is() {
    let s = setup().await;
    {
        let mut f = s.fake.lock().unwrap();
        f.pdf = pdf_with(&s.jpeg, BIG);
        f.ranges = true;
    }
    let ana = caller(Some("ana"));
    let page = PageArgs {
        chapter: PDF_CHAPTER,
        page: 0,
    };
    let got = s.bridge.page(&ana, page.clone()).await.unwrap();
    assert_eq!(got, Image::Jpeg(s.jpeg.clone()), "as stored");
    assert_eq!(wholes_of(&s.fake), 0, "the file is not fetched");
    let ranges = ranges_of(&s.fake);
    assert!(!ranges.is_empty());
    assert!(
        ranges.iter().all(|r| r.starts_with("ana ")),
        "each range with the reader's own key: {ranges:?}"
    );
    let served = s.fake.lock().unwrap().served;
    assert!(served < 64 << 10, "{served} bytes of a {BIG}-byte file");
    // Asked again, the page is the one kept.
    let again = s.bridge.page(&ana, page).await.unwrap();
    assert_eq!(again, got);
    assert_eq!(ranges_of(&s.fake).len(), ranges.len(), "nothing read again");
    assert_eq!(wholes_of(&s.fake), 0);
}

#[tokio::test]
async fn a_big_scans_page_that_must_be_drawn_is_drawn_from_the_whole_file() {
    let s = setup().await;
    {
        let mut f = s.fake.lock().unwrap();
        f.pdf = pdf_with(&s.jpeg, BIG);
        f.ranges = true;
    }
    let ana = caller(Some("ana"));
    let page = |page| PageArgs {
        chapter: PDF_CHAPTER,
        page,
    };
    let drawn = s.bridge.page(&ana, page(1)).await.unwrap();
    assert!(matches!(drawn, Image::Png(_)));
    assert_eq!(wholes_of(&s.fake), 1);
    // The file is kept now: the JPEG page comes from it, not by range.
    let before = ranges_of(&s.fake).len();
    let first = s.bridge.page(&ana, page(0)).await.unwrap();
    assert_eq!(first, Image::Jpeg(s.jpeg.clone()));
    assert_eq!(ranges_of(&s.fake).len(), before);
    assert_eq!(wholes_of(&s.fake), 1);
}

#[tokio::test]
async fn a_kavita_that_sends_the_whole_file_for_a_range_is_read_as_before() {
    let s = setup().await;
    s.fake.lock().unwrap().pdf = pdf_with(&s.jpeg, BIG);
    let ana = caller(Some("ana"));
    let got = s
        .bridge
        .page(
            &ana,
            PageArgs {
                chapter: PDF_CHAPTER,
                page: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(got, Image::Jpeg(s.jpeg.clone()));
    assert_eq!(
        ranges_of(&s.fake).len(),
        1,
        "one range asked, the whole file sent"
    );
    assert_eq!(wholes_of(&s.fake), 1);
}

#[tokio::test]
async fn a_page_given_up_while_it_is_read_by_range_leaves_nothing() {
    let s = setup().await;
    {
        let mut f = s.fake.lock().unwrap();
        f.pdf = pdf_with(&s.jpeg, BIG);
        f.ranges = true;
        // The tail and the cross-reference come; then it takes its time.
        f.slow_after = Some(2);
    }
    let cache = s._dir.path().join("cache");
    let listed = |dir: &std::path::Path| {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before = listed(&cache);
    let ana = caller(Some("ana"));
    let given_up = tokio::time::timeout(
        std::time::Duration::from_millis(1500),
        s.bridge.page(
            &ana,
            PageArgs {
                chapter: PDF_CHAPTER,
                page: 0,
            },
        ),
    )
    .await;
    assert!(given_up.is_err(), "still reading when given up");
    assert!(ranges_of(&s.fake).len() > 2, "given up halfway");
    assert_eq!(listed(&cache), before, "nothing kept");
    assert_eq!(wholes_of(&s.fake), 0);
    assert_eq!(s.bridge.fetch_locks(), 0);
}

/// A bridge with the library mounted at `mount`, which Kavita has at
/// `/media`, its chapter 7 there as `/media/Scans/樣書.pdf`.
async fn on_disk(pdf: Vec<u8>) -> (Setup, std::path::PathBuf) {
    on_disk_with(pdf, None).await
}

/// As [`on_disk`], running `before_check` on the mount after each page is
/// drawn from disk and before the file is checked again.
async fn on_disk_with(
    pdf: Vec<u8>,
    before_check: Option<fn(&Path)>,
) -> (Setup, std::path::PathBuf) {
    let jpeg = jpeg();
    let fake = Arc::new(Mutex::new(Fake {
        pdf: pdf.clone(),
        file_path: "/media/Scans/樣書.pdf".into(),
        ..Fake::default()
    }));
    let at = kavita(fake.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let mount = dir.path().join("library");
    std::fs::create_dir_all(mount.join("Scans")).unwrap();
    std::fs::write(mount.join("Scans/樣書.pdf"), &pdf).unwrap();
    let cache = Cache::open(&dir.path().join("cache"), 1 << 30).unwrap();
    let mut disk = Disk::open_writable(&mount, Path::new("/media")).unwrap();
    if let Some(change) = before_check {
        let at = mount.clone();
        disk = disk.before_still(move || change(&at));
    }
    let bridge = Bridge::new(Kavita::new(&at).unwrap(), persons(), cache, 64).reading_disk(disk);
    let s = Setup {
        bridge,
        fake,
        jpeg,
        _dir: dir,
    };
    (s, mount)
}

fn paths_of(fake: &Shared) -> Vec<String> {
    seen(fake)
        .into_iter()
        .filter(|r| r.ends_with("/api/Series/chapter"))
        .collect()
}

#[tokio::test]
async fn with_the_library_mounted_a_page_is_read_from_disk_and_kavita_sends_no_file() {
    for size in [0, BIG] {
        let jpeg = jpeg();
        let (s, _mount) = on_disk(pdf_with(&jpeg, size)).await;
        let ana = caller(Some("ana"));
        let page = |page| PageArgs {
            chapter: PDF_CHAPTER,
            page,
        };
        let first = s.bridge.page(&ana, page(0)).await.unwrap();
        assert_eq!(first, Image::Jpeg(jpeg.clone()), "{size}: as stored");
        let second = s.bridge.page(&ana, page(1)).await.unwrap();
        assert!(matches!(second, Image::Png(_)), "{size}: drawn");
        assert_eq!(wholes_of(&s.fake), 0, "{size}: no file fetched");
        assert!(ranges_of(&s.fake).is_empty(), "{size}: nor any range");
        assert_eq!(
            paths_of(&s.fake),
            ["ana GET /api/Series/chapter"; 2],
            "{size}: the path asked as the reader, for each page"
        );
    }
}

#[tokio::test]
async fn a_file_changed_after_its_page_is_drawn_is_read_through_kavita_instead() {
    for size in [0, BIG] {
        let jpeg = jpeg();
        let grow: fn(&Path) = |mount| {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(mount.join("Scans/樣書.pdf"))
                .unwrap();
            f.write_all(b"%% written to while it was read\n").unwrap();
        };
        let on_disk = pdf_with(&jpeg, size);
        let (s, _mount) = on_disk_with(on_disk.clone(), Some(grow)).await;
        // Kavita's copy shows another picture, so the page says where it
        // came from; its listed size stays the file's on disk, so the disk
        // is read first.
        let kavitas = jpeg_of(1);
        {
            let mut fake = s.fake.lock().unwrap();
            fake.pdf = pdf_with(&kavitas, size);
            fake.file_bytes = Some(on_disk.len() as u64);
        }
        let ana = caller(Some("ana"));
        let page = s
            .bridge
            .page(
                &ana,
                PageArgs {
                    chapter: PDF_CHAPTER,
                    page: 0,
                },
            )
            .await
            .unwrap();
        assert_ne!(jpeg, kavitas);
        assert_eq!(page, Image::Jpeg(kavitas), "{size}: the page, from Kavita");
        assert!(
            wholes_of(&s.fake) + ranges_of(&s.fake).len() > 0,
            "{size}: the page drawn from disk was thrown away and Kavita asked"
        );
    }
}

#[tokio::test]
async fn the_path_is_asked_for_every_page_not_kept() {
    let (s, _mount) = on_disk(pdf(&jpeg())).await;
    let ana = caller(Some("ana"));
    for page in [0, 1] {
        let args = PageArgs {
            chapter: PDF_CHAPTER,
            page,
        };
        s.bridge.page(&ana, args).await.unwrap();
    }
    // A page kept in the cache needs no file, and asks no path; every page
    // drawn asked its own.
    assert_eq!(paths_of(&s.fake).len(), 2);
}

#[tokio::test]
async fn a_reader_kavita_refuses_the_path_is_refused_and_nothing_is_read() {
    let (s, mount) = on_disk(pdf(&jpeg())).await;
    s.fake.lock().unwrap().path_refused = true;
    // Were the disk read, the page would come from this.
    std::fs::write(mount.join("Scans/樣書.pdf"), b"not a pdf").unwrap();
    let ana = caller(Some("ana"));
    let e = s
        .bridge
        .page(
            &ana,
            PageArgs {
                chapter: PDF_CHAPTER,
                page: 0,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert_eq!(wholes_of(&s.fake), 0, "no way round Kavita's no");
}

/// A change to the test's Kavita or to the mount.
type Change = fn(&mut Fake, &Path);

#[tokio::test]
async fn a_file_the_disk_cannot_give_as_kavita_has_it_is_read_through_kavita() {
    let cases: [(&str, Change); 7] = [
        ("not a PDF", |f, _| f.file_format = Some(1)),
        ("no size given", |f, _| f.file_bytes = Some(u64::MAX)),
        ("outside Kavita's root", |f, _| {
            f.file_path = "/elsewhere/Scans/樣書.pdf".into()
        }),
        ("up and out", |f, _| {
            f.file_path = "/media/../樣書.pdf".into()
        }),
        ("another size", |f, _| {
            f.file_bytes = Some(f.pdf.len() as u64 + 1)
        }),
        ("not there", |f, _| {
            f.file_path = "/media/Scans/無.pdf".into()
        }),
        ("a link", |f, mount| {
            std::os::unix::fs::symlink(mount.join("Scans/樣書.pdf"), mount.join("Scans/鏈.pdf"))
                .unwrap();
            f.file_path = "/media/Scans/鏈.pdf".into();
        }),
    ];
    for (case, change) in cases {
        let jpeg = jpeg();
        let (s, mount) = on_disk(pdf(&jpeg)).await;
        change(&mut s.fake.lock().unwrap(), &mount);
        let got = s
            .bridge
            .page(
                &caller(Some("ana")),
                PageArgs {
                    chapter: PDF_CHAPTER,
                    page: 0,
                },
            )
            .await
            .unwrap();
        assert_eq!(got, Image::Jpeg(jpeg), "{case}");
        assert_eq!(wholes_of(&s.fake), 1, "{case}: through Kavita");
    }
}
