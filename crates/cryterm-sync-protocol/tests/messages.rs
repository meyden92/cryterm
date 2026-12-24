use std::fmt::Debug;

use cryterm_sync_protocol::{
    Blob, DeviceId, DeviceToken, ErrorBody, ErrorCode, Event, KeyGeneration, KeyWrap, PROTOCOL,
    PublicKey, RecoveryProof, ServerAddress, SignInComplete, SignInReturn, SignInStart, SignedIn,
    SigningIn, StateId, StoredVault, UnlockSecret, VaultId,
};
use serde::{Serialize, de::DeserializeOwned};

/// Checks the JSON of a value, and that reading it back changes nothing.
fn assert_json<T: Serialize + DeserializeOwned>(value: &T, json: &str) {
    assert_eq!(serde_json::to_string(value).unwrap(), json);
    let read: T = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), json);
}

#[test]
fn writes_ids_in_hex_and_other_bytes_in_base64() {
    assert_json(
        &StoredVault {
            state: StateId([0x0a; 16]),
            vault_id: VaultId([0xff; 16]),
            generation: KeyGeneration {
                number: 3,
                id: [1; 16],
            },
            sealed: Blob(vec![0xfb, 0xff]),
            wrap: Some(KeyWrap {
                sender: DeviceId([2; 16]),
                sealed: Blob(Vec::new()),
            }),
        },
        concat!(
            r#"{"state":"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a","#,
            r#""vault_id":"ffffffffffffffffffffffffffffffff","#,
            r#""generation":{"number":3,"id":"01010101010101010101010101010101"},"#,
            r#""sealed":"+/8=","#,
            r#""wrap":{"sender":"02020202020202020202020202020202","sealed":""}}"#
        ),
    );
}

#[test]
fn writes_events_and_errors_in_a_fixed_form() {
    assert_json(
        &Event::Vault {
            state: StateId([0; 16]),
        },
        r#"{"vault":{"state":"00000000000000000000000000000000"}}"#,
    );
    assert_json(&Event::Devices, r#""devices""#);
    assert_json(
        &ErrorBody {
            error: ErrorCode::ProtocolMismatch,
            protocol: Some(PROTOCOL),
        },
        r#"{"error":"protocol_mismatch","protocol":1}"#,
    );
    assert_json(
        &ErrorBody {
            error: ErrorCode::SignedOut,
            protocol: None,
        },
        r#"{"error":"signed_out"}"#,
    );
}

#[test]
fn writes_the_queries_for_the_browser() {
    // The order of the fields does not matter.
    fn fields(query: &str) -> Vec<&str> {
        let mut fields: Vec<_> = query.split('&').collect();
        fields.sort_unstable();
        fields
    }

    let mut start = SignInStart {
        challenge: [0xab; 32],
        port: 50000.try_into().unwrap(),
        state: "a b&port=1".to_owned(),
        device: None,
    };
    let challenge = format!("challenge={}", "ab".repeat(32));
    let rest = ["port=50000", "state=a+b%26port%3D1"];
    assert_eq!(fields(&start.to_query()), [&challenge, rest[0], rest[1]]);
    start.device = Some(DeviceId([0xcd; 16]));
    let device = format!("device={}", "cd".repeat(16));
    assert_eq!(
        fields(&start.to_query()),
        [&challenge, &device, rest[0], rest[1]]
    );

    let mut back = SignInReturn {
        state: "s".to_owned(),
        code: Some("hunter2".to_owned()),
        error: None,
    };
    assert_eq!(fields(&back.to_query()), ["code=hunter2", "state=s"]);
    back.code = None;
    back.error = Some(ErrorCode::WrongClock);
    assert_eq!(fields(&back.to_query()), ["error=wrong_clock", "state=s"]);
}

#[test]
fn rejects_ids_and_secrets_of_the_wrong_length_or_encoding() {
    for id in [
        "",
        "0a",
        "0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a",
        "+a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a",
        "zz0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a",
        "ääääääää",
    ] {
        assert!(id.parse::<DeviceId>().is_err(), "{id}");
    }
    for token in ["", "AAAA", "not Base64"] {
        assert!(token.parse::<DeviceToken>().is_err(), "{token}");
        let json = serde_json::to_string(token).unwrap();
        assert!(serde_json::from_str::<DeviceToken>(&json).is_err());
    }
    let token = DeviceToken::new([7; 32]);
    let sent: DeviceToken = token.encode().parse().unwrap();
    assert_eq!(sent.expose(), token.expose());
}

#[test]
fn debug_output_shows_neither_secrets_nor_addresses() {
    fn debug(value: impl Debug) -> String {
        format!("{value:?}")
    }
    assert_eq!(debug(DeviceToken::new([7; 32])), "DeviceToken");
    assert_eq!(debug(UnlockSecret::new([7; 32])), "UnlockSecret");
    assert_eq!(debug(RecoveryProof::new([7; 32])), "RecoveryProof");
    let address = ServerAddress::parse("sync.example.org").unwrap();
    assert_eq!(debug(address), "ServerAddress");

    let signing_in = debug(SignInComplete {
        code: "hunter2".to_owned(),
        verifier: "hunter2".to_owned(),
        device: SigningIn::New {
            id: DeviceId([1; 16]),
            public_key: PublicKey([2; 32]),
            unlock_secret: UnlockSecret::new([7; 32]),
        },
    });
    assert!(signing_in.contains("0101"), "{signing_in}");
    assert!(!signing_in.contains("hunter2"), "{signing_in}");
    assert!(!signing_in.contains('7'), "{signing_in}");

    let back = debug(SignInReturn {
        state: "hunter2".to_owned(),
        code: Some("hunter2".to_owned()),
        error: None,
    });
    assert!(!back.contains("hunter2"), "{back}");

    let signed_in = debug(SignedIn::Waiting {
        token: DeviceToken::new([7; 32]),
        vault: None,
    });
    assert!(!signed_in.contains('7'), "{signed_in}");
}
