//! `forget`, which a home's setup asks of each of its services when someone
//! no longer has the service (docs/setup.md, "The household").
//!
//! A device loses what its person lost at the gateway, before this is asked.
//! What is left is what the service itself keeps of the person.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// `call`, of every app of every service, by setup alone: the person no
/// longer has the service, which drops what it keeps of them;
/// [`ForgetArgs`]. What it answers is not read. A service that has answered
/// the same number for that person, or a later one, answers again and does
/// nothing: the person may have been given the service back since.
pub const FORGET: &str = "forget";

/// Arguments of [`FORGET`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgetArgs {
    /// The person's name.
    pub person: String,
    /// The number of the change that took the service from them.
    pub number: u64,
}

/// The numbers a service has answered, for one that keeps what it has of a
/// person in memory alone: when it starts again it has neither.
#[derive(Debug, Default)]
pub struct Answered(BTreeMap<String, u64>);

impl Answered {
    /// Whether `args` asks for what is still to be done, which from here on
    /// it does not.
    pub fn is_new(&mut self, args: &ForgetArgs) -> bool {
        let known = self.0.get(&args.person);
        let new = known.is_none_or(|known| *known < args.number);
        if new {
            self.0.insert(args.person.clone(), args.number);
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_new_once_and_none_before_it_is() {
        let mut answered = Answered::default();
        let mut new = |person: &str, number| {
            let person = person.to_owned();
            answered.is_new(&ForgetArgs { person, number })
        };
        assert!(new("bo", 5) && !new("bo", 5) && !new("bo", 4));
        assert!(new("cy", 4), "another's number is not theirs");
        assert!(new("bo", 6) && !new("bo", 5));
    }
}
