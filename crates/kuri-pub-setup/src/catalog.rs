//! The services a home can run, and what each answers.
//!
//! The household says by name which services the home runs. What a method of
//! theirs is for is in the contract's tables ([`kuri_pub::access`]); which
//! apps a name stands for is said here. A service this setup does not know
//! cannot be added. One the log already has, from a newer setup say, gives no
//! device anything, and is not asked to forget anyone: a change that waits
//! for it waits until the service is removed or setup knows it again.

use std::collections::BTreeSet;

use kuri_link::Scope;
use kuri_pub::access::{self, Method, MethodKind};
use kuri_pub::forget::FORGET;
use kuri_pub::{drive, files, library, methods, preview, setup, tinker};

use crate::grants::{self, Served, Services};
use crate::log;

/// The depot, which keeps what pub publishes.
pub const PUB: &str = "pub";
/// The library.
pub const LIBRARY: &str = "library";
/// The drive.
pub const DRIVE: &str = "drive";
/// The bridge to the home's assistant, through which owners talk with it.
pub const TINKER: &str = "tinker";

/// Chat, which kuri-dot serves, as the app of the same name.
///
/// A home whose kuri-dot has it runs it, without anyone adding it. As soon as
/// a household runs any service, kuri-dot has chat for those who have the
/// service of this name and for no one else; before, for everyone.
pub const CHAT: &str = "chat";
/// How chat is asked to `forget`.
const FORGET_CHAT: &str = "chat.forget";

/// Calendars, which kuri-dot serves as chat, and has for those who have the
/// service of this name.
pub const CALENDAR: &str = "calendar";
/// Notes, in the same way.
pub const NOTE: &str = "note";

/// The services kuri-dot serves beside the household, in the order a home
/// begins to run them.
pub const DOTS: [&str; 3] = [CHAT, CALENDAR, NOTE];

/// Of [`DOTS`], those that are asked to forget no one. Kuri-dot asks the
/// household each time who has them, so whoever lost one is there for nobody
/// from that moment, and has it as it was if it is given back.
const FORGETS_NO_ONE: [&str; 2] = [CALENDAR, NOTE];

/// Chat's methods, by kuri-dot's own rule: they are for a person, in the
/// native app and on the app's page. So those that only read are a member's
/// as well. A preview would have them otherwise, and that is code no one has
/// checked, reading what people say to each other. It is the same of
/// [`CALENDARS`] and [`NOTES`].
const CHATS: &[Method] = &[
    member("chat.people"),
    member("chat.direct"),
    member("chat.group"),
    member("chat.add"),
    member("chat.remove"),
    member("chat.list"),
    member("chat.get"),
    member("chat.messages"),
    member("chat.around"),
    member("chat.say"),
    member("chat.edit"),
    member("chat.recall"),
    member("chat.react"),
    member("chat.read"),
    member("chat.changes"),
    member("chat.follow"),
    member("chat.upload"),
    member("chat.download"),
    Method {
        name: FORGET_CHAT,
        kind: MethodKind::Service,
        services: &[access::SETUP],
    },
];

/// The calendars' methods.
const CALENDARS: &[Method] = &[
    member("calendar.people"),
    member("calendar.list"),
    member("calendar.look"),
    member("calendar.make"),
    member("calendar.name"),
    member("calendar.share"),
    member("calendar.delete"),
    member("calendar.between"),
    member("calendar.busy"),
    member("calendar.get"),
    member("calendar.add"),
    member("calendar.change"),
    member("calendar.cancel"),
    member("calendar.answer"),
    member("calendar.follow"),
];

/// The notes' methods.
const NOTES: &[Method] = &[
    member("note.people"),
    member("note.list"),
    member("note.get"),
    member("note.make"),
    member("note.title"),
    member("note.write"),
    member("note.add"),
    member("note.reword"),
    member("note.tick"),
    member("note.move"),
    member("note.remove"),
    member("note.share"),
    member("note.unshare"),
    member("note.delete"),
    member("note.follow"),
];

const fn member(name: &'static str) -> Method {
    Method {
        name,
        kind: MethodKind::Member,
        services: &[],
    }
}

/// What keeps something of whoever has pub, in the order it is asked to
/// forget them, each once the one before has answered. The builder may be
/// about to offer the depot a candidate made for them, which has to be there
/// before the depot drops what it holds. The previewer reads from the depot.
pub const IN_TURN: [&str; 3] = [access::BUILDER, PUB, access::PREVIEWER];

/// The services that can run where the files are, each with what the program
/// that runs them there calls it. The depot does pub's work.
const THERE: [(&str, &str); 2] = [(PUB, "depot"), (DRIVE, "drive")];

/// The services a home can run, by name.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    services: Services,
    /// Those that run where the files are.
    there: BTreeSet<String>,
}

impl Catalog {
    /// pub's services, and kuri-dot's. Those of "Ask for a change", which are the
    /// builder, its previewer and the bridge to the assistant, are among them
    /// if there is an app the builder may change: `builder` names those as
    /// [`kuri_pub::build::app_for`] does.
    pub fn new(builder: impl IntoIterator<Item = String>) -> Catalog {
        let one = |app: &str, table| vec![served(app, table)];
        let mut services = Services::from([
            (PUB.to_owned(), one(methods::APP, access::PUB)),
            (LIBRARY.to_owned(), one(library::APP, access::LIBRARY)),
            (DRIVE.to_owned(), one(drive::APP, access::DRIVE)),
            (CHAT.to_owned(), one(CHAT, CHATS)),
            (CALENDAR.to_owned(), one(CALENDAR, CALENDARS)),
            (NOTE.to_owned(), one(NOTE, NOTES)),
        ]);
        let builds: Vec<Served> = builder
            .into_iter()
            .map(|app| served(&app, access::BUILD))
            .collect();
        if !builds.is_empty() {
            services.insert(access::BUILDER.to_owned(), builds);
            services.insert(
                access::PREVIEWER.to_owned(),
                one(preview::APP, access::PREVIEW),
            );
            services.insert(TINKER.to_owned(), one(tinker::APP, access::TINKER));
        }
        Catalog::from(services)
    }

    /// The same, for a home where the program that runs services where the
    /// files are runs `there`. Refused is one that cannot run there.
    pub fn running_there(
        mut self,
        there: impl IntoIterator<Item = String>,
    ) -> Result<Catalog, String> {
        self.there = there.into_iter().collect();
        let mut names = self.there.iter();
        match names.find(|name| Catalog::called_there(name).is_none()) {
            None => Ok(self),
            Some(name) => {
                let can: Vec<&str> = THERE.iter().map(|(name, _)| *name).collect();
                let can = can.join(" and ");
                Err(format!(
                    "{name:?} cannot run where the files are: {can} can"
                ))
            }
        }
    }

    /// The services that run where the files are.
    pub fn there(&self) -> impl Iterator<Item = &str> {
        self.there.iter().map(String::as_str)
    }

    /// Whether `service` runs where the files are.
    pub fn is_there(&self, service: &str) -> bool {
        self.there.contains(service)
    }

    /// What the program that runs services where the files are calls
    /// `service`; nothing for one that cannot run there.
    pub fn called_there(service: &str) -> Option<&'static str> {
        let named = THERE.iter().find(|(name, _)| *name == service);
        named.map(|(_, there)| *there)
    }

    /// Whether a home can run `service`.
    pub fn knows(&self, service: &str) -> bool {
        self.services.contains_key(service)
    }

    /// The services' names.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.services.keys().map(String::as_str)
    }

    /// The apps of `service`; none of one this setup does not know.
    pub fn apps(&self, service: &str) -> Vec<String> {
        let served = self.services.get(service).into_iter().flatten();
        served.map(|s| s.app.clone()).collect()
    }

    /// The apps to ask, in turn, to forget someone whom `service` has to, each
    /// with the service whose it is. Of the services another's asks as well
    /// ([`Catalog::asked_with`]), those the home runs. Empty for one that is
    /// asked to forget no one, and `None` for one this setup does not know.
    pub fn in_turn(
        &self,
        service: &str,
        running: &BTreeSet<String>,
    ) -> Option<Vec<(String, String)>> {
        if !self.knows(service) {
            return None;
        }
        let in_turn = match service {
            PUB => IN_TURN.as_slice(),
            _ => &[service],
        };
        let asked = in_turn
            .iter()
            .filter(|one| !FORGETS_NO_ONE.contains(*one))
            .filter(|one| **one == service || running.contains(**one))
            .flat_map(|one| {
                let apps = self.apps(one).into_iter();
                apps.map(|app| ((*one).to_owned(), app))
            });
        Some(asked.collect())
    }

    /// The method by which `app` is asked to forget someone.
    pub fn forget(app: &str) -> &'static str {
        match app {
            CHAT => FORGET_CHAT,
            _ => FORGET,
        }
    }

    /// The service, if there is one, that `service` is asked with to forget
    /// someone, and not by itself, when both have to.
    pub fn asked_with(service: &str) -> Option<&'static str> {
        (service != PUB && IN_TURN.contains(&service)).then_some(PUB)
    }

    /// Whether giving `service` to someone gives them anything: whether it has
    /// a method that is not an owner's or another service's.
    pub fn is_given(&self, service: &str) -> bool {
        let served = self.services.get(service).into_iter().flatten();
        let mut methods = served.flat_map(|s| s.methods);
        methods.any(|m| !matches!(m.kind, MethodKind::Owner | MethodKind::Service))
    }

    /// What a home that runs `running` serves its devices: those services,
    /// and setup, which is in no log since a home without it has none.
    pub fn serving(&self, running: &BTreeSet<String>) -> Services {
        let mut serving = Services::from([(
            access::SETUP.to_owned(),
            vec![served(setup::APP, access::PUB_SETUP)],
        )]);
        for (name, served) in &self.services {
            if running.contains(name) {
                serving.insert(name.clone(), served.clone());
            }
        }
        serving
    }

    /// What the client setup calls others with may use: the household's log,
    /// whatever names setup at the services a home can run, `forget` at each
    /// among it, and the program that runs services where the files are, in a
    /// home that has one. It is the same whichever services the home runs, so
    /// setup need not pair again for each it adds.
    pub fn for_setup(&self) -> Scope {
        let mut services = self.services.clone();
        services.insert(log::APP.to_owned(), vec![served(log::APP, log::METHODS)]);
        if !self.there.is_empty() {
            let program = vec![served(files::APP, access::FILES)];
            services.insert(files::APP.to_owned(), program);
        }
        grants::service(access::SETUP, &services)
    }
}

/// These services, whatever they are.
impl From<Services> for Catalog {
    fn from(services: Services) -> Catalog {
        let there = BTreeSet::new();
        Catalog { services, there }
    }
}

fn served(app: &str, methods: &'static [Method]) -> Served {
    Served {
        app: app.to_owned(),
        methods,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::grants::Holder;
    use crate::household::Role;

    fn running(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// Tables of [`access`] that are no service's here, each with why.
    const LEFT_OUT: [(&str, &str); 2] = [
        ("PUB_SETUP", "it is setup's own, which every home has"),
        ("FILES", "it starts the services, and is none an owner adds"),
    ];

    /// What kuri-dot serves, with its table here.
    const OF_DOTS: [(&str, &[Method]); 3] = [(CHAT, CHATS), (CALENDAR, CALENDARS), (NOTE, NOTES)];

    /// An app pub gains is given to no one until it is some service's here,
    /// and nothing else would say so: its own tests pair devices by hand. So
    /// the tables are taken from where they are written. A new one fails this
    /// until it is known, or is in [`LEFT_OUT`].
    #[test]
    fn every_app_of_pubs_is_known() {
        let written: BTreeSet<&str> = include_str!("../../kuri-pub/src/access.rs")
            .lines()
            .filter_map(|line| line.strip_prefix("pub const ")?.split_once(": &[Method]"))
            .map(|(table, _)| table)
            .collect();
        let build = "pub-build:app:page";
        let known: [(&str, &str, &[Method]); 6] = [
            ("PUB", methods::APP, access::PUB),
            ("LIBRARY", library::APP, access::LIBRARY),
            ("DRIVE", drive::APP, access::DRIVE),
            ("BUILD", build, access::BUILD),
            ("PREVIEW", preview::APP, access::PREVIEW),
            ("TINKER", tinker::APP, access::TINKER),
        ];
        let left_out = LEFT_OUT.iter().map(|(table, _)| *table);
        let here: BTreeSet<&str> = known.iter().map(|(t, ..)| *t).chain(left_out).collect();
        assert_eq!(written, here);

        let catalog = Catalog::new([build.to_owned()]);
        let mut served: BTreeMap<&str, &[Method]> = catalog
            .services
            .values()
            .flatten()
            .map(|s| (s.app.as_str(), s.methods))
            .collect();
        let known: BTreeMap<&str, &[Method]> = known
            .into_iter()
            .map(|(_, app, methods)| (app, methods))
            .collect();
        // kuri-dot's, whose tables are here.
        for (app, methods) in OF_DOTS {
            assert_eq!(served.remove(app), Some(methods));
        }
        assert_eq!(served, known);
    }

    /// Owners talk with the assistant, in the native app and on the setup
    /// page. What it can change never does, and no one else does, given the
    /// service by name or not.
    #[test]
    fn only_owners_talk_with_the_assistant() {
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        let serving = catalog.serving(&running(&[access::BUILDER, access::PREVIEWER, TINKER]));
        let given: BTreeSet<String> = [TINKER.to_owned()].into();
        for (owner, role, talks) in [
            (true, Role::App, true),
            (true, Role::Setup, true),
            (true, Role::Page, false),
            (true, Role::Preview, false),
            (true, Role::Agent, false),
            (false, Role::App, false),
            (false, Role::Setup, false),
            (false, Role::Page, false),
        ] {
            let who = Holder {
                owner,
                given: given.clone(),
                ..Holder::default()
            };
            let scope = grants::device(role, Some(&who), &serving);
            for method in access::TINKER {
                // A service's, such as `forget`, are no device's.
                let talks = talks && method.kind == MethodKind::Owner;
                let may = scope.allows(tinker::APP, method.name);
                assert_eq!(may, talks, "{role}, an owner: {owner}, {}", method.name);
            }
        }
        // A home that changes no app has no assistant to talk with.
        assert!(!Catalog::new([]).knows(TINKER));
    }

    /// What people say to each other, what they have on and what they note
    /// is theirs to read in their own app and on its page, and nowhere else,
    /// an owner's preview included. Each is given by its own name.
    #[test]
    fn what_kuri_dot_serves_is_for_a_persons_app_and_page() {
        assert_eq!(OF_DOTS.map(|(app, _)| app), DOTS);
        let serving = Catalog::new([]).serving(&running(&DOTS));
        for ((app, methods), owner) in OF_DOTS.into_iter().flat_map(|d| [(d, false), (d, true)]) {
            let who = Holder {
                owner,
                given: [app.to_owned()].into(),
                ..Holder::default()
            };
            for (role, uses) in [
                (Role::App, true),
                (Role::Page, true),
                (Role::Setup, false),
                (Role::Preview, false),
                (Role::Agent, false),
            ] {
                let scope = grants::device(role, Some(&who), &serving);
                for method in methods {
                    let uses = uses && method.kind == MethodKind::Member;
                    let may = scope.allows(app, method.name);
                    assert_eq!(may, uses, "{role}, {}", method.name);
                }
                for (other, methods) in OF_DOTS.into_iter().filter(|(o, _)| *o != app) {
                    let may = methods.iter().any(|m| scope.allows(other, m.name));
                    assert_eq!(may, uses && owner, "{role}, {other} with {app}");
                }
            }
            // An agent of theirs is in each as itself.
            let scope = grants::dot(Some(&who), &serving);
            for method in methods {
                let uses = method.kind == MethodKind::Member;
                assert_eq!(scope.allows(app, method.name), uses, "{}", method.name);
            }
        }
        let without = Holder::default();
        let scope = grants::device(Role::Page, Some(&without), &serving);
        for (app, methods) in OF_DOTS {
            assert!(!scope.allows(app, methods[0].name), "{app} was not given");
        }
    }

    /// Setup's own methods are an owner's from the first change on, and are
    /// on no page the builder may change. Anyone's device may ask it what it
    /// may use, and anyone's app and setup page for a ticket to look at what
    /// was made for them, and that is all.
    #[test]
    fn an_owner_always_reaches_setup() {
        let serving = Catalog::new([]).serving(&running(&[]));
        let ana = Holder {
            owner: true,
            ..Holder::default()
        };
        for (role, reaches) in [
            (Role::App, true),
            (Role::Setup, true),
            (Role::Page, false),
            (Role::Preview, false),
            (Role::Agent, false),
        ] {
            let scope = grants::device(role, Some(&ana), &serving);
            for method in access::PUB_SETUP {
                let may = match method.name {
                    setup::APPS => role != Role::Agent,
                    setup::LOOK_TICKET => [Role::App, Role::Setup].contains(&role),
                    _ => reaches,
                };
                assert_eq!(scope.allows(setup::APP, method.name), may, "{role}");
            }
        }
        let bo = Holder::default();
        let (asks, looks) = ("pub-setup/apps", "pub-setup/look_ticket");
        for (role, may) in [
            (Role::App, vec![asks, looks]),
            (Role::Setup, vec![looks]),
            (Role::Page, vec![asks]),
            (Role::Preview, vec![asks]),
            (Role::Agent, vec![]),
        ] {
            let scope = grants::device(role, Some(&bo), &serving);
            assert_eq!(scope.rules().collect::<Vec<_>>(), may, "{role}");
        }
    }

    /// What a service may ask of another is what names it in the contract's
    /// tables, and is said nowhere else.
    #[test]
    fn the_builder_asks_pub_and_the_bridge() {
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        let scope = grants::service(access::BUILDER, &catalog.services);
        assert!(scope.allows(methods::APP, methods::OFFER));
        assert!(scope.allows(tinker::APP, kuri_pub::told::TOLD));
        assert!(!scope.allows(tinker::APP, tinker::SAY));
    }

    #[test]
    fn only_what_the_home_runs_is_served() {
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        let serving = catalog.serving(&running(&["drive", "music"]));
        assert_eq!(serving.keys().collect::<Vec<_>>(), ["drive", "setup"]);
        assert!(!catalog.knows("music") && catalog.apps("music").is_empty());
    }

    #[test]
    fn a_home_without_an_app_to_change_has_no_builder() {
        let catalog = Catalog::new([]);
        assert_eq!(
            catalog.names().collect::<Vec<_>>(),
            ["calendar", "chat", "drive", "library", "note", "pub"]
        );
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        assert!(catalog.knows("builder") && catalog.knows("previewer"));
        assert_eq!(catalog.apps("builder"), ["pub-build:app:page"]);
    }

    /// Whoever loses pub is forgotten by the three that keep something of
    /// them, or by those of the three the home runs.
    #[test]
    fn pubs_programs_forget_in_turn() {
        let catalog = Catalog::new(["pub-build:app:a", "pub-build:mod:b"].map(str::to_owned));
        let asked = |service: &str, runs: &[&str]| -> Vec<String> {
            let apps = catalog.in_turn(service, &running(runs)).unwrap();
            let named = apps.into_iter().map(|(of, app)| format!("{of} {app}"));
            named.collect()
        };
        let builder = ["builder pub-build:app:a", "builder pub-build:mod:b"];
        let all = ["previewer", "pub", "drive", "builder"];
        assert_eq!(
            asked(PUB, &all),
            [&builder[..], &["pub pub", "previewer pub-preview"]].concat()
        );
        assert_eq!(asked(PUB, &["pub"]), ["pub pub"]);
        assert_eq!(asked(PUB, &all[..2]), ["pub pub", "previewer pub-preview"]);
        assert_eq!(asked(access::BUILDER, &all), builder);
        assert_eq!(asked(DRIVE, &all), ["drive pub-drive"]);
        let with_pub = [access::BUILDER, access::PREVIEWER];
        for service in catalog.names().filter(|s| !with_pub.contains(s)) {
            assert_eq!(Catalog::asked_with(service), None, "{service}");
        }
        for service in with_pub {
            assert_eq!(Catalog::asked_with(service), Some(PUB), "{service}");
        }
    }

    /// Setup writes the household, has services forget, and sees to the
    /// library's folders. It reads or changes nothing of what they hold.
    #[test]
    fn setup_calls_what_names_it_and_no_more() {
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        let mut rules = vec![
            "chat/chat.forget",
            "dot/household.read",
            "dot/household.state",
            "dot/household.write",
            "pub-build:app:page/forget",
            "pub-drive/forget",
            "pub-drive/library_folders",
            "pub-drive/meets_place",
            "pub-library/add_library",
            "pub-library/check",
            "pub-library/folders",
            "pub-library/forget",
            "pub-preview/forget",
            "pub-tinker/forget",
            "pub/forget",
        ];
        let scope = catalog.for_setup();
        assert_eq!(scope.rules().collect::<Vec<_>>(), rules);
        // Nor the program where the files are, in a home that has none.
        let with_files = catalog.running_there([PUB.to_owned()]).unwrap();
        rules.extend(["pub-files/services", "pub-files/start", "pub-files/stop"]);
        rules.sort_unstable();
        let scope = with_files.for_setup();
        assert_eq!(scope.rules().collect::<Vec<_>>(), rules);
    }

    /// One that could not be asked would hold up every change that takes it
    /// from someone, for ever.
    #[test]
    fn every_service_can_be_asked_to_forget() {
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        let scope = catalog.for_setup();
        for name in catalog.names() {
            let asked = catalog.in_turn(name, &running(&[])).unwrap();
            let none = [CALENDAR, NOTE].contains(&name);
            assert_eq!(asked.is_empty(), none, "{name}");
            for (_, app) in asked {
                assert!(scope.allows(&app, Catalog::forget(&app)), "{app}");
            }
        }
        // Nothing is taken as forgotten by one that is not known.
        assert_eq!(catalog.in_turn("films", &running(&[])), None);
    }

    #[test]
    fn what_changes_no_files_does_not_run_where_they_are() {
        let catalog = Catalog::new([]);
        for service in [LIBRARY, CHAT, "depot", ""] {
            let refused = catalog.clone().running_there([service.to_owned()]);
            assert!(refused.is_err(), "{service:?}");
        }
        let there = catalog.running_there([PUB, DRIVE].map(str::to_owned));
        let there = there.unwrap();
        assert_eq!(there.there().collect::<Vec<_>>(), [DRIVE, PUB]);
        assert!(there.is_there(PUB) && !there.is_there(LIBRARY));
    }
}
