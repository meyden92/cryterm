use cryterm_sync_protocol::{AddressError, ServerAddress};

#[test]
fn completes_and_shortens_an_address() {
    for (typed, address) in [
        ("sync.example.org", "https://sync.example.org"),
        (" Sync.Example.org/ ", "https://sync.example.org"),
        ("https://sync.example.org", "https://sync.example.org"),
        ("https://sync.example.org:443/", "https://sync.example.org"),
        ("sync.example.org:8443", "https://sync.example.org:8443"),
        ("192.0.2.10", "https://192.0.2.10"),
        ("[2001:db8::1]:8443", "https://[2001:db8::1]:8443"),
        // Keycloak and others have a path in the address of their service.
        (
            "https://login.example.org/realms/home/",
            "https://login.example.org/realms/home",
        ),
        ("http://localhost:58080", "http://localhost:58080"),
        ("http://127.0.0.1:58080/", "http://127.0.0.1:58080"),
    ] {
        let parsed = ServerAddress::parse(typed).unwrap();
        assert_eq!(parsed.as_str(), address, "{typed}");
        assert_eq!(ServerAddress::parse(address), Ok(parsed), "{typed}");
    }
}

#[test]
fn takes_unencrypted_addresses_only_on_this_device() {
    for address in [
        "http://sync.example.org",
        "http://192.0.2.10",
        "http://localhost.example.org",
        "http://127.0.0.2",
        "http://0.0.0.0",
    ] {
        assert_eq!(
            ServerAddress::parse(address),
            Err(AddressError::Unencrypted),
            "{address}"
        );
    }
}

#[test]
fn rejects_what_is_not_the_address_of_a_server() {
    for address in [
        "",
        "https://",
        "sync example org",
        "ftp://sync.example.org",
        "sync.example.org:port",
        "https://user@sync.example.org",
        "https://user:password@sync.example.org",
        "sync.example.org?key=value",
        "sync.example.org#part",
    ] {
        assert_eq!(
            ServerAddress::parse(address),
            Err(AddressError::Invalid),
            "{address}"
        );
    }
}

#[test]
fn reads_only_valid_addresses_from_json() {
    let address: ServerAddress = serde_json::from_str(r#""https://sync.example.org""#).unwrap();
    assert_eq!(
        serde_json::to_string(&address).unwrap(),
        r#""https://sync.example.org""#
    );
    assert!(serde_json::from_str::<ServerAddress>(r#""http://sync.example.org""#).is_err());
}
