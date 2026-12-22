//! Whether kuri-dot has the same devices as setup.
//!
//! Both work the household out from one log, so what a change does to
//! someone's devices is written down twice, in two programs. If the two ever
//! differed, a device could go on using what its person had lost, and nothing
//! would show it. So after each change and at every start setup asks kuri-dot
//! how it has the household ([`crate::log::STATE`]), and compares.
//!
//! While they are apart, or as long as kuri-dot does not say, no one is given
//! anything more: which of the two is right, setup cannot know. What only one
//! of them has is given nothing, and what everyone else has can still be taken
//! from them ([`crate::gateway::AtGateway::bring`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::household::{Device, Home};
use crate::log::{Pairings, PairsAs};

/// What kuri-dot and setup do not both have, each with how the two have it,
/// for people. Nothing, if it is only not known what kuri-dot has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Apart {
    /// Devices, by key.
    pub devices: BTreeMap<String, String>,
    /// Tickets, by name.
    pub tickets: BTreeMap<String, String>,
}

impl Apart {
    /// How `home` and what kuri-dot has are apart.
    pub fn between(home: &Home, theirs: &Pairings) -> Apart {
        let tickets = home.tickets.iter();
        let tickets = tickets.map(|(name, ticket)| (name, &ticket.pairs));
        Apart {
            devices: apart(home.devices.iter().collect(), &theirs.devices),
            tickets: apart(tickets.collect(), &theirs.tickets),
        }
    }

    /// Whether they are not.
    pub fn is_none(&self) -> bool {
        self.devices.is_empty() && self.tickets.is_empty()
    }
}

fn apart(
    ours: BTreeMap<&String, &Device>,
    theirs: &BTreeMap<String, PairsAs>,
) -> BTreeMap<String, String> {
    let keys: BTreeSet<&String> = ours.keys().copied().chain(theirs.keys()).collect();
    let keys = keys.into_iter().filter_map(|key| {
        let ours = ours.get(key).map(|device| PairsAs::from(*device));
        let theirs = theirs.get(key);
        let is = |device: Option<&PairsAs>| device.map_or("nothing".into(), PairsAs::to_string);
        let how = || format!("{} to setup, {} to the log", is(ours.as_ref()), is(theirs));
        (ours.as_ref() != theirs).then(|| (key.clone(), how()))
    });
    keys.collect()
}

impl fmt::Display for Apart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "setup and the household's log do not have the same devices, so no one is given \
             anything more",
        )?;
        let devices = self.devices.iter().map(|one| ("device", one));
        let tickets = self.tickets.iter().map(|one| ("ticket", one));
        for (what, (name, how)) in devices.chain(tickets) {
            write!(f, "; the {what} {name} is {how}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::{Role, Ticket};

    fn device(person: &str, role: Role, agent: Option<&str>) -> Device {
        Device {
            person: person.into(),
            role,
            agent: agent.map(str::to_owned),
        }
    }

    /// Ana's phone and her program, and a ticket for bo.
    fn home() -> Home {
        let ticket = Ticket {
            pairs: device("bo", Role::Page, None),
            expires: 600,
        };
        Home {
            devices: BTreeMap::from([
                ("phone".into(), device("ana", Role::App, None)),
                ("program".into(), device("ana", Role::Agent, Some("tinker"))),
            ]),
            tickets: BTreeMap::from([("t1".into(), ticket)]),
            ..Home::default()
        }
    }

    /// As kuri-dot answers with it, and more than setup reads.
    const THEIRS: &str = r#"{
        "persons": {"ana": {"minor": false}},
        "devices": {
            "phone": {"person": "ana", "role": "app"},
            "program": {"person": "ana", "role": "agent", "agent": "tinker"}
        },
        "tickets": {"t1": {"person": "bo", "role": "page", "expires": 600}},
        "used": ["ana"]
    }"#;

    #[test]
    fn the_same_devices_are_not_apart() {
        let theirs = serde_json::from_str(THEIRS).unwrap();
        assert!(Apart::between(&home(), &theirs).is_none());
        let none = Apart::between(&Home::default(), &Pairings::default());
        assert!(none.is_none());
    }

    /// Whichever of the two has it, or has it as something else.
    #[test]
    fn whatever_one_of_them_has_otherwise_is_apart() {
        for (from, to, name) in [
            (r#""phone""#, r#""other""#, "phone"),
            (
                r#""phone": {"person": "ana""#,
                r#""phone": {"person": "bo""#,
                "phone",
            ),
            (r#""role": "app""#, r#""role": "setup""#, "phone"),
            // One that is newer than this setup.
            (r#""role": "app""#, r#""role": "watch""#, "phone"),
            (r#""agent": "tinker""#, r#""agent": "helper""#, "program"),
            (r#", "agent": "tinker""#, "", "program"),
            (r#""role": "page""#, r#""role": "app""#, "t1"),
            (r#""t1""#, r#""t2""#, "t2"),
        ] {
            assert!(THEIRS.contains(from), "{from}");
            let theirs = serde_json::from_str(&THEIRS.replacen(from, to, 1)).unwrap();
            let apart = Apart::between(&home(), &theirs);
            assert!(!apart.is_none(), "{to}");
            assert!(
                apart.to_string().contains(&format!(" {name} is ")),
                "{apart}"
            );
        }
    }

    #[test]
    fn how_each_has_it_is_said() {
        let theirs = THEIRS.replacen(r#""phone""#, r#""other""#, 1);
        let apart = Apart::between(&home(), &serde_json::from_str(&theirs).unwrap());
        let said = apart.to_string();
        for how in [
            "the device phone is ana's app to setup, nothing to the log",
            "the device other is nothing to setup, ana's app to the log",
        ] {
            assert!(said.contains(how), "{said}");
        }
        assert!(!said.contains("program"), "{said}");
    }
}
