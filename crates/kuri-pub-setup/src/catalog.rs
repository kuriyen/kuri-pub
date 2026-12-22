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
use kuri_pub::{drive, library, methods, preview};

use crate::contract;
use crate::grants::{self, Served, Services};
use crate::log;

/// The depot, which keeps what pub publishes.
pub const PUB: &str = "pub";
/// The library.
pub const LIBRARY: &str = "library";
/// The drive.
pub const DRIVE: &str = "drive";

/// The services a home can run, by name.
#[derive(Clone, Debug, Default)]
pub struct Catalog(Services);

impl Catalog {
    /// pub's services. The builder and its previewer are among them if there
    /// is an app the builder may change: `builder` names those as
    /// [`kuri_pub::build::app_for`] does.
    pub fn new(builder: impl IntoIterator<Item = String>) -> Catalog {
        let one = |app: &str, table| vec![served(app, table)];
        let mut services = Services::from([
            (PUB.to_owned(), one(methods::APP, access::PUB)),
            (LIBRARY.to_owned(), one(library::APP, access::LIBRARY)),
            (DRIVE.to_owned(), one(drive::APP, access::DRIVE)),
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
        }
        Catalog(services)
    }

    /// Whether a home can run `service`.
    pub fn knows(&self, service: &str) -> bool {
        self.0.contains_key(service)
    }

    /// The services' names.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// The apps of `service`; none of one this setup does not know.
    pub fn apps(&self, service: &str) -> Vec<String> {
        let served = self.0.get(service).into_iter().flatten();
        served.map(|s| s.app.clone()).collect()
    }

    /// What a home that runs `running` serves its devices: those services,
    /// and setup, which is in no log since a home without it has none.
    pub fn serving(&self, running: &BTreeSet<String>) -> Services {
        let mut serving = Services::from([(
            access::SETUP.to_owned(),
            vec![served(contract::APP, contract::METHODS)],
        )]);
        for (name, served) in &self.0 {
            if running.contains(name) {
                serving.insert(name.clone(), served.clone());
            }
        }
        serving
    }

    /// What the client setup calls others with may use: the household's log,
    /// [`FORGET`] at every service, and whatever else names setup. It is the
    /// same whichever services the home runs, so setup need not pair again for
    /// each it adds.
    pub fn for_setup(&self) -> Scope {
        let mut services = self.0.clone();
        for served in services.values_mut() {
            let forgets: Vec<Served> = served
                .iter()
                .filter(|s| Method::of(s.methods, FORGET).is_none())
                .map(|s| self::served(&s.app, FORGETS))
                .collect();
            served.extend(forgets);
        }
        services.insert(log::APP.to_owned(), vec![served(log::APP, log::METHODS)]);
        grants::service(access::SETUP, &services)
    }
}

/// [`FORGET`], for the services whose tables do not have it yet.
const FORGETS: &[Method] = &[Method {
    name: FORGET,
    kind: MethodKind::Service,
    services: &[access::SETUP],
}];

/// These services, whatever they are.
impl From<Services> for Catalog {
    fn from(services: Services) -> Catalog {
        Catalog(services)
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
    use super::*;
    use crate::grants::Holder;
    use crate::household::Role;

    fn running(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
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
            for method in contract::METHODS {
                let may = match method.name {
                    contract::APPS => role != Role::Agent,
                    contract::LOOK_TICKET => [Role::App, Role::Setup].contains(&role),
                    _ => reaches,
                };
                assert_eq!(scope.allows(contract::APP, method.name), may, "{role}");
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
            ["drive", "library", "pub"]
        );
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        assert!(catalog.knows("builder") && catalog.knows("previewer"));
        assert_eq!(catalog.apps("builder"), ["pub-build:app:page"]);
    }

    /// Setup writes the household and has services forget, and reads or
    /// changes nothing of what they hold.
    #[test]
    fn setup_calls_what_names_it_and_no_more() {
        let scope = Catalog::new(["pub-build:app:page".to_owned()]).for_setup();
        assert_eq!(
            scope.rules().collect::<Vec<_>>(),
            [
                "dot/household.read",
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
                "pub/forget",
            ]
        );
    }
}
