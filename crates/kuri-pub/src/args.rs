//! What a request asks with, which every service reads alike, with [`read`].
//!
//! Arguments are a map. A client that has none to give sends an empty one,
//! or `null`. A field that its type does not have is refused: it may be a
//! guard, as [`SetChannelArgs::expect`](methods::SetChannelArgs::expect) is,
//! and a service that is older must not do without it what the caller made
//! depend on it. A reply is read the other way, passing over what is new.

use ciborium::Value;
use serde::de::DeserializeOwned;

use crate::{build, chat, drive, files, forget, library, methods, preview, setup, tinker, told};

/// What some method is asked with. The table below says which, and a service
/// reads no other type as arguments.
pub trait Args: DeserializeOwned {}

/// Reads what a request came with.
pub fn read<T: Args>(args: Value) -> Result<T, ciborium::value::Error> {
    let args = match args {
        Value::Null => Value::Map(Vec::new()),
        args => args,
    };
    args.deserialized()
}

/// Every type of arguments, with the methods that are asked with it.
macro_rules! arguments {
    ($($args:ty: $($module:ident::$method:ident),+;)+) => {
        $(impl Args for $args {})+

        /// Each type by its name, with a reader of it and its methods, each
        /// beside the module that names it.
        #[cfg(test)]
        const TABLE: &[Row] = &[$(Row {
            name: stringify!($args),
            read: |args| read::<$args>(args).map(|_| ()).map_err(|e| e.to_string()),
            methods: &[$((stringify!($module), $module::$method)),+],
        }),+];
    };
}

arguments! {
    methods::Empty: methods::KINDS, library::LIBRARIES, library::COLLECTIONS, library::RULES,
        library::CHECK, library::FOLDERS, drive::PLACES, drive::ALL_PLACES, drive::ROOTS,
        files::SERVICES, setup::APPS, setup::LOOK_TICKET, setup::HOUSEHOLD;

    methods::ListArgs: methods::LIST;
    methods::VersionsArgs: methods::VERSIONS;
    methods::ManifestArgs: methods::MANIFEST;
    methods::HasArgs: methods::HAS;
    methods::PublishArgs: methods::PUBLISH;
    methods::OfferArgs: methods::OFFER;
    methods::SetChannelArgs: methods::SET_CHANNEL;
    methods::DeliverArgs: methods::DELIVER;
    methods::GetArgs: methods::GET;
    methods::PutArgs: methods::PUT;
    methods::OnBehalf: methods::ON_BEHALF;

    library::SeriesArgs: library::SERIES;
    library::VolumesArgs: library::VOLUMES;
    library::PageArgs: library::PAGE;
    library::ChapterArgs: library::PROGRESS;
    library::SetProgressArgs: library::SET_PROGRESS;
    library::ContinueArgs: library::CONTINUE;
    library::SearchArgs: library::SEARCH;
    library::Paging: library::WANT_TO_READ, library::READING_LISTS, library::UNRATED;
    library::WantArgs: library::WANT;
    library::WantedArgs: library::WANTED;
    library::ReadingListArgs: library::READING_LIST;
    library::SetRulesArgs: library::SET_RULES;
    library::RateArgs: library::RATE;
    library::AddLibraryArgs: library::ADD_LIBRARY, setup::ADD_LIBRARY;

    drive::ListArgs: drive::LIST;
    drive::PathArgs: drive::STAT, drive::MKDIR;
    drive::GetArgs: drive::GET;
    drive::PutArgs: drive::PUT;
    drive::MoveArgs: drive::MOVE;
    drive::RemoveArgs: drive::REMOVE;
    drive::TrashArgs: drive::TRASH;
    drive::RestoreArgs: drive::RESTORE;
    drive::BrowseArgs: drive::BROWSE;
    drive::AddPlaceArgs: drive::ADD_PLACE;
    drive::ChangePlaceArgs: drive::CHANGE_PLACE;
    drive::RemovePlaceArgs: drive::REMOVE_PLACE;
    drive::MeetsPlaceArgs: drive::MEETS_PLACE;
    drive::LibraryFoldersArgs: drive::LIBRARY_FOLDERS;

    preview::LookArgs: preview::LOOK;

    files::StartArgs: files::START;
    files::StopArgs: files::STOP;

    setup::AddPersonArgs: setup::ADD_PERSON;
    setup::PersonArgs: setup::REMOVE_PERSON;
    setup::SetMinorArgs: setup::SET_MINOR;
    setup::SetOwnerArgs: setup::SET_OWNER;
    setup::SetDisplayArgs: setup::SET_DISPLAY;
    setup::AddAgentArgs: setup::ADD_AGENT;
    setup::AgentArgs: setup::REMOVE_AGENT;
    setup::ServiceArgs: setup::ADD_SERVICE, setup::REMOVE_SERVICE;
    setup::GiveArgs: setup::GIVE, setup::TAKE_BACK;
    setup::PairArgs: setup::PAIR;
    setup::TicketArgs: setup::WITHDRAW;
    setup::DeviceArgs: setup::UNPAIR;

    tinker::FollowArgs: tinker::FOLLOW;
    tinker::SayArgs: tinker::SAY;
    tinker::AnswerArgs: tinker::ANSWER;
    tinker::StopArgs: tinker::STOP;
    tinker::LinkArgs: tinker::LINK, tinker::LINKING, tinker::STOP_LINKING;
    forget::ForgetArgs: forget::FORGET;

    told::OfPerson: told::TOLD;
    told::OfVersion: told::TOLD;

    build::BaseArgs: build::BASE, build::SOURCE;
    build::MakeArgs: build::MAKE;
    chat::ChatArgs: chat::CHAT;
    chat::UndoArgs: chat::UNDO;
}

/// One type of arguments.
#[cfg(test)]
struct Row {
    name: &'static str,
    read: fn(Value) -> Result<(), String>,
    methods: &'static [(&'static str, &'static str)],
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::access;

    /// The methods no table of [`access`] has, since no device is given
    /// them: a facade's own, and those no builder answers any more.
    const NO_DEVICES: [(&str, &str); 3] = [
        ("methods", methods::ON_BEHALF),
        ("chat", chat::CHAT),
        ("chat", chat::UNDO),
    ];

    #[test]
    fn every_method_is_asked_with_one_type() {
        let tables = [
            ("methods", access::PUB),
            ("library", access::LIBRARY),
            ("drive", access::DRIVE),
            ("build", access::BUILD),
            ("preview", access::PREVIEW),
            ("tinker", access::TINKER),
            ("files", access::FILES),
            ("setup", access::PUB_SETUP),
        ];
        // Two that a module of their own names: `forget` is one method,
        // whatever app is asked, and `told` one in each of its two.
        let named = |module, name| match name {
            forget::FORGET => ("forget", name),
            told::TOLD => ("told", name),
            _ => (module, name),
        };
        let mut methods: Vec<_> = tables
            .iter()
            .flat_map(|(module, table)| table.iter().map(move |m| named(*module, m.name)))
            .chain(NO_DEVICES)
            .collect();
        let mut asked: Vec<_> = TABLE.iter().flat_map(|row| row.methods).copied().collect();
        methods.sort_unstable();
        methods.dedup_by(|a, b| a == b && a.1 == forget::FORGET);
        asked.sort_unstable();
        assert_eq!(asked, methods);
    }

    /// A type of the contract whose name says what it is for is in the table.
    #[test]
    fn every_type_of_arguments_is_in_the_table() {
        let modules = [
            ("methods", include_str!("methods.rs")),
            ("library", include_str!("library.rs")),
            ("drive", include_str!("drive.rs")),
            ("build", include_str!("build.rs")),
            ("chat", include_str!("chat.rs")),
            ("preview", include_str!("preview.rs")),
            ("tinker", include_str!("tinker.rs")),
            ("files", include_str!("files.rs")),
            ("setup", include_str!("setup.rs")),
            ("forget", include_str!("forget.rs")),
            ("told", include_str!("told.rs")),
        ];
        let known: BTreeSet<&str> = TABLE.iter().map(|row| row.name).collect();
        let mut found = 0;
        for (module, source) in modules {
            for rest in source.split("\npub struct ").skip(1) {
                let end = rest.find(|c: char| !c.is_alphanumeric()).unwrap();
                if rest[..end].ends_with("Args") {
                    let name = format!("{module}::{}", &rest[..end]);
                    assert!(known.contains(&*name), "{name}");
                    found += 1;
                }
            }
        }
        // And five whose names do not say it.
        assert_eq!(found + 5, TABLE.len());
    }

    #[test]
    fn no_arguments_are_an_empty_map_or_null() {
        for row in TABLE {
            let empty = (row.read)(Value::Map(Vec::new()));
            assert_eq!((row.read)(Value::Null), empty, "{}", row.name);
        }
        let none = TABLE.iter().filter(|row| (row.read)(Value::Null).is_ok());
        let none: Vec<&str> = none.map(|row| row.name).collect();
        assert_eq!(
            none,
            [
                "methods::Empty",
                "library::SeriesArgs",
                "library::Paging",
                "library::SetRulesArgs",
                "tinker::FollowArgs",
                "tinker::LinkArgs",
                "build::BaseArgs"
            ],
            "these can do without any"
        );
    }

    /// A guard an older service never heard of, as `expect` and `tag` are,
    /// is not to be dropped without a word.
    #[test]
    fn a_field_nobody_knows_is_refused() {
        for row in TABLE {
            let args = Value::Map(vec![(
                Value::Text("only_if".into()),
                Value::Text("nobody moved it".into()),
            )]);
            let refused = (row.read)(args).unwrap_err();
            assert!(
                refused.contains("unknown field `only_if`"),
                "{} {refused}",
                row.name
            );
        }
    }

    /// A digest refuses one too, and so do the words an offer brings, which a
    /// reply holds as well and there may grow.
    #[test]
    fn nor_is_one_within_what_an_offer_brings() {
        let map = |fields: &[(&str, Value)]| {
            let fields = fields
                .iter()
                .map(|(k, v)| (Value::Text((*k).into()), v.clone()));
            Value::Map(fields.collect())
        };
        let mut words = vec![("text", Value::Text("bluer".into())), ("at", 7.into())];
        for (more, taken) in [(None, true), (Some(("sure", Value::Bool(false))), false)] {
            words.extend(more);
            let told = ("told", map(&words));
            let person = ("person", Value::Text("ana".into()));
            let offer = map(&[("manifest", Value::Null), person, told.clone()]);
            assert_eq!(read::<methods::OfferArgs>(offer).is_ok(), taken);
            let reply = map(&[told]).deserialized::<told::ToldReply>().unwrap();
            assert_eq!(reply.told.unwrap().text, "bluer");
        }
    }
}
