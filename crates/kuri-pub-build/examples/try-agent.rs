//! One request to the confined agent, by hand:
//!
//!     cargo run -p kuri-pub-build --example try-agent -- \
//!         TREE PROGRAM CREDENTIALS IO "the request"
//!
//! Prints what the agent said and what its proxy let through and refused.
//! TREE is changed in place: use a copy.

#[cfg(not(unix))]
fn main() {
    eprintln!("try-agent: the agent's confinement needs a Unix host");
}

#[cfg(unix)]
fn main() {
    use std::path::PathBuf;
    use std::time::Duration;

    use kuri_pub_build::agent::ClaudeCode;
    use kuri_pub_build::proxy::Proxy;
    use kuri_pub_build::work::Agent;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let [tree, program, credentials, io, request] = &args[..] else {
        eprintln!("usage: try-agent TREE PROGRAM CREDENTIALS IO REQUEST");
        std::process::exit(2);
    };
    let io = PathBuf::from(io);
    std::fs::create_dir_all(&io).unwrap();
    let sock = io.with_extension("sock");
    let proxy = Proxy::start(&sock, vec!["api.anthropic.com:443".into()]).unwrap();
    let mut agent = ClaudeCode {
        script: PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/agent-sandbox.sh"
        )),
        program: program.into(),
        credentials: credentials.into(),
        proxy: proxy.clone(),
        io,
        limit: Duration::from_secs(600),
    };
    let result = agent.change(tree.as_ref(), std::slice::from_ref(request), &mut |s| {
        println!("said: {s}")
    });
    println!("result: {result:?}");
    for line in proxy.record() {
        println!("proxy: {line}");
    }
}
