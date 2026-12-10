//! A mod's `meta.lsx`: the module it declares, read as BG3 Mod Manager
//! reads it.
//!
//! The file is Larian's XML. The first `node` whose `id` is `ModuleInfo`
//! holds the module, and each of its facts is the first `attribute`
//! element beneath that node with the fact's `id`, its `value` the fact:
//!
//! ```xml
//! <node id="ModuleInfo">
//!   <attribute id="Folder" type="LSString" value="BetterCamera"/>
//!   <attribute id="Name" type="LSString" value="Better Camera"/>
//!   <attribute id="UUID" type="FixedString" value="3d0c5ff8-…"/>
//!   <attribute id="Version64" type="int64" value="36028797018963968"/>
//! ```
//!
//! Mods are often not quite XML (a bare `&` in a description), and BG3 Mod
//! Manager reads them anyway, so this does too: it scans tags and their
//! quoted attributes rather than parsing a document, decodes the five
//! entities and character references, and leaves any other `&` as it is.

use std::fmt;

/// A module, as its `meta.lsx` declares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    /// The module's UUID, which is what the game and every mod manager know
    /// it by.
    pub uuid: String,
    /// The folder its files are under, `Mods/<folder>/`.
    pub folder: String,
    /// Its name, for people.
    pub name: String,
    /// Its version packed in 64 bits (`Version64`, or `Version` in older
    /// files), when it has one.
    pub version64: Option<u64>,
}

impl Module {
    /// The version as people read it, `major.minor.revision.build`.
    pub fn version(&self) -> Option<String> {
        self.version64.map(|v| {
            format!(
                "{}.{}.{}.{}",
                v >> 55,
                (v >> 47) & 0xff,
                (v >> 31) & 0xffff,
                v & 0x7fff_ffff
            )
        })
    }
}

/// Why a `meta.lsx` declares no module.
#[derive(Debug, PartialEq, Eq)]
pub enum MetaError {
    /// No `ModuleInfo` node.
    NoModule,
    /// A `ModuleInfo` with no UUID, or an empty one.
    NoUuid,
}

impl fmt::Display for MetaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoModule => f.write_str("meta.lsx has no ModuleInfo"),
            Self::NoUuid => f.write_str("meta.lsx's ModuleInfo has no UUID"),
        }
    }
}

impl std::error::Error for MetaError {}

/// The module `text`, a `meta.lsx`, declares.
pub fn parse(text: &str) -> Result<Module, MetaError> {
    let mut depth = 0usize;
    // The depth the ModuleInfo node opened at, while inside it.
    let mut inside: Option<usize> = None;
    let mut seen = false;
    let mut facts: Vec<(String, String)> = Vec::new();

    for tag in Tags(text) {
        match tag {
            Tag::Open {
                name,
                attrs,
                closed,
            } => {
                if inside.is_none()
                    && !seen
                    && name == "node"
                    && attr(&attrs, "id") == Some("ModuleInfo")
                {
                    seen = true;
                    if !closed {
                        inside = Some(depth);
                    }
                } else if inside.is_some()
                    && name == "attribute"
                    && let (Some(id), Some(value)) = (attr(&attrs, "id"), attr(&attrs, "value"))
                    && FACTS.contains(&id)
                    && !facts.iter().any(|(k, _)| k == id)
                {
                    facts.push((id.to_owned(), value.to_owned()));
                }
                if !closed {
                    depth += 1;
                }
            }
            Tag::Close => {
                depth = depth.saturating_sub(1);
                if inside == Some(depth) {
                    break;
                }
            }
        }
    }
    if !seen {
        return Err(MetaError::NoModule);
    }
    let fact = |id: &str| facts.iter().find(|(k, _)| k == id).map(|(_, v)| v.as_str());
    let uuid = fact("UUID").map(str::trim).unwrap_or("");
    if uuid.is_empty() {
        return Err(MetaError::NoUuid);
    }
    Ok(Module {
        uuid: uuid.to_owned(),
        folder: fact("Folder").unwrap_or("").to_owned(),
        name: fact("Name").unwrap_or("").to_owned(),
        version64: fact("Version64")
            .or_else(|| fact("Version"))
            .and_then(|v| v.trim().parse().ok()),
    })
}

/// The facts of a module that are read; others are passed over unkept.
const FACTS: [&str; 5] = ["UUID", "Folder", "Name", "Version64", "Version"];

fn attr<'a>(attrs: &'a [(&str, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.as_str())
}

enum Tag<'a> {
    Open {
        name: &'a str,
        attrs: Vec<(&'a str, String)>,
        closed: bool,
    },
    Close,
}

/// The element tags of `text`, in order; declarations, comments and
/// processing instructions are passed over.
struct Tags<'a>(&'a str);

impl<'a> Iterator for Tags<'a> {
    type Item = Tag<'a>;

    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            let at = self.0.find('<')?;
            let rest = &self.0[at + 1..];
            if let Some(body) = rest.strip_prefix("!--") {
                self.0 = body.find("-->").map_or("", |end| &body[end + 3..]);
                continue;
            }
            if let Some(body) = rest.strip_prefix("![CDATA[") {
                self.0 = body.find("]]>").map_or("", |end| &body[end + 3..]);
                continue;
            }
            if rest.starts_with('?') || rest.starts_with('!') {
                self.0 = rest.find('>').map_or("", |end| &rest[end + 1..]);
                continue;
            }
            if let Some(body) = rest.strip_prefix('/') {
                self.0 = body.find('>').map_or("", |end| &body[end + 1..]);
                return Some(Tag::Close);
            }
            return Some(self.open(rest));
        }
    }
}

impl<'a> Tags<'a> {
    /// The open tag that starts `rest`, just after its `<`.
    fn open(&mut self, rest: &'a str) -> Tag<'a> {
        let is_name_end = |c: char| c.is_whitespace() || c == '>' || c == '/';
        let end = rest.find(is_name_end).unwrap_or(rest.len());
        let name = &rest[..end];
        let mut s = &rest[end..];
        let mut attrs = Vec::new();
        loop {
            s = s.trim_start();
            if let Some(after) = s.strip_prefix("/>") {
                self.0 = after;
                return Tag::Open {
                    name,
                    attrs,
                    closed: true,
                };
            }
            if let Some(after) = s.strip_prefix('>') {
                self.0 = after;
                return Tag::Open {
                    name,
                    attrs,
                    closed: false,
                };
            }
            if s.is_empty() {
                self.0 = s;
                return Tag::Open {
                    name,
                    attrs,
                    closed: true,
                };
            }
            let key_end = s
                .find(|c: char| c == '=' || c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(s.len());
            if key_end == 0 {
                // A stray character; step over it.
                s = &s[s.chars().next().map_or(0, char::len_utf8)..];
                continue;
            }
            let key = &s[..key_end];
            s = s[key_end..].trim_start();
            let Some(after_eq) = s.strip_prefix('=') else {
                continue;
            };
            s = after_eq.trim_start();
            let quote = match s.chars().next() {
                Some(q @ ('"' | '\'')) => q,
                _ => continue,
            };
            let body = &s[1..];
            let close = body.find(quote).unwrap_or(body.len());
            attrs.push((key, unescape(&body[..close])));
            s = body.get(close + 1..).unwrap_or("");
        }
    }
}

/// `s` with XML's five entities and its character references decoded; any
/// other `&` is kept as written.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // A reference is short: look for its `;` only that far, so a value
        // of many bare `&` is read once, not once for each.
        let window = &rest.as_bytes()[..rest.len().min(12)];
        let decoded = window.iter().position(|&b| b == b';').and_then(|end| {
            let c = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                r => {
                    let n = if let Some(hex) = r.strip_prefix("#x").or_else(|| r.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok()?
                    } else {
                        r.strip_prefix('#')?.parse().ok()?
                    };
                    char::from_u32(n)?
                }
            };
            Some((c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `meta.lsx` as the community's template writes it.
    pub(crate) const META: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<save>
  <version major="4" minor="0" revision="9" build="331"/>
  <region id="Config">
    <node id="root">
      <children>
        <node id="Dependencies">
          <children>
            <node id="ModuleShortDesc">
              <attribute id="Folder" type="LSString" value="SharedDev"/>
              <attribute id="UUID" type="FixedString" value="3d0c5ff8-c95d-c907-ff3e-34b204f1c630"/>
            </node>
          </children>
        </node>
        <node id="ModuleInfo">
          <attribute id="Author" type="LSString" value="Someone"/>
          <attribute id="Description" type="LSString" value="Cats & dogs &amp; more &lt;3"/>
          <attribute id="Folder" type="LSString" value="BetterCamera"/>
          <attribute id="Name" type="LSString" value="Better Camera"/>
          <attribute id="UUID" type="FixedString" value="b1e3c2a4-1111-2222-3333-444455556666"/>
          <attribute id="Version64" type="int64" value="36028797018963968"/>
          <children>
            <node id="PublishVersion">
              <attribute id="Version64" type="int64" value="72057594037927936"/>
            </node>
          </children>
        </node>
      </children>
    </node>
  </region>
</save>
"#;

    #[test]
    fn the_template_reads() {
        let m = parse(META).unwrap();
        assert_eq!(m.uuid, "b1e3c2a4-1111-2222-3333-444455556666");
        assert_eq!(m.folder, "BetterCamera");
        assert_eq!(m.name, "Better Camera");
        assert_eq!(m.version64, Some(36028797018963968));
        assert_eq!(m.version().as_deref(), Some("1.0.0.0"));
    }

    #[test]
    fn the_first_fact_beneath_module_info_wins() {
        // The PublishVersion's Version64 comes after the module's own.
        let m = parse(META).unwrap();
        assert_eq!(m.version64, Some(36028797018963968));
        // A module with only the nested one takes it, as BG3 Mod Manager does.
        let nested = META.replace(
            r#"<attribute id="Version64" type="int64" value="36028797018963968"/>"#,
            "",
        );
        assert_eq!(parse(&nested).unwrap().version64, Some(72057594037927936));
        // The older `Version` serves when there is no Version64.
        let old = nested.replace("Version64", "Version");
        assert_eq!(parse(&old).unwrap().version64, Some(72057594037927936));
    }

    #[test]
    fn not_quite_xml_still_reads() {
        let text = r#"<node id='ModuleInfo'><attribute id="Name" value="A & B &#x263A; &#9731; &bogus;"/>
            <attribute id="UUID" value=" 1234 "/><!-- <node id="x"> --></node>"#;
        let m = parse(text).unwrap();
        assert_eq!(m.name, "A & B ☺ ☃ &bogus;");
        assert_eq!(m.uuid, "1234");
        assert_eq!(m.version64, None);
        assert_eq!(m.version(), None);
    }

    #[test]
    fn cdata_is_text_not_markup() {
        let text = r#"<node id="Notes"><attribute id="Doc" value="x"/><![CDATA[ a > b
            <node id="ModuleInfo"><attribute id="UUID" value="example"/></node> ]]></node>
            <node id="ModuleInfo"><attribute id="UUID" value="real"/></node>"#;
        assert_eq!(parse(text).unwrap().uuid, "real");
    }

    #[test]
    fn large_hostile_values_read_in_time() {
        let amps = "&".repeat(200_000);
        let many = (0..20_000)
            .map(|i| format!(r#"<attribute id="X{i}" value="v"/>"#))
            .collect::<String>();
        let text = format!(
            r#"<node id="ModuleInfo">{many}<attribute id="Name" value="{amps}"/><attribute id="UUID" value="u"/></node>"#
        );
        let started = std::time::Instant::now();
        let m = parse(&text).unwrap();
        assert_eq!((m.uuid.as_str(), m.name.len()), ("u", 200_000));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn what_declares_no_module() {
        assert_eq!(parse("<save/>"), Err(MetaError::NoModule));
        assert_eq!(parse(r#"<node id="ModuleInfo"/>"#), Err(MetaError::NoUuid));
        assert_eq!(
            parse(r#"<node id="ModuleInfo"><attribute id="UUID" value=""/></node>"#),
            Err(MetaError::NoUuid)
        );
        // An attribute after ModuleInfo has closed is not the module's.
        assert_eq!(
            parse(r#"<node id="ModuleInfo"></node><attribute id="UUID" value="x"/>"#),
            Err(MetaError::NoUuid)
        );
        // Cut off mid-tag: no panic.
        for end in 0..META.len() {
            if META.is_char_boundary(end) {
                let _ = parse(&META[..end]);
            }
        }
    }
}
