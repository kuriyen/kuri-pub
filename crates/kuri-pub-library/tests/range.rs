//! A page read by range, against PDFs the test writes: a table and a
//! stream for the cross-reference, objects in an object stream, a `/Prev`
//! chain, a page tree that passes things on, pages that are not one JPEG,
//! files cut short. Whatever the range path answers must be what the whole
//! file gives; where it cannot tell, it answers nothing.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use hayro::hayro_syntax::PdfData;
use kuri_pub_library::pdf::{self, Image};
use kuri_pub_library::range::{self, Got, Source, Want};

/// A file held in memory, read by range; counts what it served and notes
/// when each read starts and ends.
struct Mem {
    bytes: Vec<u8>,
    served: AtomicU64,
    reads: AtomicU64,
    /// Answers nothing by range, as a server that sends the whole file.
    refuse: bool,
    /// Answers the tail with the whole file.
    tail_whole: bool,
    /// Answers the tail with more bytes than the file has.
    tail_over: bool,
    /// Answers every other range a byte short.
    short: bool,
    /// `(true, start)` as a read of `start..` begins, `(false, start)` as it
    /// ends; a read yields once in between, as one over the network would.
    events: Mutex<Vec<(bool, u64)>>,
}

impl Mem {
    fn new(bytes: Vec<u8>) -> Mem {
        Mem {
            bytes,
            served: AtomicU64::new(0),
            reads: AtomicU64::new(0),
            refuse: false,
            tail_whole: false,
            tail_over: false,
            short: false,
            events: Mutex::new(Vec::new()),
        }
    }

    /// The starts of the reads, in order.
    fn starts(&self) -> Vec<u64> {
        let events = self.events.lock().unwrap();
        events.iter().filter(|e| e.0).map(|e| e.1).collect()
    }

    /// Whether the reads starting at `a` and `b` were under way at once.
    fn overlapped(&self, a: u64, b: u64) -> bool {
        let events = self.events.lock().unwrap();
        let at = |e: (bool, u64)| events.iter().position(|x| *x == e);
        match (at((true, a)), at((false, a)), at((true, b)), at((false, b))) {
            (Some(sa), Some(ea), Some(sb), Some(eb)) => sa < eb && sb < ea,
            _ => false,
        }
    }
}

impl Source for Mem {
    async fn read(&self, want: Want) -> Option<Got> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let total = self.bytes.len() as u64;
        let (start, end) = match want {
            Want::Bytes(start, end) => (start < end && end <= total).then_some((start, end))?,
            Want::Last(_) if self.tail_whole || self.tail_over => (0, total),
            Want::Last(n) => (total.saturating_sub(n), total),
        };
        self.events.lock().unwrap().push((true, start));
        tokio::task::yield_now().await;
        self.events.lock().unwrap().push((false, start));
        if self.refuse {
            return None;
        }
        let mut bytes = self.bytes[start as usize..end as usize].to_vec();
        match want {
            Want::Last(_) if self.tail_over => bytes.insert(0, b'%'),
            Want::Bytes(..) if self.short => {
                bytes.pop();
            }
            _ => {}
        }
        self.served.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        Some(Got { bytes, total })
    }
}

/// Where object `n` starts in `bytes`.
fn offset_of(bytes: &[u8], n: u32) -> u64 {
    let head = format!("\n{n} 0 obj");
    let at = bytes
        .windows(head.len())
        .position(|w| w == head.as_bytes())
        .unwrap();
    at as u64 + 1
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

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut o = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    o.extend_from_slice(data);
    o.extend_from_slice(b"\nendstream");
    o
}

/// The size of the filler: enough that a file is read by range.
const FILLER: usize = 20 << 20;

/// A book's objects: a catalog (1), a page tree, and for each page a page
/// dict, its contents and its image; a filler stream after the first
/// page's image, as a big scan's other pages would be.
struct Book {
    objects: BTreeMap<u32, Vec<u8>>,
    root: u32,
    jpegs: Vec<Vec<u8>>,
}

/// What a page is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// One JPEG and nothing else.
    Jpeg,
    /// A JPEG and a text object that shows nothing, as a scanner leaves.
    Scanned,
    /// A JPEG and a line: drawn.
    Drawn,
}

/// A flat book of `pages`, each `kinds[i]`.
fn book(kinds: &[Kind]) -> Book {
    let mut objects = BTreeMap::new();
    let mut jpegs = Vec::new();
    objects.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let mut kids = Vec::new();
    for (i, kind) in kinds.iter().enumerate() {
        let base = 10 + 10 * i as u32;
        kids.push(format!("{base} 0 R"));
        let jpeg = jpeg_of(i);
        let contents: &[u8] = match kind {
            Kind::Jpeg => b"q 16 0 0 16 0 0 cm /Im0 Do Q",
            Kind::Scanned => b"q q 16 0 0 16 0 0 cm /Im0 Do Q Q q BT 0 16 Td 0 -16 Td ET Q",
            Kind::Drawn => b"q 16 0 0 16 0 0 cm /Im0 Do Q 0 0 m 16 16 l S",
        };
        objects.insert(
            base,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] \
                 /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>",
                base + 1,
                base + 2
            )
            .into_bytes(),
        );
        objects.insert(
            base + 1,
            stream(
                "/Type /XObject /Subtype /Image /Width 16 /Height 16 \
                 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
                &jpeg,
            ),
        );
        objects.insert(base + 2, stream("", contents));
        if i == 0 {
            objects.insert(base + 3, stream("", &vec![7u8; FILLER]));
        }
        jpegs.push(jpeg);
    }
    objects.insert(
        2,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            kinds.len()
        )
        .into_bytes(),
    );
    Book {
        objects,
        root: 1,
        jpegs,
    }
}

/// The objects written in order of number, with a table.
fn with_table(objects: &BTreeMap<u32, Vec<u8>>, root: u32) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let offsets = write_objects(&mut out, objects);
    table(&mut out, &offsets, root, None);
    out
}

fn write_objects(out: &mut Vec<u8>, objects: &BTreeMap<u32, Vec<u8>>) -> Vec<(u32, usize)> {
    let mut offsets = Vec::new();
    for (n, o) in objects {
        offsets.push((*n, out.len()));
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    offsets
}

/// A table of `offsets`, one subsection per object, and its trailer.
fn table(out: &mut Vec<u8>, offsets: &[(u32, usize)], root: u32, prev: Option<usize>) {
    let at = out.len();
    out.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \n");
    for (n, o) in offsets {
        out.extend_from_slice(format!("{n} 1\n{o:010} 00000 n \n").as_bytes());
    }
    let size = offsets.iter().map(|(n, _)| n + 1).max().unwrap_or(1);
    let prev = prev.map(|p| format!(" /Prev {p}")).unwrap_or_default();
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root {root} 0 R{prev} >>\nstartxref\n{at}\n%%EOF\n")
            .as_bytes(),
    );
}

/// The objects, those in `packed` (no streams) in one object stream, with a
/// cross-reference stream coded with the PNG Up predictor.
fn with_streams(objects: &BTreeMap<u32, Vec<u8>>, root: u32, packed: &[u32]) -> Vec<u8> {
    let loose: BTreeMap<u32, Vec<u8>> = objects
        .iter()
        .filter(|(n, _)| !packed.contains(n))
        .map(|(n, o)| (*n, o.clone()))
        .collect();
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut entries: BTreeMap<u32, (u8, u64, u64)> = BTreeMap::new();
    for (n, at) in write_objects(&mut out, &loose) {
        entries.insert(n, (1, at as u64, 0));
    }
    let max = objects.keys().max().copied().unwrap_or(0);
    let objstm = max + 1;
    let xref = max + 2;
    let mut header = String::new();
    let mut body = Vec::new();
    for (i, n) in packed.iter().enumerate() {
        header.push_str(&format!("{n} {} ", body.len()));
        body.extend_from_slice(&objects[n]);
        body.push(b' ');
        entries.insert(*n, (2, u64::from(objstm), i as u64));
    }
    let mut data = header.clone().into_bytes();
    data.extend_from_slice(&body);
    entries.insert(objstm, (1, out.len() as u64, 0));
    out.extend_from_slice(format!("{objstm} 0 obj\n").as_bytes());
    out.extend_from_slice(&stream(
        &format!(
            "/Type /ObjStm /N {} /First {} /Filter /FlateDecode",
            packed.len(),
            header.len()
        ),
        &zlib(&data),
    ));
    out.extend_from_slice(b"\nendobj\n");
    let at = out.len();
    entries.insert(xref, (1, at as u64, 0));
    let size = xref + 1;
    let mut rows = Vec::new();
    let mut prev = [0u8; 7];
    for n in 0..size {
        let (kind, a, b) = entries.get(&n).copied().unwrap_or((0, 0, 65535));
        let mut row = [0u8; 7];
        row[0] = kind;
        row[1..5].copy_from_slice(&(a as u32).to_be_bytes());
        row[5..7].copy_from_slice(&(b as u16).to_be_bytes());
        rows.push(2u8);
        rows.extend(row.iter().zip(prev).map(|(r, p)| r.wrapping_sub(p)));
        prev = row;
    }
    out.extend_from_slice(format!("{xref} 0 obj\n").as_bytes());
    out.extend_from_slice(&stream(
        &format!(
            "/Type /XRef /Size {size} /W [1 4 2] /Root {root} 0 R /Filter /FlateDecode \
             /DecodeParms << /Columns 7 /Predictor 12 >>"
        ),
        &zlib(&rows),
    ));
    out.extend_from_slice(format!("\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    out
}

/// What the whole file gives for page `index`.
fn whole(bytes: &[u8], index: u32) -> Result<Image, pdf::Error> {
    pdf::page_image_of(PdfData::from(Arc::new(bytes.to_vec())), index, 16)
}

async fn ranged(bytes: &[u8], index: u32) -> (Option<Vec<u8>>, Mem) {
    let mem = Mem::new(bytes.to_vec());
    let got = range::page_jpeg(&mem, index, range::BUDGET).await;
    (got, mem)
}

/// Every page read by range is what the whole file gives; `expected[i]`
/// says whether page `i` must be had by range.
async fn agrees(bytes: &[u8], expected: &[bool]) {
    for (i, &must) in expected.iter().enumerate() {
        let i = i as u32;
        let (got, _) = ranged(bytes, i).await;
        match (&got, whole(bytes, i)) {
            (Some(jpeg), Ok(Image::Jpeg(w))) => assert_eq!(jpeg, &w, "page {i}"),
            (Some(_), other) => panic!("page {i}: by range a JPEG, whole {other:?}"),
            (None, _) => assert!(!must, "page {i} not had by range"),
        }
    }
}

#[tokio::test]
async fn a_table_files_pages_are_read_by_range_as_the_whole_file_reads_them() {
    let b = book(&[Kind::Jpeg, Kind::Drawn, Kind::Jpeg]);
    let bytes = with_table(&b.objects, b.root);
    agrees(&bytes, &[true, false, true]).await;
    let (got, _) = ranged(&bytes, 2).await;
    assert_eq!(got.as_deref(), Some(b.jpegs[2].as_slice()));
    let (got, _) = ranged(&bytes, 3).await;
    assert_eq!(got, None, "past the last page");
}

#[tokio::test]
async fn a_first_page_takes_a_small_part_of_a_big_file() {
    let b = book(&[Kind::Jpeg, Kind::Jpeg]);
    let bytes = with_table(&b.objects, b.root);
    for index in [0, 1] {
        let (got, mem) = ranged(&bytes, index).await;
        assert_eq!(got.as_deref(), Some(b.jpegs[index as usize].as_slice()));
        let served = mem.served.load(Ordering::Relaxed);
        assert!(
            served < 64 << 10,
            "page {index}: {served} bytes of {}",
            bytes.len()
        );
    }
}

#[tokio::test]
async fn a_stream_files_pages_are_read_through_its_object_stream() {
    let b = book(&[Kind::Jpeg, Kind::Drawn, Kind::Scanned, Kind::Jpeg]);
    // The catalog, the tree and every page dict in the object stream.
    let packed = [1, 2, 10, 20, 30, 40];
    let bytes = with_streams(&b.objects, b.root, &packed);
    agrees(&bytes, &[true, false, true, true]).await;
    let (got, mem) = ranged(&bytes, 3).await;
    assert_eq!(got.as_deref(), Some(b.jpegs[3].as_slice()));
    assert!(mem.served.load(Ordering::Relaxed) < 64 << 10);
}

#[tokio::test]
async fn an_update_along_prev_wins_over_what_it_replaces() {
    let b = book(&[Kind::Jpeg, Kind::Jpeg]);
    let mut bytes = with_table(&b.objects, b.root);
    let first = range_startxref(&bytes);
    // The second page's image replaced, appended as an update.
    let new = jpeg_of(9);
    let mut changed = BTreeMap::new();
    changed.insert(
        21,
        stream(
            "/Type /XObject /Subtype /Image /Width 16 /Height 16 \
             /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
            &new,
        ),
    );
    let offsets = write_objects(&mut bytes, &changed);
    table(&mut bytes, &offsets, b.root, Some(first));
    agrees(&bytes, &[true, true]).await;
    let (got, _) = ranged(&bytes, 1).await;
    assert_eq!(got, Some(new), "the update's image");
    let (got, _) = ranged(&bytes, 0).await;
    assert_eq!(
        got.as_deref(),
        Some(b.jpegs[0].as_slice()),
        "the first file's"
    );
}

fn range_startxref(bytes: &[u8]) -> usize {
    let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap() + 9;
    let digits: String = bytes[at..]
        .iter()
        .skip_while(|b| b.is_ascii_whitespace())
        .take_while(|b| b.is_ascii_digit())
        .map(|&b| b as char)
        .collect();
    digits.parse().unwrap()
}

#[tokio::test]
async fn an_object_an_update_replaced_still_ends_the_one_before_it() {
    // The filler after the page's contents replaced by a small one: the old
    // filler is still there, after the contents, and they end where it
    // begins, not 20 MB later.
    let b = book(&[Kind::Jpeg]);
    let mut bytes = with_table(&b.objects, b.root);
    let first = range_startxref(&bytes);
    let mut changed = BTreeMap::new();
    changed.insert(13, stream("", b"small"));
    let offsets = write_objects(&mut bytes, &changed);
    table(&mut bytes, &offsets, b.root, Some(first));
    let (got, mem) = ranged(&bytes, 0).await;
    assert_eq!(got.as_deref(), Some(b.jpegs[0].as_slice()));
    let served = mem.served.load(Ordering::Relaxed);
    assert!(served < 64 << 10, "{served} bytes");
}

#[tokio::test]
async fn what_a_tree_passes_on_reaches_the_page_as_in_the_whole_file() {
    // Two subtrees under the root. The first passes on the media box and
    // the resources its page leaves out; the second turns its pages.
    let mut b = book(&[Kind::Jpeg, Kind::Jpeg, Kind::Jpeg]);
    b.objects.insert(
        2,
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 3 >>".to_vec(),
    );
    b.objects.insert(
        3,
        b"<< /Type /Pages /Parent 2 0 R /Kids [10 0 R 20 0 R] /Count 2 \
          /MediaBox [0 0 16 16] /Resources << /XObject << /Im0 11 0 R >> >> >>"
            .to_vec(),
    );
    b.objects.insert(
        4,
        b"<< /Type /Pages /Parent 2 0 R /Kids [30 0 R] /Count 1 /Rotate 90 >>".to_vec(),
    );
    // Page 0 takes its media box and resources from above.
    b.objects.insert(
        10,
        b"<< /Type /Page /Parent 3 0 R /Contents 12 0 R >>".to_vec(),
    );
    let bytes = with_table(&b.objects, b.root);
    // Page 2 is turned by its tree: drawn, so not had by range.
    agrees(&bytes, &[true, true, false]).await;
    let (got, _) = ranged(&bytes, 0).await;
    assert_eq!(got.as_deref(), Some(b.jpegs[0].as_slice()));
}

#[tokio::test]
async fn kids_hayro_skips_are_skipped_in_counting() {
    // A kid listed twice, and a kid that is no object: hayro skips both.
    let mut b = book(&[Kind::Jpeg, Kind::Jpeg]);
    b.objects.insert(
        2,
        b"<< /Type /Pages /Kids [10 0 R 10 0 R 99 0 R 20 0 R] /Count 2 >>".to_vec(),
    );
    let bytes = with_table(&b.objects, b.root);
    agrees(&bytes, &[true, true]).await;
    let (got, _) = ranged(&bytes, 1).await;
    assert_eq!(got.as_deref(), Some(b.jpegs[1].as_slice()));
}

#[tokio::test]
async fn a_tree_this_reader_may_count_otherwise_than_hayro_is_left_to_the_whole_file() {
    // A kid by another generation than its object's.
    let mut b = book(&[Kind::Jpeg, Kind::Jpeg]);
    b.objects.insert(
        2,
        b"<< /Type /Pages /Kids [10 1 R 20 0 R] /Count 2 >>".to_vec(),
    );
    let bytes = with_table(&b.objects, b.root);
    assert_eq!(ranged(&bytes, 0).await.0, None);
    assert_eq!(ranged(&bytes, 1).await.0, None);
    // A kid that is a stream.
    let mut b = book(&[Kind::Jpeg, Kind::Jpeg]);
    b.objects.insert(10, stream("/Type /Page", b"x"));
    let bytes = with_table(&b.objects, b.root);
    assert_eq!(ranged(&bytes, 1).await.0, None);
    // A type by reference.
    let mut b = book(&[Kind::Jpeg]);
    b.objects.insert(9, b"/Page".to_vec());
    let page = String::from_utf8(b.objects[&10].clone()).unwrap();
    b.objects
        .insert(10, page.replace("/Type /Page", "/Type 9 0 R").into_bytes());
    let bytes = with_table(&b.objects, b.root);
    assert_eq!(ranged(&bytes, 0).await.0, None);
}

#[tokio::test]
async fn a_number_or_an_index_out_of_the_way_is_left_to_the_whole_file() {
    let b = book(&[Kind::Jpeg]);
    let mut big = b.objects.clone();
    big.insert((1 << 24) + 1, b"null".to_vec());
    assert_eq!(ranged(&with_table(&big, b.root), 0).await.0, None);
    let bytes = with_streams(&b.objects, b.root, &[1, 2, 10]);
    let at = bytes.windows(10).rposition(|w| w == b"/Type /XRe").unwrap();
    let mut odd = bytes.clone();
    odd.splice(at..at, b"/Index 7 0 R ".iter().copied());
    assert_eq!(ranged(&odd, 0).await.0, None, "an index by reference");
    assert!(ranged(&bytes, 0).await.0.is_some());
}

#[tokio::test]
async fn a_tree_node_passes_on_a_real_as_a_real() {
    // A rotation written as a real: hayro takes 360.0 as 360, no turn.
    let mut b = book(&[Kind::Jpeg]);
    b.objects.insert(
        2,
        b"<< /Type /Pages /Kids [10 0 R] /Count 1 /Rotate 360.0 /MediaBox [0.0 0 16.0 16] >>"
            .to_vec(),
    );
    let bytes = with_table(&b.objects, b.root);
    agrees(&bytes, &[true]).await;
}

#[tokio::test]
async fn a_file_cut_short_or_refused_or_too_dear_is_left_to_the_whole_file() {
    let b = book(&[Kind::Jpeg]);
    let bytes = with_table(&b.objects, b.root);
    // Cut before its cross-reference: no startxref to follow.
    let cut = bytes[..bytes.len() - 200].to_vec();
    assert_eq!(ranged(&cut, 0).await.0, None);
    // Cut inside the filler: the offsets point past the end.
    let cut = bytes[..FILLER].to_vec();
    assert_eq!(ranged(&cut, 0).await.0, None);
    // Ranges refused.
    let mut mem = Mem::new(bytes.clone());
    mem.refuse = true;
    assert_eq!(range::page_jpeg(&mem, 0, range::BUDGET).await, None);
    // More bytes than the bound.
    let mem = Mem::new(bytes.clone());
    assert_eq!(range::page_jpeg(&mem, 0, 2048).await, None);
    assert!(mem.served.load(Ordering::Relaxed) <= 4096 + 2048);
}

#[tokio::test]
async fn a_small_file_is_left_whole_after_one_read() {
    let b = book(&[Kind::Jpeg]);
    let mut objects = b.objects.clone();
    objects.remove(&13);
    let bytes = with_table(&objects, b.root);
    assert!(bytes.len() < range::SMALLEST as usize);
    let (got, mem) = ranged(&bytes, 0).await;
    assert_eq!(got, None);
    assert_eq!(mem.reads.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn an_encrypted_file_is_left_to_the_whole_file() {
    let b = book(&[Kind::Jpeg]);
    let mut bytes = with_table(&b.objects, b.root);
    let at = bytes.windows(7).rposition(|w| w == b"/Root 1").unwrap();
    bytes.splice(at..at, b"/Encrypt 5 0 R ".iter().copied());
    assert_eq!(ranged(&bytes, 0).await.0, None);
}

#[tokio::test]
async fn a_file_of_just_the_smallest_size_is_read_by_range() {
    let b = book(&[Kind::Jpeg]);
    let mut objects = b.objects.clone();
    let bytes = with_table(&objects, b.root);
    // The filler made just long enough; its length's digits stay as many.
    let filler = range::SMALLEST as usize - (bytes.len() - FILLER);
    objects.insert(13, stream("", &vec![7u8; filler]));
    let bytes = with_table(&objects, b.root);
    assert_eq!(bytes.len() as u64, range::SMALLEST);
    assert_eq!(
        ranged(&bytes, 0).await.0.as_deref(),
        Some(b.jpegs[0].as_slice())
    );
}

#[tokio::test]
async fn a_tail_is_taken_whole_but_not_past_the_file() {
    let b = book(&[Kind::Jpeg]);
    let bytes = with_table(&b.objects, b.root);
    let mut mem = Mem::new(bytes.clone());
    mem.tail_whole = true;
    let got = range::page_jpeg(&mem, 0, u64::MAX).await;
    assert_eq!(
        got.as_deref(),
        Some(b.jpegs[0].as_slice()),
        "the whole file as its tail"
    );
    let mut mem = Mem::new(bytes);
    mem.tail_over = true;
    assert_eq!(
        range::page_jpeg(&mem, 0, u64::MAX).await,
        None,
        "more than the file"
    );
}

#[tokio::test]
async fn the_bound_is_every_byte_read_and_no_more() {
    let b = book(&[Kind::Jpeg]);
    let bytes = with_table(&b.objects, b.root);
    let (got, mem) = ranged(&bytes, 0).await;
    assert!(got.is_some());
    let spent = mem.served.load(Ordering::Relaxed);
    let mem = Mem::new(bytes.clone());
    assert!(
        range::page_jpeg(&mem, 0, spent).await.is_some(),
        "just enough"
    );
    let mem = Mem::new(bytes);
    assert_eq!(
        range::page_jpeg(&mem, 0, spent - 1).await,
        None,
        "a byte short"
    );
}

#[tokio::test]
async fn a_range_answered_a_byte_short_is_not_taken() {
    let b = book(&[Kind::Jpeg]);
    let mut mem = Mem::new(with_table(&b.objects, b.root));
    mem.short = true;
    assert_eq!(range::page_jpeg(&mem, 0, u64::MAX).await, None);
}

#[tokio::test]
async fn a_cross_reference_bigger_than_the_first_read_is_read_in_full() {
    // Four thousand more objects: a table of over 100 KB.
    let b = book(&[Kind::Jpeg]);
    let mut objects = b.objects.clone();
    for n in 100..4100 {
        objects.insert(n, b"null".to_vec());
    }
    let bytes = with_table(&objects, b.root);
    assert_eq!(
        ranged(&bytes, 0).await.0.as_deref(),
        Some(b.jpegs[0].as_slice())
    );
}

#[tokio::test]
async fn a_cross_reference_that_never_ends_is_given_up_at_its_bound() {
    // A table of entries that runs on for 30 MB, its trailer never come.
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let at = bytes.len();
    bytes.extend_from_slice(b"xref\n0 9000000\n");
    let entry = b"0000000009 00000 n \n";
    while bytes.len() < 30 << 20 {
        bytes.extend_from_slice(entry);
    }
    bytes.extend_from_slice(format!("startxref\n{at}\n%%EOF\n").as_bytes());
    let mem = Mem::new(bytes);
    assert_eq!(range::page_jpeg(&mem, 0, u64::MAX).await, None);
    let served = mem.served.load(Ordering::Relaxed);
    assert!(served < 24 << 20, "{served} bytes");
}

#[tokio::test]
async fn a_prev_chain_is_followed_to_its_sixty_fourth_section_not_round_a_loop() {
    let b = book(&[Kind::Jpeg]);
    let mut bytes = with_table(&b.objects, b.root);
    // 63 updates, each of one object: 64 sections.
    for _ in 0..63 {
        let prev = range_startxref(&bytes);
        let mut one = BTreeMap::new();
        one.insert(2, b.objects[&2].clone());
        let offsets = write_objects(&mut bytes, &one);
        table(&mut bytes, &offsets, b.root, Some(prev));
    }
    assert_eq!(
        ranged(&bytes, 0).await.0.as_deref(),
        Some(b.jpegs[0].as_slice())
    );
    // One more is too many.
    let prev = range_startxref(&bytes);
    let mut one = BTreeMap::new();
    one.insert(2, b.objects[&2].clone());
    let offsets = write_objects(&mut bytes, &one);
    table(&mut bytes, &offsets, b.root, Some(prev));
    assert_eq!(ranged(&bytes, 0).await.0, None);
    // A section whose /Prev is itself.
    let mut bytes = with_table(&b.objects, b.root);
    let at = range_startxref(&bytes);
    let trailer = bytes.windows(7).rposition(|w| w == b"/Root 1").unwrap();
    bytes.splice(trailer..trailer, format!("/Prev {at} ").bytes());
    let mem = Mem::new(bytes);
    assert_eq!(range::page_jpeg(&mem, 0, range::BUDGET).await, None);
    assert!(
        mem.reads.load(Ordering::Relaxed) < 5,
        "read once, not round and round"
    );
}

#[tokio::test]
async fn an_object_numbered_at_the_limit_is_taken() {
    let b = book(&[Kind::Jpeg]);
    let mut objects = b.objects.clone();
    objects.insert(1 << 24, b"null".to_vec());
    let bytes = with_table(&objects, b.root);
    assert_eq!(
        ranged(&bytes, 0).await.0.as_deref(),
        Some(b.jpegs[0].as_slice())
    );
}

#[tokio::test]
async fn only_the_kids_up_to_the_page_are_read_and_those_at_once() {
    let b = book(&[Kind::Jpeg, Kind::Jpeg, Kind::Jpeg]);
    let bytes = with_table(&b.objects, b.root);
    let (pages, last) = (offset_of(&bytes, 10), offset_of(&bytes, 30));
    let second = offset_of(&bytes, 20);
    let (_, mem) = ranged(&bytes, 0).await;
    assert!(mem.starts().contains(&pages));
    assert!(
        !mem.starts().contains(&second),
        "page 1 not read for page 0"
    );
    let (got, mem) = ranged(&bytes, 1).await;
    assert_eq!(got.as_deref(), Some(b.jpegs[1].as_slice()));
    assert!(!mem.starts().contains(&last), "page 2 not read for page 1");
    assert!(mem.overlapped(pages, second), "pages 0 and 1 read at once");
}

#[tokio::test]
async fn an_object_stream_is_read_once_for_all_it_holds() {
    let b = book(&[Kind::Jpeg, Kind::Jpeg, Kind::Jpeg, Kind::Jpeg]);
    // The page dicts packed; the catalog and the tree not.
    let bytes = with_streams(&b.objects, b.root, &[10, 20, 30, 40]);
    // Objects 1 to 42: the object stream is 43, the cross-reference 44.
    let packed = offset_of(&bytes, 43);
    let (got, mem) = ranged(&bytes, 3).await;
    assert_eq!(got.as_deref(), Some(b.jpegs[3].as_slice()));
    let reads = mem.starts().iter().filter(|&&s| s == packed).count();
    assert_eq!(reads, 1);
}

#[tokio::test]
async fn a_root_by_another_generation_is_left_to_the_whole_file() {
    let mut b = book(&[Kind::Jpeg]);
    b.objects
        .insert(1, b"<< /Type /Catalog /Pages 2 1 R >>".to_vec());
    assert_eq!(ranged(&with_table(&b.objects, b.root), 0).await.0, None);
}

#[tokio::test]
async fn an_object_of_a_later_generation_keeps_it() {
    let b = book(&[Kind::Jpeg]);
    let bytes = with_table(&b.objects, b.root);
    let image = offset_of(&bytes, 11);
    // Same lengths: the offsets stay.
    let mut bytes = bytes;
    let swap = |bytes: &mut Vec<u8>, from: &[u8], to: &[u8]| {
        let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
        bytes[at..at + to.len()].copy_from_slice(to);
    };
    swap(&mut bytes, b"/Im0 11 0 R", b"/Im0 11 1 R");
    swap(&mut bytes, b"\n11 0 obj", b"\n11 1 obj");
    let entry = format!("11 1\n{image:010} 00000 n");
    swap(
        &mut bytes,
        entry.as_bytes(),
        format!("11 1\n{image:010} 00001 n").as_bytes(),
    );
    agrees(&bytes, &[true]).await;
}

#[tokio::test]
async fn resources_by_reference_are_followed() {
    let mut b = book(&[Kind::Jpeg]);
    b.objects.insert(
        10,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources 15 0 R /Contents 12 0 R >>"
            .to_vec(),
    );
    b.objects
        .insert(15, b"<< /XObject << /Im0 11 0 R >> >>".to_vec());
    let bytes = with_table(&b.objects, b.root);
    assert_eq!(
        ranged(&bytes, 0).await.0.as_deref(),
        Some(b.jpegs[0].as_slice())
    );
}
