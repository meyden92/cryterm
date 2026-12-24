use cryterm_sync_protocol::{Blob, PublicKey};
use hpke::{
    Deserializable, HpkeError, Kem as _, OpModeR, OpModeS, Serializable, aead::ChaCha20Poly1305,
    kdf::HkdfSha256, kem::X25519HkdfSha256, single_shot_open, single_shot_seal,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{hide_in_debug, secret::SecretBytes};

type Kem = X25519HkdfSha256;
type KemPrivateKey = <Kem as hpke::Kem>::PrivateKey;
type KemPublicKey = <Kem as hpke::Kem>::PublicKey;
type EncappedKey = <Kem as hpke::Kem>::EncappedKey;

/// The length of the encapsulated key, which comes first in what is sealed.
const ENCAPPED_KEY_LENGTH: usize = 32;

/// The private X25519 key of a device. With it, devices exchange secrets
/// through a Sync Server that they do not have to trust.
///
/// It uses HPKE from RFC 9180 in the mode `Auth`: only the recipient opens what
/// is sealed, and only as something from the sender they expect.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DevicePrivateKey(SecretBytes);

impl DevicePrivateKey {
    pub fn random() -> Self {
        Self(SecretBytes::random())
    }

    pub fn public_key(&self) -> PublicKey {
        PublicKey(Kem::sk_to_pk(&self.for_hpke()).to_bytes().into())
    }

    /// Encrypts for one device. Opening it needs the same `purpose`, so that it
    /// cannot be passed off as something else.
    ///
    /// Nobody opens it if `to` is not the public key of a device.
    pub fn seal_to(&self, to: &PublicKey, purpose: &str, plaintext: &[u8]) -> Blob {
        // The Sync Server passes on public keys and could send one with which
        // the exchange has no secret. HPKE refuses it.
        Blob(self.try_seal(to, purpose, plaintext).unwrap_or_default())
    }

    fn try_seal(
        &self,
        to: &PublicKey,
        purpose: &str,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, HpkeError> {
        let own_key = self.for_hpke();
        let own_public_key = Kem::sk_to_pk(&own_key);
        let (encapped_key, ciphertext) = single_shot_seal::<ChaCha20Poly1305, HkdfSha256, Kem>(
            &OpModeS::Auth((own_key, own_public_key)),
            &KemPublicKey::from_bytes(&to.0)?,
            purpose.as_bytes(),
            plaintext,
            &[],
        )?;
        Ok([encapped_key.to_bytes().as_slice(), &ciphertext].concat())
    }

    /// `None` if it comes from another sender, is for another recipient or
    /// purpose, or was changed.
    pub fn open_from(
        &self,
        from: &PublicKey,
        purpose: &str,
        sealed: &Blob,
    ) -> Option<Zeroizing<Vec<u8>>> {
        let (encapped_key, ciphertext) = sealed.0.split_at_checked(ENCAPPED_KEY_LENGTH)?;
        single_shot_open::<ChaCha20Poly1305, HkdfSha256, Kem>(
            &OpModeR::Auth(KemPublicKey::from_bytes(&from.0).ok()?),
            &self.for_hpke(),
            &EncappedKey::from_bytes(encapped_key).ok()?,
            purpose.as_bytes(),
            ciphertext,
            &[],
        )
        .ok()
        .map(Zeroizing::new)
    }

    fn for_hpke(&self) -> KemPrivateKey {
        KemPrivateKey::from_bytes(self.0.as_bytes()).expect("every 32 bytes are a key")
    }
}

hide_in_debug!(DevicePrivateKey);
