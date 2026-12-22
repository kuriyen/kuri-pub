//! The assistant's own program, as this one speaks with it: version 1 of
//! its protocol, one JSON object a line, each way, over a Unix socket.
//!
//! A connection is for one thing: `follow`, on which the host writes an
//! event a line, or `send`, on which it answers one request. The host says
//! first whose conversation it keeps, and is not spoken with further unless
//! that is the one the configuration names.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use kuri_link::Value;
use kuri_pub::tinker::{AnswerArgs, Event, FollowArgs, MAX_TEXT, Said, StopArgs, Welcome};
use kuri_pub::{Code, Fault};
use serde_json::{Map, Value as Json, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

/// The version of the protocol spoken here.
const VERSION: u64 = 1;

/// The longest line the host writes, its line break included.
const MAX_LINE: usize = 256 * 1024;

/// The most a text beside an event's main one holds, such as why a turn
/// failed: with it, every event fits its item.
const MAX_ASIDE: usize = 4 * 1024;

/// How long the host may take to answer. It answers from its own memory.
const PATIENCE: Duration = Duration::from_secs(10);

/// One person's conversation, and where its program answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    /// Its socket.
    pub at: PathBuf,
    /// What it knows this app as.
    pub app: String,
    /// Whose assistant it is.
    pub account: String,
}

/// The lines a host writes.
#[derive(Debug)]
struct Lines {
    from: BufReader<OwnedReadHalf>,
    /// The line being read, kept here so that a read given up partway loses
    /// nothing.
    line: Vec<u8>,
}

impl Lines {
    /// The next line, or `None` when the host closed.
    async fn next(&mut self) -> Result<Option<Map<String, Json>>, Fault> {
        loop {
            let got = self.from.fill_buf().await.map_err(gone)?;
            if got.is_empty() {
                return Ok(None);
            }
            let end = got.iter().position(|b| *b == b'\n');
            let used = end.map_or(got.len(), |at| at + 1);
            self.line.extend_from_slice(&got[..used]);
            self.from.consume(used);
            if self.line.len() > MAX_LINE {
                return Err(broken("a line over its limit"));
            }
            if end.is_some() {
                let line = std::mem::take(&mut self.line);
                return match serde_json::from_slice(&line) {
                    Ok(Json::Object(line)) => Ok(Some(line)),
                    _ => Err(broken("a line that is no JSON object")),
                };
            }
        }
    }
}

/// The host is not there, or no longer.
fn gone(e: std::io::Error) -> Fault {
    Fault::new(
        Code::NoConversation,
        format!("the assistant's program does not answer: {}", e.kind()),
    )
}

/// The host does not speak as it should.
fn broken(what: &str) -> Fault {
    Fault::new(
        Code::Storage,
        format!("the assistant's program wrote {what}"),
    )
}

fn text<'a>(line: &'a Map<String, Json>, key: &str) -> Option<&'a str> {
    line.get(key).and_then(Json::as_str)
}

fn number(line: &Map<String, Json>, key: &str) -> Option<u64> {
    line.get(key).and_then(Json::as_u64)
}

/// What the host refused, as this app says it.
fn refusal(line: &Map<String, Json>) -> Fault {
    let word = text(line, "error").unwrap_or("nothing it could name");
    let code = match word {
        "not_linked" | "no_soul" => Code::NotLinked,
        "no_conversation" => Code::NoConversation,
        "queue_full" | "busy" => Code::Busy,
        "empty" => Code::BadName,
        "too_long" => Code::TooLarge,
        "no_question" | "no_turn" => Code::NotFound,
        _ => Code::Storage,
    };
    let why = text(line, "why").unwrap_or(word);
    Fault::new(code, cut(why, MAX_ASIDE).0)
}

/// `text`, its end left out if it is over `most` bytes, and whether it was.
fn cut(text: &str, most: usize) -> (&str, bool) {
    (&text[..text.floor_char_boundary(most)], text.len() > most)
}

/// A line of the host's as an event. Whatever it says is passed on, in a
/// kind this does not know as well: what is new is for the reader to know.
fn event(line: Map<String, Json>) -> Option<Event> {
    let (n, at) = (number(&line, "n")?, number(&line, "at")?);
    let kind = text(&line, "kind")?.to_owned();
    let mut says = BTreeMap::new();
    let mut any_cut = false;
    for (key, value) in line {
        if ["n", "at", "kind"].contains(&key.as_str()) {
            continue;
        }
        let value = match value {
            Json::String(text) => {
                let main = ["text", "detail"].contains(&key.as_str());
                let (text, is_cut) = cut(&text, if main { MAX_TEXT } else { MAX_ASIDE });
                any_cut |= is_cut;
                Value::Text(text.to_owned())
            }
            Json::Bool(yes) => Value::Bool(yes),
            Json::Number(n) => match n.as_u64() {
                Some(n) => Value::Integer(n.into()),
                None => continue,
            },
            _ => continue,
        };
        says.insert(key, value);
    }
    if any_cut {
        says.insert("cut".into(), Value::Bool(true));
    }
    Some(Event { n, at, kind, says })
}

/// Waits for `what` no longer than the host may take.
async fn soon<T>(what: impl Future<Output = Result<T, Fault>>) -> Result<T, Fault> {
    tokio::time::timeout(PATIENCE, what)
        .await
        .map_err(|_| broken("nothing for too long"))?
}

async fn write(to: &mut OwnedWriteHalf, line: Json) -> Result<(), Fault> {
    let line = format!("{line}\n");
    to.write_all(line.as_bytes()).await.map_err(gone)
}

/// The events of a conversation, as they happen.
#[derive(Debug)]
pub struct Events {
    lines: Lines,
    /// Held open: a host may take the other half's end for the program's.
    _to: OwnedWriteHalf,
}

impl Events {
    /// The next event, or `None` when the host closed. Giving up on it
    /// partway loses nothing.
    pub async fn next(&mut self) -> Result<Option<Event>, Fault> {
        match self.lines.next().await? {
            Some(line) => event(line)
                .map(Some)
                .ok_or_else(|| broken("an event without a number, a time or a kind")),
            None => Ok(None),
        }
    }
}

impl Host {
    /// Connects, says what for, and reads whose conversation answers.
    async fn open(&self, first: Json) -> Result<(Lines, OwnedWriteHalf, Welcome), Fault> {
        let stream = UnixStream::connect(&self.at).await.map_err(gone)?;
        let (from, mut to) = stream.into_split();
        let mut lines = Lines {
            from: BufReader::new(from),
            line: Vec::new(),
        };
        write(&mut to, first).await?;
        let line = lines.next().await?;
        let line = line.ok_or_else(|| broken("nothing, and closed"))?;
        if text(&line, "result") != Some("welcome") {
            return Err(refusal(&line));
        }
        if number(&line, "v") != Some(VERSION) {
            return Err(broken("a version this does not speak"));
        }
        let (app, account) = (text(&line, "app"), text(&line, "account"));
        if (app, account) != (Some(&self.app), Some(&self.account)) {
            // For whoever runs this, and not for the person who asked.
            eprintln!(
                "{}: it keeps {account:?}'s conversation in {app:?}, not {:?}'s in {:?}",
                self.at.display(),
                self.account,
                self.app
            );
            let why = "the assistant that answers here is not this person's";
            return Err(Fault::new(Code::NotLinked, why));
        }
        let welcome = (|| {
            Some(Welcome {
                log: text(&line, "log")?.to_owned(),
                last: number(&line, "last")?,
                missed: number(&line, "missed").unwrap_or(0),
            })
        })();
        let welcome = welcome.ok_or_else(|| broken("a welcome that names no log"))?;
        Ok((lines, to, welcome))
    }

    /// The conversation, after what the reader has, or from its beginning
    /// where some of what came after that is gone.
    ///
    /// The host keeps whatever is not over yet, however old it is, such as
    /// the turn that runs and a question nobody answered. It says so to one
    /// who asks for everything, and to one who asks for what came since it
    /// says only that. So a reader who missed something, and who will forget
    /// what it has, is told everything.
    pub async fn follow(&self, after: &FollowArgs) -> Result<(Welcome, Events), Fault> {
        let all = json!({"v": VERSION, "open": "follow"});
        let mut missed = 0;
        if let (Some(log), Some(since)) = (&after.log, after.since) {
            let mut first = all.clone();
            first["log"] = json!(log);
            first["since"] = json!(since);
            let (lines, to, welcome) = soon(self.open(first)).await?;
            if welcome.missed == 0 {
                return Ok((welcome, Events { lines, _to: to }));
            }
            missed = welcome.missed;
        }
        let (lines, to, mut welcome) = soon(self.open(all)).await?;
        // Whatever the host counts from the beginning: this is what tells
        // the reader to forget.
        welcome.missed = welcome.missed.max(missed);
        Ok((welcome, Events { lines, _to: to }))
    }

    /// Makes one request, and reads its answer. `log` is where the reader
    /// had the names it uses from: a host that began anew uses them for
    /// other things. It is held against the welcome on the connection the
    /// request goes over, so no host can begin anew in between.
    async fn ask(&self, log: Option<&str>, mut what: Json) -> Result<Map<String, Json>, Fault> {
        what["id"] = json!(1);
        let first = json!({"v": VERSION, "open": "send"});
        let (mut lines, mut to, welcome) = soon(self.open(first)).await?;
        if log.is_some_and(|log| log != welcome.log) {
            let why = "the assistant's program began anew since, and that is over";
            return Err(Fault::new(Code::NotFound, why));
        }
        let answer = soon(async {
            write(&mut to, what).await?;
            lines.next().await
        });
        // It was handed over, and may have been taken.
        let unsure = || {
            Fault::new(
                Code::Storage,
                "the assistant's program did not say whether it took this; \
                 the conversation shows it if it did",
            )
        };
        let line = answer.await.map_err(|_| unsure())?.ok_or_else(unsure)?;
        match text(&line, "result") {
            Some("error") => Err(refusal(&line)),
            _ => Ok(line),
        }
    }

    /// Hands the assistant the person's words.
    pub async fn say(&self, words: &str) -> Result<Said, Fault> {
        let line = self.ask(None, json!({"do": "say", "text": words})).await?;
        let message = text(&line, "message").ok_or_else(|| broken("no message's name"))?;
        Ok(Said {
            message: message.to_owned(),
            turn: text(&line, "turn").map(str::to_owned),
            ahead: number(&line, "ahead"),
        })
    }

    /// Says whether the assistant may do what it asked about.
    pub async fn answer(&self, args: &AnswerArgs) -> Result<(), Fault> {
        let answer = if args.allow { "allow" } else { "deny" };
        let ask = json!({"do": "answer", "question": args.question, "answer": answer});
        self.ask(Some(&args.log), ask).await.map(drop)
    }

    /// Stops a turn.
    pub async fn stop(&self, args: &StopArgs) -> Result<(), Fault> {
        let ask = json!({"do": "stop", "turn": args.turn});
        self.ask(Some(&args.log), ask).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kuri_pub::tinker::Item;

    fn line(json: Json) -> Map<String, Json> {
        json.as_object().unwrap().clone()
    }

    #[test]
    fn every_event_fits_its_item_and_says_what_was_cut() {
        let long = "é".repeat(MAX_LINE);
        let ended = json!({
            "n": 7, "at": 1, "kind": "ended", "turn": long, "how": "failed",
            "text": long, "why": long,
        });
        let ended = event(line(ended)).unwrap();
        assert!(ended.is_cut());
        assert_eq!(ended.text("how"), Some("failed"));
        assert_eq!(ended.text("text").unwrap().len(), MAX_TEXT);
        Item::Event(ended).encode().expect("it fits");

        let whole = json!({"n": 1, "at": 1, "kind": "remark", "text": "é"});
        assert!(!event(line(whole)).unwrap().is_cut());
        let cut_before = json!({"n": 1, "at": 1, "kind": "question", "detail": "é", "cut": true});
        assert!(event(line(cut_before)).unwrap().is_cut());
    }

    #[test]
    fn an_event_of_a_kind_no_one_here_knows_is_passed_on() {
        let new = json!({
            "n": 1, "at": 2, "kind": "notice", "why": "soon", "left": 3,
            "odd": [1], "less": -1, "none": null,
        });
        let new = event(line(new)).unwrap();
        assert_eq!(
            (new.kind.as_str(), new.text("why")),
            ("notice", Some("soon"))
        );
        let keys: Vec<&str> = new.says.keys().map(String::as_str).collect();
        assert_eq!(keys, ["left", "why"]);
        for broken in [
            json!({"at": 2, "kind": "up"}),
            json!({"n": 1, "kind": "up"}),
            json!({"n": 1, "at": 2}),
        ] {
            assert_eq!(event(line(broken)), None);
        }
    }
}
