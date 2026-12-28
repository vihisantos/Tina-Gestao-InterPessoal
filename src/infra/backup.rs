//! Backup completo da instalação: exportar, validar e importar (issue #44).
//!
//! Formato versionado e cifrado com senha própria do backup:
//!
//! ```text
//! [magic "TINABKP1"][u32 LE: tamanho do cabeçalho][cabeçalho JSON]
//! [AES-256-GCM( manifesto + itens )]
//! ```
//!
//! - A chave é derivada da senha do backup com Argon2id (salt aleatório de
//!   16 bytes, parâmetros gravados no cabeçalho e validados na leitura) e o
//!   conteúdo é cifrado/autenticado com AES-256-GCM (nonce aleatório de 12
//!   bytes). O cabeçalho entra como dado associado (AAD), então adulterar
//!   qualquer byte do arquivo faz a importação falhar.
//! - Dentro da cifra vai um manifesto JSON (versão do formato, data, versão
//!   do app, versão de schema, identidade da instalação e, por item, nome,
//!   tamanho e SHA-256) seguido dos itens: `tina.db` (snapshot consistente
//!   via `VACUUM INTO`, com o WAL já integrado) e `config.json` (somente
//!   configurações não secretas).
//! - Segredos nunca vão em texto puro: a chave NVIDIA, a chave do cofre do
//!   Windows e as chaves privadas de assinatura dos agentes vivem no cofre
//!   do Windows e ficam **fora** do backup. Depois de importar em outro PC é
//!   preciso colar a chave NVIDIA de novo; a chave do cofre é restaurada no
//!   login do proprietário a partir da cópia cifrada que já existe no banco
//!   (`owner_key_recovery`), e credenciais de agente podem precisar de
//!   reemissão. O banco exportado contém apenas hashes de senha, chaves
//!   públicas e cópias cifradas — e mesmo assim viaja cifrado.
//!
//! A importação valida tudo (senha, autenticidade, checksums, integridade
//! do SQLite, chaves estrangeiras, compatibilidade de schema e identidade)
//! em área de staging antes de tocar o destino, exige confirmação explícita
//! digitada e cria um backup prévio verificado do destino antes de trocar
//! qualquer arquivo. Quem chama deve garantir que o app não está com o
//! banco do destino aberto durante a importação.

use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::config::{AppConfig, FeatureFlags, NvidiaConfig, SecurityConfig};
use crate::error::{Result, TinaError};

/// Versão atual do formato de backup.
pub const BACKUP_FORMAT_VERSION: u32 = 1;

/// Palavra que o proprietário digita para confirmar uma importação.
pub const IMPORT_CONFIRMATION: &str = "IMPORTAR";

const MAGIC: &[u8; 8] = b"TINABKP1";
const DB_ENTRY: &str = "tina.db";
const CONFIG_ENTRY: &str = "config.json";
/// Teto de leitura do arquivo de backup (proteção contra arquivo absurdo).
const MAX_BACKUP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Segredos que deliberadamente ficam fora do backup (ver doc do módulo).
const SECRETS_EXCLUDED: [&str; 3] = ["nvidia_api_key", "vault_database_key", "agent_signing_keys"];

/// Item do manifesto: nome, tamanho e SHA-256 do conteúdo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupEntry {
    /// Nome do item dentro do backup (`tina.db` ou `config.json`).
    pub name: String,
    /// Tamanho do item em bytes.
    pub size_bytes: u64,
    /// SHA-256 do item em hexadecimal minúsculo.
    pub sha256: String,
}

/// Manifesto do backup (viaja cifrado junto com os itens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    /// Versão do formato de backup.
    pub format_version: u32,
    /// Data/hora da exportação em RFC 3339 (UTC).
    pub created_at: String,
    /// Versão do aplicativo que exportou.
    pub app_version: String,
    /// Maior versão de migration presente no banco exportado.
    pub schema_version: i64,
    /// Identidade da instalação exportada (preservada na importação).
    pub installation_id: String,
    /// UUID do proprietário da instalação exportada.
    pub owner_uuid: String,
    /// Itens do backup com tamanho e checksum.
    pub entries: Vec<BackupEntry>,
    /// Segredos que ficaram fora do backup de propósito.
    pub secrets_excluded: Vec<String>,
}

/// Resultado de uma exportação concluída e autoverificada.
#[derive(Debug, Clone)]
pub struct BackupExportOutcome {
    /// Caminho do arquivo de backup criado.
    pub path: PathBuf,
    /// Manifesto gravado no arquivo.
    pub manifest: BackupManifest,
    /// Tamanho final do arquivo em bytes.
    pub file_size_bytes: u64,
    /// SHA-256 do arquivo final, para conferência externa.
    pub file_sha256: String,
}

/// Resultado de uma importação concluída e verificada.
#[derive(Debug, Clone)]
pub struct BackupImportOutcome {
    /// Manifesto do backup importado.
    pub manifest: BackupManifest,
    /// Diretório de destino que recebeu a instalação.
    pub target_dir: PathBuf,
    /// Backup prévio verificado do banco que estava no destino, se havia um.
    pub pre_backup_db: Option<PathBuf>,
    /// Cópia da configuração que estava no destino, se havia uma.
    pub pre_backup_config: Option<PathBuf>,
}

/// Cabeçalho em claro do arquivo: só parâmetros criptográficos, nenhum dado.
#[derive(Debug, Serialize, Deserialize)]
struct BackupHeader {
    format_version: u32,
    kdf: String,
    cipher: String,
    salt_hex: String,
    nonce_hex: String,
    argon2_m_cost_kib: u32,
    argon2_t_cost: u32,
    argon2_p_cost: u32,
}

/// Configurações não secretas exportadas (sem caminhos da máquina de origem).
#[derive(Debug, Serialize, Deserialize)]
struct ExportedConfig {
    installation_id: String,
    owner_uuid: String,
    nvidia: NvidiaConfig,
    security: SecurityConfig,
    features: FeatureFlags,
}

fn validation(message: impl Into<String>) -> TinaError {
    TinaError::Validation(message.into())
}

fn validate_backup_password(password: &str) -> Result<()> {
    let count = password.chars().count();
    if !(12..=256).contains(&count) {
        return Err(validation(
            "A senha do backup precisa ter entre 12 e 256 caracteres.",
        ));
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str, expected_len: usize) -> Result<Vec<u8>> {
    if text.len() != expected_len * 2 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(validation("arquivo de backup inválido"));
    }
    let mut out = Vec::with_capacity(expected_len);
    for pair in text.as_bytes().chunks_exact(2) {
        let part =
            std::str::from_utf8(pair).map_err(|_| validation("arquivo de backup inválido"))?;
        out.push(
            u8::from_str_radix(part, 16).map_err(|_| validation("arquivo de backup inválido"))?,
        );
    }
    Ok(out)
}

fn derive_key(
    password: &str,
    salt: &[u8],
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<[u8; 32]> {
    let params = Params::new(m_cost, t_cost, p_cost, Some(32))
        .map_err(|_| validation("parâmetros de backup inválidos"))?;
    let mut key = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|_| validation("não foi possível derivar a chave do backup"))?;
    Ok(key)
}

/// Maior versão de migration conhecida por esta versão do app.
fn current_schema_version() -> i64 {
    sqlx::migrate!("./migration")
        .migrations
        .iter()
        .map(|migration| migration.version)
        .max()
        .unwrap_or(0)
}

/// Versões de migration conhecidas por esta versão do app.
fn known_schema_versions() -> Vec<i64> {
    sqlx::migrate!("./migration")
        .migrations
        .iter()
        .map(|migration| migration.version)
        .collect()
}

async fn open_pool(path: &Path, create_if_missing: bool, read_only: bool) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(create_if_missing)
        .read_only(read_only)
        .foreign_keys(true)
        .busy_timeout(std::time::Duration::from_secs(5));
    Ok(SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?)
}

/// Valida um arquivo SQLite candidato: integridade, chaves estrangeiras,
/// journal de migrations compatível e identidade da instalação.
/// Devolve a maior versão de migration presente no banco.
async fn validate_database_file(path: &Path, expected_installation_id: &str) -> Result<i64> {
    let pool = open_pool(path, false, true).await.map_err(|_| {
        validation("o banco dentro do backup não pôde ser aberto; nada foi importado")
    })?;
    let result = validate_database_pool(&pool, expected_installation_id).await;
    pool.close().await;
    result
}

async fn validate_database_pool(pool: &SqlitePool, expected_installation_id: &str) -> Result<i64> {
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(pool)
        .await
        .map_err(|_| validation("o banco do backup falhou na verificação de integridade"))?;
    if integrity != "ok" {
        return Err(validation(
            "o banco do backup falhou na verificação de integridade",
        ));
    }
    let fk_violations: Vec<(String, i64, String, i64)> = sqlx::query_as("PRAGMA foreign_key_check")
        .fetch_all(pool)
        .await
        .map_err(|_| validation("o banco do backup falhou na verificação de integridade"))?;
    if !fk_violations.is_empty() {
        return Err(validation(
            "o banco do backup tem referências quebradas e não será importado",
        ));
    }
    for table in ["installations", "_sqlx_migrations"] {
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
        )
        .bind(table)
        .fetch_one(pool)
        .await
        .map_err(|_| validation("o banco do backup não é um banco da Tina"))?;
        if exists == 0 {
            return Err(validation("o banco do backup não é um banco da Tina"));
        }
    }
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(pool)
            .await
            .map_err(|_| validation("o banco do backup não é um banco da Tina"))?;
    let known = known_schema_versions();
    if versions.iter().any(|version| !known.contains(version)) {
        return Err(validation(
            "este backup foi feito por uma versão mais nova da Tina; atualize o app antes de importar",
        ));
    }
    let schema_version = versions.iter().copied().max().unwrap_or(0);
    let installation: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM installations WHERE id = ?")
        .bind(expected_installation_id)
        .fetch_one(pool)
        .await
        .map_err(|_| validation("o banco do backup não é um banco da Tina"))?;
    if installation != 1 {
        return Err(validation(
            "a identidade da instalação do backup não confere com o banco",
        ));
    }
    Ok(schema_version)
}

/// Snapshot consistente do banco aberto em `pool` para `snapshot_path`
/// (que não pode existir), via `VACUUM INTO`.
async fn vacuum_into(pool: &SqlitePool, snapshot_path: &Path) -> Result<()> {
    if snapshot_path.exists() {
        return Err(validation("o arquivo de destino do snapshot já existe"));
    }
    // VACUUM INTO não aceita parâmetro ligado; o caminho é gerado localmente
    // e as aspas simples são escapadas (mesmo padrão do reset/reparo).
    let escaped = snapshot_path.to_string_lossy().replace('\'', "''");
    sqlx::query(&format!("VACUUM INTO '{escaped}'"))
        .execute(pool)
        .await
        .map_err(|_| validation("não foi possível gerar o snapshot do banco"))?;
    if !snapshot_path.is_file() {
        return Err(validation("não foi possível gerar o snapshot do banco"));
    }
    Ok(())
}

/// Exporta a instalação inteira (banco + configurações não secretas) para
/// `destination`, cifrada com `password`. O destino não pode existir.
/// O arquivo criado é relido e decifrado em memória antes de retornar.
pub async fn export_backup(
    pool: &SqlitePool,
    config: &AppConfig,
    destination: &Path,
    password: &str,
) -> Result<BackupExportOutcome> {
    validate_backup_password(password)?;
    if destination.exists() {
        return Err(validation(
            "já existe um arquivo nesse destino; escolha outro nome para o backup",
        ));
    }
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    // Snapshot consistente em arquivo temporário, validado antes de cifrar.
    let snapshot_path =
        std::env::temp_dir().join(format!("tina-backup-snapshot-{}.db", uuid::Uuid::new_v4()));
    let snapshot_result = async {
        vacuum_into(pool, &snapshot_path).await?;
        let schema_version =
            validate_database_file(&snapshot_path, &config.installation_id).await?;
        let db_bytes = std::fs::read(&snapshot_path)?;
        Ok::<(i64, Vec<u8>), TinaError>((schema_version, db_bytes))
    }
    .await;
    let _ = std::fs::remove_file(&snapshot_path);
    let (schema_version, db_bytes) = snapshot_result?;

    let exported_config = ExportedConfig {
        installation_id: config.installation_id.clone(),
        owner_uuid: config.owner_uuid.clone(),
        nvidia: config.nvidia.clone(),
        security: config.security.clone(),
        features: config.features.clone(),
    };
    let config_bytes = serde_json::to_vec(&exported_config)
        .map_err(|_| validation("não foi possível preparar as configurações do backup"))?;

    let manifest = BackupManifest {
        format_version: BACKUP_FORMAT_VERSION,
        created_at: chrono::Utc::now().to_rfc3339(),
        app_version: crate::VERSION.to_string(),
        schema_version,
        installation_id: config.installation_id.clone(),
        owner_uuid: config.owner_uuid.clone(),
        entries: vec![
            BackupEntry {
                name: DB_ENTRY.to_string(),
                size_bytes: db_bytes.len() as u64,
                sha256: sha256_hex(&db_bytes),
            },
            BackupEntry {
                name: CONFIG_ENTRY.to_string(),
                size_bytes: config_bytes.len() as u64,
                sha256: sha256_hex(&config_bytes),
            },
        ],
        secrets_excluded: SECRETS_EXCLUDED.iter().map(|s| s.to_string()).collect(),
    };
    let manifest_bytes = serde_json::to_vec(&manifest)
        .map_err(|_| validation("não foi possível preparar o manifesto do backup"))?;

    let mut payload =
        Vec::with_capacity(4 + manifest_bytes.len() + db_bytes.len() + config_bytes.len());
    payload.extend_from_slice(&(manifest_bytes.len() as u32).to_le_bytes());
    payload.extend_from_slice(&manifest_bytes);
    payload.extend_from_slice(&db_bytes);
    payload.extend_from_slice(&config_bytes);

    let defaults = Params::DEFAULT_M_COST;
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);
    let header = BackupHeader {
        format_version: BACKUP_FORMAT_VERSION,
        kdf: "argon2id".to_string(),
        cipher: "aes-256-gcm".to_string(),
        salt_hex: to_hex(&salt),
        nonce_hex: to_hex(&nonce),
        argon2_m_cost_kib: defaults,
        argon2_t_cost: Params::DEFAULT_T_COST,
        argon2_p_cost: Params::DEFAULT_P_COST,
    };
    let header_bytes = serde_json::to_vec(&header)
        .map_err(|_| validation("não foi possível preparar o cabeçalho do backup"))?;
    let mut prefix = Vec::with_capacity(MAGIC.len() + 4 + header_bytes.len());
    prefix.extend_from_slice(MAGIC);
    prefix.extend_from_slice(&(header_bytes.len() as u32).to_le_bytes());
    prefix.extend_from_slice(&header_bytes);

    let mut key = derive_key(
        password,
        &salt,
        header.argon2_m_cost_kib,
        header.argon2_t_cost,
        header.argon2_p_cost,
    )?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| validation("não foi possível cifrar o backup"))?;
    let ciphertext = cipher.encrypt(
        Nonce::from_slice(&nonce),
        Payload {
            msg: &payload,
            aad: &prefix,
        },
    );
    key.fill(0);
    let ciphertext = ciphertext.map_err(|_| validation("não foi possível cifrar o backup"))?;

    let mut file_bytes = prefix;
    file_bytes.extend_from_slice(&ciphertext);

    // Escrita sem sobrescrever: create_new falha se o destino apareceu.
    let write_result = (|| -> Result<()> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        file.write_all(&file_bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(destination);
        return Err(error);
    }

    // Autoverificação: relê e decifra o arquivo gravado antes de declarar
    // sucesso. Se não conferir, o arquivo é removido.
    match decrypt_backup_bytes(&file_bytes, password) {
        Ok((read_manifest, _)) if read_manifest == manifest => {}
        _ => {
            let _ = std::fs::remove_file(destination);
            return Err(validation(
                "o backup gravado não passou na autoverificação e foi removido",
            ));
        }
    }

    Ok(BackupExportOutcome {
        path: destination.to_path_buf(),
        manifest,
        file_size_bytes: file_bytes.len() as u64,
        file_sha256: sha256_hex(&file_bytes),
    })
}

/// Decifra e valida a estrutura interna (manifesto + checksums dos itens).
/// Não valida o SQLite; isso é `validate_database_file` sobre o staging.
fn decrypt_backup_bytes(
    file_bytes: &[u8],
    password: &str,
) -> Result<(BackupManifest, Vec<(String, Vec<u8>)>)> {
    let invalid = || validation("senha do backup incorreta ou arquivo adulterado");
    if file_bytes.len() < MAGIC.len() + 4 || &file_bytes[..MAGIC.len()] != MAGIC {
        return Err(validation("este arquivo não é um backup da Tina"));
    }
    let header_len = u32::from_le_bytes(
        file_bytes[MAGIC.len()..MAGIC.len() + 4]
            .try_into()
            .map_err(|_| invalid())?,
    ) as usize;
    let header_start = MAGIC.len() + 4;
    let header_end = header_start
        .checked_add(header_len)
        .filter(|end| *end < file_bytes.len())
        .ok_or_else(invalid)?;
    let header: BackupHeader =
        serde_json::from_slice(&file_bytes[header_start..header_end]).map_err(|_| invalid())?;
    if header.format_version != BACKUP_FORMAT_VERSION
        || header.kdf != "argon2id"
        || header.cipher != "aes-256-gcm"
    {
        return Err(validation(
            "este backup usa um formato que esta versão da Tina não lê",
        ));
    }
    // Limites dos parâmetros do KDF: um cabeçalho forjado não pode travar a
    // importação pedindo memória/tempo absurdos.
    if !(8 * 1024..=256 * 1024).contains(&header.argon2_m_cost_kib)
        || !(1..=10).contains(&header.argon2_t_cost)
        || !(1..=8).contains(&header.argon2_p_cost)
    {
        return Err(invalid());
    }
    let salt = from_hex(&header.salt_hex, 16)?;
    let nonce = from_hex(&header.nonce_hex, 12)?;
    let mut key = derive_key(
        password,
        &salt,
        header.argon2_m_cost_kib,
        header.argon2_t_cost,
        header.argon2_p_cost,
    )?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| invalid())?;
    let payload = cipher.decrypt(
        Nonce::from_slice(&nonce),
        Payload {
            msg: &file_bytes[header_end..],
            aad: &file_bytes[..header_end],
        },
    );
    key.fill(0);
    let payload = payload.map_err(|_| invalid())?;

    if payload.len() < 4 {
        return Err(invalid());
    }
    let manifest_len = u32::from_le_bytes(payload[..4].try_into().map_err(|_| invalid())?) as usize;
    let manifest_end = 4usize
        .checked_add(manifest_len)
        .filter(|end| *end <= payload.len())
        .ok_or_else(invalid)?;
    let manifest: BackupManifest =
        serde_json::from_slice(&payload[4..manifest_end]).map_err(|_| invalid())?;
    if manifest.format_version != BACKUP_FORMAT_VERSION {
        return Err(validation(
            "este backup usa um formato que esta versão da Tina não lê",
        ));
    }
    if manifest.schema_version > current_schema_version() {
        return Err(validation(
            "este backup foi feito por uma versão mais nova da Tina; atualize o app antes de importar",
        ));
    }
    let mut names: Vec<&str> = manifest.entries.iter().map(|e| e.name.as_str()).collect();
    names.sort_unstable();
    if names != [CONFIG_ENTRY, DB_ENTRY] {
        return Err(invalid());
    }

    let mut offset = manifest_end;
    let mut items = Vec::with_capacity(manifest.entries.len());
    for entry in &manifest.entries {
        let size = usize::try_from(entry.size_bytes).map_err(|_| invalid())?;
        let end = offset
            .checked_add(size)
            .filter(|e| *e <= payload.len())
            .ok_or_else(invalid)?;
        let bytes = &payload[offset..end];
        if sha256_hex(bytes) != entry.sha256 {
            return Err(invalid());
        }
        items.push((entry.name.clone(), bytes.to_vec()));
        offset = end;
    }
    if offset != payload.len() {
        return Err(invalid());
    }
    Ok((manifest, items))
}

fn read_backup_file(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)
        .map_err(|_| validation("não foi possível ler o arquivo de backup"))?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_BACKUP_BYTES {
        return Err(validation("arquivo de backup inválido ou grande demais"));
    }
    std::fs::read(path).map_err(|_| validation("não foi possível ler o arquivo de backup"))
}

/// Valida um backup por completo sem importar nada: senha, autenticidade,
/// checksums, integridade do banco, compatibilidade e identidade.
/// Devolve o manifesto para a tela mostrar o que seria importado.
pub async fn validate_backup(path: &Path, password: &str) -> Result<BackupManifest> {
    let file_bytes = read_backup_file(path)?;
    let (manifest, items) = decrypt_backup_bytes(&file_bytes, password)?;
    let (_, db_bytes) = items
        .iter()
        .find(|(name, _)| name == DB_ENTRY)
        .ok_or_else(|| validation("arquivo de backup inválido"))?;
    let (_, config_bytes) = items
        .iter()
        .find(|(name, _)| name == CONFIG_ENTRY)
        .ok_or_else(|| validation("arquivo de backup inválido"))?;
    let exported: ExportedConfig = serde_json::from_slice(config_bytes)
        .map_err(|_| validation("as configurações dentro do backup estão inválidas"))?;
    if exported.installation_id != manifest.installation_id
        || exported.owner_uuid != manifest.owner_uuid
    {
        return Err(validation(
            "a identidade da instalação do backup não confere",
        ));
    }

    // Banco candidato em staging temporário, fora de qualquer instalação.
    let staging =
        std::env::temp_dir().join(format!("tina-backup-validate-{}.db", uuid::Uuid::new_v4()));
    let write = std::fs::write(&staging, db_bytes);
    let result = match write {
        Ok(()) => validate_database_file(&staging, &manifest.installation_id).await,
        Err(error) => Err(error.into()),
    };
    let _ = std::fs::remove_file(&staging);
    let schema_version = result?;
    if schema_version != manifest.schema_version {
        return Err(validation(
            "a versão de schema do manifesto não confere com o banco do backup",
        ));
    }
    Ok(manifest)
}

/// Backup prévio verificado do banco atual do destino em `backups/`.
/// Tenta snapshot consistente (`VACUUM INTO` + integridade); se o banco
/// atual estiver ilegível, preserva cópia byte a byte (banco + WAL/SHM)
/// conferida por SHA-256, para a importação não destruir a única cópia.
async fn pre_import_backup(target_dir: &Path) -> Result<Option<PathBuf>> {
    let current_db = target_dir.join(DB_ENTRY);
    if !current_db.is_file() {
        return Ok(None);
    }
    let backups_dir = target_dir.join("backups");
    std::fs::create_dir_all(&backups_dir)?;
    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S");
    let short = &uuid::Uuid::new_v4().to_string()[..8];
    let backup_path = backups_dir.join(format!("pre-import-{stamp}-{short}.db"));

    let snapshot_ok = async {
        let pool = open_pool(&current_db, false, false).await?;
        let result = vacuum_into(&pool, &backup_path).await;
        pool.close().await;
        result?;
        // Integridade do snapshot (sem exigir identidade: o destino pode
        // ser outra instalação).
        let pool = open_pool(&backup_path, false, true).await?;
        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&pool)
            .await
            .map_err(TinaError::from)?;
        pool.close().await;
        if integrity != "ok" {
            return Err(validation("backup prévio falhou na integridade"));
        }
        Ok::<(), TinaError>(())
    }
    .await;

    if snapshot_ok.is_err() {
        // Banco atual ilegível: preserva os bytes exatamente como estão.
        let _ = std::fs::remove_file(&backup_path);
        for suffix in ["", "-wal", "-shm"] {
            let source = target_dir.join(format!("{DB_ENTRY}{suffix}"));
            if !source.is_file() {
                continue;
            }
            let bytes = std::fs::read(&source)?;
            let copy_path = backups_dir.join(format!("pre-import-{stamp}-{short}.db{suffix}"));
            std::fs::write(&copy_path, &bytes)?;
            let copied = std::fs::read(&copy_path)?;
            if sha256_hex(&copied) != sha256_hex(&bytes) {
                return Err(validation(
                    "não foi possível preservar o banco atual; nada foi importado",
                ));
            }
        }
    }
    Ok(Some(backup_path))
}

/// Importa um backup para `target_dir`, substituindo a instalação que
/// estiver lá. Exige `confirmation` digitada (`IMPORTAR`), valida tudo
/// antes de escrever e cria backup prévio verificado do destino.
/// O banco do destino não pode estar aberto pelo app durante a importação.
pub async fn import_backup(
    path: &Path,
    password: &str,
    target_dir: &Path,
    confirmation: &str,
) -> Result<BackupImportOutcome> {
    if confirmation.trim().to_uppercase() != IMPORT_CONFIRMATION {
        return Err(validation(
            "Digite IMPORTAR para confirmar a substituição da instalação atual.",
        ));
    }
    // Validação completa antes de qualquer escrita no destino.
    let manifest = validate_backup(path, password).await?;
    let file_bytes = read_backup_file(path)?;
    let (_, items) = decrypt_backup_bytes(&file_bytes, password)?;
    let item = |name: &str| -> Result<Vec<u8>> {
        items
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, bytes)| bytes.clone())
            .ok_or_else(|| validation("arquivo de backup inválido"))
    };
    let db_bytes = item(DB_ENTRY)?;
    let exported: ExportedConfig = serde_json::from_slice(&item(CONFIG_ENTRY)?)
        .map_err(|_| validation("as configurações dentro do backup estão inválidas"))?;

    std::fs::create_dir_all(target_dir)?;
    let staging_dir = target_dir.join(format!(".tina-import-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&staging_dir)?;
    let import_result =
        import_staged(&manifest, &exported, &db_bytes, target_dir, &staging_dir).await;
    let _ = std::fs::remove_dir_all(&staging_dir);
    import_result
}

async fn import_staged(
    manifest: &BackupManifest,
    exported: &ExportedConfig,
    db_bytes: &[u8],
    target_dir: &Path,
    staging_dir: &Path,
) -> Result<BackupImportOutcome> {
    // Staging dentro do destino (mesmo volume: a troca final é rename).
    let staged_db = staging_dir.join(DB_ENTRY);
    std::fs::write(&staged_db, db_bytes)?;
    validate_database_file(&staged_db, &manifest.installation_id).await?;

    let config = AppConfig {
        data_dir: target_dir.to_path_buf(),
        database_path: target_dir.join(DB_ENTRY),
        log_path: target_dir.join("logs"),
        installation_id: manifest.installation_id.clone(),
        owner_uuid: manifest.owner_uuid.clone(),
        nvidia: exported.nvidia.clone(),
        security: exported.security.clone(),
        features: exported.features.clone(),
    };
    let config_toml = toml::to_string_pretty(&config)
        .map_err(|_| validation("não foi possível preparar a configuração importada"))?;
    let staged_config = staging_dir.join("tina.toml");
    std::fs::write(&staged_config, &config_toml)?;

    // Backup prévio verificado do destino antes de trocar qualquer arquivo.
    let pre_backup_db = pre_import_backup(target_dir).await?;
    let current_config = target_dir.join("tina.toml");
    let pre_backup_config = if current_config.is_file() {
        let backups_dir = target_dir.join("backups");
        std::fs::create_dir_all(&backups_dir)?;
        let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S");
        let short = &uuid::Uuid::new_v4().to_string()[..8];
        let copy_path = backups_dir.join(format!("pre-import-{stamp}-{short}.toml"));
        let bytes = std::fs::read(&current_config)?;
        std::fs::write(&copy_path, &bytes)?;
        if sha256_hex(&std::fs::read(&copy_path)?) != sha256_hex(&bytes) {
            return Err(validation(
                "não foi possível preservar a configuração atual; nada foi importado",
            ));
        }
        Some(copy_path)
    } else {
        None
    };

    // Troca com caminho de volta: o banco atual sai para um nome temporário
    // (o backup prévio já existe), o novo entra por rename, e só depois de
    // verificar o resultado o temporário é apagado.
    let current_db = target_dir.join(DB_ENTRY);
    let moved_db = staging_dir.join("tina.db.anterior");
    let had_db = current_db.is_file();
    let swap = async {
        if had_db {
            std::fs::rename(&current_db, &moved_db)?;
        }
        // WAL/SHM do banco antigo não podem acompanhar o banco novo.
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(target_dir.join(format!("{DB_ENTRY}{suffix}")));
        }
        std::fs::rename(&staged_db, &current_db)?;
        std::fs::rename(&staged_config, &current_config)?;
        validate_database_file(&current_db, &manifest.installation_id).await?;
        Ok::<(), TinaError>(())
    }
    .await;

    if let Err(error) = swap {
        // Rollback: remove o que entrou e devolve o banco anterior.
        let _ = std::fs::remove_file(&current_db);
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(target_dir.join(format!("{DB_ENTRY}{suffix}")));
        }
        if had_db && moved_db.is_file() {
            let _ = std::fs::rename(&moved_db, &current_db);
        }
        if let Some(previous_config) = &pre_backup_config {
            let _ = std::fs::copy(previous_config, &current_config);
        }
        return Err(error);
    }

    Ok(BackupImportOutcome {
        manifest: manifest.clone(),
        target_dir: target_dir.to_path_buf(),
        pre_backup_db,
        pre_backup_config,
    })
}
