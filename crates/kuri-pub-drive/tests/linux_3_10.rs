//! The drive on a kernel as old as Linux 3.10, which storage machines still
//! run. The system calls that came after it are refused here as that kernel
//! would, `ENOSYS`: `renameat2`, `statx` and the rest. All the drive does must
//! still be done.

#![cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]

use std::sync::Arc;

use kuri_link::{AppError, Caller, Duplex, NodeKey, Origin, Service, Value};
use kuri_pub::drive::{
    self, Entry, EntryPage, GetArgs, ListArgs, MoveArgs, PathArgs, Place, PutArgs, PutResult,
    RemoveArgs, Removed, RestoreArgs, TrashArgs, TrashPage,
};
use kuri_pub_drive::config::Config;
use kuri_pub_drive::service::Drive;
use rustix::fs::{AtFlags, CWD, RenameFlags, StatxFlags};
use rustix::io::Errno;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The first call of this architecture's table that Linux 3.10 has not:
/// `sched_setattr`, of 3.14. Calls are only ever added at the end.
const NEWER: u32 = if cfg!(target_arch = "x86_64") {
    314
} else {
    274
};

/// Refuses every newer call to this thread, and to those it starts, from now
/// on. All but two, which a C library on a kernel that has them counts on from
/// its start: refused only later, `rseq` ends the program, and `getrandom` is
/// taken to be there, since it is found so without a call. Where the kernel
/// never had it, `/dev/urandom` is read.
fn as_linux_3_10() {
    // The number of the call is the first word of what a filter is given:
    // one from `NEWER` on is ENOSYS, any other goes through.
    let let_through = |call: libc::c_long| u32::try_from(call).unwrap();
    let word = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    let is = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    let at_least = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
    let answer = (libc::BPF_RET | libc::BPF_K) as u16;
    let line = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
    let mut filter = [
        line(word, 0, 0, 0),
        line(is, 3, 0, let_through(libc::SYS_rseq)),
        line(is, 2, 0, let_through(libc::SYS_getrandom)),
        line(at_least, 0, 1, NEWER),
        line(answer, 0, 0, libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32),
        line(answer, 0, 0, libc::SECCOMP_RET_ALLOW),
    ];
    let program = libc::sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    // SAFETY: `prctl` reads `program` and the filter it points to, both of
    // which live past the call, and keeps a copy.
    let set = unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
            && libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER,
                &raw const program,
            ) == 0
    };
    assert!(set, "{}", std::io::Error::last_os_error());

    let here = std::env::temp_dir();
    assert_eq!(
        rustix::fs::statx(CWD, &here, AtFlags::empty(), StatxFlags::ALL).err(),
        Some(Errno::NOSYS)
    );
    let none = here.join("no such file");
    assert_eq!(
        rustix::fs::renameat_with(CWD, &none, CWD, &none, RenameFlags::NOREPLACE),
        Err(Errno::NOSYS)
    );
}

fn ana() -> Caller {
    let said = |k: &str, v| (Value::Text(k.into()), v);
    Caller {
        origin: Origin::Peer(NodeKey::generate().public()),
        claims: Value::Map(vec![
            said("person", Value::Text("ana".into())),
            said("role", Value::Text("app".into())),
            said("household", Value::Bool(true)),
        ]),
    }
}

async fn call<T: serde::de::DeserializeOwned>(
    drive: &Arc<Drive>,
    method: &str,
    args: impl serde::Serialize,
) -> Result<T, String> {
    let args = kuri_link::to_value(&args).unwrap();
    match drive.clone().call(ana(), method.into(), args).await {
        Ok(value) => Ok(kuri_link::from_value(value).unwrap()),
        Err(AppError::Failed(detail)) => Err(detail),
        Err(e) => panic!("{method}: {e}"),
    }
}

async fn open(
    drive: &Arc<Drive>,
    method: &str,
    args: impl serde::Serialize,
    send: &[u8],
) -> Result<Vec<u8>, String> {
    let args = kuri_link::to_value(&args).unwrap();
    let run = match drive.clone().accept_open(ana(), method.into(), args).await {
        Ok(run) => run,
        Err(AppError::Failed(detail)) => return Err(detail),
        Err(e) => panic!("{method}: {e}"),
    };
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (recv, sender) = tokio::io::split(ours);
    let (mut from, mut to) = tokio::io::split(theirs);
    let server = tokio::spawn(run(Duplex {
        send: Box::new(sender),
        recv: Box::new(recv),
    }));
    to.write_all(send).await.unwrap();
    to.shutdown().await.unwrap();
    let mut got = Vec::new();
    from.read_to_end(&mut got).await.unwrap();
    server.await.unwrap();
    Ok(got)
}

async fn put(
    drive: &Arc<Drive>,
    place: &str,
    path: &str,
    bytes: &[u8],
    replace: Option<String>,
) -> Result<Entry, String> {
    let args = PutArgs {
        place: place.into(),
        path: path.into(),
        size: bytes.len() as u64,
        replace,
    };
    let got = open(drive, drive::PUT, args, bytes).await?;
    let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
    result.into_result().map_err(|fault| fault.to_string())
}

#[test]
fn all_the_drive_does_is_done_with_the_calls_of_linux_3_10() {
    // The runtime's threads are this one's, so they are held to it too.
    std::thread::spawn(|| {
        as_linux_3_10();
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(everything());
    })
    .join()
    .unwrap();
}

async fn everything() {
    let root = tempfile::tempdir().unwrap();
    for dir in ["home", "family", "books", "state"] {
        std::fs::create_dir(root.path().join(dir)).unwrap();
    }
    let r = root.path().display();
    let config = Config::parse(&format!(
        "state = \"{r}/state\"\nlibrary = [\"{r}/books\"]\n\
         [[place]]\nname = \"Mine\"\npath = \"{r}/home/{{person}}\"\nwrite = \"self\"\n\
         [[place]]\nname = \"Family\"\npath = \"{r}/family\"\nwrite = \"everyone\"\n"
    ))
    .unwrap();
    let drive = &Arc::new(Drive::new(config).unwrap());
    let places: Vec<Place> = call(drive, drive::PLACES, ()).await.unwrap();
    assert_eq!(places.len(), 2);

    for place in ["Mine", "Family"] {
        let at = |path: &str| PathArgs {
            place: place.into(),
            path: path.into(),
        };
        let folder: Entry = call(drive, drive::MKDIR, at("d")).await.unwrap();
        let one = put(drive, place, "d/a", b"one", None).await.unwrap();
        // Nothing is replaced unseen, and what is seen is.
        let e = put(drive, place, "d/a", b"two", None).await.unwrap_err();
        assert!(e.starts_with("conflict"), "{e}");
        let e = put(drive, place, "d/a", b"2", Some("old".into())).await;
        assert!(e.unwrap_err().starts_with("conflict"));
        let two = put(drive, place, "d/a", b"the second", Some(one.tag)).await;
        let get = GetArgs {
            place: place.into(),
            path: "d/a".into(),
            offset: Some(4),
            tag: Some(two.unwrap().tag),
        };
        assert_eq!(open(drive, drive::GET, get, b"").await.unwrap(), b"second");

        // A file and a folder moved, and neither to a name that is taken.
        let mv = |from: &str, to: &str, tag: &str| MoveArgs {
            place: place.into(),
            from: from.into(),
            to: to.into(),
            tag: tag.into(),
        };
        put(drive, place, "b", b"b", None).await.unwrap();
        let a: Entry = call(drive, drive::STAT, at("d/a")).await.unwrap();
        for to in ["b", "d"] {
            let e = call::<Entry>(drive, drive::MOVE, mv("d/a", to, &a.tag)).await;
            assert!(e.unwrap_err().starts_with("conflict"), "{to}");
        }
        let a: Entry = call(drive, drive::MOVE, mv("d/a", "a", &a.tag))
            .await
            .unwrap();
        let d: Entry = call(drive, drive::STAT, at("d")).await.unwrap();
        assert_ne!(d.tag, folder.tag);
        for to in ["a", "d/d"] {
            let e = call::<Entry>(drive, drive::MOVE, mv("d", to, &d.tag)).await;
            assert!(e.is_err(), "{to}");
        }
        call::<Entry>(drive, drive::MOVE, mv("d", "e", &d.tag))
            .await
            .unwrap();

        let gone: Removed = call(
            drive,
            drive::REMOVE,
            RemoveArgs {
                place: place.into(),
                path: "a".into(),
                tag: a.tag,
            },
        )
        .await
        .unwrap();
        let list = || ListArgs {
            place: place.into(),
            dir: String::new(),
            after: None,
            limit: None,
        };
        let names =
            |page: EntryPage| -> Vec<String> { page.items.into_iter().map(|e| e.name).collect() };
        let page: EntryPage = call(drive, drive::LIST, list()).await.unwrap();
        assert_eq!(names(page), ["b", "e"]);
        let trash: TrashPage = call(
            drive,
            drive::TRASH,
            TrashArgs {
                place: place.into(),
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
        // It, and the file replaced.
        assert_eq!(trash.items.len(), 2);
        assert_eq!(trash.items[0].trashed, gone.trashed);
        let restore = RestoreArgs {
            place: place.into(),
            trashed: gone.trashed,
        };
        call::<Entry>(drive, drive::RESTORE, restore).await.unwrap();
        let page: EntryPage = call(drive, drive::LIST, list()).await.unwrap();
        assert_eq!(names(page), ["a", "b", "e"]);
    }
}
