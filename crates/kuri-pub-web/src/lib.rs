//! kuri-pub in a web page.
//!
//! A page cannot send UDP, so it reaches the depot only through the home's
//! relay, and it pairs with a *browser ticket* from the home's gateway: one
//! with a temporary key that the relay carries while the ticket is live. The
//! order matters, as Kuri Link's integration guide says: pair first with a node
//! bound to no relay ([`pair`]), then bind the page's node to the relays of the
//! address pairing returned ([`connect`]).
//!
//! Every reply goes to the page as JSON text. A fault is thrown as an `Error`
//! whose message is the depot's `<code>: <detail>`, so the page can tell
//! `conflict` from `no_share` by the prefix.
//!
//! Built for `wasm32-unknown-unknown` and loaded through `wasm-bindgen`'s glue;
//! see `README.md`.

use std::cell::RefCell;
use std::rc::Rc;
use std::str::FromStr;

use js_sys::Promise;
use kuri_link::{CallError, Client, FaultCode, Node, NodeKey, PeerAddr, Relays, Ticket, Value};
use kuri_pub::methods::{
    self, DeliverArgs, DeliverReply, Empty, KindCount, Layout, ListArgs, ListPage, ManifestArgs,
    ManifestReply, VersionsArgs, VersionsPage,
};
use kuri_pub::{Digest, Fault, Kind, Manifest, Name, Version};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;

fn error(e: impl std::fmt::Display) -> JsValue {
    js_sys::Error::new(&e.to_string()).into()
}

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
}

/// A new long-term key for this page, as 64 hex digits: its identity to the
/// home. Keep it as a secret; losing it means pairing again.
#[wasm_bindgen(js_name = newKey)]
pub fn new_key() -> String {
    hex(&NodeKey::generate().to_bytes())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn key_from_hex(text: &str) -> Result<NodeKey, JsValue> {
    let text = text.trim().as_bytes();
    if text.len() != 64 {
        return Err(error("a key is 64 hex digits"));
    }
    let mut bytes = [0u8; 32];
    for (byte, pair) in bytes.iter_mut().zip(text.chunks(2)) {
        let pair = std::str::from_utf8(pair).map_err(error)?;
        *byte = u8::from_str_radix(pair, 16).map_err(error)?;
    }
    Ok(NodeKey::from_bytes(&bytes))
}

/// Redeems a browser ticket for `key` and resolves to the home's address, as
/// text to keep and pass to [`connect`]. The node built here binds to no
/// relay: pairing needs only its key, to sign with.
#[wasm_bindgen]
pub async fn pair(key: String, ticket: String) -> Result<String, JsValue> {
    let ticket = Ticket::from_str(ticket.trim()).map_err(error)?;
    if ticket.key.is_none() {
        return Err(error(
            "this ticket cannot be redeemed through a relay; ask the gateway for a browser ticket",
        ));
    }
    if ticket.addr.relays.is_empty() {
        return Err(error(
            "the ticket names no relay, and a page has no other way in",
        ));
    }
    let node = Node::builder()
        .secret_key(key_from_hex(&key)?)
        .bind()
        .await
        .map_err(error)?;
    let paired = node.pair(&ticket).await;
    node.shutdown().await;
    Ok(paired.map_err(error)?.to_string())
}

/// Binds this page's node to the relays of `home`, an address [`pair`]
/// returned, and opens the depot's app `pub` through it.
#[wasm_bindgen]
pub async fn connect(key: String, home: String) -> Result<Depot, JsValue> {
    let addr = PeerAddr::from_str(&home).map_err(error)?;
    if addr.relays.is_empty() {
        return Err(error(
            "the address names no relay, and a page has no other way in",
        ));
    }
    let node = Node::builder()
        .secret_key(key_from_hex(&key)?)
        .relays(Relays::Custom(addr.relays.iter().cloned().collect()))
        .bind()
        .await
        .map_err(error)?;
    match node.connect(addr, kuri_pub::APP).await {
        Ok(client) => Ok(Depot(Rc::new(RefCell::new(Some(Open { node, client }))))),
        Err(e) => {
            node.shutdown().await;
            Err(error(e))
        }
    }
}

struct Open {
    node: Node,
    client: Client,
}

/// The depot, opened through the home's relay.
#[wasm_bindgen]
pub struct Depot(Rc<RefCell<Option<Open>>>);

impl Depot {
    fn client(&self) -> Result<Client, JsValue> {
        self.0
            .borrow()
            .as_ref()
            .map(|open| open.client.clone())
            .ok_or_else(|| error("the depot is closed"))
    }

    /// Calls `method` with `args` and turns the reply into JSON by `reply`,
    /// as a promise for the page.
    fn ask<A, R>(
        &self,
        method: &'static str,
        args: Result<A, JsValue>,
        reply: impl FnOnce(R) -> Result<Json, JsValue> + 'static,
    ) -> Promise
    where
        A: Serialize + 'static,
        R: DeserializeOwned + 'static,
    {
        let client = self.client();
        future_to_promise(async move {
            let client = client?;
            let args = Value::serialized(&args?).map_err(error)?;
            let value = client.call(method, args).await.map_err(fault)?;
            let r: R = value.deserialized().map_err(error)?;
            Ok(JsValue::from_str(&reply(r)?.to_string()))
        })
    }
}

/// A depot's fault as `<code>: <detail>`; anything else as Kuri Link says it.
fn fault(e: CallError) -> JsValue {
    match e {
        CallError::Fault(f) if f.code == FaultCode::App => error(Fault::parse(&f.message)),
        other => error(other),
    }
}

fn kind(text: &str) -> Result<Kind, JsValue> {
    Kind::new(text).map_err(error)
}

fn name(text: &str) -> Result<Name, JsValue> {
    Name::new(text).map_err(error)
}

fn json<T: Serialize>(t: &T) -> Result<Json, JsValue> {
    serde_json::to_value(t).map_err(error)
}

#[wasm_bindgen]
impl Depot {
    /// This page's key as the home knows it.
    pub fn id(&self) -> Result<String, JsValue> {
        let open = self.0.borrow();
        let open = open.as_ref().ok_or_else(|| error("the depot is closed"))?;
        Ok(open.node.id().to_string())
    }

    /// `[{kind, names}]`.
    pub fn kinds(&self) -> Promise {
        self.ask(methods::KINDS, Ok(Empty {}), |r: Vec<KindCount>| json(&r))
    }

    /// `{items: [{name, versions, channels}], next?}`: one page of the names
    /// of `kind`, after the cursor `after` when given.
    pub fn list(&self, kind_: String, after: Option<String>) -> Promise {
        let args = kind(&kind_).map(|kind| ListArgs {
            kind,
            after,
            limit: None,
        });
        self.ask(methods::LIST, args, |r: ListPage| json(&r))
    }

    /// `{items: [{version, manifest: {alg, hex}, published}], next?}`.
    pub fn versions(&self, kind_: String, name_: String, after: Option<String>) -> Promise {
        let args = kind(&kind_).and_then(|kind| {
            Ok(VersionsArgs {
                kind,
                name: name(&name_)?,
                after,
                limit: None,
            })
        });
        self.ask(methods::VERSIONS, args, |r: VersionsPage| json(&r))
    }

    /// One version, read: `{kind, name, version, digest, files: [{path,
    /// size}], deps: [{kind, name, req}], meta, list}`, where `list` is true
    /// for a manifest that only names others, which `deliver` expands.
    pub fn manifest(&self, kind_: String, name_: String, version: String) -> Promise {
        let args = kind(&kind_).and_then(|kind| {
            Ok(ManifestArgs {
                kind,
                name: name(&name_)?,
                version: Some(Version::new(&version).map_err(error)?),
                channel: None,
            })
        });
        self.ask(methods::MANIFEST, args, |r: ManifestReply| {
            let m = Manifest::from_value(r.manifest).map_err(error)?;
            Ok(json!({
                "kind": m.kind().to_string(),
                "name": m.name().to_string(),
                "version": m.version().to_string(),
                "digest": json(&r.digest)?,
                "files": m.files().iter().map(|f| json!({"path": f.path, "size": f.size})).collect::<Vec<_>>(),
                "deps": m.deps().iter().map(|d| json!({"kind": d.kind.to_string(), "name": d.name.to_string(), "req": d.req})).collect::<Vec<_>>(),
                "meta": m.meta(),
                "list": m.files().is_empty() && !m.deps().is_empty(),
            }))
        })
    }

    /// Delivers the manifests named by `digests`, a JSON array of `{alg,
    /// hex}` as `versions` gave them, into the depot's share. `layout` is
    /// `"tree"` or `"flat"`. Resolves to `{items: [{kind, name, version, dir,
    /// files, copied, bytes, ...}]}`.
    pub fn deliver(&self, digests: String, layout: String) -> Promise {
        let args = (|| {
            let manifests: Vec<Digest> = serde_json::from_str(&digests).map_err(error)?;
            let layout = match layout.as_str() {
                "tree" => Layout::Tree,
                "flat" => Layout::Flat,
                other => return Err(error(format!("no layout {other:?}"))),
            };
            Ok(DeliverArgs {
                manifests,
                layout: Some(layout),
            })
        })();
        self.ask(methods::DELIVER, args, |r: DeliverReply| json(&r))
    }

    /// Shuts the page's node down.
    pub fn close(&self) -> Promise {
        let open = self.0.borrow_mut().take();
        future_to_promise(async move {
            if let Some(open) = open {
                drop(open.client);
                open.node.shutdown().await;
            }
            Ok(JsValue::UNDEFINED)
        })
    }
}
