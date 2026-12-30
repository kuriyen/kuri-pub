//! What a paired device, or a service's client, may use.
//!
//! The gateway knows app and method names and nothing of what they are for.
//! Setup works out the names from the device's role, its person and the
//! services the home runs, and gives the gateway a [`Scope`]. It does so
//! afresh at every change, from the household as it then is, so a scope is
//! never adjusted from what it was before and no old grant is left in it.
//!
//! See `docs/setup.md`, "What a device may use".

use std::collections::{BTreeMap, BTreeSet};

use kuri_link::Scope;
use kuri_pub::access::{self, Method, MethodKind};
use kuri_pub::setup;

use crate::catalog::DOTS;
use crate::household::Role;

/// An app a service answers, and its methods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Served {
    /// The Kuri Link app's name.
    pub app: String,
    /// Its methods, each sorted by what it is for.
    pub methods: &'static [Method],
}

/// The services a home runs, by name, each with the apps it answers: one for
/// most, one for each app it may change for the builder.
pub type Services = BTreeMap<String, Vec<Served>>;

/// What the household says of a device's person, as far as it matters here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Holder {
    /// Whether they are an owner.
    pub owner: bool,
    /// The services given to them by name.
    pub given: BTreeSet<String>,
    /// The services that have yet to forget them
    /// ([`Forgets::withheld`](crate::forgets::Forgets::withheld)), which
    /// they do not have until each has, given again or not.
    pub withheld: BTreeSet<String>,
}

impl Holder {
    /// Whether the household gives them `service`: every one, to an owner.
    /// Setup is no one's to give, and everyone has it: two of its methods are
    /// for anyone ([`access::PUB_SETUP`]), and the rest of it is an owner's.
    pub fn was_given(&self, service: &str) -> bool {
        self.owner || self.given.contains(service) || service == access::SETUP
    }

    /// Whether they have `service` now.
    pub fn has(&self, service: &str) -> bool {
        self.was_given(service) && !self.withheld.contains(service)
    }
}

/// What a device with `role`, paired for `holder`, may use of `services`.
/// Without a person the household holds, `None`, it is nothing.
pub fn device(role: Role, holder: Option<&Holder>, services: &Services) -> Scope {
    let Some(holder) = holder else {
        return Scope::none();
    };
    scope(
        services.iter().filter(|(name, _)| holder.has(name)),
        |served, method| match (served.app.as_str(), method.name) {
            (setup::APP, setup::LOOK_TICKET) => asks_for_previews(role),
            _ => may(role, holder.owner, method.kind),
        },
    )
}

/// What an agent the household has may use of `services`, paired for the
/// `holder` whose it is: what any program that acts for them may, and of
/// [`DOTS`], chat among them, those they have. There it is itself, and sees of
/// its person's what anyone would whom they let see it.
pub fn dot(holder: Option<&Holder>, services: &Services) -> Scope {
    let Some(holder) = holder else {
        return Scope::none();
    };
    scope(
        services.iter().filter(|(name, _)| holder.has(name)),
        |served, method| {
            let itself = DOTS.contains(&served.app.as_str()) && method.kind == MethodKind::Member;
            itself || may(Role::Agent, holder.owner, method.kind)
        },
    )
}

/// Whether a device with `role` may ask for a ticket to pair a preview for its
/// person ([`setup::LOOK_TICKET`]). The two that ship with a release may,
/// and never a page, as code a change can reach is to pair nothing.
pub fn asks_for_previews(role: Role) -> bool {
    matches!(role, Role::App | Role::Setup)
}

/// The apps of `services` that a device with `role`, paired for `holder`, may
/// use anything of; `None` for one that may not ask. Setup is one of them for
/// whoever sets the home up, and not for what anyone may ask it.
pub fn apps(role: Role, holder: Option<&Holder>, services: &Services) -> Option<BTreeSet<String>> {
    let scope = device(role, holder, services);
    if !scope.allows(setup::APP, setup::APPS) {
        return None;
    }
    let of_use = |served: &&Served| {
        served.methods.iter().any(|m| {
            let for_anyone = served.app == setup::APP && m.kind != MethodKind::Owner;
            !for_anyone && scope.allows(&served.app, m.name)
        })
    };
    let apps = services.values().flatten().filter(of_use);
    Some(apps.map(|served| served.app.clone()).collect())
}

/// What the client a service calls others with may use: every method that
/// names it, of whatever kind.
pub fn service(name: &str, services: &Services) -> Scope {
    scope(services.iter(), |_, method| method.serves(name))
}

/// Whether a device with `role`, of an owner or not, may call a method of
/// `kind` of a service its person has.
fn may(role: Role, owner: bool, kind: MethodKind) -> bool {
    match (role, kind) {
        // An agent does what is kept for agents, and nothing its person
        // could do; and what a person was not given, their agent has not.
        (Role::Agent, kind) => kind == MethodKind::Agent,
        (_, MethodKind::Service | MethodKind::Agent) => false,
        (Role::App, MethodKind::Read | MethodKind::Member) => true,
        (Role::App, MethodKind::Owner) => owner,
        (Role::Setup, MethodKind::Read | MethodKind::Owner) => owner,
        (Role::Setup, MethodKind::Member) => false,
        // The builder rewrites the page, so no owner's method is in it.
        (Role::Page, MethodKind::Read | MethodKind::Member) => true,
        (Role::Page, MethodKind::Owner) => false,
        (Role::Preview, MethodKind::Read) => true,
        (Role::Preview, MethodKind::Member | MethodKind::Owner) => false,
    }
}

/// The methods of `services` that `allowed` picks, each named: a method a
/// service adds later is in no scope until this is worked out again.
fn scope<'a>(
    services: impl Iterator<Item = (&'a String, &'a Vec<Served>)>,
    allowed: impl Fn(&Served, &Method) -> bool,
) -> Scope {
    let rules: Vec<String> = services
        .flat_map(|(_, served)| served)
        .flat_map(|served| {
            let methods = served.methods.iter().filter(|m| allowed(served, m));
            methods.map(|m| format!("{}/{}", served.app, m.name))
        })
        // An app no rule can name is left out alone: refusing the whole
        // would lock an owner out of the page that could remove it.
        .filter(|rule| Scope::only([rule.as_str()]).is_ok())
        .collect();
    if rules.is_empty() {
        return Scope::none();
    }
    Scope::only(rules).unwrap_or_else(|_| Scope::none())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> Services {
        let one = |app: &str, methods| {
            vec![Served {
                app: app.into(),
                methods,
            }]
        };
        BTreeMap::from([
            ("pub".into(), one("pub", access::PUB)),
            ("library".into(), one("pub-library", access::LIBRARY)),
            ("drive".into(), one("pub-drive", access::DRIVE)),
            (
                "builder".into(),
                one("pub-build:app:kuri-pub", access::BUILD),
            ),
        ])
    }

    fn holder(owner: bool, given: &[&str]) -> Holder {
        Holder {
            owner,
            given: given.iter().map(|s| s.to_string()).collect(),
            withheld: BTreeSet::new(),
        }
    }

    const ROLES: [Role; 5] = [
        Role::App,
        Role::Setup,
        Role::Page,
        Role::Preview,
        Role::Agent,
    ];

    /// The design's table, one line for each role: a read, a member's and an
    /// owner's method, for an owner and for someone given the service.
    #[test]
    fn each_role_may_use_what_the_design_says() {
        let services = home();
        let (ana, bo) = (holder(true, &[]), holder(false, &["pub", "drive"]));
        let asks = |role, who: &Holder| {
            let scope = device(role, Some(who), &services);
            [
                scope.allows("pub-drive", "list"),
                scope.allows("pub-drive", "put"),
                scope.allows("pub", "set_channel"),
            ]
        };
        assert_eq!(asks(Role::App, &ana), [true, true, true]);
        assert_eq!(asks(Role::App, &bo), [true, true, false]);
        assert_eq!(asks(Role::Setup, &ana), [true, false, true]);
        assert_eq!(asks(Role::Setup, &bo), [false, false, false]);
        assert_eq!(asks(Role::Page, &ana), [true, true, false]);
        assert_eq!(asks(Role::Page, &bo), [true, true, false]);
        assert_eq!(asks(Role::Preview, &ana), [true, false, false]);
        assert_eq!(asks(Role::Preview, &bo), [true, false, false]);
    }

    /// An agent has the builder's methods, for someone who has the builder,
    /// and none of what its person may do; no device has the builder's.
    #[test]
    fn an_agent_has_what_is_kept_for_agents() {
        let services = home();
        let app = "pub-build:app:kuri-pub";
        for who in [holder(true, &[]), holder(false, &["builder", "drive"])] {
            let agent = device(Role::Agent, Some(&who), &services);
            assert_eq!(
                agent.rules().collect::<Vec<_>>(),
                [
                    format!("{app}/base"),
                    format!("{app}/make"),
                    format!("{app}/source")
                ]
            );
            for role in ROLES.into_iter().filter(|r| *r != Role::Agent) {
                let scope = device(role, Some(&who), &services);
                assert!(!scope.allows(app, "make"), "{role}");
            }
        }
        let without = device(Role::Agent, Some(&holder(false, &["drive"])), &services);
        assert!(without.is_none(), "their person was not given the builder");
    }

    #[test]
    fn a_service_not_given_is_not_reached() {
        let services = home();
        for role in ROLES {
            let scope = device(role, Some(&holder(false, &["drive"])), &services);
            assert!(!scope.allows("pub-library", "series"), "{role}");
        }
        // An owner, kept from one until it has forgotten them.
        let mut ana = holder(true, &["library"]);
        ana.withheld.insert("library".into());
        let kept = device(Role::App, Some(&ana), &services);
        assert!(!kept.allows("pub-library", "series") && kept.allows("pub-drive", "list"));
        // Given, and no longer run by the home.
        let gone = device(Role::App, Some(&holder(false, &["music"])), &services);
        assert!(gone.is_none());
    }

    /// Nothing is said as nothing, never as a scope with no rules, which
    /// would be everything.
    #[test]
    fn who_has_nothing_gets_nothing() {
        let services = home();
        for role in ROLES {
            assert!(device(role, None, &services).is_none(), "{role}");
            assert!(device(role, Some(&holder(false, &[])), &services).is_none());
            assert!(device(role, Some(&holder(true, &[])), &Services::new()).is_none());
        }
    }

    /// What a device may ask for is what it may use, by app, and nothing of
    /// what else the home runs.
    #[test]
    fn a_device_is_told_the_apps_it_may_use() {
        let mut services = home();
        let setup = Served {
            app: setup::APP.into(),
            methods: access::PUB_SETUP,
        };
        services.insert(access::SETUP.into(), vec![setup]);
        let (ana, bo) = (holder(true, &[]), holder(false, &["drive", "builder"]));
        let told = |role, who: &Holder| {
            let apps = apps(role, Some(who), &services)?;
            Some(apps.into_iter().collect::<Vec<_>>().join(" "))
        };
        let all = "pub pub-drive pub-library";
        for role in [Role::App, Role::Setup] {
            let with_setup = format!("{all} pub-setup");
            assert_eq!(told(role, &ana), Some(with_setup), "{role}");
        }
        for role in [Role::Page, Role::Preview] {
            assert_eq!(told(role, &ana).as_deref(), Some(all), "{role}");
        }
        for role in [Role::App, Role::Page, Role::Preview] {
            assert_eq!(told(role, &bo).as_deref(), Some("pub-drive"), "{role}");
            let nothing = told(role, &holder(false, &[]));
            assert_eq!(nothing.as_deref(), Some(""), "{role}");
            assert_eq!(apps(role, None, &services), None, "{role}");
        }
        // Neither a setup page of someone who is no owner, nor an agent, may
        // ask.
        assert_eq!(told(Role::Setup, &bo), None);
        assert_eq!(told(Role::Agent, &bo), None);
        let mut kept = bo.clone();
        kept.withheld.insert("drive".into());
        assert_eq!(told(Role::App, &kept).as_deref(), Some(""));
    }

    #[test]
    fn an_app_no_rule_can_name_costs_no_other() {
        let odd = vec![Served {
            app: "two words".into(),
            methods: access::PUB,
        }];
        let ana = holder(true, &[]);
        let alone = BTreeMap::from([("odd".to_owned(), odd.clone())]);
        assert!(device(Role::App, Some(&ana), &alone).is_none());
        let mut services = home();
        services.insert("odd".into(), odd);
        assert_eq!(
            device(Role::Setup, Some(&ana), &services),
            device(Role::Setup, Some(&ana), &home())
        );
    }

    /// No page the builder may change, and no preview, holds a method that
    /// changes who sees what, whoever its person is.
    #[test]
    fn a_page_never_holds_an_owners_method() {
        let services = home();
        for role in [Role::Page, Role::Preview] {
            let scope = device(role, Some(&holder(true, &["pub", "builder"])), &services);
            for served in services.values().flatten() {
                for method in served
                    .methods
                    .iter()
                    .filter(|m| m.kind == MethodKind::Owner)
                {
                    assert!(
                        !scope.allows(&served.app, method.name),
                        "{role} {}",
                        method.name
                    );
                }
            }
        }
    }

    #[test]
    fn a_service_calls_what_names_it() {
        let services = home();
        let follower = service(access::FOLLOWER, &services);
        assert!(follower.allows("pub", "get") && !follower.allows("pub", "put"));
        assert!(!follower.allows("pub-drive", "list"));
        assert!(service(access::BUILDER, &services).allows("pub", "offer"));
        assert!(service("nobody", &services).is_none());
    }
}
