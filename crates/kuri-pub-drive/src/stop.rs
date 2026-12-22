//! For tests: a step at which the next to come to it stops until the test
//! lets it go. Neither waits for the other for ever, so a drive that never
//! gets there fails its test instead of holding it up.

use std::sync::mpsc;
use std::time::Duration;

use tokio::sync::oneshot;

/// Longer than anything a test waits for takes.
const LIMIT: Duration = Duration::from_secs(60);

/// Left at the step, for whoever comes next.
pub(crate) struct Stop {
    there: oneshot::Sender<()>,
    go: mpsc::Receiver<()>,
}

/// The test's side of it. Dropped, as by a test that fails, it lets go.
pub(crate) struct Held {
    there: oneshot::Receiver<()>,
    _go: mpsc::Sender<()>,
}

pub(crate) fn stop() -> (Stop, Held) {
    let (at, there) = oneshot::channel();
    let (_go, go) = mpsc::channel();
    (Stop { there: at, go }, Held { there, _go })
}

impl Stop {
    /// Stops here, on a thread that may be held up.
    pub(crate) fn here(self) {
        let _ = self.there.send(());
        let _ = self.go.recv_timeout(LIMIT);
    }
}

impl Held {
    /// Waits until someone has stopped.
    pub(crate) async fn reached(&mut self) {
        tokio::time::timeout(LIMIT, &mut self.there)
            .await
            .expect("someone gets there in time")
            .expect("the step is there still");
    }

    pub(crate) fn let_go(self) {}
}
