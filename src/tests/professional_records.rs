//! Prontuário profissional: fail-closed no contexto autenticado.
//!
//! Cobre os findings da auditoria: `recorded_by` forjado é rejeitado antes de
//! persistir, funcionário de outra instalação não pode registrar em nome de
//! terceiros, e a leitura nunca retorna registros fora do escopo do
//! proprietário autenticado.

use crate::infra::professional_records::{append_record, list_records, NewRecord};
use crate::infra::{
    CompanyRepository, DepartmentRepository, EmployeeRepository, InstallationRepository,
    PositionRepository,
};
use crate::Database;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

async fn setup_test_db(test_name: &str) -> (Database, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("tina-pr66-records-{}-{}.db", test_name, timestamp));
    let path_string = path.to_string_lossy().to_string();
    let db = Database::open(Path::new(&path)).await.unwrap();
    (db, path_string)
}

struct Ctx {
    db: Database,
    path: String,
    installation: String,
    owner: String,
    company: String,
    department: String,
    position: String,
    employee: String,
}

async fn setup(label: &str) -> Ctx {
    let (db, path) = setup_test_db(label).await;
    let installation = InstallationRepository::new(db.pool())
        .create(&format!("Instalação {label}"), "owner-authenticated")
        .await
        .unwrap();
    let owner = "owner-authenticated".to_string();
    let company = CompanyRepository::new(db.pool())
        .create(&installation.id, &format!("Empresa {label}"))
        .await
        .unwrap();
    let department = DepartmentRepository::new(db.pool())
        .create(&company.id, "D-1", &format!("Departamento {label}"), None)
        .await
        .unwrap();
    let position = PositionRepository::new(db.pool())
        .create(&department.id, &format!("Cargo {label}"), 1, 1, None)
        .await
        .unwrap();
    let employee = EmployeeRepository::new(db.pool())
        .create(&position.id, "Funcionário Avaliado", None, None)
        .await
        .unwrap();
    Ctx {
        db,
        path,
        installation: installation.id,
        owner,
        company: company.id,
        department: department.id,
        position: position.id,
        employee: employee.id,
    }
}

#[tokio::test]
async fn owner_context_persists_and_lists_records() {
    let ctx = setup("owner-writes").await;
    let id = append_record(
        ctx.db.pool(),
        &ctx.installation,
        &ctx.owner,
        &ctx.company,
        &ctx.employee,
        &ctx.owner,
        NewRecord {
            category: "review",
            description: "Atendimento exemplar registrado pelo proprietário",
            evidence_ref: None,
            supersedes_id: None,
        },
    )
    .await
    .expect("proprietário autenticado pode registrar");

    let records = list_records(
        ctx.db.pool(),
        &ctx.installation,
        &ctx.owner,
        &ctx.company,
        &ctx.employee,
    )
    .await
    .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, id);
    assert_eq!(records[0].recorded_by, ctx.owner);

    // Leitura com outro proprietário (contexto não autenticado) é negada.
    let other = list_records(
        ctx.db.pool(),
        &ctx.installation,
        "owner-forged",
        &ctx.company,
        &ctx.employee,
    )
    .await
    .unwrap();
    assert!(
        other.is_empty(),
        "leitura fora do contexto autenticado não pode retornar registros"
    );

    let _ = std::fs::remove_file(ctx.path);
}

#[tokio::test]
async fn forged_actor_is_rejected_before_persisting() {
    let ctx = setup("forged-actor").await;
    for forged in ["", "   ", "owner-forged", "apelido-livre"] {
        let result = append_record(
            ctx.db.pool(),
            &ctx.installation,
            &ctx.owner,
            &ctx.company,
            &ctx.employee,
            forged,
            NewRecord {
                category: "review",
                description: "tentativa de autoria forjada",
                evidence_ref: None,
                supersedes_id: None,
            },
        )
        .await;
        assert!(
            result.is_err(),
            "ator forjado '{forged}' deve ser rejeitado"
        );
    }

    let records = list_records(
        ctx.db.pool(),
        &ctx.installation,
        &ctx.owner,
        &ctx.company,
        &ctx.employee,
    )
    .await
    .unwrap();
    assert!(
        records.is_empty(),
        "nenhuma linha pode ser gravada por ator forjado"
    );

    let _ = std::fs::remove_file(ctx.path);
}

#[tokio::test]
async fn active_employee_of_same_installation_can_record() {
    let ctx = setup("employee-actor").await;
    let peer = EmployeeRepository::new(ctx.db.pool())
        .create(&ctx.position, "Colega Autenticado", None, None)
        .await
        .unwrap();

    append_record(
        ctx.db.pool(),
        &ctx.installation,
        &ctx.owner,
        &ctx.company,
        &ctx.employee,
        &peer.id,
        NewRecord {
            category: "review",
            description: "registro pelo colega autenticado da mesma instalação",
            evidence_ref: None,
            supersedes_id: None,
        },
    )
    .await
    .expect("funcionário ativo da mesma instalação pode registrar");

    let records = list_records(
        ctx.db.pool(),
        &ctx.installation,
        &ctx.owner,
        &ctx.company,
        &ctx.employee,
    )
    .await
    .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].recorded_by, peer.id);

    let _ = std::fs::remove_file(ctx.path);
}

#[tokio::test]
async fn employee_of_another_installation_cannot_record() {
    let ctx = setup("cross-installation-actor").await;
    let other = InstallationRepository::new(ctx.db.pool())
        .create("Instalação Estrangeira", "owner-foreign")
        .await
        .unwrap();
    let foreign_company = CompanyRepository::new(ctx.db.pool())
        .create(&other.id, "Empresa Estrangeira")
        .await
        .unwrap();
    let foreign_department = DepartmentRepository::new(ctx.db.pool())
        .create(&foreign_company.id, "D-F", "Departamento Estrangeiro", None)
        .await
        .unwrap();
    let foreign_position = PositionRepository::new(ctx.db.pool())
        .create(&foreign_department.id, "Cargo Estrangeiro", 1, 1, None)
        .await
        .unwrap();
    let foreign_employee = EmployeeRepository::new(ctx.db.pool())
        .create(&foreign_position.id, "Funcionário Estrangeiro", None, None)
        .await
        .unwrap();

    let result = append_record(
        ctx.db.pool(),
        &ctx.installation,
        &ctx.owner,
        &ctx.company,
        &ctx.employee,
        &foreign_employee.id,
        NewRecord {
            category: "review",
            description: "tentativa de registro por funcionário de outra instalação",
            evidence_ref: None,
            supersedes_id: None,
        },
    )
    .await;
    assert!(
        result.is_err(),
        "funcionário de outra instalação não pode registrar no prontuário"
    );

    let _ = std::fs::remove_file(ctx.path);
}
