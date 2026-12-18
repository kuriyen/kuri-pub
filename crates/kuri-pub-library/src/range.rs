//! A page of a PDF fetched by range (docs/library.md, "Pages").
//!
//! A scan is tens to hundreds of MB, and its first page used to wait for
//! the whole file. Most of its pages are each one JPEG, a few MB. So the
//! bridge first reads the file by range from its end:
//!
//! 1. the tail, for `startxref`;
//! 2. the cross-reference: tables or streams, `/Prev` chains, and the
//!    object streams their entries point into;
//! 3. the page tree, kid by kid, down to the page, counting pages as hayro
//!    counts them;
//! 4. the objects the page uses: its contents, its resources, its image.
//!
//! Those objects, under a page tree that passes on what the original one
//! did along the way, make a PDF of that one page. [`crate::pdf`] decides on
//! it, as on the whole file, whether the page is one JPEG; if so, that JPEG
//! is the answer.
//!
//! Anything else gives `None`, and the caller fetches the whole file as
//! before: a page that is not one JPEG, a file this reader does not follow
//! (encrypted, a hybrid cross-reference, an object not where its entry
//! says), a source that does not answer by range, or more bytes than the
//! bound. Nothing is kept: the ranges stay in memory and are dropped.
//!
//! The decoding (Flate, predictors) and the reading of objects are
//! hayro-syntax's. This module only finds where things are.
//!
//! What it saves is the bridge's own fetch of the whole file, and the room
//! to keep it. Kavita itself still copies the whole file into its own cache
//! on the first request for any of it, so the first page of a book Kavita
//! has not opened lately waits for that copy either way, unless the source
//! is the library's own mount ([`crate::disk`]). From there, a page that
//! is not one JPEG is drawn from the one-page PDF ([`one_page`]) too.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::stream::{self, StreamExt};
use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Object, ObjectIdentifier, Stream};
use hayro::hayro_syntax::reader::{Reader, ReaderExt};

use crate::pdf;

/// The most bytes read by range for one page; past it, the whole file.
pub const BUDGET: u64 = 32 << 20;

/// Files smaller than this are fetched whole: the range path would save
/// little and cost a round trip.
pub const SMALLEST: u64 = 16 << 20;

/// The largest object number taken; PDF readers stop at 8,388,607.
const MAX_NUMBER: u32 = 1 << 24;

/// How many objects are fetched at once.
const AT_ONCE: usize = 8;

/// How much of the file's end is read first.
const TAIL: u64 = 4096;

/// The largest cross-reference section read.
const MAX_SECTION: u64 = 8 << 20;

/// What a source is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Bytes `start..end`.
    Bytes(u64, u64),
    /// The last so many bytes.
    Last(u64),
}

/// What a source answered: the bytes, and the size of the whole file.
#[derive(Debug, Clone)]
pub struct Got {
    pub bytes: Vec<u8>,
    pub total: u64,
}

/// A file read by range.
pub trait Source: Sync {
    /// The bytes asked for, or `None` if they cannot be had by range.
    fn read(&self, want: Want) -> impl Future<Output = Option<Got>> + Send;
}

/// The JPEG page `index` (from 0) is, read by range from `source`, if the
/// page is one JPEG and this reader follows the file; `None` otherwise.
pub async fn page_jpeg<S: Source>(source: &S, index: u32, budget: u64) -> Option<Vec<u8>> {
    let mini = one_page(source, index, budget, SMALLEST).await?;
    pdf::page_jpeg_of(mini.into(), 0)
}

/// Page `index` (from 0), read by range from `source`, as a PDF of that one
/// page, if this reader follows the file and it is `smallest` bytes or
/// more; `None` otherwise. The page is drawn from it as from the whole.
pub async fn one_page<S: Source>(
    source: &S,
    index: u32,
    budget: u64,
    smallest: u64,
) -> Option<Vec<u8>> {
    let tail = source.read(Want::Last(TAIL)).await?;
    let total = tail.total;
    if total < smallest || tail.bytes.is_empty() || tail.bytes.len() as u64 > total {
        return None;
    }
    let file = File {
        source,
        total,
        budget,
        spent: AtomicU64::new(tail.bytes.len() as u64),
        entries: HashMap::new(),
        bounds: Vec::new(),
        bodies: Mutex::new(HashMap::new()),
        streams: Mutex::new(HashMap::new()),
    };
    let start = startxref(&tail.bytes)?;
    let mut file = file;
    let trailer = file.cross_reference(start).await?;
    let found = file.find_page(trailer.root, index).await?;
    let wanted = file.closure(&found).await?;
    file.one_page_pdf(&found, &wanted)
}

/// Where an object is, by the cross-reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Free,
    At { offset: u64, generation: u16 },
    In { stream: u32, index: u32 },
}

struct Trailer {
    root: (u32, u16),
}

/// A page found in the tree: its dict's bytes, its number if it has one,
/// and the page tree nodes above it, root first, as the bytes of the keys
/// they pass on.
struct Found {
    page: Vec<u8>,
    number: Option<(u32, u16)>,
    above: Vec<Vec<u8>>,
}

struct File<'s, S> {
    source: &'s S,
    total: u64,
    budget: u64,
    spent: AtomicU64,
    entries: HashMap<u32, Entry>,
    /// Every offset the cross-reference gives, sorted, and the file's end:
    /// an object ends before the next one starts.
    bounds: Vec<u64>,
    /// Objects read, by number: their bytes between `obj` and `endobj`.
    bodies: Mutex<HashMap<u32, Arc<Vec<u8>>>>,
    /// Object streams decoded, by number: their objects' bytes, by number.
    streams: Mutex<HashMap<u32, Arc<Objects>>>,
}

impl<S: Source> File<'_, S> {
    /// Bytes `start..end`, counted against the budget.
    async fn bytes(&self, start: u64, end: u64) -> Option<Vec<u8>> {
        let n = end.checked_sub(start).filter(|&n| n > 0)?;
        if end > self.total {
            return None;
        }
        let before = self.spent.fetch_add(n, Ordering::Relaxed);
        if before + n > self.budget {
            return None;
        }
        let got = self.source.read(Want::Bytes(start, end)).await?;
        (got.total == self.total && got.bytes.len() as u64 == n).then_some(got.bytes)
    }

    /// Reads the cross-reference from `start` back along `/Prev`, the newest
    /// entry for each object winning; the newest trailer.
    async fn cross_reference(&mut self, start: u64) -> Option<Trailer> {
        let mut newest = None;
        let mut next = Some(start);
        let mut seen = HashSet::new();
        // Every offset any section gives, those an update replaced too: an
        // object an update replaced is still where it was, and ends the one
        // before it.
        let mut bounds = vec![self.total];
        while let Some(at) = next {
            if !seen.insert(at) || seen.len() > 64 {
                return None;
            }
            bounds.push(at);
            let section = self.section(at).await?;
            for (number, entry) in section.entries {
                // Room above every number for the page tree made here.
                if number > MAX_NUMBER {
                    return None;
                }
                if let Entry::At { offset, .. } = entry {
                    bounds.push(offset);
                }
                self.entries.entry(number).or_insert(entry);
            }
            if newest.is_none() {
                newest = Some(section.root?);
            }
            next = section.prev;
        }
        bounds.sort_unstable();
        bounds.dedup();
        self.bounds = bounds;
        Some(Trailer { root: newest? })
    }

    /// One cross-reference section at `at`, read in growing pieces until it
    /// is whole.
    async fn section(&self, at: u64) -> Option<Section> {
        let mut size = 64 << 10;
        loop {
            let end = self.total.min(at.checked_add(size)?);
            let bytes = self.bytes(at, end).await?;
            match read_section(&bytes, end == self.total) {
                Read::Done(section) => return Some(section),
                Read::Short if end < self.total && size < MAX_SECTION => size *= 4,
                _ => return None,
            }
        }
    }

    /// The end of the object at `offset`: the next offset the
    /// cross-reference gives.
    fn end_of(&self, offset: u64) -> Option<u64> {
        let i = self.bounds.partition_point(|&b| b <= offset);
        self.bounds.get(i).copied()
    }

    /// The bytes of object `number`, between `obj` and `endobj`; `None` if
    /// it is free or missing (for the page tree, a kid hayro skips).
    async fn body(&self, number: u32) -> Option<Option<Arc<Vec<u8>>>> {
        if let Some(body) = self.bodies.lock().expect("bodies").get(&number) {
            return Some(Some(body.clone()));
        }
        let body = match self.entries.get(&number) {
            None | Some(Entry::Free) => return Some(None),
            Some(&Entry::At { offset, generation }) => {
                let end = self.end_of(offset)?;
                let bytes = self.bytes(offset, end).await?;
                object_body(&bytes, number, generation)?
            }
            Some(&Entry::In { stream, .. }) => {
                let objects = self.object_stream(stream).await?;
                objects.get(&number)?.clone()
            }
        };
        let body = Arc::new(body);
        self.bodies
            .lock()
            .expect("bodies")
            .insert(number, body.clone());
        Some(Some(body))
    }

    /// The objects of object stream `number`, by number.
    async fn object_stream(&self, number: u32) -> Option<Arc<Objects>> {
        if let Some(objects) = self.streams.lock().expect("streams").get(&number) {
            return Some(objects.clone());
        }
        let Some(&Entry::At { offset, generation }) = self.entries.get(&number) else {
            return None;
        };
        let end = self.end_of(offset)?;
        let bytes = self.bytes(offset, end).await?;
        let body = object_body(&bytes, number, generation)?;
        let objects = Arc::new(unpack_object_stream(number, generation, &body)?);
        self.streams
            .lock()
            .expect("streams")
            .insert(number, objects.clone());
        Some(objects)
    }

    /// Reads, at most [`AT_ONCE`] at a time, the objects not yet read.
    async fn read_all(&self, numbers: &[u32]) -> Option<()> {
        // Object streams first, each once.
        let mut streams: Vec<u32> = numbers
            .iter()
            .filter_map(|n| match self.entries.get(n) {
                Some(Entry::In { stream, .. }) => Some(*stream),
                _ => None,
            })
            .collect();
        streams.sort_unstable();
        streams.dedup();
        let read: Vec<Option<_>> = stream::iter(streams)
            .map(|s| self.object_stream(s))
            .buffered(AT_ONCE)
            .collect()
            .await;
        read.into_iter().collect::<Option<Vec<_>>>()?;
        let read: Vec<Option<_>> = stream::iter(numbers.to_vec())
            .map(|n| self.body(n))
            .buffered(AT_ONCE)
            .collect()
            .await;
        read.into_iter().collect::<Option<Vec<_>>>().map(drop)
    }

    /// Page `index` as hayro counts pages: depth first, kids in order, a
    /// kid seen before skipped, a kid that is no object skipped, a kid of
    /// type `/Pages` a subtree (skipped if it has no `/Kids`), any other
    /// dict a page.
    async fn find_page(&self, root: (u32, u16), index: u32) -> Option<Found> {
        if !self.same_generation(root.0, root.1) {
            return None;
        }
        let catalog = self.body(root.0).await??;
        let pages = match dict_of(&catalog)?.get_raw::<Object>(b"Pages")? {
            MaybeRef::Ref(r) if self.same_generation(r.obj_number, generation(r.gen_number)) => {
                r.obj_number
            }
            _ => return None,
        };
        let mut seen = HashSet::new();
        seen.insert(pages);
        let top = self.body(pages).await??;
        let top = dict_of(&top)?.data().to_vec();
        let mut stack = vec![Frame {
            kids: self.kids(&top).await?,
            next: 0,
            passed: passed_on(&top)?,
        }];
        let mut count = 0u32;
        while let Some(frame) = stack.last_mut() {
            let Some(kid) = frame.kids.get(frame.next).cloned() else {
                stack.pop();
                continue;
            };
            frame.next += 1;
            // Read ahead the kids this frame may still need.
            let ahead: Vec<u32> = frame.kids[frame.next - 1..]
                .iter()
                .take((index - count) as usize + 1)
                .filter_map(|k| match k {
                    Kid::Ref(n, _) => Some(*n),
                    Kid::Inline(_) => None,
                })
                .collect();
            self.read_all(&ahead).await?;
            let (bytes, number) = match kid {
                Kid::Ref(n, g) => {
                    if !seen.insert(n) {
                        continue;
                    }
                    if !self.same_generation(n, g) {
                        return None;
                    }
                    match self.body(n).await? {
                        Some(body) => (body, Some((n, g))),
                        None => continue,
                    }
                }
                Kid::Inline(bytes) => (Arc::new(bytes), None),
            };
            // hayro reads a kid as a dict, or skips it.
            let Some((data, kind, kids_by_ref, stream)) = kid_dict(&bytes) else {
                continue;
            };
            // A stream where a dict is looked for may be read otherwise by
            // hayro.
            if stream {
                return None;
            }
            let kind = kind?;
            if kind.as_deref() == Some(b"Pages".as_slice()) {
                // hayro skips a /Pages node without kids.
                let Some(kids) = self.kids(&data).await else {
                    if kids_by_ref {
                        return None;
                    }
                    continue;
                };
                stack.push(Frame {
                    kids,
                    next: 0,
                    passed: passed_on(&data)?,
                });
                continue;
            }
            if count == index {
                return Some(Found {
                    page: data,
                    number,
                    above: stack.iter().map(|f| f.passed.clone()).collect(),
                });
            }
            count += 1;
        }
        None
    }

    /// Whether a reference's generation is its object's, or the object is
    /// none: one that is not may be read otherwise by hayro.
    fn same_generation(&self, number: u32, generation: u16) -> bool {
        match self.entries.get(&number) {
            Some(Entry::At { generation: g, .. }) => *g == generation,
            Some(Entry::In { .. }) => generation == 0,
            Some(Entry::Free) | None => true,
        }
    }

    /// A page tree node's kids; `None` if it has none hayro reads.
    async fn kids(&self, node: &[u8]) -> Option<Vec<Kid>> {
        let (inline, by_ref) = match dict_of(node)?.get_raw::<Object>(b"Kids")? {
            MaybeRef::NotRef(Object::Array(a)) => (Some(a.data().to_vec()), None),
            MaybeRef::NotRef(_) => return None,
            MaybeRef::Ref(r) => (None, Some(r.obj_number)),
        };
        let array = match (inline, by_ref) {
            (Some(a), _) => a,
            (None, Some(n)) => {
                let body = self.body(n).await??;
                let mut reader = Reader::new(&body);
                reader.skip_white_spaces_and_comments();
                reader.read_without_context::<Array>()?.data().to_vec()
            }
            (None, None) => return None,
        };
        let wrapped = [b"[".as_slice(), &array, b"]"].concat();
        let mut reader = Reader::new(&wrapped);
        let array = reader.read_without_context::<Array>()?;
        let kids = array
            .raw_iter()
            .map(|kid| match kid {
                MaybeRef::Ref(r) => Kid::Ref(r.obj_number, generation(r.gen_number)),
                MaybeRef::NotRef(Object::Dict(d)) => Kid::Inline(d.data().to_vec()),
                MaybeRef::NotRef(_) => Kid::Inline(Vec::new()),
            })
            .collect();
        Some(kids)
    }

    /// Every object the page and what is passed on to it refer to, read:
    /// all but the page tree around it and what a page refers to and is
    /// not drawn from.
    async fn closure(&self, found: &Found) -> Option<Vec<u32>> {
        let mut wanted = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Vec::new();
        refs_of_page(&found.page, &mut next)?;
        for passed in &found.above {
            refs_in(passed, &mut next)?;
        }
        if let Some((n, _)) = found.number {
            seen.insert(n);
            wanted.push(n);
        }
        while !next.is_empty() {
            let now: Vec<u32> = next.drain(..).filter(|n| seen.insert(*n)).collect();
            self.read_all(&now).await?;
            for n in now {
                let Some(body) = self.body(n).await? else {
                    continue;
                };
                wanted.push(n);
                refs_in_object(&body, &mut next)?;
            }
        }
        Some(wanted)
    }

    /// A PDF of the one page: the objects it uses, under a page tree that
    /// passes on what the original passed on along the way.
    fn one_page_pdf(&self, found: &Found, wanted: &[u32]) -> Option<Vec<u8>> {
        let bodies = self.bodies.lock().expect("bodies");
        let mut objects: BTreeMap<u32, (u16, Vec<u8>)> = BTreeMap::new();
        for n in wanted {
            let generation = match self.entries.get(n)? {
                Entry::At { generation, .. } => *generation,
                _ => 0,
            };
            objects.insert(*n, (generation, bodies.get(n)?.as_ref().clone()));
        }
        // Above every number the file has, so that no reference the page
        // keeps and is not followed finds one of these.
        let mut free = self.entries.keys().max().map_or(1, |n| n + 1).max(1);
        let mut take = || {
            free += 1;
            free - 1
        };
        let page = match found.number {
            Some((n, g)) => (n, g),
            None => {
                let n = take();
                objects.insert(n, (0, found.page.clone()));
                (n, 0)
            }
        };
        let catalog = take();
        let nodes: Vec<u32> = found.above.iter().map(|_| take()).collect();
        for (i, passed) in found.above.iter().enumerate() {
            let kid = match nodes.get(i + 1) {
                Some(n) => format!("{n} 0 R"),
                None => format!("{} {} R", page.0, page.1),
            };
            let mut body = format!("<< /Type /Pages /Count 1 /Kids [{kid}] ").into_bytes();
            body.extend_from_slice(passed);
            body.extend_from_slice(b" >>");
            objects.insert(nodes[i], (0, body));
        }
        objects.insert(
            catalog,
            (
                0,
                format!("<< /Type /Catalog /Pages {} 0 R >>", nodes.first()?).into_bytes(),
            ),
        );
        Some(write_pdf(&objects, catalog))
    }
}

#[derive(Clone)]
enum Kid {
    Ref(u32, u16),
    Inline(Vec<u8>),
}

struct Frame {
    kids: Vec<Kid>,
    next: usize,
    passed: Vec<u8>,
}

/// The keys a page tree node passes on to the pages under it, as hayro
/// reads them, written out again: `/MediaBox`, `/CropBox`, `/Rotate` and
/// `/Resources`.
fn passed_on(node: &[u8]) -> Option<Vec<u8>> {
    let dict = dict_of(node)?;
    let mut out = Vec::new();
    for key in ["MediaBox", "CropBox", "Rotate", "Resources"] {
        let Some(value) = dict.get_raw::<Object>(key.as_bytes()) else {
            continue;
        };
        out.extend_from_slice(format!(" /{key} ").as_bytes());
        match value {
            MaybeRef::Ref(r) => {
                out.extend_from_slice(format!("{} {} R", r.obj_number, r.gen_number).as_bytes())
            }
            MaybeRef::NotRef(Object::Array(a)) => {
                out.push(b'[');
                out.extend_from_slice(a.data());
                out.push(b']');
            }
            MaybeRef::NotRef(Object::Dict(d)) => out.extend_from_slice(d.data()),
            // As hayro writes it: an integer as one, a real as a real, so
            // that it reads back the same.
            MaybeRef::NotRef(Object::Number(n)) => {
                let written = n.to_string();
                if !written
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b"+-.".contains(&b))
                {
                    return None;
                }
                out.extend_from_slice(written.as_bytes());
            }
            // A value hayro would not take as one of these: passed on as
            // nothing, as hayro passes it on.
            MaybeRef::NotRef(_) => out.extend_from_slice(b"null"),
        }
    }
    Some(out)
}

/// The keys of a page dict not followed: the tree around it, and what a
/// page refers to that is not drawn.
const NOT_FOLLOWED: &[&[u8]] = &[
    b"Parent",
    b"Annots",
    b"Thumb",
    b"B",
    b"PieceInfo",
    b"Metadata",
    b"StructParents",
];

fn refs_of_page(page: &[u8], out: &mut Vec<u32>) -> Option<()> {
    let dict = dict_of(page)?;
    for (key, value) in dict.entries() {
        if NOT_FOLLOWED.contains(&key.as_ref()) {
            continue;
        }
        refs_of(value, out);
    }
    Some(())
}

/// The objects referred to in bytes of keys and values.
fn refs_in(bytes: &[u8], out: &mut Vec<u32>) -> Option<()> {
    let wrapped = [b"<<".as_slice(), bytes, b">>"].concat();
    let dict = dict_of(&wrapped)?;
    for (_, value) in dict.entries() {
        refs_of(value, out);
    }
    Some(())
}

/// The objects an object refers to; for a stream, its dict's. A `/Parent`
/// is not followed.
fn refs_in_object(body: &[u8], out: &mut Vec<u32>) -> Option<()> {
    // A dict, or a stream's dict: the stream itself is not read here.
    if let Some(dict) = dict_of(body) {
        for (key, value) in dict.entries() {
            if key.as_ref() != b"Parent" {
                refs_of(value, out);
            }
        }
        return Some(());
    }
    let mut reader = Reader::new(body);
    reader.skip_white_spaces_and_comments();
    let object = reader.read_without_context::<Object>()?;
    refs_of(MaybeRef::NotRef(object), out);
    Some(())
}

fn refs_of(value: MaybeRef<Object<'_>>, out: &mut Vec<u32>) {
    match value {
        MaybeRef::Ref(r) => out.push(r.obj_number),
        MaybeRef::NotRef(Object::Dict(d)) => {
            for (key, value) in d.entries() {
                if key.as_ref() != b"Parent" {
                    refs_of(value, out);
                }
            }
        }
        MaybeRef::NotRef(Object::Array(a)) => {
            for item in a.raw_iter() {
                refs_of(item, out);
            }
        }
        // A stream is read by its dict, in refs_in_object.
        MaybeRef::NotRef(_) => {}
    }
}

/// A kid's dict as hayro reads it: its bytes, its `/Type` (`None` if this
/// reader cannot tell it as hayro would: a type by reference), whether its
/// `/Kids` are by reference, and whether it is a stream's.
type KidDict = (Vec<u8>, Option<Option<Vec<u8>>>, bool, bool);

fn kid_dict(bytes: &[u8]) -> Option<KidDict> {
    let dict = dict_of(bytes)?;
    let kind = match dict.get_raw::<Object>(b"Type") {
        Some(MaybeRef::Ref(_)) => None,
        Some(MaybeRef::NotRef(Object::Name(n))) => Some(Some(n.as_ref().to_vec())),
        _ => Some(None),
    };
    let kids_by_ref = matches!(dict.get_raw::<Object>(b"Kids"), Some(MaybeRef::Ref(_)));
    let mut at = 0;
    skip_space(bytes, &mut at);
    at += dict.data().len();
    skip_space(bytes, &mut at);
    let stream = bytes
        .get(at..)
        .is_some_and(|rest| rest.starts_with(b"stream"));
    Some((dict.data().to_vec(), kind, kids_by_ref, stream))
}

fn dict_of(bytes: &[u8]) -> Option<Dict<'_>> {
    let mut reader = Reader::new(bytes);
    reader.skip_white_spaces_and_comments();
    reader.read_without_context::<Dict>()
}

fn generation(g: i32) -> u16 {
    u16::try_from(g).unwrap_or(u16::MAX)
}

/// A whole PDF of `objects`, catalog `root`.
fn write_pdf(objects: &BTreeMap<u32, (u16, Vec<u8>)>, root: u32) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (n, (g, body)) in objects {
        offsets.push((*n, *g, out.len()));
        out.extend_from_slice(format!("{n} {g} obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \n");
    for (n, g, at) in &offsets {
        out.extend_from_slice(format!("{n} 1\n{at:010} {g:05} n \n").as_bytes());
    }
    let size = objects.keys().last().map_or(1, |n| n + 1);
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root {root} 0 R >>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

/// A stream object's data decoded by hayro, filters and predictors
/// applied: the object put alone in a PDF of its own.
fn decoded(number: u32, generation: u16, body: &[u8]) -> Option<Vec<u8>> {
    let mut objects = BTreeMap::new();
    objects.insert(number, (generation, body.to_vec()));
    let (catalog, pages, page) = (
        number.checked_add(1)?,
        number.checked_add(2)?,
        number.checked_add(3)?,
    );
    let catalog_body = format!("<< /Type /Catalog /Pages {pages} 0 R >>");
    let pages_body = format!("<< /Type /Pages /Count 1 /Kids [{page} 0 R] >>");
    objects.insert(catalog, (0, catalog_body.into_bytes()));
    objects.insert(pages, (0, pages_body.into_bytes()));
    objects.insert(page, (0, b"<< /Type /Page /MediaBox [0 0 1 1] >>".to_vec()));
    let pdf = Pdf::new(write_pdf(&objects, catalog)).ok()?;
    let stream = pdf
        .xref()
        .get::<Stream>(ObjectIdentifier::new(number, i32::from(generation)))?;
    stream.decoded().ok().map(|d| d.into_owned())
}

/// The bytes of object `number` between `obj` and `endobj`, from bytes
/// starting at its offset and ending before the next object's.
fn object_body(bytes: &[u8], number: u32, generation: u16) -> Option<Vec<u8>> {
    let mut at = 0;
    let n = int_at(bytes, &mut at)?;
    let g = int_at(bytes, &mut at)?;
    if n != u64::from(number) || g != u64::from(generation) {
        return None;
    }
    skip_space(bytes, &mut at);
    if !bytes[at..].starts_with(b"obj") {
        return None;
    }
    at += 3;
    let end = rfind(&bytes[at..], b"endobj")? + at;
    Some(bytes[at..end].to_vec())
}

/// The objects of an object stream, by number.
fn unpack_object_stream(
    number: u32,
    generation: u16,
    body: &[u8],
) -> Option<HashMap<u32, Vec<u8>>> {
    let dict = dict_of(body)?;
    if dict.get_raw::<Object>(b"Type").and_then(|t| match t {
        MaybeRef::NotRef(Object::Name(n)) => Some(n.as_ref() == b"ObjStm"),
        _ => None,
    }) != Some(true)
    {
        return None;
    }
    let count = direct_int(&dict, b"N")?;
    let first = usize::try_from(direct_int(&dict, b"First")?).ok()?;
    let data = decoded(number, generation, body)?;
    let header = data.get(..first)?;
    let mut at = 0;
    let mut pairs = Vec::new();
    for _ in 0..count {
        let n = u32::try_from(int_at(header, &mut at)?).ok()?;
        let offset = usize::try_from(int_at(header, &mut at)?).ok()?;
        pairs.push((n, first.checked_add(offset)?));
    }
    let mut objects = HashMap::new();
    for (i, &(n, start)) in pairs.iter().enumerate() {
        // Out of order, the slice is none.
        let end = pairs.get(i + 1).map_or(data.len(), |p| p.1);
        objects.insert(n, data.get(start..end)?.to_vec());
    }
    Some(objects)
}

fn direct_int(dict: &Dict<'_>, key: &[u8]) -> Option<u64> {
    match dict.get_raw::<Object>(key)? {
        MaybeRef::NotRef(Object::Number(n)) => {
            let v = n.as_f64();
            (v >= 0.0 && v.fract() == 0.0 && v < 1e15).then_some(v as u64)
        }
        _ => None,
    }
}

/// An object stream's objects: their bytes, by number.
type Objects = HashMap<u32, Vec<u8>>;

struct Section {
    entries: Vec<(u32, Entry)>,
    root: Option<(u32, u16)>,
    prev: Option<u64>,
}

enum Read {
    Done(Section),
    /// More bytes would be needed.
    Short,
    Bad,
}

/// A cross-reference section: a table and its trailer, or a stream.
fn read_section(bytes: &[u8], whole: bool) -> Read {
    let short = |r: Option<Read>| r.unwrap_or(if whole { Read::Bad } else { Read::Short });
    let mut at = 0;
    skip_space(bytes, &mut at);
    if bytes[at..].starts_with(b"xref") {
        short(read_table(bytes, at + 4))
    } else {
        short(read_stream_section(bytes))
    }
}

fn read_table(bytes: &[u8], mut at: usize) -> Option<Read> {
    let mut entries = Vec::new();
    loop {
        skip_space(bytes, &mut at);
        if bytes.get(at..)?.starts_with(b"trailer") {
            at += 7;
            break;
        }
        let first = int_at(bytes, &mut at)?;
        let count = int_at(bytes, &mut at)?;
        for i in 0..count {
            let offset = int_at(bytes, &mut at)?;
            let g = int_at(bytes, &mut at)?;
            skip_space(bytes, &mut at);
            let kind = *bytes.get(at)?;
            at += 1;
            let number = u32::try_from(first + i).ok()?;
            let entry = match kind {
                b'n' => Entry::At {
                    offset,
                    generation: u16::try_from(g).ok()?,
                },
                b'f' => Entry::Free,
                _ => return Some(Read::Bad),
            };
            entries.push((number, entry));
        }
    }
    let trailer = dict_of(bytes.get(at..)?)?;
    // A hybrid file: its stream's entries are not read here.
    if trailer.contains_key(b"XRefStm") || trailer.contains_key(b"Encrypt") {
        return Some(Read::Bad);
    }
    Some(Read::Done(Section {
        entries,
        root: root_of(&trailer),
        prev: direct_int(&trailer, b"Prev"),
    }))
}

fn read_stream_section(bytes: &[u8]) -> Option<Read> {
    let mut at = 0;
    let number = u32::try_from(int_at(bytes, &mut at)?).ok()?;
    let g = u16::try_from(int_at(bytes, &mut at)?).ok()?;
    skip_space(bytes, &mut at);
    if !bytes.get(at..)?.starts_with(b"obj") {
        return Some(Read::Bad);
    }
    let dict = dict_of(bytes.get(at + 3..)?)?;
    let is_xref = matches!(dict.get_raw::<Object>(b"Type"), Some(MaybeRef::NotRef(Object::Name(n))) if n.as_ref() == b"XRef");
    if !is_xref || dict.contains_key(b"Encrypt") {
        return Some(Read::Bad);
    }
    let length = match dict.get_raw::<Object>(b"Length") {
        Some(MaybeRef::NotRef(Object::Number(_))) => direct_int(&dict, b"Length")?,
        _ => return Some(Read::Bad),
    };
    // The object's bytes must hold the whole stream and its end.
    let data_at = find(bytes.get(at..)?, b"stream")? + at + 6;
    let end = data_at.checked_add(usize::try_from(length).ok()?)?;
    let tail = bytes.get(end..)?;
    let close = find(tail, b"endobj")? + end;
    let body_start = at + 3;
    let body = bytes.get(body_start..close)?;
    let data = decoded(number, g, body)?;
    let widths: Vec<u64> = int_array(&dict, b"W")?;
    if widths.len() != 3 || widths.iter().any(|&w| w > 8) {
        return Some(Read::Bad);
    }
    let size = direct_int(&dict, b"Size")?;
    let index = match dict.get_raw::<Object>(b"Index") {
        None => vec![0, size],
        Some(_) => match int_array(&dict, b"Index") {
            Some(index) => index,
            None => return Some(Read::Bad),
        },
    };
    if !index.len().is_multiple_of(2) {
        return Some(Read::Bad);
    }
    let row: usize = widths.iter().sum::<u64>() as usize;
    let mut entries = Vec::new();
    let mut rows = data.chunks_exact(row.max(1));
    for pair in index.chunks(2) {
        for i in 0..pair[1] {
            let Some(r) = rows.next() else {
                return Some(Read::Bad);
            };
            let (a, rest) = r.split_at(widths[0] as usize);
            let (b, c) = rest.split_at(widths[1] as usize);
            let kind = if widths[0] == 0 { 1 } else { be(a) };
            let number = u32::try_from(pair[0] + i).ok()?;
            let entry = match kind {
                1 => Entry::At {
                    offset: be(b),
                    generation: u16::try_from(be(c)).ok()?,
                },
                2 => Entry::In {
                    stream: u32::try_from(be(b)).ok()?,
                    index: u32::try_from(be(c)).ok()?,
                },
                // 0 is a free object; an entry of a kind to come is taken
                // as no object too.
                _ => Entry::Free,
            };
            entries.push((number, entry));
        }
    }
    Some(Read::Done(Section {
        entries,
        root: root_of(&dict),
        prev: direct_int(&dict, b"Prev"),
    }))
}

fn root_of(trailer: &Dict<'_>) -> Option<(u32, u16)> {
    match trailer.get_raw::<Object>(b"Root")? {
        MaybeRef::Ref(r) => Some((r.obj_number, generation(r.gen_number))),
        MaybeRef::NotRef(_) => None,
    }
}

fn int_array(dict: &Dict<'_>, key: &[u8]) -> Option<Vec<u64>> {
    let MaybeRef::NotRef(Object::Array(a)) = dict.get_raw::<Object>(key)? else {
        return None;
    };
    a.raw_iter()
        .map(|item| match item {
            MaybeRef::NotRef(Object::Number(n)) => {
                let v = n.as_f64();
                (v >= 0.0 && v.fract() == 0.0 && v < 1e15).then_some(v as u64)
            }
            _ => None,
        })
        .collect()
}

fn be(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |n, &b| (n << 8) | u64::from(b))
}

/// Where the last `startxref` points.
fn startxref(tail: &[u8]) -> Option<u64> {
    let mut at = rfind(tail, b"startxref")? + 9;
    int_at(tail, &mut at)
}

fn skip_space(bytes: &[u8], at: &mut usize) {
    while let Some(&b) = bytes.get(*at) {
        if b == b'%' {
            while let Some(&c) = bytes.get(*at) {
                if c == b'\n' || c == b'\r' {
                    break;
                }
                *at += 1;
            }
        } else if matches!(b, b' ' | b'\n' | b'\r' | b'\t' | b'\x0c' | b'\0') {
            *at += 1;
        } else {
            break;
        }
    }
}

/// A non-negative integer at `at`, after white space; moves past it.
fn int_at(bytes: &[u8], at: &mut usize) -> Option<u64> {
    skip_space(bytes, at);
    let start = *at;
    while bytes.get(*at).is_some_and(u8::is_ascii_digit) {
        *at += 1;
    }
    if *at == start || *at - start > 15 {
        return None;
    }
    std::str::from_utf8(&bytes[start..*at]).ok()?.parse().ok()
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_startxref_is_taken() {
        assert_eq!(
            startxref(b"startxref\n10\n%%EOF\nstartxref\r\n 1234\n%%EOF"),
            Some(1234)
        );
        assert_eq!(startxref(b"%%EOF"), None);
    }

    #[test]
    fn an_object_ends_at_its_last_endobj() {
        let bytes = b"12 0 obj\n<< /Length 6 >>\nstream\nendobj\nendstream\nendobj\n13 0 obj";
        let body = object_body(bytes, 12, 0).unwrap();
        assert!(body.ends_with(b"endstream\n"));
        assert_eq!(object_body(bytes, 11, 0), None, "another number");
        assert_eq!(object_body(bytes, 12, 1), None, "another generation");
    }

    #[test]
    fn a_table_with_a_hybrid_or_encrypted_trailer_is_not_read() {
        let table = b"xref\n0 2\n0000000000 65535 f \n0000000015 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R /XRefStm 99 >>\n";
        assert!(matches!(read_section(table, true), Read::Bad));
        let table = b"xref\n0 2\n0000000000 65535 f \n0000000015 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R /Encrypt 5 0 R >>\n";
        assert!(matches!(read_section(table, true), Read::Bad));
        let table = b"xref\n0 2\n0000000000 65535 f \n0000000015 00000 n \ntrailer\n<< /Size 2 /Root 7 0 R /Prev 7 >>\n";
        let Read::Done(s) = read_section(table, true) else {
            panic!("read")
        };
        assert_eq!(s.root, Some((7, 0)));
        assert_eq!(s.prev, Some(7));
        assert_eq!(
            s.entries[1],
            (
                1,
                Entry::At {
                    offset: 15,
                    generation: 0
                }
            )
        );
    }

    #[test]
    fn a_table_cut_short_asks_for_more() {
        let table = b"xref\n0 2\n0000000000 65535 f \n00000000";
        assert!(matches!(read_section(table, false), Read::Short));
        assert!(matches!(read_section(table, true), Read::Bad));
    }

    /// A cross-reference stream, uncompressed: `dict` added to its dict,
    /// `data` its rows.
    fn xref_stream(dict: &str, data: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "5 0 obj\n<< /Type /XRef /Root 7 0 R {dict} /Length {} >>\nstream\n",
            data.len()
        )
        .into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream\nendobj\n");
        out
    }

    #[test]
    fn a_stream_section_is_read_by_its_widths_and_index() {
        // Free, at 9 generation 0, in stream 5 at 2, of a kind to come.
        let rows = [0, 0, 255, 1, 9, 0, 2, 5, 2, 7, 1, 1];
        let Read::Done(s) = read_section(&xref_stream("/Size 4 /W [1 1 1]", &rows), true) else {
            panic!("read")
        };
        assert_eq!(s.root, Some((7, 0)));
        assert_eq!(
            s.entries,
            [
                (0, Entry::Free),
                (
                    1,
                    Entry::At {
                        offset: 9,
                        generation: 0
                    }
                ),
                (
                    2,
                    Entry::In {
                        stream: 5,
                        index: 2
                    }
                ),
                (3, Entry::Free),
            ]
        );
        let Read::Done(s) = read_section(
            &xref_stream("/Size 12 /W [1 1 1] /Index [10 2]", &rows[..6]),
            true,
        ) else {
            panic!("read")
        };
        assert_eq!(
            s.entries[1],
            (
                11,
                Entry::At {
                    offset: 9,
                    generation: 0
                }
            )
        );
        // Eight bytes wide is the most taken.
        let mut wide = vec![1];
        wide.extend_from_slice(&9u64.to_be_bytes());
        wide.push(0);
        let Read::Done(s) = read_section(&xref_stream("/Size 1 /W [1 8 1]", &wide), true) else {
            panic!("read")
        };
        assert_eq!(
            s.entries,
            [(
                0,
                Entry::At {
                    offset: 9,
                    generation: 0
                }
            )]
        );
    }

    #[test]
    fn a_stream_section_holding_endobj_in_its_rows_is_read_to_its_end() {
        // Rows that spell "endobj": the object ends after them.
        let rows = [1, 9, 0, 1, 9, 0, b'e', b'n', b'd', b'o', b'b', b'j'];
        let Read::Done(s) = read_section(&xref_stream("/Size 4 /W [1 1 1]", &rows), true) else {
            panic!("read")
        };
        assert_eq!(s.entries.len(), 4);
    }

    #[test]
    fn a_stream_section_this_reader_does_not_follow_is_not_read() {
        let rows = [0, 0, 255, 1, 9, 0];
        for (why, dict) in [
            ("no xref", "/Type /XRefs /Size 2 /W [1 1 1]"),
            ("encrypted", "/Size 2 /W [1 1 1] /Encrypt 3 0 R"),
            ("two widths", "/Size 2 /W [1 2]"),
            ("too wide", "/Size 1 /W [1 9 1]"),
            ("an index by reference", "/Size 2 /W [1 1 1] /Index 8 0 R"),
            ("an odd index", "/Size 2 /W [1 1 1] /Index [0 2 4]"),
            ("a length by reference", "/Size 2 /W [1 1 1] /Length 9 0 R"),
        ] {
            let bytes = xref_stream(dict, &rows);
            // A /Type or /Length given twice: the first is the one read.
            let bytes = if why == "no xref" || why == "a length by reference" {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let text = if why == "no xref" {
                    text.replacen("/Type /XRef ", "", 1)
                } else {
                    text.replacen(" /Length 6", "", 1)
                };
                text.into_bytes()
            } else {
                bytes
            };
            assert!(matches!(read_section(&bytes, true), Read::Bad), "{why}");
        }
    }

    #[test]
    fn numbers_are_whole_non_negative_and_short() {
        let d = b"<< /A -1 /B 1.5 /C 1000000000000000 /D 999999999999999 /E 7 >>";
        let dict = dict_of(d).unwrap();
        assert_eq!(direct_int(&dict, b"A"), None);
        assert_eq!(direct_int(&dict, b"B"), None);
        assert_eq!(direct_int(&dict, b"C"), None);
        assert_eq!(direct_int(&dict, b"D"), Some(999_999_999_999_999));
        assert_eq!(direct_int(&dict, b"E"), Some(7));
        for (a, want) in [
            ("[1 2]", Some(vec![1, 2])),
            ("[1 -2]", None),
            ("[1.5]", None),
            ("[1000000000000000]", None),
            ("[999999999999999]", Some(vec![999_999_999_999_999])),
        ] {
            let d = format!("<< /W {a} >>");
            assert_eq!(
                int_array(&dict_of(d.as_bytes()).unwrap(), b"W"),
                want,
                "{a}"
            );
        }
        let mut at = 0;
        assert_eq!(
            int_at(b"999999999999999", &mut at),
            Some(999_999_999_999_999)
        );
        let mut at = 0;
        assert_eq!(int_at(b"1000000000000000", &mut at), None, "sixteen digits");
    }

    #[test]
    fn comments_are_space() {
        for text in [&b"% a\n 12"[..], b"%a\r12", b"%\r\n%\n12"] {
            let mut at = 0;
            assert_eq!(int_at(text, &mut at), Some(12), "{text:?}");
        }
    }
}
