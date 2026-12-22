//! One app's samples, and how each is made from a value of the contract's
//! types.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use ciborium::Value;
use kuri_link::{AppError, CallError, Client, FaultCode, Methods};
use kuri_pub::access::Method;
use kuri_pub::args::{self, Args};
use kuri_pub::{Code, Fault, cbor};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// An app a page speaks to.
pub struct App {
    /// Its name in Kuri Link, and its folder's.
    pub name: &'static str,
    /// Its methods.
    pub methods: &'static [Method],
    /// Those that answer nothing, which is `null`.
    pub no_reply: &'static [&'static str],
    /// The source of the module that names its methods.
    pub module: &'static str,
    /// The texts that name its module holds and that are no method's, by
    /// their constants.
    pub not_methods: &'static [&'static str],
    /// The document that says what its values mean.
    pub document: &'static str,
    /// The crates that serve it.
    pub served_by: &'static [&'static str],
    /// Makes its samples.
    pub make: fn(&mut Folder),
}

/// One app's samples, by file name.
#[derive(Default)]
pub struct Folder {
    files: BTreeMap<String, Vec<u8>>,
}

/// `value` as Kuri Link writes the arguments or the reply of a request: made
/// a CBOR value first, as a service and a client do, then written.
fn wire(value: &impl Serialize) -> Vec<u8> {
    written(&Value::serialized(value).expect("serializes"))
}

fn written(value: &impl Serialize) -> Vec<u8> {
    let mut bytes = Vec::new();
    ciborium::into_writer(value, &mut bytes).expect("writes");
    bytes
}

/// What `bytes` say, read as a Rust client reads a reply, and as it reads
/// what comes on a stream.
pub fn read<T: DeserializeOwned + PartialEq + Debug>(name: &str, bytes: &[u8]) -> T {
    let value = cbor::decode(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
    let read = value.deserialized().unwrap_or_else(|e| {
        panic!("{name} is refused: {e}");
    });
    let on_a_stream: T = ciborium::from_reader(bytes).unwrap_or_else(|e| {
        panic!("{name} is refused on a stream: {e}");
    });
    assert_eq!(read, on_a_stream, "{name}");
    read
}

/// `asked` with a field nobody knows, once in each map of it. Not in a
/// manifest, which a depot keeps with whatever is in it.
fn with_a_field_more(asked: &Value) -> Vec<Value> {
    match asked {
        Value::Map(entries) => {
            let mut more = entries.clone();
            more.push(("later".into(), Value::Null));
            let mut all = vec![Value::Map(more)];
            for (n, (key, value)) in entries.iter().enumerate() {
                if key.as_text() == Some("manifest") {
                    continue;
                }
                all.extend(with_a_field_more(value).into_iter().map(|value| {
                    let mut entries = entries.clone();
                    entries[n].1 = value;
                    Value::Map(entries)
                }));
            }
            all
        }
        Value::Array(items) => {
            let each = items.iter().enumerate().flat_map(|(n, item)| {
                with_a_field_more(item).into_iter().map(move |item| {
                    let mut items = items.clone();
                    items[n] = item;
                    Value::Array(items)
                })
            });
            each.collect()
        }
        _ => Vec::new(),
    }
}

/// `value` with a field more in every map, as a newer service may answer.
/// Not in a digest, which is two keys and no more, nor in a map whose keys
/// are names. A manifest is its publisher's, so it is left as it is.
pub fn grown(value: &Value) -> Value {
    let text = |s: &str| Value::Text(s.into());
    match value {
        Value::Array(items) => Value::Array(items.iter().map(grown).collect()),
        Value::Map(entries) => {
            let has = |key: &str| entries.iter().any(|(k, _)| *k == text(key));
            if entries.len() == 2 && has("alg") && has("hex") {
                return value.clone();
            }
            let mut entries: Vec<(Value, Value)> = entries
                .iter()
                .map(|(key, v)| {
                    let v = match (key.as_text(), v) {
                        (Some("manifest"), Value::Map(_)) if !is_digest(v) => v.clone(),
                        (Some("meta"), _) => v.clone(),
                        (Some("channels"), Value::Map(named)) => Value::Map(
                            named
                                .iter()
                                .map(|(name, v)| (name.clone(), grown(v)))
                                .collect(),
                        ),
                        _ => grown(v),
                    };
                    (key.clone(), v)
                })
                .collect();
            // Nothing a reader can guess: a map, an array in it, and one of
            // each simple value.
            let more = Value::Map(vec![
                (
                    text("of"),
                    Value::Array(vec![text("新"), Value::Integer((1_u64 << 40).into())]),
                ),
                (text("yes"), Value::Bool(true)),
                (text("none"), Value::Null),
            ]);
            // Before what is known: a reader is not to go by the order.
            entries.insert(0, (text("later"), more));
            Value::Map(entries)
        }
        _ => value.clone(),
    }
}

fn is_digest(value: &Value) -> bool {
    value.as_map().is_some_and(|entries| {
        entries.len() == 2
            && entries
                .iter()
                .all(|(k, _)| matches!(k.as_text(), Some("alg" | "hex")))
    })
}

/// A sample for a message: the value it holds, or its bytes if it holds
/// something else.
pub fn shown(bytes: &[u8]) -> String {
    match cbor::decode(bytes) {
        Ok(value) => format!("{value:?}"),
        Err(_) => format!("{bytes:?}"),
    }
}

/// `what`, which waits for nothing.
fn now<T>(what: impl Future<Output = T>) -> T {
    match pin!(what).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(done) => done,
        Poll::Pending => panic!("it waits for something"),
    }
}

/// What is wrong with arguments that have a field `T` does not, as the
/// service that reads them says it.
pub fn unknown_field<T: Args>() -> String {
    let more = Value::Map(vec![("later".into(), true.into())]);
    match args::read::<T>(more) {
        Ok(_) => panic!("it is passed over"),
        Err(e) => e.to_string(),
    }
}

/// What a caller gets when a service answers with `error`, as Kuri Link
/// makes it.
fn refused(error: AppError) -> kuri_link::Fault {
    let service = Methods::new().unary("refuse", move |_, _| {
        let error = error.clone();
        async move { Err(error) }
    });
    of_call(now(Client::in_process(service).call("refuse", Value::Null)))
}

fn of_call(reply: Result<Value, CallError>) -> kuri_link::Fault {
    match reply {
        Err(CallError::Fault(fault)) => fault,
        other => panic!("not a fault: {other:?}"),
    }
}

fn app_fault(fault: Fault) -> kuri_link::Fault {
    refused(AppError::Failed(fault.to_string()))
}

impl Folder {
    /// `app`'s samples.
    pub fn of(app: &App) -> Folder {
        let mut folder = Folder::default();
        (app.make)(&mut folder);
        folder
    }

    /// Each file and what it holds.
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }

    fn keep(&mut self, name: &str, bytes: Vec<u8>) {
        let twice = self.files.insert(name.to_owned(), bytes);
        assert!(twice.is_none(), "{name} is made twice");
    }

    fn value<T>(&mut self, name: &str, value: &T, bytes: Vec<u8>)
    where
        T: Serialize + DeserializeOwned + PartialEq + Debug,
    {
        assert_eq!(&read::<T>(name, &bytes), value, "{name} reads back");
        self.keep(name, bytes);
    }

    /// What `method` is asked. `case` names one of several, and is empty for
    /// the plain one, which every method has. A service reads it, and refuses
    /// it with a field more in any map of it.
    pub fn args<T>(&mut self, method: &str, case: &str, args: &T)
    where
        T: Args + Serialize + PartialEq + Debug,
    {
        let asked = Value::serialized(args).expect("serializes");
        assert!(asked.is_map(), "arguments are a map");
        for more in with_a_field_more(&asked) {
            args::read::<T>(more).expect_err("a field nobody knows");
        }
        assert_eq!(&args::read::<T>(asked).expect("read"), args);
        self.value(&named(&[method, "args", case]), args, wire(args));
    }

    /// What `method` answers, and for the plain case what a newer service
    /// may answer in its place: this one's own type reads both alike.
    pub fn reply<T>(&mut self, method: &str, case: &str, reply: &T)
    where
        T: Serialize + DeserializeOwned + PartialEq + Debug,
    {
        self.value(&named(&[method, "reply", case]), reply, wire(reply));
        if case.is_empty() {
            let plain = Value::serialized(reply).expect("serializes");
            let more = grown(&plain);
            if more != plain {
                let name = named(&["later", method, "reply"]);
                self.value(&name, reply, written(&more));
            }
        }
    }

    /// The one answer that ends the stream of `method`, a `put`. A service
    /// writes it straight onto the stream.
    pub fn result<T>(&mut self, method: &str, case: &str, result: &T)
    where
        T: Serialize + DeserializeOwned + PartialEq + Debug,
    {
        assert_eq!(written(result), wire(result), "one encoding");
        self.reply(method, case, result);
    }

    /// The bytes on the stream of `method`, as they are.
    pub fn stream(&mut self, method: &str, bytes: &[u8]) {
        self.keep(&named(&[method, "stream.bin"]), bytes.to_vec());
    }

    /// One item of the stream of `method`, already encoded.
    pub fn event(&mut self, method: &str, kind: &str, case: &str, item: Vec<u8>) {
        self.keep(&named(&[method, "event", kind, case]), item);
    }

    /// What a newer service may answer, in the words of `T`: `change` makes
    /// it of `like`, and it reads as `T`.
    pub fn later<T>(&mut self, what: &str, like: &T, change: impl FnOnce(&mut Value)) -> T
    where
        T: Serialize + DeserializeOwned + PartialEq + Debug,
    {
        let mut value = Value::serialized(like).expect("serializes");
        let before = value.clone();
        change(&mut value);
        assert_ne!(value, before, "{what}: nothing is new in it");
        self.later_item(what, written(&value));
        read(what, &written(&value))
    }

    /// The same for one item of a stream, already encoded.
    pub fn later_item(&mut self, what: &str, item: Vec<u8>) {
        self.keep(&named(&["later", what]), item);
    }

    /// Every fault the app answers with: its own, and Kuri Link's for
    /// arguments of another shape, where the app leaves those to it, and for
    /// a method it does not have. Then what a newer one may answer.
    pub fn faults(&mut self, own: &[(Code, &str)], bad_args: Option<AppError>) {
        let mut faults: Vec<kuri_link::Fault> = own
            .iter()
            .map(|(code, detail)| app_fault(Fault::new(code.clone(), *detail)))
            .collect();
        for (fault, (code, detail)) in faults.iter().zip(own) {
            assert_eq!(fault.code, FaultCode::App);
            let read = Fault::parse(&fault.message);
            assert_eq!((&read.code, read.detail.as_str()), (code, *detail));
        }
        if let Some(error) = bad_args {
            let fault = refused(error);
            assert_eq!(fault.code, FaultCode::BadRequest);
            faults.push(fault);
        }
        // A service without the method: what every one of these answers.
        let none = Client::in_process(Methods::new());
        let fault = of_call(now(none.call("no_method_of_this_name", Value::Null)));
        assert_eq!(fault.code, FaultCode::NoSuchMethod);
        faults.push(fault);
        self.value("faults.cbor", &faults, wire(&faults));

        let known = app_fault(Fault::new(Code::NotFound, "no longer here"));
        let newer = app_fault(Fault::new(
            Code::Unknown("quota_exceeded".into()),
            "a code from a newer service",
        ));
        let read = self.later("faults", &vec![known.clone(), newer.clone(), newer], |v| {
            *v = grown(v);
            // And a code of Kuri Link's own that this version does not have.
            let last = v.as_array_mut().and_then(|v| v.last_mut()).expect("three");
            set(last, "code", Value::Text("rate_limited".into()));
            set(last, "message", Value::Text("slow down".into()));
        });
        assert_eq!(read[0], known, "a field more changes nothing");
        assert_eq!(read[1].code, FaultCode::App);
        assert_eq!(
            Fault::parse(&read[1].message).code,
            Code::Unknown("quota_exceeded".into())
        );
        assert_eq!(read[2].code, FaultCode::Unknown);
    }
}

/// Puts `to` in the place of what `value`, a map, holds as `key`.
pub fn set(value: &mut Value, key: &str, to: Value) {
    let entries = value.as_map_mut().expect("a map");
    let found = entries.iter_mut().find(|(k, _)| k.as_text() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).1 = to;
}

/// What `value` holds as `key`: in it, or in the first of a list.
pub fn at<'a>(value: &'a mut Value, key: &str) -> &'a mut Value {
    let value = match value {
        Value::Array(items) => &mut items[0],
        other => other,
    };
    let entries = value.as_map_mut().expect("a map");
    let found = entries.iter_mut().find(|(k, _)| k.as_text() == Some(key));
    &mut found.unwrap_or_else(|| panic!("no {key}")).1
}

/// The file name with these parts, those that are empty left out.
fn named(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    let name = parts.join(".");
    if name.ends_with(".bin") {
        name
    } else {
        format!("{name}.cbor")
    }
}
