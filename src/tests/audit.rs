//! Contratos de auditoria organizacional: atomicidade, isolamento e imutabilidade.
use crate::infra::{
    CompanyRepository, DepartmentRepository, InstallationRepository, PositionRepository,
};
use crate::Database;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Helper para criar banco de teste único para cada teste
async fn setup_test_db(test_name: &str) -> (Database, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();

    let path = std::env::temp_dir().join(format!("tina-audit-{}-{}.db", test_name, timestamp));
    let path_str = path.to_string_lossy().to_string();

    let db = Database::open(Path::new(&path))
        .await
        .expect("Failed to create test database");

    (db, path_str)
}

/// Helper para limpar banco de teste
fn cleanup_test_db(path: &String) {
    let _ = std::fs::remove_file(path);
}

fn _init_logging() {
    // Initialize logging for tests
    let _ = env_logger::try_init();
}

#[tokio::test]
async fn organizational_mutations_are_audited_transactionally() {
    let file = std::env::temp_dir().join(format!("tina-audit-{}.db", uuid::Uuid::new_v4()));
    let db = Database::open(&file).await.unwrap();
    let pool = db.pool();
    let installation = InstallationRepository::new(pool)
        .create("audit", "owner")
        .await
        .unwrap();
    let companies = CompanyRepository::new(pool);
    let company = companies.create(&installation.id, "Acme").await.unwrap();
    companies
        .update_name(&company.id, &installation.id, "Acme Atualizada")
        .await
        .unwrap();
    let dept = DepartmentRepository::new(pool)
        .create(&company.id, "TEC", "Tecnologia", None)
        .await
        .unwrap();
    let position = PositionRepository::new(pool)
        .create(&dept.id, "Analista", 1, 1, None)
        .await
        .unwrap();

    let rows: Vec<(String, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT entity_type, entity_id, action, actor_type, actor_id FROM organizational_audit_events
         WHERE installation_id = ? ORDER BY rowid",
    )
    .bind(&installation.id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].0, "company");
    assert_eq!(rows[0].2, "created");
    assert_eq!(rows[1].2, "updated");
    assert_eq!(rows[2].0, "department");
    assert_eq!(rows[3].0, "position");
    assert!(rows.iter().all(|row| row.3.is_none() && row.4.is_none()));

    let other = InstallationRepository::new(pool)
        .create("audit-other", "other-owner")
        .await
        .unwrap();
    companies.create(&other.id, "Outra").await.unwrap();
    let scoped_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind(&installation.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(scoped_count, 4);

    let row_id: String = sqlx::query_scalar(
        "SELECT id FROM organizational_audit_events WHERE installation_id = ? LIMIT 1",
    )
    .bind(&installation.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(
        sqlx::query("UPDATE organizational_audit_events SET action = 'fake' WHERE id = ?")
            .bind(&row_id)
            .execute(pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM organizational_audit_events WHERE id = ?")
            .bind(&row_id)
            .execute(pool)
            .await
            .is_err()
    );

    // Falha do comando não deve deixar evento da operação abortada.
    let before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind(&installation.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(companies
        .create(&installation.id, "Acme Atualizada")
        .await
        .is_err());
    let after: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind(&installation.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(before, after);
    drop(db);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn audit_query_is_scoped_and_requires_owner_session() {
    use crate::TinaApp;
    let file = std::env::temp_dir().join(format!("tina-audit-scope-{}.db", uuid::Uuid::new_v4()));
    let app = TinaApp::initialize_at(&file, "audit-installation", "audit-owner")
        .await
        .unwrap();
    let pool = app.database().pool();
    let companies = CompanyRepository::new(pool);
    let company_a = companies
        .create("audit-installation", "Empresa A")
        .await
        .unwrap();
    let company_b = companies
        .create("audit-installation", "Empresa B")
        .await
        .unwrap();

    let a = crate::infra::audit::list_events(pool, "audit-installation", Some(&company_a.id), 10)
        .await
        .unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].company_id.as_deref(), Some(company_a.id.as_str()));
    let b = crate::infra::audit::list_events(pool, "audit-installation", Some(&company_b.id), 10)
        .await
        .unwrap();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].company_id.as_deref(), Some(company_b.id.as_str()));
    let foreign = crate::infra::audit::list_events(pool, "different-installation", None, 10)
        .await
        .unwrap();
    assert!(foreign.is_empty());

    assert!(app.owner_audit_events(None, 10).await.is_err());
    assert!(app
        .owner_audit_events(Some(&company_a.id), 10)
        .await
        .is_err());
    assert!(app.owner_audit_events(None, 0).await.is_err());
    // As três consultas sem sessão devem ser auditadas como negativas,
    // sem afirmar falsamente que o proprietário foi autenticado.
    let denied: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT outcome, actor_type, actor_id FROM organizational_audit_events
         WHERE installation_id = ? AND entity_type = 'audit' AND action = 'read'",
    )
    .bind("audit-installation")
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(denied.len(), 3);
    assert!(denied
        .iter()
        .all(|(outcome, actor_type, actor_id)| outcome == "denied"
            && actor_type.is_none()
            && actor_id.is_none()));
    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn organizational_audit_events_rollback_with_parent_transaction() {
    let file =
        std::env::temp_dir().join(format!("tina-audit-rollback-{}.db", uuid::Uuid::new_v4()));
    let db = Database::open(&file).await.unwrap();
    let pool = db.pool();
    let installation = InstallationRepository::new(pool)
        .create("audit-rollback", "owner")
        .await
        .unwrap();
    let company = CompanyRepository::new(pool)
        .create(&installation.id, "Original")
        .await
        .unwrap();

    let initial_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind(&installation.id)
    .fetch_one(pool)
    .await
    .unwrap();

    let mut transaction = pool.begin().await.unwrap();
    sqlx::query("UPDATE companies SET name = ? WHERE id = ? AND installation_id = ?")
        .bind("Temporaria")
        .bind(&company.id)
        .bind(&installation.id)
        .execute(&mut *transaction)
        .await
        .unwrap();
    let pending_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind(&installation.id)
    .fetch_one(&mut *transaction)
    .await
    .unwrap();
    assert_eq!(pending_events, initial_events + 1);
    transaction.rollback().await.unwrap();

    let persisted_name: String =
        sqlx::query_scalar("SELECT name FROM companies WHERE id = ? AND installation_id = ?")
            .bind(&company.id)
            .bind(&installation.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(persisted_name, "Original");
    let persisted_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind(&installation.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(persisted_events, initial_events);

    drop(db);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn audit_cursor_pagination_is_stable_and_scoped() {
    use crate::infra::audit::{list_events, list_events_before};
    let path = std::env::temp_dir().join(format!("tina-audit-page-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&path, "page-install", "page-owner")
        .await
        .unwrap();
    let pool = app.database().pool();
    let repo = CompanyRepository::new(pool);
    let a = repo.create("page-install", "Empresa A").await.unwrap();
    let b = repo.create("page-install", "Empresa B").await.unwrap();
    repo.update_name(&a.id, "page-install", "Empresa A2")
        .await
        .unwrap();
    let page = list_events(pool, "page-install", None, 2).await.unwrap();
    assert_eq!(page.len(), 2);
    assert_eq!(page[0].entity_id, a.id);
    assert_eq!(page[1].entity_id, b.id);
    let tail = list_events_before(pool, "page-install", None, &page[1].id, 2)
        .await
        .unwrap();
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0].entity_id, a.id);
    assert_eq!(tail[0].action, "created");
    assert!(
        list_events_before(pool, "page-install", Some(&a.id), &page[1].id, 2)
            .await
            .is_err()
    );
    assert!(
        list_events_before(pool, "foreign-install", None, &page[1].id, 2)
            .await
            .is_err()
    );
    assert!(app
        .owner_audit_events_before(None, &page[1].id, 2)
        .await
        .is_err());
    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn company_owner_attribution_is_atomic_and_does_not_leak() {
    let path = std::env::temp_dir().join(format!("tina-audit-actor-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&path, "actor-install", "actor-owner")
        .await
        .unwrap();
    let pool = app.database().pool();
    let repo = CompanyRepository::new(pool);
    assert!(app.owner_create_company("Locked").await.is_err());
    assert!(repo
        .create_as_owner("actor-install", "wrong-owner", "Invalid")
        .await
        .is_err());
    let company = repo
        .create_as_owner("actor-install", "actor-owner", "Authorized")
        .await
        .unwrap();
    repo.update_name_as_owner(&company.id, "actor-install", "actor-owner", "Renamed")
        .await
        .unwrap();
    assert!(repo
        .create_as_owner("actor-install", "actor-owner", "Renamed")
        .await
        .is_err());
    repo.archive_as_owner(&company.id, "actor-install", "actor-owner")
        .await
        .unwrap();
    let internal = repo.create("actor-install", "Internal").await.unwrap();
    let events = crate::infra::audit::list_events(pool, "actor-install", None, 10)
        .await
        .unwrap();
    // A criação com sessão bloqueada ("Locked") deixa um evento
    // `denied` (issue #165); os demais são os sucessos atribuídos.
    assert_eq!(events.len(), 5);
    assert_eq!(events[0].entity_id, internal.id);
    assert!(events[0].actor_id.is_none());
    for event in &events[1..4] {
        assert_eq!(event.entity_id, company.id);
        assert_eq!(event.actor_id.as_deref(), Some("actor-owner"));
        assert_eq!(event.actor_type.as_deref(), Some("owner"));
        assert_eq!(event.outcome, "success");
    }
    let denied = &events[4];
    assert_eq!(denied.entity_type, "company");
    assert_eq!(denied.action, "created");
    assert_eq!(denied.outcome, "denied");
    assert!(denied.actor_type.is_none() && denied.actor_id.is_none());
    let contexts: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(contexts, 0);
    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn fresh_installation_and_restart_do_not_seed_organization() {
    let path = std::env::temp_dir().join(format!("tina-empty-{}.db", uuid::Uuid::new_v4()));
    for _ in 0..2 {
        let app = crate::TinaApp::initialize_at(&path, "empty-install", "empty-owner")
            .await
            .unwrap();
        let pool = app.database().pool();
        for table in ["companies", "departments", "positions", "employees"] {
            let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(pool)
                .await
                .unwrap();
            assert_eq!(count, 0, "unexpected seeded records in {table}");
        }
        drop(app);
    }
    let _ = std::fs::remove_file(path);
}

// ============================================================================
// Testes de concorrência e falha transacional
// ============================================================================

#[tokio::test]
async fn concurrent_writes_serialize_correctly() {
    // Concorrência real (issue #165): várias tarefas escrevem ao
    // mesmo tempo na mesma trilha pelo caminho público do
    // proprietário. A trilha precisa terminar íntegra — sem perda,
    // sem duplicidade, com autoria correta e ordem estável.
    use std::collections::HashSet;
    use std::sync::Arc;

    let file =
        std::env::temp_dir().join(format!("tina-audit-concurrent-{}.db", uuid::Uuid::new_v4()));
    let app = Arc::new(
        crate::TinaApp::initialize_at(&file, "concurrent-install", "concurrent-owner")
            .await
            .unwrap(),
    );
    app.unlock_owner_for_test().unwrap();

    const TASKS: usize = 8;
    const WRITES_PER_TASK: usize = 5;
    let barrier = Arc::new(tokio::sync::Barrier::new(TASKS));
    let mut handles = Vec::new();
    for task in 0..TASKS {
        let app = Arc::clone(&app);
        let barrier = Arc::clone(&barrier);
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            let mut created = Vec::new();
            for write in 0..WRITES_PER_TASK {
                let company = app
                    .owner_create_company(&format!("Empresa Concorrente {task}-{write}"))
                    .await
                    .expect("escrita concorrente do proprietário deve pousar");
                created.push(company.id);
            }
            created
        }));
    }
    let mut company_ids = Vec::new();
    for handle in handles {
        company_ids.extend(handle.await.unwrap());
    }
    assert_eq!(company_ids.len(), TASKS * WRITES_PER_TASK);
    assert_eq!(
        company_ids.iter().collect::<HashSet<_>>().len(),
        company_ids.len(),
        "nenhuma empresa duplicada"
    );

    let pool = app.database().pool();
    let rows: Vec<(i64, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT rowid, id, entity_id, actor_type, actor_id FROM organizational_audit_events
         WHERE installation_id = ? AND entity_type = 'company'
           AND action = 'created' AND outcome = 'success'
         ORDER BY rowid",
    )
    .bind("concurrent-install")
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), TASKS * WRITES_PER_TASK, "nenhum evento perdido");
    assert_eq!(
        rows.iter().map(|row| &row.1).collect::<HashSet<_>>().len(),
        rows.len(),
        "nenhum evento duplicado"
    );
    assert_eq!(
        rows.iter().map(|row| &row.2).collect::<HashSet<_>>(),
        company_ids.iter().collect::<HashSet<_>>(),
        "cada empresa tem exatamente um evento"
    );
    assert!(
        rows.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "rowids estritamente crescentes na ordem da trilha"
    );
    assert!(rows.iter().all(|row| {
        row.3.as_deref() == Some("owner") && row.4.as_deref() == Some("concurrent-owner")
    }));

    let denied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events
         WHERE installation_id = ? AND outcome = 'denied'",
    )
    .bind("concurrent-install")
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(denied, 0, "escrita autorizada não gera negada");
    let contexts: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(contexts, 0, "nenhum contexto de autoria vazado");

    // A ordem vista pela consulta pública é a ordem de inserção, e a
    // paginação por cursor percorre a trilha inteira sem repetir.
    let page = crate::infra::audit::list_events(pool, "concurrent-install", None, 200)
        .await
        .unwrap();
    assert_eq!(page.len(), rows.len());
    let expected_order: Vec<&String> = rows.iter().rev().map(|row| &row.1).collect();
    assert_eq!(
        page.iter().map(|event| &event.id).collect::<Vec<_>>(),
        expected_order
    );
    let mut walked: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let batch = match &cursor {
            None => crate::infra::audit::list_events(pool, "concurrent-install", None, 7)
                .await
                .unwrap(),
            Some(before) => {
                crate::infra::audit::list_events_before(pool, "concurrent-install", None, before, 7)
                    .await
                    .unwrap()
            }
        };
        if batch.is_empty() {
            break;
        }
        cursor = Some(batch.last().unwrap().id.clone());
        walked.extend(batch.into_iter().map(|event| event.id));
    }
    assert_eq!(
        walked,
        expected_order
            .iter()
            .map(|id| (*id).clone())
            .collect::<Vec<_>>(),
        "cursor percorre a trilha sem perda nem repetição"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn concurrent_denied_writes_are_all_recorded_without_duplicates() {
    // Concorrência nas negadas (issue #165): tentativas simultâneas
    // com sessão bloqueada geram um `denied` cada — sem perda, sem
    // duplicidade e sem criar entidade alguma.
    use std::collections::HashSet;
    use std::sync::Arc;

    let file = std::env::temp_dir().join(format!(
        "tina-audit-concurrent-denied-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = Arc::new(
        crate::TinaApp::initialize_at(
            &file,
            "concurrent-denied-install",
            "concurrent-denied-owner",
        )
        .await
        .unwrap(),
    );
    // Sessão bloqueada de propósito.

    const TASKS: usize = 6;
    const ATTEMPTS_PER_TASK: usize = 4;
    let barrier = Arc::new(tokio::sync::Barrier::new(TASKS));
    let mut handles = Vec::new();
    for task in 0..TASKS {
        let app = Arc::clone(&app);
        let barrier = Arc::clone(&barrier);
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            for attempt in 0..ATTEMPTS_PER_TASK {
                let result = app
                    .owner_create_company(&format!("Empresa Negada {task}-{attempt}"))
                    .await;
                assert!(
                    matches!(result, Err(crate::error::TinaError::Unauthorized(_))),
                    "sessão bloqueada nega a escrita"
                );
            }
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }

    let pool = app.database().pool();
    let denied: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, entity_id, actor_type, actor_id FROM organizational_audit_events
         WHERE installation_id = ? AND entity_type = 'company'
           AND action = 'created' AND outcome = 'denied'",
    )
    .bind("concurrent-denied-install")
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(
        denied.len(),
        TASKS * ATTEMPTS_PER_TASK,
        "cada tentativa negada deixa exatamente um registro"
    );
    assert_eq!(
        denied
            .iter()
            .map(|row| &row.0)
            .collect::<HashSet<_>>()
            .len(),
        denied.len(),
        "nenhuma negada duplicada"
    );
    assert!(denied
        .iter()
        .all(|row| { row.1 == "concurrent-denied-install" && row.2.is_none() && row.3.is_none() }));
    let companies: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM companies")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(companies, 0, "nenhuma escrita negada criou empresa");

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn concurrent_rollback_and_installation_isolation_hold_under_mixed_writes() {
    // Continuidade da #8 (item 2 de TINA-ORG-008): rollback e
    // isolamento provados sob escritas concorrentes ao mesmo
    // tempo, no mesmo banco temporário. Duas instalações escrevem
    // simultaneamente (liberadas pela mesma barreira): criações de
    // sucesso, criações que falham por nome duplicado na própria
    // instalação (rollback da transação com contexto de autoria) e
    // transações explícitas que alteram a empresa semente e fazem
    // rollback. Nada disso pode deixar evento de sucesso enganoso,
    // dado parcial, contexto residual ou evento vazado para a
    // outra instalação.
    use std::collections::HashSet;
    use std::sync::Arc;

    let file = std::env::temp_dir().join(format!(
        "tina-audit-concurrent-rollback-isolation-{}.db",
        uuid::Uuid::new_v4()
    ));
    let db = Database::open(&file).await.unwrap();
    let pool = db.pool().clone();

    // (rótulo, installation_id, owner_id, nome da empresa semente)
    let mut installations = Vec::new();
    for (label, owner) in [("A", "owner-a"), ("B", "owner-b")] {
        let installation = InstallationRepository::new(&pool)
            .create(&format!("install-{label}"), owner)
            .await
            .unwrap();
        let seed_name = format!("Empresa Semente {label}");
        let seed = CompanyRepository::new(&pool)
            .create_as_owner(&installation.id, owner, &seed_name)
            .await
            .unwrap();
        installations.push((
            label,
            installation.id,
            owner.to_string(),
            seed_name,
            seed.id,
        ));
    }

    const SUCCESS_TASKS_PER_INSTALLATION: usize = 3;
    const WRITES_PER_TASK: usize = 4;
    const FAILURE_TASKS_PER_INSTALLATION: usize = 2;
    const ATTEMPTS_PER_TASK: usize = 4;
    // Por instalação: tarefas de sucesso + de falha + 1 de rollback.
    let total_tasks =
        installations.len() * (SUCCESS_TASKS_PER_INSTALLATION + FAILURE_TASKS_PER_INSTALLATION + 1);
    let barrier = Arc::new(tokio::sync::Barrier::new(total_tasks));

    let mut success_handles = Vec::new();
    let mut failure_handles = Vec::new();
    let mut rollback_handles = Vec::new();
    for (label, installation_id, owner_id, seed_name, seed_id) in &installations {
        for task in 0..SUCCESS_TASKS_PER_INSTALLATION {
            let pool = pool.clone();
            let barrier = Arc::clone(&barrier);
            let installation_id = installation_id.clone();
            let owner_id = owner_id.clone();
            let label = *label;
            success_handles.push(tokio::spawn(async move {
                barrier.wait().await;
                let mut created = Vec::new();
                for write in 0..WRITES_PER_TASK {
                    let company = CompanyRepository::new(&pool)
                        .create_as_owner(
                            &installation_id,
                            &owner_id,
                            &format!("Empresa Concorrente {label} {task}-{write}"),
                        )
                        .await
                        .expect("escrita concorrente válida deve pousar");
                    created.push(company.id);
                }
                (label, created)
            }));
        }
        for _ in 0..FAILURE_TASKS_PER_INSTALLATION {
            let pool = pool.clone();
            let barrier = Arc::clone(&barrier);
            let installation_id = installation_id.clone();
            let owner_id = owner_id.clone();
            let seed_name = seed_name.clone();
            failure_handles.push(tokio::spawn(async move {
                barrier.wait().await;
                for _ in 0..ATTEMPTS_PER_TASK {
                    // Nome já existe nesta instalação: a transação
                    // (contexto de autoria + insert) faz rollback.
                    let result = CompanyRepository::new(&pool)
                        .create_as_owner(&installation_id, &owner_id, &seed_name)
                        .await;
                    assert!(result.is_err(), "nome duplicado deve falhar");
                }
            }));
        }
        {
            let pool = pool.clone();
            let barrier = Arc::clone(&barrier);
            let installation_id = installation_id.clone();
            let seed_id = seed_id.clone();
            let label = *label;
            rollback_handles.push(tokio::spawn(async move {
                barrier.wait().await;
                let mut transaction = pool.begin().await.unwrap();
                sqlx::query("UPDATE companies SET name = ? WHERE id = ? AND installation_id = ?")
                    .bind(format!("Temporaria {label}"))
                    .bind(&seed_id)
                    .bind(&installation_id)
                    .execute(&mut *transaction)
                    .await
                    .unwrap();
                // Dentro da transação o evento existe; o rollback
                // precisa levar dado e evento juntos.
                let pending: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM organizational_audit_events
                     WHERE installation_id = ? AND entity_id = ?
                       AND action = 'updated' AND outcome = 'success'",
                )
                .bind(&installation_id)
                .bind(&seed_id)
                .fetch_one(&mut *transaction)
                .await
                .unwrap();
                assert_eq!(pending, 1, "evento pendente dentro da transação");
                transaction.rollback().await.unwrap();
            }));
        }
    }

    let mut created_by_label: std::collections::HashMap<&str, Vec<String>> =
        std::collections::HashMap::new();
    for handle in success_handles {
        let (label, created) = handle.await.unwrap();
        created_by_label.entry(label).or_default().extend(created);
    }
    for handle in failure_handles {
        handle.await.unwrap();
    }
    for handle in rollback_handles {
        handle.await.unwrap();
    }

    let expected_companies = 1 + SUCCESS_TASKS_PER_INSTALLATION * WRITES_PER_TASK;
    let mut all_event_ids = HashSet::new();
    for (label, installation_id, owner_id, seed_name, seed_id) in &installations {
        let created = &created_by_label[label];
        assert_eq!(created.len(), expected_companies - 1);

        // Dado: só a semente (nome original, sem o rollback) e os
        // sucessos; nenhuma duplicada, nenhuma "Temporaria".
        let companies: Vec<(String, String)> =
            sqlx::query_as("SELECT id, name FROM companies WHERE installation_id = ?")
                .bind(installation_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(companies.len(), expected_companies, "instalação {label}");
        assert_eq!(
            companies
                .iter()
                .filter(|(_, name)| name == seed_name)
                .count(),
            1,
            "falhas não duplicaram a semente de {label}"
        );
        assert!(
            companies
                .iter()
                .all(|(_, name)| !name.starts_with("Temporaria")),
            "rollback não deixou dado parcial em {label}"
        );
        let expected_ids: HashSet<&String> = created.iter().chain([seed_id]).collect();
        assert_eq!(
            companies.iter().map(|(id, _)| id).collect::<HashSet<_>>(),
            expected_ids,
            "empresas de {label} são exatamente semente + sucessos"
        );

        // Trilha: um evento de sucesso por empresa, autoria do
        // proprietário desta instalação, nenhum evento das falhas
        // nem do rollback (sem 'updated', sem 'denied').
        let events: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, entity_id, actor_type, actor_id
             FROM organizational_audit_events WHERE installation_id = ?",
        )
        .bind(installation_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events.len(), expected_companies, "eventos de {label}");
        assert_eq!(
            events.iter().map(|event| &event.1).collect::<HashSet<_>>(),
            expected_ids,
            "cada evento de {label} aponta para empresa da própria instalação"
        );
        assert!(events.iter().all(|event| {
            event.2.as_deref() == Some("owner") && event.3.as_deref() == Some(owner_id.as_str())
        }));
        for event in &events {
            assert!(
                all_event_ids.insert(event.0.clone()),
                "evento repetido entre instalações"
            );
        }

        // Consulta pública escopada só enxerga a própria instalação.
        let page = crate::infra::audit::list_events(&pool, installation_id, None, 200)
            .await
            .unwrap();
        assert_eq!(page.len(), expected_companies);
        assert!(page
            .iter()
            .all(|event| expected_ids.contains(&event.entity_id)));
    }

    // Nenhum evento aponta para empresa de outra instalação e
    // nenhum contexto de autoria sobreviveu às falhas/rollbacks.
    let leaked: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events e
         JOIN companies c ON c.id = e.entity_id
         WHERE c.installation_id <> e.installation_id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(leaked, 0, "nenhum evento vazou de instalação");
    let contexts: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(contexts, 0, "nenhum contexto de autoria residual");

    drop(db);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn audit_query_limit_is_validated_between_1_and_200() {
    // Item 1 da issue #165: limite fora de 1..=200 é rejeitado com
    // erro de validação — negativo não vira "sem limite" no SQLite
    // e nada é truncado em silêncio.
    use crate::error::TinaError;
    use crate::infra::audit::{list_events, list_events_before};

    let file = std::env::temp_dir().join(format!("tina-audit-limit-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "limit-install", "limit-owner")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();
    let pool = app.database().pool();
    let company = CompanyRepository::new(pool)
        .create("limit-install", "Empresa Limite")
        .await
        .unwrap();
    let cursor = list_events(pool, "limit-install", None, 1).await.unwrap()[0]
        .id
        .clone();
    assert!(!company.id.is_empty());

    for invalid in [i64::MIN, -1, 0, 201, i64::MAX] {
        let direct = list_events(pool, "limit-install", None, invalid).await;
        assert!(
            matches!(direct, Err(TinaError::Validation(_))),
            "list_events rejeita limite {invalid}"
        );
        let paged = list_events_before(pool, "limit-install", None, &cursor, invalid).await;
        assert!(
            matches!(paged, Err(TinaError::Validation(_))),
            "list_events_before rejeita limite {invalid} antes do cursor"
        );
        let owner = app.owner_audit_events(None, invalid).await;
        assert!(
            matches!(owner, Err(TinaError::Validation(_))),
            "owner_audit_events rejeita limite {invalid}"
        );
        let owner_paged = app.owner_audit_events_before(None, &cursor, invalid).await;
        assert!(
            matches!(owner_paged, Err(TinaError::Validation(_))),
            "owner_audit_events_before rejeita limite {invalid}"
        );
    }

    for valid in [1, 200] {
        assert_eq!(
            list_events(pool, "limit-install", None, valid)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(app.owner_audit_events(None, valid).await.unwrap().len(), 1);
    }

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn generic_org_writes_denied_by_session_scope_and_authority_are_recorded() {
    // Item 3 da issue #165: escritas organizacionais genéricas
    // negadas por sessão, escopo ou validação de autoridade geram
    // `denied` equivalente ao das ferramentas; falha de negócio
    // não gera evento.
    use crate::error::TinaError;

    let file =
        std::env::temp_dir().join(format!("tina-audit-org-denied-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "org-denied-install", "org-denied-owner")
        .await
        .unwrap();
    let pool = app.database().pool();

    async fn denied_events(pool: &sqlx::SqlitePool) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT entity_type, entity_id, action FROM organizational_audit_events
             WHERE installation_id = 'org-denied-install' AND outcome = 'denied'
             ORDER BY rowid",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    // Sessão bloqueada: cada escrita genérica nega e registra.
    assert!(matches!(
        app.owner_create_company("Empresa Bloqueada").await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_update_company_name("empresa-qualquer", "Novo Nome")
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_archive_department("departamento-qualquer").await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_create_position("departamento-qualquer", "Cargo", 1, 1, None)
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_deactivate_employee("funcionario-qualquer").await,
        Err(TinaError::Unauthorized(_))
    ));
    assert_eq!(
        denied_events(pool).await,
        vec![
            (
                "company".to_string(),
                "org-denied-install".to_string(),
                "created".to_string()
            ),
            (
                "company".to_string(),
                "empresa-qualquer".to_string(),
                "updated".to_string()
            ),
            (
                "department".to_string(),
                "departamento-qualquer".to_string(),
                "archived".to_string()
            ),
            (
                "position".to_string(),
                "org-denied-install".to_string(),
                "created".to_string()
            ),
            (
                "employee".to_string(),
                "funcionario-qualquer".to_string(),
                "deactivated".to_string()
            ),
        ]
    );
    let companies: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM companies")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(companies, 0, "negada por sessão não cria entidade");

    // Sessão ativa, alvo fora de escopo: a validação de autoridade
    // do repositório nega e o `denied` é registrado, sem vazar
    // detalhe além do erro já existente.
    app.unlock_owner_for_test().unwrap();
    let company = app.owner_create_company("Empresa Escopo").await.unwrap();
    assert!(matches!(
        app.owner_update_company_name("empresa-fora-de-escopo", "Nome")
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_create_department("empresa-fora-de-escopo", "X", "Fora", None)
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    // Funcionário inexistente/fora de escopo: negação por escopo com
    // o mesmo erro genérico de antes.
    assert!(matches!(
        app.owner_deactivate_employee("funcionario-fora-de-escopo")
            .await,
        Err(TinaError::Other(_))
    ));
    let denied = denied_events(pool).await;
    assert_eq!(denied.len(), 8);
    assert_eq!(
        &denied[5..],
        &[
            (
                "company".to_string(),
                "empresa-fora-de-escopo".to_string(),
                "updated".to_string()
            ),
            (
                "department".to_string(),
                "org-denied-install".to_string(),
                "created".to_string()
            ),
            (
                "employee".to_string(),
                "funcionario-fora-de-escopo".to_string(),
                "deactivated".to_string()
            ),
        ]
    );

    // Falha de negócio não é negação: nome duplicado e arquivar
    // empresa com departamento ativo falham sem gerar `denied`.
    assert!(app.owner_create_company("Empresa Escopo").await.is_err());
    app.owner_create_department(&company.id, "OPS", "Operações", None)
        .await
        .unwrap();
    assert!(app.owner_archive_company(&company.id).await.is_err());
    assert_eq!(
        denied_events(pool).await.len(),
        8,
        "falha de negócio não registra negada"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn archive_out_of_scope_records_denied_without_oracle() {
    // Correção do F1 da auditoria da PR #170 (issue #165):
    // arquivar empresa/departamento/cargo fora de escopo registra
    // `denied` como o update do mesmo alvo, sem vazar escopo —
    // o erro externo é idêntico ao da recusa de negócio. Arquivar
    // com dependentes ativos é negócio e não registra negada;
    // arquivar válido continua funcionando.
    use crate::error::TinaError;

    let file = std::env::temp_dir().join(format!(
        "tina-audit-archive-denied-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app =
        crate::TinaApp::initialize_at(&file, "archive-denied-install", "archive-denied-owner")
            .await
            .unwrap();
    let pool = app.database().pool();

    async fn denied_events(pool: &sqlx::SqlitePool) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT entity_type, entity_id, action FROM organizational_audit_events
             WHERE installation_id = 'archive-denied-install' AND outcome = 'denied'
             ORDER BY rowid",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    app.unlock_owner_for_test().unwrap();
    let company = app.owner_create_company("Empresa Arquivo").await.unwrap();
    let department = app
        .owner_create_department(&company.id, "OPS", "Operações", None)
        .await
        .unwrap();
    let position = app
        .owner_create_position(&department.id, "Analista", 1, 1, None)
        .await
        .unwrap();

    // Alvo inexistente: negação por escopo registra `denied` nos
    // três arquivamentos, com o erro genérico de sempre.
    let missing_company = app.owner_archive_company("empresa-inexistente").await;
    let missing_department = app.owner_archive_department("depto-inexistente").await;
    let missing_position = app.owner_archive_position("cargo-inexistente").await;
    for result in [&missing_company, &missing_department, &missing_position] {
        assert!(matches!(result, Err(TinaError::Other(_))));
    }
    assert_eq!(
        denied_events(pool).await,
        vec![
            (
                "company".to_string(),
                "empresa-inexistente".to_string(),
                "archived".to_string()
            ),
            (
                "department".to_string(),
                "depto-inexistente".to_string(),
                "archived".to_string()
            ),
            (
                "position".to_string(),
                "cargo-inexistente".to_string(),
                "archived".to_string()
            ),
        ]
    );

    // Alvo de outra instalação: mesma negação registrada, erro
    // idêntico ao de id inexistente e trilha estrangeira intacta.
    sqlx::query(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid)
         VALUES ('archive-foreign-install', 'Estrangeira', '/archive-foreign', '1', 'archive-foreign-owner')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO companies (id, installation_id, name)
         VALUES ('empresa-estrangeira', 'archive-foreign-install', 'Estrangeira')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO departments (id, company_id, name, code)
         VALUES ('depto-estrangeiro', 'empresa-estrangeira', 'Estrangeiro', 'EXT')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO positions (id, department_id, name, level, authority_level)
         VALUES ('cargo-estrangeiro', 'depto-estrangeiro', 'Estrangeiro', 1, 1)",
    )
    .execute(pool)
    .await
    .unwrap();
    let foreign_company = app.owner_archive_company("empresa-estrangeira").await;
    let foreign_department = app.owner_archive_department("depto-estrangeiro").await;
    let foreign_position = app.owner_archive_position("cargo-estrangeiro").await;
    assert_eq!(
        foreign_company.unwrap_err().to_string(),
        missing_company.unwrap_err().to_string(),
        "estrangeira e inexistente são indistinguíveis"
    );
    assert_eq!(
        foreign_department.unwrap_err().to_string(),
        missing_department.unwrap_err().to_string()
    );
    assert_eq!(
        foreign_position.unwrap_err().to_string(),
        missing_position.unwrap_err().to_string()
    );
    let denied = denied_events(pool).await;
    assert_eq!(denied.len(), 6);
    assert_eq!(
        &denied[3..],
        &[
            (
                "company".to_string(),
                "empresa-estrangeira".to_string(),
                "archived".to_string()
            ),
            (
                "department".to_string(),
                "depto-estrangeiro".to_string(),
                "archived".to_string()
            ),
            (
                "position".to_string(),
                "cargo-estrangeiro".to_string(),
                "archived".to_string()
            ),
        ]
    );
    let foreign_denied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events
         WHERE installation_id = 'archive-foreign-install' AND outcome = 'denied'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(foreign_denied, 0, "negada fica só na instalação própria");
    let foreign_status: String =
        sqlx::query_scalar("SELECT status FROM companies WHERE id = 'empresa-estrangeira'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(foreign_status, "active", "alvo estrangeiro não é arquivado");

    // Dependentes ativos: recusa de negócio, sem `denied` — e com
    // a mesma mensagem externa da negação por escopo.
    app.owner_create_employee(&position.id, "Funcionária", None, None)
        .await
        .unwrap();
    let busy_position = app.owner_archive_position(&position.id).await;
    let busy_department = app.owner_archive_department(&department.id).await;
    let busy_company = app.owner_archive_company(&company.id).await;
    assert_eq!(
        busy_company.unwrap_err().to_string(),
        "empresa indisponível ou com departamentos ativos"
    );
    assert_eq!(
        busy_department.unwrap_err().to_string(),
        "departamento indisponível ou com cargos ativos"
    );
    assert_eq!(
        busy_position.unwrap_err().to_string(),
        "cargo indisponível ou com funcionários ativos"
    );
    assert_eq!(
        denied_events(pool).await.len(),
        6,
        "recusa de negócio não registra negada"
    );

    // Arquivamento válido segue funcionando, sem gerar negada.
    let free_position = app
        .owner_create_position(&department.id, "Estagiário", 1, 1, None)
        .await
        .unwrap();
    app.owner_archive_position(&free_position.id).await.unwrap();
    let empty_department = app
        .owner_create_department(&company.id, "ADM", "Administrativo", None)
        .await
        .unwrap();
    app.owner_archive_department(&empty_department.id)
        .await
        .unwrap();
    let empty_company = app.owner_create_company("Empresa Vazia").await.unwrap();
    app.owner_archive_company(&empty_company.id).await.unwrap();
    let statuses: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, status FROM positions WHERE id = ?
         UNION ALL SELECT id, status FROM departments WHERE id = ?
         UNION ALL SELECT id, status FROM companies WHERE id = ?",
    )
    .bind(&free_position.id)
    .bind(&empty_department.id)
    .bind(&empty_company.id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert!(statuses.iter().all(|(_, status)| status == "inactive"));
    assert_eq!(
        denied_events(pool).await.len(),
        6,
        "arquivamento válido não registra negada"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn failed_operation_does_not_create_audit_event() {
    let file = std::env::temp_dir().join(format!("tina-audit-fail-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "fail-install", "fail-owner")
        .await
        .unwrap();

    let initial_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind("fail-install")
    .fetch_one(app.database().pool())
    .await
    .unwrap();

    // Tentar arquivar empresa com departamentos ativos deve falhar
    let company = CompanyRepository::new(app.database().pool())
        .create("fail-install", "Empresa Teste")
        .await
        .unwrap();

    DepartmentRepository::new(app.database().pool())
        .create(&company.id, "DEPT-001", "Teste", None)
        .await
        .unwrap();

    // Eventos criados pelos INSERTs de company e department
    let after_crud_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind("fail-install")
    .fetch_one(app.database().pool())
    .await
    .unwrap();

    // Esta tentativa de archive deve falhar
    let result = CompanyRepository::new(app.database().pool())
        .archive_as_owner(&company.id, "fail-install", "fail-owner")
        .await;
    assert!(result.is_err());

    // Eventos não deve ter aumentado após a tentativa falha
    let final_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind("fail-install")
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(after_crud_events, final_events);

    drop(app);
    let _ = std::fs::remove_file(file);
}

// ============================================================================
// Testes de escalada de privilégios
// ============================================================================

#[tokio::test]
async fn wrong_owner_cannot_attribute_events() {
    let file =
        std::env::temp_dir().join(format!("tina-audit-escalation-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "escalation-install", "escalation-owner")
        .await
        .unwrap();

    let repo = CompanyRepository::new(app.database().pool());

    // Tentar criar empresa com owner_id errado deve falhar
    let result = repo.create_as_owner("escalation-install", "wrong-owner", "Empresas Erradas");
    assert!(result.await.is_err());

    // Criar empresa corretamente deve funcionar e atribuir ao owner correto
    let company = repo
        .create_as_owner("escalation-install", "escalation-owner", "Empresa Valida")
        .await
        .unwrap();

    // Verificar o evento foi atribuído corretamente
    let events = crate::infra::audit::list_events(
        app.database().pool(),
        "escalation-install",
        Some(&company.id),
        10,
    )
    .await
    .unwrap();

    for event in &events {
        if event.entity_id == company.id {
            assert_eq!(event.actor_type.as_deref(), Some("owner"));
            assert_eq!(event.actor_id.as_deref(), Some("escalation-owner"));
        }
    }

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn audit_events_cannot_be_modified_or_deleted() {
    let file =
        std::env::temp_dir().join(format!("tina-audit-immutable-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "immutable-install", "immutable-owner")
        .await
        .unwrap();

    let pool = app.database().pool();

    // Criar alguns eventos
    CompanyRepository::new(pool)
        .create("immutable-install", "Empresa Teste")
        .await
        .unwrap();

    // Obter ID de um evento
    let event_id: String = sqlx::query_scalar("SELECT id FROM organizational_audit_events LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();

    // Tentar atualizar deve falhar
    let result = sqlx::query("UPDATE organizational_audit_events SET action = 'fake' WHERE id = ?")
        .bind(&event_id)
        .execute(pool)
        .await;
    assert!(result.is_err() || result.unwrap().rows_affected() == 0);

    // Tentar deletar deve falhar
    let result = sqlx::query("DELETE FROM organizational_audit_events WHERE id = ?")
        .bind(&event_id)
        .execute(pool)
        .await;
    assert!(result.is_err() || result.unwrap().rows_affected() == 0);

    drop(app);
    let _ = std::fs::remove_file(file);
}

// ============================================================================
// Testes de regressão para problemas identificados
// ============================================================================

#[tokio::test]
async fn update_supervisor_as_owner_creates_proper_audit_event() {
    // Teste: update_supervisor_as_owner deve usar begin_owner_write/commit_owner_write
    // para criar eventos de auditoria com o actor correto
    let file =
        std::env::temp_dir().join(format!("tina-audit-supervisor-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "supervisor-install", "supervisor-owner")
        .await
        .unwrap();

    let pool = app.database().pool();

    // Desbloquear sessão para operações autorizadas
    app.unlock_owner_for_test().unwrap();

    // Criar empresa, departamento, cargo
    let company = CompanyRepository::new(pool)
        .create("supervisor-install", "Empresa Teste")
        .await
        .unwrap();
    let dept = DepartmentRepository::new(pool)
        .create(&company.id, "DEPT-001", "Teste", None)
        .await
        .unwrap();
    let position = PositionRepository::new(pool)
        .create(&dept.id, "Cargo 1", 1, 1, None)
        .await
        .unwrap();

    let emp1 = crate::infra::EmployeeRepository::new(pool)
        .create_as_owner(
            "supervisor-install",
            "supervisor-owner",
            &position.id,
            "Funcionário 1",
            None,
            None,
        )
        .await
        .unwrap();

    // Criar segundo funcionário para ser supervisor (não auto-supervisão)
    let position2 = PositionRepository::new(pool)
        .create(&dept.id, "Cargo 2", 2, 2, None)
        .await
        .unwrap();
    let emp2 = crate::infra::EmployeeRepository::new(pool)
        .create_as_owner(
            "supervisor-install",
            "supervisor-owner",
            &position2.id,
            "Funcionário 2",
            None,
            None,
        )
        .await
        .unwrap();

    // Atualizar supervisor (emp1 sob emp2)
    app.owner_update_employee_supervisor(&emp1.id, Some(&emp2.id))
        .await
        .unwrap();

    // Verificar se o evento foi criado com actor correto
    let events = crate::infra::audit::list_events(pool, "supervisor-install", None, 10)
        .await
        .unwrap();

    let update_event = events
        .iter()
        .find(|e| e.entity_type == "employee" && e.action == "updated");
    assert!(update_event.is_some(), "Deve existir evento de atualização");
    let event = update_event.unwrap();
    assert_eq!(
        event.actor_type.as_deref(),
        Some("owner"),
        "Actor type deve ser 'owner'"
    );
    assert_eq!(
        event.actor_id.as_deref(),
        Some("supervisor-owner"),
        "Actor ID deve ser o owner UUID"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn audit_query_does_not_create_denied_event_for_authorized_session() {
    // Teste: owner_audit_events não deve registrar denied antes da autorização
    // Quando a sessão está ativa, não deve criar eventos denied
    let file = std::env::temp_dir().join(format!("tina-audit-query-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "query-install", "query-owner")
        .await
        .unwrap();

    app.unlock_owner_for_test().unwrap();

    let initial_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind("query-install")
    .fetch_one(app.database().pool())
    .await
    .unwrap();

    // Consulta autorizada deve funcionar sem criar denied event
    let _ = app.owner_audit_events(None, 10).await.unwrap();

    let final_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE installation_id = ? AND outcome = 'denied'",
    )
    .bind("query-install")
    .fetch_one(app.database().pool())
    .await
    .unwrap();

    assert_eq!(
        final_events, 0,
        "Não deve criar eventos denied para sessão autorizada"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn denied_operations_are_auditied() {
    // Teste: Operações administrativas negadas devem ser auditadas
    let file = std::env::temp_dir().join(format!("tina-audit-denied-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "denied-install", "denied-owner")
        .await
        .unwrap();

    // Não chamar unlock_owner_for_test - sessão está bloqueada

    // Tentar listar auditoria sem sessão ativa deve registrar denied
    let _ = app.owner_audit_events(None, 10).await;

    // Verificar se foi criado um evento denied
    let denied_events: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT outcome, actor_type, actor_id FROM organizational_audit_events
         WHERE installation_id = ? AND entity_type = 'audit' AND action = 'read'",
    )
    .bind("denied-install")
    .fetch_all(app.database().pool())
    .await
    .unwrap();

    // Deve ter pelo menos 1 evento denied
    assert!(
        !denied_events.is_empty(),
        "Deve registrar evento denied para sessão bloqueada"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}

// ============================================================================
// Testes de transação única e atomicidade
// ============================================================================

#[tokio::test]
async fn supervisor_change_single_transaction_rollback_on_error() {
    // Teste: rollback limpa contexto de auditoria mesmo em falha
    let file = std::env::temp_dir().join(format!(
        "tina-audit-rollback-tx-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = crate::TinaApp::initialize_at(&file, "rollback-install", "rollback-owner")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();

    let pool = app.database().pool();

    // Criar empresa, departamento, cargo
    let company = CompanyRepository::new(pool)
        .create("rollback-install", "Empresa Teste")
        .await
        .unwrap();
    let dept = DepartmentRepository::new(pool)
        .create(&company.id, "DEPT-001", "Teste", None)
        .await
        .unwrap();
    let position = PositionRepository::new(pool)
        .create(&dept.id, "Cargo 1", 1, 1, None)
        .await
        .unwrap();

    let emp1 = crate::infra::EmployeeRepository::new(pool)
        .create_as_owner(
            "rollback-install",
            "rollback-owner",
            &position.id,
            "Funcionário 1",
            None,
            None,
        )
        .await
        .unwrap();

    // Tentar auto-supervisão (deverá falhar)
    let result = app
        .owner_update_employee_supervisor(&emp1.id, Some(&emp1.id))
        .await;
    assert!(result.is_err(), "Auto-supervisão deve falhar");

    // Verificar que NENHUM contexto residual permanece
    let context_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        context_count, 0,
        "Nenhum contexto residual deve permanecer após rollback"
    );

    // Verificar que o evento de tentativa falhada NÃO foi criado
    let denied_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE entity_type = 'employee' AND action = 'updated' AND outcome = 'denied'"
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        denied_count, 0,
        "Evento de atualização negada não deve existir"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn supervisor_change_rejects_invalid_owner_context() {
    // Teste: alteração rejeitada quando owner_uuid não corresponde à instalação
    let file = std::env::temp_dir().join(format!(
        "tina-audit-invalid-owner-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = crate::TinaApp::initialize_at(&file, "invalid-install", "valid-owner")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();

    let pool = app.database().pool();

    // Criar estrutura organizacional
    let company = CompanyRepository::new(pool)
        .create("invalid-install", "Empresa")
        .await
        .unwrap();
    let dept = DepartmentRepository::new(pool)
        .create(&company.id, "DEPT", "Teste", None)
        .await
        .unwrap();
    let position = PositionRepository::new(pool)
        .create(&dept.id, "Cargo 1", 1, 1, None)
        .await
        .unwrap();

    let emp = crate::infra::EmployeeRepository::new(pool)
        .create_as_owner(
            "invalid-install",
            "valid-owner",
            &position.id,
            "Funcionário",
            None,
            None,
        )
        .await
        .unwrap();

    // Tentar alterar supervisor com owner_uuid inválido via direct repository call
    let result = crate::infra::HierarchyService::new(pool)
        .set_supervisor_with_owner(
            &emp.id,
            &company.id,
            "invalid-install",
            "wrong-owner", // owner_uuid incorreto
            Some(&emp.id), // auto-supervisão também é rejeitada, mas pelo less strict error
            None,
        )
        .await;

    assert!(result.is_err(), "Deve rejeitar owner_uuid inválido");
    assert!(matches!(
        result.unwrap_err(),
        crate::error::TinaError::Unauthorized(_)
    ));

    // Verificar ausência de contexto residual
    let context_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        context_count, 0,
        "Nenhum contexto deve permanecer após falha"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn failed_write_operations_are_auditied() {
    // Teste: operações de escrita que falham devem registrar auditoria denied
    // Este teste verifica que operações rejeitadas pela autorização são auditadas
    let file = std::env::temp_dir().join(format!(
        "tina-audit-write-denied-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = crate::TinaApp::initialize_at(&file, "write-denied-install", "write-denied-owner")
        .await
        .unwrap();

    // Não chamar unlock_owner_for_test - sessão está bloqueada

    // Tentar criar empresa deve falhar por falta de sessão
    let result = app.owner_create_company("Empresa Teste").await;
    assert!(
        result.is_err(),
        "Criação de empresa deve falhar com sessão bloqueada"
    );

    // Desde a issue #165 a escrita genérica negada por sessão
    // registra o evento `denied` na trilha, como as ferramentas.
    let denied: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT entity_type, action, actor_type, actor_id FROM organizational_audit_events
         WHERE installation_id = ? AND outcome = 'denied'",
    )
    .bind("write-denied-install")
    .fetch_all(app.database().pool())
    .await
    .unwrap();
    assert_eq!(denied.len(), 1);
    assert_eq!(denied[0].0, "company");
    assert_eq!(denied[0].1, "created");
    assert!(denied[0].2.is_none() && denied[0].3.is_none());

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn supervisor_change_atomicity_with_failed_supervision_cycle() {
    // Teste: tentativa de criar ciclo falha sem efeitos colaterais
    let file = std::env::temp_dir().join(format!("tina-audit-cycle-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "cycle-install", "cycle-owner")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();

    let pool = app.database().pool();

    // Criar empresa, departamento, 3 cargos
    let company = CompanyRepository::new(pool)
        .create("cycle-install", "Empresa")
        .await
        .unwrap();
    let dept = DepartmentRepository::new(pool)
        .create(&company.id, "DEPT", "Teste", None)
        .await
        .unwrap();

    let pos1 = PositionRepository::new(pool)
        .create(&dept.id, "Cargo 1", 1, 1, None)
        .await
        .unwrap();
    let pos2 = PositionRepository::new(pool)
        .create(&dept.id, "Cargo 2", 2, 2, None)
        .await
        .unwrap();
    let pos3 = PositionRepository::new(pool)
        .create(&dept.id, "Cargo 3", 3, 3, None)
        .await
        .unwrap();

    // Criar 3 funcionários sem supervisores
    let emp1 = crate::infra::EmployeeRepository::new(pool)
        .create_as_owner(
            "cycle-install",
            "cycle-owner",
            &pos1.id,
            "Emp 1",
            None,
            None,
        )
        .await
        .unwrap();
    let emp2 = crate::infra::EmployeeRepository::new(pool)
        .create_as_owner(
            "cycle-install",
            "cycle-owner",
            &pos2.id,
            "Emp 2",
            None,
            None,
        )
        .await
        .unwrap();
    let emp3 = crate::infra::EmployeeRepository::new(pool)
        .create_as_owner(
            "cycle-install",
            "cycle-owner",
            &pos3.id,
            "Emp 3",
            None,
            None,
        )
        .await
        .unwrap();

    // Tentar criar ciclo: emp1 -> emp2 -> emp3 -> emp1
    app.owner_update_employee_supervisor(&emp1.id, Some(&emp2.id))
        .await
        .unwrap();
    app.owner_update_employee_supervisor(&emp2.id, Some(&emp3.id))
        .await
        .unwrap();

    // Este deve falhar por ciclo
    let result = app
        .owner_update_employee_supervisor(&emp3.id, Some(&emp1.id))
        .await;
    assert!(result.is_err(), "Ciclo de supervisão deve ser rejeitado");

    // Verificar que NENHUM contexto residual permanece
    let context_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(context_count, 0, "Nenhum contexto residual deve permanecer");

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn installation_isolation_preserved_in_audit_events() {
    // Teste: eventos de uma instalação não aparecem em outra
    let file1 = std::env::temp_dir().join(format!("tina-isolation-1-{}.db", uuid::Uuid::new_v4()));
    let file2 = std::env::temp_dir().join(format!("tina-isolation-2-{}.db", uuid::Uuid::new_v4()));

    let app1 = crate::TinaApp::initialize_at(&file1, "install-1", "owner-1")
        .await
        .unwrap();
    let app2 = crate::TinaApp::initialize_at(&file2, "install-2", "owner-2")
        .await
        .unwrap();

    app1.unlock_owner_for_test().unwrap();
    app2.unlock_owner_for_test().unwrap();

    let pool1 = app1.database().pool();
    let pool2 = app2.database().pool();

    // Criar empresa em cada instalação
    let company1 = CompanyRepository::new(pool1)
        .create("install-1", "Empresa 1")
        .await
        .unwrap();
    let company2 = CompanyRepository::new(pool2)
        .create("install-2", "Empresa 2")
        .await
        .unwrap();

    // Atualizar nome das empresas
    CompanyRepository::new(pool1)
        .update_name_as_owner(&company1.id, "install-1", "owner-1", "Empresa 1 Atualizada")
        .await
        .unwrap();
    CompanyRepository::new(pool2)
        .update_name_as_owner(&company2.id, "install-2", "owner-2", "Empresa 2 Atualizada")
        .await
        .unwrap();

    // Verificar isolamento de eventos
    let events1: Vec<(String, String)> = sqlx::query_as(
        "SELECT entity_type, company_id FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind("install-1")
    .fetch_all(pool1)
    .await
    .unwrap();

    let events2: Vec<(String, String)> = sqlx::query_as(
        "SELECT entity_type, company_id FROM organizational_audit_events WHERE installation_id = ?",
    )
    .bind("install-2")
    .fetch_all(pool2)
    .await
    .unwrap();

    // install-1 só deve ter eventos de company1
    for (entity_type, cid) in &events1 {
        assert_eq!(
            entity_type, "company",
            "install-1 deve ter apenas eventos de company"
        );
        assert_eq!(
            cid, &company1.id,
            "install-1 deve ter apenas eventos de company1"
        );
    }

    // install-2 só deve ter eventos de company2
    for (entity_type, cid) in &events2 {
        assert_eq!(
            entity_type, "company",
            "install-2 deve ter apenas eventos de company"
        );
        assert_eq!(
            cid, &company2.id,
            "install-2 deve ter apenas eventos de company2"
        );
    }

    // Verificar que os contextos são limpos
    let contexts1: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool1)
            .await
            .unwrap();

    let contexts2: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool2)
            .await
            .unwrap();

    assert_eq!(contexts1, 0, "Nenhum contexto residual em install-1");
    assert_eq!(contexts2, 0, "Nenhum contexto residual em install-2");

    drop(app1);
    drop(app2);
    let _ = std::fs::remove_file(file1);
    let _ = std::fs::remove_file(file2);
}

#[tokio::test]
async fn department_update_description_creates_audit_event() {
    // Teste: atualização de descrição do departamento cria evento de auditoria
    let file = std::env::temp_dir().join(format!("tina-dept-desc-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "desc-install", "desc-owner")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();

    let pool = app.database().pool();

    // Criar empresa, departamento
    let company = CompanyRepository::new(pool)
        .create("desc-install", "Empresa")
        .await
        .unwrap();
    let dept = DepartmentRepository::new(pool)
        .create(&company.id, "DEPT-001", "Teste", Some("Descrição inicial"))
        .await
        .unwrap();

    // Verificar descrição inicial
    let initial_desc: Option<String> =
        sqlx::query_scalar("SELECT description FROM departments WHERE id = ?")
            .bind(&dept.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(initial_desc, Some("Descrição inicial".to_string()));

    // Atualizar nome e descrição usando o método atômico
    DepartmentRepository::new(pool)
        .update_details_as_owner(
            &dept.id,
            "desc-install",
            "desc-owner",
            "Teste Atualizado",
            Some("Nova descrição"),
        )
        .await
        .unwrap();

    // Verificar que a descrição foi atualizada
    let updated_desc: Option<String> =
        sqlx::query_scalar("SELECT description FROM departments WHERE id = ?")
            .bind(&dept.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(updated_desc, Some("Nova descrição".to_string()));

    // Verificar que o nome foi atualizado
    let updated_name: String = sqlx::query_scalar("SELECT name FROM departments WHERE id = ?")
        .bind(&dept.id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(updated_name, "Teste Atualizado");

    // Verificar auditoria
    let event_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE entity_type = 'department' AND action = 'updated' AND outcome = 'success'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(
        event_count >= 1,
        "Deve ter pelo menos 1 evento de atualização de department"
    );

    // Verificar ausência de contexto residual
    let context_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(context_count, 0, "Nenhum contexto residual deve permanecer");

    drop(app);
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn department_update_details_rejects_unauthorized() {
    // Teste: atualização rejeitada quando não é dono da instalação
    let file = std::env::temp_dir().join(format!("tina-dept-unauth-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&file, "unauth-install", "owner-1")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();

    let pool = app.database().pool();

    // Criar empresa, departamento
    let company = CompanyRepository::new(pool)
        .create("unauth-install", "Empresa")
        .await
        .unwrap();
    let dept = DepartmentRepository::new(pool)
        .create(&company.id, "DEPT-001", "Teste", None)
        .await
        .unwrap();

    // Criar outra instalação com outro owner
    let file2 =
        std::env::temp_dir().join(format!("tina-dept-unauth-2-{}.db", uuid::Uuid::new_v4()));
    let app2 = crate::TinaApp::initialize_at(&file2, "unauth-install", "owner-2")
        .await
        .unwrap();
    let _ = app2.lock_owner(); // Bloqueia o owner-2

    // Tentar atualizar department como owner-2 (sem unlock)
    let result = app2
        .owner_update_department_details(&dept.id, "Novo Nome", Some("Nova desc"))
        .await;
    assert!(result.is_err(), "Deve rejeitar atualização não autorizada");

    // Verificar ausência de contexto residual
    let context_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_actor_context")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(context_count, 0, "Nenhum contexto residual após falha");

    drop(app);
    drop(app2);
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(file2);
}

/// Conferência formal de cobertura (TINA-ORG-008, item 3): trava a
/// presença dos triggers de auditoria esperados num banco descartável
/// recém-migrado. Não prova os eventos explícitos em código nem fecha
/// as lacunas nomeadas no documento (scheduled_tasks, agent_credentials).
#[tokio::test]
async fn audit_trigger_coverage_is_locked_in_fresh_database() {
    let (db, path) = setup_test_db("trigger-coverage").await;
    let pool = db.pool();
    let expected = [
        "audit_companies_insert",
        "audit_companies_update",
        "audit_departments_insert",
        "audit_departments_update",
        "audit_positions_insert",
        "audit_positions_update",
        "audit_employees_insert",
        "audit_employees_update",
        "audit_agent_model_profiles_insert",
        "audit_agent_permission_granted",
        "audit_agent_permission_revoked",
        "audit_employee_memory_insert",
        "audit_employee_memory_status",
        "audit_performance_reviews_insert",
        "audit_performance_reviews_completed",
        "audit_performance_reviews_superseded",
        "audit_employee_operational_events_insert",
        "audit_professional_record_insert",
        "audit_employee_company_transfer_insert",
        "audit_execution_reviews_insert",
        "audit_execution_reviews_decided",
        "audit_skill_validation_runs_insert",
        "audit_capacity_reports_insert",
        "audit_capacity_reports_resolved",
        "audit_hiring_requests_insert",
        "audit_hiring_requests_decided",
        "audit_delegations_controlled_insert",
        "audit_delegations_controlled_transition",
    ];
    for trigger in expected {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name = ?",
        )
        .bind(trigger)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "trigger de auditoria ausente: {trigger}");
    }
    drop(db);
    cleanup_test_db(&path);
}

#[tokio::test]
async fn sensitive_writes_denied_by_session_scope_and_authority_are_recorded() {
    // Item 4 do TINA-ORG-008 (Refs #8): backup, agenda e concessão
    // de ferramenta negados por sessão bloqueada, escopo ou
    // autoridade registram `denied` sem autor e sem conteúdo
    // sensível (senha, caminho, título e instrução nunca entram);
    // leitura da trilha com empresa fora da instalação também.
    // Falha de negócio/validação não gera `denied`.
    use crate::error::TinaError;
    use crate::infra::scheduled_tasks::{NewScheduledTask, ScheduleKind};

    let file = std::env::temp_dir().join(format!(
        "tina-audit-sensitive-denied-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = crate::TinaApp::initialize_at(&file, "sensitive-denied-install", "sensitive-owner")
        .await
        .unwrap();
    let pool = app.database().pool();

    async fn denied_events(
        pool: &sqlx::SqlitePool,
    ) -> Vec<(
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
    )> {
        sqlx::query_as(
            "SELECT entity_type, entity_id, action, actor_type, actor_id, metadata_json
             FROM organizational_audit_events
             WHERE installation_id = 'sensitive-denied-install' AND outcome = 'denied'
             ORDER BY rowid",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    // Sessão bloqueada: cada escrita sensível nega e registra.
    let backup_path = std::env::temp_dir().join("tina-backup-negado.tinabak");
    assert!(matches!(
        app.owner_export_backup(&backup_path, "senha-secreta").await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_validate_backup(&backup_path, "senha-secreta")
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_import_backup(&backup_path, "senha-secreta", "IMPORTAR")
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_create_scheduled_task(NewScheduledTask {
            title: "Título sensível".into(),
            instruction: "Instrução sensível".into(),
            employee_id: None,
            kind: ScheduleKind::Daily,
            run_at: None,
            time_of_day: Some("09:00".into()),
            weekday: None,
        })
        .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_pause_scheduled_task("tarefa-qualquer").await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_resume_scheduled_task("tarefa-qualquer").await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_remove_scheduled_task("tarefa-qualquer").await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_cancel_scheduled_task_run("execucao-qualquer")
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_change_tool_access("funcionario-qualquer", "assign_tool", "get_company")
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    // Ação arbitrária de quem chamou não entra na trilha: registra
    // só o nome genérico conhecido.
    assert!(matches!(
        app.owner_change_tool_access(
            "funcionario-qualquer",
            "acao-inventada-com-segredo",
            "get_company"
        )
        .await,
        Err(TinaError::Unauthorized(_))
    ));

    let denied = denied_events(pool).await;
    let summary: Vec<(&str, &str, &str)> = denied
        .iter()
        .map(|row| (row.0.as_str(), row.1.as_str(), row.2.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("backup", "sensitive-denied-install", "backup_export"),
            ("backup", "sensitive-denied-install", "backup_validate"),
            ("backup", "sensitive-denied-install", "backup_import"),
            (
                "scheduled_task",
                "sensitive-denied-install",
                "scheduled_task_create"
            ),
            ("scheduled_task", "tarefa-qualquer", "scheduled_task_pause"),
            ("scheduled_task", "tarefa-qualquer", "scheduled_task_resume"),
            ("scheduled_task", "tarefa-qualquer", "scheduled_task_remove"),
            (
                "scheduled_task_run",
                "execucao-qualquer",
                "scheduled_task_cancel_run"
            ),
            ("tool", "funcionario-qualquer", "assign_tool"),
            ("tool", "funcionario-qualquer", "tool_access_change"),
        ]
    );
    assert!(denied
        .iter()
        .all(|row| row.3.is_none() && row.4.is_none() && row.5 == "{}"));
    assert!(!backup_path.exists(), "export negado não cria arquivo");

    // Sessão ativa: escopo e autoridade negam e registram.
    app.unlock_owner_for_test().unwrap();
    assert!(matches!(
        app.owner_change_tool_access("funcionario-fora-de-escopo", "assign_tool", "get_company")
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_change_tool_access("funcionario-qualquer", "assign_tool", "ferramenta-invalida")
            .await,
        Err(TinaError::PermissionDenied(_))
    ));
    assert!(matches!(
        app.owner_audit_events(Some("empresa-fora-de-escopo"), 10)
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    assert!(matches!(
        app.owner_audit_events_before(Some("empresa-fora-de-escopo"), "cursor-qualquer", 10)
            .await,
        Err(TinaError::Unauthorized(_))
    ));
    let denied = denied_events(pool).await;
    assert_eq!(denied.len(), 14);
    assert_eq!(
        denied[10..]
            .iter()
            .map(|row| (row.0.as_str(), row.1.as_str(), row.2.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("tool", "funcionario-fora-de-escopo", "assign_tool"),
            ("tool", "funcionario-qualquer", "assign_tool"),
            ("audit", "sensitive-denied-install", "read"),
            ("audit", "sensitive-denied-install", "read"),
        ]
    );

    // Falha de negócio/validação não é negação: confirmação de
    // importação errada, tarefa inexistente e operação de acesso
    // inválida falham sem gerar `denied`.
    assert!(matches!(
        app.owner_import_backup(&backup_path, "senha-secreta", "confirmacao-errada")
            .await,
        Err(TinaError::Validation(_))
    ));
    assert!(matches!(
        app.owner_pause_scheduled_task("tarefa-inexistente").await,
        Err(TinaError::Validation(_))
    ));
    assert!(matches!(
        app.owner_change_tool_access("funcionario-qualquer", "operacao-invalida", "get_company")
            .await,
        Err(TinaError::Validation(_))
    ));
    assert_eq!(
        denied_events(pool).await.len(),
        14,
        "falha de negócio não registra negada"
    );

    drop(app);
    let _ = std::fs::remove_file(file);
}
