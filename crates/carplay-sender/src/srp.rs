//! The SRP-6a client side of pair-setup: 3072-bit group, g = 5, SHA-512.

use anyhow::{Result, bail};
use num_bigint::BigUint;
use sha2::{Digest, Sha512};

/// The 3072-bit prime of RFC 3526.
const N_HEX: &str = "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f14374fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7edee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf0598da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3be39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf6955817183995497cea956ae515d2261898fa051015728e5a8aaac42dad33170d04507a33a85521abdf1cba64ecfb850458dbef0a8aea71575d060c7db3970f85a6e1e4c7abf5ae8cdb0933d71e8c94e04a25619dcee3d2261ad2ee6bf12ffa06d98a0864d87602733ec86a64521f2b18177b200cbbe117577a615d6c770988c0bad946e208e24fa074e5ab3143db5bfce0fd108e4b82d120a93ad2caffffffffffffffff";
const G: u32 = 5;
const N_LEN: usize = 384;

/// What the client sends (`a_pub`, `client_proof`) and checks
/// (`server_proof`), plus the session key that pair-setup derives from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrpClient {
    pub a_pub: Vec<u8>,
    pub session_key: Vec<u8>,
    pub client_proof: Vec<u8>,
    pub server_proof: Vec<u8>,
}

fn hash(parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha512::new();
    for part in parts {
        h.update(part);
    }
    h.finalize().to_vec()
}

fn modulus() -> BigUint {
    BigUint::parse_bytes(N_HEX.as_bytes(), 16).expect("valid prime")
}

/// Runs the client computation for the private value `a` (big-endian) and
/// the server's salt and public value `b_pub`.
pub fn srp_client(
    salt: &[u8],
    a: &[u8],
    b_pub: &[u8],
    username: &str,
    password: &str,
) -> Result<SrpClient> {
    let n = modulus();
    let g = BigUint::from(G);
    let b = BigUint::from_bytes_be(b_pub);
    if (&b % &n) == BigUint::ZERO {
        bail!("SRP: server public value is 0 mod N");
    }
    let a = BigUint::from_bytes_be(a);
    let n_bytes = n.to_bytes_be();
    let g_bytes = g.to_bytes_be();

    let mut g_padded = vec![0u8; N_LEN - g_bytes.len()];
    g_padded.extend_from_slice(&g_bytes);
    let k = BigUint::from_bytes_be(&hash(&[&n_bytes, &g_padded]));

    let inner = hash(&[username.as_bytes(), b":", password.as_bytes()]);
    let x = BigUint::from_bytes_be(&hash(&[salt, &inner]));

    let a_pub = g.modpow(&a, &n).to_bytes_be();
    let b_bytes = b.to_bytes_be();
    let u = BigUint::from_bytes_be(&hash(&[&a_pub, &b_bytes]));

    let kgx = (&k * g.modpow(&x, &n)) % &n;
    let base = ((&b % &n) + &n - kgx) % &n;
    let s = base.modpow(&(&a + &u * &x), &n);
    let session_key = hash(&[&s.to_bytes_be()]);

    let hn = hash(&[&n_bytes]);
    let hg = hash(&[&g_bytes]);
    let hn_xor_hg: Vec<u8> = hn.iter().zip(&hg).map(|(p, q)| p ^ q).collect();
    let client_proof = hash(&[
        &hn_xor_hg,
        &hash(&[username.as_bytes()]),
        salt,
        &a_pub,
        &b_bytes,
        &session_key,
    ]);
    let server_proof = hash(&[&a_pub, &client_proof, &session_key]);
    Ok(SrpClient {
        a_pub,
        session_key,
        client_proof,
        server_proof,
    })
}
