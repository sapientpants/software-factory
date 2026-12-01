//! A made-up private key of a GitHub App, generated when a test asks for it,
//! so that no key is in the repository (19.4).

use rsa::pkcs1::{EncodeRsaPrivateKey as _, EncodeRsaPublicKey as _, LineEnding};
use rsa::{Generate as _, PrivateKey};

/// A made-up App key: the private key as GitHub hands it out, a PKCS#1 PEM
/// file, and the public key that verifies what it signs.
#[derive(Clone)]
pub struct MadeUpKey {
    /// The private key, as the PEM text of a PKCS#1 `RSA PRIVATE KEY`.
    pub private_pem: String,
    /// The public key, as the DER of a PKCS#1 `RSAPublicKey`.
    pub public_der: Vec<u8>,
}

impl std::fmt::Debug for MadeUpKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MadeUpKey(<made up>)")
    }
}

impl MadeUpKey {
    /// A new key of 2048 bits from the system's random source.
    ///
    /// # Panics
    ///
    /// Where the key cannot be encoded, which a key that `rsa` generated
    /// always can.
    #[must_use]
    #[expect(clippy::expect_used, reason = "a generated key always encodes")]
    pub fn generate() -> Self {
        let key = PrivateKey::generate();
        let private_pem = key
            .to_pkcs1_pem(LineEnding::LF)
            .expect("a generated key encodes")
            .to_string();
        let public_der = key
            .to_public_key()
            .to_pkcs1_der()
            .expect("a generated key encodes")
            .into_vec();
        Self {
            private_pem,
            public_der,
        }
    }
}
