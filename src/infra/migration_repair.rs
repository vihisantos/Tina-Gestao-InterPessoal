//! Reparo auditável de checksums de migrations: quebra de linha e o caso
//! histórico conhecido da migration 001.
//!
//! O SQLx valida o SHA-384 do SQL exato de cada migration já aplicada. Em
//! Windows, um arquivo versionado pode ser checkoutado com LF e depois com
//! CRLF (ou vice-versa) por causa de `core.autocrlf`. O conteúdo SQL é o
//! mesmo, mas o checksum muda e a inicialização falha com
//! `migration N was previously applied but has been modified`.
//!
//! Este módulo **nunca** reescreve SQL de migration publicada, não reaplica
//! migrations e não apaga dados. Ele só atualiza `_sqlx_migrations.checksum`
//! quando o checksum registrado é, de forma criptograficamente verificável,
//! o SHA-384 do mesmo SQL com apenas CRLF ↔ LF trocados — ou, somente na
//! versão 1, um dos dois checksums históricos conhecidos da `001_initial.sql`
//! de `d42d7e1` (LF ou CRLF). Nesse caso histórico, e só nele, o reparo
//! também aplica na mesma transação o delta de schema que a 001 atual tem e
//! a histórica não tinha: `departments.status` e `positions.status`
//! (`TEXT NOT NULL DEFAULT 'active'`, CHECK `active/inactive/suspended`) e
//! os índices `idx_departments_status`/`idx_positions_status`, apenas onde
//! estiverem ausentes e após validar a forma do que já existir. Qualquer
//! outro checksum ou schema inesperado aborta sem escrever. Antes de
//! qualquer escrita, cria e valida um backup completo (incluindo o WAL
//! integrado) via `VACUUM INTO`.
//!
//! O reparo é sempre explícito: `Database::open` nunca repara. Apenas a
//! ferramenta `examples/repair_migration_checksums.rs` (e os testes de
//! regressão) chamam `Database::open_with_checksum_repair` com autorização.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::migrate::{MigrateError, Migration, MigrationType, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};

use crate::error::{Result, TinaError};

/// Linha do journal: versão, checksum SHA-384 e sucesso da migration.
type AppliedMigration = (i64, Vec<u8>, bool);

/// Checksums SHA-384 (hex) da `001_initial.sql` histórica de `d42d7e1`,
/// nas variantes LF e CRLF do mesmo arquivo. São os únicos checksums de
/// conteúdo divergente aceitos, e somente na versão 1: o delta entre a 001
/// histórica e a atual é exatamente as colunas/índices de `status` de
/// `departments` e `positions` aplicados por este reparo.
const HISTORICAL_001_CHECKSUM_LF: &str =
    "131f65b5c370e596b42c3e6d3a2ce14ae3b611dce158a2591f56a5aaac14df7efb8d52303839a686b0b8b214d32bc93d";
const HISTORICAL_001_CHECKSUM_CRLF: &str =
    "f8629ed15f252dad17be2e14ff87dceda767bfa5cb3598abeb47ce070f76e9359b3de2dba88253c4e368bfd3df1ed860";

/// Um item do plano de reparo.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RepairPlanItem {
    version: i64,
    new_checksum: Vec<u8>,
    /// `true` somente para a divergência histórica conhecida da 001, que
    /// exige o delta de schema além da troca do checksum.
    historical_001: bool,
}

type RepairPlan = Vec<RepairPlanItem>;

/// Resultado de uma reconciliação de checksums.
#[derive(Debug, Default)]
pub struct ChecksumRepairReport {
    /// Versões cujo checksum foi ajustado para o SQL embutido atual.
    pub repaired_versions: Vec<i64>,
    /// Backup verificado criado antes da alteração (se houve alteração).
    pub backup_path: Option<PathBuf>,
    /// `true` quando o reparo incluiu a divergência histórica da 001.
    pub historical_001_repaired: bool,
    /// Delta de schema efetivamente aplicado (vazio fora do caso histórico
    /// ou quando colunas/índices já existiam na forma esperada).
    pub schema_delta_applied: Vec<String>,
}

fn checksum_for_sql(
    version: i64,
    description: Cow<'static, str>,
    migration_type: MigrationType,
    no_tx: bool,
    sql: &str,
) -> Vec<u8> {
    Migration::new(
        version,
        description,
        migration_type,
        Cow::Owned(sql.to_owned()),
        no_tx,
    )
    .checksum
    .into_owned()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn table_counts(conn: &mut SqliteConnection) -> Result<BTreeMap<String, i64>> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .fetch_all(&mut *conn)
    .await?;

    let mut counts = BTreeMap::new();
    for name in names {
        let quoted = name.replace('"', "\"\"");
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM \"{quoted}\""))
            .fetch_one(&mut *conn)
            .await?;
        counts.insert(name, count);
    }
    Ok(counts)
}

async fn journal_fingerprint(conn: &mut SqliteConnection) -> Result<Vec<AppliedMigration>> {
    let rows =
        sqlx::query("SELECT version, checksum, success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *conn)
            .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            (
                row.get::<i64, _>("version"),
                row.get::<Vec<u8>, _>("checksum"),
                row.get::<bool, _>("success"),
            )
        })
        .collect())
}

/// `PRAGMA data_version` muda quando **outra** conexão faz commit. É usado
/// para detectar escrita concorrente entre o backup e a transação de reparo.
async fn data_version(conn: &mut SqliteConnection) -> Result<i64> {
    Ok(sqlx::query_scalar("PRAGMA data_version")
        .fetch_one(&mut *conn)
        .await?)
}

/// Monta o plano somente quando toda divergência é explicada por LF/CRLF
/// ou, na versão 1, pelo checksum histórico conhecido de `d42d7e1`.
///
/// Qualquer outro checksum — inclusive SQL realmente alterado — aborta sem
/// produzir plano algum.
fn plan_repairs(applied: &[AppliedMigration], migrator: &Migrator) -> Result<RepairPlan> {
    if let Some(failed) = applied.iter().find(|(_, _, success)| !*success) {
        return Err(TinaError::MigrationChecksumConflict(format!(
            "migration {} está marcada como falha no journal; recuperação manual necessária",
            failed.0
        )));
    }

    let mut repairs: RepairPlan = Vec::new();
    for (version, stored, _) in applied {
        let Some(embedded) = migrator
            .iter()
            .find(|m| m.version == *version && !m.migration_type.is_down_migration())
        else {
            // Versão a mais no banco do que no binário: o SQLx falha
            // separadamente. Não alteramos nada aqui.
            continue;
        };
        if stored.as_slice() == embedded.checksum.as_ref() {
            continue;
        }

        let stored_hex = hex(stored);
        let historical_001 = *version == 1
            && (stored_hex == HISTORICAL_001_CHECKSUM_LF
                || stored_hex == HISTORICAL_001_CHECKSUM_CRLF);

        if !historical_001 {
            let lf_sql = embedded.sql.replace("\r\n", "\n");
            let crlf_sql = lf_sql.replace('\n', "\r\n");
            let candidates = [embedded.sql.as_ref(), lf_sql.as_str(), crlf_sql.as_str()];
            let explained = candidates.iter().any(|sql| {
                checksum_for_sql(
                    embedded.version,
                    embedded.description.clone(),
                    embedded.migration_type,
                    embedded.no_tx,
                    sql,
                ) == *stored
            });

            if !explained {
                return Err(TinaError::MigrationChecksumConflict(format!(
                    "migration {version}: checksum registrado {} não corresponde ao SQL embutido {} \
                     nem a qualquer variante LF/CRLF{}; conteúdo divergente — nenhuma alteração foi feita",
                    stored_hex,
                    hex(embedded.checksum.as_ref()),
                    if *version == 1 {
                        " nem ao checksum histórico conhecido da 001 de d42d7e1"
                    } else {
                        ""
                    }
                )));
            }
        }

        repairs.push(RepairPlanItem {
            version: *version,
            new_checksum: embedded.checksum.to_vec(),
            historical_001,
        });
    }
    Ok(repairs)
}

/// Delta de schema da 001 histórica ainda ausente no banco.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Historical001SchemaPlan {
    add_departments_status: bool,
    add_positions_status: bool,
    create_departments_status_index: bool,
    create_positions_status_index: bool,
}

impl Historical001SchemaPlan {
    fn is_complete(&self) -> bool {
        !self.add_departments_status
            && !self.add_positions_status
            && !self.create_departments_status_index
            && !self.create_positions_status_index
    }
}

/// Tokeniza o SQL da tabela para validar o CHECK de forma estrutural.
///
/// Literais entre aspas simples viram um único token com o conteúdo exato
/// (caixa e espaços preservados): um `CHECK (...)` citado dentro de um
/// literal — ou de comentário — nunca é confundido com a constraint real.
/// Identificadores entre aspas duplas, crases ou colchetes só viram o nome
/// nu quando o conteúdo é um identificador simples; qualquer outro conteúdo
/// citado vira um marcador opaco, que não casa com a expressão esperada nem
/// contribui palavras-chave. Palavras-chave e identificadores nus são
/// normalizados para minúsculas.
fn sql_tokens(sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '-' && chars.get(i + 1) == Some(&'-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
        } else if c == '\'' {
            // Literal: token único, conteúdo exato, '' é aspa escapada.
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push(chars[start..i].iter().collect());
        } else if c == '"' || c == '`' || c == '[' {
            let close = if c == '[' { ']' } else { c };
            i += 1;
            let mut content = String::new();
            while i < chars.len() {
                if chars[i] == close {
                    // Aspa dobrada dentro de "..." ou `...` é escape.
                    if close != ']' && chars.get(i + 1) == Some(&close) {
                        content.push(close);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                content.push(chars[i]);
                i += 1;
            }
            let plain_identifier = !content.is_empty()
                && content
                    .chars()
                    .next()
                    .is_some_and(|first| first.is_alphabetic() || first == '_')
                && content
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$');
            if plain_identifier {
                tokens.push(content.to_lowercase());
            } else {
                tokens.push("\u{1}citado\u{1}".to_string());
            }
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            tokens.push(chars[start..i].iter().collect::<String>().to_lowercase());
        } else if c.is_ascii_digit() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '.' || chars[i] == '_')
            {
                i += 1;
            }
            tokens.push(chars[start..i].iter().collect());
        } else {
            tokens.push(c.to_string());
            i += 1;
        }
    }
    tokens
}

/// Expressões `CHECK (...)` do SQL da tabela como sequências de tokens,
/// com parênteses balanceados. Só o `CHECK` fora de literal/comentário
/// conta; literais dentro da expressão mantêm o conteúdo exato.
fn check_expressions(table_sql: &str) -> Vec<Vec<String>> {
    let tokens = sql_tokens(table_sql);
    let mut expressions = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        if tokens[i] == "check" && tokens[i + 1] == "(" {
            let mut depth = 1usize;
            let mut j = i + 2;
            while j < tokens.len() && depth > 0 {
                match tokens[j].as_str() {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    _ => {}
                }
                j += 1;
            }
            if depth == 0 {
                expressions.push(tokens[i + 2..j - 1].to_vec());
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    expressions
}

fn schema_conflict(message: String) -> TinaError {
    TinaError::MigrationChecksumConflict(format!(
        "reparo histórico da migration 001 abortado: {message}; nenhuma alteração foi feita"
    ))
}

/// Valida uma tabela do delta histórico e diz o que falta nela:
/// `(adicionar coluna status, criar índice de status)`.
///
/// Tabela ausente, coluna `status` presente em forma divergente (tipo,
/// nulidade, default ou CHECK) ou índice homônimo divergente abortam.
async fn inspect_status_delta(
    conn: &mut SqliteConnection,
    table: &str,
    index: &str,
) -> Result<(bool, bool)> {
    let table_sql: Option<Option<String>> =
        sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE type='table' AND name=?")
            .bind(table)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(table_sql) = table_sql else {
        return Err(schema_conflict(format!(
            "tabela {table} ausente, embora o journal registre a migration 001 histórica"
        )));
    };
    let table_sql = table_sql.unwrap_or_default();

    // Nomes são constantes internas, nunca entrada externa.
    let columns = sqlx::query(&format!("PRAGMA table_info({table})"))
        .fetch_all(&mut *conn)
        .await?;
    let status_column = columns
        .iter()
        .find(|row| row.get::<String, _>("name") == "status");

    // A3: o nome do índice não pode estar ocupado por tabela/view; isso
    // aborta aqui, antes do backup, e não dentro da transação.
    let name_objects = sqlx::query(
        "SELECT type, tbl_name FROM sqlite_master          WHERE name=? AND type IN ('table', 'view', 'index')",
    )
    .bind(index)
    .fetch_all(&mut *conn)
    .await?;
    if let Some(occupant) = name_objects
        .iter()
        .find(|row| row.get::<String, _>("type") != "index")
    {
        return Err(schema_conflict(format!(
            "nome {index} já está ocupado por {} no schema;              esperado o índice simples sobre {table}(status) ou nome livre",
            occupant.get::<String, _>("type")
        )));
    }
    let index_row = name_objects.into_iter().next();

    let Some(status_column) = status_column else {
        if index_row.is_some() {
            return Err(schema_conflict(format!(
                "índice {index} existe sem a coluna {table}.status"
            )));
        }
        return Ok((true, true));
    };

    let declared_type: String = status_column.get("type");
    let not_null: i64 = status_column.get("notnull");
    let default_value: Option<String> = status_column.get("dflt_value");
    let default_ok = matches!(
        default_value.as_deref().map(str::trim),
        Some("'active'") | Some("('active')")
    );
    if !declared_type.trim().eq_ignore_ascii_case("TEXT") || not_null != 1 || !default_ok {
        return Err(schema_conflict(format!(
            "coluna {table}.status já existe em forma divergente (tipo {declared_type:?}, \
             notnull {not_null}, default {default_value:?}); esperado TEXT NOT NULL DEFAULT 'active'"
        )));
    }

    let status_checks: Vec<Vec<String>> = check_expressions(&table_sql)
        .into_iter()
        .filter(|expr| expr.iter().any(|token| token == "status"))
        .collect();
    let expected_check: Vec<String> = [
        "status",
        "in",
        "(",
        "'active'",
        ",",
        "'inactive'",
        ",",
        "'suspended'",
        ")",
    ]
    .iter()
    .map(|token| token.to_string())
    .collect();
    if status_checks != [expected_check] {
        return Err(schema_conflict(format!(
            "CHECK de {table}.status divergente ({status_checks:?}); \
             esperado exatamente status IN ('active', 'inactive', 'suspended')"
        )));
    }

    let invalid_values: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM {table} WHERE status IS NULL \
         OR status NOT IN ('active', 'inactive', 'suspended')"
    ))
    .fetch_one(&mut *conn)
    .await?;
    if invalid_values > 0 {
        return Err(schema_conflict(format!(
            "{table}.status contém {invalid_values} valor(es) fora de active/inactive/suspended"
        )));
    }

    let Some(index_row) = index_row else {
        return Ok((false, true));
    };
    let index_table: String = index_row.get("tbl_name");
    if index_table != table {
        return Err(schema_conflict(format!(
            "índice {index} pertence a {index_table}, não a {table}"
        )));
    }
    let index_list = sqlx::query(&format!("PRAGMA index_list({table})"))
        .fetch_all(&mut *conn)
        .await?;
    let Some(index_meta) = index_list
        .iter()
        .find(|row| row.get::<String, _>("name") == index)
    else {
        return Err(schema_conflict(format!(
            "índice {index} não consta em PRAGMA index_list({table})"
        )));
    };
    let unique: i64 = index_meta.get("unique");
    let partial: i64 = index_meta.get("partial");
    // A2: pragma_index_xinfo expõe collation e ordem de cada coluna-chave;
    // COLLATE NOCASE ou DESC não é o índice da 001 atual.
    let index_key_columns: Vec<(Option<String>, i64, Option<String>)> = sqlx::query(&format!(
        "SELECT name, \"desc\" AS is_desc, coll FROM pragma_index_xinfo('{index}') \
             WHERE key=1 ORDER BY seqno"
    ))
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|row| {
        (
            row.get::<Option<String>, _>("name"),
            row.get::<i64, _>("is_desc"),
            row.get::<Option<String>, _>("coll"),
        )
    })
    .collect();
    let index_shape_ok = index_key_columns.len() == 1
        && index_key_columns[0].0.as_deref() == Some("status")
        && index_key_columns[0].1 == 0
        && index_key_columns[0]
            .2
            .as_deref()
            .is_some_and(|coll| coll.eq_ignore_ascii_case("BINARY"));
    if unique != 0 || partial != 0 || !index_shape_ok {
        return Err(schema_conflict(format!(
            "índice {index} divergente (unique {unique}, partial {partial}, \
             colunas-chave {index_key_columns:?}); \
             esperado índice simples ascendente BINARY sobre {table}(status)"
        )));
    }

    Ok((false, false))
}

async fn inspect_historical_001_schema(
    conn: &mut SqliteConnection,
) -> Result<Historical001SchemaPlan> {
    let (add_departments_status, create_departments_status_index) =
        inspect_status_delta(conn, "departments", "idx_departments_status").await?;
    let (add_positions_status, create_positions_status_index) =
        inspect_status_delta(conn, "positions", "idx_positions_status").await?;
    Ok(Historical001SchemaPlan {
        add_departments_status,
        add_positions_status,
        create_departments_status_index,
        create_positions_status_index,
    })
}

/// Aplica o delta ausente. Só é chamado dentro da transação de reparo, após
/// backup verificado e revalidação do schema sob o lock de escrita.
async fn apply_historical_001_schema(
    conn: &mut SqliteConnection,
    plan: &Historical001SchemaPlan,
) -> Result<Vec<String>> {
    let mut applied = Vec::new();
    if plan.add_departments_status {
        sqlx::query(
            "ALTER TABLE departments ADD COLUMN status TEXT NOT NULL DEFAULT 'active' \
             CHECK (status IN ('active', 'inactive', 'suspended'))",
        )
        .execute(&mut *conn)
        .await?;
        applied.push("departments.status".to_string());
    }
    if plan.add_positions_status {
        sqlx::query(
            "ALTER TABLE positions ADD COLUMN status TEXT NOT NULL DEFAULT 'active' \
             CHECK (status IN ('active', 'inactive', 'suspended'))",
        )
        .execute(&mut *conn)
        .await?;
        applied.push("positions.status".to_string());
    }
    if plan.create_departments_status_index {
        sqlx::query("CREATE INDEX idx_departments_status ON departments(status)")
            .execute(&mut *conn)
            .await?;
        applied.push("idx_departments_status".to_string());
    }
    if plan.create_positions_status_index {
        sqlx::query("CREATE INDEX idx_positions_status ON positions(status)")
            .execute(&mut *conn)
            .await?;
        applied.push("idx_positions_status".to_string());
    }
    Ok(applied)
}

async fn create_verified_backup(conn: &mut SqliteConnection, db_path: &Path) -> Result<PathBuf> {
    let parent = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let backup_dir = parent.join("backups");
    std::fs::create_dir_all(&backup_dir)?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| TinaError::Other(format!("relógio do sistema inválido: {e}")))?
        .as_nanos();
    let mut backup_path = backup_dir.join(format!("migration-checksum-{nanos}.db"));
    let mut suffix = 1u32;
    while backup_path.exists() {
        backup_path = backup_dir.join(format!("migration-checksum-{nanos}-{suffix}.db"));
        suffix += 1;
    }

    let original_counts = table_counts(&mut *conn).await?;
    let original_journal = journal_fingerprint(&mut *conn).await?;

    // `VACUUM INTO` produz um snapshot consistente, com o WAL já integrado.
    // Não toca no banco original.
    let escaped = backup_path.to_string_lossy().replace('\'', "''");
    sqlx::query(&format!("VACUUM INTO '{escaped}'"))
        .execute(&mut *conn)
        .await?;

    if !backup_path.is_file() {
        return Err(TinaError::Other(format!(
            "backup de segurança não foi criado: {}",
            backup_path.display()
        )));
    }

    let options = SqliteConnectOptions::new()
        .filename(&backup_path)
        .read_only(true);
    let backup_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let mut backup_conn = backup_pool.acquire().await?;
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut *backup_conn)
        .await?;
    let backup_counts = table_counts(&mut *backup_conn).await?;
    let backup_journal = journal_fingerprint(&mut *backup_conn).await?;
    drop(backup_conn);
    backup_pool.close().await;

    if integrity != "ok" {
        return Err(TinaError::Other(format!(
            "backup criado em {} falhou em PRAGMA integrity_check: {integrity}",
            backup_path.display()
        )));
    }
    if original_counts != backup_counts {
        return Err(TinaError::Other(format!(
            "backup criado em {} não preservou os contadores: {:?} != {:?}",
            backup_path.display(),
            original_counts,
            backup_counts
        )));
    }
    if original_journal != backup_journal {
        return Err(TinaError::Other(format!(
            "backup criado em {} não preservou o journal de migrations",
            backup_path.display()
        )));
    }

    Ok(backup_path)
}

/// Compara os checksums aplicados com os SQLs embutidos e, mediante
/// `allow_repair`, corrige somente diferenças de quebra de linha comprovadas
/// por SHA-384 e a divergência histórica conhecida da migration 001 (com o
/// delta de schema correspondente).
///
/// Qualquer outra divergência — ou schema inesperado no caso histórico —
/// aborta sem alterar o banco. Delta de schema e atualização dos checksums
/// acontecem em uma única transação `BEGIN IMMEDIATE`, depois de backup
/// verificado e de confirmado que não houve escrita concorrente.
pub async fn reconcile_checksums(
    pool: &SqlitePool,
    migrator: &Migrator,
    db_path: &Path,
    allow_repair: bool,
) -> Result<ChecksumRepairReport> {
    // Uma única conexão é usada para observar o `data_version`, criar o backup
    // e manter a transação de escrita. Isso evita falsos positivos causados
    // pelas próprias conexões do pool.
    let mut conn = pool.acquire().await?;

    let journal_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if journal_exists == 0 {
        return Ok(ChecksumRepairReport::default());
    }

    let data_version_before = data_version(&mut *conn).await?;
    let counts_before = table_counts(&mut *conn).await?;
    let journal_before = journal_fingerprint(&mut *conn).await?;
    let repairs = plan_repairs(&journal_before, migrator)?;

    if repairs.is_empty() {
        return Ok(ChecksumRepairReport::default());
    }

    let historical_001 = repairs.iter().any(|item| item.historical_001);

    if !allow_repair {
        let versions: Vec<String> = repairs
            .iter()
            .map(|item| item.version.to_string())
            .collect();
        let cause = if historical_001 {
            "inclui a divergência histórica conhecida da migration 001 (checksum de d42d7e1), \
             cujo reparo aplica o delta de schema de departments.status/positions.status"
        } else {
            "difere apenas por quebra de linha"
        };
        return Err(TinaError::MigrationChecksumConflict(format!(
            "checksum das migrations {} {cause}. \
             A inicialização não repara automaticamente. Execute a ferramenta explícita: \
             cargo run --example repair_migration_checksums -- \"<caminho-do-tina.db>\". \
             Nenhuma alteração foi feita.",
            versions.join(", ")
        )));
    }

    // No caso histórico, o schema é validado antes do backup: schema
    // inesperado aborta sem backup e sem nenhuma escrita.
    let schema_plan = if historical_001 {
        Some(inspect_historical_001_schema(&mut *conn).await?)
    } else {
        None
    };

    let backup_path = create_verified_backup(&mut *conn, db_path).await?;

    // `BEGIN IMMEDIATE` toma o lock de escrita antes de qualquer UPDATE e
    // bloqueia commits concorrentes até o COMMIT/ROLLBACK.
    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;

    let outcome: Result<Vec<String>> = async {
        let data_version_locked = data_version(&mut *conn).await?;
        if data_version_locked != data_version_before {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "banco alterado por outro processo durante o reparo (data_version {} -> {}); \
                 nenhuma alteração foi feita; backup em {}",
                data_version_before,
                data_version_locked,
                backup_path.display()
            )));
        }

        let journal_locked = journal_fingerprint(&mut *conn).await?;
        if journal_locked != journal_before {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "journal de migrations alterado durante o reparo; nenhuma alteração foi feita; \
                 backup em {}",
                backup_path.display()
            )));
        }

        let counts_locked = table_counts(&mut *conn).await?;
        if counts_locked != counts_before {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "contadores de tabelas alterados durante o reparo ({:?} -> {:?}); \
                 nenhuma alteração foi feita; backup em {}",
                counts_before,
                counts_locked,
                backup_path.display()
            )));
        }

        let repairs_locked = plan_repairs(&journal_locked, migrator)?;
        if repairs_locked != repairs {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "plano de reparo mudou durante a validação; nenhuma alteração foi feita; \
                 backup em {}",
                backup_path.display()
            )));
        }

        // Delta de schema e troca de checksum na mesma transação: ou os
        // dois pousam, ou nenhum.
        let mut schema_delta_applied = Vec::new();
        if let Some(schema_plan) = &schema_plan {
            let schema_locked = inspect_historical_001_schema(&mut *conn).await?;
            if schema_locked != *schema_plan {
                return Err(TinaError::MigrationChecksumConflict(format!(
                    "schema do delta histórico mudou durante a validação; \
                     nenhuma alteração foi feita; backup em {}",
                    backup_path.display()
                )));
            }
            schema_delta_applied = apply_historical_001_schema(&mut *conn, schema_plan).await?;
            let schema_after = inspect_historical_001_schema(&mut *conn).await?;
            if !schema_after.is_complete() {
                return Err(TinaError::MigrationChecksumConflict(format!(
                    "validação do delta histórico falhou dentro da transação ({schema_after:?}); \
                     nenhuma alteração foi feita; backup em {}",
                    backup_path.display()
                )));
            }
        }

        for item in &repairs {
            sqlx::query("UPDATE _sqlx_migrations SET checksum=? WHERE version=? AND success=1")
                .bind(&item.new_checksum)
                .bind(item.version)
                .execute(&mut *conn)
                .await?;
        }
        Ok(schema_delta_applied)
    }
    .await;

    let schema_delta_applied = match outcome {
        Ok(applied) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            applied
        }
        Err(err) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            return Err(err);
        }
    };

    // Validação final: todos os checksums aplicados e conhecidos devem
    // corresponder ao SQL embutido antes de devolver o controle ao chamador.
    let applied_after = journal_fingerprint(&mut *conn).await?;
    for (version, checksum, success) in applied_after {
        if !success {
            continue;
        }
        if let Some(embedded) = migrator.iter().find(|m| m.version == version) {
            if checksum != embedded.checksum.as_ref() {
                return Err(TinaError::MigrationChecksumConflict(format!(
                    "validação pós-reparo falhou na migration {version}: registrado {}, esperado {}; \
                     backup em {}",
                    hex(&checksum),
                    hex(embedded.checksum.as_ref()),
                    backup_path.display()
                )));
            }
        }
    }

    Ok(ChecksumRepairReport {
        repaired_versions: repairs.into_iter().map(|item| item.version).collect(),
        backup_path: Some(backup_path),
        historical_001_repaired: historical_001,
        schema_delta_applied,
    })
}

/// Alias explícito para o erro do SQLx, mantido para chamadas que queiram
/// distinguir "migration modificada" de outros erros de migração.
pub fn is_version_mismatch(error: &MigrateError) -> bool {
    matches!(error, MigrateError::VersionMismatch(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_de_lf_e_crlf_sao_diferentes() {
        let migrator = sqlx::migrate!("./migration");
        let m = migrator
            .iter()
            .find(|m| m.version == 2)
            .expect("migration 2 existe");
        let lf = m.sql.replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        let lf_sum = checksum_for_sql(
            m.version,
            m.description.clone(),
            m.migration_type,
            m.no_tx,
            &lf,
        );
        let crlf_sum = checksum_for_sql(
            m.version,
            m.description.clone(),
            m.migration_type,
            m.no_tx,
            &crlf,
        );
        assert_ne!(lf_sum, crlf_sum);
    }

    #[test]
    fn plano_aceita_apenas_variante_lf_crlf() {
        let migrator = sqlx::migrate!("./migration");
        let m = migrator.iter().find(|m| m.version == 2).unwrap();
        let lf = m.sql.replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        let lf_sum = checksum_for_sql(
            m.version,
            m.description.clone(),
            m.migration_type,
            m.no_tx,
            &lf,
        );
        let crlf_sum = checksum_for_sql(
            m.version,
            m.description.clone(),
            m.migration_type,
            m.no_tx,
            &crlf,
        );
        assert_ne!(lf_sum, crlf_sum);
        // The fixture must differ from the embedded SQL on either checkout.
        let alternate = if m.checksum.as_ref() == crlf_sum.as_slice() {
            lf_sum
        } else {
            crlf_sum
        };
        assert_ne!(alternate.as_slice(), m.checksum.as_ref());
        assert!(
            plan_repairs(&[(m.version, m.checksum.to_vec(), true)], &migrator)
                .unwrap()
                .is_empty()
        );

        let plan = plan_repairs(&[(m.version, alternate, true)], &migrator).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].version, m.version);
        assert_eq!(plan[0].new_checksum, m.checksum.as_ref());
        assert!(!plan[0].historical_001);
    }

    #[test]
    fn plano_rejeita_sql_realmente_alterado() {
        let migrator = sqlx::migrate!("./migration");
        let m = migrator.iter().find(|m| m.version == 2).unwrap();
        let altered = format!("{}\n-- alteração real no SQL\n", m.sql);
        let altered_sum = checksum_for_sql(
            m.version,
            m.description.clone(),
            m.migration_type,
            m.no_tx,
            &altered,
        );

        let err = plan_repairs(&[(m.version, altered_sum, true)], &migrator).unwrap_err();
        assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    }

    fn bytes_from_hex(hex_str: &str) -> Vec<u8> {
        (0..hex_str.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex_str[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn plano_aceita_checksum_historico_da_001_lf_e_crlf() {
        let migrator = sqlx::migrate!("./migration");
        let m = migrator.iter().find(|m| m.version == 1).unwrap();
        for historical in [HISTORICAL_001_CHECKSUM_LF, HISTORICAL_001_CHECKSUM_CRLF] {
            let stored = bytes_from_hex(historical);
            assert_ne!(stored.as_slice(), m.checksum.as_ref());
            let plan = plan_repairs(&[(1, stored, true)], &migrator).unwrap();
            assert_eq!(plan.len(), 1);
            assert!(plan[0].historical_001);
            assert_eq!(plan[0].new_checksum, m.checksum.as_ref());
        }
    }

    #[test]
    fn plano_rejeita_checksum_historico_fora_da_001_e_quase_igual() {
        let migrator = sqlx::migrate!("./migration");
        // O checksum histórico só vale na versão 1.
        let stored = bytes_from_hex(HISTORICAL_001_CHECKSUM_LF);
        let err = plan_repairs(&[(2, stored.clone(), true)], &migrator).unwrap_err();
        assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));

        // Um byte diferente do histórico continua sendo divergência real.
        let mut almost = stored;
        almost[0] ^= 0x01;
        let err = plan_repairs(&[(1, almost, true)], &migrator).unwrap_err();
        assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    }

    #[test]
    fn check_em_comentario_ou_literal_nao_valida_coluna() {
        let esperado: Vec<String> = [
            "status",
            "in",
            "(",
            "'active'",
            ",",
            "'inactive'",
            ",",
            "'suspended'",
            ")",
        ]
        .iter()
        .map(|token| token.to_string())
        .collect();
        // CHECK citado em comentário não é constraint.
        let comentario = "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active' \
                   -- CHECK (status IN ('active', 'inactive', 'suspended'))\n)";
        assert!(check_expressions(comentario).is_empty());
        // A1: CHECK falso dentro de literal de outra coluna (aspas duplas,
        // simples com escape, crase e colchete) não valida a coluna sem
        // CHECK real.
        for falso in [
            "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active', \
             note TEXT DEFAULT \"CHECK (status IN ('active','inactive','suspended'))\")",
            "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active', \
             note TEXT DEFAULT 'CHECK (status IN (''active'',''inactive'',''suspended''))')",
            "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active', \
             note TEXT DEFAULT `CHECK (status IN ('active','inactive','suspended'))`)",
            "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active', \
             note TEXT DEFAULT [CHECK (status IN ('active','inactive','suspended'))])",
        ] {
            assert!(
                check_expressions(falso).is_empty(),
                "literal não pode virar CHECK: {falso}"
            );
        }
        // Literal dentro do CHECK real mantém caixa e espaços exatos:
        // 'ACTIVE' ou 'act ive' não são o conjunto da 001.
        for divergente in [
            "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active' \
             CHECK (status IN ('ACTIVE', 'INACTIVE', 'SUSPENDED')))",
            "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active' \
             CHECK (status IN ('act ive', 'inactive', 'suspended')))",
            "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active' \
             CHECK ('status' IN ('active', 'inactive', 'suspended')))",
        ] {
            assert_ne!(
                check_expressions(divergente),
                [esperado.clone()],
                "{divergente}"
            );
        }
        // CHECK real, inclusive com identificador citado simples, vale.
        for real in [
            "CREATE TABLE departments (status TEXT NOT NULL DEFAULT 'active' \
             CHECK (status IN ('active', 'inactive', 'suspended')))",
            "CREATE TABLE departments (\"status\" TEXT NOT NULL DEFAULT 'active' \
             CHECK (\"status\" IN ('active', 'inactive', 'suspended')))",
        ] {
            assert_eq!(check_expressions(real), [esperado.clone()], "{real}");
        }
    }
}
