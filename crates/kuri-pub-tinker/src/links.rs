//! Which person's assistant is which account's: asked for by the person,
//! agreed to by the account, and kept here.
//!
//! A question waits here and not with the device that asked it. Whoever
//! answers it on the same phone leaves the page to do so, and the page's
//! connection ends; a host takes a question back when its connection does.
//!
//! What is kept is one file in the bridge's `state`, which nothing else
//! writes.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kuri_pub::tinker::Linking;
use kuri_pub::{Code, Fault};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::host::{Answer, Host, PATIENCE, Question, Whose, is_number};

/// The file in `state`.
const FILE: &str = "links.json";

/// The longest a question waits, whatever the host says of it.
const LONGEST: Duration = Duration::from_secs(60 * 60);

/// Where links are asked for, as the configuration says it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asking {
    /// What the host knows this app as.
    pub app: String,
    /// The directory of the host's sockets: `link.sock`, and one for each
    /// account that is linked, named by its number.
    pub at: PathBuf,
    /// What the app in which a person answers is called, to tell them.
    pub answered_in: String,
    /// The site of that app, `https://` and its name with nothing after:
    /// the one a page may send a person to. Without it a page only says what
    /// the app is called.
    pub answered_at: Option<String>,
    /// The name the assistant is paired under at the gateway, as each
    /// person's agent ([`Host::agent`]).
    pub agent: Option<String>,
}

impl Asking {
    /// Whether a page may offer to open `at`. The host says where a question
    /// can be answered, and it runs beside a model that reads anything: a
    /// person who presses the button takes what opens for their account's.
    fn is_answered_at(&self, at: &str) -> bool {
        let rest = (self.answered_at.as_deref()).and_then(|site| at.strip_prefix(site));
        // After the site's name, and not a longer name that begins with it.
        rest.is_some_and(|rest| rest.starts_with('/'))
            && at.len() <= 2048
            && at.bytes().all(|b| b.is_ascii_graphic())
    }
}

/// Whether `site` is a site and nothing more: what is under it begins with it
/// and a slash.
pub(crate) fn is_site(site: &str) -> bool {
    let name = site.strip_prefix("https://").unwrap_or_default();
    let part = |b: u8| b.is_ascii_alphanumeric() || b"-.:[]".contains(&b);
    !name.is_empty() && name.bytes().all(part)
}

/// What is kept across restarts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    /// By person, the number of the account whose assistant is theirs.
    accounts: BTreeMap<String, String>,
    /// By person, the newest change that took this app from them.
    forgotten: BTreeMap<String, u64>,
}

/// A question that was asked, and how it stands.
#[derive(Debug)]
struct Asked {
    number: u64,
    stands: Linking,
    /// Dropped with the question, which takes it back at the host.
    _held: oneshot::Sender<()>,
}

#[derive(Debug, Default)]
struct Book {
    kept: Kept,
    asked: BTreeMap<String, Asked>,
    /// The number of the newest question.
    newest: u64,
}

/// The links of a home's people.
#[derive(Debug)]
pub struct Links {
    asking: Asking,
    file: PathBuf,
    /// Held while a question is put and while someone is forgotten: so one
    /// person is asked once, and a question that was on its way does not
    /// outlast who asked it.
    turn: tokio::sync::Mutex<()>,
    book: Mutex<Book>,
}

impl Links {
    /// Those kept in the directory `state`, or none yet.
    pub fn open(asking: Asking, state: &Path) -> Result<Links, String> {
        let file = state.join(FILE);
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
        let kept: Kept = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| at(&e))?,
            Err(e) if e.kind() == ErrorKind::NotFound => Kept::default(),
            Err(e) => return Err(at(&e)),
        };
        let mut ids: Vec<&String> = kept.accounts.values().collect();
        ids.sort();
        ids.dedup();
        if ids.len() != kept.accounts.len() || !ids.iter().all(|id| is_number(id)) {
            return Err(at(&"it does not name one account for each person"));
        }
        let book = Book {
            kept,
            ..Book::default()
        };
        Ok(Links {
            asking,
            file,
            turn: tokio::sync::Mutex::default(),
            book: Mutex::new(book),
        })
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asks(&self) -> PathBuf {
        self.asking.at.join("link.sock")
    }

    /// Where `person`'s assistant is, if they have linked one.
    pub fn host(&self, person: &str) -> Option<Host> {
        let id = self.book().kept.accounts.get(person)?.clone();
        Some(Host {
            at: self.asking.at.join(format!("{id}.sock")),
            app: self.asking.app.clone(),
            whose: Whose::Linked {
                id,
                person: person.to_owned(),
                asks: self.asks(),
            },
            agent: self.asking.agent.clone(),
        })
    }

    /// How `person`'s last question stands.
    pub fn stands(&self, person: &str) -> Linking {
        let book = self.book();
        let asked = book.asked.get(person);
        asked.map_or(Linking::None, |asked| asked.stands.clone())
    }

    /// Asks for `person`'s assistant, unless that question waits already.
    pub async fn ask(self: &Arc<Self>, person: &str) -> Result<Linking, Fault> {
        let _turn = self.turn.lock().await;
        let stands = self.stands(person);
        if matches!(stands, Linking::Asked { .. }) {
            return Ok(stands);
        }
        let (question, answer) = Question::ask(&self.asks(), &self.asking.app, person).await?;
        let (held, taken_back) = oneshot::channel();
        let number = {
            let mut book = self.book();
            book.newest += 1;
            let asked = Asked {
                number: book.newest,
                stands: Linking::None,
                _held: held,
            };
            book.asked.insert(person.to_owned(), asked);
            book.newest
        };
        let stands = self.settle(person, number, answer);
        if let Linking::Asked { until, .. } = stands {
            let (links, person) = (self.clone(), person.to_owned());
            tokio::spawn(async move {
                tokio::select! {
                    _ = taken_back => {}
                    () = links.wait(&person, number, question, until) => {}
                }
            });
        }
        Ok(stands)
    }

    /// Waits until the question is over.
    async fn wait(&self, person: &str, number: u64, mut question: Question, mut until: u64) {
        loop {
            // The host says when it lapses. This is for one that does not.
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            let now = now.unwrap_or_default().as_millis() as u64;
            let left = Duration::from_millis(until.saturating_sub(now)).min(LONGEST);
            let answer = match tokio::time::timeout(left + PATIENCE, question.next()).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(fault)) => Answer::Ended {
                    how: "failed",
                    why: fault.detail,
                },
                Err(_) => Answer::Ended {
                    how: "expired",
                    why: "nobody answered in time".into(),
                },
            };
            match self.settle(person, number, answer) {
                Linking::Asked { until: later, .. } => until = later,
                _ => return,
            }
        }
    }

    /// Takes down what became of question `number`, unless it was taken back
    /// or another came after it, and says how `person`'s stands.
    fn settle(&self, person: &str, number: u64, answer: Answer) -> Linking {
        let mut book = self.book();
        if book.asked.get(person).is_none_or(|a| a.number != number) {
            return Linking::None;
        }
        let stands = match answer {
            Answer::Asked { until, open } => Linking::Asked {
                until,
                open: open.filter(|at| self.asking.is_answered_at(at)),
                place: self.asking.answered_in.clone(),
            },
            Answer::Ended { how, why } => Linking::Ended {
                how: how.into(),
                why,
            },
            Answer::Linked { id, account } => {
                let mut kept = book.kept.clone();
                // The account said whose it is now, and it is one person's.
                kept.accounts.retain(|_, other| *other != id);
                kept.accounts.insert(person.to_owned(), id);
                match self.keep(&mut book, kept) {
                    Ok(()) => Linking::Linked { account },
                    Err(fault) => Linking::Ended {
                        how: "failed".into(),
                        why: fault.detail,
                    },
                }
            }
        };
        if let Some(asked) = book.asked.get_mut(person) {
            asked.stands = stands.clone();
        }
        stands
    }

    /// Takes `person`'s question back, if it waits still, and says how it
    /// stands then.
    pub fn take_back(&self, person: &str) -> Linking {
        let mut book = self.book();
        match book.asked.get(person).map(|asked| &asked.stands) {
            Some(Linking::Asked { .. }) => {
                book.asked.remove(person);
                Linking::None
            }
            Some(stands) => stands.clone(),
            None => Linking::None,
        }
    }

    /// Drops what is kept of `person`, by the change `number`, unless that
    /// change or a later one was answered before.
    pub async fn forget(&self, person: &str, number: u64) -> Result<(), Fault> {
        let _turn = self.turn.lock().await;
        let mut book = self.book();
        let before = book.kept.forgotten.get(person);
        if before.is_some_and(|before| *before >= number) {
            return Ok(());
        }
        let mut kept = book.kept.clone();
        kept.accounts.remove(person);
        kept.forgotten.insert(person.to_owned(), number);
        self.keep(&mut book, kept)?;
        book.asked.remove(person);
        Ok(())
    }

    /// Puts `kept` in the file, whole or not at all, and only then in `book`.
    fn keep(&self, book: &mut Book, kept: Kept) -> Result<(), Fault> {
        let write = || {
            let next = self.file.with_extension("next");
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&next)?;
            file.write_all(&serde_json::to_vec_pretty(&kept)?)?;
            file.sync_all()?;
            std::fs::rename(&next, &self.file)?;
            let dir = self.file.parent().unwrap_or(Path::new("."));
            std::fs::File::open(dir)?.sync_all()
        };
        write().map_err(|e: std::io::Error| {
            eprintln!("{}: {e}", self.file.display());
            Fault::new(Code::Storage, "the bridge could not keep this")
        })?;
        book.kept = kept;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asking() -> Asking {
        Asking {
            app: "pub".into(),
            at: "id".into(),
            answered_in: "home".into(),
            answered_at: None,
            agent: None,
        }
    }

    #[test]
    fn a_page_opens_only_the_site_that_is_written_down() {
        let mut asking = asking();
        assert!(!asking.is_answered_at("https://home.example/q/7"));
        asking.answered_at = Some("https://home.example".into());
        assert!(asking.is_answered_at("https://home.example/q/7"));

        for site in [
            "https://home.example",
            "https://10.0.0.7:8443",
            "https://[::1]",
        ] {
            assert!(is_site(site), "{site}");
        }
        // Each would let something else pass for it, or never match.
        for site in [
            "https://",
            "http://home.example",
            "home.example",
            "https://home.example/",
            "https://home.example/a",
            "https://a@home.example",
            "https://home.example?a",
        ] {
            assert!(!is_site(site), "{site}");
        }
    }

    /// An answer can be on its way while its question is taken back. It is
    /// no answer to the one asked since.
    #[test]
    fn an_answer_is_to_the_question_it_was_given_to() {
        let dir = tempfile::tempdir().unwrap();
        let asking = asking();
        let links = Links::open(asking, dir.path()).unwrap();
        let asks = |number| {
            let asked = Asked {
                number,
                stands: Linking::None,
                _held: oneshot::channel().0,
            };
            links.book().asked.insert("ana".into(), asked);
            links.settle(
                "ana",
                number,
                Answer::Asked {
                    until: 1,
                    open: None,
                },
            )
        };
        let agreed = || Answer::Linked {
            id: "17".into(),
            account: "a".into(),
        };
        assert!(matches!(asks(1), Linking::Asked { .. }));
        assert_eq!(links.take_back("ana"), Linking::None);
        assert_eq!(links.settle("ana", 1, agreed()), Linking::None);
        assert!(matches!(asks(2), Linking::Asked { .. }));
        links.settle("ana", 1, agreed());
        assert!(matches!(links.stands("ana"), Linking::Asked { .. }));
        assert_eq!(links.host("ana"), None);
        links.settle("ana", 2, agreed());
        assert!(links.host("ana").is_some());
    }
}
