//! The admin of Kavita the bridge makes itself, and what it does in front of
//! a Kavita whose admin it does not know.

use std::sync::Arc;

use kuri_pub::Code;
use kuri_pub::library::{Checked, Needed};
use kuri_pub_library::config;

use crate::kavita::{ADMIN_KEY, Admin, Setup};

fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// How often Kavita was asked for `path`.
fn asked(seen: &[String], path: &str) -> usize {
    seen.iter().filter(|r| r.ends_with(path)).count()
}

/// What `checked` says is needed, and what is said of it.
fn needs(checked: Checked) -> (Needed, String) {
    let needs = checked.needs.unwrap();
    (needs.what, needs.detail)
}

#[tokio::test]
async fn a_fresh_kavita_gets_the_bridges_own_admin() {
    let s = Setup::fresh().await;
    let bridge = Arc::new(s.start());
    // Two at once make one.
    let (a, b) = tokio::join!(bridge.check(), bridge.check());
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a, b);
    assert_eq!(a.server.as_deref(), Some("0.9.1.4"));
    // It has an admin and nothing to read yet.
    assert!(!a.ready);
    assert_eq!(needs(a).0, Needed::Library);
    let seen = s.seen();
    assert_eq!(asked(&seen, "Account/register"), 1, "{seen:?}");
    assert_eq!(asked(&seen, "Account/create-auth-key"), 1, "{seen:?}");

    let files = s.files();
    let admin = s.fake.lock().unwrap().admin.clone().unwrap();
    assert_eq!(admin.name, "pub.library");
    assert!(kuri_link::Person::new(&admin.name).is_err(), "no person's");
    let kept = |path| std::fs::read_to_string(path).unwrap().trim().to_owned();
    assert_eq!(kept(&files.password), admin.password);
    assert_eq!(
        admin.keys.values().collect::<Vec<_>>(),
        [&kept(&files.admin)]
    );
    assert!(admin.password.len() >= 32, "one no one guesses");
    for file in [&files.password, &files.admin] {
        assert_eq!(mode(file), 0o600, "{}", file.display());
    }
    assert_eq!(mode(&s.state()), 0o700);
    let another = Setup::fresh().await;
    another.start().check().await.unwrap();
    assert_ne!(kept(&another.files().password), admin.password);

    // The next start knows them.
    s.start().check().await.unwrap();
    let seen = s.seen();
    assert_eq!(asked(&seen, "register") + asked(&seen, "login"), 0);
}

/// Each step is written down before the next one needs it: whatever the
/// bridge had done when it stopped, it goes on from there, with the one
/// password and the one key.
#[tokio::test]
async fn a_bridge_stopped_between_two_steps_goes_on_from_there() {
    let s = Setup::fresh().await;
    let files = s.files();
    s.start().check().await.unwrap();
    let whole = s.fake.lock().unwrap().admin.clone();
    let password = std::fs::read_to_string(&files.password).unwrap();
    let no_key = |admin: Option<Admin>| {
        admin.map(|admin| Admin {
            keys: Default::default(),
            ..admin
        })
    };
    type Stopped = (&'static str, Option<Admin>, [usize; 3]);
    let stopped: [Stopped; 3] = [
        ("before the admin was made", None, [1, 0, 1]),
        ("before the key was made", no_key(whole.clone()), [0, 1, 1]),
        ("before the key was kept", whole.clone(), [0, 1, 0]),
    ];
    for (when, there, asks) in stopped {
        s.fake.lock().unwrap().admin = there;
        std::fs::remove_file(&files.admin).unwrap();
        s.seen();
        let checked = s.start().check().await.unwrap();
        assert_eq!(needs(checked).0, Needed::Library, "{when}");
        let seen = s.seen();
        let paths = ["Account/register", "Account/login", "create-auth-key"];
        assert_eq!(paths.map(|path| asked(&seen, path)), asks, "{when}");
        let admin = s.fake.lock().unwrap().admin.clone().unwrap();
        assert_eq!(admin.keys.len(), 1, "{when}");
        assert_eq!(std::fs::read_to_string(&files.password).unwrap(), password);
        assert_eq!(admin.password, password.trim(), "{when}");
    }
}

/// It is not the bridge's to take over, whoever they are.
#[tokio::test]
async fn an_admin_the_bridge_does_not_know_is_said_with_what_to_do() {
    let s = Setup::new().await;
    let before = s.fake.lock().unwrap().admin.clone();
    let bridge = s.start();
    let checked = bridge.check().await.unwrap();
    assert!(!checked.ready);
    let (what, detail) = needs(checked);
    assert_eq!(what, Needed::Admin);
    for word in ["has an admin already", "fresh Kavita", "the file admin"] {
        assert!(detail.contains(word), "{detail}");
    }
    let e = bridge.rules().await.unwrap_err();
    assert_eq!((e.code, e.detail), (Code::NotReady, detail));
    assert_eq!(s.fake.lock().unwrap().admin, before);
    assert!(!s.files().password.exists(), "no password for no one");

    // Nor is one whose password is not the bridge's.
    let other = Setup::fresh().await;
    other.start().check().await.unwrap();
    std::fs::copy(other.files().password, s.files().password).unwrap();
    let bridge = s.start();
    assert_eq!(needs(bridge.check().await.unwrap()).0, Needed::Admin);
    assert_eq!(s.fake.lock().unwrap().admin, before);

    // Their key, put where it is said, is found with the next question.
    s.admin(ADMIN_KEY);
    assert_eq!(needs(bridge.check().await.unwrap()).0, Needed::Library);
}

#[tokio::test]
async fn an_admin_key_kavita_no_longer_takes_is_said() {
    let s = Setup::new().await;
    s.admin("WRONG-SECRET-KEY");
    let (what, detail) = needs(s.start().check().await.unwrap());
    assert_eq!(what, Needed::Admin);
    assert!(detail.contains("does not take"), "{detail}");
    assert!(!detail.contains("SECRET"), "{detail}");
}

/// Whoever may look into the state may read the password that is to go
/// there: so none is made, and no admin who would have it.
#[tokio::test]
async fn no_admin_is_made_whose_password_others_could_read() {
    use std::os::unix::fs::PermissionsExt;
    let s = Setup::fresh().await;
    let open = std::fs::Permissions::from_mode(0o750);
    std::fs::set_permissions(s.state(), open).unwrap();
    let bridge = s.start();
    let e = bridge.check().await.unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert!(s.fake.lock().unwrap().admin.is_none());
    assert!(!s.files().password.exists());
}

/// Nor one whose key could not be kept: Kavita is asked for them again, and
/// has them.
#[tokio::test]
async fn an_admin_whose_key_was_not_kept_is_found_again() {
    let s = Setup::fresh().await;
    s.fake.lock().unwrap().no_key = true;
    let checked = s.start().check().await.unwrap();
    assert_eq!(needs(checked).0, Needed::Server);
    assert!(!s.files().admin.exists());
    s.fake.lock().unwrap().no_key = false;
    assert_eq!(needs(s.start().check().await.unwrap()).0, Needed::Library);
    assert!(config::read_admin(&s.files().admin).unwrap().is_some());
}

/// The bridge looks for its admin when it starts, and waits for a Kavita that
/// is not there yet.
#[tokio::test]
async fn the_admin_is_made_when_kavita_comes_up() {
    let s = Setup::fresh().await;
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = free.local_addr().unwrap();
    drop(free);
    let mut gone = Setup::fresh().await;
    gone.at = format!("http://{at}");
    let bridge = gone.start();
    let checked = bridge.check().await.unwrap();
    assert_eq!((checked.ready, checked.server), (false, None));
    assert_eq!(checked.needs.unwrap().what, Needed::Server);

    let finding = tokio::spawn(bridge.finding_admin());
    let listener = tokio::net::TcpListener::bind(at).await.unwrap();
    tokio::spawn(crate::kavita::answers(listener, s.fake.clone()));
    finding.await.unwrap();
    assert!(s.fake.lock().unwrap().admin.is_some());
    assert!(gone.files().admin.exists());
}

#[tokio::test]
async fn kavita_is_told_once_to_send_no_statistics() {
    let s = Setup::fresh().await;
    let on = |on| s.fake.lock().unwrap().statistics = on;
    let is_on = || s.fake.lock().unwrap().statistics;
    on(Some(true));
    s.start().finding_admin().await;
    assert_eq!(is_on(), Some(false));
    assert!(s.files().statistics.exists());
    // An owner who wants them has them, whatever starts again.
    on(Some(true));
    s.seen();
    s.start().finding_admin().await;
    assert_eq!(is_on(), Some(true));
    assert_eq!(asked(&s.seen(), "/api/Settings"), 0);

    // Off already: nothing is set, since Kavita tells its makers each time.
    let s = Setup::fresh().await;
    s.fake.lock().unwrap().statistics = Some(false);
    s.start().finding_admin().await;
    assert_eq!(asked(&s.seen(), "GET /api/Settings"), 1);
    assert_eq!(asked(&s.seen(), "POST /api/Settings"), 0);
    assert!(s.files().statistics.exists());
}

/// A Kavita put up in place of another is asked for itself.
#[tokio::test]
async fn a_kavita_that_takes_anothers_place_is_told_too() {
    let s = Setup::fresh().await;
    s.fake.lock().unwrap().statistics = Some(true);
    s.start().finding_admin().await;
    {
        let mut fake = s.fake.lock().unwrap();
        fake.admin = None;
        fake.statistics = Some(true);
    }
    std::fs::remove_file(s.files().admin).unwrap();
    s.start().finding_admin().await;
    assert_eq!(s.fake.lock().unwrap().statistics, Some(false));
}

/// One that was someone's before the bridge came is set as they set it.
#[tokio::test]
async fn a_kavita_with_an_admin_of_its_own_keeps_its_settings() {
    let s = Setup::new().await;
    s.fake.lock().unwrap().statistics = Some(true);
    s.admin(ADMIN_KEY);
    s.start().finding_admin().await;
    assert_eq!(s.fake.lock().unwrap().statistics, Some(true));
    assert!(!s.files().statistics.exists());
}

/// It is tried again at the next start, until Kavita has kept it.
#[tokio::test]
async fn statistics_that_stay_on_are_not_taken_for_off() {
    for says_nothing in [false, true] {
        let s = Setup::fresh().await;
        {
            let mut fake = s.fake.lock().unwrap();
            fake.statistics = (!says_nothing).then_some(true);
            fake.drop_settings = true;
        }
        s.start().finding_admin().await;
        assert!(!s.files().statistics.exists());
        {
            let mut fake = s.fake.lock().unwrap();
            fake.statistics = Some(true);
            fake.drop_settings = false;
        }
        s.start().finding_admin().await;
        assert_eq!(s.fake.lock().unwrap().statistics, Some(false));
        assert!(s.files().statistics.exists());
    }
}
