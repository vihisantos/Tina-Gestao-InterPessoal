//! Testes dos eventos de auditoria assinados por agente (issue #56,
//! migration 026).
//!
//! Cobrem: evento válido persiste somente após verificação criptográfica;
//! assinatura inválida não persiste; divergência de âncora bloqueia novas
//! gravações sem apagar o histórico; histórico antigo verifica com a chave
//! histórica após rotação/revogação; isolamento entre instalações;
//! migration em banco novo e em upgrade. Somente chaves de teste, bancos
//! descartáveis e âncora em memória — nenhum cofre real é tocado.

use ed25519_dalek::SigningKey;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::infra::agent_audit_chain::{
    append_verified, digest_payload, record_event, verify_stored_history, AuditEventInput,
    MemoryAnchorStore,
};
use crate::infra::agent_credentials::{register_credential, revoke_credential};
use crate::Database;

fn temp_db_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("tina-agent-audit-{}-{}.db", name, Uuid::new_v4()))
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

fn executed_input(task: &str) -> AuditEventInput {
    AuditEventInput {
        task_id: task.into(),
        requester_id: "owner-test".into(),
        delegator_id: Some("owner-test".into()),
        reviewer_id: Some("owner-test".into()),
        action: "update".into(),
        resource_type: "employee".into(),
        resource_id: "emp-alvo".into(),
        outcome: "executed".into(),
        reason: None,
        model_id: "test-model".into(),
        model_version: "1".into(),
        occurred_at: "2026-12-13T00:00:00Z".into(),
        payload_digest: digest_payload(b"antes: nome antigo; depois: nome novo"),
    }
}

async fn event_count(pool: &SqlitePool, credential_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM agent_audit_events WHERE credential_id = ?")
        .bind(credential_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn valid_event_persists_after_cryptographic_verification() {
    let (db, _path) = open_test_db("valid").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "a").await;
    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let anchors = MemoryAnchorStore::default();

    let first = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-1"),
        &anchors,
    )
    .await
    .expect("evento válido deveria persistir");
    assert_eq!(first.previous_digest, None);
    assert_eq!(event_count(pool, &credential_id).await, 1);

    // Recusa registrada separadamente, encadeada ao evento anterior.
    let mut denied = executed_input("task-1");
    denied.outcome = "denied".into();
    denied.reason = Some("sem autorização do proprietário".into());
    let second = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        denied,
        &anchors,
    )
    .await
    .expect("recusa válida deveria persistir");
    assert_eq!(second.previous_digest, Some(first.event_digest));
    assert_eq!(event_count(pool, &credential_id).await, 2);

    let anchor =
        crate::infra::agent_audit_chain::AnchorStore::load(&anchors, &credential_id).unwrap();
    assert_eq!(anchor, Some(second.event_digest));
    assert!(
        verify_stored_history(pool, &installation_id, &credential_id, anchor)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn invalid_signature_does_not_persist() {
    let (db, _path) = open_test_db("invalid").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "b").await;
    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let anchors = MemoryAnchorStore::default();

    let mut event = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-1"),
        &anchors,
    )
    .await
    .unwrap();
    assert_eq!(event_count(pool, &credential_id).await, 1);

    // Adultera a assinatura e tenta gravar de novo: nada persiste.
    event.signature[0] ^= 0xFF;
    let rejected = append_verified(pool, &installation_id, &event).await;
    assert!(rejected.is_err(), "assinatura inválida deve ser rejeitada");
    assert_eq!(event_count(pool, &credential_id).await, 1);

    // Adultera o conteúdo mantendo a assinatura: também não persiste.
    let mut tampered = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-2"),
        &anchors,
    )
    .await
    .unwrap();
    tampered.input.action = "delete".into();
    assert!(append_verified(pool, &installation_id, &tampered)
        .await
        .is_err());
    assert_eq!(event_count(pool, &credential_id).await, 2);
}

#[tokio::test]
async fn insert_or_replace_cannot_rewrite_history() {
    let (db, _path) = open_test_db("replace").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "f").await;
    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let anchors = MemoryAnchorStore::default();

    let first = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-1"),
        &anchors,
    )
    .await
    .unwrap();
    let second = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-2"),
        &anchors,
    )
    .await
    .unwrap();
    assert_eq!(event_count(pool, &credential_id).await, 2);

    // Vetor 1: REPLACE conflitante em UNIQUE(credential_id, nonce) do
    // segundo evento, com previous_digest igual à cabeça atual. Sem o
    // trigger anti-REPLACE, o delete interno do REPLACE apagaria o
    // segundo evento e quebraria a cadeia.
    let forged_digest = [7u8; 32];
    let replace_by_nonce = sqlx::query(
        "INSERT OR REPLACE INTO agent_audit_events \
         (id, credential_id, task_id, requester_id, delegator_id, reviewer_id, action, \
          resource_type, resource_id, outcome, reason, model_id, model_version, occurred_at, \
          nonce, payload_digest, content_digest, previous_digest, event_digest, signature) \
         SELECT 'ev-forjado-1', credential_id, task_id, requester_id, delegator_id, \
                reviewer_id, 'delete', resource_type, resource_id, outcome, reason, \
                model_id, model_version, occurred_at, nonce, payload_digest, \
                content_digest, ?, ?, signature \
         FROM agent_audit_events WHERE id = ?",
    )
    .bind(second.event_digest.as_slice())
    .bind(forged_digest.as_slice())
    .bind(&second.id)
    .execute(pool)
    .await;
    assert!(
        replace_by_nonce.is_err(),
        "REPLACE por (credential_id, nonce) deve ser rejeitado"
    );

    // Vetor 2: REPLACE conflitante no índice de sucessor único — novo id e
    // nonce reservado, mas previous_digest igual ao do segundo evento
    // (sucessor do primeiro). Também deve abortar sem apagar nada.
    let reserved_nonce = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO agent_signing_nonces (credential_id, nonce) VALUES (?, ?)")
        .bind(&credential_id)
        .bind(&reserved_nonce)
        .execute(pool)
        .await
        .unwrap();
    let replace_by_successor = sqlx::query(
        "INSERT OR REPLACE INTO agent_audit_events \
         (id, credential_id, task_id, requester_id, delegator_id, reviewer_id, action, \
          resource_type, resource_id, outcome, reason, model_id, model_version, occurred_at, \
          nonce, payload_digest, content_digest, previous_digest, event_digest, signature) \
         SELECT 'ev-forjado-2', credential_id, task_id, requester_id, delegator_id, \
                reviewer_id, 'delete', resource_type, resource_id, outcome, reason, \
                model_id, model_version, occurred_at, ?, payload_digest, \
                content_digest, ?, ?, signature \
         FROM agent_audit_events WHERE id = ?",
    )
    .bind(&reserved_nonce)
    .bind(first.event_digest.as_slice())
    .bind(forged_digest.as_slice())
    .bind(&second.id)
    .execute(pool)
    .await;
    assert!(
        replace_by_successor.is_err(),
        "REPLACE por sucessor único deve ser rejeitado"
    );

    // Nada foi apagado nem reescrito: contagem, conteúdo e cadeia íntegros.
    assert_eq!(event_count(pool, &credential_id).await, 2);
    let second_action: String =
        sqlx::query_scalar("SELECT action FROM agent_audit_events WHERE id = ?")
            .bind(&second.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(second_action, "update");
    assert!(verify_stored_history(
        pool,
        &installation_id,
        &credential_id,
        Some(second.event_digest)
    )
    .await
    .unwrap());

    // Controle válido: a gravação normal continua funcionando depois.
    let third = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-3"),
        &anchors,
    )
    .await
    .expect("evento válido deveria persistir após as tentativas de REPLACE");
    assert_eq!(third.previous_digest, Some(second.event_digest));
    assert_eq!(event_count(pool, &credential_id).await, 3);
}

#[tokio::test]
async fn tampered_event_id_or_chain_position_breaks_signature() {
    let (db, _path) = open_test_db("binding").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "g").await;
    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let anchors = MemoryAnchorStore::default();

    let first = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-1"),
        &anchors,
    )
    .await
    .unwrap();
    let second = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-2"),
        &anchors,
    )
    .await
    .unwrap();
    assert_eq!(event_count(pool, &credential_id).await, 2);

    // Trocar o id do evento assinado invalida a assinatura: a rejeição é
    // pela verificação criptográfica, não só pela conferência da cabeça.
    let mut other_id = second.clone();
    other_id.id = Uuid::new_v4().to_string();
    let rejected = append_verified(pool, &installation_id, &other_id).await;
    assert!(
        rejected
            .as_ref()
            .is_err_and(|e| e.to_string().contains("assinatura")),
        "id adulterado deve falhar na assinatura: {rejected:?}"
    );

    // Trocar o elo anterior (re-encadear o evento na cabeça atual)
    // também invalida a assinatura, mesmo mantendo o restante intacto.
    let mut other_link = second.clone();
    other_link.previous_digest = Some(second.event_digest);
    let rejected = append_verified(pool, &installation_id, &other_link).await;
    assert!(
        rejected
            .as_ref()
            .is_err_and(|e| e.to_string().contains("assinatura")),
        "elo anterior adulterado deve falhar na assinatura: {rejected:?}"
    );
    assert_eq!(event_count(pool, &credential_id).await, 2);

    // Controle válido: o histórico íntegro verifica e aceita o próximo elo.
    assert!(verify_stored_history(
        pool,
        &installation_id,
        &credential_id,
        Some(second.event_digest)
    )
    .await
    .unwrap());
    let third = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-3"),
        &anchors,
    )
    .await
    .unwrap();
    assert_eq!(third.previous_digest, Some(second.event_digest));
    assert_eq!(first.previous_digest, None);
}

#[tokio::test]
async fn anchor_divergence_blocks_writes_without_erasing_history() {
    let (db, _path) = open_test_db("anchor").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "c").await;
    let key = test_key();
    let credential_id = register_credential(pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let anchors = MemoryAnchorStore::default();

    record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-1"),
        &anchors,
    )
    .await
    .unwrap();
    assert_eq!(event_count(pool, &credential_id).await, 1);

    // Âncora externa divergente (ex.: banco truncado ou cofre de outro
    // estado): a próxima gravação falha fechada e o histórico permanece.
    crate::infra::agent_audit_chain::AnchorStore::store(&anchors, &credential_id, &[9u8; 32])
        .unwrap();
    let blocked = record_event(
        pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-2"),
        &anchors,
    )
    .await;
    assert!(blocked.is_err(), "divergência de âncora deve bloquear");
    assert_eq!(
        event_count(pool, &credential_id).await,
        1,
        "histórico não pode ser apagado na divergência"
    );

    // O banco também é append-only: nem UPDATE nem DELETE diretos passam.
    let update = sqlx::query("UPDATE agent_audit_events SET action = 'x'")
        .execute(pool)
        .await;
    assert!(update.is_err());
    let delete = sqlx::query("DELETE FROM agent_audit_events")
        .execute(pool)
        .await;
    assert!(delete.is_err());
    assert_eq!(event_count(pool, &credential_id).await, 1);
}

#[tokio::test]
async fn historical_chain_verifies_with_historical_key_after_rotation() {
    let (db, _path) = open_test_db("rotation").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "d").await;
    let old_key = test_key();
    let old_credential =
        register_credential(pool, &employee_id, &old_key.verifying_key().to_bytes())
            .await
            .unwrap();
    let anchors = MemoryAnchorStore::default();

    let event = record_event(
        pool,
        &installation_id,
        &old_credential,
        &old_key,
        executed_input("task-1"),
        &anchors,
    )
    .await
    .unwrap();

    // Rotação: revoga a credencial antiga e registra uma nova.
    revoke_credential(pool, &installation_id, "owner-test", &old_credential)
        .await
        .unwrap();
    let new_key = test_key();
    let new_credential =
        register_credential(pool, &employee_id, &new_key.verifying_key().to_bytes())
            .await
            .unwrap();
    assert_ne!(old_credential, new_credential);

    // O histórico antigo continua verificável com a chave histórica.
    assert!(verify_stored_history(
        pool,
        &installation_id,
        &old_credential,
        Some(event.event_digest)
    )
    .await
    .unwrap());

    // Mas a credencial revogada não grava eventos novos.
    let blocked = record_event(
        pool,
        &installation_id,
        &old_credential,
        &old_key,
        executed_input("task-2"),
        &anchors,
    )
    .await;
    assert!(blocked.is_err());
    assert_eq!(event_count(pool, &old_credential).await, 1);

    // A credencial nova tem a própria cadeia, desde a raiz.
    let fresh = record_event(
        pool,
        &installation_id,
        &new_credential,
        &new_key,
        executed_input("task-3"),
        &anchors,
    )
    .await
    .unwrap();
    assert_eq!(fresh.previous_digest, None);
}

#[tokio::test]
async fn audit_events_are_isolated_between_installations() {
    let (db, _path) = open_test_db("isolation").await;
    let pool = db.pool();
    let (installation_a, employee_a) = seed_employee(pool, "e1").await;
    let (installation_b, _employee_b) = seed_employee(pool, "e2").await;
    let key = test_key();
    let credential_id = register_credential(pool, &employee_a, &key.verifying_key().to_bytes())
        .await
        .unwrap();
    let anchors = MemoryAnchorStore::default();

    let event = record_event(
        pool,
        &installation_a,
        &credential_id,
        &key,
        executed_input("task-1"),
        &anchors,
    )
    .await
    .unwrap();

    // Gravar pela instalação errada é rejeitado...
    let wrong_write = record_event(
        pool,
        &installation_b,
        &credential_id,
        &key,
        executed_input("task-2"),
        &anchors,
    )
    .await;
    assert!(wrong_write.is_err());
    assert_eq!(event_count(pool, &credential_id).await, 1);

    // ...e verificar pela instalação errada não valida o histórico.
    assert!(!verify_stored_history(
        pool,
        &installation_b,
        &credential_id,
        Some(event.event_digest)
    )
    .await
    .unwrap());
    assert!(verify_stored_history(
        pool,
        &installation_a,
        &credential_id,
        Some(event.event_digest)
    )
    .await
    .unwrap());
}

#[tokio::test]
async fn migration_026_applies_on_fresh_database() {
    let (db, _path) = open_test_db("fresh").await;
    let pool = db.pool();

    let applied: Option<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE version = 26")
            .fetch_optional(pool)
            .await
            .unwrap();
    assert_eq!(
        applied,
        Some(26),
        "migration 026 deve constar como aplicada"
    );

    let exists: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'agent_audit_events'",
    )
    .fetch_optional(pool)
    .await
    .unwrap();
    assert_eq!(exists.as_deref(), Some("agent_audit_events"));
}

#[tokio::test]
async fn migration_026_upgrades_existing_database() {
    // Simula uma instalação existente: aplica as migrations anteriores à
    // 026 (001–012, 024 e 025), grava dados e só então aplica a 026.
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

    for file in files.iter().filter(|p| version_of(p) < 26) {
        let sql = std::fs::read_to_string(file).unwrap();
        sqlx::raw_sql(&sql).execute(&pool).await.unwrap();
    }

    let (installation_id, employee_id) = seed_employee(&pool, "upg").await;
    let key = test_key();
    let credential_id = register_credential(&pool, &employee_id, &key.verifying_key().to_bytes())
        .await
        .unwrap();

    let file_026 = files
        .iter()
        .find(|p| version_of(p) == 26)
        .expect("migration 026 deve existir");
    let sql_026 = std::fs::read_to_string(file_026).unwrap();
    sqlx::raw_sql(&sql_026).execute(&pool).await.unwrap();

    // Dados pré-existentes preservados e auditoria funcional após upgrade.
    let employees: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM employees")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(employees, 1);
    let anchors = MemoryAnchorStore::default();
    record_event(
        &pool,
        &installation_id,
        &credential_id,
        &key,
        executed_input("task-upg"),
        &anchors,
    )
    .await
    .expect("auditoria deveria funcionar após o upgrade");
    assert_eq!(event_count(&pool, &credential_id).await, 1);

    pool.close().await;
    let _ = std::fs::remove_file(&path);
}

#[cfg(windows)]
#[tokio::test]
async fn windows_vault_anchor_roundtrip() {
    // Executa no job Windows da CI (mesmo padrão do smoke do cofre de
    // credenciais): a âncora precisa de evidência real no cofre, não só
    // de compilação.
    let (db, _path) = open_test_db("vault").await;
    let pool = db.pool();
    let (installation_id, employee_id) = seed_employee(pool, "w").await;
    let credential_id = crate::infra::agent_credentials::provision_credential(
        pool,
        &installation_id,
        "owner-test",
        &employee_id,
    )
    .await
    .unwrap();
    let event = crate::infra::agent_audit_chain::record_event_from_vault(
        pool,
        &installation_id,
        &credential_id,
        executed_input("task-vault"),
    )
    .await
    .expect("gravação ancorada no cofre deveria funcionar");
    assert!(verify_stored_history(
        pool,
        &installation_id,
        &credential_id,
        Some(event.event_digest)
    )
    .await
    .unwrap());
}
