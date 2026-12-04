//! Uploads a blob of N bytes to a depot and reads it back, to measure.
//!
//! ```text
//! cargo run --release --example transfer -- TICKET BYTES
//! ```
//!
//! Pairs with the depot by its ticket, `put`s BYTES of generated content,
//! `get`s it back, checks the digest, and prints the rate of each. The content
//! is generated twice (once to hash it, once to send it), so the client's
//! memory does not grow with BYTES either.
//!
//! With each rate it prints the paths the connection used while it ran, and
//! their round-trip times, sampled every quarter of a second: a rate means
//! little without the path it was measured on, and iroh may move a connection
//! between paths, a host's VPN address among them, in the middle of a run.

use std::str::FromStr;
use std::time::{Duration, Instant};

use kuri_link::{Client, Node, Relays, Route, Ticket, Value};
use kuri_pub::Digest;
use kuri_pub::methods::{self, GetArgs, PutArgs, PutResult};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CHUNK: usize = 64 * 1024;

/// How often to look at the connection's path.
const SAMPLE: Duration = Duration::from_millis(250);

/// Runs `work`, looking at the path `client` uses all the while, and returns
/// its output with the paths seen: each route, how many samples found it, and
/// its round-trip times.
async fn watching<T>(client: &Client, work: impl Future<Output = T>) -> (T, String) {
    let mut seen: Vec<(Route, Vec<Duration>)> = Vec::new();
    let mut none = 0;
    let mut tick = tokio::time::interval(SAMPLE);
    tokio::pin!(work);
    let out = loop {
        tokio::select! {
            out = &mut work => break out,
            _ = tick.tick() => match client.path() {
                Some(path) => match seen.iter_mut().find(|(route, _)| *route == path.route) {
                    Some((_, rtts)) => rtts.push(path.rtt),
                    None => seen.push((path.route, vec![path.rtt])),
                },
                None => none += 1,
            },
        }
    };
    let mut paths: Vec<String> = seen
        .into_iter()
        .map(|(route, mut rtts)| {
            rtts.sort();
            format!(
                "{route:?} x{}, rtt {:.1?} to {:.1?}, median {:.1?}",
                rtts.len(),
                rtts[0],
                rtts[rtts.len() - 1],
                rtts[rtts.len() / 2],
            )
        })
        .collect();
    if none > 0 {
        paths.push(format!("no path x{none}"));
    }
    (out, paths.join("; "))
}

/// The `i`th chunk of the content: not all zeros, so nothing on the way can
/// compress it away.
fn chunk(i: u64, buf: &mut [u8]) {
    let mut x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for b in buf.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = x as u8;
    }
}

fn chunks(size: u64) -> impl Iterator<Item = (u64, usize)> {
    let n = size.div_ceil(CHUNK as u64);
    (0..n).map(move |i| (i, (size - i * CHUNK as u64).min(CHUNK as u64) as usize))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let ticket = Ticket::from_str(args.next().ok_or("TICKET BYTES")?.trim())?;
    let size: u64 = args.next().ok_or("TICKET BYTES")?.parse()?;

    let mut buf = vec![0u8; CHUNK];
    let mut hasher = Sha256::new();
    for (i, n) in chunks(size) {
        chunk(i, &mut buf[..n]);
        hasher.update(&buf[..n]);
    }
    let digest = Digest::from_sha256(hasher.finalize().into());

    let relays: Vec<_> = ticket.addr.relays.iter().cloned().collect();
    let node = Node::builder()
        .relays(if relays.is_empty() {
            Relays::None
        } else {
            Relays::Custom(relays)
        })
        .bind()
        .await?;
    let addr = node.pair(&ticket).await?;
    let client = node.connect(addr, kuri_pub::APP).await?;

    let start = Instant::now();
    let put = async {
        let args = PutArgs {
            digest: digest.clone(),
            size,
        };
        let mut io = client.open(methods::PUT, Value::serialized(&args)?).await?;
        for (i, n) in chunks(size) {
            chunk(i, &mut buf[..n]);
            if io.send.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
        let _ = io.send.shutdown().await;
        let mut answer = Vec::new();
        io.recv.read_to_end(&mut answer).await?;
        let stored = ciborium::from_reader::<PutResult, _>(answer.as_slice())?.into_result()?;
        Ok::<_, Box<dyn std::error::Error>>(stored)
    };
    let (stored, paths) = watching(&client, put).await;
    let stored = stored?;
    let secs = start.elapsed().as_secs_f64();
    println!(
        "put {size} bytes (stored: {stored}) in {secs:.2} s = {:.1} MiB/s; paths: {paths}",
        size as f64 / 1048576.0 / secs
    );

    let start = Instant::now();
    let get = async {
        let args = GetArgs {
            digest: digest.clone(),
            offset: None,
        };
        let mut io = client.open(methods::GET, Value::serialized(&args)?).await?;
        io.send.shutdown().await?;
        let mut hasher = Sha256::new();
        let mut got = 0u64;
        loop {
            let n = io.recv.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            got += n as u64;
        }
        Ok::<_, Box<dyn std::error::Error>>((got, Digest::from_sha256(hasher.finalize().into())))
    };
    let (got, paths) = watching(&client, get).await;
    let (got, back) = got?;
    let secs = start.elapsed().as_secs_f64();
    println!(
        "get {got} bytes in {secs:.2} s = {:.1} MiB/s, digest {}; paths: {paths}",
        got as f64 / 1048576.0 / secs,
        if back == digest { "matches" } else { "DIFFERS" }
    );
    node.shutdown().await;
    Ok(())
}
