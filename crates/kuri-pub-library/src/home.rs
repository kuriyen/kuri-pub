//! What the home's owners decide of the library, and what its setup asks of
//! it (docs/library.md, "The contract"): who reads what, the age ratings,
//! the libraries and their folders, and whether it is all there.
//!
//! None of it is asked as a person. The bridge does it as the admin of
//! Kavita it knows, and makes itself one first if Kavita has none.

use std::time::Duration;

use kuri_link::{AppError, Caller};
use kuri_pub::access::{self, Method, MethodKind};
use kuri_pub::library::{
    AgeRating, Checked, LibraryRule, Need, Needed, Paging, RateArgs, Readers, Rules, SeriesPage,
    SetRulesArgs,
};
use kuri_pub::{Code, Fault};

use crate::admin::{NoAdmin, REFUSED, UNKNOWN};
use crate::kavita::{self, Session, Shelf};
use crate::service::{Bridge, Statement, failed, storage};

/// How long [`Bridge::check`] waits for Kavita: whoever asks waits as well.
const PATIENCE: Duration = Duration::from_secs(10);

/// What a reader is told of a library that is not set up.
const NOT_READY: &str = "the library is not set up yet: an owner does that on the setup page";

impl Bridge {
    /// Refuses `method` to whoever may not call it, and a reader's to
    /// everyone until the library is set up. One the table does not have is no
    /// one's.
    pub(crate) fn admits(&self, caller: &Caller, method: &str) -> Result<(), AppError> {
        let Some(method) = Method::of(access::LIBRARY, method) else {
            return Err(AppError::NoSuchMethod(method.to_owned()));
        };
        let refused = |why: &str| Err(failed(Fault::new(Code::ReadOnly, why)));
        match method.kind {
            MethodKind::Read | MethodKind::Member if !self.ready() => {
                Err(failed(Fault::new(Code::NotReady, NOT_READY)))
            }
            MethodKind::Read | MethodKind::Member => Ok(()),
            MethodKind::Owner if !access::decides(&caller.claims) => {
                refused("this is an owner's to say, in the app or on the setup page")
            }
            MethodKind::Owner => Ok(()),
            MethodKind::Service | MethodKind::Agent => {
                let service = caller.service();
                if service.is_some_and(|service| method.serves(service.as_str())) {
                    return Ok(());
                }
                refused("a service of the home asks this, and no one else")
            }
        }
    }

    /// Whether anyone can read: someone does already, or anyone who asks can
    /// be made a reader of something.
    fn ready(&self) -> bool {
        self.people.anyone().is_some()
            || (self.people.admin.known().is_some() && self.people.rules.now().give_any())
    }

    /// Whether the library answers and is set up. An admin Kavita has none of
    /// is made first.
    pub async fn check(&self) -> Result<Checked, Fault> {
        let asked = tokio::time::timeout(PATIENCE, self.server()).await;
        let silent = |e: &str| (None, Some(need(Needed::Server, e)));
        let (server, needs) = match asked {
            Err(_) => silent("the library's server does not answer; it may be starting"),
            Ok(Err(NoAdmin::Kavita(e))) => silent(&e.to_string()),
            Ok(Err(no @ NoAdmin::State(_))) => return Err(no.into()),
            Ok(Err(NoAdmin::Unknown)) => (None, Some(need(Needed::Admin, UNKNOWN))),
            Ok(Err(NoAdmin::Refused)) => (None, Some(need(Needed::Admin, REFUSED))),
            Ok(Ok(version)) => (Some(version), None),
        };
        let without = || {
            let gives = self.people.rules.now().give_any();
            (!gives).then(|| {
                let first = "no library is given to anyone yet: pick a folder of the books share \
                             for one, or say who reads those there are";
                need(Needed::Library, first)
            })
        };
        Ok(Checked {
            ready: self.ready(),
            server,
            needs: needs.or_else(without),
        })
    }

    /// Kavita's version, as its admin is told it.
    async fn server(&self) -> Result<String, NoAdmin> {
        let admin = self.people.admin.session().await?;
        Ok(self.kavita.version(&admin).await?)
    }

    /// Who reads each library, and what a minor is kept from.
    pub async fn rules(&self) -> Result<Rules, Fault> {
        let admin = self.people.admin.session().await?;
        let shelves = self.kavita.shelves(&admin).await.map_err(as_admin)?;
        Ok(self.rules_of(&shelves, self.age_ratings(&admin).await?))
    }

    /// The rules as an owner is shown them, of the libraries and the ratings
    /// there are.
    fn rules_of(&self, shelves: &[Shelf], ratings: Vec<AgeRating>) -> Rules {
        let rules = self.people.rules.now();
        let there = |name: &str| shelves.iter().any(|shelf| shelf.name == name);
        let mut libraries: Vec<LibraryRule> = shelves
            .iter()
            .map(|shelf| LibraryRule {
                id: Some(shelf.id),
                name: shelf.name.clone(),
                readers: (rules.libraries.get(&shelf.name).copied()).unwrap_or(Readers::Nobody),
            })
            .collect();
        // One that is gone matters while someone is to read it.
        let gone = (rules.libraries.iter())
            .filter(|(name, readers)| **readers != Readers::Nobody && !there(name))
            .map(|(name, readers)| LibraryRule {
                id: None,
                name: name.clone(),
                readers: *readers,
            });
        libraries.extend(gone);
        libraries.sort_by(|a, b| a.name.cmp(&b.name));
        Rules {
            libraries,
            minor_age_rating: rules.minor_age_rating,
            minor_unrated: rules.minor_unrated,
            ratings,
        }
    }

    /// The age ratings a series can be given.
    async fn age_ratings(&self, admin: &Session) -> Result<Vec<AgeRating>, Fault> {
        let ratings = self.kavita.ratings(admin).await.map_err(as_admin)?;
        let ratings = ratings.into_iter().map(|r| AgeRating {
            rating: r.value,
            title: r.title,
        });
        Ok(ratings.collect())
    }

    /// Changes what `args` say of the rules, and nothing else of them.
    pub async fn set_rules(&self, args: SetRulesArgs) -> Result<Rules, Fault> {
        let _deciding = self.deciding.lock().await;
        let admin = self.people.admin.session().await?;
        let shelves = self.kavita.shelves(&admin).await.map_err(as_admin)?;
        let now = self.rules_of(&shelves, self.age_ratings(&admin).await?);
        for (n, asked) in args.libraries.iter().enumerate() {
            let name = &asked.name;
            if args.libraries[..n]
                .iter()
                .any(|before| before.name == *name)
            {
                return Err(Fault::new(
                    Code::BadName,
                    format!("{name:?} is named twice"),
                ));
            }
            if !now.libraries.iter().any(|known| known.name == *name) {
                return Err(no_library(name));
            }
        }
        if let Some(rating) = args.minor_age_rating {
            is_rating(&now.ratings, rating)?;
        }
        self.decide(|rules| {
            for asked in args.libraries {
                rules.libraries.insert(asked.name, asked.readers);
            }
            if let Some(rating) = args.minor_age_rating {
                rules.minor_age_rating = rating;
            }
            if let Some(shown) = args.minor_unrated {
                rules.minor_unrated = shown;
            }
        })?;
        // Kavita is not asked again: whatever it said, they are changed.
        Ok(self.rules_of(&shelves, now.ratings))
    }

    /// Changes the rules, and lets every request under way know of it.
    fn decide(&self, change: impl FnOnce(&mut crate::rules::Rules)) -> Result<(), Fault> {
        let changed = self.people.rules.change(change).map_err(|e| {
            eprintln!("kuri-pub-library: {e}");
            storage("the library cannot write in its state")
        })?;
        if changed {
            self.people.rules_changed();
        }
        Ok(())
    }

    /// One page of the series no one has rated, whoever may read them.
    pub async fn unrated(&self, args: Paging) -> Result<SeriesPage, Fault> {
        let admin = self.people.admin.session().await?;
        let of = vec![Statement::unrated()];
        self.series_page(&admin, "Series/all-v2", of, args.page, args.per_page)
            .await
            .map_err(|e| match e.code {
                // Whose key it is, the page does not know.
                Code::NoPerson => NoAdmin::Refused.into(),
                _ => e,
            })
    }

    /// Gives a series an age rating.
    pub async fn rate(&self, args: RateArgs) -> Result<(), Fault> {
        let _deciding = self.deciding.lock().await;
        let admin = self.people.admin.session().await?;
        is_rating(&self.age_ratings(&admin).await?, args.rating)?;
        self.kavita
            .rate(&admin, args.series, args.rating)
            .await
            .map_err(|e| match e {
                kavita::Error::NotFound => Fault::new(Code::NotFound, "no such series here"),
                e => as_admin(e),
            })
    }

    /// Finds the admin to act as, and makes them if Kavita has none, however
    /// long Kavita takes to answer; logs which it was.
    pub fn finding_admin(&self) -> impl Future<Output = ()> + Send + 'static {
        let admin = self.people.admin.clone();
        async move {
            let mut wait = Duration::from_secs(1);
            loop {
                match admin.session().await {
                    Ok(_) => return,
                    Err(NoAdmin::Kavita(e)) => {
                        eprintln!("kuri-pub-library: looking for Kavita's admin: {e}");
                    }
                    Err(NoAdmin::State(e)) => {
                        return eprintln!("kuri-pub-library: Kavita's admin: {e}");
                    }
                    Err(NoAdmin::Unknown | NoAdmin::Refused) => {
                        return eprintln!("kuri-pub-library: {UNKNOWN}");
                    }
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(60));
            }
        }
    }

    /// Kavita's version, asked as whoever the bridge knows, if anyone; logged
    /// if it is not the one the bridge is tested with.
    pub async fn check_version(&self) -> Result<Option<String>, Fault> {
        let Some(anyone) = self.people.admin.known().or(self.people.anyone()) else {
            return Ok(None);
        };
        let version = self.kavita.version(&anyone).await.map_err(as_admin)?;
        if version != kavita::TESTED_VERSION {
            eprintln!(
                "kuri-pub-library: Kavita is {version}; the bridge is tested with {}",
                kavita::TESTED_VERSION
            );
        }
        Ok(Some(version))
    }

    /// The libraries someone is to read and Kavita does not have, asked as its
    /// admin; none if the bridge knows no admin.
    pub async fn missing(&self) -> Result<Vec<String>, Fault> {
        if self.people.admin.known().is_none() {
            return Ok(Vec::new());
        }
        let all = self.rules().await?.libraries;
        Ok(all
            .into_iter()
            .filter(|library| library.id.is_none())
            .map(|library| library.name)
            .collect())
    }
}

fn need(what: Needed, detail: &str) -> Need {
    Need {
        what,
        detail: detail.to_owned(),
    }
}

/// What went wrong when Kavita was asked as its admin, as the caller is told
/// it.
fn as_admin(e: kavita::Error) -> Fault {
    NoAdmin::from(e).into()
}

fn no_library(name: &str) -> Fault {
    Fault::new(
        Code::NotFound,
        format!("there is no library named {name:?}"),
    )
}

/// Refuses a number that is no age rating a series can be given.
fn is_rating(ratings: &[AgeRating], rating: i32) -> Result<(), Fault> {
    if ratings.iter().any(|r| r.rating == rating) {
        return Ok(());
    }
    Err(Fault::new(
        Code::BadRange,
        format!("{rating} is no age rating"),
    ))
}
