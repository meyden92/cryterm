//! What devices encrypt for each other.

use cryterm_sync_protocol::PublicKey;
use cryterm_vault::DevicePrivateKey;

const PURPOSE: &str = "example purpose";
const PLAINTEXT: &[u8] = b"invented secret";

#[test]
fn only_the_recipient_opens_what_the_sender_sealed_for_this_purpose() {
    let [sender, recipient, other] = [(); 3].map(|()| DevicePrivateKey::random());
    let (from, to) = (sender.public_key(), recipient.public_key());
    let sealed = sender.seal_to(&to, PURPOSE, PLAINTEXT).unwrap();
    let opened = recipient.open_from(&from, PURPOSE, &sealed).unwrap();
    assert_eq!(opened.as_slice(), PLAINTEXT);

    assert_eq!(other.open_from(&from, PURPOSE, &sealed), None);
    assert_eq!(sender.open_from(&from, PURPOSE, &sealed), None);
    assert_eq!(
        recipient.open_from(&other.public_key(), PURPOSE, &sealed),
        None
    );
    assert_eq!(recipient.open_from(&from, "other purpose", &sealed), None);
    for position in 0..sealed.0.len() {
        let mut changed = sealed.clone();
        changed.0[position] ^= 1;
        let opened = recipient.open_from(&from, PURPOSE, &changed);
        assert_eq!(opened, None, "byte {position}");
        changed.0.truncate(position);
        let opened = recipient.open_from(&from, PURPOSE, &changed);
        assert_eq!(opened, None, "{position} bytes");
    }
}

#[test]
fn the_same_message_is_never_sealed_the_same_way() {
    let [sender, recipient] = [(); 2].map(|()| DevicePrivateKey::random());
    let seal = || {
        sender
            .seal_to(&recipient.public_key(), PURPOSE, PLAINTEXT)
            .unwrap()
    };
    assert_ne!(seal(), seal());
}

/// The Sync Server passes on the public keys. With such a key, everybody could
/// work out the secret of the exchange.
#[test]
fn nothing_is_sealed_for_a_key_without_a_secret() {
    let device = DevicePrivateKey::random();
    let unusable = PublicKey([0; 32]);
    assert_eq!(device.seal_to(&unusable, PURPOSE, PLAINTEXT), None);
    let sealed = device
        .seal_to(&device.public_key(), PURPOSE, PLAINTEXT)
        .unwrap();
    assert_eq!(device.open_from(&unusable, PURPOSE, &sealed), None);
}
