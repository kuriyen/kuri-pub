//! `pub-setup`, by which an owner sets the home up (docs/setup.md).

use ciborium::Value;
use kuri_link::{NodeKey, Ticket};
use kuri_pub::setup::{
    self, ADD_AGENT, ADD_LIBRARY, ADD_PERSON, ADD_SERVICE, APPS, AddAgentArgs, AddLibraryArgs,
    AddPersonArgs, AgentArgs, AgentItem, Apps, DeviceArgs, DeviceItem, GIVE, GiveArgs, HOUSEHOLD,
    Household, Issued, LOOK_TICKET, LibraryFolders, Made, Need, Needed, PAIR, Pages, PairArgs,
    PersonArgs, PersonItem, REMOVE_AGENT, REMOVE_PERSON, REMOVE_SERVICE, Role, SET_DISPLAY,
    SET_MINOR, SET_OWNER, ServiceArgs, ServiceItem, SetDisplayArgs, SetMinorArgs, SetOwnerArgs,
    TAKE_BACK, TicketArgs, TicketItem, To, UNPAIR, WITHDRAW, WaitingItem,
};
use kuri_pub::{Code, access, methods};

use crate::WHEN;
use crate::folder::{self, App, Folder, unknown_field};

pub const APP: App = App {
    name: setup::APP,
    methods: access::PUB_SETUP,
    no_reply: &[],
    module: include_str!("../../src/setup.rs"),
    not_methods: &["APP"],
    document: include_str!("../../../../docs/setup.md"),
    served_by: &["kuri-pub-setup"],
    make,
};

/// Two tickets as a gateway writes them, one that a phone scans and one that a
/// link opens. The gateway of both is at an address no one has.
const SCANNED: &str = "KURI-LINK:UVQXMALCNFSFQIH5C4SDQWVAY5NWJ63YZVQC7IOZSH66X53LCPCY5VYC5LEDL2PWDBRGS4EBNYYTSMROGAXDELRXHI2DIMZTMVZGK3DBPGAXM2DUORYHGORPF5ZGK3DBPEXGK6DBNVYGYZJPMV2G623FNZIGC3RAMFYHAJ3TEB2GSY3LMV2C4";
const OPENED: &str = "KURI-LINK:UZQXMALCNFSFQIH5C4SDQWVAY5NWJ63YZVQC7IOZSH66X53LCPCY5VYC5LEDL2PWDBRGS4EBNYYTSMROGAXDELRXHI2DIMZTMVZGK3DBPGAXM2DUORYHGORPF5ZGK3DBPEXGK6DBNVYGYZJPMV2G623FNZIGCIDQMFTWKJ3TEB2GSY3LMV2C4ZDUNNSXSWBAMEQHIZLNOBXXEYLSPEQGWZLZEB2GQYLUEBUXGIDON5RG6ZDZE5ZQ";

/// The name of the ticket `text`, by which a home speaks of it.
fn name_of(text: &str) -> String {
    text.parse::<Ticket>().expect("a ticket").id()
}

/// A device's key.
fn key(seed: u8) -> String {
    NodeKey::from_bytes(&[seed; 32]).public().to_string()
}

fn device(seed: u8, role: Role) -> DeviceItem {
    DeviceItem {
        device: key(seed),
        role,
        agent: (role == Role::Agent).then(|| "tinker".into()),
        paired: true,
    }
}

fn person(name: &str, services: &[&str]) -> PersonItem {
    PersonItem {
        person: name.into(),
        display: None,
        minor: false,
        owner: false,
        agents: Vec::new(),
        services: services.iter().map(|s| (*s).into()).collect(),
        devices: Vec::new(),
        tickets: Vec::new(),
    }
}

/// Everyone in the home: an owner, an adult and a minor, with a device of each
/// role among them, and two tickets that no one has redeemed. The owner has two
/// agents, of which one is paired.
fn persons() -> Vec<PersonItem> {
    let ticket = |text: &str, role, agent: Option<&str>| TicketItem {
        ticket: name_of(text),
        role,
        agent: agent.map(str::to_owned),
        expires: WHEN + 600_000,
    };
    vec![
        PersonItem {
            owner: true,
            display: Some("Ana Sørensen".into()),
            agents: vec![
                AgentItem {
                    agent: "helper".into(),
                    display: Some("Ana's helper".into()),
                },
                AgentItem {
                    agent: "notes".into(),
                    display: None,
                },
            ],
            devices: vec![
                device(1, Role::App),
                device(2, Role::Setup),
                // The assistant, which only acts for ana, and her own agent.
                device(3, Role::Agent),
                DeviceItem {
                    agent: Some("helper".into()),
                    ..device(8, Role::Agent)
                },
            ],
            ..person("ana", &["library"])
        },
        PersonItem {
            devices: vec![
                device(4, Role::App),
                // Unpaired by hand at the gateway, say.
                DeviceItem {
                    paired: false,
                    ..device(5, Role::Page)
                },
            ],
            tickets: vec![
                ticket(SCANNED, Role::Agent, Some("tinker")),
                ticket(OPENED, Role::Page, None),
            ],
            ..person("bo", &["builder", "drive"])
        },
        PersonItem {
            minor: true,
            devices: vec![device(6, Role::Page), device(7, Role::Preview)],
            ..person("cy", &["drive"])
        },
    ]
}

/// The services a home can run. Those in `added` it has, and they run. The
/// assistant is for owners alone.
fn services(added: &[&str]) -> Vec<ServiceItem> {
    let all = [
        "builder",
        "chat",
        "drive",
        "library",
        "previewer",
        "pub",
        "tinker",
    ];
    let item = |service: &str| ServiceItem {
        service: service.into(),
        added: added.contains(&service),
        runs: added.contains(&service),
        given: service != "tinker",
        why: None,
        needs: None,
    };
    all.map(item).to_vec()
}

fn pages() -> Pages {
    let at = |address: &str| vec![address.to_owned()];
    Pages {
        setup: at("https://setup.example"),
        page: vec!["https://pub.example".into(), "https://pub.home".into()],
        preview: at("https://preview.example"),
    }
}

/// A home where the library, which cy had, has yet to forget them, and where
/// the drive was added since and ends as soon as it is started.
fn home() -> Household {
    let why = "/srv/drive: no such folder\nit ended: exit status: 1; again in 8 s";
    let mut services = services(&["builder", "drive", "library", "previewer", "pub", "tinker"]);
    let drive = services.iter_mut().find(|item| item.service == "drive");
    let drive = drive.expect("the home has it");
    (drive.runs, drive.why) = (false, Some(why.into()));
    Household {
        number: 27,
        done: 24,
        persons: persons(),
        services,
        pages: pages(),
        waiting: vec![
            WaitingItem {
                number: 25,
                service: "library".into(),
                to: To::Forget,
                person: Some("cy".into()),
                why: Some("no answer: nothing in 30 seconds".into()),
            },
            WaitingItem {
                number: 26,
                service: "drive".into(),
                to: To::Start,
                person: None,
                why: Some(why.into()),
            },
        ],
        trouble: None,
    }
}

fn make(f: &mut Folder) {
    f.args(APPS, "", &methods::Empty {});
    let apps = |apps: &[&str]| Apps {
        apps: apps.iter().map(|a| (*a).into()).collect(),
    };
    f.reply(
        APPS,
        "",
        &apps(&["pub", "pub-drive", "pub-library", "pub-setup"]),
    );
    f.reply(APPS, "none", &apps(&[]));

    f.args(HOUSEHOLD, "", &methods::Empty {});
    f.reply(HOUSEHOLD, "", &home());
    let before_anyone = Household {
        number: 0,
        done: 0,
        persons: Vec::new(),
        services: services(&[]),
        pages: Pages {
            preview: Vec::new(),
            ..pages()
        },
        waiting: Vec::new(),
        trouble: None,
    };
    f.reply(HOUSEHOLD, "first", &before_anyone);
    let mut stuck = home();
    stuck.waiting[0].why = None;
    stuck.trouble = Some("the household's log did not answer: nothing in 10 seconds".into());
    f.reply(HOUSEHOLD, "trouble", &stuck);
    let mut needs = home();
    needs.waiting.clear();
    needs.done = needs.number;
    for item in needs.services.iter_mut().filter(|item| item.added) {
        (item.runs, item.why) = (true, None);
        item.needs = (item.service == "library").then(|| Need {
            what: Needed::Library,
            detail: "no library is given to anyone yet: pick a folder of the books share for one, \
                     or say who reads those there are"
                .into(),
        });
    }
    f.reply(HOUSEHOLD, "needs", &needs);
    let read = f.later("household.reply.role", &home(), |v| {
        let persons = folder::at(v, "persons");
        let devices = folder::at(persons, "devices");
        *folder::at(devices, "role") = Value::Text("board".into());
    });
    assert_eq!(read.persons[0].devices[0].role, Role::Other);
    let read = f.later("household.reply.to", &home(), |v| {
        *folder::at(folder::at(v, "waiting"), "to") = Value::Text("rest".into());
    });
    assert_eq!(read.waiting[0].to, To::Other);

    changes(f);
    tickets(f);
    f.faults(
        &[
            (Code::BadName, &unknown_field::<PersonArgs>()),
            (Code::NotFound, "no di in the household"),
            (
                Code::NotApart,
                "/volume1/books/novels is, holds or is inside a folder the drive shares, as \"Books\": \
                 it can be the library's once that is no longer shared",
            ),
            (
                Code::NotReady,
                "the drive: no answer: nothing in 10 seconds; this changed nothing",
            ),
            (Code::Conflict, "the home runs drive already"),
            (
                Code::Storage,
                "the household's log did not answer: nothing in 10 seconds; this changed nothing",
            ),
            (Code::NoPerson, "this device is no one's in this home"),
            (
                Code::NotOwner,
                "only an owner sets the home up, on the setup page or in the native app",
            ),
            (
                Code::Unanswered,
                "the household's log did not answer: nothing in 10 seconds; \
                 the change may have been made, or not",
            ),
            (
                Code::Gateway,
                "the gateway did not answer: connection refused",
            ),
            (Code::NameUsed, "di was given to someone already"),
            (Code::NoChange, "cy is a minor already"),
            (Code::LastOwner, "ana is the household's last owner"),
            (
                Code::MinorOwner,
                "cy cannot be a minor and an owner: an owner is an adult",
            ),
            (
                Code::MinorAgent,
                "cy cannot be a minor and have agents: an agent is an adult's",
            ),
            (
                Code::NotStarted,
                "/srv/pub/mods: the folder it is to be in is not there\nit ended: exit status: 1",
            ),
        ],
        None,
    );
}

/// What changes the household, a ticket apart. Each is answered alike.
fn changes(f: &mut Folder) {
    let person = |name: &str| PersonArgs {
        person: name.into(),
    };
    let add = |person: &str, minor, owner| AddPersonArgs {
        person: person.into(),
        minor,
        owner,
    };
    f.args(ADD_PERSON, "", &add("di", true, false));
    f.args(ADD_PERSON, "owner", &add("ana", false, true));
    f.args(ADD_PERSON, "longest", &add(&"d".repeat(64), true, false));
    f.args(REMOVE_PERSON, "", &person("di"));
    let minor = |minor| SetMinorArgs {
        person: "cy".into(),
        minor,
    };
    f.args(SET_MINOR, "", &minor(true));
    f.args(SET_MINOR, "adult", &minor(false));
    let owner = |owner| SetOwnerArgs {
        person: "bo".into(),
        owner,
    };
    f.args(SET_OWNER, "", &owner(true));
    f.args(SET_OWNER, "no", &owner(false));
    let display = |display: Option<&str>| SetDisplayArgs {
        name: "bo".into(),
        display: display.map(str::to_owned),
    };
    f.args(SET_DISPLAY, "", &display(Some("伯寶")));
    f.args(SET_DISPLAY, "none", &display(None));
    let agent = AddAgentArgs {
        person: "bo".into(),
        agent: "reminder".into(),
    };
    f.args(ADD_AGENT, "", &agent);
    let AddAgentArgs { agent, .. } = agent;
    f.args(REMOVE_AGENT, "", &AgentArgs { agent });
    let service = ServiceArgs {
        service: "drive".into(),
    };
    f.args(ADD_SERVICE, "", &service);
    f.args(REMOVE_SERVICE, "", &service);
    let novels = AddLibraryArgs {
        name: "Novels".into(),
        folder: "/volume1/books/novels".into(),
    };
    f.args(ADD_LIBRARY, "", &novels);
    let made = LibraryFolders {
        id: 3,
        name: novels.name,
        folders: vec![novels.folder],
        elsewhere: Vec::new(),
    };
    f.reply(ADD_LIBRARY, "", &made);
    let given = GiveArgs {
        person: "cy".into(),
        service: "library".into(),
    };
    f.args(GIVE, "", &given);
    f.args(TAKE_BACK, "", &given);
    let ticket = name_of(SCANNED);
    f.args(WITHDRAW, "", &TicketArgs { ticket });
    f.args(UNPAIR, "", &DeviceArgs { device: key(5) });
    for (method, waits) in [
        (ADD_PERSON, false),
        (REMOVE_PERSON, true),
        (SET_MINOR, false),
        (SET_OWNER, true),
        (SET_DISPLAY, false),
        (ADD_AGENT, false),
        (REMOVE_AGENT, false),
        (ADD_SERVICE, true),
        (REMOVE_SERVICE, true),
        (GIVE, false),
        (TAKE_BACK, true),
        (WITHDRAW, false),
        (UNPAIR, false),
    ] {
        let made = |done| Made { number: 28, done };
        f.reply(method, "", &made(true));
        // Every one of these may be. These take a service from someone, which
        // that service has to forget, or start or stop one.
        if waits {
            f.reply(method, "waits", &made(false));
        }
    }
}

fn tickets(f: &mut Folder) {
    let pair = |role| PairArgs {
        person: "bo".into(),
        role,
        agent: None,
        origin: None,
    };
    f.args(PAIR, "", &pair(Role::App));
    let page = PairArgs {
        origin: Some("https://pub.home".into()),
        ..pair(Role::Page)
    };
    f.args(PAIR, "page", &page);
    let agent = PairArgs {
        agent: Some("tinker".into()),
        ..pair(Role::Agent)
    };
    f.args(PAIR, "agent", &agent);
    let own = PairArgs {
        person: "ana".into(),
        agent: Some("notes".into()),
        ..pair(Role::Agent)
    };
    f.args(PAIR, "agent.own", &own);
    let issued = |ticket: &str, page: Option<&str>| Issued {
        number: 28,
        done: true,
        ticket: ticket.into(),
        link: page.map(|page| format!("{page}/#{ticket}")),
        name: name_of(ticket),
        expires: WHEN + 600_000,
    };
    f.reply(PAIR, "", &issued(SCANNED, None));
    f.reply(PAIR, "page", &issued(OPENED, Some("https://pub.home")));
    f.args(LOOK_TICKET, "", &methods::Empty {});
    let look = issued(OPENED, Some("https://preview.example"));
    f.reply(LOOK_TICKET, "", &look);
}

/// Whoever adds a role comes by here, and gives a device of it a sample.
#[test]
fn a_device_of_each_role_is_in_the_home() {
    let known = |role: &Role| match role {
        Role::App | Role::Setup | Role::Page | Role::Preview | Role::Agent => true,
        Role::Other => false,
    };
    let devices = persons().into_iter().flat_map(|p| p.devices);
    let roles: std::collections::HashSet<Role> = devices.map(|d| d.role).collect();
    assert!(roles.iter().all(known) && roles.len() == 5, "{roles:?}");
}
