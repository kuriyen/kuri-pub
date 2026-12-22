//! `pub-preview`, which shows a person a candidate (docs/preview.md).

use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::names::{MAX_LABEL, MAX_NAME, MAX_VERSION};
use kuri_pub::preview::{self, LOOK, Look, LookArgs};
use kuri_pub::{Code, Digest, Kind, Name, Version, access};

use crate::folder::{App, Folder, unknown_field};
use crate::longest;

pub const APP: App = App {
    name: preview::APP,
    methods: access::PREVIEW,
    no_reply: &[FORGET],
    module: include_str!("../../src/preview.rs"),
    not_methods: &["APP"],
    document: include_str!("../../../../docs/preview.md"),
    served_by: &["kuri-pub-preview"],
    make,
};

fn make(f: &mut Folder) {
    let ask = |kind: &str, name: &str, version: &str| LookArgs {
        kind: Kind::new(kind).unwrap(),
        name: Name::new(name).unwrap(),
        version: Version::new(version).unwrap(),
    };
    f.args(LOOK, "", &ask("app", "page", "1.0+p1"));
    let label = |c: &str| c.repeat(MAX_LABEL);
    let most = ask(
        &format!("{}.{}", label("k"), label("q")),
        &longest(MAX_NAME),
        &longest(MAX_VERSION),
    );
    f.args(LOOK, "longest", &most);
    let gone = ForgetArgs {
        person: "ana".into(),
        number: 41,
    };
    f.args(FORGET, "", &gone);
    let secret = Digest::sha256("a secret".as_bytes());
    let look = Look {
        url: format!("https://preview.example/.kuri/open#{}", secret.hex()),
        secs: 120,
    };
    f.reply(LOOK, "", &look);
    let unknown = format!("{LOOK}: {}", unknown_field::<LookArgs>());
    f.faults(
        &[
            (Code::BadName, &unknown),
            (
                Code::BadManifest,
                "1.0+p1 of app/page has no index.html: it is no page",
            ),
            (Code::NotFound, "no candidate 1.0+p1 of app/page for ana"),
            (Code::Storage, "pub is out of reach"),
            (
                Code::NoPerson,
                "this device is no one's: pair it for a person to look at their candidates",
            ),
            (
                Code::ReadOnly,
                "only the home's setup says who no longer has pub",
            ),
        ],
        None,
    );
}
