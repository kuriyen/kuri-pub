//! Who a request is for, as the gateway's claims say (docs/drive.md, "Who").
//!
//! Who lives in the home, and who among them is an adult, is said once, to
//! the home's gateway, which puts it on every request a person's device
//! makes. The drive believes that and keeps no list of its own, so there is
//! none to fall behind. What the claims leave out, say twice, or say as
//! anything but true or false is read as the narrowest it could be: not of
//! the household, and under age.

use kuri_link::{Caller, Value};
use kuri_pub::{Code, Fault};

/// A person of the household, asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    person: String,
    adult: bool,
}

impl Asker {
    /// Who `caller` is: refused unless the claims name a person and say they
    /// are of the household.
    pub fn of(caller: &Caller) -> Result<Asker, Fault> {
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
        Ok(Asker {
            person: person.as_str().to_owned(),
            adult: says(&caller.claims, "minor") == Some(false),
        })
    }

    /// `person`, of the household, as this crate's tests need one.
    #[cfg(test)]
    pub(crate) fn known(person: &str, adult: bool) -> Asker {
        Asker {
            person: person.into(),
            adult,
        }
    }

    /// The person's name.
    pub fn person(&self) -> &str {
        &self.person
    }

    /// Whether the household says they are an adult.
    pub fn adult(&self) -> bool {
        self.adult
    }
}

/// What `claims` say under `key`, if they say it once, as true or false.
fn says(claims: &Value, key: &str) -> Option<bool> {
    let Value::Map(entries) = claims else {
        return None;
    };
    let mut said = entries
        .iter()
        .filter(|(k, _)| matches!(k, Value::Text(k) if k == key));
    match (said.next(), said.next()) {
        (Some((_, Value::Bool(yes))), None) => Some(*yes),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kuri_link::Origin;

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
        let home = ("household", yes.clone());
        let grown = ("minor", no.clone());

        let adult = of(&[ana.clone(), home.clone(), grown.clone()]).unwrap();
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
            let claims = [vec![ana.clone(), home.clone()], age].concat();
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
                vec![ana.clone(), grown.clone(), ("owner", yes.clone())],
                house,
            ]
            .concat();
            assert_eq!(of(&claims), Err(Code::NoPerson), "{claims:?}");
        }
        // Nor is a device that is no one's, or a service.
        assert_eq!(of(&[]), Err(Code::NoPerson));
        assert_eq!(of(&[home.clone(), grown.clone()]), Err(Code::NoPerson));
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
}
