//! HomeKit pairing on the control channel: the sender's persistent identity,
//! the receivers it has paired with, pair-setup and pair-verify.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use airplay::{Tlv8Item, hkdf_sha512, tlv8_decode, tlv8_encode};
use anyhow::{Context, Result, anyhow, bail};
use chacha20poly1305::aead::Aead;
use chacha20poly1305::{ChaCha20Poly1305, Key, KeyInit, Nonce};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::RngCore;
use tracing::{info, warn};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::rtsp::{Connection, TLV8};
use crate::srp::srp_client;

const SETUP_CODE: &str = "3939";
const USERNAME: &str = "Pair-Setup";

mod tlv {
    pub const METHOD: u8 = 0;
    pub const IDENTIFIER: u8 = 1;
    pub const SALT: u8 = 2;
    pub const PUBLIC_KEY: u8 = 3;
    pub const PROOF: u8 = 4;
    pub const ENCRYPTED_DATA: u8 = 5;
    pub const STATE: u8 = 6;
    pub const ERROR: u8 = 7;
    pub const SIGNATURE: u8 = 10;
}

/// The sender's long-term identity.
pub struct Identity {
    pub pairing_id: String,
    pub signing_key: SigningKey,
}

impl Identity {
    pub fn ltpk(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }
}

/// A receiver the sender has paired with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receiver {
    /// The `HOST:PORT` it was reached at.
    pub address: String,
    pub identifier: Vec<u8>,
    pub ltpk: [u8; 32],
}

/// Identity and known receivers, kept in a state directory.
pub struct Store {
    dir: PathBuf,
    pub identity: Identity,
    pub receivers: Vec<Receiver>,
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    rand::thread_rng().fill_bytes(&mut out);
    out
}

fn hex32(text: &str) -> Result<[u8; 32]> {
    hex::decode(text)?
        .try_into()
        .map_err(|_| anyhow!("expected 32 bytes of hex"))
}

impl Store {
    /// Loads the state directory, creating the identity on first use.
    pub fn open(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let identity_path = dir.join("identity");
        let identity = if identity_path.exists() {
            let text = fs::read_to_string(&identity_path)?;
            let mut pairing_id = None;
            let mut ltsk = None;
            for line in text.lines() {
                match line.split_once(' ') {
                    Some(("pairing_id", v)) => pairing_id = Some(v.trim().to_owned()),
                    Some(("ltsk", v)) => ltsk = Some(hex32(v.trim())?),
                    _ => {}
                }
            }
            Identity {
                pairing_id: pairing_id.ok_or_else(|| anyhow!("identity has no pairing_id"))?,
                signing_key: SigningKey::from_bytes(
                    &ltsk.ok_or_else(|| anyhow!("identity has no ltsk"))?,
                ),
            }
        } else {
            let identity = Identity {
                pairing_id: uuid::Uuid::new_v4().to_string(),
                signing_key: SigningKey::from_bytes(&random_bytes::<32>()),
            };
            write_private(
                &identity_path,
                &format!(
                    "pairing_id {}\nltsk {}\n",
                    identity.pairing_id,
                    hex::encode(identity.signing_key.to_bytes())
                ),
            )?;
            info!(pairing_id = %identity.pairing_id, "pairing: created a new sender identity");
            identity
        };
        let mut receivers = Vec::new();
        if let Ok(text) = fs::read_to_string(dir.join("receivers")) {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let parts: Vec<&str> = line.split_whitespace().collect();
                let [address, identifier, ltpk] = parts[..] else {
                    bail!("bad receivers line {line:?}");
                };
                receivers.push(Receiver {
                    address: address.to_owned(),
                    identifier: hex::decode(identifier)?,
                    ltpk: hex32(ltpk)?,
                });
            }
        }
        Ok(Self {
            dir: dir.to_owned(),
            identity,
            receivers,
        })
    }

    pub fn paired_at(&self, address: &str) -> bool {
        self.receivers.iter().any(|r| r.address == address)
    }

    fn by_identifier(&self, identifier: &[u8]) -> Option<&Receiver> {
        self.receivers.iter().find(|r| r.identifier == identifier)
    }

    fn save(&self) -> Result<()> {
        let text: String = self
            .receivers
            .iter()
            .map(|r| {
                format!(
                    "{} {} {}\n",
                    r.address,
                    hex::encode(&r.identifier),
                    hex::encode(r.ltpk)
                )
            })
            .collect();
        write_private(&self.dir.join("receivers"), &text)
    }

    pub fn remember(&mut self, receiver: Receiver) -> Result<()> {
        self.receivers
            .retain(|r| r.address != receiver.address && r.identifier != receiver.identifier);
        self.receivers.push(receiver);
        self.save()
    }

    pub fn forget(&mut self, address: &str) -> Result<()> {
        self.receivers.retain(|r| r.address != address);
        self.save()
    }
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("writing {}", path.display()))?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn label_nonce(label: &[u8; 8]) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(label);
    nonce
}

fn seal(key: &[u8], label: &[u8; 8], plaintext: &[u8]) -> Result<Vec<u8>> {
    ChaCha20Poly1305::new(Key::from_slice(key))
        .encrypt(Nonce::from_slice(&label_nonce(label)), plaintext)
        .map_err(|_| anyhow!("sealing pairing data failed"))
}

fn open(key: &[u8], label: &[u8; 8], sealed: &[u8]) -> Result<Vec<u8>> {
    ChaCha20Poly1305::new(Key::from_slice(key))
        .decrypt(Nonce::from_slice(&label_nonce(label)), sealed)
        .map_err(|_| {
            anyhow!(
                "pairing data {} does not decrypt",
                String::from_utf8_lossy(label)
            )
        })
}

/// TLV items of a pairing response, checked for an error and the expected
/// state.
struct Tlv(Vec<Tlv8Item>);

impl Tlv {
    fn parse(data: &[u8], step: &str, state: u8) -> Result<Self> {
        let tlv = Tlv(tlv8_decode(data).with_context(|| format!("{step}: bad TLV8"))?);
        if let Some(error) = tlv.get(tlv::ERROR) {
            bail!("{step}: receiver returned error {error:02x?}");
        }
        if tlv.get(tlv::STATE) != Some(&[state][..]) {
            bail!(
                "{step}: expected state {state}, got {:?}",
                tlv.get(tlv::STATE)
            );
        }
        Ok(tlv)
    }

    fn get(&self, kind: u8) -> Option<&[u8]> {
        self.0
            .iter()
            .find(|i| i.kind == kind)
            .map(|i| i.value.as_slice())
    }

    fn need(&self, kind: u8, step: &str) -> Result<&[u8]> {
        self.get(kind)
            .ok_or_else(|| anyhow!("{step}: missing TLV type {kind}"))
    }
}

async fn post(
    conn: &mut Connection,
    path: &str,
    verify: bool,
    items: &[Tlv8Item],
) -> Result<Vec<u8>> {
    let mut headers = vec![("X-Apple-HKP", "2".to_owned())];
    if verify {
        headers.push(("X-Apple-PD", "1".to_owned()));
    }
    let response = conn
        .request("POST", path, &headers, Some(TLV8), &tlv8_encode(items))
        .await?;
    Ok(response.body)
}

fn verifying_key(bytes: &[u8]) -> Result<VerifyingKey> {
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow!("public key is not 32 bytes"))?;
    Ok(VerifyingKey::from_bytes(&bytes)?)
}

fn signature(bytes: &[u8]) -> Result<Signature> {
    let bytes: [u8; 64] = bytes
        .try_into()
        .map_err(|_| anyhow!("signature is not 64 bytes"))?;
    Ok(Signature::from_bytes(&bytes))
}

/// Runs the three pair-setup exchanges and stores the receiver.
pub async fn pair_setup(conn: &mut Connection, store: &mut Store, address: &str) -> Result<()> {
    info!("pair-setup M1: starting SRP with setup code {SETUP_CODE}");
    let body = post(
        conn,
        "/pair-setup",
        false,
        &[
            Tlv8Item::new(tlv::METHOD, [0]),
            Tlv8Item::new(tlv::STATE, [1]),
        ],
    )
    .await?;
    let m2 = Tlv::parse(&body, "pair-setup M2", 2)?;
    let salt = m2.need(tlv::SALT, "pair-setup M2")?;
    let b_pub = m2.need(tlv::PUBLIC_KEY, "pair-setup M2")?;
    info!(
        salt_len = salt.len(),
        b_len = b_pub.len(),
        "pair-setup M2: got salt and B"
    );

    let srp = srp_client(salt, &random_bytes::<64>(), b_pub, USERNAME, SETUP_CODE)?;
    let body = post(
        conn,
        "/pair-setup",
        false,
        &[
            Tlv8Item::new(tlv::STATE, [3]),
            Tlv8Item::new(tlv::PUBLIC_KEY, srp.a_pub.clone()),
            Tlv8Item::new(tlv::PROOF, srp.client_proof.clone()),
        ],
    )
    .await?;
    let m4 = Tlv::parse(&body, "pair-setup M4", 4)?;
    if m4.need(tlv::PROOF, "pair-setup M4")? != srp.server_proof.as_slice() {
        bail!("pair-setup M4: server proof does not match");
    }
    info!("pair-setup M4: server proof verified");

    let k = &srp.session_key;
    let encrypt_key = hkdf_sha512("Pair-Setup-Encrypt-Salt", k, "Pair-Setup-Encrypt-Info", 32)?;
    let x = hkdf_sha512(
        "Pair-Setup-Controller-Sign-Salt",
        k,
        "Pair-Setup-Controller-Sign-Info",
        32,
    )?;
    let identity = &store.identity;
    let ltpk = identity.ltpk();
    let mut signed = x;
    signed.extend_from_slice(identity.pairing_id.as_bytes());
    signed.extend_from_slice(&ltpk);
    let sig = identity.signing_key.sign(&signed);
    let sub = tlv8_encode(&[
        Tlv8Item::new(tlv::IDENTIFIER, identity.pairing_id.as_bytes()),
        Tlv8Item::new(tlv::PUBLIC_KEY, ltpk),
        Tlv8Item::new(tlv::SIGNATURE, sig.to_bytes()),
    ]);
    let body = post(
        conn,
        "/pair-setup",
        false,
        &[
            Tlv8Item::new(tlv::STATE, [5]),
            Tlv8Item::new(tlv::ENCRYPTED_DATA, seal(&encrypt_key, b"PS-Msg05", &sub)?),
        ],
    )
    .await?;
    let m6 = Tlv::parse(&body, "pair-setup M6", 6)?;
    let inner = open(
        &encrypt_key,
        b"PS-Msg06",
        m6.need(tlv::ENCRYPTED_DATA, "pair-setup M6")?,
    )?;
    let inner = Tlv(tlv8_decode(&inner)?);
    let identifier = inner.need(tlv::IDENTIFIER, "pair-setup M6")?.to_vec();
    let their_ltpk = inner.need(tlv::PUBLIC_KEY, "pair-setup M6")?;
    let their_sig = signature(inner.need(tlv::SIGNATURE, "pair-setup M6")?)?;
    let mut signed = hkdf_sha512(
        "Pair-Setup-Accessory-Sign-Salt",
        k,
        "Pair-Setup-Accessory-Sign-Info",
        32,
    )?;
    signed.extend_from_slice(&identifier);
    signed.extend_from_slice(their_ltpk);
    let key = verifying_key(their_ltpk)?;
    key.verify(&signed, &their_sig)
        .map_err(|_| anyhow!("pair-setup M6: receiver signature does not verify"))?;
    info!(
        receiver = %String::from_utf8_lossy(&identifier),
        "pair-setup M6: receiver signature verified, paired"
    );
    store.remember(Receiver {
        address: address.to_owned(),
        identifier,
        ltpk: key.to_bytes(),
    })
}

/// Runs pair-verify and returns the 32-byte shared secret.
pub async fn pair_verify(conn: &mut Connection, store: &Store) -> Result<[u8; 32]> {
    let secret = StaticSecret::from(random_bytes::<32>());
    let ours = PublicKey::from(&secret);
    info!("pair-verify M1: sending our X25519 key");
    let body = post(
        conn,
        "/pair-verify",
        true,
        &[
            Tlv8Item::new(tlv::PUBLIC_KEY, ours.as_bytes().to_vec()),
            Tlv8Item::new(tlv::STATE, [1]),
        ],
    )
    .await?;
    let m2 = Tlv::parse(&body, "pair-verify M2", 2)?;
    let theirs: [u8; 32] = m2
        .need(tlv::PUBLIC_KEY, "pair-verify M2")?
        .try_into()
        .map_err(|_| anyhow!("pair-verify M2: public key is not 32 bytes"))?;
    let shared = secret.diffie_hellman(&PublicKey::from(theirs)).to_bytes();
    let key = hkdf_sha512(
        "Pair-Verify-Encrypt-Salt",
        &shared,
        "Pair-Verify-Encrypt-Info",
        32,
    )?;
    let inner = open(
        &key,
        b"PV-Msg02",
        m2.need(tlv::ENCRYPTED_DATA, "pair-verify M2")?,
    )?;
    let inner = Tlv(tlv8_decode(&inner)?);
    let identifier = inner.need(tlv::IDENTIFIER, "pair-verify M2")?;
    let receiver = store.by_identifier(identifier).ok_or_else(|| {
        anyhow!(
            "pair-verify M2: receiver {} is not one we paired with",
            String::from_utf8_lossy(identifier)
        )
    })?;
    let mut signed = theirs.to_vec();
    signed.extend_from_slice(identifier);
    signed.extend_from_slice(ours.as_bytes());
    VerifyingKey::from_bytes(&receiver.ltpk)?
        .verify(
            &signed,
            &signature(inner.need(tlv::SIGNATURE, "pair-verify M2")?)?,
        )
        .map_err(|_| anyhow!("pair-verify M2: receiver signature does not verify"))?;
    info!(
        receiver = %String::from_utf8_lossy(identifier),
        "pair-verify M2: receiver signature verified"
    );

    let identity = &store.identity;
    let mut signed = ours.as_bytes().to_vec();
    signed.extend_from_slice(identity.pairing_id.as_bytes());
    signed.extend_from_slice(&theirs);
    let sub = tlv8_encode(&[
        Tlv8Item::new(tlv::IDENTIFIER, identity.pairing_id.as_bytes()),
        Tlv8Item::new(
            tlv::SIGNATURE,
            identity.signing_key.sign(&signed).to_bytes(),
        ),
    ]);
    let body = post(
        conn,
        "/pair-verify",
        true,
        &[
            Tlv8Item::new(tlv::STATE, [3]),
            Tlv8Item::new(tlv::ENCRYPTED_DATA, seal(&key, b"PV-Msg03", &sub)?),
        ],
    )
    .await?;
    Tlv::parse(&body, "pair-verify M4", 4)?;
    info!("pair-verify M4: verified");
    Ok(shared)
}

/// Pairs if needed, verifies, and returns the shared secret. A failed
/// verify with a receiver we thought was paired forgets it and pairs again
/// on the same connection.
pub async fn pair(conn: &mut Connection, store: &mut Store, address: &str) -> Result<[u8; 32]> {
    if store.paired_at(address) {
        info!(address, "pairing: receiver is known, skipping pair-setup");
        match pair_verify(conn, store).await {
            Ok(shared) => return Ok(shared),
            Err(e) => {
                warn!("pair-verify with a known receiver failed ({e:#}); pairing again");
                store.forget(address)?;
            }
        }
    }
    pair_setup(conn, store, address).await?;
    pair_verify(conn, store).await
}
