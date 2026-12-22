//! What the home's setup may ask of this program, as the Kuri Link app
//! `pub-files`.

use std::sync::Arc;

use kuri_link::{AppError, BoxFuture, Caller, Service, Ticket, Value};
use kuri_pub::access::{self, Method};
use kuri_pub::args::Args;
use kuri_pub::files::{CALLS, SERVICES, START, STOP, StartArgs, StopArgs};
use kuri_pub::methods::Empty;
use kuri_pub::{Code, Fault};

use crate::keeper::Keeper;

/// The app's answers.
#[derive(Debug)]
pub struct Files(pub Arc<Keeper>);

fn read<T: Args>(method: &str, args: Value) -> Result<T, Fault> {
    kuri_pub::args::read(args).map_err(|e| Fault::new(Code::BadName, format!("{method}: {e}")))
}

fn encoded<T: serde::Serialize>(reply: &T) -> Result<Value, Fault> {
    Value::serialized(reply).map_err(|e| Fault::new(Code::Storage, e.to_string()))
}

impl Files {
    async fn answer(&self, caller: &Caller, method: &str, args: Value) -> Result<Value, Fault> {
        let serves = Method::of(access::FILES, method);
        let service = caller.service();
        if !service.is_some_and(|s| serves.is_some_and(|m| m.serves(s.as_str()))) {
            let why = "the home's setup asks this, and no one else";
            return Err(Fault::new(Code::ReadOnly, why));
        }
        match method {
            START => {
                let StartArgs { service, ticket } = read(method, args)?;
                // Read here, so that what is no ticket stops nothing, and not
                // repeated: it may be one with a letter too many.
                if ticket.parse::<Ticket>().is_err() {
                    let why = "what was sent is no ticket of a gateway's";
                    return Err(Fault::new(Code::BadName, why));
                }
                encoded(&self.0.start(&service, ticket).await?)
            }
            STOP => {
                let StopArgs { service } = read(method, args)?;
                encoded(&self.0.stop(&service).await?)
            }
            _ => {
                let Empty {} = read(method, args)?;
                encoded(&self.0.services())
            }
        }
    }
}

impl Service for Files {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            if !CALLS.contains(&method.as_str()) {
                return Err(AppError::NoSuchMethod(method));
            }
            // A task of its own: what was begun is finished, though the
            // connection of who asked ends meanwhile.
            tokio::spawn(async move { self.answer(&caller, &method, args).await })
                .await
                .map_err(|e| AppError::Failed(format!("storage: {e}")))?
                .map_err(|f| AppError::Failed(f.to_string()))
        })
    }

    fn method_names(&self) -> Vec<String> {
        debug_assert!(CALLS.contains(&SERVICES));
        CALLS.map(str::to_owned).into()
    }
}
