//! Testes de integração das avaliações profissionais com evidências (#60).
//!
//! Usam SQLite real em arquivos temporários — sem mocks — porque as regras
//! dependem de constraints e triggers: avaliação sem evidência não conclui,
//! avaliação concluída é imutável, correções acontecem por supersessão e o
//! histórico acompanha a matrícula permanente (024) entre departamentos.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use ed25519_dalek::SigningKey;

use crate::core::employee::Employee;
use crate::infra::agent_audit_chain::{record_event, AuditEventInput, MemoryAnchorStore};
use crate::infra::agent_credentials::register_credential;
use crate::infra::{
    AssignmentService, CompanyRepository, CriterionVerdict, DepartmentRepository,
    EmployeeRepository, EvidenceKind, InstallationRepository, NewPerformanceReview,
    NewReviewCriterion, NewReviewEvidence, PerformanceReview, PerformanceReviewRepository,
    PositionRepository, ReviewOutcome, ReviewStatus, ReviewerType, TinaCentralDraft,
};
use crate::Database;

struct Org {
    installation_id: String,
    company_id: String,
    department_id: String,
    position_id: String,
}

async fn setup_test_db(test_name: &str) -> (Database, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();

    let path = std::env::temp_dir().join(format!(
        "tina-performance-test-{}-{}.db",
        test_name, timestamp
    ));
    let path_str = path.to_string_lossy().to_string();

    let db = Database::open(Path::new(&path))
        .await
        .expect("Failed to create test database");

    (db, path_str)
}

fn cleanup_test_db(path: &str) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{path}{suffix}"));
    }
}

async fn setup_organization(db: &Database, label: &str) -> Org {
    let installation = InstallationRepository::new(db.pool())
        .create(&format!("Instalação {label}"), &format!("owner-{label}"))
        .await
        .expect("Failed to create installation");

    let company = CompanyRepository::new(db.pool())
        .create(&installation.id, &format!("Empresa {label}"))
        .await
        .expect("Failed to create company");

    let department = DepartmentRepository::new(db.pool())
        .create(
            &company.id,
            &format!("DEPT-{label}"),
            &format!("Departamento {label}"),
            None,
        )
        .await
        .expect("Failed to create department");

    let position = PositionRepository::new(db.pool())
        .create(&department.id, &format!("Cargo {label}"), 1, 100, None)
        .await
        .expect("Failed to create position");

    Org {
        installation_id: installation.id,
        company_id: company.id,
        department_id: department.id,
        position_id: position.id,
    }
}

async fn create_employee(db: &Database, position_id: &str, name: &str) -> Employee {
    EmployeeRepository::new(db.pool())
        .create(position_id, name, None, None)
        .await
        .expect("Failed to create employee")
}

fn draft<'a>(
    org: &'a Org,
    employee_id: &'a str,
    outcome: ReviewOutcome,
) -> NewPerformanceReview<'a> {
    NewPerformanceReview {
        installation_id: &org.installation_id,
        company_id: &org.company_id,
        employee_id,
        period_start: "2026-11-01",
        period_end: "2026-11-30",
        reviewer_type: ReviewerType::TinaCentral,
        reviewer_id: "tina-central",
        outcome,
        summary: "Avaliação contextualizada do período com base nos registros.",
    }
}

/// Registra um desfecho de execução sem assinatura para o funcionário
/// (fonte viva verificável) com a tarefa informada. As evidências dos
/// testes referenciam fatos reais, como exige a validação de fontes
/// vivas (issue #60).
async fn seed_execution_task(db: &Database, org: &Org, employee_id: &str, task_id: &str) {
    sqlx::query(
        "INSERT INTO organizational_audit_events \
         (id, installation_id, company_id, entity_type, entity_id, action, outcome, \
          occurred_at, metadata_json) \
         VALUES (?, ?, ?, 'agent_execution', ?, 'executar_tarefa', 'success', \
                 '2026-11-15 10:00:00', ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&org.installation_id)
    .bind(&org.company_id)
    .bind(employee_id)
    .bind(serde_json::json!({ "task_id": task_id, "signed_outcome": "executed" }).to_string())
    .execute(db.pool())
    .await
    .expect("seed execution task event");
}

fn day_offset(days: i64) -> String {
    (chrono::Utc::now().date_naive() + chrono::Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

/// Registra um evento organizacional de execução com empresa e dia
/// explícitos e devolve o id (janela de empresa da validação de
/// fontes vivas).
async fn seed_execution_event(
    db: &Database,
    installation_id: &str,
    company_id: &str,
    employee_id: &str,
    task_id: &str,
    occurred_at: &str,
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO organizational_audit_events \
         (id, installation_id, company_id, entity_type, entity_id, action, outcome, \
          occurred_at, metadata_json) \
         VALUES (?, ?, ?, 'agent_execution', ?, 'executar_tarefa', 'success', ?, ?)",
    )
    .bind(&id)
    .bind(installation_id)
    .bind(company_id)
    .bind(employee_id)
    .bind(occurred_at)
    .bind(serde_json::json!({ "task_id": task_id, "signed_outcome": "executed" }).to_string())
    .execute(db.pool())
    .await
    .expect("seed execution event");
    id
}

/// Registra uma delegação com o dia de criação explícito.
async fn seed_delegation_at(db: &Database, employee_id: &str, created_at: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description, status, created_at) \
         VALUES (?, ?, ?, 'Tarefa delegada do período', 'completed', ?)",
    )
    .bind(&id)
    .bind(employee_id)
    .bind(employee_id)
    .bind(created_at)
    .execute(db.pool())
    .await
    .expect("seed delegation at");
    id
}

/// Registra um evento assinado de execução na cadeia do funcionário
/// e devolve o id do evento.
async fn seed_signed_event(
    db: &Database,
    installation_id: &str,
    credential_id: &str,
    key: &SigningKey,
    anchors: &MemoryAnchorStore,
    task_id: &str,
    occurred_at: &str,
) -> String {
    record_event(
        db.pool(),
        installation_id,
        credential_id,
        key,
        AuditEventInput {
            task_id: task_id.to_string(),
            requester_id: "owner-janela".to_string(),
            delegator_id: None,
            reviewer_id: Some("owner-janela".to_string()),
            action: "gerar_relatorio".to_string(),
            resource_type: "report".to_string(),
            resource_id: "rel-janela".to_string(),
            outcome: "executed".to_string(),
            reason: None,
            model_id: "nvidia/test".to_string(),
            model_version: "1".to_string(),
            occurred_at: occurred_at.to_string(),
            payload_digest: [7u8; 32],
        },
        anchors,
    )
    .await
    .expect("record signed event")
    .id
}

/// Registra uma delegação real para o funcionário e devolve o id.
async fn seed_delegation(db: &Database, employee_id: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description, status) \
         VALUES (?, ?, ?, 'Tarefa delegada do período', 'completed')",
    )
    .bind(&id)
    .bind(employee_id)
    .bind(employee_id)
    .execute(db.pool())
    .await
    .expect("seed delegation");
    id
}

/// Cria, lastreia e conclui uma avaliação; devolve a avaliação concluída.
async fn completed_review(
    db: &Database,
    org: &Org,
    employee_id: &str,
    outcome: ReviewOutcome,
) -> PerformanceReview {
    let repo = PerformanceReviewRepository::new(db.pool());
    let review = repo
        .create_draft(draft(org, employee_id, outcome))
        .await
        .expect("Failed to create draft review");

    seed_execution_task(db, org, employee_id, "task-001").await;
    repo.add_evidence(
        &review.id,
        &org.installation_id,
        NewReviewEvidence {
            evidence_kind: EvidenceKind::Task,
            evidence_ref: "task-001",
            description: "Entrega registrada da tarefa do período.",
            occurred_at: Some("2026-11-15"),
        },
    )
    .await
    .expect("Failed to add evidence");

    repo.add_criterion(
        &review.id,
        &org.installation_id,
        NewReviewCriterion {
            criterion_key: "qualidade_entrega",
            verdict: CriterionVerdict::Met,
            justification: "Entrega conferida contra a evidência task-001.",
        },
    )
    .await
    .expect("Failed to add criterion");

    repo.complete(&review.id, &org.installation_id, "owner-reviewer")
        .await
        .expect("Failed to complete review")
}

#[tokio::test]
async fn test_review_completion_requires_evidence_and_criteria() {
    let (db, path) = setup_test_db("requires_evidence").await;
    let org = setup_organization(&db, "requires_evidence").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Avaliado").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Success))
        .await
        .expect("Failed to create draft review");

    // Sem evidência e sem critério: a conclusão é rejeitada.
    let rejected = repo
        .complete(&review.id, &org.installation_id, "owner-reviewer")
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("avaliação sem evidência"));

    // Com evidência, mas sem critério: continua rejeitada.
    let delegation_id = seed_delegation(&db, &employee.id).await;
    repo.add_evidence(
        &review.id,
        &org.installation_id,
        NewReviewEvidence {
            evidence_kind: EvidenceKind::Delegation,
            evidence_ref: &delegation_id,
            description: "Delegação concluída no período.",
            occurred_at: None,
        },
    )
    .await
    .expect("Failed to add evidence");
    let rejected = repo
        .complete(&review.id, &org.installation_id, "owner-reviewer")
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("sem critério estruturado"));

    // O banco também barra a conclusão sem lastro, mesmo via SQL direto.
    let review2 = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Failure))
        .await
        .expect("Failed to create second draft review");
    let direct = sqlx::query(
        "UPDATE performance_reviews SET status = 'completed', \
         owner_reviewer_id = 'owner', owner_reviewed_at = datetime('now'), \
         completed_at = datetime('now') WHERE id = ?",
    )
    .bind(&review2.id)
    .execute(db.pool())
    .await;
    assert!(direct
        .unwrap_err()
        .to_string()
        .contains("cannot be completed without evidence and criteria"));

    // Com evidência + critério + revisão do proprietário, conclui.
    repo.add_criterion(
        &review.id,
        &org.installation_id,
        NewReviewCriterion {
            criterion_key: "prazo",
            verdict: CriterionVerdict::PartiallyMet,
            justification: "Entrega parcial conferida na delegação delegation-001.",
        },
    )
    .await
    .expect("Failed to add criterion");
    let completed = repo
        .complete(&review.id, &org.installation_id, "owner-reviewer")
        .await
        .expect("Failed to complete review");
    assert_eq!(completed.status, ReviewStatus::Completed);
    assert_eq!(
        completed.owner_reviewer_id.as_deref(),
        Some("owner-reviewer")
    );
    assert!(completed.owner_reviewed_at.is_some());
    assert!(completed.completed_at.is_some());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_completed_review_is_immutable() {
    let (db, path) = setup_test_db("immutable").await;
    let org = setup_organization(&db, "immutable").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Imutável").await;
    let review = completed_review(&db, &org, &employee.id, ReviewOutcome::Rework).await;
    let repo = PerformanceReviewRepository::new(db.pool());

    // O repositório recusa alterar uma avaliação concluída.
    let rejected = repo
        .add_evidence(
            &review.id,
            &org.installation_id,
            NewReviewEvidence {
                evidence_kind: EvidenceKind::Other,
                evidence_ref: "late-evidence",
                description: "Evidência tardia não pode entrar.",
                occurred_at: None,
            },
        )
        .await;
    assert!(rejected.unwrap_err().to_string().contains("imutável"));

    // UPDATE silencioso via SQL direto é barrado.
    let update = sqlx::query("UPDATE performance_reviews SET outcome = 'success' WHERE id = ?")
        .bind(&review.id)
        .execute(db.pool())
        .await;
    assert!(update
        .unwrap_err()
        .to_string()
        .contains("completed performance review is immutable"));

    // DELETE é barrado.
    let delete = sqlx::query("DELETE FROM performance_reviews WHERE id = ?")
        .bind(&review.id)
        .execute(db.pool())
        .await;
    assert!(delete
        .unwrap_err()
        .to_string()
        .contains("cannot be deleted"));

    // INSERT OR REPLACE sobre a identidade é barrado.
    let replace = sqlx::query(
        "INSERT OR REPLACE INTO performance_reviews \
         (id, installation_id, company_id, employee_id, period_start, period_end, \
          reviewer_type, reviewer_id, outcome, summary) \
         VALUES (?, ?, ?, ?, '2026-11-01', '2026-11-30', 'owner', 'x', 'success', 'troca')",
    )
    .bind(&review.id)
    .bind(&org.installation_id)
    .bind(&org.company_id)
    .bind(&employee.id)
    .execute(db.pool())
    .await;
    assert!(replace
        .unwrap_err()
        .to_string()
        .contains("identity conflict"));

    // Evidências e critérios da avaliação concluída também são imutáveis.
    let evidence_update = sqlx::query(
        "UPDATE performance_review_evidence SET description = 'adulterado' WHERE review_id = ?",
    )
    .bind(&review.id)
    .execute(db.pool())
    .await;
    assert!(evidence_update
        .unwrap_err()
        .to_string()
        .contains("evidence of a completed performance review is immutable"));

    let criterion_delete =
        sqlx::query("DELETE FROM performance_review_criteria WHERE review_id = ?")
            .bind(&review.id)
            .execute(db.pool())
            .await;
    assert!(criterion_delete
        .unwrap_err()
        .to_string()
        .contains("criteria of a completed performance review are immutable"));

    // Depois de todas as tentativas, o registro original está intacto.
    let preserved = repo
        .get(&review.id, &org.installation_id)
        .await
        .expect("Failed to reload review")
        .expect("Review must exist");
    assert_eq!(preserved.outcome, ReviewOutcome::Rework);
    assert_eq!(preserved.status, ReviewStatus::Completed);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_supersession_preserves_history() {
    let (db, path) = setup_test_db("supersession").await;
    let org = setup_organization(&db, "supersession").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Corrigido").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let original = completed_review(&db, &org, &employee.id, ReviewOutcome::Failure).await;

    // Supersessão sem justificativa é rejeitada.
    let rejected = repo
        .supersede(
            &original.id,
            &org.installation_id,
            "  ",
            draft(&org, &employee.id, ReviewOutcome::LegitimateRefusal),
        )
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("supersessão exige justificativa"));

    // A correção: o que parecia falha era recusa legítima.
    let replacement = repo
        .supersede(
            &original.id,
            &org.installation_id,
            "Evidência nova mostra que o pedido estava fora do escopo aprovado.",
            draft(&org, &employee.id, ReviewOutcome::LegitimateRefusal),
        )
        .await
        .expect("Failed to create superseding draft");
    assert_eq!(replacement.version, 2);
    assert_eq!(
        replacement.supersedes_id.as_deref(),
        Some(original.id.as_str())
    );
    assert_eq!(replacement.status, ReviewStatus::Draft);

    // Enquanto a nova versão é rascunho, a original continua vigente.
    let current = repo
        .list_current(&employee.id, &org.installation_id)
        .await
        .expect("Failed to list current reviews");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, original.id);

    seed_execution_task(&db, &org, &employee.id, "task-recusa-001").await;
    repo.add_evidence(
        &replacement.id,
        &org.installation_id,
        NewReviewEvidence {
            evidence_kind: EvidenceKind::Task,
            evidence_ref: "task-recusa-001",
            description: "Registro da recusa e do escopo aprovado.",
            occurred_at: Some("2026-11-20"),
        },
    )
    .await
    .expect("Failed to add supersession evidence");
    repo.add_criterion(
        &replacement.id,
        &org.installation_id,
        NewReviewCriterion {
            criterion_key: "aderencia_escopo",
            verdict: CriterionVerdict::Met,
            justification: "Recusa aderente ao escopo, conforme event-refusal-001.",
        },
    )
    .await
    .expect("Failed to add supersession criterion");

    let completed = repo
        .complete_supersession(&replacement.id, &org.installation_id, "owner-reviewer")
        .await
        .expect("Failed to complete supersession");
    assert_eq!(completed.status, ReviewStatus::Completed);
    assert_eq!(completed.outcome, ReviewOutcome::LegitimateRefusal);

    // Histórico completo preserva as duas versões; vigente é só a nova.
    let history = repo
        .list_history(&employee.id, &org.installation_id)
        .await
        .expect("Failed to list history");
    assert_eq!(history.len(), 2);
    let superseded = history
        .iter()
        .find(|entry| entry.id == original.id)
        .expect("Original review must stay in history");
    assert_eq!(superseded.status, ReviewStatus::Superseded);
    assert_eq!(superseded.outcome, ReviewOutcome::Failure);

    let current = repo
        .list_current(&employee.id, &org.installation_id)
        .await
        .expect("Failed to list current reviews");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, replacement.id);

    // Métrica verificável: recusa legítima não conta como falha.
    let counts = repo
        .outcome_counts(&employee.id, &org.installation_id)
        .await
        .expect("Failed to count outcomes");
    assert_eq!(counts.failure, 0);
    assert_eq!(counts.legitimate_refusal, 1);

    // A trilha organizacional registrou criação, conclusão e supersessão.
    let audit_actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM organizational_audit_events \
         WHERE entity_type = 'performance_review' AND installation_id = ? ORDER BY occurred_at, action",
    )
    .bind(&org.installation_id)
    .fetch_all(db.pool())
    .await
    .expect("Failed to read audit trail");
    assert!(audit_actions.iter().any(|action| action == "created"));
    assert!(audit_actions.iter().any(|action| action == "completed"));
    assert!(audit_actions.iter().any(|action| action == "superseded"));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_review_scope_isolation() {
    let (db, path) = setup_test_db("isolation").await;
    let org_a = setup_organization(&db, "isolation_a").await;
    let org_b = setup_organization(&db, "isolation_b").await;
    let employee_a = create_employee(&db, &org_a.position_id, "Funcionário A").await;
    let employee_b = create_employee(&db, &org_b.position_id, "Funcionário B").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let review_a = completed_review(&db, &org_a, &employee_a.id, ReviewOutcome::Success).await;

    // Outra instalação não enxerga a avaliação.
    assert!(repo
        .get(&review_a.id, &org_b.installation_id)
        .await
        .expect("Foreign get must not fail")
        .is_none());
    assert!(repo
        .list_history(&employee_a.id, &org_b.installation_id)
        .await
        .expect("Foreign history must not fail")
        .is_empty());

    // Funcionário de outra empresa/instalação não recebe avaliação cruzada:
    // o trigger de escopo barra o INSERT mesmo com IDs válidos isolados.
    let crossed = repo
        .create_draft(NewPerformanceReview {
            installation_id: &org_b.installation_id,
            company_id: &org_b.company_id,
            employee_id: &employee_a.id,
            period_start: "2026-11-01",
            period_end: "2026-11-30",
            reviewer_type: ReviewerType::Owner,
            reviewer_id: "owner-b",
            outcome: ReviewOutcome::Success,
            summary: "Avaliação cruzada indevida.",
        })
        .await;
    assert!(crossed
        .unwrap_err()
        .to_string()
        .contains("outside company/installation scope"));

    // Históricos são por funcionário: B não herda o histórico de A.
    completed_review(&db, &org_b, &employee_b.id, ReviewOutcome::Failure).await;
    let history_b = repo
        .list_history(&employee_b.id, &org_b.installation_id)
        .await
        .expect("Failed to list B history");
    assert_eq!(history_b.len(), 1);
    assert_eq!(history_b[0].outcome, ReviewOutcome::Failure);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_history_survives_department_transfer() {
    let (db, path) = setup_test_db("transfer").await;
    let org = setup_organization(&db, "transfer").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Transferido").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let review = completed_review(&db, &org, &employee.id, ReviewOutcome::Success).await;

    // Transferência para outro departamento mantém a matrícula (024) e o
    // histórico de avaliações continua completo sob o mesmo funcionário.
    let other_department = DepartmentRepository::new(db.pool())
        .create(
            &org.company_id,
            "DEPT-destino",
            "Departamento Destino",
            None,
        )
        .await
        .expect("Failed to create destination department");
    let other_position = PositionRepository::new(db.pool())
        .create(&other_department.id, "Cargo Destino", 1, 100, None)
        .await
        .expect("Failed to create destination position");

    AssignmentService::new(db.pool())
        .change_position(
            &employee.id,
            &org.company_id,
            &other_position.id,
            Some("transferência entre departamentos"),
            None,
        )
        .await
        .expect("Failed to transfer employee");

    let stored = EmployeeRepository::new(db.pool())
        .find_by_id(&employee.id)
        .await
        .expect("Failed to reload employee");
    assert_eq!(stored.id, employee.id);
    assert_eq!(stored.position_id, other_position.id);

    let history = repo
        .list_history(&employee.id, &org.installation_id)
        .await
        .expect("Failed to list history after transfer");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, review.id);

    // Nova avaliação após a transferência entra no mesmo histórico.
    completed_review(&db, &org, &employee.id, ReviewOutcome::Mixed).await;
    let history = repo
        .list_history(&employee.id, &org.installation_id)
        .await
        .expect("Failed to list history after new review");
    assert_eq!(history.len(), 2);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_migration_030_upgrade_from_published_baseline() {
    // Banco descartável simulando uma instalação existente: primeiro só as
    // migrations publicadas 001-012 + 024, com um funcionário já cadastrado;
    // depois o upgrade aplica a 030.
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-performance-test-upgrade-{}.db", timestamp));
    let path_str = path.to_string_lossy().to_string();

    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("Failed to open test database");

    let migrator = sqlx::migrate!("./migration");
    let baseline = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            migrator
                .iter()
                .filter(|migration| migration.version <= 12 || migration.version == 24)
                .cloned()
                .collect(),
        ),
        ignore_missing: false,
        locking: true,
        no_tx: false,
    };
    baseline
        .run(&pool)
        .await
        .expect("Failed to apply migrations 001-012 + 024");

    for statement in [
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES ('inst-perf', 'Perf', '/tmp/perf', '0.1.0', 'owner-perf')",
        "INSERT INTO companies (id, installation_id, name) \
         VALUES ('comp-perf', 'inst-perf', 'Empresa Perf')",
        "INSERT INTO departments (id, company_id, name, code) \
         VALUES ('dept-perf', 'comp-perf', 'Dept Perf', 'DEPT-PERF')",
        "INSERT INTO positions (id, department_id, name) \
         VALUES ('pos-perf', 'dept-perf', 'Cargo Perf')",
        "INSERT INTO employees (id, position_id, name, model_config) \
         VALUES ('matricula-perf', 'pos-perf', 'Legado Perf', 'nvidia/nemotron-3.5-bolt-e4b')",
    ] {
        sqlx::query(statement)
            .execute(&pool)
            .await
            .expect("Failed to seed pre-030 database");
    }

    // Antes do upgrade, as tabelas de avaliação não existem.
    let tables_before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name LIKE 'performance_%'",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to count performance tables before upgrade");
    assert_eq!(tables_before, 0);

    // Upgrade: aplica a 030 sobre o banco existente.
    migrator
        .run(&pool)
        .await
        .expect("Failed to apply migration 030");

    let applied: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .expect("Failed to read migration journal");
    // Jornal robusto a migrations de outras frentes (022, 023...): a base
    // 1..=12 permanece e a 030 entrou no upgrade.
    assert_eq!(&applied[..12], (1..=12).collect::<Vec<i64>>().as_slice());
    assert!(applied.contains(&30));

    let tables_after: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name LIKE 'performance_%'",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to count performance tables after upgrade");
    assert_eq!(tables_after, 3);

    // O funcionário legado pode ser avaliado após o upgrade.
    sqlx::query(
        "INSERT INTO performance_reviews \
         (id, installation_id, company_id, employee_id, period_start, period_end, \
          reviewer_type, reviewer_id, outcome, summary) \
         VALUES ('review-perf', 'inst-perf', 'comp-perf', 'matricula-perf', \
                 '2026-11-01', '2026-11-30', 'owner', 'owner-perf', 'success', 'Avaliação pós-upgrade')",
    )
    .execute(&pool)
    .await
    .expect("Failed to insert review after upgrade");

    // Reaplicar o SQL da 030 manualmente é idempotente (IF NOT EXISTS).
    sqlx::raw_sql(include_str!(
        "../../migration/030_employee_performance_reviews.sql"
    ))
    .execute(&pool)
    .await
    .expect("Failed to reapply migration 030");

    let tables_reapplied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name LIKE 'performance_%'",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to count performance tables after reapplying 030");
    assert_eq!(tables_reapplied, 3);

    pool.close().await;
    cleanup_test_db(&path_str);
}

/// Lastreia um rascunho com uma evidência e um critério (sem concluir).
async fn back_draft(db: &Database, org: &Org, review_id: &str) {
    let repo = PerformanceReviewRepository::new(db.pool());
    let employee_id: String =
        sqlx::query_scalar("SELECT employee_id FROM performance_reviews WHERE id = ?")
            .bind(review_id)
            .fetch_one(db.pool())
            .await
            .expect("review employee");
    seed_execution_task(db, org, &employee_id, &format!("task-{review_id}")).await;
    repo.add_evidence(
        review_id,
        &org.installation_id,
        NewReviewEvidence {
            evidence_kind: EvidenceKind::Task,
            evidence_ref: &format!("task-{review_id}"),
            description: "Evidência registrada do período avaliado.",
            occurred_at: Some("2026-11-15"),
        },
    )
    .await
    .expect("Failed to add evidence");
    repo.add_criterion(
        review_id,
        &org.installation_id,
        NewReviewCriterion {
            criterion_key: "qualidade_entrega",
            verdict: CriterionVerdict::Met,
            justification: "Entrega conferida contra a evidência registrada.",
        },
    )
    .await
    .expect("Failed to add criterion");
}

/// INSERT cru de avaliação com estado/versão/cadeia arbitrários (sonda SQL).
#[allow(clippy::too_many_arguments)]
async fn raw_insert_review(
    db: &Database,
    org: &Org,
    id: &str,
    employee_id: &str,
    status: &str,
    version: i64,
    supersedes_id: Option<&str>,
    supersession_reason: Option<&str>,
    owner_reviewer_id: Option<&str>,
) -> Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error> {
    let completed_at = if status == "draft" {
        None
    } else {
        Some("2026-12-01")
    };
    let owner_reviewed_at = owner_reviewer_id.map(|_| "2026-12-01");
    sqlx::query(
        "INSERT INTO performance_reviews \
         (id, installation_id, company_id, employee_id, period_start, period_end, \
          reviewer_type, reviewer_id, outcome, summary, status, version, \
          supersedes_id, supersession_reason, owner_reviewer_id, owner_reviewed_at, \
          completed_at) \
         VALUES (?, ?, ?, ?, '2026-11-01', '2026-11-30', 'owner', 'owner-raw', \
                 'failure', 'Avaliação inserida por SQL direto.', ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(&org.installation_id)
    .bind(&org.company_id)
    .bind(employee_id)
    .bind(status)
    .bind(version)
    .bind(supersedes_id)
    .bind(supersession_reason)
    .bind(owner_reviewer_id)
    .bind(owner_reviewed_at)
    .bind(completed_at)
    .execute(db.pool())
    .await
}

#[tokio::test]
async fn test_direct_insert_as_completed_or_superseded_is_rejected() {
    let (db, path) = setup_test_db("insert_completed").await;
    let org = setup_organization(&db, "insert_completed").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Sonda").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    // INSERT direto como concluída, sem evidência nem critério: barrado.
    // Evidência não pode existir antes da avaliação, então nenhuma
    // avaliação nasce concluída.
    let inserted = raw_insert_review(
        &db,
        &org,
        "raw-completed",
        &employee.id,
        "completed",
        1,
        None,
        None,
        Some("owner-raw"),
    )
    .await;
    assert!(inserted
        .unwrap_err()
        .to_string()
        .contains("must be created as draft"));

    // INSERT direto como supersedida, sem revisão do proprietário: barrado.
    let inserted = raw_insert_review(
        &db,
        &org,
        "raw-superseded",
        &employee.id,
        "superseded",
        1,
        None,
        None,
        None,
    )
    .await;
    assert!(inserted
        .unwrap_err()
        .to_string()
        .contains("must be created as draft"));

    // Nada entrou: sem registro, sem métrica.
    assert!(repo
        .get("raw-completed", &org.installation_id)
        .await
        .expect("Failed to query rejected review")
        .is_none());
    let counts = repo
        .outcome_counts(&employee.id, &org.installation_id)
        .await
        .expect("Failed to count outcomes");
    assert_eq!(counts.failure, 0);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_draft_scope_is_immutable_and_completion_revalidates_scope() {
    let (db, path) = setup_test_db("scope_immutable").await;
    let org = setup_organization(&db, "scope_immutable").await;
    let other = setup_organization(&db, "scope_other").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Escopo").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Success))
        .await
        .expect("Failed to create draft review");

    // UPDATE de rascunho não troca empresa, instalação nem funcionário.
    for (column, value) in [
        ("company_id", other.company_id.as_str()),
        ("installation_id", other.installation_id.as_str()),
        ("employee_id", "outro-funcionario"),
    ] {
        let update = sqlx::query(&format!(
            "UPDATE performance_reviews SET {column} = ? WHERE id = ?"
        ))
        .bind(value)
        .bind(&review.id)
        .execute(db.pool())
        .await;
        assert!(
            update
                .unwrap_err()
                .to_string()
                .contains("scope is immutable after creation"),
            "UPDATE de {column} deveria ser barrado"
        );
    }

    // A conclusão revalida o escopo: com o funcionário movido para outra
    // empresa (via SQL direto), concluir é barrado mesmo com lastro.
    back_draft(&db, &org, &review.id).await;
    sqlx::query("UPDATE employees SET position_id = ? WHERE id = ?")
        .bind(&other.position_id)
        .bind(&employee.id)
        .execute(db.pool())
        .await
        .expect("Failed to move employee");
    let rejected = repo
        .complete(&review.id, &org.installation_id, "owner-reviewer")
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("outside company/installation scope"));

    // De volta ao escopo, conclui — e o evento de auditoria sai na empresa
    // correta da avaliação.
    sqlx::query("UPDATE employees SET position_id = ? WHERE id = ?")
        .bind(&org.position_id)
        .bind(&employee.id)
        .execute(db.pool())
        .await
        .expect("Failed to move employee back");
    let completed = repo
        .complete(&review.id, &org.installation_id, "owner-reviewer")
        .await
        .expect("Failed to complete review back in scope");
    assert_eq!(completed.company_id, org.company_id);

    let event_company: String = sqlx::query_scalar(
        "SELECT company_id FROM organizational_audit_events \
         WHERE entity_type = 'performance_review' AND entity_id = ? AND action = 'completed'",
    )
    .bind(&review.id)
    .fetch_one(db.pool())
    .await
    .expect("Failed to read completion audit event");
    assert_eq!(event_company, org.company_id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_criteria_and_evidence_cannot_move_into_completed_review() {
    let (db, path) = setup_test_db("move_into_completed").await;
    let org = setup_organization(&db, "move_into_completed").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Lastro").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let completed = completed_review(&db, &org, &employee.id, ReviewOutcome::Success).await;

    // Rascunho com critério e evidência próprios.
    let draft_review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Failure))
        .await
        .expect("Failed to create draft review");
    back_draft(&db, &org, &draft_review.id).await;
    let draft_criterion_id: String =
        sqlx::query_scalar("SELECT id FROM performance_review_criteria WHERE review_id = ?")
            .bind(&draft_review.id)
            .fetch_one(db.pool())
            .await
            .expect("Failed to read draft criterion");
    let draft_evidence_id: String =
        sqlx::query_scalar("SELECT id FROM performance_review_evidence WHERE review_id = ?")
            .bind(&draft_review.id)
            .fetch_one(db.pool())
            .await
            .expect("Failed to read draft evidence");

    // Mover critério/evidência do rascunho para a avaliação concluída,
    // trocando `review_id`, é barrado (o trigger olha OLD e NEW).
    let moved = sqlx::query("UPDATE performance_review_criteria SET review_id = ? WHERE id = ?")
        .bind(&completed.id)
        .bind(&draft_criterion_id)
        .execute(db.pool())
        .await;
    assert!(moved
        .unwrap_err()
        .to_string()
        .contains("criteria of a completed performance review are immutable"));

    let moved = sqlx::query("UPDATE performance_review_evidence SET review_id = ? WHERE id = ?")
        .bind(&completed.id)
        .bind(&draft_evidence_id)
        .execute(db.pool())
        .await;
    assert!(moved
        .unwrap_err()
        .to_string()
        .contains("evidence of a completed performance review is immutable"));

    // Nem entre rascunhos: `review_id` não muda depois da criação.
    let other_draft = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Mixed))
        .await
        .expect("Failed to create second draft review");
    let moved = sqlx::query("UPDATE performance_review_criteria SET review_id = ? WHERE id = ?")
        .bind(&other_draft.id)
        .bind(&draft_criterion_id)
        .execute(db.pool())
        .await;
    assert!(moved.is_err());

    // REPLACE sobre a identidade de critério/evidência da concluída também
    // é barrado.
    let completed_criterion_id: String =
        sqlx::query_scalar("SELECT id FROM performance_review_criteria WHERE review_id = ?")
            .bind(&completed.id)
            .fetch_one(db.pool())
            .await
            .expect("Failed to read completed criterion");
    let replaced = sqlx::query(
        "INSERT OR REPLACE INTO performance_review_criteria \
         (id, review_id, criterion_key, verdict, justification) \
         VALUES (?, ?, 'qualidade_entrega', 'not_met', 'adulterado')",
    )
    .bind(&completed_criterion_id)
    .bind(&completed.id)
    .execute(db.pool())
    .await;
    assert!(replaced
        .unwrap_err()
        .to_string()
        .contains("criterion identity conflict"));

    let completed_evidence_id: String =
        sqlx::query_scalar("SELECT id FROM performance_review_evidence WHERE review_id = ?")
            .bind(&completed.id)
            .fetch_one(db.pool())
            .await
            .expect("Failed to read completed evidence");
    let replaced = sqlx::query(
        "INSERT OR REPLACE INTO performance_review_evidence \
         (id, review_id, evidence_kind, evidence_ref, description) \
         VALUES (?, ?, 'task', 'task-adulterada', 'adulterado')",
    )
    .bind(&completed_evidence_id)
    .bind(&completed.id)
    .execute(db.pool())
    .await;
    assert!(replaced
        .unwrap_err()
        .to_string()
        .contains("evidence identity conflict"));

    // O lastro da avaliação concluída continua exatamente o original.
    let criteria = repo
        .list_criteria(&completed.id, &org.installation_id)
        .await
        .expect("Failed to list criteria");
    assert_eq!(criteria.len(), 1);
    assert_eq!(criteria[0].verdict, CriterionVerdict::Met);
    let evidence = repo
        .list_evidence(&completed.id, &org.installation_id)
        .await
        .expect("Failed to list evidence");
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].evidence_ref, "task-001");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_double_supersession_is_rejected() {
    let (db, path) = setup_test_db("double_supersession").await;
    let org = setup_organization(&db, "double_supersession").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Cadeia").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let original = completed_review(&db, &org, &employee.id, ReviewOutcome::Failure).await;

    // Dois rascunhos supersedem a mesma avaliação concluída.
    let first = repo
        .supersede(
            &original.id,
            &org.installation_id,
            "Primeira correção com evidência nova.",
            draft(&org, &employee.id, ReviewOutcome::Success),
        )
        .await
        .expect("Failed to create first superseding draft");
    let second = repo
        .supersede(
            &original.id,
            &org.installation_id,
            "Segunda correção concorrente.",
            draft(&org, &employee.id, ReviewOutcome::Mixed),
        )
        .await
        .expect("Failed to create second superseding draft");
    back_draft(&db, &org, &first.id).await;
    back_draft(&db, &org, &second.id).await;

    // A conclusão comum não conclui rascunho de supersessão (contornaria a
    // supersessão e deixaria dois vigentes).
    let bypass = repo
        .complete(&first.id, &org.installation_id, "owner-reviewer")
        .await;
    assert!(bypass
        .unwrap_err()
        .to_string()
        .contains("conclui pela supersessão"));

    // O primeiro sucessor conclui e supersede a original.
    repo.complete_supersession(&first.id, &org.installation_id, "owner-reviewer")
        .await
        .expect("Failed to complete first supersession");
    let current = repo
        .list_current(&employee.id, &org.installation_id)
        .await
        .expect("Failed to list current reviews");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, first.id);

    // O segundo sucessor não conclui: a anterior não está mais vigente.
    let rejected = repo
        .complete_supersession(&second.id, &org.installation_id, "owner-reviewer")
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("não está mais vigente"));

    // Nem via SQL direto: o banco exige a anterior vigente e sucessor
    // concluído único.
    let direct = sqlx::query(
        "UPDATE performance_reviews SET status = 'completed', \
         owner_reviewer_id = 'owner', owner_reviewed_at = datetime('now'), \
         completed_at = datetime('now') WHERE id = ?",
    )
    .bind(&second.id)
    .execute(db.pool())
    .await;
    assert!(direct
        .unwrap_err()
        .to_string()
        .contains("predecessor is not the current completed review"));

    // Vigente único e métrica contada uma vez.
    let current = repo
        .list_current(&employee.id, &org.installation_id)
        .await
        .expect("Failed to list current reviews");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, first.id);
    let counts = repo
        .outcome_counts(&employee.id, &org.installation_id)
        .await
        .expect("Failed to count outcomes");
    assert_eq!(counts.success, 1);
    assert_eq!(counts.failure, 0);
    assert_eq!(counts.mixed, 0);

    // Via SQL direto, concluir o sucessor também supersede a anterior na
    // mesma operação (vigente único por cadeia em qualquer caminho).
    let original2 = completed_review(&db, &org, &employee.id, ReviewOutcome::Rework).await;
    let successor = repo
        .supersede(
            &original2.id,
            &org.installation_id,
            "Correção registrada por SQL direto.",
            draft(&org, &employee.id, ReviewOutcome::Success),
        )
        .await
        .expect("Failed to create successor draft");
    back_draft(&db, &org, &successor.id).await;
    sqlx::query(
        "UPDATE performance_reviews SET status = 'completed', \
         owner_reviewer_id = 'owner', owner_reviewed_at = datetime('now'), \
         completed_at = datetime('now') WHERE id = ?",
    )
    .bind(&successor.id)
    .execute(db.pool())
    .await
    .expect("Failed to complete successor via SQL");
    let superseded = repo
        .get(&original2.id, &org.installation_id)
        .await
        .expect("Failed to reload predecessor")
        .expect("Predecessor must exist");
    assert_eq!(superseded.status, ReviewStatus::Superseded);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_empty_owner_reviewer_is_rejected() {
    let (db, path) = setup_test_db("empty_owner").await;
    let org = setup_organization(&db, "empty_owner").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Revisão").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Success))
        .await
        .expect("Failed to create draft review");
    back_draft(&db, &org, &review.id).await;

    // Proprietário vazio ou só espaços não conclui, no repositório...
    for owner in ["", "   "] {
        let rejected = repo.complete(&review.id, &org.installation_id, owner).await;
        assert!(rejected
            .unwrap_err()
            .to_string()
            .contains("proprietário identificado"));
    }

    // ...nem via SQL direto (CHECK exige identidade não vazia).
    let direct = sqlx::query(
        "UPDATE performance_reviews SET status = 'completed', \
         owner_reviewer_id = '', owner_reviewed_at = datetime('now'), \
         completed_at = datetime('now') WHERE id = ?",
    )
    .bind(&review.id)
    .execute(db.pool())
    .await;
    assert!(direct.unwrap_err().to_string().contains("CHECK constraint"));

    // Whitespace não-espaço (tab, NBSP) também não conclui via SQL: os
    // CHECKs cortam o conjunto Unicode de whitespace, não só 0x20 (F5b).
    for owner in ["\t", "\u{00a0}", " owner "] {
        let direct = sqlx::query(
            "UPDATE performance_reviews SET status = 'completed', \
             owner_reviewer_id = ?, owner_reviewed_at = datetime('now'), \
             completed_at = datetime('now') WHERE id = ?",
        )
        .bind(owner)
        .bind(&review.id)
        .execute(db.pool())
        .await;
        assert!(
            direct.is_err(),
            "owner_reviewer_id whitespace deve abortar: {owner:?}"
        );
    }

    // Avaliador vazio também não entra, no repositório nem no banco.
    let rejected = repo
        .create_draft(NewPerformanceReview {
            reviewer_id: "  ",
            ..draft(&org, &employee.id, ReviewOutcome::Success)
        })
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("avaliador identificado"));

    // Com proprietário identificado, conclui normalmente.
    let completed = repo
        .complete(&review.id, &org.installation_id, "owner-reviewer")
        .await
        .expect("Failed to complete review");
    assert_eq!(completed.status, ReviewStatus::Completed);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_superseded_without_successor_is_rejected() {
    let (db, path) = setup_test_db("superseded_no_successor").await;
    let org = setup_organization(&db, "superseded_no_successor").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Vigente").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let review = completed_review(&db, &org, &employee.id, ReviewOutcome::Success).await;

    // Marcar a concluída como supersedida sem sucessor concluído é barrado:
    // ela não some das vigentes sem correção registrada.
    let direct = sqlx::query("UPDATE performance_reviews SET status = 'superseded' WHERE id = ?")
        .bind(&review.id)
        .execute(db.pool())
        .await;
    assert!(direct
        .unwrap_err()
        .to_string()
        .contains("without a completed successor"));

    // Rascunho também não vira supersedida direto.
    let draft_review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Failure))
        .await
        .expect("Failed to create draft review");
    let direct = sqlx::query(
        "UPDATE performance_reviews SET status = 'superseded', \
         owner_reviewer_id = 'owner', owner_reviewed_at = datetime('now'), \
         completed_at = datetime('now') WHERE id = ?",
    )
    .bind(&draft_review.id)
    .execute(db.pool())
    .await;
    assert!(direct
        .unwrap_err()
        .to_string()
        .contains("cannot become superseded"));

    // A avaliação original continua vigente e contada.
    let current = repo
        .list_current(&employee.id, &org.installation_id)
        .await
        .expect("Failed to list current reviews");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, review.id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_version_follows_supersession_chain() {
    let (db, path) = setup_test_db("version_chain").await;
    let org = setup_organization(&db, "version_chain").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Versão").await;

    // Versão arbitrária sem cadeia é barrada.
    let inserted = raw_insert_review(
        &db,
        &org,
        "raw-version-99",
        &employee.id,
        "draft",
        99,
        None,
        None,
        None,
    )
    .await;
    assert!(inserted
        .unwrap_err()
        .to_string()
        .contains("version must follow the supersession chain"));

    // Na supersessão, a versão é a da anterior + 1.
    let original = completed_review(&db, &org, &employee.id, ReviewOutcome::Failure).await;
    let inserted = raw_insert_review(
        &db,
        &org,
        "raw-version-skip",
        &employee.id,
        "draft",
        99,
        Some(&original.id),
        Some("correção"),
        None,
    )
    .await;
    assert!(inserted
        .unwrap_err()
        .to_string()
        .contains("version must follow the supersession chain"));

    raw_insert_review(
        &db,
        &org,
        "raw-version-ok",
        &employee.id,
        "draft",
        2,
        Some(&original.id),
        Some("correção"),
        None,
    )
    .await
    .expect("Failed to insert supersession draft with derived version");

    // E a versão não muda depois da criação.
    let update = sqlx::query("UPDATE performance_reviews SET version = 7 WHERE id = ?")
        .bind("raw-version-ok")
        .execute(db.pool())
        .await;
    assert!(update
        .unwrap_err()
        .to_string()
        .contains("scope is immutable after creation"));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_repository_trims_padding_before_storing() {
    let (db, path) = setup_test_db("trim_padding").await;
    let org = setup_organization(&db, "trim_padding").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Padding").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    // Síntese, avaliador e período com padding são gravados aparados
    // (antes, o CHECK abortava com o erro cru do banco).
    let review = repo
        .create_draft(NewPerformanceReview {
            installation_id: &org.installation_id,
            company_id: &org.company_id,
            employee_id: &employee.id,
            period_start: " 2026-11-01 ",
            period_end: "\t2026-11-30\n",
            reviewer_type: ReviewerType::Owner,
            reviewer_id: " owner-padding ",
            outcome: ReviewOutcome::Success,
            summary: "  Avaliação com espaços nas bordas.  ",
        })
        .await
        .expect("Failed to create padded draft");
    assert_eq!(review.summary, "Avaliação com espaços nas bordas.");
    assert_eq!(review.reviewer_id, "owner-padding");
    assert_eq!(review.period_start, "2026-11-01");
    assert_eq!(review.period_end, "2026-11-30");

    seed_execution_task(&db, &org, &employee.id, "task-padding").await;
    let evidence = repo
        .add_evidence(
            &review.id,
            &org.installation_id,
            NewReviewEvidence {
                evidence_kind: EvidenceKind::Task,
                evidence_ref: " task-padding ",
                description: " Descrição com padding. ",
                occurred_at: Some(" 2026-11-15 "),
            },
        )
        .await
        .expect("Failed to add padded evidence");
    assert_eq!(evidence.evidence_ref, "task-padding");
    assert_eq!(evidence.description, "Descrição com padding.");
    assert_eq!(evidence.occurred_at.as_deref(), Some("2026-11-15"));

    let criterion = repo
        .add_criterion(
            &review.id,
            &org.installation_id,
            NewReviewCriterion {
                criterion_key: " qualidade_entrega ",
                verdict: CriterionVerdict::Met,
                justification: " Justificativa com padding. ",
            },
        )
        .await
        .expect("Failed to add padded criterion");
    assert_eq!(criterion.criterion_key, "qualidade_entrega");
    assert_eq!(criterion.justification, "Justificativa com padding.");

    // Proprietário revisor com padding conclui gravando o valor aparado.
    let completed = repo
        .complete(&review.id, &org.installation_id, " owner-padding ")
        .await
        .expect("Failed to complete with padded owner");
    assert_eq!(
        completed.owner_reviewer_id.as_deref(),
        Some("owner-padding")
    );

    // Motivo de supersessão com padding também é gravado aparado.
    let replacement = repo
        .supersede(
            &review.id,
            &org.installation_id,
            "  motivo com padding  ",
            draft(&org, &employee.id, ReviewOutcome::Mixed),
        )
        .await
        .expect("Failed to supersede with padded reason");
    assert_eq!(
        replacement.supersession_reason.as_deref(),
        Some("motivo com padding")
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_repository_rejects_invisible_only_text() {
    let (db, path) = setup_test_db("invisible_text").await;
    let org = setup_organization(&db, "invisible_text").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Invisível").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    // Síntese só com caracteres invisíveis não nasce.
    for invisible in ["\u{200B}\u{200B}", "\u{FEFF}", "\u{061C}", "\u{2800}"] {
        let rejected = repo
            .create_draft(NewPerformanceReview {
                summary: invisible,
                ..draft(&org, &employee.id, ReviewOutcome::Success)
            })
            .await;
        assert!(
            rejected
                .unwrap_err()
                .to_string()
                .contains("síntese contextualizada"),
            "síntese só invisível deve ser rejeitada: {invisible:?}"
        );
    }

    let review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Success))
        .await
        .expect("Failed to create draft review");

    // Evidência com referência ou descrição só invisível é rejeitada.
    for (evidence_ref, description) in [
        ("\u{200B}", "Descrição válida."),
        ("task-001", "\u{FEFF}\u{200D}"),
    ] {
        let rejected = repo
            .add_evidence(
                &review.id,
                &org.installation_id,
                NewReviewEvidence {
                    evidence_kind: EvidenceKind::Task,
                    evidence_ref,
                    description,
                    occurred_at: None,
                },
            )
            .await;
        assert!(rejected
            .unwrap_err()
            .to_string()
            .contains("evidência exige referência e descrição"));
    }

    // Critério com justificativa só invisível é rejeitado; chave com
    // whitespace interno ou invisível também.
    let rejected = repo
        .add_criterion(
            &review.id,
            &org.installation_id,
            NewReviewCriterion {
                criterion_key: "prazo",
                verdict: CriterionVerdict::Met,
                justification: "\u{061C}\u{FE0F}",
            },
        )
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("critério exige chave e justificativa"));
    for key in [
        "qualidade entrega",
        "qualidade\u{200B}entrega",
        "qualidade\tentrega",
    ] {
        let rejected = repo
            .add_criterion(
                &review.id,
                &org.installation_id,
                NewReviewCriterion {
                    criterion_key: key,
                    verdict: CriterionVerdict::Met,
                    justification: "Justificativa válida.",
                },
            )
            .await;
        assert!(
            rejected
                .unwrap_err()
                .to_string()
                .contains("chave do critério"),
            "chave instável deve ser rejeitada: {key:?}"
        );
    }

    // Data do fato só invisível vira None; data inválida é rejeitada.
    seed_execution_task(&db, &org, &employee.id, "task-data-invisivel").await;
    let evidence = repo
        .add_evidence(
            &review.id,
            &org.installation_id,
            NewReviewEvidence {
                evidence_kind: EvidenceKind::Task,
                evidence_ref: "task-data-invisivel",
                description: "Evento registrado no período.",
                occurred_at: Some("\u{FEFF}"),
            },
        )
        .await
        .expect("Failed to add evidence with invisible date");
    assert_eq!(evidence.occurred_at, None);
    let rejected = repo
        .add_evidence(
            &review.id,
            &org.installation_id,
            NewReviewEvidence {
                evidence_kind: EvidenceKind::Event,
                evidence_ref: "event-002",
                description: "Evento com data inválida.",
                occurred_at: Some("ontem"),
            },
        )
        .await;
    assert!(rejected.unwrap_err().to_string().contains("AAAA-MM-DD"));

    // Motivo de supersessão só invisível é rejeitado.
    let completed = completed_review(&db, &org, &employee.id, ReviewOutcome::Failure).await;
    let rejected = repo
        .supersede(
            &completed.id,
            &org.installation_id,
            "\u{200B}\u{FEFF}",
            draft(&org, &employee.id, ReviewOutcome::Success),
        )
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("supersessão exige justificativa"));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_repository_rejects_period_outside_iso_date_format() {
    let (db, path) = setup_test_db("period_format").await;
    let org = setup_organization(&db, "period_format").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Período").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    for invalid in [
        "ontem",
        "2026-13-40",
        "2026-02-30",
        "2026-11-01T08:00:00",
        "01/11/2026",
    ] {
        let rejected = repo
            .create_draft(NewPerformanceReview {
                period_start: invalid,
                ..draft(&org, &employee.id, ReviewOutcome::Success)
            })
            .await;
        assert!(
            rejected.unwrap_err().to_string().contains("AAAA-MM-DD"),
            "período fora do formato deve ser rejeitado: {invalid:?}"
        );
        let rejected = repo
            .create_draft(NewPerformanceReview {
                period_end: invalid,
                ..draft(&org, &employee.id, ReviewOutcome::Success)
            })
            .await;
        assert!(rejected.is_err(), "fim fora do formato: {invalid:?}");
    }

    // Período invertido continua rejeitado; data real de bissexto entra.
    let rejected = repo
        .create_draft(NewPerformanceReview {
            period_start: "2026-11-30",
            period_end: "2026-11-01",
            ..draft(&org, &employee.id, ReviewOutcome::Success)
        })
        .await;
    assert!(rejected
        .unwrap_err()
        .to_string()
        .contains("termina antes de começar"));
    repo.create_draft(NewPerformanceReview {
        period_start: "2024-02-29",
        period_end: "2024-02-29",
        ..draft(&org, &employee.id, ReviewOutcome::Success)
    })
    .await
    .expect("Failed to create leap-day draft");

    cleanup_test_db(&path);
}

/// Fontes vivas (issue #60, follow-up 2): evidências dos tipos
/// verificáveis só entram referenciando fatos reais do funcionário
/// no escopo; fonte inexistente ou de outro funcionário/empresa é
/// rejeitada com a mesma mensagem genérica.
#[tokio::test]
async fn test_live_evidence_sources_are_validated() {
    let (db, path) = setup_test_db("live_sources").await;
    let org = setup_organization(&db, "live_sources").await;
    let employee = create_employee(&db, &org.position_id, "Funcionária Fontes").await;
    let other = create_employee(&db, &org.position_id, "Outro Funcionário").await;
    let repo = PerformanceReviewRepository::new(db.pool());
    let review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Success))
        .await
        .expect("create draft");

    let generic = "evidência não localizada nas fontes verificáveis";
    let add = |kind: EvidenceKind, reference: &str| {
        let repo = PerformanceReviewRepository::new(db.pool());
        let review_id = review.id.clone();
        let installation_id = org.installation_id.clone();
        let reference = reference.to_string();
        async move {
            repo.add_evidence(
                &review_id,
                &installation_id,
                NewReviewEvidence {
                    evidence_kind: kind,
                    evidence_ref: &reference,
                    description: "Evidência do teste de fontes vivas.",
                    occurred_at: Some("2026-11-15"),
                },
            )
            .await
        }
    };

    // Prontuário: registro real do funcionário entra; o do outro
    // funcionário e um id inexistente são rejeitados igual.
    let records = crate::infra::ProfessionalRecordRepository::new(db.pool());
    let own_record = records
        .append_record(
            &org.installation_id,
            &org.company_id,
            &employee.id,
            "owner-live-sources",
            crate::infra::NewProfessionalRecord::verified(
                "training",
                "Concluiu o treinamento de relatórios.",
                "certificado://treinamento",
            ),
        )
        .await
        .expect("append own record");
    let other_record = records
        .append_record(
            &org.installation_id,
            &org.company_id,
            &other.id,
            "owner-live-sources",
            crate::infra::NewProfessionalRecord::verified(
                "training",
                "Treinamento do outro funcionário.",
                "certificado://outro",
            ),
        )
        .await
        .expect("append other record");
    add(EvidenceKind::ProntuarioRecord, &own_record)
        .await
        .expect("prontuario record of the employee is accepted");
    for reference in [other_record.as_str(), "registro-inexistente"] {
        let rejected = add(EvidenceKind::ProntuarioRecord, reference)
            .await
            .expect_err("out-of-scope or missing record must be rejected");
        assert!(rejected.to_string().contains(generic), "{rejected}");
    }

    // Tarefa/evento: execução registrada do funcionário entra; a do
    // outro funcionário e ids inexistentes são rejeitados igual.
    seed_execution_task(&db, &org, &employee.id, "task-viva-1").await;
    seed_execution_task(&db, &org, &other.id, "task-viva-outra").await;
    add(EvidenceKind::Task, "task-viva-1")
        .await
        .expect("recorded task of the employee is accepted");
    for reference in ["task-viva-outra", "task-inexistente"] {
        let rejected = add(EvidenceKind::Task, reference)
            .await
            .expect_err("task of another employee or missing must be rejected");
        assert!(rejected.to_string().contains(generic), "{rejected}");
    }
    let rejected = add(EvidenceKind::Event, "evento-inexistente")
        .await
        .expect_err("missing event must be rejected");
    assert!(rejected.to_string().contains(generic), "{rejected}");

    // Delegação real do funcionário entra.
    let delegation_id = seed_delegation(&db, &employee.id).await;
    add(EvidenceKind::Delegation, &delegation_id)
        .await
        .expect("delegation of the employee is accepted");

    // Tipos sem registro verificável seguem como referência livre
    // validada pelo formato (declarado, não fingido como verificado).
    add(EvidenceKind::Other, "referencia-livre")
        .await
        .expect("free reference kind keeps format-only validation");

    cleanup_test_db(&path);
}

/// F-1 (auditoria dos follow-ups da #60): a validação de fontes
/// vivas impõe a janela completa de vínculo com a empresa da
/// avaliação. Após a transferência A→B, fato do período B não
/// valida em rascunho da empresa A no nível do repositório (só o
/// piso de tenure vazaria entre empresas), e fato dentro da janela
/// de A continua válido.
#[tokio::test]
async fn test_live_evidence_company_window_after_transfer() {
    let (db, path) = setup_test_db("company_window").await;
    let org_a = setup_organization(&db, "company_window_a").await;
    let employee = create_employee(&db, &org_a.position_id, "Funcionária Janela").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    // Empresa B na mesma instalação.
    let company_b = CompanyRepository::new(db.pool())
        .create(&org_a.installation_id, "Empresa B Janela")
        .await
        .expect("company B");
    let department_b = DepartmentRepository::new(db.pool())
        .create(&company_b.id, "DEPT-B-JANELA", "Departamento B", None)
        .await
        .expect("department B");
    let position_b = PositionRepository::new(db.pool())
        .create(&department_b.id, "Cargo B", 1, 100, None)
        .await
        .expect("position B");
    let org_b = Org {
        installation_id: org_a.installation_id.clone(),
        company_id: company_b.id.clone(),
        department_id: department_b.id.clone(),
        position_id: position_b.id.clone(),
    };

    // Período A: evento assinado, delegação e evento organizacional.
    let key = SigningKey::generate(&mut rand::rngs::OsRng);
    let credential_id =
        register_credential(db.pool(), &employee.id, &key.verifying_key().to_bytes())
            .await
            .expect("register credential");
    let anchors = MemoryAnchorStore::default();
    let day_a = day_offset(-5);
    let event_a = seed_signed_event(
        &db,
        &org_a.installation_id,
        &credential_id,
        &key,
        &anchors,
        "task-janela-a",
        &format!("{day_a}T10:00:00Z"),
    )
    .await;
    let delegation_a = seed_delegation_at(&db, &employee.id, &format!("{day_a} 10:00:00")).await;
    let org_event_a = seed_execution_event(
        &db,
        &org_a.installation_id,
        &org_a.company_id,
        &employee.id,
        "task-org-a",
        &format!("{day_a} 11:00:00"),
    )
    .await;
    let draft_a = repo
        .create_draft(draft(&org_a, &employee.id, ReviewOutcome::Mixed))
        .await
        .expect("draft A");

    // Transferência A→B.
    crate::infra::ProfessionalRecordRepository::new(db.pool())
        .transfer_employee(
            &org_a.installation_id,
            &employee.id,
            &position_b.id,
            "Mudança de empresa",
            "owner-janela",
        )
        .await
        .expect("transfer A to B");

    // Período B.
    let day_b = day_offset(0);
    let event_b = seed_signed_event(
        &db,
        &org_a.installation_id,
        &credential_id,
        &key,
        &anchors,
        "task-janela-b",
        &format!("{day_b}T00:00:01Z"),
    )
    .await;
    let delegation_b = seed_delegation_at(&db, &employee.id, &format!("{day_b} 09:00:00")).await;
    let org_event_b = seed_execution_event(
        &db,
        &org_a.installation_id,
        &company_b.id,
        &employee.id,
        "task-org-b",
        &format!("{day_b} 09:30:00"),
    )
    .await;

    let generic = "evidência não localizada nas fontes verificáveis";
    let add = |review_id: String, kind: EvidenceKind, reference: String| {
        let repo = PerformanceReviewRepository::new(db.pool());
        let installation_id = org_a.installation_id.clone();
        async move {
            repo.add_evidence(
                &review_id,
                &installation_id,
                NewReviewEvidence {
                    evidence_kind: kind,
                    evidence_ref: &reference,
                    description: "Evidência do teste de janela de empresa.",
                    occurred_at: None,
                },
            )
            .await
        }
    };

    // Fatos do período B recusados no rascunho A (janela, não piso).
    for (kind, reference) in [
        (EvidenceKind::Event, event_b.clone()),
        (EvidenceKind::Task, "task-janela-b".to_string()),
        (EvidenceKind::Delegation, delegation_b.clone()),
        (EvidenceKind::Event, org_event_b.clone()),
        (EvidenceKind::Task, "task-org-b".to_string()),
    ] {
        let rejected = add(draft_a.id.clone(), kind, reference)
            .await
            .expect_err("fact from company B period must not validate in company A draft");
        assert!(rejected.to_string().contains(generic), "{rejected}");
    }

    // Fatos dentro da janela de A continuam aceitos no rascunho A.
    add(draft_a.id.clone(), EvidenceKind::Event, event_a.clone())
        .await
        .expect("signed event inside A window is accepted");
    add(
        draft_a.id.clone(),
        EvidenceKind::Task,
        "task-janela-a".to_string(),
    )
    .await
    .expect("signed task inside A window is accepted");
    add(draft_a.id.clone(), EvidenceKind::Delegation, delegation_a)
        .await
        .expect("delegation inside A window is accepted");
    add(draft_a.id.clone(), EvidenceKind::Event, org_event_a)
        .await
        .expect("organizational event inside A window is accepted");

    // Rascunho B: fatos B entram; fato A fica fora (lado da entrada).
    let draft_b = repo
        .create_draft(draft(&org_b, &employee.id, ReviewOutcome::Mixed))
        .await
        .expect("draft B");
    add(draft_b.id.clone(), EvidenceKind::Event, event_b)
        .await
        .expect("signed event of B period is accepted in B draft");
    add(draft_b.id.clone(), EvidenceKind::Delegation, delegation_b)
        .await
        .expect("delegation of B period is accepted in B draft");
    let rejected = add(draft_b.id.clone(), EvidenceKind::Event, event_a)
        .await
        .expect_err("fact from A period must not validate in company B draft");
    assert!(rejected.to_string().contains(generic), "{rejected}");

    cleanup_test_db(&path);
}

/// F-2 (auditoria dos follow-ups da #60): versão do prontuário já
/// substituída por correção não serve como evidência — só a versão
/// vigente lastreia avaliação, com a mesma rejeição genérica de
/// registro inexistente (sem oráculo de existência).
#[tokio::test]
async fn test_superseded_prontuario_record_is_not_live_evidence() {
    let (db, path) = setup_test_db("superseded_record").await;
    let org = setup_organization(&db, "superseded_record").await;
    let employee = create_employee(&db, &org.position_id, "Funcionária Versões").await;
    let repo = PerformanceReviewRepository::new(db.pool());
    let review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Success))
        .await
        .expect("create draft");

    let records = crate::infra::ProfessionalRecordRepository::new(db.pool());
    let superseded_id = records
        .append_record(
            &org.installation_id,
            &org.company_id,
            &employee.id,
            "owner-versoes",
            crate::infra::NewProfessionalRecord::verified(
                "training",
                "Versão antiga do fato.",
                "certificado://antigo",
            ),
        )
        .await
        .expect("append original record");
    let current_id = records
        .append_record(
            &org.installation_id,
            &org.company_id,
            &employee.id,
            "owner-versoes",
            crate::infra::NewProfessionalRecord::verified(
                "training",
                "Versão corrigida do fato.",
                "certificado://corrigido",
            )
            .superseding(&superseded_id),
        )
        .await
        .expect("append correcting record");

    let add = |reference: &str| {
        let repo = PerformanceReviewRepository::new(db.pool());
        let review_id = review.id.clone();
        let installation_id = org.installation_id.clone();
        let reference = reference.to_string();
        async move {
            repo.add_evidence(
                &review_id,
                &installation_id,
                NewReviewEvidence {
                    evidence_kind: EvidenceKind::ProntuarioRecord,
                    evidence_ref: &reference,
                    description: "Evidência do teste de versão vigente.",
                    occurred_at: None,
                },
            )
            .await
        }
    };

    let rejected = add(&superseded_id)
        .await
        .expect_err("superseded record version must be rejected");
    let missing = add("registro-inexistente")
        .await
        .expect_err("missing record must be rejected");
    assert_eq!(
        rejected.to_string(),
        missing.to_string(),
        "versão substituída e inexistente recebem a mesma rejeição genérica"
    );
    add(&current_id)
        .await
        .expect("current record version is accepted");

    cleanup_test_db(&path);
}

/// F-4 (auditoria dos follow-ups da #60): o lote supervisionado da
/// Tina Central recusa evidência livre (`chat`/`other`) no nível do
/// repositório e não grava rascunho parcial; o caminho manual do
/// proprietário continua aceitando referência livre.
#[tokio::test]
async fn test_tina_central_draft_rejects_free_evidence() {
    let (db, path) = setup_test_db("tina_central_free").await;
    let org = setup_organization(&db, "tina_central_free").await;
    let employee = create_employee(&db, &org.position_id, "Funcionária Lote").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let criteria = [NewReviewCriterion {
        criterion_key: "qualidade_entrega",
        verdict: CriterionVerdict::Met,
        justification: "Justificativa do critério do lote.",
    }];
    let guard: crate::infra::SessionGuard<'_> = &|| Ok(());
    for kind in [EvidenceKind::Chat, EvidenceKind::Other] {
        let evidence = [NewReviewEvidence {
            evidence_kind: kind,
            evidence_ref: "referencia-inventada",
            description: "Referência livre sem fonte verificável.",
            occurred_at: None,
        }];
        let rejected = repo
            .create_tina_central_draft_as_owner(
                TinaCentralDraft {
                    installation_id: &org.installation_id,
                    owner_id: "owner-lote",
                    company_id: &org.company_id,
                    employee_id: &employee.id,
                    period_start: "2026-11-01",
                    period_end: "2026-11-30",
                    outcome: ReviewOutcome::Mixed,
                    summary: "Síntese do lote supervisionado.",
                    criteria: &criteria,
                    evidence: &evidence,
                    facts_considered: 1,
                    model_id: "nvidia/test",
                },
                guard,
            )
            .await
            .expect_err("Tina Central batch must reject free evidence");
        assert!(
            rejected.to_string().contains("fontes vivas verificadas"),
            "{rejected}"
        );
    }
    assert!(
        repo.list_history(&employee.id, &org.installation_id)
            .await
            .expect("list history")
            .is_empty(),
        "nenhum rascunho da Tina Central pode ser gravado com evidência livre"
    );

    // Caminho manual do proprietário: referência livre continua
    // aceita, como antes.
    let manual = repo
        .create_draft(NewPerformanceReview {
            reviewer_type: ReviewerType::Owner,
            reviewer_id: "owner-lote",
            ..draft(&org, &employee.id, ReviewOutcome::Mixed)
        })
        .await
        .expect("manual draft");
    repo.add_evidence(
        &manual.id,
        &org.installation_id,
        NewReviewEvidence {
            evidence_kind: EvidenceKind::Chat,
            evidence_ref: "conversa-do-proprietario",
            description: "Referência de conversa do proprietário.",
            occurred_at: None,
        },
    )
    .await
    .expect("manual free reference keeps working");

    cleanup_test_db(&path);
}

/// Métricas do Comando Central (issue #60, follow-up 3): recusa
/// legítima nunca conta como falha; rascunhos aguardando revisão são
/// contados à parte, com os da Tina Central destacados.
#[tokio::test]
async fn test_installation_metrics_separate_refusal_from_failure() {
    let (db, path) = setup_test_db("central_metrics").await;
    let org = setup_organization(&db, "central_metrics").await;
    let ana = create_employee(&db, &org.position_id, "Ana Avaliada").await;
    let bruno = create_employee(&db, &org.position_id, "Bruno Avaliado").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    completed_review(&db, &org, &ana.id, ReviewOutcome::LegitimateRefusal).await;
    completed_review(&db, &org, &ana.id, ReviewOutcome::Success).await;
    completed_review(&db, &org, &bruno.id, ReviewOutcome::Failure).await;
    // Rascunho do proprietário e rascunho da Tina Central aguardando
    // revisão (não entram nas contagens de vigentes).
    repo.create_draft(NewPerformanceReview {
        reviewer_type: ReviewerType::Owner,
        reviewer_id: "owner-metrics",
        ..draft(&org, &ana.id, ReviewOutcome::Mixed)
    })
    .await
    .expect("owner draft");
    repo.create_draft(draft(&org, &bruno.id, ReviewOutcome::Mixed))
        .await
        .expect("tina central draft");

    let metrics = repo
        .installation_metrics(&org.installation_id)
        .await
        .expect("installation metrics");
    assert_eq!(metrics.current_reviews, 3);
    assert_eq!(metrics.outcomes.legitimate_refusal, 1);
    assert_eq!(metrics.outcomes.failure, 1, "recusa legítima não é falha");
    assert_eq!(metrics.outcomes.success, 1);
    assert_eq!(metrics.drafts_pending, 2);
    assert_eq!(metrics.tina_central_drafts_pending, 1);
    assert_eq!(metrics.employees_with_current_reviews, 2);

    let ana_metrics = metrics
        .employees
        .iter()
        .find(|entry| entry.employee_name == "Ana Avaliada")
        .expect("ana metrics");
    assert_eq!(ana_metrics.current_reviews, 2);
    assert_eq!(ana_metrics.outcomes.legitimate_refusal, 1);
    assert_eq!(ana_metrics.outcomes.failure, 0);
    assert_eq!(ana_metrics.drafts_pending, 1);
    assert_eq!(ana_metrics.tina_central_drafts_pending, 0);
    let bruno_metrics = metrics
        .employees
        .iter()
        .find(|entry| entry.employee_name == "Bruno Avaliado")
        .expect("bruno metrics");
    assert_eq!(bruno_metrics.outcomes.failure, 1);
    assert_eq!(bruno_metrics.tina_central_drafts_pending, 1);

    // Instalação sem avaliações: métricas zeradas, sem inventar nota.
    let empty = repo
        .installation_metrics("instalacao-sem-avaliacoes")
        .await
        .expect("empty metrics");
    assert_eq!(empty.current_reviews, 0);
    assert!(empty.employees.is_empty());

    cleanup_test_db(&path);
}

/// M2 (extensão): identidade de avaliador/revisor com whitespace ou
/// invisível interno é rejeitada no padrão das validações puras, não
/// só a identidade vazia ou só invisível.
#[tokio::test]
async fn test_reviewer_identity_rejects_internal_whitespace_and_invisibles() {
    let (db, path) = setup_test_db("reviewer_identity").await;
    let org = setup_organization(&db, "reviewer_identity").await;
    let employee = create_employee(&db, &org.position_id, "Funcionário Identidade").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    for reviewer_id in [
        "owner reviewer",
        "owner\u{200B}reviewer",
        "owner\u{00A0}reviewer",
        // F-3: brancos hieroglíficos egípcios internos (exceções de
        // `has_visible_content`) também são invisíveis internos.
        "owner\u{13441}reviewer",
        "owner\u{13442}reviewer",
    ] {
        let rejected = repo
            .create_draft(NewPerformanceReview {
                reviewer_id,
                ..draft(&org, &employee.id, ReviewOutcome::Success)
            })
            .await
            .expect_err("reviewer with internal whitespace/invisible must be rejected");
        assert!(
            rejected.to_string().contains("identificador estável"),
            "{rejected}"
        );
    }
    // Branco hieroglífico sozinho não é identidade.
    repo.create_draft(NewPerformanceReview {
        reviewer_id: "\u{13441}",
        ..draft(&org, &employee.id, ReviewOutcome::Success)
    })
    .await
    .expect_err("hieroglyph-only reviewer must be rejected");

    // Identificadores legítimos atuais continuam aceitos: o do lote
    // da Tina Central e acento decomposto sobre caractere-base.
    repo.create_draft(NewPerformanceReview {
        reviewer_id: "ac\u{0327}a\u{0303}o",
        ..draft(&org, &employee.id, ReviewOutcome::Success)
    })
    .await
    .expect("legitimate decomposed-accent reviewer is accepted");

    let review = repo
        .create_draft(draft(&org, &employee.id, ReviewOutcome::Success))
        .await
        .expect("create draft");
    // A chave de critério compartilha o validador: hieroglífico
    // interno também é recusado nela.
    let rejected = repo
        .add_criterion(
            &review.id,
            &org.installation_id,
            NewReviewCriterion {
                criterion_key: "qualidade\u{13441}entrega",
                verdict: CriterionVerdict::Met,
                justification: "Justificativa do critério.",
            },
        )
        .await
        .expect_err("criterion key with internal hieroglyph blank must be rejected");
    assert!(
        rejected.to_string().contains("identificador estável"),
        "{rejected}"
    );
    back_draft(&db, &org, &review.id).await;
    let rejected = repo
        .complete(&review.id, &org.installation_id, "owner reviewer")
        .await
        .expect_err("owner reviewer with internal whitespace must be rejected");
    assert!(
        rejected.to_string().contains("identificador estável"),
        "{rejected}"
    );

    cleanup_test_db(&path);
}

/// M3: o payload IPC de avaliações, critérios e evidências não
/// carrega ids internos sem uso na tela; a versão substituída chega
/// como número (`supersedesVersion`), sem o id anterior.
#[tokio::test]
async fn test_ipc_payload_hides_internal_ids() {
    let (db, path) = setup_test_db("ipc_payload").await;
    let org = setup_organization(&db, "ipc_payload").await;
    let employee = create_employee(&db, &org.position_id, "Funcionária Payload").await;
    let repo = PerformanceReviewRepository::new(db.pool());

    let original = completed_review(&db, &org, &employee.id, ReviewOutcome::Success).await;
    let replacement = repo
        .supersede(
            &original.id,
            &org.installation_id,
            "Evidência nova do período.",
            draft(&org, &employee.id, ReviewOutcome::Mixed),
        )
        .await
        .expect("supersede draft");
    back_draft(&db, &org, &replacement.id).await;
    let completed = repo
        .complete_supersession(&replacement.id, &org.installation_id, "owner-reviewer")
        .await
        .expect("complete supersession");

    let payload = serde_json::to_value(&completed).expect("serialize review");
    let object = payload.as_object().expect("payload object");
    for internal in [
        "installationId",
        "companyId",
        "employeeId",
        "reviewerId",
        "ownerReviewerId",
        "supersedesId",
        "completedAt",
    ] {
        assert!(
            !object.contains_key(internal),
            "id interno não pode ir ao IPC: {internal}"
        );
    }
    assert_eq!(object["supersedesVersion"], serde_json::json!(1));
    assert_eq!(object["version"], serde_json::json!(2));

    let criteria = repo
        .list_criteria(&completed.id, &org.installation_id)
        .await
        .expect("list criteria");
    let criterion_payload = serde_json::to_value(&criteria[0]).expect("serialize criterion");
    let criterion_object = criterion_payload.as_object().expect("criterion object");
    assert!(!criterion_object.contains_key("reviewId"));
    assert!(!criterion_object.contains_key("createdAt"));
    assert_eq!(
        criterion_object["criterionKey"],
        serde_json::json!("qualidade_entrega")
    );

    let evidence = repo
        .list_evidence(&completed.id, &org.installation_id)
        .await
        .expect("list evidence");
    let evidence_payload = serde_json::to_value(&evidence[0]).expect("serialize evidence");
    let evidence_object = evidence_payload.as_object().expect("evidence object");
    assert!(!evidence_object.contains_key("reviewId"));
    assert!(!evidence_object.contains_key("createdAt"));
    assert!(evidence_object.contains_key("evidenceRef"));

    cleanup_test_db(&path);
}
