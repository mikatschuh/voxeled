use hmac::{Hmac, Mac};
use rand::random;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

pub const NONCE_LEN: usize = 32;
pub const SESSION_KEY_LEN: usize = 32;
pub const HMAC_LEN: usize = 32;

type HmacSha256 = Hmac<Sha256>;

pub fn random_nonce() -> [u8; NONCE_LEN] {
    random()
}

pub fn random_session_id() -> u64 {
    random()
}

pub fn generate_keypair() -> (StaticSecret, [u8; 32]) {
    let private = StaticSecret::from(random::<[u8; 32]>());
    let public = PublicKey::from(&private);
    (private, public.to_bytes())
}

pub fn derive_session_key(
    private_key: &StaticSecret,
    remote_public_key: [u8; 32],
    client_nonce: [u8; NONCE_LEN],
    server_nonce: [u8; NONCE_LEN],
) -> [u8; SESSION_KEY_LEN] {
    let shared_secret = private_key.diffie_hellman(&PublicKey::from(remote_public_key));
    let mut hasher = Sha256::new();
    hasher.update(shared_secret.as_bytes());
    hasher.update(client_nonce);
    hasher.update(server_nonce);
    hasher.finalize().into()
}

pub fn sign(message: &[u8], session_key: &[u8; SESSION_KEY_LEN]) -> [u8; HMAC_LEN] {
    let mut mac = HmacSha256::new_from_slice(session_key).expect("HMAC accepts fixed-length key");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

pub fn verify_hmac(
    message: &[u8],
    session_key: &[u8; SESSION_KEY_LEN],
    expected: &[u8; HMAC_LEN],
) -> bool {
    let mut mac = HmacSha256::new_from_slice(session_key).expect("HMAC accepts fixed-length key");
    mac.update(message);
    mac.verify_slice(expected).is_ok()
}
