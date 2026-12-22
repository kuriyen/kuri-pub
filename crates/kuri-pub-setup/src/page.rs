//! What the setup page is served with.
//!
//! The page holds an owner's methods, so whatever serves its files sends
//! [`headers`] with each: it can never be framed, it runs no code but its
//! own, it reaches nothing but its own origin, the home's relay and
//! [`NEXUS`], and a newer release is fetched at once.
//!
//! See `docs/setup.md`, "The setup page".

use kuri_link::WebOrigin;

/// The only hosts outside the home the page reaches: Nexus's API, and where
/// it keeps its pictures and files.
///
/// An owner's Nexus key is used on this page, and not on the app's, which a
/// change can reach. That is for the time being. Once a service in the home
/// asks Nexus, no page does, and both go from the policy.
pub const NEXUS: [&str; 2] = [
    "https://api.nexusmods.com",
    "https://staticdelivery.nexusmods.com",
];

/// The headers of every file of the page whose `index.html` reads `index`, in
/// a home whose relay is at `relay`.
pub fn headers(relay: &WebOrigin, index: &str) -> [(&'static str, String); 2] {
    [
        ("Content-Security-Policy", policy(relay, index)),
        ("Cache-Control", "no-cache".into()),
    ]
}

/// The hashes of the inline styles that the page needs, as its `index.html`
/// names them in a policy of its own.
///
/// The framework it is built with writes them, and which ones changes with
/// it, so a list kept here would one day stop part of the page from drawing.
/// Only hashes are taken: whatever else the page's policy allows, this one
/// does not.
fn styles(index: &str) -> Vec<&str> {
    let tags = index.split("<meta").skip(1);
    let policies = tags
        .filter_map(|rest| rest.split('>').next())
        .filter(|tag| tag.contains("Content-Security-Policy"));
    policies
        .flat_map(|policy| policy.split([';', '"']))
        .filter_map(|directive| directive.trim().strip_prefix("style-src "))
        .flat_map(str::split_whitespace)
        .filter(|source| is_hash(source))
        .collect()
}

/// Whether `source` is the hash of an inline style, quoted as in a policy.
fn is_hash(source: &str) -> bool {
    let quoted = source.strip_prefix('\'').and_then(|s| s.strip_suffix('\''));
    let Some((kind, hash)) = quoted.and_then(|s| s.split_once('-')) else {
        return false;
    };
    let base64 = |b: u8| b.is_ascii_alphanumeric() || b"+/=".contains(&b);
    // As long as that many bytes are in base64.
    let long = match kind {
        "sha256" => 44,
        "sha384" => 64,
        "sha512" => 88,
        _ => return false,
    };
    hash.len() == long && hash.bytes().all(base64)
}

fn policy(relay: &WebOrigin, index: &str) -> String {
    let [api, files] = NEXUS;
    let mut style = vec!["style-src 'self'"];
    style.extend(styles(index));
    // `ws` or `wss`, as the relay is `http` or `https`.
    let socket = relay.as_str().replacen("http", "ws", 1);
    [
        "default-src 'self'".to_owned(),
        // Kuri Link in a browser is WebAssembly.
        "script-src 'self' 'wasm-unsafe-eval'".to_owned(),
        style.join(" "),
        format!("connect-src 'self' {relay} {socket} {api} {files}"),
        format!("img-src 'self' {files}"),
        "frame-ancestors 'none'".to_owned(),
    ]
    .join("; ")
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    /// The hash of an empty style element.
    const EMPTY: &str = "'sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU='";

    /// A page whose own policy is `policy`.
    fn index(policy: &str) -> String {
        format!(
            r#"<html><head>
  <meta charset="UTF-8">
  <!-- The policy's style-src names what the framework writes. -->
  <meta http-equiv="Content-Security-Policy" content="{policy}">
  <meta name="description" content="style-src 'sha256-{}='">
</head></html>"#,
            "A".repeat(43)
        )
    }

    /// What the policy lets each kind of thing come from.
    fn sources(policy: &str) -> BTreeMap<&str, BTreeSet<&str>> {
        let directives = policy.split("; ").map(|directive| {
            let mut words = directive.split(' ');
            (words.next().unwrap(), words.collect())
        });
        directives.collect()
    }

    /// Whole host names, of the home's relay and of Nexus alone, and each
    /// only for what it is asked for.
    #[test]
    fn the_page_reaches_the_home_and_nexus_alone() {
        let relay = WebOrigin::new("https://relay.example").unwrap();
        let page = index(&format!("style-src 'self' {EMPTY}"));
        let policy = policy(&relay, &page);
        let sources = sources(&policy);
        let own = ["https://relay.example", "wss://relay.example"];
        let (api, files) = (
            "https://api.nexusmods.com",
            "https://staticdelivery.nexusmods.com",
        );
        let connect = ["'self'", own[0], own[1], api, files];
        assert_eq!(sources["connect-src"], connect.into());
        assert_eq!(sources["img-src"], ["'self'", files].into());
        // Everything else comes from the page itself, whatever its kind.
        for (kind, from) in &sources {
            if !["connect-src", "img-src"].contains(kind) {
                let quoted = |source: &&str| source.starts_with('\'');
                assert!(from.iter().all(quoted), "{kind}: {from:?}");
            }
        }
        assert_eq!(sources["default-src"], ["'self'"].into());
        assert!(!policy.contains('*') && !policy.contains("'unsafe-"));
    }

    /// Each style the page names by its hash, and no other word of a policy
    /// that is the page's own to write.
    #[test]
    fn the_page_says_which_styles_it_writes() {
        let relay = WebOrigin::new("https://relay.example").unwrap();
        let other = format!("'sha256-{}='", "b".repeat(43));
        let long = format!("'sha384-{}'", "c".repeat(64));
        let page = index(&format!(
            "default-src 'none'; script-src 'self' 'sha256-{}='; \
             style-src 'self' {EMPTY} {other} {long}; img-src https://evil.example",
            "d".repeat(43)
        ));
        let policy = policy(&relay, &page);
        let hashed = ["'self'", EMPTY, other.as_str(), long.as_str()];
        assert_eq!(sources(&policy)["style-src"], hashed.into());
        let script = ["'self'", "'wasm-unsafe-eval'"];
        assert_eq!(sources(&policy)["script-src"], script.into());
        assert_eq!(sources(&policy)["default-src"], ["'self'"].into());

        for wider in [
            "style-src 'unsafe-inline' * https://evil.example data:",
            "style-src 'unsafe-hashes' 'nonce-abc' 'sha256-short='",
            "style-src-elem 'unsafe-inline'",
            "",
        ] {
            let policy = super::policy(&relay, &index(wider));
            assert_eq!(sources(&policy)["style-src"], ["'self'"].into(), "{wider}");
        }
        assert!(super::policy(&relay, "").contains("style-src 'self';"));
    }

    #[test]
    fn the_page_is_never_framed_and_never_old() {
        let relay = WebOrigin::new("http://localhost:3340").unwrap();
        let [(policy, says), (cache, how)] = headers(&relay, &index(""));
        assert_eq!(policy, "Content-Security-Policy");
        let sources = sources(&says);
        assert_eq!(sources["frame-ancestors"], ["'none'"].into());
        assert!(sources["connect-src"].contains("ws://localhost:3340"));
        assert_eq!((cache, how.as_str()), ("Cache-Control", "no-cache"));
    }
}
