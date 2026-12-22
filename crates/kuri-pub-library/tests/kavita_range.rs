//! Kavita asked for a range: only an answer of exactly that range is taken.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuri_pub_library::kavita::{ApiKey, Error, Kavita, Session};
use kuri_pub_library::range::Want;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// A server that answers every request with `answer` (status line, extra
/// headers, body) and notes each request's Range header.
async fn server(answer: (&'static str, String, Vec<u8>)) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let noted = seen.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read, mut write) = stream.into_split();
            let mut read = BufReader::new(read);
            let mut range = String::new();
            loop {
                let mut line = String::new();
                if read.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: ") {
                    range = v.trim().to_owned();
                }
            }
            noted.lock().unwrap().push(range);
            let (status, headers, body) = &answer;
            let head = format!("HTTP/1.1 {status}\r\n{headers}Connection: close\r\n\r\n");
            let _ = write.write_all(head.as_bytes()).await;
            let _ = write.write_all(body).await;
            let _ = write.shutdown().await;
        }
    });
    (at, seen)
}

async fn ask(
    answer: (&'static str, String, Vec<u8>),
    want: Want,
) -> (Result<Vec<u8>, Error>, Vec<String>) {
    let (at, seen) = server(answer).await;
    let kavita = Kavita::new(&at).unwrap();
    let session = Session::new(ApiKey::new("KEY"));
    let got = kavita
        .range(&session, "Reader/pdf", &[("chapterId", "1".into())], want)
        .await
        .map(|g| {
            assert_eq!(g.total, 100);
            g.bytes
        });
    let seen = seen.lock().unwrap().clone();
    (got, seen)
}

/// A file is given the time it takes, which is more than a call has: others
/// may wait for the end of a call.
#[tokio::test]
async fn a_file_may_take_longer_than_a_call() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        // Each is answered half a second after it was read: closing on what
        // was not read would break off the answer.
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut lines = BufReader::new(&mut stream).lines();
                while !lines.next_line().await.unwrap().unwrap().is_empty() {}
                drop(lines);
                tokio::time::sleep(Duration::from_millis(500)).await;
                let head = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1/2\r\n\
                            Connection: close\r\n\r\nok";
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    let kavita = Kavita::new(&at).unwrap();
    let kavita = kavita.waiting(Duration::from_millis(50)).unwrap();
    let session = Session::new(ApiKey::new("KEY"));
    let part = kavita.range(&session, "Reader/pdf", &[], Want::Bytes(0, 2));
    assert_eq!(part.await.unwrap().bytes, b"ok");
    let whole = kavita.bytes(&session, "Reader/image", &[], 10);
    assert_eq!(whole.await.unwrap(), b"ok");
    let call = kavita.version(&session).await;
    assert!(matches!(call, Err(Error::Unreachable(_))), "{call:?}");
}

fn partial(range: &str, body: &[u8]) -> (&'static str, String, Vec<u8>) {
    (
        "206 Partial Content",
        format!("Content-Range: {range}\r\n"),
        body.to_vec(),
    )
}

#[tokio::test]
async fn exactly_the_range_asked_for_is_taken() {
    let (got, seen) = ask(
        partial("bytes 10-19/100", b"0123456789"),
        Want::Bytes(10, 20),
    )
    .await;
    assert_eq!(got.unwrap(), b"0123456789");
    assert_eq!(seen, ["bytes=10-19"]);
    let (got, seen) = ask(partial("bytes 90-99/100", b"0123456789"), Want::Last(10)).await;
    assert_eq!(got.unwrap(), b"0123456789");
    assert_eq!(seen, ["bytes=-10"]);
}

#[tokio::test]
async fn an_empty_range_is_not_asked_for() {
    for want in [Want::Bytes(5, 5), Want::Bytes(6, 5), Want::Last(0)] {
        let (got, seen) = ask(partial("bytes 0-0/100", b"x"), want).await;
        assert!(matches!(got, Err(Error::Unexpected(_))), "{want:?}");
        assert!(seen.is_empty(), "{want:?}: {seen:?}");
    }
}

#[tokio::test]
async fn another_range_or_a_whole_file_is_refused() {
    let cases = [
        // Starts where asked, ends elsewhere.
        (partial("bytes 10-25/100", &[0; 16]), Want::Bytes(10, 20)),
        // Ends where asked, starts elsewhere.
        (partial("bytes 5-19/100", &[0; 15]), Want::Bytes(10, 20)),
        // The right length, not at the end.
        (partial("bytes 0-9/100", &[0; 10]), Want::Last(10)),
        // At the end, another length.
        (partial("bytes 80-99/100", &[0; 20]), Want::Last(10)),
        // Backwards.
        (partial("bytes 100-98/99", &[0; 10]), Want::Last(10)),
        // The whole file, as a server that ignores ranges sends it.
        (("200 OK", String::new(), vec![0; 100]), Want::Bytes(10, 20)),
        // No Content-Range.
        (
            ("206 Partial Content", String::new(), vec![0; 10]),
            Want::Bytes(10, 20),
        ),
    ];
    for (answer, want) in cases {
        let (got, _) = ask(answer.clone(), want).await;
        assert!(matches!(got, Err(Error::Unexpected(_))), "{answer:?}");
    }
}

#[tokio::test]
async fn a_body_longer_or_shorter_than_its_range_is_refused() {
    let (got, _) = ask(partial("bytes 10-19/100", &[0; 11]), Want::Bytes(10, 20)).await;
    assert!(
        matches!(&got, Err(Error::Unexpected(m)) if m.contains("more bytes")),
        "{got:?}"
    );
    let (got, _) = ask(partial("bytes 10-19/100", &[0; 9]), Want::Bytes(10, 20)).await;
    assert!(
        matches!(&got, Err(Error::Unexpected(m)) if m.contains("fewer bytes")),
        "{got:?}"
    );
}
