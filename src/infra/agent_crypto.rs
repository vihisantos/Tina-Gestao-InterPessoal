//! Primitivas internas; autorização e persistência devem preceder a assinatura.
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;

pub(crate) fn generate() -> SigningKey {
    SigningKey::generate(&mut OsRng)
}

pub(crate) fn verify(public: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    VerifyingKey::from_bytes(public)
        .map(|key| {
            key.verify_strict(message, &Signature::from_bytes(signature))
                .is_ok()
        })
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
pub(crate) fn store_key(id: uuid::Uuid, key: &SigningKey) -> Result<(), keyring::Error> {
    keyring::Entry::new("Tina.AgentSigning.v1", &id.to_string())?.set_secret(key.as_bytes())
}

#[cfg(target_os = "windows")]
pub(crate) fn load_key(id: uuid::Uuid) -> Result<SigningKey, keyring::Error> {
    let secret = zeroize::Zeroizing::new(
        keyring::Entry::new("Tina.AgentSigning.v1", &id.to_string())?.get_secret()?,
    );
    let bytes = <&[u8; 32]>::try_from(secret.as_slice())
        .map_err(|_| keyring::Error::Invalid("secret".into(), "invalid length".into()))?;
    Ok(SigningKey::from_bytes(bytes))
}

/// Remove a chave do cofre (ex.: rollback de um provisionamento falho).
#[cfg(target_os = "windows")]
pub(crate) fn delete_key(id: uuid::Uuid) -> Result<(), keyring::Error> {
    keyring::Entry::new("Tina.AgentSigning.v1", &id.to_string())?.delete_credential()
}

pub(crate) fn sign(key: &SigningKey, message: &[u8]) -> [u8; 64] {
    key.sign(message).to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_modified_message_and_wrong_key() {
        let key = generate();
        let other = generate();
        let signature = sign(&key, b"tina-action-v1");
        assert!(verify(
            &key.verifying_key().to_bytes(),
            b"tina-action-v1",
            &signature
        ));
        assert!(!verify(
            &key.verifying_key().to_bytes(),
            b"modified",
            &signature
        ));
        assert!(!verify(
            &other.verifying_key().to_bytes(),
            b"tina-action-v1",
            &signature
        ));
    }

    #[test]
    fn rejects_tampered_signature_bytes() {
        let key = generate();
        let mut signature = sign(&key, b"tina-action-v1");
        signature[0] ^= 0x01;
        assert!(!verify(
            &key.verifying_key().to_bytes(),
            b"tina-action-v1",
            &signature
        ));
        signature[63] ^= 0x80;
        assert!(!verify(
            &key.verifying_key().to_bytes(),
            b"tina-action-v1",
            &signature
        ));
    }

    #[test]
    fn rejects_invalid_public_key_and_empty_message_mismatch() {
        let key = generate();
        let signature = sign(&key, b"");
        // Chave pública zerada não é um ponto Ed25519 válido para esta assinatura.
        assert!(!verify(&[0u8; 32], b"", &signature));
        // Assinatura de mensagem vazia não valida outra mensagem.
        assert!(!verify(&key.verifying_key().to_bytes(), b"x", &signature));
        assert!(verify(&key.verifying_key().to_bytes(), b"", &signature));
    }
}
