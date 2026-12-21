//! Full WebCrypto (`SubtleCrypto`) native backend and authenticated encryption helpers using `ring`.
//!
//! Keys live inside a session-owned [`CryptoKeyStore`] and are referenced from JavaScript only by
//! opaque numeric handles so non-extractable key material never crosses the JS boundary and keys
//! are dropped deterministically when the owning session closes.
//!
//! Supported algorithms (all backed by `ring`, already linked for `rustls`):
//! - `AES-GCM` (128/256-bit keys, 96-bit nonce, 128-bit auth tag, optional `additionalData`)
//! - `HMAC` (`SHA-256`, `SHA-384`, `SHA-512`)
//! - `ECDSA` (`P-256` with SHA-256, `P-384` with SHA-384; fixed-length IEEE P1363 signatures)
//! - `Ed25519` (key generation, PKCS#8/raw import & export, sign & verify)
//! - `PBKDF2` (`SHA-256`, `SHA-384`, `SHA-512` via `deriveBits` / `deriveKey`)
//! - `HKDF` (`SHA-256`, `SHA-384`, `SHA-512` via `deriveBits` / `deriveKey`)
//! - `crypto.getRandomValues` fast bulk CSPRNG (`crypto_random_bytes`)
//! - Ed25519 detached signature verification helper for signed plugins/artifacts

use crate::engine_trait::Val;
use crate::host::{base64_decode, base64_encode};
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{self, KeyPair};
use ring::{hkdf, hmac, pbkdf2};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::num::NonZeroU32;

const MAX_RANDOM_BYTES: usize = 65_536;
const MAX_KEYS_PER_SESSION: usize = 4_096;
const MAX_PBKDF2_ITERATIONS: u32 = 5_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlg {
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlg {
    fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_uppercase().as_str() {
            "SHA-256" | "SHA256" => Ok(Self::Sha256),
            "SHA-384" | "SHA384" => Ok(Self::Sha384),
            "SHA-512" | "SHA512" => Ok(Self::Sha512),
            other => Err(format!("NotSupportedError: hash algorithm '{other}' is not supported")),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "SHA-256",
            Self::Sha384 => "SHA-384",
            Self::Sha512 => "SHA-512",
        }
    }
    fn hmac_alg(self) -> hmac::Algorithm {
        match self {
            Self::Sha256 => hmac::HMAC_SHA256,
            Self::Sha384 => hmac::HMAC_SHA384,
            Self::Sha512 => hmac::HMAC_SHA512,
        }
    }
    fn pbkdf2_alg(self) -> pbkdf2::Algorithm {
        match self {
            Self::Sha256 => pbkdf2::PBKDF2_HMAC_SHA256,
            Self::Sha384 => pbkdf2::PBKDF2_HMAC_SHA384,
            Self::Sha512 => pbkdf2::PBKDF2_HMAC_SHA512,
        }
    }
    fn hkdf_alg(self) -> hkdf::Algorithm {
        match self {
            Self::Sha256 => hkdf::HKDF_SHA256,
            Self::Sha384 => hkdf::HKDF_SHA384,
            Self::Sha512 => hkdf::HKDF_SHA512,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EcCurve {
    P256,
    P384,
}

impl EcCurve {
    fn parse(name: &str) -> Result<Self, String> {
        match name.trim() {
            "P-256" => Ok(Self::P256),
            "P-384" => Ok(Self::P384),
            other => Err(format!("NotSupportedError: elliptic curve '{other}' is not supported")),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::P256 => "P-256",
            Self::P384 => "P-384",
        }
    }
    fn signing_alg(self) -> &'static signature::EcdsaSigningAlgorithm {
        match self {
            Self::P256 => &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            Self::P384 => &signature::ECDSA_P384_SHA384_FIXED_SIGNING,
        }
    }
    fn verify_alg(self) -> &'static signature::EcdsaVerificationAlgorithm {
        match self {
            Self::P256 => &signature::ECDSA_P256_SHA256_FIXED,
            Self::P384 => &signature::ECDSA_P384_SHA384_FIXED,
        }
    }
}

enum KeyMaterial {
    AesGcm(Vec<u8>),
    Hmac { hash: HashAlg, bytes: Vec<u8> },
    Pbkdf2(Vec<u8>),
    Hkdf(Vec<u8>),
    Ed25519Private(Vec<u8>),
    Ed25519Public(Vec<u8>),
    EcdsaPrivate { curve: EcCurve, pkcs8: Vec<u8> },
    EcdsaPublic { curve: EcCurve, raw: Vec<u8> },
}

struct StoredKey {
    key_type: &'static str,
    extractable: bool,
    algorithm: Value,
    usages: Vec<String>,
    material: KeyMaterial,
}

impl StoredKey {
    fn has_usage(&self, usage: &str) -> bool {
        self.usages.iter().any(|u| u == usage)
    }

    fn meta(&self, id: u32) -> Value {
        json!({
            "id": id,
            "type": self.key_type,
            "extractable": self.extractable,
            "algorithm": self.algorithm,
            "usages": self.usages,
        })
    }
}

/// Session-owned WebCrypto key store.
pub struct CryptoKeyStore {
    next_id: u32,
    keys: HashMap<u32, StoredKey>,
    rng: SystemRandom,
}

impl Default for CryptoKeyStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CryptoKeyStore {
    pub fn new() -> Self {
        Self { next_id: 1, keys: HashMap::new(), rng: SystemRandom::new() }
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    fn insert(&mut self, key: StoredKey) -> Result<Value, String> {
        if self.keys.len() >= MAX_KEYS_PER_SESSION {
            return Err("QuotaExceededError: too many live CryptoKey handles in this session".into());
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let meta = key.meta(id);
        self.keys.insert(id, key);
        Ok(meta)
    }

    fn get(&self, id: u32) -> Result<&StoredKey, String> {
        self.keys.get(&id).ok_or_else(|| "InvalidAccessError: unknown or destroyed CryptoKey handle".into())
    }

    fn fill_random(&self, buf: &mut [u8]) -> Result<(), String> {
        self.rng.fill(buf).map_err(|_| "OperationError: OS CSPRNG failed".into())
    }
}

/// Seal bytes with AES-256-GCM: returns `[12-byte random nonce][ciphertext + 16-byte tag]`.
pub fn seal_bytes(key_bytes: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    let rng = SystemRandom::new();
    let mut nonce_bytes = [0u8; aead::NONCE_LEN];
    rng.fill(&mut nonce_bytes).map_err(|_| "OperationError: OS CSPRNG failed".to_string())?;
    let unbound = UnboundKey::new(&aead::AES_256_GCM, key_bytes).map_err(|_| "OperationError: invalid AES-256 key".to_string())?;
    let key = LessSafeKey::new(unbound);
    let mut buf = plaintext.to_vec();
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce_bytes), Aad::from(aad), &mut buf)
        .map_err(|_| "OperationError: encryption failed".to_string())?;
    let mut out = Vec::with_capacity(aead::NONCE_LEN + buf.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&buf);
    Ok(out)
}

/// Open bytes produced by [`seal_bytes`].
pub fn open_bytes(key_bytes: &[u8; 32], sealed: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    if sealed.len() < aead::NONCE_LEN + aead::AES_256_GCM.tag_len() {
        return Err("OperationError: encrypted payload is truncated".to_string());
    }
    let mut nonce_bytes = [0u8; aead::NONCE_LEN];
    nonce_bytes.copy_from_slice(&sealed[..aead::NONCE_LEN]);
    let unbound = UnboundKey::new(&aead::AES_256_GCM, key_bytes).map_err(|_| "OperationError: invalid AES-256 key".to_string())?;
    let key = LessSafeKey::new(unbound);
    let mut buf = sealed[aead::NONCE_LEN..].to_vec();
    let plain = key
        .open_in_place(Nonce::assume_unique_for_key(nonce_bytes), Aad::from(aad), &mut buf)
        .map_err(|_| "OperationError: decryption failed (authentication tag mismatch)".to_string())?;
    Ok(plain.to_vec())
}

/// Derive a 32-byte key from a passphrase and salt with PBKDF2-HMAC-SHA256.
pub fn derive_key_pbkdf2(passphrase: &[u8], salt: &[u8], iterations: u32) -> Result<[u8; 32], String> {
    let iters = NonZeroU32::new(iterations).ok_or_else(|| "OperationError: PBKDF2 iterations must be >= 1".to_string())?;
    let mut out = [0u8; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, iters, salt, passphrase, &mut out);
    Ok(out)
}

/// Verify a detached Ed25519 signature against a 32-byte public key.
pub fn verify_ed25519(public_key: &[u8], message: &[u8], sig: &[u8]) -> bool {
    if public_key.len() != 32 || sig.len() != 64 {
        return false;
    }
    signature::UnparsedPublicKey::new(&signature::ED25519, public_key).verify(message, sig).is_ok()
}

fn s(args: &[Val], i: usize) -> &str {
    args.get(i).and_then(|v| v.as_str()).unwrap_or("")
}

fn num(args: &[Val], i: usize) -> f64 {
    args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn parse_json(args: &[Val], i: usize) -> Result<Value, String> {
    serde_json::from_str(s(args, i)).map_err(|e| format!("SyntaxError: invalid JSON argument: {e}"))
}

fn parse_b64(args: &[Val], i: usize) -> Result<Vec<u8>, String> {
    base64_decode(s(args, i)).ok_or_else(|| "EncodingError: invalid base64 payload".to_string())
}

fn parse_usages(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn alg_name(v: &Value) -> String {
    v.get("name").and_then(|x| x.as_str()).unwrap_or("").trim().to_ascii_uppercase()
}

fn hash_name_from_alg(v: &Value) -> Result<HashAlg, String> {
    let h = v.get("hash").ok_or_else(|| "TypeError: algorithm requires 'hash'".to_string())?;
    let name = h.as_str().or_else(|| h.get("name").and_then(|x| x.as_str())).unwrap_or("");
    HashAlg::parse(name)
}

fn b64url_encode(data: &[u8]) -> String {
    base64_encode(data).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string()
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut padded = s.replace('-', "+").replace('_', "/");
    while padded.len() % 4 != 0 {
        padded.push('=');
    }
    base64_decode(&padded)
}

fn aes_alg(bits: usize) -> Result<&'static aead::Algorithm, String> {
    match bits {
        128 => Ok(&aead::AES_128_GCM),
        256 => Ok(&aead::AES_256_GCM),
        _ => Err(format!("OperationError: AES-GCM key length {bits} is not supported (use 128 or 256)")),
    }
}

/// Dispatch `crypto_*` host operations (excluding legacy `crypto_digest`, handled in `host.rs`).
pub fn crypto_op(store: &mut CryptoKeyStore, op: &str, args: &[Val]) -> Option<Result<Val, String>> {
    Some(match op {
        "crypto_random_bytes" => {
            let n = num(args, 0);
            if !(0.0..=(MAX_RANDOM_BYTES as f64)).contains(&n) || !n.is_finite() {
                return Some(Err(format!("QuotaExceededError: getRandomValues length must be between 0 and {MAX_RANDOM_BYTES}")));
            }
            let mut buf = vec![0u8; n as usize];
            if let Err(e) = store.fill_random(&mut buf) {
                return Some(Err(e));
            }
            Ok(Val::Str(base64_encode(&buf)))
        }
        "crypto_generate_key" => generate_key(store, args),
        "crypto_import_key" => import_key(store, args),
        "crypto_export_key" => export_key(store, args),
        "crypto_sign" => sign(store, args),
        "crypto_verify" => verify(store, args),
        "crypto_encrypt" => encrypt(store, args),
        "crypto_decrypt" => decrypt(store, args),
        "crypto_derive_bits" => derive_bits(store, args),
        "crypto_destroy_key" => {
            let id = num(args, 0) as u32;
            Ok(Val::Bool(store.keys.remove(&id).is_some()))
        }
        "crypto_key_count" => Ok(Val::Num(store.keys.len() as f64)),
        "crypto_verify_ed25519" => {
            let pk = match parse_b64(args, 0) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let msg = match parse_b64(args, 1) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let sig = match parse_b64(args, 2) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            Ok(Val::Bool(verify_ed25519(&pk, &msg, &sig)))
        }
        _ => return None,
    })
}

fn generate_key(store: &mut CryptoKeyStore, args: &[Val]) -> Result<Val, String> {
    let alg = parse_json(args, 0)?;
    let extractable = args.get(1).is_some_and(|v| v.as_bool());
    let usages = parse_usages(&parse_json(args, 2)?);
    match alg_name(&alg).as_str() {
        "AES-GCM" => {
            let len_bits = alg.get("length").and_then(|x| x.as_u64()).unwrap_or(256) as usize;
            let _ = aes_alg(len_bits)?;
            let mut bytes = vec![0u8; len_bits / 8];
            store.fill_random(&mut bytes)?;
            let meta = store.insert(StoredKey {
                key_type: "secret",
                extractable,
                algorithm: json!({ "name": "AES-GCM", "length": len_bits }),
                usages,
                material: KeyMaterial::AesGcm(bytes),
            })?;
            Ok(Val::Str(meta.to_string()))
        }
        "HMAC" => {
            let hash = hash_name_from_alg(&alg)?;
            let default_bits = match hash {
                HashAlg::Sha256 => 256,
                HashAlg::Sha384 => 384,
                HashAlg::Sha512 => 512,
            };
            let len_bits = alg.get("length").and_then(|x| x.as_u64()).unwrap_or(default_bits) as usize;
            if len_bits == 0 || len_bits % 8 != 0 || len_bits > 4096 {
                return Err("OperationError: invalid HMAC key length".into());
            }
            let mut bytes = vec![0u8; len_bits / 8];
            store.fill_random(&mut bytes)?;
            let meta = store.insert(StoredKey {
                key_type: "secret",
                extractable,
                algorithm: json!({ "name": "HMAC", "hash": { "name": hash.name() }, "length": len_bits }),
                usages,
                material: KeyMaterial::Hmac { hash, bytes },
            })?;
            Ok(Val::Str(meta.to_string()))
        }
        "ED25519" => {
            let pkcs8 = signature::Ed25519KeyPair::generate_pkcs8(&store.rng)
                .map_err(|_| "OperationError: Ed25519 key generation failed".to_string())?;
            let pair = signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
                .map_err(|_| "OperationError: Ed25519 key parsing failed".to_string())?;
            let pub_bytes = pair.public_key().as_ref().to_vec();
            let priv_usages: Vec<String> = usages.iter().filter(|u| *u == "sign").cloned().collect();
            let pub_usages: Vec<String> = usages.iter().filter(|u| *u == "verify").cloned().collect();
            let priv_meta = store.insert(StoredKey {
                key_type: "private",
                extractable,
                algorithm: json!({ "name": "Ed25519" }),
                usages: priv_usages,
                material: KeyMaterial::Ed25519Private(pkcs8.as_ref().to_vec()),
            })?;
            let pub_meta = store.insert(StoredKey {
                key_type: "public",
                extractable: true,
                algorithm: json!({ "name": "Ed25519" }),
                usages: pub_usages,
                material: KeyMaterial::Ed25519Public(pub_bytes),
            })?;
            Ok(Val::Str(json!({ "privateKey": priv_meta, "publicKey": pub_meta }).to_string()))
        }
        "ECDSA" => {
            let curve = EcCurve::parse(alg.get("namedCurve").and_then(|x| x.as_str()).unwrap_or(""))?;
            let pkcs8 = signature::EcdsaKeyPair::generate_pkcs8(curve.signing_alg(), &store.rng)
                .map_err(|_| "OperationError: ECDSA key generation failed".to_string())?;
            let pair = signature::EcdsaKeyPair::from_pkcs8(curve.signing_alg(), pkcs8.as_ref(), &store.rng)
                .map_err(|_| "OperationError: ECDSA key parsing failed".to_string())?;
            let pub_bytes = pair.public_key().as_ref().to_vec();
            let priv_usages: Vec<String> = usages.iter().filter(|u| *u == "sign").cloned().collect();
            let pub_usages: Vec<String> = usages.iter().filter(|u| *u == "verify").cloned().collect();
            let desc = json!({ "name": "ECDSA", "namedCurve": curve.name() });
            let priv_meta = store.insert(StoredKey {
                key_type: "private",
                extractable,
                algorithm: desc.clone(),
                usages: priv_usages,
                material: KeyMaterial::EcdsaPrivate { curve, pkcs8: pkcs8.as_ref().to_vec() },
            })?;
            let pub_meta = store.insert(StoredKey {
                key_type: "public",
                extractable: true,
                algorithm: desc,
                usages: pub_usages,
                material: KeyMaterial::EcdsaPublic { curve, raw: pub_bytes },
            })?;
            Ok(Val::Str(json!({ "privateKey": priv_meta, "publicKey": pub_meta }).to_string()))
        }
        other => Err(format!("NotSupportedError: generateKey algorithm '{other}' is not supported")),
    }
}

fn import_key(store: &mut CryptoKeyStore, args: &[Val]) -> Result<Val, String> {
    let format = s(args, 0).trim().to_ascii_lowercase();
    let key_data = parse_b64(args, 1)?;
    let alg = parse_json(args, 2)?;
    let extractable = args.get(3).is_some_and(|v| v.as_bool());
    let usages = parse_usages(&parse_json(args, 4)?);
    let stored = match (alg_name(&alg).as_str(), format.as_str()) {
        ("AES-GCM", "raw") => {
            let bits = key_data.len() * 8;
            let _ = aes_alg(bits)?;
            StoredKey {
                key_type: "secret",
                extractable,
                algorithm: json!({ "name": "AES-GCM", "length": bits }),
                usages,
                material: KeyMaterial::AesGcm(key_data),
            }
        }
        ("AES-GCM", "jwk") => {
            let jwk: Value = serde_json::from_slice(&key_data).map_err(|e| format!("DataError: invalid JWK: {e}"))?;
            let raw = b64url_decode(jwk.get("k").and_then(|x| x.as_str()).unwrap_or("")).ok_or("DataError: JWK missing 'k'")?;
            let bits = raw.len() * 8;
            let _ = aes_alg(bits)?;
            StoredKey {
                key_type: "secret",
                extractable,
                algorithm: json!({ "name": "AES-GCM", "length": bits }),
                usages,
                material: KeyMaterial::AesGcm(raw),
            }
        }
        ("HMAC", "raw") => {
            let hash = hash_name_from_alg(&alg)?;
            let bits = key_data.len() * 8;
            StoredKey {
                key_type: "secret",
                extractable,
                algorithm: json!({ "name": "HMAC", "hash": { "name": hash.name() }, "length": bits }),
                usages,
                material: KeyMaterial::Hmac { hash, bytes: key_data },
            }
        }
        ("HMAC", "jwk") => {
            let hash = hash_name_from_alg(&alg)?;
            let jwk: Value = serde_json::from_slice(&key_data).map_err(|e| format!("DataError: invalid JWK: {e}"))?;
            let raw = b64url_decode(jwk.get("k").and_then(|x| x.as_str()).unwrap_or("")).ok_or("DataError: JWK missing 'k'")?;
            let bits = raw.len() * 8;
            StoredKey {
                key_type: "secret",
                extractable,
                algorithm: json!({ "name": "HMAC", "hash": { "name": hash.name() }, "length": bits }),
                usages,
                material: KeyMaterial::Hmac { hash, bytes: raw },
            }
        }
        ("PBKDF2", "raw") => StoredKey {
            key_type: "secret",
            extractable: false,
            algorithm: json!({ "name": "PBKDF2" }),
            usages,
            material: KeyMaterial::Pbkdf2(key_data),
        },
        ("HKDF", "raw") => StoredKey {
            key_type: "secret",
            extractable: false,
            algorithm: json!({ "name": "HKDF" }),
            usages,
            material: KeyMaterial::Hkdf(key_data),
        },
        ("ED25519", "pkcs8") => {
            signature::Ed25519KeyPair::from_pkcs8(&key_data).map_err(|_| "DataError: invalid Ed25519 PKCS#8 key".to_string())?;
            StoredKey {
                key_type: "private",
                extractable,
                algorithm: json!({ "name": "Ed25519" }),
                usages,
                material: KeyMaterial::Ed25519Private(key_data),
            }
        }
        ("ED25519", "raw") => {
            if key_data.len() != 32 {
                return Err("DataError: Ed25519 raw public key must be 32 bytes".into());
            }
            StoredKey {
                key_type: "public",
                extractable,
                algorithm: json!({ "name": "Ed25519" }),
                usages,
                material: KeyMaterial::Ed25519Public(key_data),
            }
        }
        ("ECDSA", "pkcs8") => {
            let curve = EcCurve::parse(alg.get("namedCurve").and_then(|x| x.as_str()).unwrap_or(""))?;
            signature::EcdsaKeyPair::from_pkcs8(curve.signing_alg(), &key_data, &store.rng)
                .map_err(|_| "DataError: invalid ECDSA PKCS#8 key".to_string())?;
            StoredKey {
                key_type: "private",
                extractable,
                algorithm: json!({ "name": "ECDSA", "namedCurve": curve.name() }),
                usages,
                material: KeyMaterial::EcdsaPrivate { curve, pkcs8: key_data },
            }
        }
        ("ECDSA", "raw") => {
            let curve = EcCurve::parse(alg.get("namedCurve").and_then(|x| x.as_str()).unwrap_or(""))?;
            StoredKey {
                key_type: "public",
                extractable,
                algorithm: json!({ "name": "ECDSA", "namedCurve": curve.name() }),
                usages,
                material: KeyMaterial::EcdsaPublic { curve, raw: key_data },
            }
        }
        (a, f) => return Err(format!("NotSupportedError: importKey({f}, {a}) is not supported")),
    };
    Ok(Val::Str(store.insert(stored)?.to_string()))
}

fn export_key(store: &CryptoKeyStore, args: &[Val]) -> Result<Val, String> {
    let format = s(args, 0).trim().to_ascii_lowercase();
    let key = store.get(num(args, 1) as u32)?;
    if !key.extractable {
        return Err("InvalidAccessError: key is not extractable".into());
    }
    match (&key.material, format.as_str()) {
        (KeyMaterial::AesGcm(b), "raw") | (KeyMaterial::Hmac { bytes: b, .. }, "raw") | (KeyMaterial::Ed25519Public(b), "raw") | (KeyMaterial::EcdsaPublic { raw: b, .. }, "raw") => {
            Ok(Val::Str(json!({ "kind": "bytes", "data": base64_encode(b) }).to_string()))
        }
        (KeyMaterial::Ed25519Private(b), "pkcs8") | (KeyMaterial::EcdsaPrivate { pkcs8: b, .. }, "pkcs8") => {
            Ok(Val::Str(json!({ "kind": "bytes", "data": base64_encode(b) }).to_string()))
        }
        (KeyMaterial::AesGcm(b), "jwk") => {
            let alg = if b.len() == 16 { "A128GCM" } else { "A256GCM" };
            Ok(Val::Str(json!({ "kind": "jwk", "data": { "kty": "oct", "alg": alg, "k": b64url_encode(b), "ext": key.extractable, "key_ops": key.usages } }).to_string()))
        }
        (KeyMaterial::Hmac { hash, bytes }, "jwk") => {
            let alg = match hash {
                HashAlg::Sha256 => "HS256",
                HashAlg::Sha384 => "HS384",
                HashAlg::Sha512 => "HS512",
            };
            Ok(Val::Str(json!({ "kind": "jwk", "data": { "kty": "oct", "alg": alg, "k": b64url_encode(bytes), "ext": key.extractable, "key_ops": key.usages } }).to_string()))
        }
        (_, f) => Err(format!("NotSupportedError: exportKey({f}) is not supported for this key type")),
    }
}

fn sign(store: &CryptoKeyStore, args: &[Val]) -> Result<Val, String> {
    let key = store.get(num(args, 1) as u32)?;
    if !key.has_usage("sign") {
        return Err("InvalidAccessError: key does not support 'sign'".into());
    }
    let data = parse_b64(args, 2)?;
    let sig = match &key.material {
        KeyMaterial::Hmac { hash, bytes } => {
            let k = hmac::Key::new(hash.hmac_alg(), bytes);
            hmac::sign(&k, &data).as_ref().to_vec()
        }
        KeyMaterial::Ed25519Private(pkcs8) => {
            let pair = signature::Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|_| "OperationError: invalid Ed25519 key".to_string())?;
            pair.sign(&data).as_ref().to_vec()
        }
        KeyMaterial::EcdsaPrivate { curve, pkcs8 } => {
            let pair = signature::EcdsaKeyPair::from_pkcs8(curve.signing_alg(), pkcs8, &store.rng)
                .map_err(|_| "OperationError: invalid ECDSA key".to_string())?;
            pair.sign(&store.rng, &data).map_err(|_| "OperationError: ECDSA sign failed".to_string())?.as_ref().to_vec()
        }
        _ => return Err("InvalidAccessError: key cannot be used for signing".into()),
    };
    Ok(Val::Str(base64_encode(&sig)))
}

fn verify(store: &CryptoKeyStore, args: &[Val]) -> Result<Val, String> {
    let key = store.get(num(args, 1) as u32)?;
    if !key.has_usage("verify") {
        return Err("InvalidAccessError: key does not support 'verify'".into());
    }
    let sig = parse_b64(args, 2)?;
    let data = parse_b64(args, 3)?;
    let ok = match &key.material {
        KeyMaterial::Hmac { hash, bytes } => {
            let k = hmac::Key::new(hash.hmac_alg(), bytes);
            hmac::verify(&k, &data, &sig).is_ok()
        }
        KeyMaterial::Ed25519Public(raw) => verify_ed25519(raw, &data, &sig),
        KeyMaterial::EcdsaPublic { curve, raw } => {
            signature::UnparsedPublicKey::new(curve.verify_alg(), raw).verify(&data, &sig).is_ok()
        }
        _ => return Err("InvalidAccessError: key cannot be used for verification".into()),
    };
    Ok(Val::Bool(ok))
}

fn encrypt(store: &CryptoKeyStore, args: &[Val]) -> Result<Val, String> {
    let alg = parse_json(args, 0)?;
    let key = store.get(num(args, 1) as u32)?;
    if !key.has_usage("encrypt") && !key.has_usage("wrapKey") {
        return Err("InvalidAccessError: key does not support 'encrypt'".into());
    }
    let data = parse_b64(args, 2)?;
    if alg_name(&alg) != "AES-GCM" {
        return Err("NotSupportedError: only AES-GCM encryption is supported".into());
    }
    let KeyMaterial::AesGcm(raw_key) = &key.material else {
        return Err("InvalidAccessError: key is not an AES-GCM key".into());
    };
    let iv = b64_field(&alg, "iv")?;
    if iv.len() != aead::NONCE_LEN {
        return Err(format!("OperationError: AES-GCM iv must be {} bytes (got {})", aead::NONCE_LEN, iv.len()));
    }
    let aad = opt_b64_field(&alg, "additionalData")?;
    if let Some(tag_len) = alg.get("tagLength").and_then(|x| x.as_u64()) {
        if tag_len != 128 {
            return Err("NotSupportedError: only 128-bit AES-GCM tagLength is supported".into());
        }
    }
    let mut nonce = [0u8; aead::NONCE_LEN];
    nonce.copy_from_slice(&iv);
    let unbound = UnboundKey::new(aes_alg(raw_key.len() * 8)?, raw_key).map_err(|_| "OperationError: invalid key".to_string())?;
    let aead_key = LessSafeKey::new(unbound);
    let mut buf = data;
    aead_key
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad.as_slice()), &mut buf)
        .map_err(|_| "OperationError: AES-GCM encryption failed".to_string())?;
    Ok(Val::Str(base64_encode(&buf)))
}

fn decrypt(store: &CryptoKeyStore, args: &[Val]) -> Result<Val, String> {
    let alg = parse_json(args, 0)?;
    let key = store.get(num(args, 1) as u32)?;
    if !key.has_usage("decrypt") && !key.has_usage("unwrapKey") {
        return Err("InvalidAccessError: key does not support 'decrypt'".into());
    }
    let data = parse_b64(args, 2)?;
    if alg_name(&alg) != "AES-GCM" {
        return Err("NotSupportedError: only AES-GCM decryption is supported".into());
    }
    let KeyMaterial::AesGcm(raw_key) = &key.material else {
        return Err("InvalidAccessError: key is not an AES-GCM key".into());
    };
    let iv = b64_field(&alg, "iv")?;
    if iv.len() != aead::NONCE_LEN {
        return Err(format!("OperationError: AES-GCM iv must be {} bytes (got {})", aead::NONCE_LEN, iv.len()));
    }
    let aad = opt_b64_field(&alg, "additionalData")?;
    let mut nonce = [0u8; aead::NONCE_LEN];
    nonce.copy_from_slice(&iv);
    let aead_alg = aes_alg(raw_key.len() * 8)?;
    if data.len() < aead_alg.tag_len() {
        return Err("OperationError: ciphertext is shorter than authentication tag".into());
    }
    let unbound = UnboundKey::new(aead_alg, raw_key).map_err(|_| "OperationError: invalid key".to_string())?;
    let aead_key = LessSafeKey::new(unbound);
    let mut buf = data;
    let plain = aead_key
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(aad.as_slice()), &mut buf)
        .map_err(|_| "OperationError: decryption failed".to_string())?;
    Ok(Val::Str(base64_encode(plain)))
}

struct HkdfLen(usize);
impl hkdf::KeyType for HkdfLen {
    fn len(&self) -> usize {
        self.0
    }
}

fn derive_bits(store: &CryptoKeyStore, args: &[Val]) -> Result<Val, String> {
    let alg = parse_json(args, 0)?;
    let key = store.get(num(args, 1) as u32)?;
    if !key.has_usage("deriveBits") && !key.has_usage("deriveKey") {
        return Err("InvalidAccessError: key does not support 'deriveBits'".into());
    }
    let length_bits = num(args, 2) as usize;
    if length_bits == 0 || length_bits % 8 != 0 || length_bits > 65_536 {
        return Err("OperationError: deriveBits length must be a positive multiple of 8 (<= 65536)".into());
    }
    let byte_len = length_bits / 8;
    match (&key.material, alg_name(&alg).as_str()) {
        (KeyMaterial::Pbkdf2(secret), "PBKDF2") => {
            let hash = hash_name_from_alg(&alg)?;
            let salt = b64_field(&alg, "salt")?;
            let iters = alg.get("iterations").and_then(|x| x.as_u64()).unwrap_or(0);
            if iters == 0 || iters > MAX_PBKDF2_ITERATIONS as u64 {
                return Err(format!("OperationError: PBKDF2 iterations must be 1..={MAX_PBKDF2_ITERATIONS}"));
            }
            let mut out = vec![0u8; byte_len];
            pbkdf2::derive(hash.pbkdf2_alg(), NonZeroU32::new(iters as u32).unwrap(), &salt, secret, &mut out);
            Ok(Val::Str(base64_encode(&out)))
        }
        (KeyMaterial::Hkdf(ikm), "HKDF") => {
            let hash = hash_name_from_alg(&alg)?;
            let salt = opt_b64_field(&alg, "salt")?;
            let info = opt_b64_field(&alg, "info")?;
            let prk = hkdf::Salt::new(hash.hkdf_alg(), &salt).extract(ikm);
            let info_slice = [info.as_slice()];
            let okm = prk
                .expand(&info_slice, HkdfLen(byte_len))
                .map_err(|_| "OperationError: HKDF output length exceeds maximum".to_string())?;
            let mut out = vec![0u8; byte_len];
            okm.fill(&mut out).map_err(|_| "OperationError: HKDF expand failed".to_string())?;
            Ok(Val::Str(base64_encode(&out)))
        }
        _ => Err("NotSupportedError: deriveBits algorithm/key combination is not supported".into()),
    }
}

fn b64_field(v: &Value, field: &str) -> Result<Vec<u8>, String> {
    let text = v.get(field).and_then(|x| x.as_str()).ok_or_else(|| format!("TypeError: missing '{field}'"))?;
    base64_decode(text).ok_or_else(|| format!("EncodingError: invalid base64 for '{field}'"))
}

fn opt_b64_field(v: &Value, field: &str) -> Result<Vec<u8>, String> {
    match v.get(field).and_then(|x| x.as_str()) {
        Some(t) if !t.is_empty() => base64_decode(t).ok_or_else(|| format!("EncodingError: invalid base64 for '{field}'")),
        _ => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_roundtrip_and_tamper_detection() {
        let key = derive_key_pbkdf2(b"secret-passphrase", b"unique-salt-1234", 10_000).unwrap();
        let sealed = seal_bytes(&key, b"hello native rendrix", b"ctx-v1").unwrap();
        assert_eq!(open_bytes(&key, &sealed, b"ctx-v1").unwrap(), b"hello native rendrix");
        assert!(open_bytes(&key, &sealed, b"wrong-aad").is_err());
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(open_bytes(&key, &tampered, b"ctx-v1").is_err());
    }

    #[test]
    fn ed25519_sign_verify_and_extractable_guard() {
        let mut store = CryptoKeyStore::new();
        let gen = crypto_op(&mut store, "crypto_generate_key", &[
            Val::Str(r#"{"name":"Ed25519"}"#.into()),
            Val::Bool(false),
            Val::Str(r#"["sign","verify"]"#.into()),
        ]).unwrap().unwrap();
        let pair: Value = serde_json::from_str(gen.as_str().unwrap()).unwrap();
        let priv_id = pair["privateKey"]["id"].as_u64().unwrap() as f64;
        let pub_id = pair["publicKey"]["id"].as_u64().unwrap() as f64;
        assert!(crypto_op(&mut store, "crypto_export_key", &[Val::Str("pkcs8".into()), Val::Num(priv_id)]).unwrap().is_err());
        let msg = base64_encode(b"plugin-payload");
        let sig = crypto_op(&mut store, "crypto_sign", &[Val::Str("{}".into()), Val::Num(priv_id), Val::Str(msg.clone())]).unwrap().unwrap();
        let ok = crypto_op(&mut store, "crypto_verify", &[Val::Str("{}".into()), Val::Num(pub_id), sig.clone(), Val::Str(msg)]).unwrap().unwrap();
        assert_eq!(ok, Val::Bool(true));
        let bad = crypto_op(&mut store, "crypto_verify", &[Val::Str("{}".into()), Val::Num(pub_id), sig, Val::Str(base64_encode(b"tampered"))]).unwrap().unwrap();
        assert_eq!(bad, Val::Bool(false));
    }

    #[test]
    fn aes_gcm_hmac_and_pbkdf2_work() {
        let mut store = CryptoKeyStore::new();
        let k = crypto_op(&mut store, "crypto_generate_key", &[
            Val::Str(r#"{"name":"AES-GCM","length":256}"#.into()),
            Val::Bool(true),
            Val::Str(r#"["encrypt","decrypt"]"#.into()),
        ]).unwrap().unwrap();
        let id = serde_json::from_str::<Value>(k.as_str().unwrap()).unwrap()["id"].as_u64().unwrap() as f64;
        let iv = base64_encode(&[7u8; 12]);
        let pt = base64_encode(b"top secret");
        let alg = json!({ "name": "AES-GCM", "iv": iv, "additionalData": base64_encode(b"meta") }).to_string();
        let ct = crypto_op(&mut store, "crypto_encrypt", &[Val::Str(alg.clone()), Val::Num(id), Val::Str(pt.clone())]).unwrap().unwrap();
        let out = crypto_op(&mut store, "crypto_decrypt", &[Val::Str(alg), Val::Num(id), ct]).unwrap().unwrap();
        assert_eq!(out, Val::Str(pt));

        let hk = crypto_op(&mut store, "crypto_import_key", &[
            Val::Str("raw".into()),
            Val::Str(base64_encode(b"password")),
            Val::Str(r#"{"name":"PBKDF2"}"#.into()),
            Val::Bool(false),
            Val::Str(r#"["deriveBits"]"#.into()),
        ]).unwrap().unwrap();
        let hid = serde_json::from_str::<Value>(hk.as_str().unwrap()).unwrap()["id"].as_u64().unwrap() as f64;
        let d_alg = json!({ "name": "PBKDF2", "hash": "SHA-256", "salt": base64_encode(b"salt"), "iterations": 1000 }).to_string();
        let derived = crypto_op(&mut store, "crypto_derive_bits", &[Val::Str(d_alg), Val::Num(hid), Val::Num(256.0)]).unwrap().unwrap();
        assert_eq!(base64_decode(derived.as_str().unwrap()).unwrap().len(), 32);
    }
}
