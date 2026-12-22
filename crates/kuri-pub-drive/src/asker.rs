//! Who a request is for, and what the device it comes from may do, as the
//! gateway's claims say (docs/drive.md, "Who").
//!
//! Who lives in the home, and who among them is an adult, is said once, to
//! the home's gateway, which puts it on every request a person's device
//! makes. The drive believes that and keeps no list of its own, so there is
//! none to fall behind. What the claims leave out, say twice, or say as
//! anything but true or false is read as the narrowest it could be: not of
//! the household, and under age.
//!
//! A device's role says what it may do for its person (docs/setup.md, "What
//! a device may use"). The gateway holds a device to that already, by the
//! methods it was paired for; the drive looks again, so that one paired for
//! too much by hand can still change nothing it should not.

use kuri_link::{Caller, Person, Role};
use kuri_pub::access::{self, Method, MethodKind, says};
use kuri_pub::{Code, Fault};

/// A person of the household, asking through one of their devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    person: String,
    owner: bool,
    adult: bool,
    changes: bool,
}

impl Asker {
    /// Who `caller` is: refused unless the claims name a person, say they are
    /// of the household, and give the device a role that may use the drive.
    pub fn of(caller: &Caller) -> Result<Asker, Fault> {
        let person = person(caller)?;
        let owner = access::is_owner(&caller.claims);
        let changes = match caller.role() {
            Some(Role::App | Role::Page) => true,
            Some(Role::Preview) => false,
            // A setup page shows an owner what every service holds.
            Some(Role::Setup) if owner => false,
            Some(Role::Setup) | None => {
                return Err(Fault::new(
                    Code::NoPerson,
                    "this device was not paired as one that may use the drive",
                ));
            }
        };
        Ok(Asker {
            person: person.as_str().to_owned(),
            owner,
            adult: says(&caller.claims, "minor") == Some(false),
            changes,
        })
    }

    /// `person`, of the household, as this crate's tests need one.
    #[cfg(test)]
    pub(crate) fn known(person: &str, adult: bool) -> Asker {
        Asker {
            person: person.into(),
            owner: false,
            adult,
            changes: true,
        }
    }

    /// The same person, an owner of the home.
    #[cfg(test)]
    pub(crate) fn an_owner(self) -> Asker {
        Asker {
            owner: true,
            ..self
        }
    }

    /// The person's name.
    pub fn person(&self) -> &str {
        &self.person
    }

    /// Whether the household says they are an owner of the home.
    pub fn owner(&self) -> bool {
        self.owner
    }

    /// Whether the household says they are an adult.
    pub fn adult(&self) -> bool {
        self.adult
    }

    /// Whether the device may change what its person may, and not only look.
    pub fn changes(&self) -> bool {
        self.changes
    }
}

/// Whether `method` changes something, by the table all of pub's services
/// sort their methods in; one the table has not is taken to.
pub(crate) fn is_change(method: &str) -> bool {
    Method::of(access::DRIVE, method).is_none_or(|m| m.kind != MethodKind::Read)
}

/// Refuses `caller` a method of the home's owners, unless they are one, on a
/// device whose program no change made at home can reach. It is told the same
/// whatever it asked for, so it learns nothing of what is there.
pub fn owner(caller: &Caller) -> Result<(), Fault> {
    person(caller)?;
    if !access::decides(&caller.claims) {
        return Err(Fault::new(
            Code::ReadOnly,
            "an owner of the home says which folders it shares, in the app or on the setup page",
        ));
    }
    Ok(())
}

/// Refuses `caller` a method that one service of the home asks of another,
/// unless it is a service `method` names.
pub fn service(caller: &Caller, method: &str) -> Result<(), Fault> {
    let named = Method::of(access::DRIVE, method);
    match caller.service() {
        Some(service) if named.is_some_and(|m| m.serves(service.as_str())) => Ok(()),
        _ => Err(Fault::new(
            Code::ReadOnly,
            "a service of the home asks this, and no one else",
        )),
    }
}

/// The person of the household `caller`'s device is.
fn person(caller: &Caller) -> Result<Person, Fault> {
    let Some(person) = caller.person() else {
        return Err(Fault::new(
            Code::NoPerson,
            "this device is no one's: pair it for a person to use the drive",
        ));
    };
    if says(&caller.claims, "household") != Some(true) {
        return Err(Fault::new(
            Code::NoPerson,
            format!("the home's gateway does not say {person} is of the household"),
        ));
    }
    Ok(person)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kuri_link::{Origin, Value};

    fn of(claims: &[(&str, Value)]) -> Result<Asker, Code> {
        Asker::of(&Caller {
            origin: Origin::InProcess,
            claims: Value::Map(
                claims
                    .iter()
                    .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
                    .collect(),
            ),
        })
        .map_err(|fault| fault.code)
    }

    #[test]
    fn what_the_claims_leave_out_is_the_narrowest() {
        let (yes, no) = (Value::Bool(true), Value::Bool(false));
        let ana = ("person", Value::Text("ana".into()));
        let app = ("role", Value::Text("app".into()));
        let home = ("household", yes.clone());
        let grown = ("minor", no.clone());

        let adult = of(&[ana.clone(), app.clone(), home.clone(), grown.clone()]).unwrap();
        assert_eq!((adult.person(), adult.adult()), ("ana", true));

        // Of the household, and not said to be an adult: under age.
        for age in [
            vec![],
            vec![("minor", yes.clone())],
            vec![("minor", Value::Null)],
            vec![("minor", Value::Text("false".into()))],
            vec![("minor", Value::Integer(0.into()))],
            // Said twice, it says nothing.
            vec![grown.clone(), ("minor", yes.clone())],
            vec![grown.clone(), grown.clone()],
            // Being an owner is not being an adult.
            vec![("owner", yes.clone())],
        ] {
            let claims = [vec![ana.clone(), app.clone(), home.clone()], age].concat();
            assert!(!of(&claims).unwrap().adult(), "{claims:?}");
        }

        // Not said to be of the household: no one, whatever else is said.
        for house in [
            vec![],
            vec![("household", no.clone())],
            vec![("household", Value::Text("true".into()))],
            vec![home.clone(), ("household", no.clone())],
            vec![home.clone(), home.clone()],
        ] {
            let claims = [
                vec![
                    ana.clone(),
                    app.clone(),
                    grown.clone(),
                    ("owner", yes.clone()),
                ],
                house,
            ]
            .concat();
            assert_eq!(of(&claims), Err(Code::NoPerson), "{claims:?}");
        }
        // Nor is a device that is no one's, or a service.
        assert_eq!(of(&[]), Err(Code::NoPerson));
        assert_eq!(of(&[app, home.clone(), grown.clone()]), Err(Code::NoPerson));
        assert_eq!(
            of(&[
                ("service", Value::Text("setup".into())),
                ("role", Value::Text("service".into())),
                home,
                grown,
            ]),
            Err(Code::NoPerson)
        );
    }

    #[test]
    fn a_method_no_one_has_sorted_is_taken_to_change_something() {
        assert!(!is_change("list"));
        assert!(is_change("move"));
        assert!(is_change("a method of tomorrow"));
    }
}
