//! Testes ponta a ponta da camada de uso do prontuário profissional
//! (issue #57) no nível `TinaApp` — o mesmo caminho dos commands IPC
//! da tela de prontuário.
//!
//! Cobrem: sessão bloqueada nega escrita e consulta e registra as
//! negações na trilha; fluxo completo registrar declaração/evidência
//! → corrigir com nova versão → transferir entre empresas
//! preservando histórico e origens → histórico completo e perfil
//! vigente com origens; consultas ao prontuário auditadas com
//! autoria do proprietário; proveniência gravada é sempre o
//! proprietário e a origem é resolvida pelo backend, sem campo
//! forjável no caminho.
//!
//! Todos os testes usam bancos descartáveis em arquivos temporários.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::prontuario::record_draft_from_persisted;

const ACTOR: &str = "owner-prontuario-uso-test";

fn cleanup_test_db(path: &str) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{path}{suffix}"));
    }
}

/// Cria empresa/departamento/cargo pelo caminho do proprietário e
/// devolve (company_id, position_id).
async fn create_company_position_via_owner(app: &crate::TinaApp, label: &str) -> (String, String) {
    let company = app
        .owner_create_company(&format!("Empresa {label}"))
        .await
        .expect("create company");
    let department = app
        .owner_create_department(
            &company.id,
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
    (company.id, position.id)
}

async fn audit_count(app: &crate::TinaApp, entity_type: &str, action: &str, outcome: &str) -> i64 {
    // Consulta direta à trilha pelo banco do aplicativo de teste,
    // paginando por cursor dentro do limite validado de 1 a 200.
    let mut events = app
        .owner_audit_events(None, 200)
        .await
        .expect("list audit events");
    while let Some(last) = events.last() {
        let page = app
            .owner_audit_events_before(None, &last.id.clone(), 200)
            .await
            .expect("list audit events page");
        if page.is_empty() {
            break;
        }
        events.extend(page);
    }
    events
        .iter()
        .filter(|event| {
            event.entity_type == entity_type && event.action == action && event.outcome == outcome
        })
        .count() as i64
}

/// Fluxo de uso completo no nível `TinaApp`: sessão bloqueada nega e
/// registra; registrar declaração e evidência → corrigir com nova
/// versão → transferir entre empresas → histórico completo com
/// origens preservadas e consultas auditadas.
#[tokio::test]
async fn test_prontuario_fluxo_de_uso_completo_tina_app() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-prontuario-uso-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "prontuario-uso-install", ACTOR)
        .await
        .expect("Failed to initialize app");

    // Sessão bloqueada: escrita, transferência e consulta negadas
    // antes de qualquer resolução de funcionário.
    let draft =
        record_draft_from_persisted("skill", "Habilidade: planilhas", "claimed", None, None)
            .expect("valid draft");
    assert!(app
        .owner_append_employee_record("funcionario-inexistente", draft)
        .await
        .is_err());
    assert!(app
        .owner_transfer_employee_company(
            "funcionario-inexistente",
            "cargo-inexistente",
            "Motivo qualquer",
        )
        .await
        .is_err());
    assert!(app
        .owner_employee_record_history("funcionario-inexistente")
        .await
        .is_err());
    assert!(app
        .owner_employee_current_records("funcionario-inexistente")
        .await
        .is_err());
    assert!(app
        .owner_list_transfer_targets("funcionario-inexistente")
        .await
        .is_err());

    app.unlock_owner_for_test().expect("unlock for test");

    // As negações ficaram registradas na trilha.
    assert_eq!(
        audit_count(&app, "professional_record", "record_append", "denied").await,
        1
    );
    assert_eq!(
        audit_count(&app, "professional_record", "company_transfer", "denied").await,
        1
    );
    assert_eq!(
        audit_count(&app, "professional_record", "history_consulted", "denied").await,
        1
    );
    assert_eq!(
        audit_count(
            &app,
            "professional_record",
            "current_records_consulted",
            "denied"
        )
        .await,
        1
    );
    assert_eq!(
        audit_count(
            &app,
            "professional_record",
            "transfer_targets_consulted",
            "denied"
        )
        .await,
        1,
        "consulta de destinos negada em sessão bloqueada deve ser auditada"
    );

    let (company_a, position_a) = create_company_position_via_owner(&app, "USO-A").await;
    let (company_b, position_b) = create_company_position_via_owner(&app, "USO-B").await;
    let employee = app
        .owner_create_employee(&position_a, "Funcionária Prontuário", None, None)
        .await
        .expect("create employee");

    // Declaração: alegação sem comprovação, origem na empresa atual.
    let claim = app
        .owner_append_employee_record(
            &employee.id,
            record_draft_from_persisted(
                "qualification",
                "Formação em atendimento",
                "claimed",
                None,
                None,
            )
            .expect("valid claim"),
        )
        .await
        .expect("append claim");
    assert_eq!(claim.evidence_status, "claimed");
    assert_eq!(claim.origin_status, "recorded");
    assert_eq!(claim.origin_company_id.as_deref(), Some(company_a.as_str()));
    assert_eq!(claim.recorded_by, ACTOR);
    assert!(claim.is_current);

    // Evidência sem comprovação é rejeitada na validação pura.
    assert!(record_draft_from_persisted(
        "training",
        "Capacitação sem comprovação",
        "verified",
        None,
        None,
    )
    .is_err());

    // Comprovação posterior: nova versão verificada substituindo a
    // declaração, sem editar o histórico.
    let verified = app
        .owner_append_employee_record(
            &employee.id,
            record_draft_from_persisted(
                "qualification",
                "Formação em atendimento",
                "verified",
                Some("certificado://formacao-atendimento-2026"),
                Some(&claim.id),
            )
            .expect("valid verified draft"),
        )
        .await
        .expect("append verified");
    assert_eq!(verified.evidence_status, "verified");
    assert_eq!(verified.supersedes_id.as_deref(), Some(claim.id.as_str()));

    // Perfil vigente mostra a evidência; o histórico preserva a
    // declaração como declaração.
    let current = app
        .owner_employee_current_records(&employee.id)
        .await
        .expect("current records");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, verified.id);

    let history = app
        .owner_employee_record_history(&employee.id)
        .await
        .expect("record history");
    assert_eq!(history.len(), 2);
    let original = history
        .iter()
        .find(|record| record.id == claim.id)
        .expect("declaração original preservada");
    assert_eq!(original.evidence_status, "claimed");
    assert!(!original.is_current);

    // Destinos de transferência: só cargos da outra empresa.
    let targets = app
        .owner_list_transfer_targets(&employee.id)
        .await
        .expect("transfer targets");
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].position_id, position_b);
    assert_eq!(targets[0].company_id, company_b);

    // Transferência entre empresas com motivo.
    let transfer = app
        .owner_transfer_employee_company(
            &employee.id,
            &position_b,
            "Reorganização da equipe entre as empresas",
        )
        .await
        .expect("transfer employee");
    assert_eq!(transfer.from_company_id, company_a);
    assert_eq!(transfer.to_company_id, company_b);
    assert_eq!(transfer.transferred_by, ACTOR);

    // Histórico completo após a transferência: origens preservadas e
    // registro da transferência com origem no destino.
    let history_after = app
        .owner_employee_record_history(&employee.id)
        .await
        .expect("record history after transfer");
    assert_eq!(history_after.len(), 3);
    assert_eq!(history_after[0].category, "transfer");
    assert_eq!(
        history_after[0].origin_company_id.as_deref(),
        Some(company_b.as_str())
    );
    for record in history_after.iter().skip(1) {
        assert_eq!(
            record.origin_company_id.as_deref(),
            Some(company_a.as_str()),
            "a transferência não pode reescrever origens anteriores"
        );
    }

    // Novos registros nascem com origem na empresa destino.
    let after_transfer = app
        .owner_append_employee_record(
            &employee.id,
            record_draft_from_persisted(
                "specialty",
                "Especialidade em triagem",
                "claimed",
                None,
                None,
            )
            .expect("valid specialty"),
        )
        .await
        .expect("append after transfer");
    assert_eq!(
        after_transfer.origin_company_id.as_deref(),
        Some(company_b.as_str())
    );

    // Lista de transferências resolve os nomes.
    let transfers = app
        .owner_list_employee_transfers(&employee.id)
        .await
        .expect("list transfers");
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0].from_company_name, "Empresa USO-A");
    assert_eq!(transfers[0].to_company_name, "Empresa USO-B");

    // Consultas realizadas ficaram auditadas com autoria do
    // proprietário; criações e transferência também.
    assert!(audit_count(&app, "professional_record", "history_consulted", "success").await >= 2);
    assert!(
        audit_count(
            &app,
            "professional_record",
            "current_records_consulted",
            "success"
        )
        .await
            >= 1
    );
    assert_eq!(
        audit_count(&app, "professional_record", "record_created", "success").await,
        4
    );
    assert_eq!(
        audit_count(
            &app,
            "employee_company_transfer",
            "company_transfer",
            "success"
        )
        .await,
        1
    );
    assert!(
        audit_count(
            &app,
            "professional_record",
            "transfer_targets_consulted",
            "success"
        )
        .await
            >= 1,
        "consulta de destinos realizada deve ser auditada"
    );

    // Funcionário inexistente: erro genérico, sem vazar existência.
    let missing = app
        .owner_employee_record_history("funcionario-inexistente")
        .await;
    assert!(missing.is_err());

    drop(app);
    cleanup_test_db(&path_str);
}
