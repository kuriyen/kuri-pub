//! A page of a PDF as an image (docs/library.md, "Pages").
//!
//! The home's library is almost all scans, tens to hundreds of MB each; so
//! the bridge answers a page itself, from the file it fetched, or from the
//! page's own objects read by range ([`crate::range`]):
//!
//! - **A page that is one JPEG** is that JPEG, as stored: no decoding, no
//!   loss. That is a page whose content only places one image (`q`, `cm`,
//!   `Do`, `Q`), unrotated, whose image is DCT-coded alone, in RGB or gray,
//!   with no mask and no decode array: what a browser shows as the PDF
//!   would. Text objects that show no text draw nothing and may be there
//!   too, as a scanner's empty text layer often is.
//! - **Any other page is drawn**, at the configured width, to a PNG: a scan
//!   coded as JBIG2 or JPEG 2000, a JPEG in CMYK, a page with text. The
//!   renderer is hayro, pure Rust under MIT or Apache-2.0: like Kavita, which
//!   the bridge only talks to, no renderer under a copyleft license is
//!   linked in, and kuri-pub stays MIT OR Apache-2.0.

use std::fs::File;
use std::sync::Arc;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::content::ops::TypedInstruction;
use hayro::hayro_syntax::object::{Array, Name, Rect, Stream};
use hayro::hayro_syntax::page::{Page, Rotation};
use hayro::hayro_syntax::{Pdf, PdfData};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};

/// A page's image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Image {
    /// A JPEG, as the PDF stores it.
    Jpeg(Vec<u8>),
    /// A PNG the bridge drew.
    Png(Vec<u8>),
    /// An image as a comic archive holds it, which Kavita serves as is.
    Archived(Vec<u8>),
}

impl Image {
    /// The image's bytes.
    pub fn bytes(&self) -> &[u8] {
        match self {
            Image::Jpeg(b) | Image::Png(b) | Image::Archived(b) => b,
        }
    }

    /// The image read back from its bytes, by their first bytes.
    pub fn sniff(bytes: Vec<u8>) -> Option<Image> {
        if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Image::Jpeg(bytes))
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Image::Png(bytes))
        } else {
            None
        }
    }
}

/// Why a page has no image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The file is not a PDF this reader can open.
    Unreadable(String),
    /// The page is past the last; the document has `pages`.
    NoSuchPage {
        /// How many pages it has.
        pages: u32,
    },
    /// Drawing the page failed.
    Drawing(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unreadable(e) => write!(f, "the file cannot be read as a PDF: {e}"),
            Error::NoSuchPage { pages } => write!(f, "the document has {pages} pages"),
            Error::Drawing(e) => write!(f, "the page cannot be drawn: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// The image of page `index` (from 0) of the PDF at `path`; a drawn page is
/// `width` pixels wide. Slow for a drawn page: call it off the runtime.
pub fn page_image(file: &File, index: u32, width: u32) -> Result<Image, Error> {
    // SAFETY: the bridge's cache writes a file whole under another name and
    // renames it into place, and never writes it again, so the mapped bytes
    // do not change while they are read.
    let map = unsafe { memmap2::Mmap::map(file) }.map_err(|e| Error::Unreadable(e.to_string()))?;
    page_image_of(PdfData::from(Arc::new(map)), index, width)
}

/// As [`page_image`], from a PDF's bytes.
pub fn page_image_of(data: PdfData, index: u32, width: u32) -> Result<Image, Error> {
    let pdf = Pdf::new(data).map_err(|e| Error::Unreadable(format!("{e:?}")))?;
    let pages = pdf.pages();
    let count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let page = pages
        .get(index as usize)
        .ok_or(Error::NoSuchPage { pages: count })?;
    if let Some(jpeg) = one_jpeg(page) {
        return Ok(Image::Jpeg(jpeg));
    }
    draw(page, width).map(Image::Png)
}

/// The JPEG page `index` of a PDF's bytes is, if it is one; nothing is
/// drawn. Cheap enough to call on the runtime: it reads the page's content
/// and checks the JPEG's header.
pub fn page_jpeg_of(data: PdfData, index: u32) -> Option<Vec<u8>> {
    let pdf = Pdf::new(data).ok()?;
    let pages = pdf.pages();
    one_jpeg(pages.get(index as usize)?)
}

/// The JPEG a page is, if the page is one JPEG and nothing else, shown
/// upright and covering exactly what the page shows.
fn one_jpeg(page: &Page<'_>) -> Option<Vec<u8>> {
    if !matches!(page.rotation(), Rotation::None) {
        return None;
    }
    let mut ctm = IDENTITY;
    let mut saved = Vec::new();
    let mut drawn = None;
    let mut in_text = false;
    let mut ops = page.typed_operations();
    while let Some(op) = ops.next() {
        match op {
            TypedInstruction::SaveState(_) => saved.push(ctm),
            TypedInstruction::RestoreState(_) => ctm = saved.pop()?,
            TypedInstruction::Transform(t) => {
                let m = [t.0, t.1, t.2, t.3, t.4, t.5].map(|n| n.as_f64());
                ctm = concat(m, ctm);
            }
            // A text object that only sets the text state and moves draws
            // nothing: no glyph is shown, so neither is a clip made.
            TypedInstruction::BeginText(_) if !in_text => in_text = true,
            TypedInstruction::EndText(_) if in_text => in_text = false,
            TypedInstruction::NextLine(_)
            | TypedInstruction::NextLineAndSetLeading(_)
            | TypedInstruction::SetTextMatrix(_)
            | TypedInstruction::NextLineUsingLeading(_)
                if in_text => {}
            TypedInstruction::TextFont(_)
            | TypedInstruction::CharacterSpacing(_)
            | TypedInstruction::WordSpacing(_)
            | TypedInstruction::HorizontalScaling(_)
            | TypedInstruction::TextLeading(_)
            | TypedInstruction::TextRenderingMode(_)
            | TypedInstruction::TextRise(_) => {}
            TypedInstruction::XObject(x) if drawn.is_none() && !in_text => {
                if !covers(ctm, page.intersected_crop_box()) {
                    return None;
                }
                drawn = Some((x.0.clone(), ctm));
            }
            _ => return None,
        }
    }
    if in_text {
        return None;
    }
    let (name, ctm) = drawn?;
    let image = page.resources().get_x_object(&name)?;
    if !square_pixels(&image, ctm) {
        return None;
    }
    plain_jpeg(&image)
}

/// A PDF transformation matrix `[a b c d e f]`.
type Matrix = [f64; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` applied after `ctm`, as `cm` does: `m × ctm`.
fn concat(m: Matrix, ctm: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = m;
    let [na, nb, nc, nd, ne, nf] = ctm;
    [
        a * na + b * nc,
        a * nb + b * nd,
        c * na + d * nc,
        c * nb + d * nd,
        e * na + f * nc + ne,
        e * nb + f * nd + nf,
    ]
}

/// Whether an image drawn under `ctm` (its unit square mapped by it) is
/// unsheared and lies on `shown`, left edge on left and bottom on bottom,
/// to within half a percent: then the image as stored is the page as
/// shown. A turned or flipped image fails the edges.
fn covers(ctm: Matrix, shown: Rect) -> bool {
    let [a, b, c, d, e, f] = ctm;
    let (w, h) = (shown.x1 - shown.x0, shown.y1 - shown.y0);
    let near = |x: f64, y: f64, size: f64| (x - y).abs() <= size * 0.005 + 0.01;
    b == 0.0
        && c == 0.0
        && w > 0.0
        && h > 0.0
        && near(e, shown.x0, w)
        && near(e + a, shown.x1, w)
        && near(f, shown.y0, h)
        && near(f + d, shown.y1, h)
}

/// Whether the image's pixels are shown square, as a browser shows a JPEG:
/// its width over height matches the width over height it is drawn at, to
/// within one percent. A scan with unequal resolutions across and down is
/// drawn instead.
fn square_pixels(image: &Stream<'_>, ctm: Matrix) -> bool {
    let dict = image.dict();
    let (Some(w), Some(h)) = (dict.get::<f64>(b"Width"), dict.get::<f64>(b"Height")) else {
        return false;
    };
    let (shown_w, shown_h) = (ctm[0], ctm[3]);
    w > 0.0 && h > 0.0 && shown_h > 0.0 && ((w / h) / (shown_w / shown_h) - 1.0).abs() <= 0.01
}

/// The bytes of an image XObject that is a JPEG a browser shows as the PDF
/// would: DCT alone, RGB or gray, no mask, no decode array.
fn plain_jpeg(image: &Stream<'_>) -> Option<Vec<u8>> {
    let dict = image.dict();
    if dict.get::<Name>(b"Subtype").as_deref() != Some(b"Image".as_slice()) {
        return None;
    }
    let dct = |name: &Name| name.as_ref() == b"DCTDecode";
    let alone = match dict.get::<Name>(b"Filter") {
        Some(name) => dct(&name),
        None => {
            let filters: Vec<Name> = dict.get::<Array>(b"Filter")?.iter::<Name>().collect();
            filters.len() == 1 && dct(&filters[0])
        }
    };
    let space_ok = matches!(
        dict.get::<Name>(b"ColorSpace").as_deref(),
        Some(b"DeviceRGB") | Some(b"DeviceGray")
    );
    let plain = !dict.contains_key(b"SMask")
        && !dict.contains_key(b"Mask")
        && !dict.contains_key(b"Decode")
        && !dict.contains_key(b"DecodeParms");
    if !(alone && space_ok && plain) {
        return None;
    }
    let bytes = image.raw_data().into_owned();
    (bytes.starts_with(&[0xff, 0xd8]) && !turned_by_exif(&bytes)).then_some(bytes)
}

/// Whether a JPEG asks to be turned or mirrored by its EXIF orientation, or
/// cannot be read far enough to tell. A PDF ignores the tag and a browser
/// obeys it, so such a JPEG would not be shown as the PDF shows it.
fn turned_by_exif(jpeg: &[u8]) -> bool {
    let mut at = 2;
    while at + 4 <= jpeg.len() {
        if jpeg[at] != 0xff {
            return true;
        }
        let marker = jpeg[at + 1];
        if marker == 0xff {
            at += 1;
            continue;
        }
        // The image data starts, or ends: no more headers.
        if marker == 0xda || marker == 0xd9 {
            return false;
        }
        let length = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        let Some(segment) = jpeg.get(at + 4..at + 2 + length).filter(|_| length >= 2) else {
            return true;
        };
        if marker == 0xe1
            && let Some(tiff) = segment.strip_prefix(b"Exif\0\0")
            && orientation(tiff).is_some_and(|o| o != 1)
        {
            return true;
        }
        at += 2 + length;
    }
    true
}

/// The orientation tag of an EXIF block's first image directory, if it has
/// one.
fn orientation(tiff: &[u8]) -> Option<u16> {
    let big = match tiff.get(..2)? {
        b"MM" => true,
        b"II" => false,
        _ => return None,
    };
    let u16_at = |at: usize| {
        let b: [u8; 2] = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let u32_at = |at: usize| {
        let b: [u8; 4] = tiff.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    let directory = usize::try_from(u32_at(4)?).ok()?;
    let entries = usize::from(u16_at(directory)?);
    // Offsets come from the file: none may wrap.
    (0..entries)
        .map_while(|n| directory.checked_add(2)?.checked_add(n.checked_mul(12)?))
        .find(|&entry| u16_at(entry) == Some(0x0112))
        .and_then(|entry| u16_at(entry.checked_add(8)?))
}

/// The page drawn `width` pixels wide on white, as a PNG.
fn draw(page: &Page<'_>, width: u32) -> Result<Vec<u8>, Error> {
    let (w, h) = page.render_dimensions();
    if !(w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0) {
        return Err(Error::Drawing(format!("a page of {w} by {h}")));
    }
    let scale = width as f32 / w;
    if h * scale > f32::from(u16::MAX) {
        return Err(Error::Drawing(format!(
            "a page of {w} by {h} is too tall at {width} pixels wide"
        )));
    }
    let pixmap = hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    pixmap.into_png().map_err(|e| Error::Drawing(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small JPEG.
    fn jpeg() -> Vec<u8> {
        let mut out = Vec::new();
        let pixels: Vec<u8> = (0..8 * 8 * 3).map(|i| (i * 7 % 251) as u8).collect();
        jpeg_encoder::Encoder::new(&mut out, 80)
            .encode(&pixels, 8, 8, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        out
    }

    /// A PDF of one 8 by 8 page whose content is `content`, with `page`
    /// added to the page's dictionary and `image` to the JPEG image's, as
    /// `/Im0`.
    fn one_page(content: &str, page: &str, image: &str) -> Vec<u8> {
        one_page_of(&jpeg(), content, page, image)
    }

    /// As [`one_page`], with `jpeg` as the image.
    fn one_page_of(jpeg: &[u8], content: &str, page: &str, image: &str) -> Vec<u8> {
        let media = if page.contains("/MediaBox") {
            ""
        } else {
            "/MediaBox [0 0 8 8]"
        };
        let filter = if image.contains("/Filter") {
            ""
        } else {
            "/Filter /DCTDecode"
        };
        let mut im = format!(
            "<< /Type /XObject /Subtype /Image /Width 8 /Height 8 /BitsPerComponent 8 \
             {filter} {image} /Length {} >>\nstream\n",
            jpeg.len()
        )
        .into_bytes();
        im.extend_from_slice(jpeg);
        im.extend_from_slice(b"\nendstream");
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R {media} {page} \
                 /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"
            )
            .into_bytes(),
            im,
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            )
            .into_bytes(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (n, o) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", n + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        out
    }

    fn image(content: &str, page: &str, image: &str) -> Image {
        page_image_of(PdfData::from(one_page(content, page, image)), 0, 16).unwrap()
    }

    const PLACE: &str = "q 8 0 0 8 0 0 cm /Im0 Do Q";

    #[test]
    fn only_a_page_that_is_one_plain_jpeg_is_passed_as_stored() {
        assert_eq!(
            image(PLACE, "", "/ColorSpace /DeviceRGB"),
            Image::Jpeg(jpeg())
        );
        assert_eq!(
            image(
                "q 2 0 0 2 0 0 cm 4 0 0 4 0 0 cm /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB"
            ),
            Image::Jpeg(jpeg()),
            "placed by two scales that together fill the page"
        );
        assert_eq!(
            image(
                "q 1 0 0 1 4 4 cm 8 0 0 8 -4 -4 cm /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB"
            ),
            Image::Jpeg(jpeg()),
            "moved, then placed back over the page"
        );
        assert_eq!(
            image(
                "q 2 0 0 2 0 0 cm Q q 8 0 0 8 0 0 cm /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB"
            ),
            Image::Jpeg(jpeg()),
            "a scale undone by Q"
        );
        assert_eq!(
            image(
                "q q 8 0 0 8 0 0 cm /Im0 Do Q Q q BT 0 8 Td 0 -8 Td ET Q",
                "",
                "/ColorSpace /DeviceRGB"
            ),
            Image::Jpeg(jpeg()),
            "and a text object that shows nothing, as a scanner leaves one"
        );
        assert_eq!(
            image(
                "BT /F1 12 Tf 3 Tr 1 0 0 1 2 2 Tm 2 Tc 3 Tw 90 Tz 14 TL 1 Ts T* 1 1 TD ET 3 Tr PLACE"
                    .replace("PLACE", PLACE)
                    .as_str(),
                "",
                "/ColorSpace /DeviceRGB"
            ),
            Image::Jpeg(jpeg()),
            "before, and only setting the text state"
        );
        assert_eq!(
            image(PLACE, "", "/ColorSpace /DeviceRGB /Filter [/DCTDecode]"),
            Image::Jpeg(jpeg()),
            "a filter array of DCT alone"
        );
        assert!(
            matches!(
                image(
                    PLACE,
                    "",
                    "/ColorSpace /DeviceRGB /Filter [/FlateDecode /DCTDecode]"
                ),
                Image::Png(_)
            ),
            "DCT after another filter"
        );
        for (why, content, page, im) in [
            (
                "drawn twice",
                "q 8 0 0 8 0 0 cm /Im0 Do /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "a line too",
                "q 8 0 0 8 0 0 cm /Im0 Do Q 0 0 m 8 8 l S",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "text shown",
                "q 8 0 0 8 0 0 cm /Im0 Do Q BT /F1 12 Tf 0 0 Td (a) Tj ET",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "text shown in an array",
                "q 8 0 0 8 0 0 cm /Im0 Do Q BT [(a) 2 (b)] TJ ET",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "text shown on the next line",
                "q 8 0 0 8 0 0 cm /Im0 Do Q BT (a) ' ET",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "a text object left open",
                "q 8 0 0 8 0 0 cm /Im0 Do Q BT 0 0 Td",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "a text object begun twice",
                "q 8 0 0 8 0 0 cm /Im0 Do Q BT BT ET",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "a text object in a text object",
                "q 8 0 0 8 0 0 cm /Im0 Do Q BT BT ET ET",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "a text object ended twice",
                "q 8 0 0 8 0 0 cm /Im0 Do Q BT ET ET",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "moved outside a text object",
                "q 8 0 0 8 0 0 cm /Im0 Do Q 0 0 Td",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "the image placed in a text object",
                "BT q 8 0 0 8 0 0 cm /Im0 Do Q ET",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            ("rotated", PLACE, "/Rotate 90", "/ColorSpace /DeviceRGB"),
            (
                "turned by cm",
                "q 0 8 -8 0 8 0 cm /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "flipped by cm",
                "q 8 0 0 -8 0 8 cm /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "pixels not square",
                "q 16 0 0 8 0 0 cm /Im0 Do Q",
                "/MediaBox [0 0 16 8]",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "sheared",
                "q 8 2 0 8 0 0 cm /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "half the page",
                "q 4 0 0 8 0 0 cm /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "moved off",
                "q 8 0 0 8 2 0 cm /Im0 Do Q",
                "",
                "/ColorSpace /DeviceRGB",
            ),
            (
                "cropped",
                PLACE,
                "/CropBox [0 0 4 4]",
                "/ColorSpace /DeviceRGB",
            ),
            ("CMYK", PLACE, "", "/ColorSpace /DeviceCMYK"),
            ("masked", PLACE, "", "/ColorSpace /DeviceRGB /SMask 4 0 R"),
            (
                "decoded",
                PLACE,
                "",
                "/ColorSpace /DeviceRGB /Decode [1 0 1 0 1 0]",
            ),
        ] {
            assert!(matches!(image(content, page, im), Image::Png(_)), "{why}");
        }
    }

    #[test]
    fn a_page_past_the_last_says_how_many_there_are() {
        let pdf = PdfData::from(one_page(PLACE, "", "/ColorSpace /DeviceRGB"));
        assert_eq!(
            page_image_of(pdf, 1, 16),
            Err(Error::NoSuchPage { pages: 1 })
        );
    }
}

#[cfg(test)]
mod exif {
    use super::*;

    /// `jpeg` with an EXIF block, big- or little-endian, whose orientation
    /// is `orientation`, right after its start.
    fn with_orientation(jpeg: &[u8], orientation: u16, big: bool) -> Vec<u8> {
        type Two = fn(u16) -> [u8; 2];
        type Four = fn(u32) -> [u8; 4];
        let (two, four): (Two, Four) = if big {
            (u16::to_be_bytes, u32::to_be_bytes)
        } else {
            (u16::to_le_bytes, u32::to_le_bytes)
        };
        let mut tiff = if big { b"MM".to_vec() } else { b"II".to_vec() };
        tiff.extend(two(42));
        tiff.extend(four(8));
        tiff.extend(two(1));
        tiff.extend(two(0x0112));
        tiff.extend(two(3));
        tiff.extend(four(1));
        tiff.extend(two(orientation));
        tiff.extend([0, 0]);
        tiff.extend(four(0));
        let mut segment = b"Exif\0\0".to_vec();
        segment.extend(tiff);
        let mut out = jpeg[..2].to_vec();
        out.extend([0xff, 0xe1]);
        out.extend(u16::try_from(segment.len() + 2).unwrap().to_be_bytes());
        out.extend(segment);
        out.extend(&jpeg[2..]);
        out
    }

    fn plain() -> Vec<u8> {
        let mut out = Vec::new();
        jpeg_encoder::Encoder::new(&mut out, 80)
            .encode(&[90u8; 8 * 8 * 3], 8, 8, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        out
    }

    #[test]
    fn a_jpeg_turned_by_its_exif_is_not_passed_as_stored() {
        let plain = plain();
        assert!(!turned_by_exif(&plain), "no EXIF");
        for big in [true, false] {
            assert!(
                !turned_by_exif(&with_orientation(&plain, 1, big)),
                "upright"
            );
            assert!(turned_by_exif(&with_orientation(&plain, 6, big)), "turned");
        }
        assert!(
            turned_by_exif(&plain[..plain.len() / 8]),
            "cut off in its headers"
        );
        let mut far = b"MM\0\x2a\xff\xff\xff\xff".to_vec();
        far.extend([0; 8]);
        assert_eq!(orientation(&far), None, "a directory past the end");
    }
}
