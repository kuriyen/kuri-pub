//! Links and the sessions they open. A link is good once and for two
//! minutes; a session lasts an hour from its link and no longer, whatever is
//! done in it. Both end when the person who asked for them, or for whom the
//! candidate was made, no longer has pub ([`Sessions::forget`]). They are in
//! memory alone: a restart ends them all.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kuri_pub::Manifest;

/// How long a link can be opened.
pub const LINK: Duration = Duration::from_secs(120);

/// How long a session shows its candidate.
pub const SESSION: Duration = Duration::from_secs(3600);

/// The most links not yet opened, and the most sessions: past it the oldest
/// goes.
pub const MOST: usize = 64;

/// A candidate that a link or a session shows.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The candidate.
    pub manifest: Arc<Manifest>,
    /// Whom it was made for.
    pub held_for: String,
    /// Who asked to look at it: they, or an owner.
    pub asked: String,
}

/// What each secret opens, and until when.
type Kept = HashMap<String, (Shown, Instant)>;

/// The links not yet opened, and the sessions.
#[derive(Debug, Default)]
pub struct Sessions {
    links: Kept,
    open: Kept,
}

/// 256 random bits, in hex.
fn secret() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn add(to: &mut Kept, shows: Shown, until: Instant) -> Result<String, String> {
    if to.len() >= MOST {
        let oldest = to.iter().min_by_key(|(_, (_, until))| *until);
        let oldest = oldest.map(|(secret, _)| secret.clone());
        oldest.map(|secret| to.remove(&secret));
    }
    let secret = secret()?;
    to.insert(secret.clone(), (shows, until));
    Ok(secret)
}

impl Sessions {
    /// A new link's secret, for `shows`.
    pub fn link(&mut self, shows: Shown, now: Instant) -> Result<String, String> {
        self.sweep(now);
        add(&mut self.links, shows, now + LINK)
    }

    /// Opens the link with this secret, which is then used up: the
    /// session's secret, if the link was good.
    pub fn open(&mut self, link: &str, now: Instant) -> Result<Option<String>, String> {
        self.sweep(now);
        match self.links.remove(link) {
            Some((shows, _)) => add(&mut self.open, shows, now + SESSION).map(Some),
            None => Ok(None),
        }
    }

    /// What the session with this secret shows, while it lasts.
    pub fn shows(&self, session: &str, now: Instant) -> Option<Arc<Manifest>> {
        let (shows, until) = self.open.get(session)?;
        (now < *until).then(|| shows.manifest.clone())
    }

    /// Forgets the links and sessions that are over.
    pub fn sweep(&mut self, now: Instant) {
        self.links.retain(|_, (_, until)| now < *until);
        self.open.retain(|_, (_, until)| now < *until);
    }

    /// Ends what `person` asked for, and what shows a candidate of theirs to
    /// anyone.
    pub fn forget(&mut self, person: &str) {
        for kept in [&mut self.links, &mut self.open] {
            kept.retain(|_, (shows, _)| shows.asked != person && shows.held_for != person);
        }
    }

    /// Every candidate a link or a session still leads to.
    pub fn all(&self) -> impl Iterator<Item = &Arc<Manifest>> {
        self.links
            .values()
            .chain(self.open.values())
            .map(|(shows, _)| &shows.manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kuri_pub::{Digest, Kind, ManifestBuilder, Name, Version};

    fn shows(version: &str) -> Shown {
        let (kind, name) = (Kind::new("app").unwrap(), Name::new("page").unwrap());
        let m = ManifestBuilder::new(&kind, &name, &Version::new(version).unwrap()).file(
            "index.html",
            &Digest::sha256(b"x"),
            1,
        );
        Shown {
            manifest: Arc::new(m.build().unwrap()),
            held_for: "bo".into(),
            asked: "bo".into(),
        }
    }

    #[test]
    fn what_a_person_asked_for_ends_with_them_and_what_shows_their_candidate() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let mut both = |version: &str, held_for: &str, asked: &str| {
            let shown = || Shown {
                held_for: held_for.into(),
                asked: asked.into(),
                ..shows(version)
            };
            let link = s.link(shown(), now).unwrap();
            s.open(&link, now).unwrap().unwrap();
            s.link(shown(), now).unwrap();
        };
        both("1", "bo", "bo");
        both("2", "bo", "ana");
        both("3", "cy", "ana");
        both("4", "cy", "cy");
        let left = |s: &Sessions| {
            let mut left: Vec<_> = s.all().map(|m| m.version().to_string()).collect();
            left.sort();
            left
        };
        s.forget("bo");
        assert_eq!(left(&s), ["3", "3", "4", "4"]);
        s.forget("ana");
        assert_eq!(left(&s), ["4", "4"]);
    }

    #[test]
    fn a_link_opens_once_and_only_in_time() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let one = shows("1.0+p1");
        let link = s.link(one.clone(), now).unwrap();
        assert_eq!(link.len(), 64);
        let session = s.open(&link, now).unwrap().unwrap();
        assert_ne!(session, link);
        let shown = s.shows(&session, now).unwrap();
        assert_eq!(shown.digest(), one.manifest.digest());
        assert_eq!(s.open(&link, now).unwrap(), None, "used up");
        // Neither secret is good in the other's place.
        assert!(s.shows(&link, now).is_none());
        assert_eq!(s.open(&session, now).unwrap(), None);
        let late = s.link(one, now).unwrap();
        assert_eq!(s.open(&late, now + LINK).unwrap(), None, "too late");
    }

    #[test]
    fn a_session_ends_an_hour_after_its_link_was_opened() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let link = s.link(shows("1.0+p1"), now).unwrap();
        let session = s.open(&link, now).unwrap().unwrap();
        let last = now + SESSION - Duration::from_millis(1);
        assert!(s.shows(&session, last).is_some());
        assert!(s.shows(&session, now + SESSION).is_none(), "used or not");
        assert_eq!(s.all().count(), 1);
        s.sweep(now + SESSION);
        assert_eq!(s.all().count(), 0);
    }

    #[test]
    fn past_the_most_the_oldest_goes() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let at = |i: usize| now + Duration::from_millis(i as u64);
        let links: Vec<String> = (0..=MOST)
            .map(|i| s.link(shows("1.0+p1"), at(i)).unwrap())
            .collect();
        assert_eq!(s.all().count(), MOST);
        assert_eq!(s.open(&links[0], at(MOST)).unwrap(), None);
        assert!(s.open(&links[1], at(MOST)).unwrap().is_some());
    }
}
