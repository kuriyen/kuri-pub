//! The programs a test runs, stopped when it ends.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// A running program, killed when it is dropped.
pub struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Program {
    /// Starts `command`.
    pub fn start(command: &mut Command) -> Program {
        Program(command.spawn().expect("the program starts"))
    }
}

/// Kuri Link's gateway with its state in `dir`, once it serves. The program
/// is no dependency: `KURI_LINK_GATEWAY` names it.
pub fn gateway(dir: &Path) -> Program {
    let program = std::env::var_os("KURI_LINK_GATEWAY").expect("KURI_LINK_GATEWAY is set");
    let mut command = Command::new(program);
    command.arg("--dir").arg(dir);
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut gateway = Program::start(&mut command);
    let mut line = String::new();
    BufReader::new(gateway.0.stdout.take().unwrap())
        .read_line(&mut line)
        .expect("the gateway says it serves");
    gateway
}
