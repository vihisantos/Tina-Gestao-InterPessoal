//! Testes das credenciais individuais de agentes (issue #55, migration 025).
//!
//! Cobrem: assinatura/verificação Ed25519, revogação bloqueando assinatura e
//! verificação corrente, funcionário inativo bloqueado, nonce reutilizado
//! rejeitado (anti-replay), rotação, verificação histórica após revogação,
//! isolamento entre instalações e aplicação da migration em banco novo e em
//! upgrade de 001–012. Somente chaves de teste em bancos descartáveis.

use ed25519_dalek::SigningKey;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::infra::agent_credentials::{
    active_credential_for_employee, register_credential, revoke_credential, sign_operation,
    verify_historical, verify_operation,
};
use crate::Database;

fn temp_db_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("tina-agent-cred-{}-{}.db", name, Uuid::new_v4()))
}

async fn open_test_db(name: &str) -> (Database, PathBuf) {
    let path = temp_db_path(name);
    let db = Database::open(&path)
        .await
        .expect("banco de teste deveria inicializar com todas as migrations");
    (db, path)
}

/// Cria instalação → empresa → departamento → cargo → funcionário ativo.
/// Retorna (installation_id, employee_id).
async fn seed_employee(pool: &SqlitePool, suffix: &str) -> (String, String) {
    let installation_id = format!("inst-{suffix}");
    let company_id = format!("company-{suffix}");
    let department_id = format!("dept-{suffix}");
    let position_id = format!("pos-{suffix}");
    let employee_id = format!("emp-{suffix}");

    sqlx::query(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES (?, ?, ?, 'test', 'owner-test')",
    )
    .bind(&installation_id)
    .bind(format!("Instalação {suffix}"))
    .bind(format!("/tmp/tina-test-{suffix}"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO companies (id, installation_id, name) VALUES (?, ?, ?)")
        .bind(&company_id)
        .bind(&installation_id)
        .bind(format!("Empresa {suffix}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO departments (id, company_id, name, code) VALUES (?, ?, ?, ?)")
        .bind(&department_id)
        .bind(&company_id)
        .bind(format!("Departamento {suffix}"))
        .bind(format!("DEP-{suffix}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO positions (id, department_id, name) VALUES (?, ?, ?)")
        .bind(&position_id)
        .bind(&department_id)
        .bind(format!("Cargo {suffix}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, is_active, status) \
         VALUES (?, ?, ?, 'test-model', 1, 'active')",
    )
    .bind(&employee_id)
    .bind(&position_id)
    .bind(format!("Agente {suffix}"))
    .execute(pool)
    .await
    .unwrap();

    (installation_id, employee_id)
}

fn test_key() -> SigningKey {
    SigningKey::generate(&mut rand::rngs::OsRng)
}

#[tokio::test]
async fn sign_and_verify_roundtrip() {
    let (db, _path) = open_test_db("roundtrip").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "a").await;

    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .expect("registro de credencial ativa deveria funcionar");

    let signed = sign_operation(pool, &installation_id, &credential_id, &key, b"operacao-1")
        .await
        .expect("assinatura com credencial ativa deveria funcionar");
    assert_eq!(signed.nonce.len(), 36);

    let ok = verify_operation(
        pool,
        &installation_id,
        &credential_id,
        &signed.nonce,
        b"operacao-1",
        &signed.signature,
    )
    .await
    .unwrap();
    assert!(ok, "assinatura válida deveria verificar");

    // Mensagem adulterada não verifica.
    let ok = verify_operation(
        pool,
        &installation_id,
        &credential_id,
        &signed.nonce,
        b"operacao-adulterada",
        &signed.signature,
    )
    .await
    .unwrap();
    assert!(!ok);

    // Assinatura adulterada não verifica.
    let mut tampered = signed.signature;
    tampered[10] ^= 0x40;
    let ok = verify_operation(
        pool,
        &installation_id,
        &credential_id,
        &signed.nonce,
        b"operacao-1",
        &tampered,
    )
    .await
    .unwrap();
    assert!(!ok);
}

#[tokio::test]
async fn revoked_credential_cannot_sign_or_verify_current() {
    let (db, _path) = open_test_db("revoked").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "b").await;

    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let signed = sign_operation(pool, &installation_id, &credential_id, &key, b"antes")
        .await
        .unwrap();

    revoke_credential(pool, &installation_id, "owner-test", &credential_id)
        .await
        .unwrap();
    // Revogar de novo é erro (transição já ocorreu).
    assert!(
        revoke_credential(pool, &installation_id, "owner-test", &credential_id)
            .await
            .is_err()
    );

    // Assinar após revogação é bloqueado.
    assert!(
        sign_operation(pool, &installation_id, &credential_id, &key, b"depois")
            .await
            .is_err()
    );

    // Verificação corrente rejeita; verificação histórica preserva o passado.
    let current = verify_operation(
        pool,
        &installation_id,
        &credential_id,
        &signed.nonce,
        b"antes",
        &signed.signature,
    )
    .await
    .unwrap();
    assert!(!current, "credencial revogada não valida operação corrente");

    let historical = verify_historical(
        pool,
        &installation_id,
        &credential_id,
        &signed.nonce,
        b"antes",
        &signed.signature,
    )
    .await
    .unwrap();
    assert!(historical, "assinatura do período ativo continua auditável");

    // Reserva direta de nonce para credencial revogada é bloqueada no banco.
    let raw = sqlx::query("INSERT INTO agent_signing_nonces (credential_id, nonce) VALUES (?, ?)")
        .bind(&credential_id)
        .bind(Uuid::new_v4().to_string())
        .execute(pool)
        .await;
    assert!(
        raw.is_err(),
        "trigger deve bloquear nonce de credencial revogada"
    );

    // Revogação é permanente: reativar e apagar são bloqueados.
    let reactivate = sqlx::query("UPDATE agent_credentials SET revoked_at = NULL WHERE id = ?")
        .bind(&credential_id)
        .execute(pool)
        .await;
    assert!(reactivate.is_err());
    let delete = sqlx::query("DELETE FROM agent_credentials WHERE id = ?")
        .bind(&credential_id)
        .execute(pool)
        .await;
    assert!(delete.is_err());
}

#[tokio::test]
async fn inactive_employee_cannot_register_and_loses_credential() {
    let (db, _path) = open_test_db("inactive").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "c").await;

    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();

    // Desativar o funcionário revoga a credencial automaticamente.
    sqlx::query("UPDATE employees SET status = 'inactive', is_active = 0 WHERE id = ?")
        .bind(&employee_id)
        .execute(pool)
        .await
        .unwrap();
    assert!(
        active_credential_for_employee(pool, &employee_id)
            .await
            .unwrap()
            .is_none(),
        "desativação deve revogar a credencial ativa"
    );
    assert!(
        sign_operation(pool, &installation_id, &credential_id, &key, b"x")
            .await
            .is_err()
    );

    // Funcionário inativo não recebe credencial nova.
    let other_key = test_key();
    assert!(
        register_credential(pool, &employee_id, &other_key.verifying_key().to_bytes())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn nonce_reuse_is_rejected() {
    let (db, _path) = open_test_db("nonce").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "d").await;

    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let signed = sign_operation(pool, &installation_id, &credential_id, &key, b"op")
        .await
        .unwrap();

    // Reutilizar o mesmo nonce é rejeitado pela PK (anti-replay).
    let reuse =
        sqlx::query("INSERT INTO agent_signing_nonces (credential_id, nonce) VALUES (?, ?)")
            .bind(&credential_id)
            .bind(&signed.nonce)
            .execute(pool)
            .await;
    assert!(reuse.is_err(), "nonce reutilizado deve ser rejeitado");

    // Nonce nunca reservado não verifica, mesmo com assinatura bem-formada.
    let forged_nonce = Uuid::new_v4().to_string();
    let ok = verify_operation(
        pool,
        &installation_id,
        &credential_id,
        &forged_nonce,
        b"op",
        &signed.signature,
    )
    .await
    .unwrap();
    assert!(!ok, "assinatura com nonce não reservado não verifica");

    // Histórico de nonces é imutável.
    let update = sqlx::query("UPDATE agent_signing_nonces SET consumed_at = consumed_at")
        .execute(pool)
        .await;
    assert!(update.is_err());
    let delete = sqlx::query("DELETE FROM agent_signing_nonces")
        .execute(pool)
        .await;
    assert!(delete.is_err());
}

#[tokio::test]
async fn rotation_requires_revocation_first() {
    let (db, _path) = open_test_db("rotation").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "e").await;

    let old_key = test_key();
    let old_id = register_credential(pool, &employee_id, &old_key.verifying_key().to_bytes())
        .await
        .unwrap();
    let old_signed = sign_operation(pool, &installation_id, &old_id, &old_key, b"antiga")
        .await
        .unwrap();

    // Segunda credencial ativa simultânea é rejeitada.
    let new_key = test_key();
    assert!(
        register_credential(pool, &employee_id, &new_key.verifying_key().to_bytes())
            .await
            .is_err(),
        "só uma credencial ativa por funcionário"
    );

    // Rotação: revoga a antiga e registra a nova.
    revoke_credential(pool, &installation_id, "owner-test", &old_id)
        .await
        .unwrap();
    let new_id = register_credential(pool, &employee_id, &new_key.verifying_key().to_bytes())
        .await
        .expect("rotação após revogação deveria funcionar");
    assert_ne!(old_id, new_id);

    // A chave antiga não assina pela credencial nova (vínculo de identidade).
    assert!(
        sign_operation(pool, &installation_id, &new_id, &old_key, b"x")
            .await
            .is_err()
    );
    // A chave nova assina e verifica.
    let new_signed = sign_operation(pool, &installation_id, &new_id, &new_key, b"nova")
        .await
        .unwrap();
    assert!(verify_operation(
        pool,
        &installation_id,
        &new_id,
        &new_signed.nonce,
        b"nova",
        &new_signed.signature,
    )
    .await
    .unwrap());
    // A assinatura antiga segue auditável historicamente.
    assert!(verify_historical(
        pool,
        &installation_id,
        &old_id,
        &old_signed.nonce,
        b"antiga",
        &old_signed.signature,
    )
    .await
    .unwrap());
}

#[tokio::test]
async fn credentials_are_isolated_between_installations() {
    let (db, _path) = open_test_db("isolation").await;
    let pool = db.pool();
    let (installation_a, employee_a) = seed_employee(pool, "iso-a").await;
    let (installation_b, _employee_b) = seed_employee(pool, "iso-b").await;

    let key = test_key();
    let credential_id = register_credential(pool, &employee_a, &key.verifying_key().to_bytes())
        .await
        .unwrap();

    // Assinar no escopo de outra instalação é negado.
    assert!(
        sign_operation(pool, &installation_b, &credential_id, &key, b"x")
            .await
            .is_err(),
        "credencial da instalação A não assina na instalação B"
    );

    // Verificar no escopo errado também falha, mesmo com assinatura válida.
    let signed = sign_operation(pool, &installation_a, &credential_id, &key, b"x")
        .await
        .unwrap();
    assert!(!verify_operation(
        pool,
        &installation_b,
        &credential_id,
        &signed.nonce,
        b"x",
        &signed.signature,
    )
    .await
    .unwrap());
    assert!(verify_operation(
        pool,
        &installation_a,
        &credential_id,
        &signed.nonce,
        b"x",
        &signed.signature,
    )
    .await
    .unwrap());

    // A verificação histórica também respeita o escopo da instalação:
    // mesmo após a revogação, a instalação B não audita a assinatura de A.
    revoke_credential(pool, &installation_a, "owner-test", &credential_id)
        .await
        .unwrap();
    assert!(
        !verify_historical(
            pool,
            &installation_b,
            &credential_id,
            &signed.nonce,
            b"x",
            &signed.signature,
        )
        .await
        .unwrap(),
        "verificação histórica de outra instalação deve ser rejeitada"
    );
    assert!(verify_historical(
        pool,
        &installation_a,
        &credential_id,
        &signed.nonce,
        b"x",
        &signed.signature,
    )
    .await
    .unwrap());
}

#[tokio::test]
async fn historical_verification_rejects_forgery() {
    use ed25519_dalek::Signer;

    let (db, _path) = open_test_db("historical-forgery").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "hist").await;

    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let signed = sign_operation(pool, &installation_id, &credential_id, &key, b"auditavel")
        .await
        .unwrap();
    revoke_credential(pool, &installation_id, "owner-test", &credential_id)
        .await
        .unwrap();

    // Assinatura adulterada não verifica historicamente.
    let mut tampered = signed.signature;
    tampered[0] ^= 0x01;
    assert!(!verify_historical(
        pool,
        &installation_id,
        &credential_id,
        &signed.nonce,
        b"auditavel",
        &tampered,
    )
    .await
    .unwrap());

    // Assinatura matematicamente válida sobre nonce nunca reservado não
    // prova pertencimento ao período ativo: rejeitada.
    let unreserved_nonce = Uuid::new_v4().to_string();
    let forged = key
        .sign(&crate::infra::agent_credentials::signing_payload(
            &unreserved_nonce,
            b"auditavel",
        ))
        .to_bytes();
    assert!(!verify_historical(
        pool,
        &installation_id,
        &credential_id,
        &unreserved_nonce,
        b"auditavel",
        &forged,
    )
    .await
    .unwrap());

    // Controle: a assinatura genuína segue auditável.
    assert!(verify_historical(
        pool,
        &installation_id,
        &credential_id,
        &signed.nonce,
        b"auditavel",
        &signed.signature,
    )
    .await
    .unwrap());
}

#[tokio::test]
async fn migration_025_applies_on_fresh_database() {
    let (db, _path) = open_test_db("fresh").await;
    let pool = db.pool();

    let applied: Option<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE version = 25")
            .fetch_optional(pool)
            .await
            .unwrap();
    assert_eq!(
        applied,
        Some(25),
        "migration 025 deve constar como aplicada"
    );

    for table in ["agent_credentials", "agent_signing_nonces"] {
        let exists: Option<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?")
                .bind(table)
                .fetch_optional(pool)
                .await
                .unwrap();
        assert_eq!(exists.as_deref(), Some(table));
    }
}

#[tokio::test]
async fn migration_025_upgrades_existing_database() {
    // Simula uma instalação existente: aplica todas as migrations anteriores
    // à 025 (001–012 publicadas e a 024 da identidade permanente, #54),
    // grava dados e só então aplica a 025, conferindo que nada se perde e
    // as regras valem.
    let path = temp_db_path("upgrade");
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();

    let migration_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migration");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&migration_dir)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "sql"))
        .collect();
    files.sort();
    let version_of = |p: &Path| -> i64 {
        p.file_name()
            .unwrap()
            .to_string_lossy()
            .split('_')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };

    for file in files.iter().filter(|p| version_of(p) < 25) {
        let sql = std::fs::read_to_string(file).unwrap();
        sqlx::raw_sql(&sql).execute(&pool).await.unwrap();
    }

    let (_installation_id, employee_id) = seed_employee(&pool, "upg").await;

    let file_025 = files
        .iter()
        .find(|p| version_of(p) == 25)
        .expect("migration 025 deve existir");
    let sql_025 = std::fs::read_to_string(file_025).unwrap();
    sqlx::raw_sql(&sql_025).execute(&pool).await.unwrap();

    // Dados pré-existentes preservados e credencial registrável após upgrade.
    let key = test_key();
    let credential_id = register_credential(&pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .expect("credencial deveria registrar após o upgrade");
    let employees: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM employees")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(employees, 1);
    assert!(!credential_id.is_empty());

    pool.close().await;
    let _ = std::fs::remove_file(&path);
}

/// Smoke do caminho de produção no Windows: provisiona a chave no
/// Credential Manager (alvo único por credencial), assina a partir do
/// cofre e confirma que a revogação bloqueia novas assinaturas. Roda na
/// CI Windows (job de testes) e em máquinas Windows de desenvolvimento.
#[cfg(windows)]
#[tokio::test]
async fn windows_vault_roundtrip_provisions_and_signs() {
    let (db, _path) = open_test_db("vault").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "vault").await;

    let credential_id = crate::infra::agent_credentials::provision_credential(
        pool,
        &installation_id,
        "owner-test",
        &employee_id,
    )
    .await
    .expect("provisionamento no cofre Windows deveria funcionar");
    let provision_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'agent_credential' \
           AND entity_id = ? AND action = 'credential_provision' \
           AND outcome = 'success' AND actor_type = 'owner' \
           AND actor_id = 'owner-test'",
    )
    .bind(&installation_id)
    .bind(&credential_id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        provision_events, 1,
        "provisionamento gera evento do proprietário"
    );
    let signed = crate::infra::agent_credentials::sign_operation_from_vault(
        pool,
        &installation_id,
        &credential_id,
        b"operacao-cofre",
    )
    .await
    .expect("assinatura a partir do cofre deveria funcionar");
    assert!(verify_operation(
        pool,
        &installation_id,
        &credential_id,
        &signed.nonce,
        b"operacao-cofre",
        &signed.signature,
    )
    .await
    .unwrap());

    revoke_credential(pool, &installation_id, "owner-test", &credential_id)
        .await
        .unwrap();
    assert!(
        crate::infra::agent_credentials::sign_operation_from_vault(
            pool,
            &installation_id,
            &credential_id,
            b"outra",
        )
        .await
        .is_err(),
        "credencial revogada não assina nem com a chave ainda no cofre"
    );
}

/// Lacuna (b) do item 3 do follow-up de auditoria: revogar credencial
/// gera evento organizacional de sucesso na mesma transação, com
/// autoria do proprietário e metadados mínimos (sem material de
/// chave). Revogação repetida ou fora do escopo da instalação falha
/// sem evento de sucesso enganoso.
#[tokio::test]
async fn revogacao_gera_evento_organizacional_sem_material_de_chave() {
    let (db, _path) = open_test_db("audit-revoke").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "audit-revoke").await;
    let (other_installation, _other_employee) = seed_employee(pool, "audit-other").await;
    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();

    // Fora do escopo: recusa sem revogar e sem evento.
    assert!(
        revoke_credential(pool, &other_installation, "owner-test", &credential_id)
            .await
            .is_err(),
        "credencial de outra instalação não revoga neste escopo"
    );
    revoke_credential(pool, &installation_id, "owner-test", &credential_id)
        .await
        .unwrap();
    // Repetida: erro, sem segundo evento.
    assert!(
        revoke_credential(pool, &installation_id, "owner-test", &credential_id)
            .await
            .is_err()
    );

    let events: Vec<(
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
    )> = sqlx::query_as(
        "SELECT action, actor_type, actor_id, company_id, metadata_json \
             FROM organizational_audit_events \
             WHERE installation_id = ? AND entity_type = 'agent_credential' \
               AND entity_id = ? AND outcome = 'success' ORDER BY rowid",
    )
    .bind(&installation_id)
    .bind(&credential_id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(events.len(), 1, "só a revogação que pousou gera evento");
    let event = &events[0];
    assert_eq!(event.0, "credential_revoke");
    assert_eq!(event.1.as_deref(), Some("owner"));
    assert_eq!(event.2.as_deref(), Some("owner-test"));
    assert_eq!(event.3.as_deref(), Some("company-audit-revoke"));
    let metadata: serde_json::Value = serde_json::from_str(&event.4).unwrap();
    assert_eq!(
        metadata,
        serde_json::json!({"employee_id": employee_id, "algorithm": "Ed25519"}),
        "metadados mínimos, sem chave pública nem privada"
    );
}
