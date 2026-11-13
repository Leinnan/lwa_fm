//! Serves a folder over SFTP on 127.0.0.1 for the Mac app's tests: prints
//! the port, then serves until its input closes. User "ann", password
//! "secret".
//!
//! `cargo run -p dirfleet_remote --example sftp_server -- <folder>`
#[path = "../tests/support/server.rs"]
mod server;

use std::io::Read as _;
use std::path::PathBuf;

fn main() {
    let Some(root) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: sftp_server <folder>");
        std::process::exit(2);
    };
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let port = server::serve(&runtime, &root, None);
    println!("{port}");
    // Until whoever started it lets go of its input.
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}
