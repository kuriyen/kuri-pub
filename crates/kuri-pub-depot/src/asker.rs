//! Who a request is for, as far as candidates go (contract §3.1).

use kuri_link::Caller;
use kuri_pub::{access, methods};

/// Who a request is for: what they may read of the candidates, and whether
/// they may offer one or keep one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asker {
    /// Someone the claims say too little of, or a service that has no
    /// business with candidates: reads none.
    Anyone,
    /// A person of the home: reads the candidates made for them.
    Person(String),
    /// The home's builder: reads them all and offers new ones, but keeps
    /// none.
    Builder,
    /// The home's previewer: reads them all, to show each to whom it is
    /// for, and changes nothing.
    Previewer,
    /// The home's setup: reads none, and says who no longer has pub.
    Setup,
    /// An owner: reads them all, and keeps one by pointing a channel at it,
    /// if this is a device they decide from ([`access::decides`]).
    Owner {
        /// Whether it is.
        decides: bool,
    },
}

impl Asker {
    /// Who `caller` is, by the claims the authorizer vouched for. What the
    /// claims leave out is read as the narrowest it could be.
    pub fn of(caller: &Caller) -> Asker {
        if let Some(service) = caller.service() {
            return match service.as_str() {
                access::BUILDER => Asker::Builder,
                access::PREVIEWER => Asker::Previewer,
                access::SETUP => Asker::Setup,
                _ => Asker::Anyone,
            };
        }
        let Some(person) = caller.person() else {
            return Asker::Anyone;
        };
        if caller.role().is_some() && access::is_owner(&caller.claims) {
            Asker::Owner {
                decides: access::decides(&caller.claims),
            }
        } else {
            Asker::Person(person.as_str().to_owned())
        }
    }

    /// Whether they may read what is held for `held_for`: anyone, what is
    /// held for no one.
    pub fn reads(&self, held_for: Option<&str>) -> bool {
        match (self, held_for) {
            (_, None) | (Asker::Builder | Asker::Previewer | Asker::Owner { .. }, Some(_)) => true,
            (Asker::Person(person), Some(held_for)) => person == held_for,
            (Asker::Anyone | Asker::Setup, Some(_)) => false,
        }
    }
}

/// Whether `caller` is the depot's facade, whose word for whom it asks is
/// taken: a peer this depot paired as [`methods::FACADE`].
pub(crate) fn is_facade(caller: &Caller) -> bool {
    caller
        .service()
        .is_some_and(|s| s.as_str() == methods::FACADE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kuri_link::{Origin, Value};

    fn of(claims: &[(&str, Value)]) -> Asker {
        Asker::of(&Caller {
            origin: Origin::InProcess,
            claims: Value::Map(
                claims
                    .iter()
                    .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
                    .collect(),
            ),
        })
    }

    fn text(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn what_the_claims_leave_out_is_the_narrowest() {
        let (yes, no) = (Value::Bool(true), Value::Bool(false));
        let ana = ("person", text("ana"));
        let (app, home, owner) = (
            ("role", text("app")),
            ("household", yes.clone()),
            ("owner", yes.clone()),
        );
        let person = Asker::Person("ana".into());
        assert_eq!(of(&[]), Asker::Anyone);
        assert_eq!(
            of(&[app.clone(), home.clone(), owner.clone()]),
            Asker::Anyone
        );
        for (role, decides) in [("app", true), ("setup", true), ("page", false)] {
            assert_eq!(
                of(&[
                    ana.clone(),
                    ("role", text(role)),
                    home.clone(),
                    owner.clone()
                ]),
                Asker::Owner { decides },
                "{role}"
            );
        }
        for short in [
            vec![ana.clone()],
            vec![ana.clone(), home.clone(), owner.clone()],
            vec![ana.clone(), app.clone(), owner.clone()],
            vec![ana.clone(), app.clone(), home.clone()],
            vec![
                ana.clone(),
                app.clone(),
                home.clone(),
                ("owner", no.clone()),
            ],
            vec![
                ana.clone(),
                app.clone(),
                home.clone(),
                ("owner", text("true")),
            ],
            // Said twice, it says nothing.
            vec![
                ana.clone(),
                app.clone(),
                home.clone(),
                ("owner", no),
                owner.clone(),
            ],
        ] {
            assert_eq!(of(&short), person, "{short:?}");
        }
    }

    #[test]
    fn of_the_services_only_the_builder_and_the_previewer_read_candidates() {
        let service = |name: &str| of(&[("service", text(name)), ("role", text("service"))]);
        assert_eq!(service("builder"), Asker::Builder);
        assert_eq!(service("previewer"), Asker::Previewer);
        assert_eq!(service("setup"), Asker::Setup);
        assert!(!Asker::Setup.reads(Some("ana")));
        for other in ["follower", "tools", "facade"] {
            assert_eq!(service(other), Asker::Anyone, "{other}");
        }
        // A person who happens to be called so is not the service.
        assert_eq!(
            of(&[("person", text("builder")), ("role", text("app"))]),
            Asker::Person("builder".into())
        );
    }
}
