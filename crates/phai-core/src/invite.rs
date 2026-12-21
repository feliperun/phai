//! Self-contained, passphrase-encrypted activation invites (ADR-0034).
//!
//! An invite packs a Postgres URL for the member role and the actor id into a
//! single `PHAI1E-<base64url>` string. The payload is sealed with a passphrase
//! the owner chooses and shares out of band: Argon2id derives a key, and
//! XChaCha20-Poly1305 encrypts the JSON payload. The blob therefore *is* a
//! credential — treat it as a secret. See [`crate::invite::seal`] /
//! [`crate::invite::open`].

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng};
use chacha20poly1305::XChaCha20Poly1305;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Human-readable prefix marking an encrypted invite. The `E` distinguishes the
/// encrypted format; a future plaintext variant (not used today) would differ.
const TOKEN_PREFIX: &str = "PHAI1E-";

/// Binary envelope magic — guards against feeding unrelated base64 to [`open`].
const ENVELOPE_MAGIC: &[u8; 4] = b"PHV1";

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;

/// Upper bound on Argon2 cost parameters read from an untrusted envelope,
/// expressed as a multiple of the sealing defaults. Caps memory/time so a forged
/// token cannot turn activation into a memory-bomb. See [`KdfParams::validate_within_caps`].
const MAX_COST_MULTIPLE: u32 = 2;

/// The decrypted contents of an invite. `database_url` points at the member
/// role, whose grants allow reading and writing application data but not DDL
/// or role management.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Invite {
    /// Envelope/payload schema version. Currently always `1`.
    pub v: u32,
    /// Postgres connection URL for the member role.
    pub database_url: String,
    /// Audit actor for the activated machine (e.g. `esposa`).
    pub actor_id: String,
    /// Capability hint for UX. `rw` lets the holder recategorize; the real
    /// authorization is whatever the embedded Postgres role is granted.
    pub role: String,
    /// Friendly label for the target device, surfaced during activation.
    pub label: String,
}

impl Invite {
    /// Build an invite with `v` pinned to the current schema version.
    pub fn new(
        database_url: impl Into<String>,
        actor_id: impl Into<String>,
        role: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            v: 1,
            database_url: database_url.into(),
            actor_id: actor_id.into(),
            role: role.into(),
            label: label.into(),
        }
    }
}

/// Argon2id cost parameters stored in the envelope so [`open`] reproduces the
/// exact KDF without out-of-band agreement.
#[derive(Debug, Clone, Copy)]
struct KdfParams {
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
}

impl KdfParams {
    fn default_params() -> Self {
        let p = argon2::Params::DEFAULT;
        Self {
            m_cost: p.m_cost(),
            t_cost: p.t_cost(),
            p_cost: p.p_cost(),
        }
    }

    /// Reject KDF parameters lifted from an untrusted envelope before they reach
    /// [`derive`]. A forged token could otherwise set `m_cost` arbitrarily high
    /// and make Argon2 allocate gigabytes during activation (memory-bomb / DoS).
    /// The cap is a small multiple of the sealing defaults — generous enough for
    /// any honest `seal`, tight enough that a malicious value is refused fast.
    fn validate_within_caps(&self) -> Result<()> {
        let default = Self::default_params();
        let too_big = self.m_cost > default.m_cost.saturating_mul(MAX_COST_MULTIPLE)
            || self.t_cost > default.t_cost.saturating_mul(MAX_COST_MULTIPLE)
            || self.p_cost > default.p_cost.saturating_mul(MAX_COST_MULTIPLE);
        if too_big {
            bail!("convite corrompido (parâmetros Argon2 acima do limite seguro)");
        }
        Ok(())
    }

    fn derive(&self, passphrase: &[u8], salt: &[u8]) -> Result<Zeroizing<[u8; KEY_LEN]>> {
        let params = argon2::Params::new(self.m_cost, self.t_cost, self.p_cost, Some(KEY_LEN))
            .map_err(|e| anyhow::anyhow!("parâmetros Argon2 inválidos: {e}"))?;
        let argon =
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        argon
            .hash_password_into(passphrase, salt, key.as_mut_slice())
            .map_err(|e| anyhow::anyhow!("derivação Argon2 falhou: {e}"))?;
        Ok(key)
    }
}

/// Seal an invite into a `PHAI1E-…` token using `passphrase`.
pub fn seal(invite: &Invite, passphrase: &str) -> Result<String> {
    if passphrase.is_empty() {
        bail!("a senha do convite não pode ser vazia");
    }
    let plaintext = serde_json::to_vec(invite).context("serializar convite")?;
    let kdf = KdfParams::default_params();

    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    let key = kdf.derive(passphrase.as_bytes(), &salt)?;

    let cipher = XChaCha20Poly1305::new(key.as_slice().into());
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_slice())
        .map_err(|_| anyhow::anyhow!("falha ao cifrar convite"))?;

    let mut envelope =
        Vec::with_capacity(ENVELOPE_MAGIC.len() + 12 + SALT_LEN + NONCE_LEN + ciphertext.len());
    envelope.extend_from_slice(ENVELOPE_MAGIC);
    envelope.extend_from_slice(&kdf.m_cost.to_le_bytes());
    envelope.extend_from_slice(&kdf.t_cost.to_le_bytes());
    envelope.extend_from_slice(&kdf.p_cost.to_le_bytes());
    envelope.extend_from_slice(&salt);
    envelope.extend_from_slice(nonce.as_slice());
    envelope.extend_from_slice(&ciphertext);

    Ok(format!(
        "{TOKEN_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(envelope)
    ))
}

/// Open a `PHAI1E-…` token with `passphrase`. Fails on a wrong passphrase, a
/// tampered blob, or a malformed token — the three are intentionally
/// indistinguishable to the caller.
pub fn open(token: &str, passphrase: &str) -> Result<Invite> {
    let body = token
        .strip_prefix(TOKEN_PREFIX)
        .context("convite não reconhecido (prefixo PHAI1E- ausente)")?;
    let envelope = URL_SAFE_NO_PAD
        .decode(body.trim())
        .context("convite corrompido (base64 inválido)")?;

    let header_len = ENVELOPE_MAGIC.len() + 12 + SALT_LEN + NONCE_LEN;
    if envelope.len() <= header_len {
        bail!("convite corrompido (tamanho insuficiente)");
    }
    let (magic, rest) = envelope.split_at(ENVELOPE_MAGIC.len());
    if magic != ENVELOPE_MAGIC {
        bail!("convite não reconhecido (assinatura inválida)");
    }
    let (m_cost, rest) = take_u32(rest);
    let (t_cost, rest) = take_u32(rest);
    let (p_cost, rest) = take_u32(rest);
    let (salt, rest) = rest.split_at(SALT_LEN);
    let (nonce, ciphertext) = rest.split_at(NONCE_LEN);

    let kdf = KdfParams {
        m_cost,
        t_cost,
        p_cost,
    };
    // The envelope is untrusted: cap the KDF cost before deriving so a forged
    // token cannot make Argon2 allocate gigabytes during activation.
    kdf.validate_within_caps()?;
    let key = kdf.derive(passphrase.as_bytes(), salt)?;
    let cipher = XChaCha20Poly1305::new(key.as_slice().into());
    let plaintext = cipher
        .decrypt(nonce.into(), ciphertext)
        .map_err(|_| anyhow::anyhow!("senha incorreta ou convite adulterado"))?;

    let invite: Invite =
        serde_json::from_slice(&plaintext).context("convite decifrado, mas conteúdo inválido")?;
    if invite.v != 1 {
        bail!("versão de convite não suportada: {}", invite.v);
    }
    Ok(invite)
}

/// Read a little-endian `u32` off the front of `bytes`, returning the rest.
/// The caller guarantees `bytes` holds at least 4 bytes via the length check.
fn take_u32(bytes: &[u8]) -> (u32, &[u8]) {
    let (head, tail) = bytes.split_at(4);
    let value = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    (value, tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Invite {
        Invite::new(
            "postgres://phai_member:fake-pass@db.example:5432/phai",
            "esposa",
            "rw",
            "MacBook Esposa",
        )
    }

    #[test]
    fn round_trips_through_seal_and_open() {
        let token = seal(&sample(), "correct horse battery").unwrap();
        assert!(token.starts_with("PHAI1E-"));
        let opened = open(&token, "correct horse battery").unwrap();
        assert_eq!(opened, sample());
    }

    #[test]
    fn each_seal_is_unique_thanks_to_random_salt_and_nonce() {
        let a = seal(&sample(), "pw").unwrap();
        let b = seal(&sample(), "pw").unwrap();
        assert_ne!(a, b, "salt/nonce must randomize the ciphertext");
    }

    #[test]
    fn wrong_passphrase_fails() {
        let token = seal(&sample(), "right").unwrap();
        assert!(open(&token, "wrong").is_err());
    }

    #[test]
    fn tampered_ciphertext_fails() {
        let token = seal(&sample(), "pw").unwrap();
        let body = token.strip_prefix("PHAI1E-").unwrap();
        let mut bytes = URL_SAFE_NO_PAD.decode(body).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        let tampered = format!("PHAI1E-{}", URL_SAFE_NO_PAD.encode(bytes));
        assert!(open(&tampered, "pw").is_err());
    }

    #[test]
    fn rejects_foreign_or_malformed_tokens() {
        assert!(open("not-an-invite", "pw").is_err());
        assert!(open("PHAI1E-!!!notbase64!!!", "pw").is_err());
        assert!(open("PHAI1E-QUJD", "pw").is_err()); // valid base64, too short
    }

    #[test]
    fn empty_passphrase_is_rejected_on_seal() {
        assert!(seal(&sample(), "").is_err());
    }

    /// Hand-build an envelope token with arbitrary KDF cost parameters, mirroring
    /// the byte layout in [`seal`]. Used to forge malicious tokens in tests.
    fn forge_token(m_cost: u32, t_cost: u32, p_cost: u32) -> String {
        let salt = [7u8; SALT_LEN];
        let nonce = [9u8; NONCE_LEN];
        let ciphertext = [0u8; 32]; // non-empty body so the length check passes
        let mut envelope = Vec::new();
        envelope.extend_from_slice(ENVELOPE_MAGIC);
        envelope.extend_from_slice(&m_cost.to_le_bytes());
        envelope.extend_from_slice(&t_cost.to_le_bytes());
        envelope.extend_from_slice(&p_cost.to_le_bytes());
        envelope.extend_from_slice(&salt);
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&ciphertext);
        format!("{TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(envelope))
    }

    #[test]
    fn rejects_absurd_kdf_params_before_derivation() {
        // A maliciously crafted token must not be allowed to drive Argon2 into
        // allocating gigabytes of memory. The cap is enforced before `derive`,
        // so this returns promptly instead of attempting a memory-bomb.
        let token = forge_token(u32::MAX, 2, 1);
        assert!(open(&token, "pw").is_err());

        // 10× the default m_cost is also over the cap.
        let huge = KdfParams::default_params().m_cost.saturating_mul(10);
        assert!(open(&forge_token(huge, 2, 1), "pw").is_err());

        // Over-the-cap t_cost / p_cost are rejected too.
        let d = KdfParams::default_params();
        assert!(open(
            &forge_token(d.m_cost, d.t_cost.saturating_mul(10), d.p_cost),
            "pw"
        )
        .is_err());
        assert!(open(
            &forge_token(d.m_cost, d.t_cost, d.p_cost.saturating_mul(10)),
            "pw"
        )
        .is_err());
    }
}
