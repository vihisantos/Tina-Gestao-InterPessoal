//! Conta local do proprietário, tela de portão e kit de recuperação.
//!
//! A senha mestra é um hash Argon2id (`owner_accounts`, migration 007) e a
//! chave aleatória de 256 bits do cofre do Windows tem duas cópias cifradas
//! AES-256-GCM/Argon2id no banco: uma derivada da senha
//! (`owner_key_recovery`, migration 008) e outra derivada da chave de
//! recuperação do kit (`owner_recovery_kit`, migration 044). A chave de
//! recuperação em si nunca é persistida, só o hash Argon2id dela; ela é
//! devolvida uma única vez ao frontend no primeiro acesso, numa recuperação
//! bem-sucedida e numa regeneração.
//!
//! Honestidade de escopo: o SQLite ainda NÃO é criptografado por essa chave.
//! Senha e kit são travas do aplicativo e protegem a chave do cofre. Por isso
//! o reset sem chave preserva os dados hoje; quando houver criptografia em
//! repouso, reset sem a chave significará perda dos dados cifrados.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use rand::{rngs::OsRng, RngCore};
use sqlx::SqlitePool;

use crate::core::key_recovery::{self, WrappedKey};
use crate::error::{Result, TinaError};

/// Estado público da conta retornado à interface, sem nenhum segredo.
#[derive(Debug, Clone)]
pub struct OwnerAccountStatus {
    /// Se a conta inicial já foi criada.
    pub configured: bool,
    /// Se existe sessão local válida.
    pub unlocked: bool,
    /// Nome de exibição do proprietário, se cadastrado.
    pub display_name: Option<String>,
    /// Instante (epoch, segundos) até o qual a senha está bloqueada, se
    /// houver bloqueio vigente.
    pub locked_until: Option<i64>,
    /// Tentativas de senha restantes antes do bloqueio, se configurado.
    pub attempts_remaining: Option<u32>,
    /// Se existe kit de recuperação configurado para esta conta.
    pub recovery_configured: bool,
    /// Instante (epoch, segundos) até o qual a recuperação está bloqueada.
    pub recovery_locked_until: Option<i64>,
    /// Tentativas de recuperação restantes antes do bloqueio, se houver kit.
    pub recovery_attempts_remaining: Option<u32>,
}

/// Erro estruturado e humanizado da tela de portão.
///
/// Atravessa o IPC como objeto (`code`, `message`, `attemptsRemaining`,
/// `lockedUntil`) para a interface mostrar contagem regressiva e tentativas
/// restantes sem interpretar texto. A mensagem é sempre pt-BR, sem jargão e
/// sem detalhe interno; nenhum campo carrega segredo.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerAuthError {
    /// Código estável para a interface: `not_configured`, `wrong_password`,
    /// `locked`, `wrong_recovery_key`, `recovery_not_configured`,
    /// `weak_password` (senha nova fora de 12 a 256 caracteres),
    /// `same_password` (senha nova igual à atual na troca),
    /// `locked_session` (troca de senha ou regeneração da chave sem sessão
    /// desbloqueada), `vault_unavailable` ou `internal`.
    pub code: String,
    /// Mensagem humana em pt-BR pronta para exibição.
    pub message: String,
    /// Tentativas restantes antes do bloqueio, quando aplicável.
    pub attempts_remaining: Option<u32>,
    /// Fim do bloqueio vigente (epoch, segundos), quando aplicável.
    pub locked_until: Option<i64>,
}

impl OwnerAuthError {
    fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            attempts_remaining: None,
            locked_until: None,
        }
    }

    fn internal() -> Self {
        Self::new(
            "internal",
            "Algo não deu certo por aqui. Tente novamente em instantes.",
        )
    }

    fn locked(locked_until: i64) -> Self {
        Self {
            code: "locked".into(),
            message: "Muitas tentativas seguidas. Aguarde a contagem terminar para tentar de novo."
                .into(),
            attempts_remaining: Some(0),
            locked_until: Some(locked_until),
        }
    }
}

impl std::fmt::Display for OwnerAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OwnerAuthError {}

impl From<TinaError> for OwnerAuthError {
    fn from(_: TinaError) -> Self {
        // Detalhe interno nunca atravessa: o portão só mostra texto humano.
        Self::internal()
    }
}

impl From<sqlx::Error> for OwnerAuthError {
    fn from(_: sqlx::Error) -> Self {
        Self::internal()
    }
}

/// Resultado do reset de acesso sem chave.
#[derive(Debug, Clone)]
pub struct OwnerResetOutcome {
    /// Caminho do backup automático verificado feito antes do reset.
    pub backup_path: PathBuf,
}

/// Guarda apenas uma sessão em memória; não é uma credencial persistente.
#[derive(Debug, Default)]
pub struct OwnerAccess {
    session: Mutex<Session>,
    setup_guard: tokio::sync::Mutex<()>,
}

#[derive(Debug, Default)]
struct Session {
    unlocked: bool,
    expires_at: Option<Instant>,
}

fn password_hash(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| TinaError::Auth("falha ao proteger senha".into()))
}

fn password_matches(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored).ok().is_some_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

fn validate_password(password: &str) -> Result<()> {
    if password.chars().count() < 12 || password.chars().count() > 256 {
        return Err(TinaError::Validation(
            "Sua senha precisa ter entre 12 e 256 caracteres.".into(),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Chave de recuperação do kit
// ---------------------------------------------------------------------------

/// Alfabeto Crockford base32: sem I, L, O e U, para leitura e digitação
/// sem ambiguidade. 32 símbolos = 5 bits por caractere.
const RECOVERY_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 8 grupos de 4 = 32 caracteres = 160 bits de entropia.
const RECOVERY_GROUPS: usize = 8;
const RECOVERY_GROUP_LEN: usize = 4;

/// Gera uma chave de recuperação nova, legível em grupos (`XXXX-XXXX-...`).
fn generate_recovery_key() -> String {
    let total = RECOVERY_GROUPS * RECOVERY_GROUP_LEN;
    let mut bytes = [0u8; 20]; // 160 bits
    OsRng.fill_bytes(&mut bytes);
    let mut compact = String::with_capacity(total);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 && compact.len() < total {
            bits -= 5;
            let index = ((buffer >> bits) & 0x1f) as usize;
            compact.push(RECOVERY_ALPHABET[index] as char);
        }
    }
    bytes.fill(0);
    group_recovery_key(&compact)
}

fn group_recovery_key(compact: &str) -> String {
    compact
        .as_bytes()
        .chunks(RECOVERY_GROUP_LEN)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("-")
}

/// Normaliza o que a pessoa digitou (caixa, hífens, espaços e as trocas
/// clássicas O→0 e I/L→1) para a forma compacta canônica de 32 caracteres.
/// `None` quando não tem forma de chave de recuperação.
fn normalize_recovery_key(input: &str) -> Option<String> {
    let mut compact = String::with_capacity(RECOVERY_GROUPS * RECOVERY_GROUP_LEN);
    for ch in input.chars() {
        if ch.is_whitespace() || ch == '-' {
            continue;
        }
        let upper = ch.to_ascii_uppercase();
        let mapped = match upper {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        };
        if !RECOVERY_ALPHABET.contains(&(mapped as u8)) {
            return None;
        }
        compact.push(mapped);
    }
    if compact.len() == RECOVERY_GROUPS * RECOVERY_GROUP_LEN {
        Some(compact)
    } else {
        None
    }
}

/// Material do kit pronto para gravar: hash da chave + cópia cifrada da
/// chave do cofre derivada dela. A chave legível volta uma única vez.
struct RecoveryKitMaterial {
    display_key: String,
    key_hash: String,
    wrapped: WrappedKey,
}

fn build_recovery_kit(installation_id: &str, raw_key: &[u8; 32]) -> Result<RecoveryKitMaterial> {
    let display_key = generate_recovery_key();
    let compact = normalize_recovery_key(&display_key)
        .ok_or_else(|| TinaError::Auth("falha ao gerar chave de recuperação".into()))?;
    let key_hash = password_hash(&compact)?;
    let wrapped = key_recovery::wrap(&compact, installation_id, raw_key)?;
    Ok(RecoveryKitMaterial {
        display_key,
        key_hash,
        wrapped,
    })
}

async fn upsert_recovery_kit(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    installation_id: &str,
    kit: &RecoveryKitMaterial,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO owner_recovery_kit \
         (installation_id, recovery_key_hash, salt, nonce, ciphertext, failed_attempts, locked_until) \
         VALUES (?, ?, ?, ?, ?, 0, 0) \
         ON CONFLICT(installation_id) DO UPDATE SET \
           recovery_key_hash = excluded.recovery_key_hash, \
           salt = excluded.salt, nonce = excluded.nonce, ciphertext = excluded.ciphertext, \
           failed_attempts = 0, locked_until = 0, updated_at = datetime('now')",
    )
    .bind(installation_id)
    .bind(&kit.key_hash)
    .bind(&kit.wrapped.salt)
    .bind(&kit.wrapped.nonce)
    .bind(&kit.wrapped.ciphertext)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Registra evento de auditoria do acesso do proprietário na trilha
/// organizacional existente (append-only, migration 009), sem segredo.
async fn record_owner_audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    installation_id: &str,
    action: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO organizational_audit_events \
         (id, installation_id, entity_type, entity_id, action, outcome) \
         VALUES (?, ?, 'owner_account', ?, ?, 'success')",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(installation_id)
    .bind(installation_id)
    .bind(action)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Cofre do Windows
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn vault_entry(installation_id: &str) -> Result<keyring::Entry> {
    keyring::Entry::new("Tina/owner/database-key/v1", installation_id)
        .map_err(|_| TinaError::Auth("não foi possível acessar o cofre do Windows".into()))
}

fn store_database_key(installation_id: &str, key: &str) -> Result<()> {
    #[cfg(windows)]
    {
        vault_entry(installation_id)?
            .set_password(key)
            .map_err(|_| {
                TinaError::Auth("não foi possível salvar a chave no cofre do Windows".into())
            })
    }
    #[cfg(not(windows))]
    {
        let _ = (installation_id, key);
        Err(TinaError::Auth(
            "primeiro acesso disponível no Windows".into(),
        ))
    }
}

fn vault_key_available(installation_id: &str) -> Result<bool> {
    #[cfg(windows)]
    {
        let secret = vault_entry(installation_id)?.get_password().map_err(|_| {
            TinaError::Auth(
                "chave do proprietário ausente ou inacessível no cofre do Windows".into(),
            )
        })?;
        Ok(secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_hexdigit()))
    }
    #[cfg(not(windows))]
    {
        let _ = installation_id;
        Err(TinaError::Auth(
            "cofre do Windows não disponível neste sistema".into(),
        ))
    }
}

/// Apaga a entrada do cofre (cadastro incompleto ou reset de acesso).
/// Ausência da entrada não é erro; indisponibilidade do cofre também não
/// bloqueia o reset, porque um novo cadastro sobrescreve a entrada.
fn delete_database_key(installation_id: &str) {
    #[cfg(windows)]
    {
        if let Ok(entry) = vault_entry(installation_id) {
            let _ = entry.delete_credential();
        }
    }
    #[cfg(not(windows))]
    let _ = installation_id;
}

#[cfg(windows)]
fn vault_missing(installation_id: &str) -> Result<bool> {
    match vault_entry(installation_id)?.get_password() {
        Ok(value) if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(false),
        Ok(_) => Err(TinaError::Auth("chave presente no cofre inválida".into())),
        Err(keyring::Error::NoEntry) => Ok(true),
        Err(_) => Err(TinaError::Auth("cofre Windows indisponível".into())),
    }
}

#[cfg(not(windows))]
fn vault_missing(_installation_id: &str) -> Result<bool> {
    Err(TinaError::Auth("cofre Windows indisponível".into()))
}

fn key_to_hex(raw: &[u8; 32]) -> String {
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

async fn restore_from_backup(
    pool: &SqlitePool,
    installation_id: &str,
    password: &str,
) -> Result<()> {
    let item: Option<(Vec<u8>, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT salt, nonce, ciphertext FROM owner_key_recovery WHERE installation_id = ?",
    )
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    let (salt, nonce, ciphertext) =
        item.ok_or_else(|| TinaError::Auth("chave ausente e backup indisponível".into()))?;
    let encrypted = WrappedKey {
        salt,
        nonce,
        ciphertext,
    };
    let mut original = key_recovery::unwrap(password, installation_id, &encrypted)?;
    let secret = key_to_hex(&original);
    original.fill(0);
    store_database_key(installation_id, &secret)?;
    if !vault_key_available(installation_id)? {
        return Err(TinaError::Auth("chave restaurada não verificada".into()));
    }
    Ok(())
}

async fn ensure_backup(pool: &SqlitePool, installation_id: &str, password: &str) -> Result<()> {
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM owner_key_recovery WHERE installation_id = ?")
            .bind(installation_id)
            .fetch_one(pool)
            .await?;
    if count > 0 {
        return Ok(());
    }
    #[cfg(windows)]
    {
        let value = vault_entry(installation_id)?
            .get_password()
            .map_err(|_| TinaError::Auth("cofre Windows indisponível".into()))?;
        if value.len() != 64 {
            return Err(TinaError::Auth("chave do cofre inválida".into()));
        }
        let mut original = [0u8; 32];
        for (i, pair) in value.as_bytes().chunks_exact(2).enumerate() {
            let part =
                std::str::from_utf8(pair).map_err(|_| TinaError::Auth("chave inválida".into()))?;
            original[i] = u8::from_str_radix(part, 16)
                .map_err(|_| TinaError::Auth("chave inválida".into()))?;
        }
        let wrapped = key_recovery::wrap(password, installation_id, &original)?;
        original.fill(0);
        sqlx::query(
            "INSERT OR IGNORE INTO owner_key_recovery (installation_id, salt, nonce, ciphertext) VALUES (?, ?, ?, ?)",
        )
        .bind(installation_id)
        .bind(&wrapped.salt)
        .bind(&wrapped.nonce)
        .bind(&wrapped.ciphertext)
        .execute(pool).await?;
    }
    #[cfg(not(windows))]
    let _ = password;
    Ok(())
}

/// Evita autenticar com uma chave do cofre trocada, ainda que seja 64 hex.
async fn verify_vault_matches_backup(
    pool: &SqlitePool,
    installation_id: &str,
    password: &str,
) -> Result<()> {
    let row: Option<(Vec<u8>, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT salt, nonce, ciphertext FROM owner_key_recovery WHERE installation_id = ?",
    )
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    let (salt, nonce, ciphertext) =
        row.ok_or_else(|| TinaError::Auth("backup da chave ausente".into()))?;

    let wrapped = WrappedKey {
        salt,
        nonce,
        ciphertext,
    };
    let mut expected = key_recovery::unwrap(password, installation_id, &wrapped)?;
    #[cfg(windows)]
    {
        let observed = vault_entry(installation_id)?
            .get_password()
            .map_err(|_| TinaError::Auth("chave do cofre indisponível".into()))?;
        if observed.len() != 64 {
            expected.fill(0);
            return Err(TinaError::Auth("chave do cofre inválida".into()));
        }
        // Comparação uniforme, sem retornar a chave ao frontend.
        let mut difference = 0u8;
        for (idx, byte) in expected.iter().enumerate() {
            let ascii = b"0123456789abcdef";
            difference |= observed.as_bytes()[idx * 2] ^ ascii[(byte >> 4) as usize];
            difference |= observed.as_bytes()[idx * 2 + 1] ^ ascii[(byte & 0x0f) as usize];
        }
        expected.fill(0);
        if difference != 0 {
            return Err(TinaError::Auth(
                "a chave do cofre não corresponde ao backup autenticado".into(),
            ));
        }
    }
    #[cfg(not(windows))]
    {
        expected.fill(0);
        return Err(TinaError::Auth("cofre Windows indisponível".into()));
    }
    Ok(())
}

/// Desembrulha a chave do cofre a partir da cópia derivada da senha.
async fn unwrap_with_password(
    pool: &SqlitePool,
    installation_id: &str,
    password: &str,
) -> Result<[u8; 32]> {
    let row: Option<(Vec<u8>, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT salt, nonce, ciphertext FROM owner_key_recovery WHERE installation_id = ?",
    )
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    let (salt, nonce, ciphertext) =
        row.ok_or_else(|| TinaError::Auth("cópia protegida da chave ausente".into()))?;
    key_recovery::unwrap(
        password,
        installation_id,
        &WrappedKey {
            salt,
            nonce,
            ciphertext,
        },
    )
}

/// Conta uma tentativa frustrada numa tabela de rate-limit (`owner_accounts`
/// ou `owner_recovery_kit`, nomes internos fixos, nunca vindos de IPC) e
/// devolve o erro estruturado: bloqueio quando o limite é atingido, senão
/// tentativas restantes.
async fn register_failed_attempt(
    pool: &SqlitePool,
    table: &'static str,
    installation_id: &str,
    max_attempts: u32,
    lockout_seconds: u64,
    wrong_code: &str,
    wrong_message: &str,
) -> OwnerAuthError {
    let now = chrono::Utc::now().timestamp();
    let limit = i64::from(max_attempts.max(1));
    let until = now.saturating_add(i64::try_from(lockout_seconds.max(1)).unwrap_or(i64::MAX));
    let updated = sqlx::query(&format!(
        "UPDATE {table} SET \
         locked_until = CASE WHEN failed_attempts + 1 >= ? THEN ? ELSE 0 END, \
         failed_attempts = CASE WHEN failed_attempts + 1 >= ? THEN 0 ELSE failed_attempts + 1 END \
         WHERE installation_id = ?"
    ))
    .bind(limit)
    .bind(until)
    .bind(limit)
    .bind(installation_id)
    .execute(pool)
    .await;
    if updated.is_err() {
        return OwnerAuthError::internal();
    }
    let state: Option<(i64, i64)> = sqlx::query_as(&format!(
        "SELECT failed_attempts, locked_until FROM {table} WHERE installation_id = ?"
    ))
    .bind(installation_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    match state {
        Some((_, locked)) if locked > now => OwnerAuthError::locked(locked),
        Some((failures, _)) => OwnerAuthError {
            code: wrong_code.into(),
            message: wrong_message.into(),
            attempts_remaining: Some(u32::try_from((limit - failures).max(0)).unwrap_or(0)),
            locked_until: None,
        },
        None => OwnerAuthError::internal(),
    }
}

impl OwnerAccess {
    /// Lê estado público da conta (bloqueio, tentativas, kit) e a sessão.
    pub async fn status(
        &self,
        pool: &SqlitePool,
        installation_id: &str,
        max_attempts: u32,
    ) -> Result<OwnerAccountStatus> {
        let row: Option<(String, i64, i64)> = sqlx::query_as(
            "SELECT display_name, failed_attempts, locked_until \
             FROM owner_accounts WHERE installation_id = ?",
        )
        .bind(installation_id)
        .fetch_optional(pool)
        .await?;
        let kit: Option<(i64, i64)> = sqlx::query_as(
            "SELECT failed_attempts, locked_until FROM owner_recovery_kit \
             WHERE installation_id = ?",
        )
        .bind(installation_id)
        .fetch_optional(pool)
        .await?;
        let now = chrono::Utc::now().timestamp();
        let limit = i64::from(max_attempts.max(1));
        let remaining = |failures: i64, locked: i64| -> u32 {
            if locked > now {
                0
            } else {
                u32::try_from((limit - failures).clamp(0, limit)).unwrap_or(0)
            }
        };
        Ok(match row {
            Some((display_name, failures, locked)) => OwnerAccountStatus {
                configured: true,
                unlocked: self.is_unlocked()?,
                display_name: Some(display_name),
                locked_until: (locked > now).then_some(locked),
                attempts_remaining: Some(remaining(failures, locked)),
                recovery_configured: kit.is_some(),
                recovery_locked_until: kit.and_then(|(_, l)| (l > now).then_some(l)),
                recovery_attempts_remaining: kit.map(|(f, l)| remaining(f, l)),
            },
            None => OwnerAccountStatus {
                configured: false,
                unlocked: false,
                display_name: None,
                locked_until: None,
                attempts_remaining: None,
                recovery_configured: false,
                recovery_locked_until: None,
                recovery_attempts_remaining: None,
            },
        })
    }

    /// Cadastro inicial de uma única conta, com chave exclusiva no cofre do
    /// SO e kit de recuperação. Devolve a chave de recuperação legível uma
    /// única vez; só o hash dela e a cópia cifrada ficam no banco.
    pub async fn create_account(
        &self,
        pool: &SqlitePool,
        installation_id: &str,
        owner_uuid: &str,
        display_name: &str,
        password: &str,
    ) -> Result<String> {
        let _guard = self.setup_guard.lock().await;
        let name = display_name.trim();
        if name.chars().count() < 2 || name.chars().count() > 80 {
            return Err(TinaError::Validation(
                "Seu nome precisa ter entre 2 e 80 caracteres.".into(),
            ));
        }
        validate_password(password)?;
        // A escrita do cadastro reserva atomicamente a instalação em SQLite
        // ANTES de tocar no cofre. Isso impede que dois processos paralelos
        // sobrescrevam ou apaguem a chave do primeiro proprietário cadastrado.
        let hash = password_hash(password)?;
        let mut tx = pool.begin().await?;
        let inserted = sqlx::query(
            "INSERT INTO owner_accounts (installation_id, owner_uuid, display_name, password_hash) \
             SELECT id, owner_uuid, ?, ? FROM installations \
             WHERE id = ? AND owner_uuid = ? \
             AND NOT EXISTS (SELECT 1 FROM owner_accounts WHERE installation_id = ?)",
        )
        .bind(name)
        .bind(&hash)
        .bind(installation_id)
        .bind(owner_uuid)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;

        if inserted.rows_affected() != 1 {
            return Err(TinaError::PermissionDenied(
                "Já existe uma conta nesta instalação.".into(),
            ));
        }

        let mut key_bytes = [0u8; 32];
        OsRng.fill_bytes(&mut key_bytes);
        let key = key_to_hex(&key_bytes);
        let wrapped = key_recovery::wrap(password, installation_id, &key_bytes)?;
        let kit = build_recovery_kit(installation_id, &key_bytes)?;
        key_bytes.fill(0);
        sqlx::query(
            "INSERT INTO owner_key_recovery (installation_id, salt, nonce, ciphertext) VALUES (?, ?, ?, ?)",
        )
        .bind(installation_id)
        .bind(&wrapped.salt)
        .bind(&wrapped.nonce)
        .bind(&wrapped.ciphertext)
        .execute(&mut *tx)
        .await?;
        upsert_recovery_kit(&mut tx, installation_id, &kit).await?;
        record_owner_audit(&mut tx, installation_id, "account_created").await?;

        // A chave só existe no cofre do SO; se a gravação falhar,
        // descartar a transação remove a conta incompleta do banco.
        if let Err(error) = store_database_key(installation_id, &key) {
            delete_database_key(installation_id);
            return Err(error);
        }
        let read_back = vault_key_available(installation_id);
        if !matches!(read_back, Ok(true)) {
            delete_database_key(installation_id);
            return Err(TinaError::Auth(
                "falha ao verificar a chave no cofre do Windows".into(),
            ));
        }

        // SQLite e Credential Manager são sistemas independentes: em falha
        // de commit, tentar compensar removendo a chave recém-gerada.
        if let Err(err) = tx.commit().await {
            delete_database_key(installation_id);
            return Err(err.into());
        }

        Ok(kit.display_key)
    }

    /// Valida senha e presença da chave de banco, sem revelar a chave.
    /// Erros voltam estruturados e humanizados para a tela de portão.
    pub async fn sign_in(
        &self,
        pool: &SqlitePool,
        installation_id: &str,
        password: &str,
        timeout_seconds: u64,
        max_attempts: u32,
        lockout_seconds: u64,
    ) -> std::result::Result<(), OwnerAuthError> {
        let row: Option<(String, i64, i64)> = sqlx::query_as(
            "SELECT password_hash, failed_attempts, locked_until \
             FROM owner_accounts WHERE installation_id = ?",
        )
        .bind(installation_id)
        .fetch_optional(pool)
        .await?;
        let (hash, _failures, locked_until) = row.ok_or_else(|| {
            OwnerAuthError::new(
                "not_configured",
                "Ainda não há conta nesta instalação. Crie a sua para começar.",
            )
        })?;
        let now = chrono::Utc::now().timestamp();
        if locked_until > now {
            return Err(OwnerAuthError::locked(locked_until));
        }
        if !password_matches(password, &hash) {
            return Err(register_failed_attempt(
                pool,
                "owner_accounts",
                installation_id,
                max_attempts,
                lockout_seconds,
                "wrong_password",
                "Senha incorreta. Confira e tente de novo.",
            )
            .await);
        }

        let vault_check = async {
            if vault_missing(installation_id)? {
                restore_from_backup(pool, installation_id, password).await?;
            }
            if !vault_key_available(installation_id)? {
                return Err(TinaError::Auth("chave inválida no cofre do Windows".into()));
            }
            ensure_backup(pool, installation_id, password).await?;
            verify_vault_matches_backup(pool, installation_id, password).await
        };
        if vault_check.await.is_err() {
            return Err(OwnerAuthError::new(
                "vault_unavailable",
                "Não consegui confirmar a chave guardada neste computador. Tente de novo; se continuar, use sua chave de recuperação em “Esqueci minha senha”.",
            ));
        }

        // Sessão sem expiração é proibida, inclusive por configuração
        // inválida. Validar antes de zerar os contadores: login que falha
        // por configuração não apaga o histórico de tentativas.
        if timeout_seconds == 0 {
            return Err(OwnerAuthError::internal());
        }
        let expiry = Instant::now()
            .checked_add(Duration::from_secs(timeout_seconds))
            .ok_or_else(OwnerAuthError::internal)?;

        sqlx::query(
            "UPDATE owner_accounts SET failed_attempts = 0, locked_until = 0 WHERE installation_id = ?",
        )
        .bind(installation_id)
        .execute(pool)
        .await?;
        let mut session = self
            .session
            .lock()
            .map_err(|_| OwnerAuthError::internal())?;
        session.unlocked = true;
        session.expires_at = Some(expiry);
        Ok(())
    }

    /// Recuperação com a chave do kit: define senha nova, recifra a cópia
    /// derivada da senha, gera chave de recuperação nova (devolvida uma
    /// única vez), encerra a sessão e registra auditoria. Rate-limit
    /// próprio do kit, independente do bloqueio da senha.
    ///
    /// `touch_vault` restaura a entrada do cofre do Windows a partir da
    /// cópia desembrulhada; fora do Windows (testes) a parte de banco é a
    /// mesma e nenhuma sessão é concedida por este caminho.
    pub async fn recover_with_key(
        &self,
        pool: &SqlitePool,
        installation_id: &str,
        recovery_key: &str,
        new_password: &str,
        max_attempts: u32,
        lockout_seconds: u64,
        touch_vault: bool,
    ) -> std::result::Result<String, OwnerAuthError> {
        let _guard = self.setup_guard.lock().await;
        validate_password(new_password)
            .map_err(|e| OwnerAuthError::new("weak_password", &e.to_string()))?;
        let row: Option<(String, Vec<u8>, Vec<u8>, Vec<u8>, i64)> = sqlx::query_as(
            "SELECT recovery_key_hash, salt, nonce, ciphertext, locked_until \
             FROM owner_recovery_kit WHERE installation_id = ?",
        )
        .bind(installation_id)
        .fetch_optional(pool)
        .await?;
        let (key_hash, salt, nonce, ciphertext, locked_until) = row.ok_or_else(|| {
            OwnerAuthError::new(
                "recovery_not_configured",
                "Esta conta ainda não tem chave de recuperação. Sem a senha, o caminho é redefinir o acesso mais abaixo.",
            )
        })?;
        let now = chrono::Utc::now().timestamp();
        if locked_until > now {
            return Err(OwnerAuthError::locked(locked_until));
        }
        let compact = normalize_recovery_key(recovery_key);
        let matches = compact
            .as_deref()
            .is_some_and(|candidate| password_matches(candidate, &key_hash));
        if !matches {
            return Err(register_failed_attempt(
                pool,
                "owner_recovery_kit",
                installation_id,
                max_attempts,
                lockout_seconds,
                "wrong_recovery_key",
                "Chave de recuperação incorreta. Confira os grupos e tente de novo.",
            )
            .await);
        }
        let compact = compact.expect("chave normalizada conferida acima");
        let mut raw_key = key_recovery::unwrap(
            &compact,
            installation_id,
            &WrappedKey {
                salt,
                nonce,
                ciphertext,
            },
        )
        .map_err(|_| OwnerAuthError::internal())?;

        // Prepara tudo antes de gravar: hash novo, cópia recifrada com a
        // senha nova e kit novo (a chave usada morre aqui).
        let prepared = (|| -> Result<(String, WrappedKey, RecoveryKitMaterial)> {
            Ok((
                password_hash(new_password)?,
                key_recovery::wrap(new_password, installation_id, &raw_key)?,
                build_recovery_kit(installation_id, &raw_key)?,
            ))
        })();
        let (new_hash, wrapped, kit) = match prepared {
            Ok(parts) => parts,
            Err(_) => {
                raw_key.fill(0);
                return Err(OwnerAuthError::internal());
            }
        };

        // Restaura o cofre com a mesma chave de sempre antes do commit: se
        // o commit falhar, o cofre continua com o valor correto.
        if touch_vault {
            let secret = key_to_hex(&raw_key);
            let stored = store_database_key(installation_id, &secret)
                .and_then(|()| vault_key_available(installation_id));
            if !matches!(stored, Ok(true)) {
                raw_key.fill(0);
                return Err(OwnerAuthError::new(
                    "vault_unavailable",
                    "Não consegui guardar a chave neste computador. Tente de novo.",
                ));
            }
        }
        raw_key.fill(0);

        let mut tx = pool.begin().await?;
        sqlx::query(
            "UPDATE owner_accounts SET password_hash = ?, failed_attempts = 0, locked_until = 0 \
             WHERE installation_id = ?",
        )
        .bind(&new_hash)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO owner_key_recovery (installation_id, salt, nonce, ciphertext) VALUES (?, ?, ?, ?) \
             ON CONFLICT(installation_id) DO UPDATE SET \
               salt = excluded.salt, nonce = excluded.nonce, ciphertext = excluded.ciphertext",
        )
        .bind(installation_id)
        .bind(&wrapped.salt)
        .bind(&wrapped.nonce)
        .bind(&wrapped.ciphertext)
        .execute(&mut *tx)
        .await?;
        upsert_recovery_kit(&mut tx, installation_id, &kit).await?;
        record_owner_audit(&mut tx, installation_id, "access_recovered").await?;
        tx.commit().await?;

        // Recuperação encerra qualquer sessão aberta: entra-se de novo com
        // a senha nova.
        let _ = self.lock();
        Ok(kit.display_key)
    }

    /// Troca a senha com a senha atual (sessão desbloqueada é exigida por
    /// quem chama). Recifra a cópia derivada da senha; o kit continua
    /// válido. Senha atual errada conta para o mesmo rate-limit do login.
    pub async fn change_password(
        &self,
        pool: &SqlitePool,
        installation_id: &str,
        current_password: &str,
        new_password: &str,
        max_attempts: u32,
        lockout_seconds: u64,
    ) -> std::result::Result<(), OwnerAuthError> {
        let _guard = self.setup_guard.lock().await;
        validate_password(new_password)
            .map_err(|e| OwnerAuthError::new("weak_password", &e.to_string()))?;
        if current_password == new_password {
            return Err(OwnerAuthError::new(
                "same_password",
                "A senha nova precisa ser diferente da atual.",
            ));
        }
        let row: Option<(String, i64)> = sqlx::query_as(
            "SELECT password_hash, locked_until FROM owner_accounts WHERE installation_id = ?",
        )
        .bind(installation_id)
        .fetch_optional(pool)
        .await?;
        let (hash, locked_until) = row.ok_or_else(|| {
            OwnerAuthError::new("not_configured", "Ainda não há conta nesta instalação.")
        })?;
        let now = chrono::Utc::now().timestamp();
        if locked_until > now {
            return Err(OwnerAuthError::locked(locked_until));
        }
        if !password_matches(current_password, &hash) {
            return Err(register_failed_attempt(
                pool,
                "owner_accounts",
                installation_id,
                max_attempts,
                lockout_seconds,
                "wrong_password",
                "Senha atual incorreta. Confira e tente de novo.",
            )
            .await);
        }
        let mut raw_key = unwrap_with_password(pool, installation_id, current_password)
            .await
            .map_err(|_| OwnerAuthError::internal())?;
        let prepared = (|| -> Result<(String, WrappedKey)> {
            Ok((
                password_hash(new_password)?,
                key_recovery::wrap(new_password, installation_id, &raw_key)?,
            ))
        })();
        raw_key.fill(0);
        let (new_hash, wrapped) = prepared.map_err(|_| OwnerAuthError::internal())?;

        let mut tx = pool.begin().await?;
        sqlx::query(
            "UPDATE owner_accounts SET password_hash = ?, failed_attempts = 0, locked_until = 0 \
             WHERE installation_id = ?",
        )
        .bind(&new_hash)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE owner_key_recovery SET salt = ?, nonce = ?, ciphertext = ? \
             WHERE installation_id = ?",
        )
        .bind(&wrapped.salt)
        .bind(&wrapped.nonce)
        .bind(&wrapped.ciphertext)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        record_owner_audit(&mut tx, installation_id, "password_changed").await?;
        tx.commit().await?;
        Ok(())
    }

    /// Gera uma chave de recuperação nova (ou a primeira, em contas
    /// anteriores ao kit), com a senha atual. A chave anterior deixa de
    /// valer na hora. Devolve a nova uma única vez.
    pub async fn regenerate_recovery_key(
        &self,
        pool: &SqlitePool,
        installation_id: &str,
        current_password: &str,
        max_attempts: u32,
        lockout_seconds: u64,
    ) -> std::result::Result<String, OwnerAuthError> {
        let _guard = self.setup_guard.lock().await;
        let row: Option<(String, i64)> = sqlx::query_as(
            "SELECT password_hash, locked_until FROM owner_accounts WHERE installation_id = ?",
        )
        .bind(installation_id)
        .fetch_optional(pool)
        .await?;
        let (hash, locked_until) = row.ok_or_else(|| {
            OwnerAuthError::new("not_configured", "Ainda não há conta nesta instalação.")
        })?;
        let now = chrono::Utc::now().timestamp();
        if locked_until > now {
            return Err(OwnerAuthError::locked(locked_until));
        }
        if !password_matches(current_password, &hash) {
            return Err(register_failed_attempt(
                pool,
                "owner_accounts",
                installation_id,
                max_attempts,
                lockout_seconds,
                "wrong_password",
                "Senha atual incorreta. Confira e tente de novo.",
            )
            .await);
        }
        let mut raw_key = unwrap_with_password(pool, installation_id, current_password)
            .await
            .map_err(|_| OwnerAuthError::internal())?;
        let kit = build_recovery_kit(installation_id, &raw_key);
        raw_key.fill(0);
        let kit = kit.map_err(|_| OwnerAuthError::internal())?;

        let mut tx = pool.begin().await?;
        upsert_recovery_kit(&mut tx, installation_id, &kit).await?;
        sqlx::query(
            "UPDATE owner_accounts SET failed_attempts = 0, locked_until = 0 WHERE installation_id = ?",
        )
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        record_owner_audit(&mut tx, installation_id, "recovery_key_regenerated").await?;
        tx.commit().await?;
        Ok(kit.display_key)
    }

    /// Reset de acesso sem senha e sem chave de recuperação.
    ///
    /// Antes de apagar qualquer coisa, faz backup automático do banco em
    /// `backup_path` (`VACUUM INTO`) e verifica o arquivo (integridade e
    /// presença da instalação). Só então apaga conta, cópia derivada da
    /// senha e kit, registra auditoria, encerra a sessão e remove a
    /// entrada do cofre quando `touch_vault`. Os dados do aplicativo são
    /// preservados: hoje o banco não é cifrado. A confirmação digitada é
    /// conferida aqui também, não só na interface.
    pub async fn reset_access(
        &self,
        pool: &SqlitePool,
        installation_id: &str,
        confirmation: &str,
        backup_path: &Path,
        touch_vault: bool,
    ) -> Result<OwnerResetOutcome> {
        let _guard = self.setup_guard.lock().await;
        if confirmation.trim().to_uppercase() != "REDEFINIR" {
            return Err(TinaError::Validation(
                "Digite REDEFINIR para confirmar a redefinição do acesso.".into(),
            ));
        }
        let configured: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM owner_accounts WHERE installation_id = ?")
                .bind(installation_id)
                .fetch_one(pool)
                .await?;
        if configured == 0 {
            return Err(TinaError::Validation(
                "Ainda não há conta nesta instalação.".into(),
            ));
        }

        // Backup verificável ANTES de qualquer exclusão. VACUUM INTO não
        // aceita parâmetro ligado; o caminho vem da configuração local e as
        // aspas simples são escapadas.
        if backup_path.exists() {
            return Err(TinaError::Auth(
                "backup de segurança já existe; nada foi apagado".into(),
            ));
        }
        let escaped = backup_path.to_string_lossy().replace('\'', "''");
        sqlx::query(&format!("VACUUM INTO '{escaped}'"))
            .execute(pool)
            .await
            .map_err(|_| {
                TinaError::Auth("não foi possível criar o backup; nada foi apagado".into())
            })?;
        verify_backup(backup_path, installation_id)
            .await
            .map_err(|_| {
                TinaError::Auth("backup não passou na verificação; nada foi apagado".into())
            })?;

        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM owner_recovery_kit WHERE installation_id = ?")
            .bind(installation_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM owner_key_recovery WHERE installation_id = ?")
            .bind(installation_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM owner_accounts WHERE installation_id = ?")
            .bind(installation_id)
            .execute(&mut *tx)
            .await?;
        record_owner_audit(&mut tx, installation_id, "access_reset").await?;
        tx.commit().await?;

        let _ = self.lock();
        if touch_vault {
            delete_database_key(installation_id);
        }
        Ok(OwnerResetOutcome {
            backup_path: backup_path.to_path_buf(),
        })
    }

    /// Indica se o proprietário está autenticado e se a sessão ainda não expirou.
    pub fn is_unlocked(&self) -> Result<bool> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| TinaError::Auth("sessão indisponível".into()))?;
        if session
            .expires_at
            .is_some_and(|expires| expires <= Instant::now())
        {
            *session = Session::default();
        }
        Ok(session.unlocked)
    }

    /// Identidade temporal da sessão atual, sem expor a credencial.
    pub(crate) fn session_marker(&self) -> Result<Option<Instant>> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| TinaError::Auth("sessão indisponível".into()))?;
        if !session.unlocked
            || session
                .expires_at
                .is_none_or(|expiry| expiry <= Instant::now())
        {
            *session = Session::default();
            return Ok(None);
        }
        Ok(session.expires_at)
    }

    /// Encerra a sessão imediatamente.
    pub fn lock(&self) -> Result<()> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| TinaError::Auth("sessão indisponível".into()))?;
        *session = Session::default();
        Ok(())
    }

    /// Força expiração da sessão em testes isolados.
    #[cfg(test)]
    pub fn expire_session_for_test(&self) -> Result<()> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| TinaError::Auth("sessão indisponível".into()))?;
        if session.unlocked {
            session.expires_at = Some(Instant::now() - Duration::from_secs(1));
        }
        Ok(())
    }

    /// Marca sessão como autenticada em testes isolados, sem cofre Windows.
    #[cfg(test)]
    pub fn unlock_for_test(&self, timeout_seconds: u64) -> Result<()> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| TinaError::Auth("sessão indisponível".into()))?;
        session.unlocked = true;
        session.expires_at = Some(
            Instant::now()
                .checked_add(Duration::from_secs(timeout_seconds.max(1)))
                .ok_or_else(|| TinaError::Auth("duração de sessão inválida".into()))?,
        );
        Ok(())
    }

    /// Semeia conta completa (senha, cópia cifrada e kit) sem cofre Windows,
    /// para testes em banco descartável. Devolve a chave de recuperação.
    #[cfg(test)]
    pub(crate) async fn seed_account_for_test(
        &self,
        pool: &SqlitePool,
        installation_id: &str,
        owner_uuid: &str,
        display_name: &str,
        password: &str,
    ) -> Result<String> {
        let hash = password_hash(password)?;
        let mut raw_key = [0u8; 32];
        OsRng.fill_bytes(&mut raw_key);
        let wrapped = key_recovery::wrap(password, installation_id, &raw_key)?;
        let kit = build_recovery_kit(installation_id, &raw_key)?;
        raw_key.fill(0);
        let mut tx = pool.begin().await?;
        sqlx::query(
            "INSERT INTO owner_accounts (installation_id, owner_uuid, display_name, password_hash) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(installation_id)
        .bind(owner_uuid)
        .bind(display_name)
        .bind(&hash)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO owner_key_recovery (installation_id, salt, nonce, ciphertext) VALUES (?, ?, ?, ?)",
        )
        .bind(installation_id)
        .bind(&wrapped.salt)
        .bind(&wrapped.nonce)
        .bind(&wrapped.ciphertext)
        .execute(&mut *tx)
        .await?;
        upsert_recovery_kit(&mut tx, installation_id, &kit).await?;
        tx.commit().await?;
        Ok(kit.display_key)
    }
}

/// Abre o backup em modo leitura e confere integridade e instalação.
async fn verify_backup(backup_path: &Path, installation_id: &str) -> Result<()> {
    let metadata = std::fs::metadata(backup_path)?;
    if metadata.len() == 0 {
        return Err(TinaError::Auth("backup vazio".into()));
    }
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(backup_path)
        .read_only(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&pool)
        .await?;
    let installations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM installations WHERE id = ?")
        .bind(installation_id)
        .fetch_one(&pool)
        .await?;
    pool.close().await;
    if integrity != "ok" || installations != 1 {
        return Err(TinaError::Auth("backup inválido".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_is_salted_and_never_persisted_as_cleartext() {
        let first = password_hash("senha-super-forte-123").unwrap();
        let second = password_hash("senha-super-forte-123").unwrap();
        assert_ne!(first, second);
        assert!(first.starts_with("$argon2id$"));
        assert!(password_matches("senha-super-forte-123", &first));
        assert!(!password_matches("errada", &first));
    }

    #[test]
    fn recovery_key_is_grouped_readable_and_unique() {
        let first = generate_recovery_key();
        let second = generate_recovery_key();
        assert_ne!(first, second);
        let groups: Vec<&str> = first.split('-').collect();
        assert_eq!(groups.len(), 8);
        assert!(groups.iter().all(|g| g.len() == 4));
        assert!(first
            .chars()
            .all(|c| c == '-' || RECOVERY_ALPHABET.contains(&(c as u8))));
    }

    #[test]
    fn recovery_key_normalization_accepts_human_variants() {
        let key = generate_recovery_key();
        let compact = normalize_recovery_key(&key).unwrap();
        assert_eq!(compact.len(), 32);
        // Caixa baixa, sem hífens, com espaços: mesma chave.
        assert_eq!(
            normalize_recovery_key(&key.to_lowercase().replace('-', " ")).unwrap(),
            compact
        );
        // Trocas clássicas de leitura: O por 0, I/L por 1.
        let confused = compact.replace('0', "O").replace('1', "l");
        assert_eq!(normalize_recovery_key(&confused).unwrap(), compact);
        // Forma errada não normaliza.
        assert!(normalize_recovery_key("ABCD-EFGH").is_none());
        assert!(normalize_recovery_key(&"A".repeat(33)).is_none());
        assert!(normalize_recovery_key(&format!("{}U", "A".repeat(31))).is_none());
        assert!(normalize_recovery_key("").is_none());
    }

    #[test]
    fn expired_session_fails_closed_and_revokes_access() {
        let access = OwnerAccess::default();
        {
            let mut session = access.session.lock().unwrap();
            session.unlocked = true;
            session.expires_at = Some(Instant::now() - Duration::from_millis(1));
        }
        assert!(!access.is_unlocked().unwrap());
        assert!(!access.session.lock().unwrap().unlocked);
    }

    #[test]
    fn session_starts_closed_and_lock_is_idempotent() {
        let access = OwnerAccess::default();
        assert!(!access.is_unlocked().unwrap());
        access.lock().unwrap();
        assert!(!access.is_unlocked().unwrap());
    }
}
