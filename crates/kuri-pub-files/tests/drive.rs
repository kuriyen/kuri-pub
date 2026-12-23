//! The drive as the program runs it beside the depot: started by setup, with
//! places its owner makes, and kept out of what is the program's own.

#![cfg(target_os = "linux")]

mod home;

use std::path::Path;

use home::*;
use kuri_link::{Client, Value};
use kuri_pub::Code;
use kuri_pub::drive::{
    self, AddPlaceArgs, BrowseArgs, EntryPage, FolderPage, LibraryFoldersArgs, ListArgs, PlaceKind,
    PlaceRule,
};
use kuri_pub::files::{APP, SERVICES, Standing};
use kuri_pub_files::local::standing as standing_here;

/// The whole of where the home's folders are, with the program's among them.
const DRIVE: &str = "[drive]\nroots = ['{at}']\n";

async fn all_standing(files: &Client) -> Vec<Standing> {
    ask(files, SERVICES, &Value::Null).await.unwrap()
}

fn place(home: &Home, dir: &str) -> AddPlaceArgs {
    AddPlaceArgs {
        name: dir.to_owned(),
        kind: Some(PlaceKind::Files),
        root: home.dir.path().to_str().unwrap().into(),
        dir: dir.into(),
        each: false,
        read: None,
        write: None,
    }
}

/// The folders an owner may pick from.
async fn folders(home: &Home, drive: &Client) -> Vec<String> {
    let args = BrowseArgs {
        root: home.dir.path().to_str().unwrap().into(),
        dir: String::new(),
        after: None,
        limit: None,
    };
    let page: FolderPage = ask(drive, drive::BROWSE, &args).await.unwrap();
    page.items.into_iter().map(|folder| folder.name).collect()
}

async fn names(drive: &Client, place: &str) -> Vec<String> {
    let args = ListArgs {
        place: place.into(),
        dir: String::new(),
        after: None,
        limit: None,
    };
    let page: EntryPage = ask(drive, drive::LIST, &args).await.unwrap();
    page.items.into_iter().map(|entry| entry.name).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_starts_the_drive_and_its_owner_shares_a_folder() {
    let home = Home::with(DRIVE).await;
    std::fs::create_dir(home.at("family")).unwrap();
    std::fs::write(home.at("family/letter.txt"), "dear all").unwrap();
    // The installer sees what the drive could do, and has nothing to tell it.
    let config = home.config();
    let args = ["prepare", config.to_str().unwrap()];
    let (well, _, said) = command_of(&home.program, &args);
    let can = format!(
        "drive: the root {}: it can read and change family\n",
        home.dir.path().display()
    );
    assert!(well && said.contains(&can), "{said}");
    assert!(home.at("state/drive").is_dir());

    let program = home.paired();
    let (_setup, files) = home.as_(setup(), APP).await;
    let services: Vec<_> = all_standing(&files).await;
    let services: Vec<_> = services.iter().map(|s| (&*s.service, s.paired)).collect();
    assert_eq!(services, [("depot", false), ("drive", false)]);
    let begun = begin_the("drive", &files, home.ticket()).await.unwrap();
    assert!(begun.paired && begun.up, "{begun:?}");

    // It waits for setup to say which folders are the library's, as a drive
    // started in any other way does.
    let (_a, drive) = home.as_(ana(), drive::APP).await;
    let early = ask::<PlaceRule>(&drive, drive::ADD_PLACE, &place(&home, "family")).await;
    assert_eq!(early.unwrap_err().code, Code::NotReady);
    let (_s, setups) = home.as_(setup(), drive::APP).await;
    let none = LibraryFoldersArgs { folders: vec![] };
    ask::<()>(&setups, drive::LIBRARY_FOLDERS, &none)
        .await
        .unwrap();

    // Of all there is in the root, the owner is shown their own.
    assert_eq!(folders(&home, &drive).await, ["family"]);
    for own in ["state", "state/drive", "store", "mods", "etc"] {
        let e = ask::<PlaceRule>(&drive, drive::ADD_PLACE, &place(&home, own)).await;
        assert_eq!(e.unwrap_err().code, Code::NotApart, "{own}");
    }
    let family: PlaceRule = ask(&drive, drive::ADD_PLACE, &place(&home, "family"))
        .await
        .unwrap();
    assert_eq!(names(&drive, &family.place).await, ["letter.txt"]);

    // Removed as a service, it leaves the files and the list of its places.
    // Added again, it has them, as another node.
    let before = std::fs::read(home.at("state/drive/backend.key")).unwrap();
    let key = all_standing(&files).await[1].key.clone().unwrap();
    let key = key.parse().unwrap();
    assert!(home.gateway.pairing().peers().remove(&key).unwrap());
    assert!(!stop(&files, "drive").await.unwrap().paired);
    assert!(home.at("state/drive/places.json").exists());
    drop(program);
    let program = home.run();
    program.says("registered with the gateway");
    let (_setup, files) = home.as_(setup(), APP).await;
    assert!(
        begin_the("drive", &files, home.ticket())
            .await
            .unwrap()
            .paired
    );
    assert_ne!(
        std::fs::read(home.at("state/drive/backend.key")).unwrap(),
        before
    );
    let (_a, drive) = home.as_(ana(), drive::APP).await;
    assert_eq!(names(&drive, &family.place).await, ["letter.txt"]);
}

/// Each with a process and a key of its own, so that one that ends takes
/// nothing else with it.
#[tokio::test(flavor = "multi_thread")]
async fn the_depot_and_the_drive_run_side_by_side() {
    let home = Home::with(DRIVE).await;
    let (installed, config) = (home.program.clone(), home.config());
    let run = |what| command_of(&installed, &[what, config.to_str().unwrap()]);
    let status = || run("status");
    assert!(!status().0, "nothing runs");
    let program = home.paired();
    let (_setup, files) = home.as_(setup(), APP).await;
    let (_, said, _) = status();
    assert_eq!(
        said,
        "this program: registered with the gateway\n\
         depot: not started by setup\ndrive: not started by setup\n"
    );
    for service in ["depot", "drive"] {
        let begun = begin_the(service, &files, home.ticket()).await.unwrap();
        assert!(begun.up, "{begun:?}");
    }
    let keys: Vec<_> = all_standing(&files).await;
    assert_ne!(keys[0].key, keys[1].key);
    until("both are registered", || {
        let (well, said, _) = status();
        well && said.matches("registered with the gateway").count() == 3
    });
    let both = children_of(program.child.id());
    assert_eq!(both.len(), 2);
    signal("-KILL", both[0]);
    // One that is gone is not reached either, whatever it said last.
    let own = home.at("state/own");
    let ended = loop {
        let now = standing_here(&own).await.unwrap().unwrap();
        if let Some(ended) = now.services.into_iter().find(|s| !s.up) {
            break ended;
        }
    };
    assert!(ended.paired && !ended.registered, "{ended:?}");
    until("it is started again", || {
        let now = children_of(program.child.id());
        now.len() == 2 && !now.contains(&both[0])
    });
    assert!(children_of(program.child.id()).contains(&both[1]));
    until("both are registered", || {
        status().1.matches("registered with the gateway").count() == 3
    });
    // While the gateway is away they stay, and it is seen that they are not
    // reached.
    let both = children_of(program.child.id());
    let _folders = home.goes_off().await;
    until("they are not connected", || {
        status().1.matches("not connected to the gateway").count() == 3
    });
    assert_eq!(children_of(program.child.id()), both);
    let end = run("end");
    assert!(end.0, "{}", end.2);
    assert!(both.iter().all(|pid| !is_there(*pid)));
    assert!(!status().0);
    assert!(run("end").0, "and again");
    // One that has begun and does not listen yet has not ended.
    let lock = std::fs::File::open(own.join("lock")).unwrap();
    lock.lock().unwrap();
    let (well, _, said) = run("end");
    assert!(!well && said.contains("ask again in a minute"), "{said}");
}

#[test]
fn a_root_that_is_of_no_use_is_said_before_a_home_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    std::fs::create_dir_all(at.join("etc")).unwrap();
    std::fs::create_dir_all(at.join("films/old")).unwrap();
    let config = at.join("etc/files.toml");
    let program = installed(at);
    let prepare = |roots: &str| {
        let at = at.display();
        let text = format!("state = '{at}/state'\n[drive]\nroots = [{roots}]\n");
        std::fs::write(&config, text).unwrap();
        command_of(&program, &["prepare", config.to_str().unwrap()])
    };
    let root = |name: &str| format!("'{}'", at.join(name).display());
    // As where a disk is not mounted, or a name is mistyped.
    let (well, _, said) = prepare(&[root("films"), root("usb")].join(", "));
    assert!(!well);
    let why = format!("drive: the root {}/usb: ", at.display());
    assert!(said.contains(&why), "{said}");
    let can = format!(
        "the root {}/films: it can read and change old",
        at.display()
    );
    assert!(said.contains(&can), "{said}");
    assert!(!at.join("usb").exists(), "it is not made");
    let (well, _, said) = prepare(&root("films"));
    assert!(well, "{said}");
    // Nor is anything left in the home's own folder.
    assert_eq!(names_in(&at.join("films")), ["old"]);

    let (well, _, said) = prepare(&root("etc"));
    assert!(!well);
    assert!(said.contains("(the folder this file is in)"), "{said}");
}

fn names_in(dir: &Path) -> Vec<String> {
    let all = std::fs::read_dir(dir).unwrap();
    all.map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}
