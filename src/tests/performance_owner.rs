//! Testes ponta a ponta da camada de uso das avaliações
//! profissionais (issue #60) no nível `TinaApp` — o mesmo caminho
//! dos commands IPC da tela de avaliações.
//!
//! Cobrem: sessão bloqueada nega escrita e registra a negação na
//! trilha; fluxo completo criar → evidência → critério → concluir →
//! contagens (recusa legítima separada de falha); avaliação de outro
//! funcionário inacessível e inalterável por este caminho;
//! supersessão troca o vigente preservando o histórico; proveniência
//! gravada é sempre o proprietário, sem campo forjável no caminho.
//!
//! Todos os testes usam bancos descartáveis em arquivos temporários.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::performance::{
    criterion_from_persisted, evidence_from_persisted, review_draft_from_persisted,
};
use crate::infra::{ReviewOutcome, ReviewStatus, ReviewerType};

const ACTOR: &str = "owner-avaliacoes-test";

fn cleanup_test_db(path: &str) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{path}{suffix}"));
    }
}

/// Cria empresa/departamento/cargo/funcionário pelo caminho do
/// proprietário e devolve o funcionário criado.
async fn create_employee_via_owner(
    app: &crate::TinaApp,
    company_id: &str,
    label: &str,
    name: &str,
) -> crate::core::employee::Employee {
    let department = app
        .owner_create_department(
            company_id,
            &format!("DEPT-{label}"),
            &format!("Departamento {label}"),
            None,
        )
        .await
        .expect("create department");
    let position = app
        .owner_create_position(&department.id, &format!("Cargo {label}"), 2, 500, None)
        .await
        .expect("create position");
    app.owner_create_employee(&position.id, name, None, None)
        .await
        .expect("create employee")
}

/// Lastreia um rascunho com uma evidência e um critério pelo caminho
/// do proprietário (validação pura + métodos `owner_*`).
async fn back_draft_via_owner(app: &crate::TinaApp, employee_id: &str, review_id: &str) {
    // Fonte viva real para a evidência: execução registrada da tarefa
    // do funcionário (a validação de fontes vivas exige fato real).
    let (installation_id, company_id): (String, String) = sqlx::query_as(
        "SELECT c.installation_id, c.id FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id WHERE e.id = ?",
    )
    .bind(employee_id)
    .fetch_one(app.database().pool())
    .await
    .expect("employee scope");
    sqlx::query(
        "INSERT INTO organizational_audit_events \
         (id, installation_id, company_id, entity_type, entity_id, action, outcome, \
          occurred_at, metadata_json) \
         VALUES (?, ?, ?, 'agent_execution', ?, 'executar_tarefa', 'success', \
                 '2026-11-15 10:00:00', ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&installation_id)
    .bind(&company_id)
    .bind(employee_id)
    .bind(
        serde_json::json!({ "task_id": "task-uso-001", "signed_outcome": "executed" }).to_string(),
    )
    .execute(app.database().pool())
    .await
    .expect("seed execution task event");
    let evidence = evidence_from_persisted(
        "task",
        "task-uso-001",
        "Entrega registrada da tarefa do período.",
        Some("2026-11-15"),
    )
    .expect("valid evidence");
    app.owner_add_performance_evidence(employee_id, review_id, evidence)
        .await
        .expect("add evidence");
    let criterion = criterion_from_persisted(
        "qualidade_entrega",
        "met",
        "Entrega conferida contra a evidência task-uso-001.",
    )
    .expect("valid criterion");
    app.owner_add_performance_criterion(employee_id, review_id, criterion)
        .await
        .expect("add criterion");
}

/// Fluxo de uso completo no nível `TinaApp`: sessão bloqueada nega e
/// registra; criar rascunho (proveniência do proprietário) →
/// concluir sem lastro é rejeitado → evidência + critério → concluir
/// → contagens refletem (recusa legítima separada de falha) →
/// avaliação de outro funcionário é inacessível → supersessão troca
/// o vigente e preserva o histórico.
#[tokio::test]
async fn test_avaliacoes_fluxo_de_uso_completo_tina_app() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-avaliacoes-uso-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "avaliacoes-uso-install", ACTOR)
        .await
        .expect("Failed to initialize app");

    // Sessão bloqueada: escrita negada e registrada na trilha, antes
    // de qualquer resolução de funcionário.
    let draft = review_draft_from_persisted(
        "2026-11-01",
        "2026-11-30",
        "success",
        "Avaliação do período com base nos registros.",
    )
    .expect("valid draft");
    let locked = app
        .owner_create_performance_review("funcionario-inexistente", draft)
        .await;
    assert!(locked.is_err());
    let locked_complete = app
        .owner_complete_performance_review("funcionario-inexistente", "avaliacao-inexistente")
        .await;
    assert!(locked_complete.is_err());
    // Leitura com sessão bloqueada também é negada.
    assert!(app
        .owner_list_performance_reviews("funcionario-inexistente")
        .await
        .is_err());

    app.unlock_owner_for_test().expect("unlock for test");

    let company = app
        .owner_create_company("Empresa Uso Avaliações")
        .await
        .expect("create company");
    let employee =
        create_employee_via_owner(&app, &company.id, "USO", "Funcionária Avaliada").await;
    let other = create_employee_via_owner(&app, &company.id, "OUTRO", "Outro Funcionário").await;

    // Criar: nasce rascunho, com proveniência sempre do proprietário.
    let draft = review_draft_from_persisted(
        "2026-11-01",
        "2026-11-30",
        "success",
        "Avaliação do período com base nos registros.",
    )
    .expect("valid draft");
    let review = app
        .owner_create_performance_review(&employee.id, draft)
        .await
        .expect("create draft review");
    assert_eq!(review.status, ReviewStatus::Draft);
    assert_eq!(review.reviewer_type, ReviewerType::Owner);
    assert_eq!(review.reviewer_id, ACTOR);
    assert_eq!(review.company_id, company.id);

    // Rascunho não conta nas métricas e não conclui sem lastro.
    let counts = app
        .owner_performance_outcome_counts(&employee.id)
        .await
        .expect("outcome counts");
    assert_eq!(counts.success, 0);
    let rejected = app
        .owner_complete_performance_review(&employee.id, &review.id)
        .await;
    assert!(rejected.unwrap_err().to_string().contains("sem evidência"));

    // Lastro: evidência + critério aparecem no detalhe.
    back_draft_via_owner(&app, &employee.id, &review.id).await;
    let detail = app
        .owner_performance_review_detail(&employee.id, &review.id)
        .await
        .expect("review detail");
    assert_eq!(detail.review.id, review.id);
    assert_eq!(detail.evidence.len(), 1);
    assert_eq!(detail.evidence[0].evidence_ref, "task-uso-001");
    assert_eq!(detail.criteria.len(), 1);
    assert_eq!(detail.criteria[0].criterion_key, "qualidade_entrega");

    // Concluir com a revisão do proprietário: vira vigente e conta.
    let completed = app
        .owner_complete_performance_review(&employee.id, &review.id)
        .await
        .expect("complete review");
    assert_eq!(completed.status, ReviewStatus::Completed);
    assert_eq!(completed.owner_reviewer_id.as_deref(), Some(ACTOR));
    let counts = app
        .owner_performance_outcome_counts(&employee.id)
        .await
        .expect("outcome counts");
    assert_eq!(counts.success, 1);
    assert_eq!(counts.failure, 0);

    // Recusa legítima é contada separadamente, nunca como falha.
    let refusal_draft = review_draft_from_persisted(
        "2026-12-01",
        "2026-12-31",
        "legitimate_refusal",
        "Pedido fora do escopo aprovado, recusado com registro.",
    )
    .expect("valid refusal draft");
    let refusal = app
        .owner_create_performance_review(&employee.id, refusal_draft)
        .await
        .expect("create refusal draft");
    back_draft_via_owner(&app, &employee.id, &refusal.id).await;
    app.owner_complete_performance_review(&employee.id, &refusal.id)
        .await
        .expect("complete refusal review");
    let counts = app
        .owner_performance_outcome_counts(&employee.id)
        .await
        .expect("outcome counts");
    assert_eq!(counts.legitimate_refusal, 1);
    assert_eq!(counts.failure, 0);
    assert_eq!(counts.success, 1);

    // A avaliação de um funcionário não é acessível nem alterável
    // pelo caminho de outro funcionário.
    let foreign_detail = app
        .owner_performance_review_detail(&other.id, &review.id)
        .await;
    assert!(foreign_detail
        .unwrap_err()
        .to_string()
        .contains("avaliação não localizada para este funcionário"));
    let foreign_evidence = evidence_from_persisted(
        "task",
        "task-indevida",
        "Evidência indevida de outro funcionário.",
        None,
    )
    .expect("valid evidence");
    let foreign_add = app
        .owner_add_performance_evidence(&other.id, &review.id, foreign_evidence)
        .await;
    assert!(foreign_add
        .unwrap_err()
        .to_string()
        .contains("avaliação não localizada para este funcionário"));
    let foreign_complete = app
        .owner_complete_performance_review(&other.id, &review.id)
        .await;
    assert!(foreign_complete.is_err());
    let foreign_supersede = app
        .owner_supersede_performance_review(
            &other.id,
            &review.id,
            "correção indevida",
            review_draft_from_persisted(
                "2026-11-01",
                "2026-11-30",
                "mixed",
                "Correção indevida de outro funcionário.",
            )
            .expect("valid draft"),
        )
        .await;
    assert!(foreign_supersede.is_err());
    // O histórico do outro funcionário continua vazio.
    assert!(app
        .owner_list_performance_reviews(&other.id)
        .await
        .expect("list other reviews")
        .is_empty());

    // Supersessão: a correção nasce rascunho e a versão atual segue
    // vigente até a nova concluir.
    let replacement = app
        .owner_supersede_performance_review(
            &employee.id,
            &review.id,
            "Evidência nova mostra resultado misto no período.",
            review_draft_from_persisted(
                "2026-11-01",
                "2026-11-30",
                "mixed",
                "Avaliação corrigida com a evidência nova do período.",
            )
            .expect("valid replacement draft"),
        )
        .await
        .expect("create superseding draft");
    assert_eq!(replacement.version, 2);
    assert_eq!(
        replacement.supersedes_id.as_deref(),
        Some(review.id.as_str())
    );
    assert_eq!(replacement.reviewer_type, ReviewerType::Owner);
    assert_eq!(replacement.reviewer_id, ACTOR);
    let counts = app
        .owner_performance_outcome_counts(&employee.id)
        .await
        .expect("outcome counts");
    assert_eq!(counts.success, 1, "versão atual segue vigente");
    assert_eq!(counts.mixed, 0);

    // Concluir o rascunho de supersessão troca o vigente e preserva
    // o histórico completo.
    back_draft_via_owner(&app, &employee.id, &replacement.id).await;
    let completed_replacement = app
        .owner_complete_performance_review(&employee.id, &replacement.id)
        .await
        .expect("complete supersession");
    assert_eq!(completed_replacement.status, ReviewStatus::Completed);
    assert_eq!(completed_replacement.outcome, ReviewOutcome::Mixed);

    let history = app
        .owner_list_performance_reviews(&employee.id)
        .await
        .expect("list reviews");
    assert_eq!(history.len(), 3);
    let superseded = history
        .iter()
        .find(|entry| entry.id == review.id)
        .expect("original review in history");
    assert_eq!(superseded.status, ReviewStatus::Superseded);
    assert_eq!(superseded.outcome, ReviewOutcome::Success);
    let current: Vec<_> = history
        .iter()
        .filter(|entry| entry.status == ReviewStatus::Completed)
        .collect();
    assert_eq!(current.len(), 2);
    assert!(current.iter().any(|entry| entry.id == replacement.id));

    let counts = app
        .owner_performance_outcome_counts(&employee.id)
        .await
        .expect("outcome counts");
    assert_eq!(counts.success, 0);
    assert_eq!(counts.mixed, 1);
    assert_eq!(counts.legitimate_refusal, 1);
    assert_eq!(counts.failure, 0);

    // As tentativas com sessão bloqueada ficaram registradas como
    // negadas na trilha (criar + concluir).
    let denied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'performance_review' AND outcome = 'denied'",
    )
    .fetch_one(app.database().pool())
    .await
    .expect("count denied events");
    assert_eq!(denied, 2);

    drop(app);
    cleanup_test_db(&path_str);
}

/// O caminho do proprietário não aceita proveniência forjada: os
/// valores validados da camada de uso não carregam avaliador, e o
/// registro gravado é sempre o proprietário da configuração — mesmo
/// em rascunhos de supersessão.
#[tokio::test]
async fn test_avaliacoes_proveniencia_sempre_do_proprietario() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-avaliacoes-prov-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "avaliacoes-prov-install", ACTOR)
        .await
        .expect("Failed to initialize app");
    app.unlock_owner_for_test().expect("unlock for test");

    let company = app
        .owner_create_company("Empresa Proveniência")
        .await
        .expect("create company");
    let employee =
        create_employee_via_owner(&app, &company.id, "PROV", "Funcionária Proveniência").await;

    let review = app
        .owner_create_performance_review(
            &employee.id,
            review_draft_from_persisted(
                "2026-11-01",
                "2026-11-30",
                "rework",
                "Retrabalho registrado no período avaliado.",
            )
            .expect("valid draft"),
        )
        .await
        .expect("create draft review");
    assert_eq!(review.reviewer_type, ReviewerType::Owner);
    assert_eq!(review.reviewer_id, ACTOR);

    back_draft_via_owner(&app, &employee.id, &review.id).await;
    let completed = app
        .owner_complete_performance_review(&employee.id, &review.id)
        .await
        .expect("complete review");
    assert_eq!(completed.owner_reviewer_id.as_deref(), Some(ACTOR));

    // Motivo de supersessão sem conteúdo visível é rejeitado no
    // caminho do proprietário, antes de qualquer escrita.
    let rejected = app
        .owner_supersede_performance_review(
            &employee.id,
            &review.id,
            "\u{200B}\u{FEFF}",
            review_draft_from_persisted(
                "2026-11-01",
                "2026-11-30",
                "success",
                "Correção sem motivo visível.",
            )
            .expect("valid draft"),
        )
        .await;
    assert!(rejected.is_err());
    assert_eq!(
        app.owner_list_performance_reviews(&employee.id)
            .await
            .expect("list reviews")
            .len(),
        1,
        "supersessão rejeitada não grava rascunho"
    );

    drop(app);
    cleanup_test_db(&path_str);
}
