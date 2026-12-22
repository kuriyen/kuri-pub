use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use kuri_pub::drive::{self, AddPlaceArgs, Group, RemovePlaceArgs};

use super::Places;
use crate::asker::Asker;
use crate::config::Config;
use crate::stop::{Stop, stop};

/// How many openings are clearing a folder now, the most at once, and how many
/// have in all.
static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);
static ALL: AtomicUsize = AtomicUsize::new(0);
/// Where the next opening stops before it clears.
static STOP: Mutex<Option<Stop>> = Mutex::new(None);

pub(super) struct Opening;

impl Opening {
    pub(super) fn enter() -> Opening {
        let now = NOW.fetch_add(1, Ordering::SeqCst) + 1;
        MOST.fetch_max(now, Ordering::SeqCst);
        ALL.fetch_add(1, Ordering::SeqCst);
        let stop = STOP.lock().unwrap().take();
        if let Some(stop) = stop {
            stop.here();
        }
        Opening
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        NOW.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The only test here that opens a person's own folder: what it counts is
/// counted for the whole of this program.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_open_dropped_midway_is_not_cleared_over() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("home")).unwrap();
    let r = root.path().display().to_string();
    let config = format!("state = \"{r}/state\"\nroots = [\"{r}\"]\nlibrary = []\n");
    let places = Arc::new(Places::open(Config::parse(&config).unwrap()).unwrap());
    let mine = places
        .add(AddPlaceArgs {
            root: r,
            dir: "home".into(),
            name: "Mine".into(),
            kind: None,
            each: true,
            read: None,
            write: Some(Group::Everyone.into()),
        })
        .await
        .unwrap();
    let list = |places: Arc<Places>| {
        let id = mine.place.clone();
        async move {
            let dee = Asker::known("dee", true);
            places.lease(&dee, &id, drive::LIST).await.map(drop)
        }
    };

    let (stop, mut held) = stop();
    *STOP.lock().unwrap() = Some(stop);
    // The first request reaches the clearing and is dropped there; its
    // blocking work stays, held.
    let first = tokio::spawn(list(places.clone()));
    held.reached().await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());

    // The next request asks for the folder while the first's clearing has not
    // finished. It waits for it, then takes the place the first opened, and
    // clears nothing: a clearing after it had begun to use the folder would
    // remove what it was writing.
    let next = tokio::spawn(list(places.clone()));
    // However long it is given, it is not served before the first's clearing
    // ends. The wait only gives a fault room to show; a correct drive passes
    // whatever its length.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        !next.is_finished(),
        "the next request was served before the clearing ended"
    );
    held.let_go();
    next.await.unwrap().expect("the next request is served");
    list(places).await.expect("and the one after");
    assert_eq!(MOST.load(Ordering::SeqCst), 1, "two clearings overlapped");
    assert_eq!(
        ALL.load(Ordering::SeqCst),
        1,
        "the folder was cleared again"
    );
}

/// So its folder can be a place again at once, or be mounted elsewhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_is_answered_once_the_folder_is_let_go() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("family")).unwrap();
    let r = root.path().display().to_string();
    let config = format!("state = \"{r}/state\"\nroots = [\"{r}\"]\nlibrary = []\n");
    let places = Arc::new(Places::open(Config::parse(&config).unwrap()).unwrap());
    let family = places
        .add(AddPlaceArgs {
            root: r,
            dir: "family".into(),
            name: "Family".into(),
            kind: None,
            each: false,
            read: None,
            write: Some(Group::Everyone.into()),
        })
        .await
        .unwrap();
    let dee = Asker::known("dee", true);
    let lease = places.lease(&dee, &family.place, drive::GET).await.unwrap();
    // What a file under way holds.
    let ((), open) = lease.start(|_| Ok(())).await.unwrap();
    let removal = tokio::spawn({
        let places = places.clone();
        let args = RemovePlaceArgs {
            place: family.place,
            tag: family.tag,
        };
        async move { places.remove(args).await }
    });
    // However long it is given: the wait only gives a fault room to show.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let early = removal.is_finished();
    drop(open);
    removal.await.unwrap().unwrap();
    assert!(!early, "answered while a file was under way");
}
