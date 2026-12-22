//! The program as it runs on a machine that has files, with the depot it
//! runs, behind a home's gateway.

#![cfg(target_os = "linux")]

mod home;

use home::*;
use kuri_link::{Gateway, PairedAs, PeerSet, Person, Value};
use kuri_pub::files::{APP, SERVICES, STOP, Standing};
use kuri_pub::{Channel, Code, Kind, Name};
use kuri_pub_client::Pub;
use kuri_pub_files::config::Config;
use kuri_pub_files::keeper::Keeper;

#[tokio::test(flavor = "multi_thread")]
async fn setup_starts_the_depot_and_it_stays_until_setup_stops_it() {
    let home = Home::new().await;
    // It has nothing to answer by yet, and says how to pair it.
    home.run().says("leave a ticket from the gateway");
    let program = home.paired();
    let (_setup, files) = home.as_(setup(), APP).await;
    let fresh = Standing {
        service: "depot".into(),
        paired: false,
        key: None,
        up: false,
        said: vec![],
    };
    assert_eq!(standing(&files).await, fresh);
    assert!(!home.at("store").exists(), "nothing before it is asked for");

    begun(&files, home.ticket()).await;
    let (_ana, pub_) = home.as_(ana(), kuri_pub::APP).await;
    kinds(&pub_).await;
    // Its key is its own, and not this program's.
    let key = |of: &str| std::fs::read(home.at(&format!("state/{of}/backend.key"))).unwrap();
    assert_ne!(key("depot"), key("own"));

    // A second ticket is not taken while it has a pairing.
    let twice = begin(&files, home.ticket()).await.unwrap_err();
    assert_eq!(twice.code, Code::Conflict, "{twice}");
    kinds(&pub_).await;

    // One that ends is there again.
    let was = child_of(&program).expect("a process of its own");
    signal("-KILL", was);
    program.says("again in 1 s");
    let said = standing(&files).await.said;
    assert!(said.iter().any(|l| l.contains("signal: 9")), "{said:?}");
    kinds(&pub_).await;
    assert_ne!(child_of(&program), Some(was));

    // So is it after a restart of the machine, with nothing asked.
    let depot = child_of(&program).unwrap();
    assert!(program.end());
    assert!(!is_there(depot));
    let program = home.run();
    kinds(&pub_).await;

    // To take it from the home, setup unpairs it at the gateway, by the key
    // it is told, and then stops it.
    let (_setup, files) = home.as_(setup(), APP).await;
    let depot = home.gateway.apps().into_iter();
    let depot = depot
        .filter(|app| app.name == kuri_pub::APP)
        .map(|a| a.owner);
    let depot: Vec<_> = depot.collect();
    let key = standing(&files).await.key.expect("it is paired");
    assert_eq!(key, depot[0].to_string());
    assert!(home.gateway.pairing().peers().remove(&depot[0]).unwrap());
    let stopped = stop(&files, "depot").await.unwrap();
    assert!(!stopped.paired && !stopped.up, "{stopped:?}");
    assert_eq!(stopped.key, None);
    assert_eq!(child_of(&program), None);
    // Its pairing is gone and its store is not.
    let left: Vec<_> = std::fs::read_dir(home.at("state/depot")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(home.at("store/index").exists());
    assert!(!stop(&files, "depot").await.unwrap().paired, "and again");
    drop(files);
    assert!(program.end());

    // Nor does it come back by itself. It does by another ticket.
    let program = home.run();
    program.says("registered with the gateway");
    assert_eq!(child_of(&program), None);
    let (_setup, files) = home.as_(setup(), APP).await;
    begun(&files, home.ticket()).await;
    kinds(&pub_).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_that_cannot_pair_is_left_without_a_pairing() {
    let home = Home::new().await;
    let program = home.paired();
    let (_setup, files) = home.as_(setup(), APP).await;

    // What is no ticket does not get as far as a process, and is not said.
    let ticket = home.ticket();
    let bad = begin(&files, ticket[..60].into()).await.unwrap_err();
    assert_eq!(bad.code, Code::BadName, "{bad}");
    assert!(!bad.detail.contains(&ticket[12..30]), "{bad}");
    assert_eq!(standing(&files).await.said, [""; 0]);

    // One the gateway never gave, or no longer takes.
    let other = Gateway::new(PeerSet::default());
    let other = other.pairing().issue(home.node.bound_addr(), MINUTE);
    let refused = begin(&files, other.to_string()).await.unwrap();
    assert!(!refused.paired && !refused.up, "{refused:?}");
    let said = refused.said.join("\n");
    assert!(said.contains("pairing"), "{said}");
    assert_eq!(child_of(&program), None);
    assert!(!home.at("state/depot/gateway.ticket").exists());

    // And the next is taken.
    begun(&files, home.ticket()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_but_setup_asks_it_and_only_for_what_is_configured() {
    let home = Home::new().await;
    let _program = home.paired();
    let agent = PairedAs::Agent {
        name: "tinker".parse().unwrap(),
        acts_for: Person::new("ana").unwrap(),
    };
    let builder = PairedAs::Service("builder".parse().unwrap());
    for who in [ana(), agent, builder] {
        let said = format!("{who:?}");
        let (_node, other) = home.as_(who, APP).await;
        let begun = begin(&other, home.ticket()).await.unwrap_err();
        assert_eq!(begun.code, Code::ReadOnly, "{said}: {begun}");
        let stopped = stop(&other, "depot").await.unwrap_err();
        assert_eq!(stopped.code, Code::ReadOnly, "{said}: {stopped}");
        let all = ask::<Vec<Standing>>(&other, SERVICES, &Value::Null).await;
        assert_eq!(all.unwrap_err().code, Code::ReadOnly, "{said}");
    }
    let (_setup, files) = home.as_(setup(), APP).await;
    for service in ["drive", "own", "../state", ""] {
        let none = stop(&files, service).await.unwrap_err();
        assert_eq!(none.code, Code::NotFound, "{none}");
    }
    // A field nobody knows may be a guard.
    let more = Value::Map(vec![
        ("service".into(), "depot".into()),
        ("unless".into(), "it is busy".into()),
    ]);
    let more = ask::<Standing>(&files, STOP, &more).await.unwrap_err();
    assert_eq!(more.code, Code::BadName, "{more}");
}

/// Killed, it cannot stop what it started. The depot has to notice: another
/// could not open the store.
#[tokio::test(flavor = "multi_thread")]
async fn a_service_does_not_outlive_the_program() {
    let home = Home::new().await;
    let mut program = home.paired();
    let (_setup, files) = home.as_(setup(), APP).await;
    begun(&files, home.ticket()).await;
    let depot = child_of(&program).unwrap();
    program.child.kill().unwrap();
    until("the depot has ended", || !is_there(depot));

    // Two at once would each start the depot.
    let program = home.run();
    program.says("depot: registered with the gateway");
    home.run().says("this program runs already");
}

#[tokio::test(flavor = "multi_thread")]
async fn before_its_first_start_it_is_made_ready_and_given_a_page() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new().await;
    std::fs::remove_dir(home.at("mods")).unwrap();
    let config = home.config();
    let config = config.to_str().unwrap();
    let mode = |of: &str| home.at(of).metadata().unwrap().permissions().mode() & 0o777;
    let names = |of: &str| std::fs::read_dir(home.at(of)).unwrap().count();
    for _ in 0..2 {
        let (well, _, said) = command(&["prepare", config]);
        assert!(well, "{said}");
        for (folder, is) in [("state/depot", 0o700), ("store", 0o700), ("mods", 0o755)] {
            assert_eq!((mode(folder), names(folder)), (is, 0), "{folder}");
        }
    }

    let (tree, out) = (home.at("tree"), home.at("out"));
    for dir in [&tree, &out] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join("index.html"), "<p>hello</p>").unwrap();
    }
    let (tree, out) = (tree.to_str().unwrap(), out.to_str().unwrap());
    let publish = |version, config| {
        let of = [
            "publish", config, "app", "page", version, tree, out, "stable",
        ];
        command(&of)
    };
    for (version, then) in [
        ("1.0", "stable points to 1.0 now"),
        ("1.0", "stable points to 1.0, and is left there"),
        // Someone chose what is on it, for all this knows.
        ("1.1", "stable points to 1.0, and is left there"),
    ] {
        let (well, _, said) = publish(version, config);
        assert!(well && said.contains(then), "{version}: {said}");
    }
    assert_eq!(names("state/depot"), 0, "nothing of it stays there");

    let _program = home.paired();
    let (well, _, said) = publish("1.2", config);
    assert!(
        !well && said.contains("this program runs already"),
        "{said}"
    );
    let (_setup, files) = home.as_(setup(), APP).await;
    begun(&files, home.ticket()).await;
    let (_ana, pub_) = home.as_(ana(), kuri_pub::APP).await;
    kinds(&pub_).await;
    let (kind, name) = (Kind::new("app").unwrap(), Name::new("page").unwrap());
    let pub_ = Pub(pub_);
    let stable = Channel::new("stable").unwrap();
    let on = pub_.on_channel(&kind, &name, &stable).await.unwrap();
    assert_eq!(on.manifest.version().as_str(), "1.0");
    assert_eq!(on.manifest.files()[0].path, "index.html");
    let all = pub_.versions_in_order(&kind, &name).await.unwrap();
    assert_eq!(all, ["1.0", "1.1"]);
}

#[test]
fn every_folder_it_cannot_work_in_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().display();
    let config = dir.path().join("files.toml");
    let prepare = |store: &str, share: &str| {
        let text = format!(
            "state = '{at}/state'\n[depot]\nstore = '{at}/{store}'\nshare = '{at}/{share}'\n"
        );
        std::fs::write(&config, text).unwrap();
        command(&["prepare", config.to_str().unwrap()])
    };
    // As where the disk is not mounted.
    let (well, _, said) = prepare("disk/store", "other/mods");
    assert!(!well);
    for folder in ["disk/store", "other/mods"] {
        let why = format!("{at}/{folder}: the folder it is to be in is not there");
        assert!(said.contains(&why), "{said}");
    }
    assert!(!dir.path().join("disk").exists());
    for file in ["a", "b"] {
        std::fs::write(dir.path().join(file), "").unwrap();
    }
    let (well, _, said) = prepare("a", "b");
    assert!(!well);
    for folder in ["a", "b"] {
        assert!(
            said.contains(&format!("{at}/{folder}: Not a dir")),
            "{said}"
        );
    }
}

#[test]
fn a_mark_tells_which_folder_a_share_is() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().to_str().unwrap();
    let (well, left, _) = command(&["mark", at]);
    assert!(well);
    let (name, text) = left.trim_end().split_once(' ').unwrap();
    let there = std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(there, text);
    assert!(command(&["unmark", at, name]).0);
    assert!(!dir.path().join(name).exists());
    assert!(!command(&["unmark", at, "../x"]).0);
    let (well, _, said) = command(&["mark"]);
    assert!(!well && said.contains("usage"), "{said}");
}

/// What setup asks just as the program ends would start a service that nothing
/// stops, and that has the store when the next program wants it.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_started_by_one_that_has_ended() {
    let home = Home::new().await;
    let keeper = Keeper::open(Config::read(&home.config()).unwrap()).unwrap();
    let another = || Keeper::open(Config::read(&home.config()).unwrap());
    assert!(another().unwrap_err().contains("runs already"));
    assert!(!Keeper::is_free(&home.at("state/own")).unwrap());
    keeper.end().await;
    let late = keeper.start("depot", home.ticket()).await.unwrap_err();
    assert_eq!(late.code, Code::Storage, "{late}");
    // It is there still, unless it makes way for another.
    assert!(!Keeper::is_free(&home.at("state/own")).unwrap());
    keeper.let_go();
    assert!(Keeper::is_free(&home.at("state/own")).unwrap());
    assert!(another().is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_others_can_look_into_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new().await;
    let is = |of: &str, mode: u32| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(home.at(of), mode).unwrap();
    };
    std::fs::create_dir_all(home.at("state/own")).unwrap();
    is("state", 0o755);
    is("state/own", 0o700);
    home.run()
        .says("state: others may look into it: make it 700");
    // Nor its own folder, which one made by hand often is.
    is("state", 0o700);
    is("state/own", 0o755);
    home.run()
        .says("state/own: others may look into it: make it 700");
}
