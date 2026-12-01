//! The private key of the GitHub App and the JSON Web Token that it signs
//! (5.7, GH-12, 13.5).
//!
//! The key is read from the bytes of `[github] private_key_file` (16.4), as
//! GitHub hands it out: a PEM file of a PKCS#1 `RSA PRIVATE KEY`. A PKCS#8
//! `PRIVATE KEY` is read as well. The token is the one that probe P-5 sent
//! as the scratch App (`docs/research/probes.md`): `RS256`, issued a minute
//! in the past, against clocks that differ, valid for five minutes after
//! now, with the App id as its issuer.
//!
//! The key never leaves this value: it is printed nowhere, its `Debug` says
//! only that it is a key, and no child process is given it (13.5).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};

/// How far before now a token says it was issued, for a clock that is
/// ahead of GitHub's.
pub const ISSUED_BEFORE: Duration = Duration::from_secs(60);

/// How long after now a token is valid; GitHub accepts ten minutes at most.
pub const VALID_FOR: Duration = Duration::from_secs(300);

/// The header of every token: `{"alg":"RS256","typ":"JWT"}`.
const HEADER: &str = r#"{"alg":"RS256","typ":"JWT"}"#;

/// What makes the bytes of a key file no key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// The file holds no PEM block of a private key.
    #[error("the file holds no PEM block `RSA PRIVATE KEY` or `PRIVATE KEY`")]
    NoBlock,
    /// The block is no base64.
    #[error("the PEM block is no base64")]
    Base64,
    /// The block is no RSA key that signs with `RS256`.
    #[error("the PEM block is no RSA key that signs with RS256: {0}")]
    Rejected(String),
}

/// The private key of a GitHub App.
pub struct AppKey {
    pair: RsaKeyPair,
    random: SystemRandom,
}

impl std::fmt::Debug for AppKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AppKey(<private>)")
    }
}

impl AppKey {
    /// Reads a key from the bytes of a PEM file.
    ///
    /// # Errors
    ///
    /// Where the bytes hold no PEM block of an RSA private key.
    pub fn from_pem(bytes: &[u8]) -> Result<Self, KeyError> {
        let text = std::str::from_utf8(bytes).map_err(|_| KeyError::NoBlock)?;
        let (label, der) = pem_block(text)?;
        let pair = match label {
            Label::Pkcs1 => RsaKeyPair::from_der(&der),
            Label::Pkcs8 => RsaKeyPair::from_pkcs8(&der),
        }
        .map_err(|error| KeyError::Rejected(error.to_string()))?;
        Ok(Self {
            pair,
            random: SystemRandom::new(),
        })
    }

    /// A JSON Web Token of the App `app_id`, made at `now`.
    ///
    /// # Errors
    ///
    /// Where `now` is before 1970 or `ring` cannot sign, which it can with
    /// any key that it read.
    pub fn jwt(&self, app_id: u64, now: SystemTime) -> Result<String, KeyError> {
        let seconds = now
            .duration_since(UNIX_EPOCH)
            .map_err(|_| KeyError::Rejected("the clock is before 1970".to_owned()))?
            .as_secs();
        let claims = format!(
            r#"{{"iat":{},"exp":{},"iss":"{app_id}"}}"#,
            seconds.saturating_sub(ISSUED_BEFORE.as_secs()),
            seconds.saturating_add(VALID_FOR.as_secs()),
        );
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(HEADER),
            URL_SAFE_NO_PAD.encode(claims)
        );
        let mut signature = vec![0; self.pair.public().modulus_len()];
        self.pair
            .sign(
                &RSA_PKCS1_SHA256,
                &self.random,
                signed.as_bytes(),
                &mut signature,
            )
            .map_err(|error| KeyError::Rejected(error.to_string()))?;
        Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }
}

/// The kind of a PEM block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Label {
    Pkcs1,
    Pkcs8,
}

/// The first PEM block of a private key in `text`, decoded.
fn pem_block(text: &str) -> Result<(Label, Vec<u8>), KeyError> {
    let mut lines = text.lines().map(str::trim);
    let label = loop {
        match lines.next() {
            None => return Err(KeyError::NoBlock),
            Some("-----BEGIN RSA PRIVATE KEY-----") => break Label::Pkcs1,
            Some("-----BEGIN PRIVATE KEY-----") => break Label::Pkcs8,
            Some(_) => {}
        }
    };
    let end = match label {
        Label::Pkcs1 => "-----END RSA PRIVATE KEY-----",
        Label::Pkcs8 => "-----END PRIVATE KEY-----",
    };
    let mut body = String::new();
    loop {
        match lines.next() {
            None => return Err(KeyError::NoBlock),
            Some(line) if line == end => break,
            Some(line) => body.push_str(line),
        }
    }
    let der = STANDARD.decode(body).map_err(|_| KeyError::Base64)?;
    Ok((label, der))
}
