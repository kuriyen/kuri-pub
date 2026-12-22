//! What setup agrees on with who calls it, and with whom it calls: the
//! methods of the Kuri Link app [`APP`], which the setup page and the native
//! app on an owner's device reach it by, and [`FORGET`], which it asks of
//! every service.
//!
//! Every method of [`APP`] is an owner's ([`METHODS`]), what only shows the
//! household included, but for two that are for anyone in the home:
//! [`APPS`] tells a device what it may use itself, and [`LOOK_TICKET`] lets
//! its person look at what was made for them. A change is answered with
//! [`Made`] as soon as it is done, or a few seconds after the household's log
//! holds it. One not done by then is `done: false`, and [`HOUSEHOLD`] says
//! what it waits for.
//!
//! A refusal is a [`Fault`], `<code>: <detail>`, as every service of pub's
//! answers. kuri-dot's own refusals are passed on with their codes:
//! `bad_name`, `not_found`, `name_used`, `conflict`, `no_change`,
//! `last_owner`, `minor_owner`.
//!
//! These types are to move to the contract crate, `kuri-pub`, with the
//! tables of the other services.

use kuri_pub::access::{self, Method, MethodKind};
use kuri_pub::{Code, Fault};
use serde::{Deserialize, Serialize};

pub use crate::household::Role;

/// The Kuri Link app setup serves.
pub const APP: &str = "pub-setup";

/// `call`: which apps the calling device may use; [`Apps`].
pub const APPS: &str = "apps";
/// `call`: a ticket that pairs the preview page, for the caller's own person
/// and with what a preview of theirs may use; no arguments, [`Issued`]. One
/// they asked for before and no one redeemed is withdrawn. `not_found` in a
/// home that does not run the previewer, which comes with the builder, or has
/// no address for the preview page.
pub const LOOK_TICKET: &str = "look_ticket";
/// `call`: the household and where its changes stand; [`Household`].
pub const HOUSEHOLD: &str = "household";
/// `call`: adds a person; [`AddPersonArgs`], [`Made`].
pub const ADD_PERSON: &str = "add_person";
/// `call`: removes a person, and all that was theirs; [`PersonArgs`], [`Made`].
pub const REMOVE_PERSON: &str = "remove_person";
/// `call`: says whether a person is under age; [`SetMinorArgs`], [`Made`].
pub const SET_MINOR: &str = "set_minor";
/// `call`: makes a person an owner, or no longer one; [`SetOwnerArgs`],
/// [`Made`].
pub const SET_OWNER: &str = "set_owner";
/// `call`: the home runs a service from now on; [`ServiceArgs`], [`Made`].
pub const ADD_SERVICE: &str = "add_service";
/// `call`: the home stops running a service; [`ServiceArgs`], [`Made`].
pub const REMOVE_SERVICE: &str = "remove_service";
/// `call`: gives a person a service; [`GiveArgs`], [`Made`].
pub const GIVE: &str = "give";
/// `call`: takes a service back from a person; [`GiveArgs`], [`Made`].
pub const TAKE_BACK: &str = "take_back";
/// `call`: a ticket that pairs one device; [`PairArgs`], [`Issued`].
pub const PAIR: &str = "pair";
/// `call`: withdraws a ticket not yet redeemed; [`TicketArgs`], [`Made`].
pub const WITHDRAW: &str = "withdraw";
/// `call`: unpairs a device; [`DeviceArgs`], [`Made`].
pub const UNPAIR: &str = "unpair";

/// Every method of [`APP`], each an owner's but two: who lives in the home,
/// their devices and what each has are for owners alone to see.
///
/// [`LOOK_TICKET`] is a member's, since it writes a ticket and gives no one
/// more than they have: a preview only reads, for the person who asked. But
/// what holds it is not what holds members' methods. The setup page has it,
/// which has none of those, since an owner asks there; and the app's page has
/// it not, as code a change can reach is to pair nothing. So
/// [`grants`](crate::grants) knows it by name.
pub const METHODS: &[Method] = &[
    Method {
        name: APPS,
        kind: MethodKind::Read,
        services: &[],
    },
    Method {
        name: LOOK_TICKET,
        kind: MethodKind::Member,
        services: &[],
    },
    owners(HOUSEHOLD),
    owners(ADD_PERSON),
    owners(REMOVE_PERSON),
    owners(SET_MINOR),
    owners(SET_OWNER),
    owners(ADD_SERVICE),
    owners(REMOVE_SERVICE),
    owners(GIVE),
    owners(TAKE_BACK),
    owners(PAIR),
    owners(WITHDRAW),
    owners(UNPAIR),
];

const fn owners(name: &'static str) -> Method {
    Method {
        name,
        kind: MethodKind::Owner,
        services: &[],
    }
}

/// `call`, of every app of every service: the person no longer has the
/// service, which is to drop what it keeps of them; [`ForgetArgs`]. What it
/// answers is not read. A service that has answered the same number for that
/// person, or a later one, answers again and does nothing.
pub const FORGET: &str = "forget";

/// [`FORGET`], as each service's table is to have it.
pub const FORGETS: &[Method] = &[Method {
    name: FORGET,
    kind: MethodKind::Service,
    services: &[access::SETUP],
}];

/// Arguments of [`FORGET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgetArgs {
    /// The person's name.
    pub person: String,
    /// The number of the change that took the service from them.
    pub number: u64,
}

/// The reply to [`APPS`]. More may be said here later; a reader takes no
/// notice of what it does not know.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apps {
    /// By name, the Kuri Link apps of which the calling device may use
    /// anything, for the person it is paired for. [`APP`] is one of them for
    /// a device that has its owner methods, and for no other.
    pub apps: Vec<String>,
}

/// Arguments of [`APPS`], [`LOOK_TICKET`] and [`HOUSEHOLD`]: none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoArgs {}

/// Arguments of [`ADD_PERSON`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddPersonArgs {
    /// Their name: 1 to 64 of `a-z`, `0-9` and `-`, never given before.
    pub person: String,
    /// Whether they are under age. A person is, until an owner says
    /// otherwise.
    #[serde(default = "yes")]
    pub minor: bool,
    /// Whether they are an owner, who is an adult.
    #[serde(default)]
    pub owner: bool,
}

fn yes() -> bool {
    true
}

/// Arguments of [`REMOVE_PERSON`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonArgs {
    /// Their name.
    pub person: String,
}

/// Arguments of [`SET_MINOR`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetMinorArgs {
    /// Their name.
    pub person: String,
    /// Whether they are under age.
    pub minor: bool,
}

/// Arguments of [`SET_OWNER`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetOwnerArgs {
    /// Their name.
    pub person: String,
    /// Whether they are an owner.
    pub owner: bool,
}

/// Arguments of [`ADD_SERVICE`] and [`REMOVE_SERVICE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceArgs {
    /// The service's name.
    pub service: String,
}

/// Arguments of [`GIVE`] and [`TAKE_BACK`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiveArgs {
    /// Their name.
    pub person: String,
    /// The service's name.
    pub service: String,
}

/// Arguments of [`PAIR`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairArgs {
    /// Whom the device is for.
    pub person: String,
    /// What it is paired as.
    pub role: Role,
    /// The agent's name, for the role `agent` and no other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Which of the page's addresses the link opens, one of those
    /// [`Household::pages`] lists; the first of them without this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// Arguments of [`WITHDRAW`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketArgs {
    /// The ticket's name ([`Issued::name`]).
    pub ticket: String,
}

/// Arguments of [`UNPAIR`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceArgs {
    /// The device's key.
    pub device: String,
}

/// The reply to a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    /// The change's number in the household's log.
    pub number: u64,
    /// Whether it is done: the gateway serves by it, and every service has
    /// forgotten whom it had to.
    pub done: bool,
}

/// The reply to [`PAIR`]: a ticket for one device, good for ten minutes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issued {
    /// The number of the change that wrote it into the household's log.
    pub number: u64,
    /// Whether that change is done. The ticket can be redeemed before.
    pub done: bool,
    /// The ticket itself, which whoever holds it can redeem: what a phone
    /// scans, or an agent's program is given.
    pub ticket: String,
    /// The link that opens it in a browser, for a page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// The ticket's name, which pairs nothing.
    pub name: String,
    /// Until when it can be redeemed, in milliseconds since 1970.
    pub expires: u64,
}

/// Without the ticket, which a log must not hold.
impl std::fmt::Debug for Issued {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Issued")
            .field("number", &self.number)
            .field("done", &self.done)
            .field("name", &self.name)
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

/// The reply to [`HOUSEHOLD`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Household {
    /// The number of the last change in the log.
    pub number: u64,
    /// The last change that is done, as are all before it.
    pub done: u64,
    /// Everyone in the home, by name.
    pub persons: Vec<PersonItem>,
    /// Every service the home can run, by name.
    pub services: Vec<ServiceItem>,
    /// Where the pages are opened, for a ticket's link.
    pub pages: Pages,
    /// What the changes not yet done wait for a service to forget.
    pub waiting: Vec<WaitingItem>,
    /// What keeps setup from going on, for people; nothing while it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

/// A person, in [`Household::persons`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonItem {
    /// Their name.
    pub person: String,
    /// Whether they are under age.
    pub minor: bool,
    /// Whether they are an owner, who has every service the home runs.
    pub owner: bool,
    /// The services given to them by name, which they keep when they stop
    /// being an owner.
    pub services: Vec<String>,
    /// Their devices, and the agents that act for them.
    pub devices: Vec<DeviceItem>,
    /// The tickets for them that are not redeemed yet.
    pub tickets: Vec<TicketItem>,
}

/// A device, in [`PersonItem::devices`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceItem {
    /// Its key.
    pub device: String,
    /// What it is paired as.
    pub role: Role,
    /// The agent's name, for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Whether the gateway holds it as what it is here. One it does not may
    /// use nothing, and is to be unpaired, or paired again.
    pub paired: bool,
}

/// A ticket, in [`PersonItem::tickets`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketItem {
    /// Its name.
    pub ticket: String,
    /// What it pairs a device as.
    pub role: Role,
    /// The agent's name, for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Until when it can be redeemed, in milliseconds since 1970.
    pub expires: u64,
}

/// A service, in [`Household::services`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceItem {
    /// Its name.
    pub service: String,
    /// Whether the home runs it.
    pub runs: bool,
}

/// The addresses of a home's pages, each page's first the one a link opens
/// unless another is asked for. No two pages have a host name in common.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pages {
    /// The setup page's.
    #[serde(default)]
    pub setup: Vec<String>,
    /// The app's page's.
    #[serde(default)]
    pub page: Vec<String>,
    /// The preview's.
    #[serde(default)]
    pub preview: Vec<String>,
}

/// What a change waits for, in [`Household::waiting`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingItem {
    /// The number of the change that is owed.
    pub number: u64,
    /// The service that has yet to forget the person.
    pub service: String,
    /// The person's name.
    pub person: String,
    /// Why it has not, when it was last asked; nothing before it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// The caller is not an owner, or not on a device setup answers.
pub const NOT_OWNER: &str = "not_owner";
/// The household's log did not answer, so a change may have been made or
/// not. [`HOUSEHOLD`] says once it is known.
pub const UNANSWERED: &str = "unanswered";
/// The home's gateway refused, or could not be asked. Nothing was changed.
pub const GATEWAY: &str = "gateway";

/// A fault with `code`, one of pub's or one of this module's.
pub(crate) fn fault(code: &str, detail: impl Into<String>) -> Fault {
    Fault::new(Code::parse(code), detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever leaves it out adds a minor.
    #[test]
    fn a_person_is_a_minor_until_said_otherwise() {
        let args: AddPersonArgs = serde_json::from_str(r#"{"person": "bo"}"#).unwrap();
        assert!(args.minor && !args.owner);
    }

    #[test]
    fn a_later_answer_may_say_more() {
        let later = r#"{"apps": ["pub"], "since": 3}"#;
        let apps: Apps = serde_json::from_str(later).unwrap();
        assert_eq!(apps.apps, ["pub"]);
    }

    #[test]
    fn a_ticket_is_not_in_what_is_logged() {
        let issued = Issued {
            number: 3,
            done: true,
            ticket: "KURI-LINK:SECRET".into(),
            link: Some("https://setup.example/#KURI-LINK:SECRET".into()),
            name: "0a1b".into(),
            expires: 1,
        };
        let shown = format!("{issued:?}");
        assert!(!shown.contains("SECRET") && shown.contains("0a1b"));
    }

    #[test]
    fn every_method_but_two_is_an_owners() {
        for method in METHODS {
            let kind = match method.name {
                APPS => MethodKind::Read,
                LOOK_TICKET => MethodKind::Member,
                _ => MethodKind::Owner,
            };
            assert_eq!(method.kind, kind, "{}", method.name);
            assert!(method.services.is_empty(), "{}", method.name);
        }
        assert!(FORGETS[0].serves(access::SETUP) && FORGETS[0].kind == MethodKind::Service);
    }
}
