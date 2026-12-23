//! The contract of the home's setup (docs/setup.md, "The setup service"), as
//! the Kuri Link app [`APP`], which the setup page and the native app on an
//! owner's device reach it by.
//!
//! Every method is an owner's ([`access::PUB_SETUP`](crate::access::PUB_SETUP)),
//! what only shows the household included, but for two that are for anyone in
//! the home: [`APPS`] tells a device what it may use itself, and
//! [`LOOK_TICKET`] lets its person look at what was made for them. A change is
//! answered with [`Made`] as soon as it is done, or a few seconds after the
//! household's log holds it. One not done by then is `done: false`, and
//! [`HOUSEHOLD`] says what it waits for.
//!
//! What it refuses with, beside what [`args`](crate::args) says of arguments:
//!
//! - [`Code::NotOwner`](crate::Code::NotOwner): the caller is not an owner, or
//!   not on a device setup answers; or this is only for one.
//! - [`Code::NoPerson`](crate::Code::NoPerson): what is asked is about the
//!   calling device, and it is no one's in this home.
//! - [`Code::Unanswered`](crate::Code::Unanswered): the household's log did not
//!   answer, so a change may have been made or not. [`HOUSEHOLD`] says once it
//!   is known. Or the library did not, to [`ADD_LIBRARY`].
//! - [`Code::Gateway`](crate::Code::Gateway): the home's gateway refused, or
//!   could not be asked. Nothing was changed.
//! - [`Code::NotStarted`](crate::Code::NotStarted): a service could not start
//!   where it runs, and was not added. What it said is the detail.
//! - [`Code::Storage`](crate::Code::Storage): the household's log could not be
//!   read, or its disk failed. Nothing was changed.
//!
//! The rules of the household are the log's, and its refusals are passed on
//! with their codes: `bad_name`, `not_found`, `name_used`, `conflict`,
//! `no_change`, `last_owner`, `minor_owner`, `minor_agent`. So are the library's
//! and the drive's of a folder, to [`ADD_LIBRARY`].

use serde::{Deserialize, Serialize};

pub use crate::library::{AddLibraryArgs, LibraryFolders, Need, Needed};

/// The Kuri Link app setup serves.
pub const APP: &str = "pub-setup";

/// Which apps the calling device may use: () → [`Apps`].
pub const APPS: &str = "apps";
/// A ticket that pairs the preview page, for the caller's own person and with
/// what a preview of theirs may use: () → [`Issued`]. Asked again while the
/// last is not redeemed and good for a while yet, it answers with that one.
/// [`Code::NotFound`](crate::Code::NotFound) in a home that does not run the
/// previewer, which comes with the builder, or has no address for the preview
/// page.
pub const LOOK_TICKET: &str = "look_ticket";
/// The household, and where its changes stand: () → [`Household`].
pub const HOUSEHOLD: &str = "household";
/// Adds a person: [`AddPersonArgs`] → [`Made`].
pub const ADD_PERSON: &str = "add_person";
/// Removes a person, and all that was theirs: [`PersonArgs`] → [`Made`].
pub const REMOVE_PERSON: &str = "remove_person";
/// Says whether a person is under age: [`SetMinorArgs`] → [`Made`]. No agent is
/// for a minor, so the programs that act for whoever is made one are unpaired.
pub const SET_MINOR: &str = "set_minor";
/// Makes a person an owner, or no longer one: [`SetOwnerArgs`] → [`Made`].
pub const SET_OWNER: &str = "set_owner";
/// Says what people call someone, a person or an agent, or that it is their
/// name and nothing else: [`SetDisplayArgs`] → [`Made`].
pub const SET_DISPLAY: &str = "set_display";
/// Adds an agent, which talks in chat as itself: [`AddAgentArgs`] → [`Made`].
/// A ticket for its program is asked for after that, with [`PAIR`].
/// [`Code::MinorAgent`](crate::Code::MinorAgent) for a minor.
pub const ADD_AGENT: &str = "add_agent";
/// Removes an agent, with the programs that are paired as it: [`AgentArgs`] →
/// [`Made`].
pub const REMOVE_AGENT: &str = "remove_agent";
/// The home runs a service from now on: [`ServiceArgs`] → [`Made`]. One that
/// runs where the files are is started there, which may take most of a minute;
/// [`Code::NotStarted`](crate::Code::NotStarted) if it cannot be.
pub const ADD_SERVICE: &str = "add_service";
/// The home stops running a service: [`ServiceArgs`] → [`Made`].
pub const REMOVE_SERVICE: &str = "remove_service";
/// Makes a library of a folder of books: [`AddLibraryArgs`] →
/// [`LibraryFolders`], what the library says it made. It may take a minute.
/// Setup asks the drive first, in a home that has one, and it shares nothing
/// that meets the folder from then on. Asked again with the same name and
/// folder, it answers with the library there is.
///
/// [`Code::NotApart`](crate::Code::NotApart) for a folder that is, holds or is
/// inside one the drive shares, or another library's;
/// [`Code::NotFound`](crate::Code::NotFound) in a home without the library, or
/// for a folder that is not there; [`Code::Conflict`](crate::Code::Conflict)
/// for a name another library has; [`Code::NotReady`](crate::Code::NotReady)
/// while the library or the drive does not answer or is not set up. Nothing
/// was made then. [`Code::Unanswered`](crate::Code::Unanswered) if the library
/// was asked and did not answer: setup asks it again until it does.
pub const ADD_LIBRARY: &str = "add_library";
/// Gives a person a service: [`GiveArgs`] → [`Made`].
/// [`Code::NotOwner`](crate::Code::NotOwner) for one that owners alone use, who
/// all have it.
pub const GIVE: &str = "give";
/// Takes a service back from a person: [`GiveArgs`] → [`Made`].
pub const TAKE_BACK: &str = "take_back";
/// A ticket that pairs one device: [`PairArgs`] → [`Issued`].
/// [`Code::MinorAgent`](crate::Code::MinorAgent) for a program that is to act
/// for a minor.
pub const PAIR: &str = "pair";
/// Withdraws a ticket not yet redeemed: [`TicketArgs`] → [`Made`].
pub const WITHDRAW: &str = "withdraw";
/// Unpairs a device: [`DeviceArgs`] → [`Made`].
pub const UNPAIR: &str = "unpair";

/// The methods, all of them calls.
pub const CALLS: [&str; 18] = [
    APPS,
    LOOK_TICKET,
    HOUSEHOLD,
    ADD_PERSON,
    REMOVE_PERSON,
    SET_MINOR,
    SET_OWNER,
    SET_DISPLAY,
    ADD_AGENT,
    REMOVE_AGENT,
    ADD_SERVICE,
    REMOVE_SERVICE,
    ADD_LIBRARY,
    GIVE,
    TAKE_BACK,
    PAIR,
    WITHDRAW,
    UNPAIR,
];

/// What a device is paired as. It never changes: a device paired as one is
/// removed, and paired again to be another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The native app on a person's phone or computer.
    App,
    /// The setup page, for its person.
    Setup,
    /// The app's web page, for its person.
    Page,
    /// The preview page.
    Preview,
    /// A program that acts for a person, and is no device of theirs.
    Agent,
    /// What this version of the contract does not know. Asked for, it is
    /// refused.
    #[serde(other)]
    Other,
}

/// The reply to [`APPS`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apps {
    /// By name, the Kuri Link apps of which the calling device may use
    /// anything, for the person it is paired for. [`APP`] is one of them for
    /// a device that has its owner methods, and for no other.
    pub apps: Vec<String>,
}

/// Arguments of [`ADD_PERSON`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddPersonArgs {
    /// Their name: 1 to 64 of `a-z`, `0-9` and `-`, the first no `-`, never
    /// given before.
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonArgs {
    /// Their name.
    pub person: String,
}

/// Arguments of [`SET_MINOR`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMinorArgs {
    /// Their name.
    pub person: String,
    /// Whether they are under age.
    pub minor: bool,
}

/// Arguments of [`SET_OWNER`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetOwnerArgs {
    /// Their name.
    pub person: String,
    /// Whether they are an owner.
    pub owner: bool,
}

/// Arguments of [`SET_DISPLAY`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetDisplayArgs {
    /// The person's name, or the agent's.
    pub name: String,
    /// What people call them: 1 to 64 characters on one line, in any script.
    /// Left out, they are called by their name again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// Arguments of [`ADD_AGENT`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddAgentArgs {
    /// Whose it is: an adult.
    pub person: String,
    /// Its name, as a person's is, and never given before to either.
    pub agent: String,
}

/// Arguments of [`REMOVE_AGENT`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentArgs {
    /// Its name.
    pub agent: String,
}

/// Arguments of [`ADD_SERVICE`] and [`REMOVE_SERVICE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceArgs {
    /// The service's name.
    pub service: String,
}

/// Arguments of [`GIVE`] and [`TAKE_BACK`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GiveArgs {
    /// Their name.
    pub person: String,
    /// The service's name.
    pub service: String,
}

/// Arguments of [`PAIR`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairArgs {
    /// Whom the device is for.
    pub person: String,
    /// What it is paired as. A minor has no `agent`.
    pub role: Role,
    /// The agent's name, for the role `agent` and no other. One that
    /// [`ADD_AGENT`] added is that person's own, and talks in chat. Any other
    /// is a program that only acts for the person, and may be called the same
    /// for everyone; no person's name, nor one of someone removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Which of the page's addresses the link opens, one of those
    /// [`Household::pages`] lists; the first of them without this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// Arguments of [`WITHDRAW`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TicketArgs {
    /// The ticket's name ([`Issued::name`]).
    pub ticket: String,
}

/// Arguments of [`UNPAIR`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceArgs {
    /// The device's key.
    pub device: String,
}

/// The reply to a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    /// The change's number in the household's log.
    pub number: u64,
    /// Whether it is done: the gateway serves by it, every service has
    /// forgotten whom it had to, and one that was added or removed was started
    /// or stopped, if setup does that.
    pub done: bool,
}

/// The reply to [`PAIR`] and [`LOOK_TICKET`]: a ticket for one device, good for
/// ten minutes.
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// What the changes not yet done wait for.
    pub waiting: Vec<WaitingItem>,
    /// What keeps setup from going on, for people; nothing while it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

/// A person, in [`Household::persons`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonItem {
    /// Their name, which says who they are.
    pub person: String,
    /// What people call them, if it is not their name. Two may be called the
    /// same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// Whether they are under age. A minor reaches no agent: they have none,
    /// talk with none in chat, and no program acts for them.
    pub minor: bool,
    /// Whether they are an owner, who has every service the home runs.
    pub owner: bool,
    /// Their agents, which talk in chat as themselves, by name.
    pub agents: Vec<AgentItem>,
    /// The services given to them by name, which they keep when they stop
    /// being an owner.
    pub services: Vec<String>,
    /// Their devices, and the programs that act for them.
    pub devices: Vec<DeviceItem>,
    /// The tickets for them that are not redeemed yet.
    pub tickets: Vec<TicketItem>,
}

/// An agent, in [`PersonItem::agents`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentItem {
    /// Its name.
    pub agent: String,
    /// What people call it, if it is not its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// A device, in [`PersonItem::devices`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceItem {
    /// Its name.
    pub service: String,
    /// Whether the home has it: it was added, and not removed since.
    pub added: bool,
    /// Whether it runs, as far as setup knows. Setup starts and stops what runs
    /// where the files are, and asks how it stands. The library runs unless it
    /// did not answer when setup last asked it. Of any other setup knows that
    /// it was added. The drive and the library do not run for anyone
    /// until the drive was told which folders are the library's.
    pub runs: bool,
    /// Whether it can be given to someone. Not what owners alone use, which
    /// they all have, nor what this setup does not know.
    pub given: bool,
    /// Why one that was added does not run, if setup knows; for people, and
    /// perhaps several lines. Or, of a drive that runs, why it could not be
    /// told since that the library has other folders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What it needs before it is of use, as it said last, for an owner to see
    /// to. Only the library says so. It may need something again after it was
    /// of use, as when its reading server stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<Need>,
}

/// The addresses of a home's pages, each page's first the one a link opens
/// unless another is asked for. No two pages have a host name in common.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pages {
    /// The setup page's.
    pub setup: Vec<String>,
    /// The app's page's.
    pub page: Vec<String>,
    /// The preview's.
    pub preview: Vec<String>,
}

/// What a service has yet to do, in [`WaitingItem::to`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum To {
    /// Forget someone who no longer has it.
    Forget,
    /// Start, where the files are; or, for the drive and the library, be
    /// ready for the first request: [`ServiceItem::runs`].
    Start,
    /// Stop there.
    Stop,
    /// What this version of the contract does not know.
    #[serde(other)]
    Other,
}

/// What a change waits for, in [`Household::waiting`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingItem {
    /// The number of the change that is owed.
    pub number: u64,
    /// The service that it waits for.
    pub service: String,
    /// What the service has yet to do.
    pub to: To,
    /// Whom it has yet to forget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// Why it has not, when it was last asked; nothing before it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[cfg(test)]
mod tests {
    use ciborium::Value;

    use super::*;
    use crate::args;

    /// Whoever leaves it out adds a minor.
    #[test]
    fn a_person_is_a_minor_until_said_otherwise() {
        let only = Value::Map(vec![("person".into(), "bo".into())]);
        let args: AddPersonArgs = args::read(only).unwrap();
        assert!(args.minor && !args.owner);
    }

    #[test]
    fn a_ticket_is_not_in_what_is_printed() {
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
}
