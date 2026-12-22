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

/// The headers of every file of the page, in a home whose relay is at
/// `relay`.
pub fn headers(relay: &WebOrigin) -> [(&'static str, String); 2] {
    [
        ("Content-Security-Policy", policy(relay)),
        ("Cache-Control", "no-cache".into()),
    ]
}

fn policy(relay: &WebOrigin) -> String {
    let [api, files] = NEXUS;
    // `ws` or `wss`, as the relay is `http` or `https`.
    let socket = relay.as_str().replacen("http", "ws", 1);
    [
        "default-src 'self'".to_owned(),
        // Kuri Link in a browser is WebAssembly.
        "script-src 'self' 'wasm-unsafe-eval'".to_owned(),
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
        let policy = policy(&relay);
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

    #[test]
    fn the_page_is_never_framed_and_never_old() {
        let relay = WebOrigin::new("http://localhost:3340").unwrap();
        let [(policy, says), (cache, how)] = headers(&relay);
        assert_eq!(policy, "Content-Security-Policy");
        let sources = sources(&says);
        assert_eq!(sources["frame-ancestors"], ["'none'"].into());
        assert!(sources["connect-src"].contains("ws://localhost:3340"));
        assert_eq!((cache, how.as_str()), ("Cache-Control", "no-cache"));
    }
}
