use std::io::Cursor;

use camino::Utf8Path;
use jp_plugin::message::{ErrorResponse, HostToPlugin, RootsResponse};
use pretty_assertions::assert_eq;

use super::*;
use crate::tests::test_support::{OTHER_KEY, ROOT_KEY, live_checkout, root_info};

fn host(messages: &[HostToPlugin]) -> Cursor<Vec<u8>> {
    let lines: String = messages
        .iter()
        .map(|message| serde_json::to_string(message).unwrap() + "\n")
        .collect();

    Cursor::new(lines.into_bytes())
}

#[test]
fn list_returns_checkouts_from_host_list_roots() {
    let main = Utf8Path::new("/work/main");
    let feature = Utf8Path::new("/work/feature");
    let mut stdin = host(&[HostToPlugin::Roots(RootsResponse {
        id: Some("checkouts".to_owned()),
        data: vec![root_info(ROOT_KEY, main), root_info(OTHER_KEY, feature)],
    })]);
    let mut stdout = vec![];

    let listed = Wire::new(&mut stdin, &mut stdout).list();

    assert_eq!(
        listed,
        Ok(vec![
            live_checkout(ROOT_KEY, main),
            live_checkout(OTHER_KEY, feature)
        ])
    );
    assert_eq!(
        String::from_utf8(stdout).unwrap(),
        "{\"type\":\"list_roots\",\"id\":\"checkouts\"}\n"
    );
}

#[test]
fn list_propagates_host_error() {
    let mut stdin = host(&[HostToPlugin::Error(ErrorResponse {
        id: Some("checkouts".to_owned()),
        request: None,
        message: "The roots registry can't be read.".to_owned(),
    })]);
    let mut stdout = vec![];

    let listed = Wire::new(&mut stdin, &mut stdout).list();

    assert_eq!(listed, Err("The roots registry can't be read.".to_owned()));
}

#[test]
fn list_returns_error_when_host_shuts_down() {
    let mut stdin = host(&[HostToPlugin::Shutdown]);
    let mut stdout = vec![];

    let listed = Wire::new(&mut stdin, &mut stdout).list();

    assert_eq!(listed, Err("The host is shutting down.".to_owned()));
}

#[test]
fn list_fails_while_connection_is_locked() {
    let mut stdin = host(&[]);
    let mut stdout = vec![];

    // The block ends the borrow of `stdout` before it is read.
    let listed = {
        let wire = Wire::new(&mut stdin, &mut stdout);
        let _held = wire.lock();
        wire.list()
    };

    assert_eq!(
        listed,
        Err("Workspace checkouts cannot be listed while a turn is running.".to_owned())
    );
    assert_eq!(stdout, b"");
}
