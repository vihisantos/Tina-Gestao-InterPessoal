//! Regressão: divergência de checksum causada apenas por LF/CRLF.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use sqlx::migrate::{Migration, MigrationType};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::error::TinaError;
use crate::infra::{chat, InstallationRepository};
use crate::Database;

fn checksum_of(version: i64, description: Cow<'static, str>, sql: String) -> Vec<u8> {
    Migration::new(
        version,
        description,
        MigrationType::Simple,
        Cow::Owned(sql),
        false,
    )
    .checksum
    .into_owned()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tina-{}-{}", name, uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn read_checksum(path: &Path, version: i64) -> Vec<u8> {
    let options = SqliteConnectOptions::new().filename(path).read_only(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    let value: Vec<u8> =
        sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version=?")
            .bind(version)
            .fetch_one(&pool)
            .await
            .unwrap();
    pool.close().await;
    value
}

async fn tamper_checksum(path: &Path, version: i64, checksum: &[u8]) {
    let options = SqliteConnectOptions::new().filename(path);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::query("UPDATE _sqlx_migrations SET checksum=? WHERE version=?")
        .bind(checksum)
        .bind(version)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}

#[tokio::test]
async fn startup_nunca_repara_e_ferramenta_explicita_preserva_dados_e_backup() {
    let dir = temp_dir("migration-repair");
    let path = dir.join("tina.db");
    let (installation_id, session_id) = {
        let db = Database::open(&path).await.unwrap();
        let installation = InstallationRepository::new(db.pool())
            .create("repair-owner", "owner")
            .await
            .unwrap();
        let session = chat::create_session(db.pool(), &installation.id, "Histórico")
            .await
            .unwrap();
        chat::append_message(db.pool(), &installation.id, &session.id, "user", "Olá Tina")
            .await
            .unwrap();
        (installation.id, session.id)
    };

    let migrator = sqlx::migrate!("./migration");
    let m = migrator
        .iter()
        .find(|m| m.version == 2)
        .expect("migration 2 existe");
    let lf_sql = m.sql.replace("\r\n", "\n");
    let crlf_sql = lf_sql.replace('\n', "\r\n");
    let lf_checksum = checksum_of(m.version, m.description.clone(), lf_sql);
    let crlf_checksum = checksum_of(m.version, m.description.clone(), crlf_sql);
    assert_ne!(lf_checksum, crlf_checksum);
    // Create a real mismatch even when the embedded SQL uses CRLF.
    let alternate_checksum = if m.checksum.as_ref() == crlf_checksum.as_slice() {
        lf_checksum
    } else {
        crlf_checksum
    };
    assert_ne!(alternate_checksum.as_slice(), m.checksum.as_ref());
    tamper_checksum(&path, 2, &alternate_checksum).await;

    let err = Database::open(&path)
        .await
        .expect_err("a inicialização normal deve falhar sem reparar");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert_eq!(read_checksum(&path, 2).await, alternate_checksum);
    let backup_dir = dir.join("backups");
    assert!(
        !backup_dir.exists(),
        "startup não pode criar backup sem autorização explícita"
    );

    let db = Database::open_with_checksum_repair(&path, true)
        .await
        .expect("a ferramenta explícita deve reparar");
    let messages = chat::list_messages(db.pool(), &installation_id, &session_id)
        .await
        .expect("mensagens preservadas");
    assert!(messages.iter().any(|m| m.content == "Olá Tina"));
    drop(db);

    assert_eq!(read_checksum(&path, 2).await, m.checksum.as_ref());

    let backups: Vec<_> = std::fs::read_dir(&backup_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("migration-checksum-")
        })
        .collect();
    assert_eq!(backups.len(), 1, "um único backup verificado deve existir");
    assert_eq!(
        read_checksum(&backups[0].path(), 2).await,
        alternate_checksum,
        "o backup deve conter o checksum original, anterior ao reparo"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn divergencia_real_de_sql_nao_e_reparada_sem_backup() {
    let dir = temp_dir("migration-repair-strict");
    let path = dir.join("tina.db");
    let _ = Database::open(&path).await.unwrap();

    let migrator = sqlx::migrate!("./migration");
    let m = migrator.iter().find(|m| m.version == 2).unwrap();
    let altered = format!("{}\n-- alteração real no SQL\n", m.sql);
    let altered_checksum = checksum_of(m.version, m.description.clone(), altered);
    tamper_checksum(&path, 2, &altered_checksum).await;

    let err = Database::open_with_checksum_repair(&path, true)
        .await
        .expect_err("SQL divergente não pode ser reparado");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));

    assert_eq!(read_checksum(&path, 2).await, altered_checksum);
    assert!(
        !dir.join("backups").exists(),
        "divergência real não pode gerar backup de reparo"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// SQL da 001 histórica de `d42d7e1`, derivado da 001 atual removendo
/// exatamente o delta posterior: `status` em departments/positions (a
/// primeira ocorrência, de companies, já existia) e os dois índices.
fn historical_001_sql() -> String {
    let migrator = sqlx::migrate!("./migration");
    let m = migrator.iter().find(|m| m.version == 1).unwrap();
    let lf = m.sql.replace("\r\n", "\n");
    let mut status_seen = 0;
    let mut kept = Vec::new();
    for line in lf.lines() {
        if line.contains("status TEXT NOT NULL DEFAULT 'active'") {
            status_seen += 1;
            if status_seen > 1 {
                continue;
            }
        }
        if line.starts_with("CREATE INDEX IF NOT EXISTS idx_departments_status")
            || line.starts_with("CREATE INDEX IF NOT EXISTS idx_positions_status")
        {
            continue;
        }
        kept.push(line);
    }
    assert_eq!(status_seen, 3, "companies + departments + positions");
    let mut sql = kept.join("\n");
    sql.push('\n');
    sql
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Banco descartável como o legado real: só a 001 histórica aplicada,
/// journal com o checksum histórico e dados de departamento/cargo.
async fn seed_historical_001_db(path: &Path, crlf_checksum: bool) -> Vec<u8> {
    let migrator = sqlx::migrate!("./migration");
    let m = migrator.iter().find(|m| m.version == 1).unwrap();
    let historical_sql = historical_001_sql();
    let lf_checksum = checksum_of(1, m.description.clone(), historical_sql.clone());
    assert_eq!(
        hex_of(&lf_checksum),
        "131f65b5c370e596b42c3e6d3a2ce14ae3b611dce158a2591f56a5aaac14df7efb8d52303839a686b0b8b214d32bc93d",
        "o SQL derivado deve reproduzir o checksum histórico conhecido de d42d7e1"
    );
    let stored_checksum = if crlf_checksum {
        checksum_of(
            1,
            m.description.clone(),
            historical_sql.replace('\n', "\r\n"),
        )
    } else {
        lf_checksum
    };

    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::raw_sql(&historical_sql).execute(&pool).await.unwrap();
    sqlx::raw_sql(
        "CREATE TABLE _sqlx_migrations (\
             version BIGINT PRIMARY KEY, \
             description TEXT NOT NULL, \
             installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, \
             success BOOLEAN NOT NULL, \
             checksum BLOB NOT NULL, \
             execution_time BIGINT NOT NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO _sqlx_migrations(version, description, success, checksum, execution_time) \
         VALUES (1, ?, 1, ?, 0)",
    )
    .bind(m.description.as_ref())
    .bind(&stored_checksum)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO installations(id, name, root_path, version, owner_uuid) \
         VALUES ('inst-hist', 'Histórica', '/tmp/hist', '0.1.0', 'owner-hist')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO companies(id, installation_id, name) VALUES ('comp-hist', 'inst-hist', 'Empresa')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO departments(id, company_id, name, code) \
         VALUES ('dept-hist', 'comp-hist', 'Operações', 'OPS')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO positions(id, department_id, name) VALUES ('pos-hist', 'dept-hist', 'Analista')",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    stored_checksum
}

async fn column_exists(path: &Path, table: &str, column: &str) -> bool {
    let options = SqliteConnectOptions::new().filename(path).read_only(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    let names: Vec<String> =
        sqlx::query_scalar(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .fetch_all(&pool)
            .await
            .unwrap();
    pool.close().await;
    names.iter().any(|n| n == column)
}

#[tokio::test]
async fn reparo_historico_da_001_aplica_delta_preserva_dados_e_sobe_o_banco() {
    for crlf_checksum in [false, true] {
        let dir = temp_dir(if crlf_checksum {
            "migration-repair-hist-crlf"
        } else {
            "migration-repair-hist-lf"
        });
        let path = dir.join("tina.db");
        let historical_checksum = seed_historical_001_db(&path, crlf_checksum).await;
        assert!(!column_exists(&path, "departments", "status").await);
        assert!(!column_exists(&path, "positions", "status").await);

        // Inicialização normal: falha segura, orienta o reparo, não escreve.
        let err = Database::open(&path)
            .await
            .expect_err("startup não pode reparar a 001 histórica sozinho");
        assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
        let message = err.to_string();
        assert!(message.contains("001"), "mensagem: {message}");
        assert!(
            message.contains("repair_migration_checksums"),
            "mensagem: {message}"
        );
        assert_eq!(read_checksum(&path, 1).await, historical_checksum);
        assert!(!column_exists(&path, "departments", "status").await);
        assert!(!dir.join("backups").exists(), "startup não cria backup");

        // Reparo explícito: delta + checksum na mesma transação, depois o
        // migrator aplica as migrations restantes sobre o banco legado.
        let db = Database::open_with_checksum_repair(&path, true)
            .await
            .expect("reparo histórico explícito deve subir o banco legado");
        let (dept_name, dept_status): (String, String) =
            sqlx::query_as("SELECT name, status FROM departments WHERE id='dept-hist'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(dept_name, "Operações");
        assert_eq!(dept_status, "active");
        let (pos_name, pos_status): (String, String) =
            sqlx::query_as("SELECT name, status FROM positions WHERE id='pos-hist'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(pos_name, "Analista");
        assert_eq!(pos_status, "active");
        let indexes: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type='index' \
             AND name IN ('idx_departments_status', 'idx_positions_status') ORDER BY name",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(indexes, ["idx_departments_status", "idx_positions_status"]);
        // CHECK do delta vale de verdade.
        assert!(
            sqlx::query("UPDATE departments SET status='bogus' WHERE id='dept-hist'")
                .execute(db.pool())
                .await
                .is_err(),
            "CHECK de departments.status deve barrar valor fora do conjunto"
        );
        drop(db);

        let migrator = sqlx::migrate!("./migration");
        let m1 = migrator.iter().find(|m| m.version == 1).unwrap();
        assert_eq!(read_checksum(&path, 1).await, m1.checksum.as_ref());

        // Backup verificado guarda o estado anterior ao reparo.
        let backups: Vec<_> = std::fs::read_dir(dir.join("backups"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("migration-checksum-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            read_checksum(&backups[0].path(), 1).await,
            historical_checksum
        );
        assert!(!column_exists(&backups[0].path(), "departments", "status").await);

        // Segunda abertura normal já não precisa de reparo.
        let _ = Database::open(&path)
            .await
            .expect("banco reparado abre normal");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test]
async fn reparo_historico_da_001_aborta_sem_escrever_com_schema_divergente() {
    let dir = temp_dir("migration-repair-hist-divergente");
    let path = dir.join("tina.db");
    let historical_checksum = seed_historical_001_db(&path, false).await;

    // Coluna status presente, mas em forma divergente (anulável, sem
    // default e sem CHECK): o reparo não pode adivinhar nem sobrescrever.
    let options = SqliteConnectOptions::new().filename(&path);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE departments ADD COLUMN status TEXT")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let err = Database::open_with_checksum_repair(&path, true)
        .await
        .expect_err("schema divergente aborta o reparo histórico");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert_eq!(read_checksum(&path, 1).await, historical_checksum);
    assert!(
        !column_exists(&path, "positions", "status").await,
        "nenhum delta parcial pode pousar"
    );
    assert!(
        !dir.join("backups").exists(),
        "schema divergente aborta antes do backup"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reparo_historico_da_001_com_schema_ja_completo_so_troca_checksum() {
    let dir = temp_dir("migration-repair-hist-completo");
    let path = dir.join("tina.db");
    let _ = Database::open(&path).await.unwrap();
    // Banco atual (colunas já existem) com o journal apontando para o
    // checksum histórico: só o checksum muda, sem ADD COLUMN duplicado.
    let historical = seed_historical_checksum_only(&path).await;

    let db = Database::open_with_checksum_repair(&path, true)
        .await
        .expect("schema completo dispensa o delta");
    drop(db);
    let migrator = sqlx::migrate!("./migration");
    let m1 = migrator.iter().find(|m| m.version == 1).unwrap();
    assert_ne!(historical.as_slice(), m1.checksum.as_ref());
    assert_eq!(read_checksum(&path, 1).await, m1.checksum.as_ref());

    let _ = std::fs::remove_dir_all(&dir);
}

async fn seed_historical_checksum_only(path: &Path) -> Vec<u8> {
    let migrator = sqlx::migrate!("./migration");
    let m = migrator.iter().find(|m| m.version == 1).unwrap();
    let historical = checksum_of(1, m.description.clone(), historical_001_sql());
    tamper_checksum(path, 1, &historical).await;
    historical
}

async fn execute_on_db(path: &Path, statements: &[&str]) {
    let options = SqliteConnectOptions::new().filename(path);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    for statement in statements {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    pool.close().await;
}

#[tokio::test]
async fn reparo_historico_da_001_aborta_com_check_falso_em_literal_de_outra_coluna() {
    // A1: departments.status na forma certa, mas SEM CHECK real; outra
    // coluna carrega o texto do CHECK esperado dentro de um literal.
    // Literal não é constraint: aborta sem backup e sem escrita.
    let dir = temp_dir("migration-repair-hist-check-literal");
    let path = dir.join("tina.db");
    let historical_checksum = seed_historical_001_db(&path, false).await;
    execute_on_db(
        &path,
        &[
            "ALTER TABLE departments ADD COLUMN status TEXT NOT NULL DEFAULT 'active'",
            "ALTER TABLE departments ADD COLUMN note TEXT \
             DEFAULT \"CHECK (status IN ('active','inactive','suspended'))\"",
        ],
    )
    .await;

    let err = Database::open_with_checksum_repair(&path, true)
        .await
        .expect_err("CHECK em literal não pode validar coluna sem CHECK real");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert_eq!(read_checksum(&path, 1).await, historical_checksum);
    assert!(
        !column_exists(&path, "positions", "status").await,
        "nenhum delta parcial pode pousar"
    );
    assert!(
        !dir.join("backups").exists(),
        "schema divergente aborta antes do backup"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reparo_historico_da_001_aborta_com_indice_collate_ou_desc() {
    // A2: índice homônimo sobre status, mas com COLLATE NOCASE ou DESC,
    // não é o índice da 001 atual.
    for (slug, index_sql) in [
        (
            "collate",
            "CREATE INDEX idx_departments_status ON departments(status COLLATE NOCASE)",
        ),
        (
            "desc",
            "CREATE INDEX idx_departments_status ON departments(status DESC)",
        ),
    ] {
        let dir = temp_dir(&format!("migration-repair-hist-indice-{slug}"));
        let path = dir.join("tina.db");
        let historical_checksum = seed_historical_001_db(&path, false).await;
        execute_on_db(
            &path,
            &[
                "ALTER TABLE departments ADD COLUMN status TEXT NOT NULL DEFAULT 'active' \
                 CHECK (status IN ('active', 'inactive', 'suspended'))",
                index_sql,
            ],
        )
        .await;

        let err = Database::open_with_checksum_repair(&path, true)
            .await
            .expect_err("índice com collation/ordem divergente aborta o reparo");
        assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
        assert_eq!(read_checksum(&path, 1).await, historical_checksum);
        assert!(
            !column_exists(&path, "positions", "status").await,
            "nenhum delta parcial pode pousar"
        );
        assert!(
            !dir.join("backups").exists(),
            "schema divergente aborta antes do backup"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test]
async fn reparo_historico_da_001_aborta_com_nome_do_indice_ocupado() {
    // A3: tabela/view com o nome do índice aborta na inspeção, antes do
    // backup, e não dentro da transação.
    for (slug, occupant_sql) in [
        ("tabela", "CREATE TABLE idx_departments_status (valor TEXT)"),
        (
            "view",
            "CREATE VIEW idx_departments_status AS SELECT id FROM departments",
        ),
    ] {
        let dir = temp_dir(&format!("migration-repair-hist-nome-ocupado-{slug}"));
        let path = dir.join("tina.db");
        let historical_checksum = seed_historical_001_db(&path, false).await;
        execute_on_db(&path, &[occupant_sql]).await;

        let err = Database::open_with_checksum_repair(&path, true)
            .await
            .expect_err("nome do índice ocupado aborta o reparo histórico");
        assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
        assert_eq!(read_checksum(&path, 1).await, historical_checksum);
        assert!(
            !column_exists(&path, "departments", "status").await,
            "nenhum delta parcial pode pousar"
        );
        assert!(
            !dir.join("backups").exists(),
            "nome ocupado aborta antes do backup"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
