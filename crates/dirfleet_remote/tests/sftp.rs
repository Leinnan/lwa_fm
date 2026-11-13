//! The SFTP client against a small SFTP server run in this process, which
//! serves a folder of this machine: the host key question, a wrong
//! password, a key file, listing, reading and changing what is there.
use std::io::{Read as _, Write as _};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, UNIX_EPOCH};

use dirfleet_remote::{ConnectError, Endpoint, Kind, Remote};
use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, PrivateKey};

const README: &[u8] = b"hello from the server";

#[path = "support/server.rs"]
mod server;
use server::serve;

fn endpoint(port: u16) -> Endpoint {
    Endpoint {
        kind: Kind::Sftp,
        host: "127.0.0.1".to_owned(),
        port,
        user: "ann".to_owned(),
        secret: "secret".to_owned(),
        root: String::new(),
        secure: false,
        bucket: String::new(),
        region: String::new(),
        host_key: None,
        key_file: String::new(),
    }
}

/// Connects with the server's key accepted, whatever it is.
fn trusting(
    remote: &Remote,
    mut endpoint: Endpoint,
) -> Result<dirfleet_remote::Session, ConnectError> {
    if let Err(ConnectError::UnknownHostKey { fingerprint }) = remote.connect(&endpoint) {
        endpoint.host_key = Some(fingerprint);
    }
    remote.connect(&endpoint)
}

#[test]
fn an_sftp_server_is_asked_about_trusted_logged_into_listed_and_read() {
    let served = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(served.path().join("docs")).expect("folder");
    std::fs::write(served.path().join("docs/a.md"), b"# a").expect("write");
    let readme = served.path().join("readme.txt");
    std::fs::write(&readme, README).expect("write");
    std::fs::File::options()
        .write(true)
        .open(&readme)
        .and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000)))
        .expect("time");
    let runtime = tokio::runtime::Runtime::new().expect("the server's runtime");
    let port = serve(&runtime, served.path(), None);
    let remote = Remote::new().expect("runtime");
    let mut endpoint = Endpoint {
        secret: "wrong".to_owned(),
        ..endpoint(port)
    };

    // A server never seen before: its key is what to ask about.
    let Err(ConnectError::UnknownHostKey { fingerprint }) = remote.connect(&endpoint) else {
        panic!("the key is not known yet");
    };
    assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");
    // Another key than the one accepted is asked about again.
    endpoint.host_key = Some("SHA256:someone-else".to_owned());
    assert!(matches!(
        remote.connect(&endpoint),
        Err(ConnectError::UnknownHostKey { .. })
    ));

    // The key accepted, the password is wrong, then right.
    endpoint.host_key = Some(fingerprint);
    assert!(matches!(
        remote.connect(&endpoint).err(),
        Some(ConnectError::NeedsSecret)
    ));
    endpoint.secret = "secret".to_owned();
    let session = remote.connect(&endpoint).expect("connects");
    assert!(!session.is_closed());

    let mut top = session.list("/").expect("lists");
    top.sort_by(|a, b| a.name.cmp(&b.name));
    let seen: Vec<(&str, bool, u64)> = top
        .iter()
        .map(|entry| (entry.name.as_str(), entry.is_dir, entry.size))
        .collect();
    assert_eq!(
        seen,
        [
            ("docs", true, 0),
            ("readme.txt", false, README.len() as u64)
        ]
    );
    assert_eq!(top[1].modified, Some(1_700_000_000));
    let docs = session.list("docs").expect("lists");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].name, "a.md");
    assert!(session.list("nowhere").is_err());

    let dir = tempfile::tempdir().expect("temp dir");
    let copy = dir.path().join("readme.txt");
    session
        .download("readme.txt", &copy, &AtomicBool::new(false))
        .expect("downloads");
    assert_eq!(std::fs::read(&copy).expect("read"), README);
    let missing = dir.path().join("missing.txt");
    assert!(
        session
            .download("missing.txt", &missing, &AtomicBool::new(false))
            .is_err()
    );
    assert!(!missing.exists());
}

#[test]
fn an_sftp_server_takes_files_and_folders_and_renames_and_removes_them() {
    let served = tempfile::tempdir().expect("temp dir");
    let runtime = tokio::runtime::Runtime::new().expect("the server's runtime");
    let port = serve(&runtime, served.path(), None);
    let remote = Remote::new().expect("runtime");
    let session = trusting(&remote, endpoint(port)).expect("connects");

    session.make_dir("docs").expect("makes a folder");
    assert!(served.path().join("docs").is_dir());
    // Larger than one piece, and not a whole number of them.
    let data: Vec<u8> = (0..700_001_u32).map(|n| (n % 251) as u8).collect();
    let mut writing = session
        .write("docs/data.bin", data.len() as u64)
        .expect("opens");
    writing.write_all(&data).expect("writes");
    writing.finish().expect("finishes");
    assert_eq!(
        std::fs::read(served.path().join("docs/data.bin")).expect("read"),
        data
    );
    session
        .write("docs/empty.txt", 0)
        .expect("opens")
        .finish()
        .expect("finishes");
    assert_eq!(
        std::fs::read(served.path().join("docs/empty.txt")).expect("read"),
        b""
    );

    let found = session
        .stat("docs/data.bin")
        .expect("answers")
        .expect("there");
    assert_eq!(
        (found.name.as_str(), found.is_dir, found.size),
        ("data.bin", false, data.len() as u64)
    );
    assert!(
        session
            .stat("docs")
            .expect("answers")
            .expect("there")
            .is_dir
    );
    assert_eq!(session.stat("docs/nothing").expect("answers"), None);

    let mut back = Vec::new();
    session
        .read("docs/data.bin")
        .expect("opens")
        .read_to_end(&mut back)
        .expect("reads");
    assert_eq!(back, data);

    assert_eq!(
        session.rename("docs/data.bin", "docs/renamed.bin", false),
        Ok(true)
    );
    assert_eq!(session.rename("docs", "papers", true), Ok(true));
    assert!(served.path().join("papers/renamed.bin").is_file());
    // SFTP has no copy of its own: the data has to come here and go back.
    assert_eq!(
        session.copy_file("papers/renamed.bin", "papers/copy.bin"),
        Ok(false)
    );

    // A folder that holds something stays.
    assert!(session.remove_dir("papers").is_err());
    session
        .remove_file("papers/renamed.bin")
        .expect("removes a file");
    session
        .remove_file("papers/empty.txt")
        .expect("removes a file");
    session.remove_dir("papers").expect("removes a folder");
    assert!(!served.path().join("papers").exists());
}

#[test]
fn an_sftp_server_is_logged_into_with_a_key_file() {
    let served = tempfile::tempdir().expect("temp dir");
    std::fs::write(served.path().join("readme.txt"), README).expect("write");
    let keys = tempfile::tempdir().expect("temp dir");
    let save = |name: &str| {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("a key");
        let file = keys.path().join(name);
        std::fs::write(
            &file,
            key.to_openssh(LineEnding::LF).expect("text").as_bytes(),
        )
        .expect("write");
        (
            key.public_key().clone(),
            file.to_string_lossy().into_owned(),
        )
    };
    let (known, mine) = save("mine");
    let (_, other) = save("other");
    let runtime = tokio::runtime::Runtime::new().expect("the server's runtime");
    let port = serve(&runtime, served.path(), Some(known));
    let remote = Remote::new().expect("runtime");
    let with = |key_file: &str| Endpoint {
        secret: String::new(),
        key_file: key_file.to_owned(),
        ..endpoint(port)
    };

    let session = trusting(&remote, with(&mine)).expect("the key logs in");
    assert_eq!(session.list("/").expect("lists").len(), 1);
    // A key the server does not know, and a file that is no key.
    assert!(matches!(
        trusting(&remote, with(&other)),
        Err(ConnectError::Failed(_))
    ));
    let no_key = served.path().join("readme.txt");
    assert!(matches!(
        trusting(&remote, with(&no_key.to_string_lossy())),
        Err(ConnectError::Failed(_))
    ));
}
