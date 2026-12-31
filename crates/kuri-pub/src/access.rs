//! What each method of pub's services is for, and which services may call it.
//!
//! A home's setup turns these tables, a device's role and its person into
//! the methods that device is paired for, and each service checks the same
//! tables again against the claims of a request. So a service's methods are
//! sorted once, here, beside their names, and a method left out is one no
//! device may use: [`Method::of`] does not find it, and nothing allows what
//! it does not find.
//!
//! See `docs/setup.md`, "Kinds of method".

use ciborium::Value;

use crate::{build, drive, files, forget, library, methods, preview, setup, tinker, told};

/// What a method is for, which says what kind of device may call it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MethodKind {
    /// Shows what the service holds to whoever was given the service.
    Read,
    /// Lets whoever was given the service use it: a reader's progress, a
    /// file put into a place they may change.
    Member,
    /// Changes who sees what, or adds what can be seen. Only an owner, and
    /// never from a page the builder may change.
    Owner,
    /// A step one service takes for another. Never a device.
    Service,
    /// What a person's agent does for them, with a pairing of its own that
    /// allows these alone. Never the person's own devices, and never a
    /// service.
    Agent,
}

/// One method of a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Method {
    /// Its name, as a request names it.
    pub name: &'static str,
    /// What it is for.
    pub kind: MethodKind,
    /// The services that may call it, by the names they are paired as.
    pub services: &'static [&'static str],
}

/// The service that sets the home up.
pub const SETUP: &str = "setup";
/// The service that fills the pages' channels from the depot.
pub const FOLLOWER: &str = "follower";
/// The service that makes the changes a person asks for.
pub const BUILDER: &str = "builder";
/// The service that shows a person the candidates made for them.
pub const PREVIEWER: &str = "previewer";
/// The service that brings content in and hands it out.
pub const TOOLS: &str = "tools";

const fn method(name: &'static str, kind: MethodKind, services: &'static [&'static str]) -> Method {
    Method {
        name,
        kind,
        services,
    }
}

use MethodKind::{Agent, Member, Owner, Read, Service};

const READERS: &[&str] = &[FOLLOWER, BUILDER, TOOLS];
const VERSION_READERS: &[&str] = &[FOLLOWER, BUILDER, TOOLS, PREVIEWER];

/// The depot's methods, of the app [`methods::APP`].
pub const PUB: &[Method] = &[
    method(methods::KINDS, Read, READERS),
    method(methods::LIST, Read, READERS),
    method(methods::VERSIONS, Read, VERSION_READERS),
    method(methods::MANIFEST, Read, VERSION_READERS),
    method(methods::HAS, Read, READERS),
    method(methods::SPACE, Read, &[BUILDER, TOOLS]),
    method(methods::GET, Read, VERSION_READERS),
    method(methods::PUT, Owner, &[BUILDER, TOOLS]),
    method(methods::PUBLISH, Owner, &[TOOLS]),
    method(methods::OFFER, Service, &[BUILDER]),
    method(methods::SET_CHANNEL, Owner, &[TOOLS]),
    method(methods::DELIVER, Owner, &[TOOLS]),
    method(told::TOLD, Owner, &[]),
    method(forget::FORGET, Service, &[SETUP]),
];

/// The library's methods, of the app [`library::APP`].
pub const LIBRARY: &[Method] = &[
    method(library::LIBRARIES, Read, &[]),
    method(library::SERIES, Read, &[]),
    method(library::VOLUMES, Read, &[]),
    method(library::PAGE, Read, &[]),
    method(library::PROGRESS, Read, &[]),
    method(library::CONTINUE, Read, &[]),
    method(library::SEARCH, Read, &[]),
    method(library::WANT_TO_READ, Read, &[]),
    method(library::WANTED, Read, &[]),
    method(library::COLLECTIONS, Read, &[]),
    method(library::READING_LISTS, Read, &[]),
    method(library::READING_LIST, Read, &[]),
    method(library::SET_PROGRESS, Member, &[]),
    method(library::WANT, Member, &[]),
    method(library::RULES, Owner, &[]),
    method(library::SET_RULES, Owner, &[]),
    method(library::UNRATED, Owner, &[]),
    method(library::RATE, Owner, &[]),
    method(library::CHECK, Service, &[SETUP]),
    method(library::FOLDERS, Service, &[SETUP]),
    method(library::ADD_LIBRARY, Service, &[SETUP]),
    method(forget::FORGET, Service, &[SETUP]),
];

/// The drive's methods, of the app [`drive::APP`].
pub const DRIVE: &[Method] = &[
    method(drive::PLACES, Read, &[]),
    method(drive::LIST, Read, &[]),
    method(drive::STAT, Read, &[]),
    method(drive::GET, Read, &[]),
    method(drive::TRASH, Read, &[]),
    method(drive::PUT, Member, &[]),
    method(drive::MKDIR, Member, &[]),
    method(drive::MOVE, Member, &[]),
    method(drive::REMOVE, Member, &[]),
    method(drive::RESTORE, Member, &[]),
    method(drive::ALL_PLACES, Owner, &[]),
    method(drive::ROOTS, Owner, &[]),
    method(drive::BROWSE, Owner, &[]),
    method(drive::ADD_PLACE, Owner, &[]),
    method(drive::CHANGE_PLACE, Owner, &[]),
    method(drive::REMOVE_PLACE, Owner, &[]),
    method(drive::MEETS_PLACE, Service, &[SETUP]),
    method(drive::LIBRARY_FOLDERS, Service, &[SETUP]),
    method(forget::FORGET, Service, &[SETUP]),
];

/// The builder's methods, of each app it answers for ([`build::app_for`]).
pub const BUILD: &[Method] = &[
    method(build::BASE, Agent, &[]),
    method(build::SOURCE, Agent, &[]),
    method(build::MAKE, Agent, &[]),
    method(forget::FORGET, Service, &[SETUP]),
];

/// The previewer's methods, of the app [`preview::APP`].
pub const PREVIEW: &[Method] = &[
    method(preview::LOOK, Read, &[]),
    method(forget::FORGET, Service, &[SETUP]),
];

/// The assistant's bridge's methods, of the app [`tinker::APP`]. What it is
/// told it does as its person, and what it says may be anything it read: so
/// all of a person's are an owner's, and none is any page's the assistant can
/// change.
pub const TINKER: &[Method] = &[
    method(tinker::FOLLOW, Owner, &[]),
    method(tinker::SAY, Owner, &[]),
    method(tinker::ANSWER, Owner, &[]),
    method(tinker::STOP, Owner, &[]),
    method(tinker::LINK, Owner, &[]),
    method(tinker::LINKING, Owner, &[]),
    method(tinker::STOP_LINKING, Owner, &[]),
    method(forget::FORGET, Service, &[SETUP]),
    method(told::TOLD, Service, &[BUILDER]),
];

/// The methods of the program that runs services where the files are, of the
/// app [`files::APP`]. No device has any of them: an owner adds a service in
/// setup, and setup does the rest.
pub const FILES: &[Method] = &[
    method(files::SERVICES, Service, &[SETUP]),
    method(files::START, Service, &[SETUP]),
    method(files::STOP, Service, &[SETUP]),
];

/// The methods by which an owner sets the home up, of the app [`setup::APP`].
/// Who lives in the home, their devices and what each has are for owners alone
/// to see, so all but two are an owner's.
///
/// [`setup::APPS`] tells a device of its own. [`setup::LOOK_TICKET`] is a
/// member's, since it writes a ticket and gives no one more than they have: a
/// preview only reads, for the person who asked. But not every device that may
/// call members' methods may call it, nor only those. The setup page may, which
/// has none of theirs, since an owner asks there; and the app's page may not,
/// as code a change can reach is to pair nothing. So setup knows it by name.
pub const PUB_SETUP: &[Method] = &[
    method(setup::APPS, Read, &[]),
    method(setup::LOOK_TICKET, Member, &[]),
    method(setup::HOUSEHOLD, Owner, &[]),
    method(setup::ADD_PERSON, Owner, &[]),
    method(setup::REMOVE_PERSON, Owner, &[]),
    method(setup::SET_MINOR, Owner, &[]),
    method(setup::SET_OWNER, Owner, &[]),
    method(setup::SET_DISPLAY, Owner, &[]),
    method(setup::ADD_AGENT, Owner, &[]),
    method(setup::REMOVE_AGENT, Owner, &[]),
    method(setup::ADD_SERVICE, Owner, &[]),
    method(setup::REMOVE_SERVICE, Owner, &[]),
    method(setup::ADD_LIBRARY, Owner, &[]),
    method(setup::GIVE, Owner, &[]),
    method(setup::TAKE_BACK, Owner, &[]),
    method(setup::PAIR, Owner, &[]),
    method(setup::WITHDRAW, Owner, &[]),
    method(setup::UNPAIR, Owner, &[]),
];

/// Whether `claims`, those of a person's device, say the person is an owner
/// of the household. What they leave out, say twice, or say as anything but
/// true is not said.
pub fn is_owner(claims: &Value) -> bool {
    says(claims, "household") == Some(true) && says(claims, "owner") == Some(true)
}

/// Whether `claims` are those of a device from which an owner decides: an
/// owner's, whose program no change made at home can reach. That is the
/// native app and the setup page. An owner's everyday page reads what they
/// may read and decides nothing, since a change may have written it.
pub fn decides(claims: &Value) -> bool {
    is_owner(claims)
        && matches!(said(claims, "role"), Some(Value::Text(role)) if role == "app" || role == "setup")
}

/// What `claims` say under `key`, if they say it once, as true or false.
/// Whoever asks takes nothing said for the narrowest it could be.
pub fn says(claims: &Value, key: &str) -> Option<bool> {
    match said(claims, key) {
        Some(Value::Bool(yes)) => Some(*yes),
        _ => None,
    }
}

/// What `claims` say of `key`: nothing, if they say it twice.
fn said<'a>(claims: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Map(entries) = claims else {
        return None;
    };
    let mut said = entries
        .iter()
        .filter(|(k, _)| matches!(k, Value::Text(k) if k == key));
    match (said.next(), said.next()) {
        (Some((_, value)), None) => Some(value),
        _ => None,
    }
}

impl Method {
    /// The method `name` in `table`, if the table has it.
    pub fn of(table: &[Method], name: &str) -> Option<Method> {
        table.iter().copied().find(|m| m.name == name)
    }

    /// Whether the service paired as `service` may call it.
    pub fn serves(&self, service: &str) -> bool {
        self.services.contains(&service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// A method a service answers and this module does not sort fails here.
    #[test]
    fn every_method_is_sorted_once() {
        for (table, calls, opens) in [
            (PUB, &methods::CALLS[..], &methods::OPENS[..]),
            (LIBRARY, &library::CALLS, &library::OPENS),
            (DRIVE, &drive::CALLS, &drive::OPENS),
            (
                BUILD,
                &[build::BASE, forget::FORGET],
                &[build::SOURCE, build::MAKE],
            ),
            (PREVIEW, &[preview::LOOK, forget::FORGET], &[]),
            (TINKER, &tinker::CALLS, &[tinker::FOLLOW]),
            (FILES, &files::CALLS, &[]),
            (PUB_SETUP, &setup::CALLS, &[]),
        ] {
            let sorted: BTreeSet<&str> = table.iter().map(|m| m.name).collect();
            assert_eq!(sorted.len(), table.len(), "a method is sorted twice");
            assert_eq!(sorted, calls.iter().chain(opens).copied().collect());
        }
        let reads: Vec<&str> = PUB
            .iter()
            .filter(|m| m.kind == Read)
            .map(|m| m.name)
            .collect();
        assert_eq!(reads, methods::READ_METHODS);
    }

    #[test]
    fn what_brings_content_in_or_moves_a_channel_is_an_owners() {
        for name in ["put", "publish", "set_channel", "deliver", "told"] {
            assert_eq!(Method::of(PUB, name).unwrap().kind, Owner, "{name}");
        }
        // An agent hands a tree in, for the person it acts for, and does
        // nothing else; no device and no service does so in its place.
        for method in BUILD.iter().filter(|m| m.name != forget::FORGET) {
            assert_eq!((method.kind, method.services), (Agent, &[][..]));
        }
        for method in TINKER {
            let whose = match method.name {
                forget::FORGET => (Service, &[SETUP][..]),
                told::TOLD => (Service, &[BUILDER][..]),
                _ => (Owner, &[][..]),
            };
            assert_eq!((method.kind, method.services), whose);
        }
        // Who reads which book, and what the ratings are, which say it too.
        for name in ["rules", "set_rules", "unrated", "rate"] {
            let method = Method::of(LIBRARY, name).unwrap();
            assert_eq!((method.kind, method.services), (Owner, &[][..]), "{name}");
        }
        // Only setup has looked where a folder is before it is a library.
        for name in ["check", "folders", "add_library"] {
            let method = Method::of(LIBRARY, name).unwrap();
            let whose = (method.kind, method.services);
            assert_eq!(whose, (Service, &[SETUP][..]), "{name}");
        }
        // Setup shows and changes who has what, for owners. The two others
        // are of the caller's own.
        for method in PUB_SETUP {
            let kind = match method.name {
                setup::APPS => Read,
                setup::LOOK_TICKET => Member,
                _ => Owner,
            };
            let name = method.name;
            assert_eq!((method.kind, method.services), (kind, &[][..]), "{name}");
        }
        // Which services run where the files are.
        for method in FILES {
            assert_eq!((method.kind, method.services), (Service, &[SETUP][..]));
        }
        // The builder makes candidates and moves nothing.
        for name in ["publish", "set_channel", "deliver"] {
            assert!(!Method::of(PUB, name).unwrap().serves(BUILDER), "{name}");
        }
        assert!(Method::of(PUB, "offer").unwrap().serves(BUILDER));
        // Each keeps something of a person, and setup says when no more.
        for table in [PUB, LIBRARY, DRIVE, BUILD, PREVIEW, TINKER] {
            let forget = Method::of(table, forget::FORGET).unwrap();
            assert_eq!((forget.kind, forget.services), (Service, &[SETUP][..]));
        }
        // The drive's `put` is another method of the same name.
        assert_eq!(Method::of(DRIVE, "put").unwrap().kind, Member);
        // Which folders a home shares, and any look at the others.
        for (name, whose) in [
            ("all_places", (Owner, &[][..])),
            ("roots", (Owner, &[])),
            ("browse", (Owner, &[])),
            ("add_place", (Owner, &[])),
            ("change_place", (Owner, &[])),
            ("remove_place", (Owner, &[])),
            ("meets_place", (Service, &[SETUP])),
            ("library_folders", (Service, &[SETUP])),
        ] {
            let method = Method::of(DRIVE, name).unwrap();
            assert_eq!((method.kind, method.services), whose, "{name}");
        }
    }

    #[test]
    fn an_owner_decides_where_no_change_can_reach() {
        let claims = |entries: &[(&str, Value)]| {
            Value::Map(
                entries
                    .iter()
                    .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
                    .collect(),
            )
        };
        let role = |role: &str| ("role", Value::Text(role.into()));
        let (home, owner) = (
            ("household", Value::Bool(true)),
            ("owner", Value::Bool(true)),
        );
        for (word, decided) in [
            ("app", true),
            ("setup", true),
            ("page", false),
            ("preview", false),
            ("agent", false),
            ("service", false),
            ("later", false),
        ] {
            let said = claims(&[role(word), home.clone(), owner.clone()]);
            assert_eq!(decides(&said), decided, "{word}");
            assert!(is_owner(&said), "an owner all the same");
        }
        for short in [
            claims(&[home.clone(), owner.clone()]),
            claims(&[role("app"), home.clone()]),
            claims(&[role("app"), owner.clone()]),
            // Said twice, it says nothing.
            claims(&[role("page"), role("app"), home, owner]),
        ] {
            assert!(!decides(&short), "{short:?}");
        }
    }

    #[test]
    fn a_claim_says_yes_or_no_once_or_nothing() {
        let claims = |values: &[Value]| {
            let entries = values
                .iter()
                .map(|v| (Value::Text("minor".into()), v.clone()));
            Value::Map(entries.collect())
        };
        let (yes, no) = (Value::Bool(true), Value::Bool(false));
        for nothing in [
            claims(&[]),
            claims(&[Value::Text("false".into())]),
            claims(&[Value::Integer(0.into())]),
            claims(&[no.clone(), yes.clone()]),
            claims(&[no.clone(), no.clone()]),
            Value::Null,
        ] {
            assert_eq!(says(&nothing, "minor"), None, "{nothing:?}");
        }
        assert_eq!(says(&claims(&[yes]), "minor"), Some(true));
        assert_eq!(says(&claims(&[no]), "minor"), Some(false));
    }

    #[test]
    fn services_call_only_what_names_them() {
        let calls = |service| -> Vec<&str> {
            PUB.iter()
                .filter(|m| m.serves(service))
                .map(|m| m.name)
                .collect()
        };
        assert_eq!(
            calls(FOLLOWER),
            ["kinds", "list", "versions", "manifest", "has", "get"]
        );
        assert!(calls(BUILDER).contains(&"space") && calls(TOOLS).contains(&"space"));
        assert_eq!(calls(PREVIEWER), ["versions", "manifest", "get"]);
        assert!(!calls(BUILDER).contains(&"deliver") && calls(TOOLS).contains(&"deliver"));
        assert_eq!(calls(SETUP), ["forget"]);
        assert!(calls("").is_empty());
        assert_eq!(Method::of(PUB, "delete"), None);
    }
}
