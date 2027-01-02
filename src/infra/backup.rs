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
//!   do Windows e a âncora externa da cadeia de auditoria ficam **fora**
//!   do backup. Depois de importar em outro PC é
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
const SECRETS_EXCLUDED: [&str; 4] = [
    "nvidia_api_key",
    "vault_database_key",
    "agent_signing_keys",
    "audit_chain_anchor",
];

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

/// Caminho de staging de banco dentro do diretório de dados da
/// instalação (a mesma área protegida do `tina.db` e de `backups/`),
/// nunca no diretório temporário do sistema: se o processo cair no
/// meio, a cópia em texto puro fica dentro dos dados, com nome oculto
/// e único que não se confunde com o banco ativo nem colide com dados
/// reais da instalação.
fn staging_db_path(data_dir: &Path, kind: &str) -> PathBuf {
    data_dir.join(format!(".tina-backup-{kind}-{}.db", uuid::Uuid::new_v4()))
}

/// Remove um banco de staging e os sidecars que o SQLite possa ter
/// criado ao lado dele (`-wal`, `-shm`, `-journal`). Só deve ser
/// chamado para arquivo que esta operação criou.
///
/// Arquivo já ausente não é erro (sidecar nem sempre existe). Qualquer
/// outra falha de remoção é devolvida, nunca ignorada em silêncio: o
/// staging é cópia em texto puro e um resíduo que fica precisa ser
/// nomeado para remoção manual. A mensagem cita só o nome do resíduo
/// (sem caminho e sem extensão), para atravessar a sanitização IPC
/// sem expor a estrutura de disco da instalação.
/// Falha de limpeza do staging com os resíduos nomeados à parte do
/// texto do erro: o nome base de cada resíduo (sem caminho e sem
/// extensão) viaja como dado, para a combinação com o desfecho
/// principal poder nomeá-lo na tela mesmo quando o texto do erro de
/// limpeza é interno ou contaminado e precisa ser substituído pela
/// forma segura de IPC (menores m1–m3 da auditoria da #252).
#[derive(Debug)]
struct StagingCleanupFailure {
    residues: Vec<String>,
    error: TinaError,
}

fn remove_staging_db(path: &Path) -> std::result::Result<(), StagingCleanupFailure> {
    let mut residues: Vec<String> = Vec::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut candidate = path.as_os_str().to_os_string();
        candidate.push(suffix);
        let candidate = PathBuf::from(candidate);
        match std::fs::remove_file(&candidate) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                // Nome base sem extensão/sidecar: identifica o resíduo
                // no diretório de dados sem vazar caminho na mensagem.
                let name = candidate
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "arquivo temporário do backup".to_string());
                let base = name.split(".db").next().unwrap_or(&name).to_string();
                if !residues.contains(&base) {
                    residues.push(base);
                }
            }
        }
    }
    if residues.is_empty() {
        Ok(())
    } else {
        Err(StagingCleanupFailure {
            error: validation(format!(
                "não foi possível remover o arquivo temporário do backup ({}) do diretório de dados; apague esse resíduo manualmente",
                residues.join(", ")
            )),
            residues,
        })
    }
}

/// Nome de resíduo seguro para a tela: só o formato realmente
/// gerado pelos chamadores de `remove_staging_db`, que são os
/// stagings de `staging_db_path` nos kinds `snapshot` (exportação,
/// inclusive o `vacuum_into` sobre o mesmo caminho) e `validate`
/// (validação do backup importado) — nome base
/// `.tina-backup-<kind>-<uuid v4>`, já sem a extensão `.db` (o
/// `split(".db")` de `remove_staging_db`). Nenhum outro resíduo
/// passa por aqui: o único nome fora desse formato que a limpeza
/// pode produzir é o rótulo genérico `arquivo temporário do
/// backup` (sem nome de arquivo legível), que já vem nomeado no
/// texto limpo da limpeza e não é acrescentado de novo. Qualquer
/// outra forma — só pontos/hífens, palavra-marcador sem separador
/// (ex.: `sqlite`), kind desconhecido, UUID fora do formato v4
/// canônico minúsculo, caminho ou extensão — não é nomeada, em
/// vez de arriscar vazar caminho ou detalhe interno pela
/// combinação (menor n1 da auditoria da #254).
fn safe_residue_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".tina-backup-") else {
        return false;
    };
    let Some(uuid) = rest
        .strip_prefix("snapshot-")
        .or_else(|| rest.strip_prefix("validate-"))
    else {
        return false;
    };
    // UUID v4 canônico como `Uuid::new_v4` imprime: grupos
    // 8-4-4-4-12 em hexadecimal minúsculo, versão `4` e variante
    // `8`/`9`/`a`/`b`.
    let bytes = uuid.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(index, byte)| match index {
        8 | 13 | 18 | 23 => *byte == b'-',
        14 => *byte == b'4',
        19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
        _ => byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'),
    })
}

/// Remove só o ponto final simples de uma mensagem antes de
/// juntá-la com `;`, para a junção não gerar `.;`. Reticências e
/// qualquer sequência de pontos finais são preservadas como estão
/// (menor n2 da auditoria da #254, herdado do m4 da #252: o
/// `trim_end_matches('.')` comia os pontos legítimos).
fn trim_single_trailing_period(text: &str) -> &str {
    match text.strip_suffix('.') {
        Some(without) if !without.ends_with('.') => without,
        _ => text,
    }
}

/// Trecho da falha de limpeza que pode acompanhar a combinação:
/// validação limpa entra pelo texto de hoje (que já nomeia o
/// resíduo); qualquer outra forma — interna, contaminada ou
/// orientação conhecida — entra só pela forma segura de IPC, e o
/// resíduo que ela não nomeia é acrescentado pelo nome base, com a
/// orientação de apagar manualmente. Assim o resíduo nunca some
/// junto com um texto substituído, e nenhum texto cru atravessa.
fn cleanup_segment(failure: &StagingCleanupFailure) -> String {
    let classified = failure.error.ipc_message_classified("backup");
    let base = match &failure.error {
        TinaError::Validation(message) if !classified.genericized => message.clone(),
        _ => classified.text,
    };
    let missing: Vec<&str> = failure
        .residues
        .iter()
        .map(String::as_str)
        .filter(|name| safe_residue_name(name) && !base.contains(name))
        .collect();
    if missing.is_empty() {
        base
    } else {
        format!(
            "{}; não foi possível remover o arquivo temporário do backup ({}) do diretório de dados; apague esse resíduo manualmente",
            trim_single_trailing_period(&base),
            missing.join(", ")
        )
    }
}

/// Combina o desfecho principal com o da limpeza do staging sem
/// mascarar nenhum dos dois: erro principal continua sendo o erro
/// (com a falha de limpeza acrescentada), e sucesso principal com
/// limpeza falhada vira erro, em vez de sucesso silencioso com
/// resíduo em texto puro no diretório de dados.
///
/// Os dois lados entram só pela forma segura de IPC
/// (`ipc_message_classified`, sem comparar texto genérico): domínio
/// limpo mantém exatamente o texto de hoje, orientação conhecida
/// (ex.: recusa da NVIDIA sinalizada só pelo código) entra pela
/// orientação e não pelo texto cru, e erro interno ou contaminado
/// entra pela genérica do backup — embutir o texto cru numa
/// `Validation` faria a sanitização substituir a mensagem inteira
/// e o nome do resíduo se perderia na tela (menor m1 da auditoria
/// da #251; menores m1–m3 da auditoria da #252). A falha de
/// limpeza nomeia o resíduo pelo nome base mesmo quando o texto
/// dela é substituído (ver `cleanup_segment`), inclusive no
/// sucesso principal com limpeza interna ou contaminada.
fn with_staging_cleanup<T>(
    result: Result<T>,
    cleanup: std::result::Result<(), StagingCleanupFailure>,
) -> Result<T> {
    match (result, cleanup) {
        (result, Ok(())) => result,
        (Ok(_), Err(failure)) => {
            // Desfecho comum inalterado: validação limpa que já
            // nomeia o resíduo volta como está. Qualquer outra
            // forma vira a combinação segura com o resíduo nomeado.
            let segment = cleanup_segment(&failure);
            match &failure.error {
                TinaError::Validation(message) if segment == *message => Err(failure.error),
                _ => Err(validation(segment)),
            }
        }
        (Err(error), Err(failure)) => Err(validation(format!(
            "{}; além disso, {}",
            trim_single_trailing_period(&error.ipc_message_classified("backup").text),
            cleanup_segment(&failure)
        ))),
    }
}

/// Grava `bytes` em arquivo novo, sem sobrescrever nada existente:
/// `create_new` falha se o caminho já existir. Devolve se o arquivo
/// chegou a ser criado por esta chamada (para a limpeza nunca apagar
/// arquivo de outra origem numa colisão).
fn write_new_file(path: &Path, bytes: &[u8]) -> (bool, Result<()>) {
    use std::io::Write;
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => file,
        Err(error) => return (false, Err(error.into())),
    };
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    (true, result.map_err(TinaError::from))
}

/// Extensão dos arquivos de backup completo.
pub const BACKUP_EXTENSION: &str = "tina-backup";

/// Destino final da exportação a partir do caminho escolhido na tela:
/// garante a extensão `.tina-backup` e nunca sobrescreve arquivo
/// existente (o diálogo de salvar do Windows confirma sobrescrita, mas
/// o núcleo recusa destino ocupado; aqui o nome ganha sufixo `-2`,
/// `-3`… e a tela mostra o caminho final real).
pub fn backup_export_destination(requested: &Path) -> PathBuf {
    let with_extension = if requested
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(BACKUP_EXTENSION))
    {
        requested.to_path_buf()
    } else {
        let mut name = requested.as_os_str().to_os_string();
        name.push(format!(".{BACKUP_EXTENSION}"));
        PathBuf::from(name)
    };
    if !with_extension.exists() {
        return with_extension;
    }
    let parent = with_extension.parent().map(Path::to_path_buf);
    let stem = with_extension
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "tina-backup".to_string());
    for suffix in 2..=999 {
        let candidate_name = format!("{stem}-{suffix}.{BACKUP_EXTENSION}");
        let candidate = match &parent {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(candidate_name),
            _ => PathBuf::from(candidate_name),
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    // 998 nomes ocupados: nome único improvável de colidir; se colidir,
    // o núcleo recusa sem sobrescrever, como sempre.
    let fallback = format!("{stem}-{}.{BACKUP_EXTENSION}", uuid::Uuid::new_v4());
    match &parent {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(fallback),
        _ => PathBuf::from(fallback),
    }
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
async fn validate_database_file(
    path: &Path,
    expected_installation_id: &str,
    expected_owner_uuid: &str,
) -> Result<i64> {
    let pool = open_pool(path, false, true).await.map_err(|_| {
        validation("o banco dentro do backup não pôde ser aberto; nada foi importado")
    })?;
    let result = validate_database_pool(&pool, expected_installation_id, expected_owner_uuid).await;
    pool.close().await;
    result
}

async fn validate_database_pool(
    pool: &SqlitePool,
    expected_installation_id: &str,
    expected_owner_uuid: &str,
) -> Result<i64> {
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
    // Identidade completa contra o banco: id E proprietário. Manifesto e
    // configuração coerentes entre si não bastam se divergirem do banco.
    let owner_uuid: Option<String> =
        sqlx::query_scalar("SELECT owner_uuid FROM installations WHERE id = ?")
            .bind(expected_installation_id)
            .fetch_optional(pool)
            .await
            .map_err(|_| validation("o banco do backup não é um banco da Tina"))?;
    match owner_uuid {
        Some(owner) if owner == expected_owner_uuid => {}
        _ => {
            return Err(validation(
                "a identidade da instalação do backup não confere com o banco",
            ));
        }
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
    let executed = sqlx::query(&format!("VACUUM INTO '{escaped}'"))
        .execute(pool)
        .await;
    if executed.is_err() || !snapshot_path.is_file() {
        // O caminho não existia antes (conferido acima): qualquer
        // resíduo parcial é desta operação e sai daqui. Se a remoção
        // falhar, o erro do snapshot continua nomeado e o resíduo
        // também, sem um mascarar o outro.
        return with_staging_cleanup(
            Err(validation("não foi possível gerar o snapshot do banco")),
            remove_staging_db(snapshot_path),
        );
    }
    Ok(())
}

/// Monta os bytes do arquivo de backup (cabeçalho + manifesto e itens
/// cifrados) a partir do manifesto e dos itens já conferidos.
fn encrypt_backup_bytes(
    manifest: &BackupManifest,
    db_bytes: &[u8],
    config_bytes: &[u8],
    password: &str,
) -> Result<Vec<u8>> {
    let manifest_bytes = serde_json::to_vec(manifest)
        .map_err(|_| validation("não foi possível preparar o manifesto do backup"))?;
    let mut payload =
        Vec::with_capacity(4 + manifest_bytes.len() + db_bytes.len() + config_bytes.len());
    payload.extend_from_slice(&(manifest_bytes.len() as u32).to_le_bytes());
    payload.extend_from_slice(&manifest_bytes);
    payload.extend_from_slice(db_bytes);
    payload.extend_from_slice(config_bytes);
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
        argon2_m_cost_kib: Params::DEFAULT_M_COST,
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
    Ok(file_bytes)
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
    // Mesmo alinhamento da validação: sem diretório de dados não há
    // onde gerar o snapshot dentro dos dados, e a exportação recusa
    // em vez de cair em caminho relativo ao diretório de trabalho
    // (ou no temporário do sistema). Recusa antes de qualquer escrita.
    if config.data_dir.as_os_str().is_empty() {
        return Err(validation(
            "diretório de dados da instalação não configurado para exportar o backup",
        ));
    }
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

    // Snapshot consistente dentro do diretório de dados (onde o banco já
    // vive), nunca no temporário do sistema; validado antes de cifrar.
    std::fs::create_dir_all(&config.data_dir)?;
    let snapshot_path = staging_db_path(&config.data_dir, "snapshot");
    let mut snapshot_created = false;
    let snapshot_result = async {
        vacuum_into(pool, &snapshot_path).await?;
        snapshot_created = true;
        let schema_version =
            validate_database_file(&snapshot_path, &config.installation_id, &config.owner_uuid)
                .await?;
        let db_bytes = std::fs::read(&snapshot_path)?;
        Ok::<(i64, Vec<u8>), TinaError>((schema_version, db_bytes))
    }
    .await;
    // Limpeza do snapshot antes de gravar o destino: se a remoção
    // falhar, a exportação falha nomeando o resíduo em vez de
    // declarar sucesso com cópia em texto puro sobrando nos dados.
    let cleanup = if snapshot_created {
        remove_staging_db(&snapshot_path)
    } else {
        Ok(())
    };
    let (schema_version, db_bytes) = with_staging_cleanup(snapshot_result, cleanup)?;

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
    let file_bytes = encrypt_backup_bytes(&manifest, &db_bytes, &config_bytes, password)?;

    // Escrita sem sobrescrever: create_new falha se o destino apareceu.
    // Em erro, só remove o destino se foi esta exportação que o criou
    // (nunca apaga arquivo criado por outro processo numa corrida).
    let mut created = false;
    let write_result = (|| -> Result<()> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        created = true;
        file.write_all(&file_bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        if created {
            let _ = std::fs::remove_file(destination);
        }
        return Err(error);
    }

    // Autoverificação: relê do disco e decifra o arquivo gravado antes de
    // declarar sucesso. Se não conferir, o arquivo é removido.
    let verified = std::fs::read(destination).ok().filter(|reread| {
        reread == &file_bytes
            && matches!(
                decrypt_backup_bytes(reread, password),
                Ok((read_manifest, _)) if read_manifest == manifest
            )
    });
    if verified.is_none() {
        let _ = std::fs::remove_file(destination);
        return Err(validation(
            "o backup gravado não passou na autoverificação e foi removido",
        ));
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
    // Teto do cabeçalho antes de qualquer autenticação: ele só carrega
    // parâmetros criptográficos, nunca precisa de mais que alguns KiB.
    const MAX_HEADER_BYTES: usize = 64 * 1024;
    let header_len = u32::from_le_bytes(
        file_bytes[MAGIC.len()..MAGIC.len() + 4]
            .try_into()
            .map_err(|_| invalid())?,
    ) as usize;
    if header_len > MAX_HEADER_BYTES {
        return Err(invalid());
    }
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
    // Além dos tetos individuais, teto do trabalho combinado (memória x
    // passagens): 256 MiB x t=10 num cabeçalho forjado travaria a leitura.
    let argon2_work_kib = u64::from(header.argon2_m_cost_kib) * u64::from(header.argon2_t_cost);
    if !(8 * 1024..=256 * 1024).contains(&header.argon2_m_cost_kib)
        || !(1..=10).contains(&header.argon2_t_cost)
        || !(1..=8).contains(&header.argon2_p_cost)
        || argon2_work_kib > 512 * 1024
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
/// `data_dir` é o diretório de dados da instalação: o banco candidato
/// é gravado em staging dentro dele (nunca no temporário do sistema)
/// e removido ao fim, em sucesso ou erro.
pub async fn validate_backup(
    path: &Path,
    password: &str,
    data_dir: &Path,
) -> Result<BackupManifest> {
    Ok(validate_backup_items(path, password, data_dir).await?.0)
}

/// Validação completa devolvendo também os itens decifrados da mesma
/// leitura, para a importação não reler o arquivo (janela de troca entre
/// validar e importar). O staging do banco candidato fica dentro de
/// `data_dir`, com nome único que nunca sobrescreve arquivo existente.
async fn validate_backup_items(
    path: &Path,
    password: &str,
    data_dir: &Path,
) -> Result<(BackupManifest, Vec<(String, Vec<u8>)>)> {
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

    // Banco candidato em staging dentro do diretório de dados da
    // instalação (mesma área do `tina.db` e de `backups/`), nunca no
    // temporário do sistema: um crash no meio não deixa cópia em
    // texto puro fora dos dados. Nome oculto e único, escrita sem
    // sobrescrever e limpeza (com sidecars) em todo desfecho
    // alcançável, sucesso ou erro.
    if data_dir.as_os_str().is_empty() {
        return Err(validation(
            "diretório de dados da instalação não configurado para validar o backup",
        ));
    }
    std::fs::create_dir_all(data_dir)?;
    let staging = staging_db_path(data_dir, "validate");
    let (created, write) = write_new_file(&staging, db_bytes);
    let result = match write {
        Ok(()) => {
            validate_database_file(&staging, &manifest.installation_id, &manifest.owner_uuid).await
        }
        Err(error) => Err(error),
    };
    let cleanup = if created {
        remove_staging_db(&staging)
    } else {
        Ok(())
    };
    let schema_version = with_staging_cleanup(result, cleanup)?;
    if schema_version != manifest.schema_version {
        return Err(validation(
            "a versão de schema do manifesto não confere com o banco do backup",
        ));
    }
    Ok((manifest, items))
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
    // Validação completa antes de qualquer escrita no destino, reusando
    // os itens decifrados dessa mesma leitura.
    let (manifest, items) = validate_backup_items(path, password, target_dir).await?;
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
    // `create_dir` (não `create_dir_all`): numa colisão improvável de
    // nome, falha em vez de reusar diretório existente e sobrescrever
    // o que estiver dentro dele.
    std::fs::create_dir(&staging_dir)?;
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
    validate_database_file(&staged_db, &manifest.installation_id, &manifest.owner_uuid).await?;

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

    // Troca com caminho de volta (ver swap_imported_files): banco, WAL/SHM
    // e configuração anteriores só somem depois da verificação no lugar.
    let installation_id = manifest.installation_id.clone();
    let owner_uuid = manifest.owner_uuid.clone();
    swap_imported_files(
        target_dir,
        staging_dir,
        &staged_db,
        &staged_config,
        pre_backup_config.as_deref(),
        move |db_path| {
            let installation_id = installation_id.clone();
            let owner_uuid = owner_uuid.clone();
            async move {
                validate_database_file(&db_path, &installation_id, &owner_uuid)
                    .await
                    .map(|_| ())
            }
        },
    )
    .await?;

    Ok(BackupImportOutcome {
        manifest: manifest.clone(),
        target_dir: target_dir.to_path_buf(),
        pre_backup_db,
        pre_backup_config,
    })
}

/// Troca banco e configuração do destino pelos arquivos em staging e
/// verifica o banco já no lugar (`verify`), com rollback completo em
/// qualquer falha:
///
/// - banco, WAL e SHM atuais são **movidos** para o staging (nunca
///   apagados antes da verificação) e devolvidos byte a byte no rollback,
///   para transações ainda só no WAL não sumirem do banco restaurado;
/// - se havia `tina.toml` anterior, a cópia prévia volta por cima; se não
///   havia, a configuração importada é removida, para não sobrar
///   identidade da instalação importada sobre o banco antigo.
///
/// No sucesso, banco/WAL/SHM anteriores ficam no staging e somem com a
/// limpeza dele pelo chamador (o backup prévio verificado já existe).
async fn swap_imported_files<F, Fut>(
    target_dir: &Path,
    staging_dir: &Path,
    staged_db: &Path,
    staged_config: &Path,
    pre_backup_config: Option<&Path>,
    verify: F,
) -> Result<()>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let current_db = target_dir.join(DB_ENTRY);
    let current_config = target_dir.join("tina.toml");
    let moved_db = staging_dir.join("tina.db.anterior");
    let had_db = current_db.is_file();
    // (arquivo movido no staging, caminho original no destino)
    let mut moved_sidecars: Vec<(PathBuf, PathBuf)> = Vec::new();

    let swap = async {
        if had_db {
            std::fs::rename(&current_db, &moved_db)?;
        }
        // WAL/SHM do banco antigo não acompanham o novo, mas vão para o
        // staging em vez de serem apagados: o rollback os devolve.
        for suffix in ["-wal", "-shm"] {
            let sidecar = target_dir.join(format!("{DB_ENTRY}{suffix}"));
            if sidecar.is_file() {
                let moved = staging_dir.join(format!("{DB_ENTRY}{suffix}.anterior"));
                std::fs::rename(&sidecar, &moved)?;
                moved_sidecars.push((moved, sidecar));
            }
        }
        std::fs::rename(staged_db, &current_db)?;
        std::fs::rename(staged_config, &current_config)?;
        verify(current_db.clone()).await
    }
    .await;

    if let Err(error) = swap {
        // Rollback: remove o que entrou (banco novo, sidecars que a
        // verificação possa ter criado e configuração importada) e
        // devolve banco, WAL/SHM e configuração anteriores.
        let _ = std::fs::remove_file(&current_db);
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(target_dir.join(format!("{DB_ENTRY}{suffix}")));
        }
        if had_db && moved_db.is_file() {
            let _ = std::fs::rename(&moved_db, &current_db);
        }
        for (moved, original) in &moved_sidecars {
            if moved.is_file() {
                let _ = std::fs::rename(moved, original);
            }
        }
        match pre_backup_config {
            Some(previous_config) => {
                let _ = std::fs::copy(previous_config, &current_config);
            }
            None => {
                // Não havia configuração anterior: a importada não pode
                // sobrar apontando para o banco antigo restaurado.
                let _ = std::fs::remove_file(&current_config);
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::Database;

    const SENHA: &str = "senha-do-backup-de-teste-2026";

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tina-backup-unit-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Bytes de um banco descartável com a instalação/proprietário dados.
    async fn seeded_db_bytes(dir: &Path, installation_id: &str, owner_uuid: &str) -> Vec<u8> {
        let database = Database::open(&dir.join("origem.db")).await.unwrap();
        sqlx::query(
            "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
             VALUES (?, 'Tina', ?, '0.1.0', ?)",
        )
        .bind(installation_id)
        .bind(dir.to_string_lossy().as_ref())
        .bind(owner_uuid)
        .execute(database.pool())
        .await
        .unwrap();
        let snapshot = dir.join("snapshot.db");
        vacuum_into(database.pool(), &snapshot).await.unwrap();
        std::fs::read(&snapshot).unwrap()
    }

    /// Backup montado à mão: manifesto e configuração coerentes entre si
    /// com `manifest_owner`, sobre os bytes de banco dados.
    fn crafted_backup(
        dir: &Path,
        db_bytes: &[u8],
        installation_id: &str,
        manifest_owner: &str,
        schema_version: i64,
    ) -> PathBuf {
        let defaults = AppConfig::default();
        let exported = ExportedConfig {
            installation_id: installation_id.to_string(),
            owner_uuid: manifest_owner.to_string(),
            nvidia: defaults.nvidia,
            security: defaults.security,
            features: defaults.features,
        };
        let config_bytes = serde_json::to_vec(&exported).unwrap();
        let manifest = BackupManifest {
            format_version: BACKUP_FORMAT_VERSION,
            created_at: chrono::Utc::now().to_rfc3339(),
            app_version: crate::VERSION.to_string(),
            schema_version,
            installation_id: installation_id.to_string(),
            owner_uuid: manifest_owner.to_string(),
            entries: vec![
                BackupEntry {
                    name: DB_ENTRY.to_string(),
                    size_bytes: db_bytes.len() as u64,
                    sha256: sha256_hex(db_bytes),
                },
                BackupEntry {
                    name: CONFIG_ENTRY.to_string(),
                    size_bytes: config_bytes.len() as u64,
                    sha256: sha256_hex(&config_bytes),
                },
            ],
            secrets_excluded: Vec::new(),
        };
        let bytes = encrypt_backup_bytes(&manifest, db_bytes, &config_bytes, SENHA).unwrap();
        let path = dir.join("montado.tina-backup");
        std::fs::write(&path, &bytes).unwrap();
        path
    }

    #[tokio::test]
    async fn owner_diverging_from_database_is_rejected_without_touching_target() {
        // B1: manifesto e config.json coerentes entre si, mas o
        // proprietário não é o do banco dentro do backup.
        let dir = temp_dir("owner-divergente");
        let installation_id = format!("backup-installation-{}", uuid::Uuid::new_v4());
        let db_bytes = seeded_db_bytes(&dir, &installation_id, "proprietario-do-banco").await;
        let backup = crafted_backup(
            &dir,
            &db_bytes,
            &installation_id,
            "proprietario-que-nao-esta-no-banco",
            current_schema_version(),
        );

        assert!(validate_backup(&backup, SENHA, &dir).await.is_err());

        let target = temp_dir("owner-divergente-target");
        std::fs::write(target.join("tina.db"), b"banco-anterior").unwrap();
        std::fs::write(target.join("tina.toml"), b"config-anterior").unwrap();
        assert!(import_backup(&backup, SENHA, &target, IMPORT_CONFIRMATION)
            .await
            .is_err());
        assert_eq!(
            std::fs::read(target.join("tina.db")).unwrap(),
            b"banco-anterior"
        );
        assert_eq!(
            std::fs::read(target.join("tina.toml")).unwrap(),
            b"config-anterior"
        );
        assert!(!target.join("backups").exists());
    }

    #[tokio::test]
    async fn newer_schema_manifest_is_rejected() {
        let dir = temp_dir("schema-novo");
        let installation_id = format!("backup-installation-{}", uuid::Uuid::new_v4());
        let db_bytes = seeded_db_bytes(&dir, &installation_id, "proprietario-do-banco").await;
        let backup = crafted_backup(
            &dir,
            &db_bytes,
            &installation_id,
            "proprietario-do-banco",
            current_schema_version() + 1,
        );
        assert!(validate_backup(&backup, SENHA, &dir).await.is_err());
    }

    #[test]
    fn forged_header_limits_are_rejected_before_kdf() {
        // header_len absurdo: recusado sem tentar ler/autenticar.
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        bytes.push(0);
        assert!(decrypt_backup_bytes(&bytes, SENHA).is_err());

        // Trabalho Argon2 combinado absurdo (256 MiB x t=10): recusado
        // antes de derivar a chave.
        let header = format!(
            "{{\"format_version\":1,\"kdf\":\"argon2id\",\"cipher\":\"aes-256-gcm\",\
             \"salt_hex\":\"{}\",\"nonce_hex\":\"{}\",\"argon2_m_cost_kib\":262144,\
             \"argon2_t_cost\":10,\"argon2_p_cost\":1}}",
            "00".repeat(16),
            "00".repeat(12)
        );
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
        bytes.extend_from_slice(header.as_bytes());
        bytes.push(0);
        assert!(decrypt_backup_bytes(&bytes, SENHA).is_err());
    }

    #[test]
    fn staging_db_path_fica_dentro_do_diretorio_de_dados() {
        let data_dir = temp_dir("staging-path");
        let staging = staging_db_path(&data_dir, "validate");
        // Dentro dos dados da instalação, nunca no temporário do
        // sistema, e com nome que não é o banco ativo.
        assert_eq!(staging.parent(), Some(data_dir.as_path()));
        assert_ne!(staging, data_dir.join(DB_ENTRY));
        let name = staging.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with(".tina-backup-validate-"), "{name}");
        assert!(name.ends_with(".db"), "{name}");
        // Nomes únicos: duas validações não colidem entre si.
        assert_ne!(staging, staging_db_path(&data_dir, "validate"));
    }

    #[test]
    fn write_new_file_nunca_sobrescreve_existente() {
        let dir = temp_dir("write-new");
        let path = dir.join("existente.db");
        std::fs::write(&path, b"conteudo-anterior").unwrap();
        let (created, result) = write_new_file(&path, b"novo-conteudo");
        assert!(!created);
        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"conteudo-anterior");

        let fresh = dir.join("novo.db");
        let (created, result) = write_new_file(&fresh, b"novo-conteudo");
        assert!(created);
        result.unwrap();
        assert_eq!(std::fs::read(&fresh).unwrap(), b"novo-conteudo");
        // Limpeza remove o staging e os sidecars ao lado dele.
        for suffix in ["-wal", "-shm", "-journal"] {
            std::fs::write(dir.join(format!("novo.db{suffix}")), b"sidecar").unwrap();
        }
        remove_staging_db(&fresh).unwrap();
        assert!(!fresh.exists());
        for suffix in ["-wal", "-shm", "-journal"] {
            assert!(!dir.join(format!("novo.db{suffix}")).exists());
        }
    }

    fn staging_residues(data_dir: &Path) -> Vec<String> {
        std::fs::read_dir(data_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains("tina-backup-validate"))
            .collect()
    }

    #[tokio::test]
    async fn validate_staging_dentro_dos_dados_e_removido_no_sucesso_e_no_erro() {
        // Sucesso: staging nasce no diretório de dados informado e
        // some ao fim, sem tocar no banco ativo que vive lá.
        let dir = temp_dir("validate-staging");
        let data_dir = temp_dir("validate-staging-dados");
        std::fs::write(data_dir.join(DB_ENTRY), b"banco-ativo").unwrap();
        let installation_id = format!("backup-installation-{}", uuid::Uuid::new_v4());
        let db_bytes = seeded_db_bytes(&dir, &installation_id, "proprietario-do-banco").await;
        let backup = crafted_backup(
            &dir,
            &db_bytes,
            &installation_id,
            "proprietario-do-banco",
            current_schema_version(),
        );
        validate_backup(&backup, SENHA, &data_dir).await.unwrap();
        assert!(staging_residues(&data_dir).is_empty());
        assert_eq!(
            std::fs::read(data_dir.join(DB_ENTRY)).unwrap(),
            b"banco-ativo"
        );

        // Erro depois do staging (proprietário divergente do banco):
        // o resíduo também é removido e o banco ativo fica intacto.
        let divergente = crafted_backup(
            &dir,
            &db_bytes,
            &installation_id,
            "proprietario-que-nao-esta-no-banco",
            current_schema_version(),
        );
        assert!(validate_backup(&divergente, SENHA, &data_dir)
            .await
            .is_err());
        assert!(staging_residues(&data_dir).is_empty());
        assert_eq!(
            std::fs::read(data_dir.join(DB_ENTRY)).unwrap(),
            b"banco-ativo"
        );
    }

    fn residues_containing(data_dir: &Path, marker: &str) -> Vec<String> {
        std::fs::read_dir(data_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(marker))
            .collect()
    }

    #[tokio::test]
    async fn export_recusa_data_dir_vazio_sem_escrever_nada() {
        // M1/M2 da auditoria da #249: a exportação recusa `data_dir`
        // vazio igual à validação, em vez de gerar o snapshot em
        // caminho relativo ao diretório de trabalho. A recusa vem
        // antes de qualquer escrita: nem o diretório do destino nasce.
        let dir = temp_dir("export-data-dir-vazio");
        let installation_id = format!("backup-installation-{}", uuid::Uuid::new_v4());
        let database = Database::open(&dir.join(DB_ENTRY)).await.unwrap();
        sqlx::query(
            "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
             VALUES (?, 'Tina', ?, '0.1.0', 'proprietario-do-banco')",
        )
        .bind(&installation_id)
        .bind(dir.to_string_lossy().as_ref())
        .execute(database.pool())
        .await
        .unwrap();
        let mut config = AppConfig::default();
        config.data_dir = PathBuf::new();
        config.installation_id = installation_id;
        config.owner_uuid = "proprietario-do-banco".to_string();
        let destination = dir.join("nao-criar").join("backup.tina-backup");

        let error = export_backup(database.pool(), &config, &destination, SENHA)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("diretório de dados da instalação não configurado para exportar"),
            "{error}"
        );
        assert!(!destination.exists());
        assert!(!dir.join("nao-criar").exists());
    }

    #[tokio::test]
    async fn validate_recusa_data_dir_vazio() {
        // M2 da auditoria da #249: teste direto da recusa que a
        // validação já fazia, sem staging em caminho relativo.
        let dir = temp_dir("validate-data-dir-vazio");
        let installation_id = format!("backup-installation-{}", uuid::Uuid::new_v4());
        let db_bytes = seeded_db_bytes(&dir, &installation_id, "proprietario-do-banco").await;
        let backup = crafted_backup(
            &dir,
            &db_bytes,
            &installation_id,
            "proprietario-do-banco",
            current_schema_version(),
        );
        let error = validate_backup(&backup, SENHA, Path::new(""))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("diretório de dados da instalação não configurado para validar"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn export_snapshot_removido_no_sucesso_e_no_erro() {
        // M2 da auditoria da #249: limpeza do snapshot da exportação
        // provada direto, no sucesso e no erro depois do snapshot
        // (identidade divergente), sem resíduo e sem destino no erro.
        let dir = temp_dir("export-snapshot-limpeza");
        let installation_id = format!("backup-installation-{}", uuid::Uuid::new_v4());
        let database = Database::open(&dir.join(DB_ENTRY)).await.unwrap();
        sqlx::query(
            "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
             VALUES (?, 'Tina', ?, '0.1.0', 'proprietario-do-banco')",
        )
        .bind(&installation_id)
        .bind(dir.to_string_lossy().as_ref())
        .execute(database.pool())
        .await
        .unwrap();
        let mut config = AppConfig::default();
        config.data_dir = dir.clone();
        config.database_path = dir.join(DB_ENTRY);
        config.installation_id = installation_id;
        config.owner_uuid = "proprietario-do-banco".to_string();

        let destination = dir.join("ok.tina-backup");
        export_backup(database.pool(), &config, &destination, SENHA)
            .await
            .unwrap();
        assert!(destination.is_file());
        assert!(residues_containing(&dir, "tina-backup-snapshot").is_empty());

        config.owner_uuid = "proprietario-divergente".to_string();
        let failed_destination = dir.join("falha.tina-backup");
        assert!(
            export_backup(database.pool(), &config, &failed_destination, SENHA)
                .await
                .is_err()
        );
        assert!(!failed_destination.exists());
        assert!(residues_containing(&dir, "tina-backup-snapshot").is_empty());
    }

    #[test]
    fn remove_staging_db_falha_e_nomeada_sem_apagar_alheio() {
        // M3 da auditoria da #249: falha de remoção não é mais
        // ignorada em silêncio. Ausente não é erro; presente mas
        // irremovível como arquivo (diretório no caminho) devolve
        // erro nomeando o resíduo, sem remoção recursiva do que não
        // é arquivo desta operação, e os sidecars removíveis saem.
        let dir = temp_dir("remove-staging-erro");
        remove_staging_db(&dir.join(".tina-backup-validate-ausente.db")).unwrap();

        let staging = dir.join(".tina-backup-validate-preso.db");
        std::fs::create_dir(&staging).unwrap();
        std::fs::write(dir.join(".tina-backup-validate-preso.db-wal"), b"sidecar").unwrap();
        let error = remove_staging_db(&staging).unwrap_err().error;
        assert!(
            error.to_string().contains(".tina-backup-validate-preso"),
            "{error}"
        );
        assert!(error.to_string().contains("apague esse resíduo"), "{error}");
        // A orientação atravessa a sanitização IPC (sem caminho).
        assert!(
            error.ipc_message("backup").contains("resíduo"),
            "{}",
            error.ipc_message("backup")
        );
        assert!(staging.is_dir());
        assert!(!dir.join(".tina-backup-validate-preso.db-wal").exists());
    }

    #[test]
    fn with_staging_cleanup_nao_mascara_erro_principal() {
        // M3: erro principal e falha de limpeza aparecem juntos;
        // sucesso com limpeza falhada vira erro; limpeza ok não
        // muda o desfecho principal.
        let cleanup_failure = |message: &str| StagingCleanupFailure {
            residues: Vec::new(),
            error: validation(message),
        };
        let combined = with_staging_cleanup::<()>(
            Err(validation("erro principal do backup")),
            Err(cleanup_failure("resíduo temporário ficou nos dados")),
        )
        .unwrap_err();
        assert!(
            combined.to_string().contains("erro principal"),
            "{combined}"
        );
        assert!(
            combined.to_string().contains("resíduo temporário"),
            "{combined}"
        );

        let success_with_residue = with_staging_cleanup(
            Ok(()),
            Err(cleanup_failure("resíduo temporário ficou nos dados")),
        )
        .unwrap_err();
        assert!(
            success_with_residue.to_string().contains("resíduo"),
            "{success_with_residue}"
        );

        assert!(with_staging_cleanup(Ok(7), Ok(())).unwrap() == 7);
        let principal_only =
            with_staging_cleanup::<()>(Err(validation("erro principal do backup")), Ok(()))
                .unwrap_err();
        assert!(principal_only.to_string().contains("erro principal"));
        assert!(!principal_only.to_string().contains("além disso"));
    }

    #[test]
    fn with_staging_cleanup_erro_interno_preserva_residuo_na_tela() {
        // Menor m1 da auditoria da #251: erro principal interno
        // (I/O ou banco) combinado com falha de limpeza não pode
        // embutir o texto interno na `Validation`, senão a
        // sanitização IPC troca tudo pela mensagem genérica e o
        // nome do resíduo some da tela. O resíduo (só nome base,
        // sem caminho nem extensão) precisa atravessar, sem vazar
        // detalhe interno.
        let dir = temp_dir("cleanup-erro-interno");
        let staging = dir.join(".tina-backup-validate-preso-interno.db");
        std::fs::create_dir(&staging).unwrap();
        let cleanup = || remove_staging_db(&staging);

        let internos: Vec<TinaError> = vec![
            TinaError::Io(std::io::Error::other(
                "falha em /home/usuario/dados/tina.db segredo-interno",
            )),
            TinaError::Database(sqlx::Error::Io(std::io::Error::other(
                "falha em /home/usuario/dados/tina.db segredo-interno",
            ))),
            // Domínio contaminado com detalhe interno genericiza
            // no IPC do mesmo jeito e também não pode levar o
            // resíduo junto.
            validation("erro de I/O: /home/usuario/dados/tina.db segredo-interno"),
        ];
        for principal in internos {
            let combined = with_staging_cleanup::<()>(Err(principal), cleanup()).unwrap_err();
            let tela = combined.ipc_message("backup");
            assert!(
                tela.contains(".tina-backup-validate-preso-interno"),
                "{tela}"
            );
            assert!(tela.contains("apague esse resíduo"), "{tela}");
            for vazamento in [
                "/home/",
                ".db",
                "segredo-interno",
                "erro de I/O",
                "erro de banco de dados",
            ] {
                assert!(!tela.contains(vazamento), "{vazamento} vazou em: {tela}");
            }
        }
        // Menor m2 da auditoria da #252: principal `Other` com
        // orientação conhecida entra pela orientação de IPC, não
        // pelo texto cru do código, e o resíduo atravessa junto.
        let combined =
            with_staging_cleanup::<()>(Err(TinaError::Other("NVIDIA HTTP 401".into())), cleanup())
                .unwrap_err();
        let tela = combined.ipc_message("backup");
        assert!(tela.contains("recusou a chave"), "{tela}");
        assert!(!tela.contains("HTTP 401"), "{tela}");
        assert!(
            tela.contains(".tina-backup-validate-preso-interno"),
            "{tela}"
        );
        assert!(staging.is_dir());
    }

    #[test]
    fn with_staging_cleanup_limpeza_contaminada_preserva_residuo_na_tela() {
        // Menor m3 da auditoria da #252: a falha de limpeza também
        // pode ser o lado substituído — validação contaminada ou
        // erro interno fora de `Validation`. O nome base do
        // resíduo (dado à parte do texto) precisa aparecer na
        // tela com a orientação de apagar, sem vazar caminho,
        // extensão nem segredo, com erro principal e também no
        // sucesso principal.
        let residues =
            || vec![".tina-backup-validate-123e4567-e89b-42d3-a456-426614174000".to_string()];
        let limpezas: Vec<fn() -> TinaError> = vec![
            || validation("não foi possível remover /home/usuario/dados/tina.db segredo-interno"),
            || {
                TinaError::Io(std::io::Error::other(
                    "falha em /home/usuario/dados/tina.db segredo-interno",
                ))
            },
            || TinaError::Other("NVIDIA HTTP 401".into()),
        ];
        for limpeza in limpezas {
            for principal in [
                Some(validation("erro principal do backup")),
                None, // sucesso principal com limpeza falhada
            ] {
                let failure = StagingCleanupFailure {
                    residues: residues(),
                    error: limpeza(),
                };
                let combined = match principal {
                    Some(error) => with_staging_cleanup::<()>(Err(error), Err(failure)),
                    None => with_staging_cleanup(Ok(()), Err(failure)),
                }
                .unwrap_err();
                let tela = combined.ipc_message("backup");
                assert!(
                    tela.contains(".tina-backup-validate-123e4567-e89b-42d3-a456-426614174000"),
                    "{tela}"
                );
                assert!(tela.contains("apague esse resíduo"), "{tela}");
                for vazamento in ["/home/", ".db", "segredo-interno", "HTTP 401"] {
                    assert!(!tela.contains(vazamento), "{vazamento} vazou em: {tela}");
                }
            }
        }
    }

    #[test]
    fn safe_residue_name_so_aceita_formato_gerado_pelos_chamadores() {
        // Menor n1 da auditoria da #254: só o nome base que os
        // chamadores realmente geram (`.tina-backup-<kind>-<uuid
        // v4>`, kinds `snapshot` e `validate`) pode ser nomeado na
        // tela; qualquer outra forma fica de fora da combinação.
        for kind in ["snapshot", "validate"] {
            let gerado = format!(".tina-backup-{kind}-{}", uuid::Uuid::new_v4());
            assert!(safe_residue_name(&gerado), "{gerado}");
        }
        assert!(safe_residue_name(
            ".tina-backup-snapshot-123e4567-e89b-42d3-a456-426614174000"
        ));
        for recusado in [
            "",
            "...",
            "---",
            ".-.-",
            "sqlite",
            "arquivo temporário do backup",
            ".tina-backup-validate-preso-limpeza",
            ".tina-backup-outro-123e4567-e89b-42d3-a456-426614174000",
            ".tina-backup-validate-123E4567-E89B-42D3-A456-426614174000",
            ".tina-backup-validate-123e4567e89b42d3a456426614174000",
            ".tina-backup-validate-123e4567-e89b-12d3-a456-426614174000",
            ".tina-backup-validate-123e4567-e89b-42d3-c456-426614174000",
            ".tina-backup-validate-123e4567-e89b-42d3-a456-42661417400",
            ".tina-backup-validate-123e4567-e89b-42d3-a456-426614174000.db",
            "/home/usuario/dados/.tina-backup-validate-123e4567-e89b-42d3-a456-426614174000",
            "tina-backup-validate-123e4567-e89b-42d3-a456-426614174000",
        ] {
            assert!(!safe_residue_name(recusado), "{recusado}");
        }
    }

    #[test]
    fn juncao_preserva_reticencias_e_remove_so_ponto_final_simples() {
        // Menor n2 da auditoria da #254: a junção principal+limpeza
        // (e a base do segmento de limpeza) remove no máximo o
        // ponto final simples que geraria `.;`; reticências de
        // mensagem limpa atravessam intactas.
        assert_eq!(
            trim_single_trailing_period("erro principal."),
            "erro principal"
        );
        assert_eq!(trim_single_trailing_period("aguarde..."), "aguarde...");
        assert_eq!(
            trim_single_trailing_period("erro principal"),
            "erro principal"
        );
        assert_eq!(trim_single_trailing_period("."), "");
        assert_eq!(trim_single_trailing_period(".."), "..");

        let cleanup_failure = || StagingCleanupFailure {
            residues: Vec::new(),
            error: validation("resíduo temporário ficou nos dados"),
        };
        for (principal, esperado) in [
            ("erro principal.", "erro principal; além disso,"),
            ("aguarde...", "aguarde...; além disso,"),
            ("erro principal", "erro principal; além disso,"),
        ] {
            let combined =
                with_staging_cleanup::<()>(Err(validation(principal)), Err(cleanup_failure()))
                    .unwrap_err()
                    .to_string();
            assert!(combined.contains(esperado), "{combined}");
            assert!(!combined.contains(".;"), "{combined}");
        }
    }

    fn swap_fixture(name: &str, with_previous_config: bool) -> (PathBuf, PathBuf, Option<PathBuf>) {
        let target = temp_dir(name);
        let staging = target.join(".tina-import-teste");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(target.join("tina.db"), b"banco-anterior").unwrap();
        std::fs::write(target.join("tina.db-wal"), b"wal-anterior").unwrap();
        std::fs::write(target.join("tina.db-shm"), b"shm-anterior").unwrap();
        std::fs::write(staging.join("tina.db"), b"banco-importado").unwrap();
        std::fs::write(staging.join("tina.toml"), b"config-importada").unwrap();
        let pre_backup_config = if with_previous_config {
            std::fs::write(target.join("tina.toml"), b"config-anterior").unwrap();
            let backups = target.join("backups");
            std::fs::create_dir_all(&backups).unwrap();
            let copy = backups.join("pre-import.toml");
            std::fs::write(&copy, b"config-anterior").unwrap();
            Some(copy)
        } else {
            None
        };
        (target, staging, pre_backup_config)
    }

    #[tokio::test]
    async fn swap_rollback_restores_db_wal_shm_and_removes_imported_config() {
        // B2: sem tina.toml anterior e falha pós-troca, o destino volta
        // byte a byte (banco + WAL + SHM) e sem a configuração importada.
        let (target, staging, pre_backup_config) = swap_fixture("rollback-sem-config", false);
        let result = swap_imported_files(
            &target,
            &staging,
            &staging.join("tina.db"),
            &staging.join("tina.toml"),
            pre_backup_config.as_deref(),
            |_| async { Err(validation("falha forçada pós-troca")) },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(
            std::fs::read(target.join("tina.db")).unwrap(),
            b"banco-anterior"
        );
        assert_eq!(
            std::fs::read(target.join("tina.db-wal")).unwrap(),
            b"wal-anterior"
        );
        assert_eq!(
            std::fs::read(target.join("tina.db-shm")).unwrap(),
            b"shm-anterior"
        );
        assert!(!target.join("tina.toml").exists());
    }

    #[tokio::test]
    async fn swap_rollback_restores_previous_config() {
        // B2: com tina.toml anterior e falha pós-troca, banco, WAL, SHM e
        // configuração anteriores voltam byte a byte.
        let (target, staging, pre_backup_config) = swap_fixture("rollback-com-config", true);
        let result = swap_imported_files(
            &target,
            &staging,
            &staging.join("tina.db"),
            &staging.join("tina.toml"),
            pre_backup_config.as_deref(),
            |_| async { Err(validation("falha forçada pós-troca")) },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(
            std::fs::read(target.join("tina.db")).unwrap(),
            b"banco-anterior"
        );
        assert_eq!(
            std::fs::read(target.join("tina.db-wal")).unwrap(),
            b"wal-anterior"
        );
        assert_eq!(
            std::fs::read(target.join("tina.db-shm")).unwrap(),
            b"shm-anterior"
        );
        assert_eq!(
            std::fs::read(target.join("tina.toml")).unwrap(),
            b"config-anterior"
        );
    }
}
