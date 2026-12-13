//! Testes de integração das avaliações profissionais com evidências (#60).
//!
//! Usam SQLite real em arquivos temporários — sem mocks — porque as regras
//! dependem de constraints e triggers: avaliação sem evidência não conclui,
//! avaliação concluída é imutável, correções acontecem por supersessão e o
//! histórico acompanha a matrícula permanente (024) entre departamentos.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::core::employee::Employee;
use crate::infra::{
    AssignmentService, CompanyRepository, CriterionVerdict, DepartmentRepository,
    EmployeeRepository, EvidenceKind, InstallationRepository, NewPerformanceReview,
    NewReviewCriterion, NewReviewEvidence, PerformanceReview, PerformanceReviewRepository,
    PositionRepository, ReviewOutcome, ReviewStatus, ReviewerType,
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
    repo.add_evidence(
        &review.id,
        &org.installation_id,
        NewReviewEvidence {
            evidence_kind: EvidenceKind::Delegation,
            evidence_ref: "delegation-001",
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

    repo.add_evidence(
        &replacement.id,
        &org.installation_id,
        NewReviewEvidence {
            evidence_kind: EvidenceKind::Event,
            evidence_ref: "event-refusal-001",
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
    assert_eq!(applied, (1..=12).chain([24, 30]).collect::<Vec<i64>>());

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
