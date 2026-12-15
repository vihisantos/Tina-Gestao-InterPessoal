//! Testes de integração do currículo e prontuário profissional (issue #57).
//!
//! Cobrem os critérios de aceite: criação e versionamento do prontuário,
//! distinção entre evidência e declaração, isolamento entre empresas,
//! vínculo com a matrícula permanente (transferência de departamento
//! preserva o prontuário), guard anti-REPLACE/UPSERT do append-only,
//! transferência entre empresas com a semântica da decisão F2 (origem
//! imutável por registro, visibilidade por período, histórico completo
//! autorizado, auditoria) e upgrades de banco 001–012 + 024 → +028 e
//! 028 → 036 com origens legadas comprováveis e não comprováveis.
//!
//! Todos os testes usam bancos descartáveis em arquivos temporários.
//!
//! Executar com: cargo test professional_records

use crate::infra::{
    CompanyRepository, DepartmentRepository, EmployeeRepository, InstallationRepository,
    NewProfessionalRecord, PositionRepository, ProfessionalRecordRepository,
};
use crate::Database;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const ACTOR: &str = "owner-prontuario-test";

/// Helper para criar banco de teste único para cada teste.
async fn setup_test_db(test_name: &str) -> (Database, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();

    let path = std::env::temp_dir().join(format!(
        "tina-prontuario-test-{}-{}.db",
        test_name, timestamp
    ));
    let path_str = path.to_string_lossy().to_string();

    let db = Database::open(Path::new(&path))
        .await
        .expect("Failed to create test database");

    (db, path_str)
}

/// Helper para limpar banco de teste.
fn cleanup_test_db(path: &String) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(format!("{path}-wal"));
    let _ = std::fs::remove_file(format!("{path}-shm"));
}

/// Cria instalação, empresa, departamento, cargo e um funcionário.
/// Retorna (installation_id, company_id, department_id, position_id, employee_id).
async fn setup_employee(
    db: &Database,
    company_name: &str,
    employee_name: &str,
) -> (String, String, String, String, String) {
    let installation = InstallationRepository::new(db.pool())
        .create("Prontuario Test Installation", ACTOR)
        .await
        .expect("Failed to create installation");

    let (company_id, department_id, position_id) =
        setup_company(db, &installation.id, company_name).await;

    let employee = EmployeeRepository::new(db.pool())
        .create(&position_id, employee_name, None, None)
        .await
        .expect("Failed to create employee");

    (
        installation.id,
        company_id,
        department_id,
        position_id,
        employee.id,
    )
}

/// Cria empresa, departamento e cargo dentro de uma instalação existente.
/// Retorna (company_id, department_id, position_id).
async fn setup_company(
    db: &Database,
    installation_id: &str,
    company_name: &str,
) -> (String, String, String) {
    let company = CompanyRepository::new(db.pool())
        .create(installation_id, company_name)
        .await
        .expect("Failed to create company");

    let dept = DepartmentRepository::new(db.pool())
        .create(&company.id, "DEPT-PRON", "Departamento Prontuario", None)
        .await
        .expect("Failed to create department");

    let position = PositionRepository::new(db.pool())
        .create(&dept.id, "Cargo Prontuario", 2, 500, None)
        .await
        .expect("Failed to create position");

    (company.id, dept.id, position.id)
}

#[tokio::test]
async fn test_prontuario_criacao_e_historico() {
    let (db, path) = setup_test_db("criacao").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Prontuario", "Funcionaria Um").await;

    let repo = ProfessionalRecordRepository::new(db.pool());

    let hiring_id = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("hiring", "Contratada para atendimento"),
        )
        .await
        .expect("Failed to append hiring record");

    repo.append_record(
        &installation_id,
        &company_id,
        &employee_id,
        ACTOR,
        NewProfessionalRecord::claimed("specialty", "Especialidade em triagem"),
    )
    .await
    .expect("Failed to append specialty record");

    let records = repo
        .list_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list records");

    assert_eq!(records.len(), 2);
    // Histórico completo, do mais recente para o mais antigo.
    assert_eq!(records[0].category, "specialty");
    assert_eq!(records[1].id, hiring_id);
    assert_eq!(records[1].employee_id, employee_id);
    assert_eq!(records[1].recorded_by, ACTOR);
    // Sem comprovação, todo registro nasce como declaração.
    assert!(records.iter().all(|r| r.evidence_status == "claimed"));
    // A origem de cada registro é a empresa do funcionário no
    // momento do registro (migration 036).
    assert!(records.iter().all(|r| r.origin_status == "recorded"));
    assert!(records
        .iter()
        .all(|r| r.origin_company_id.as_deref() == Some(company_id.as_str())));
    assert!(records
        .iter()
        .all(|r| r.origin_installation_id.as_deref() == Some(installation_id.as_str())));
    assert!(records.iter().all(|r| r.is_current));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_versionamento_preserva_historico() {
    let (db, path) = setup_test_db("versionamento").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Versoes", "Funcionario Dois").await;

    let repo = ProfessionalRecordRepository::new(db.pool());

    let v1 = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("skill", "Habilidade: planilhas (básico)"),
        )
        .await
        .expect("Failed to append v1");

    let v2 = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("skill", "Habilidade: planilhas (avançado)")
                .superseding(&v1),
        )
        .await
        .expect("Failed to append v2");

    // Histórico completo mantém as duas versões.
    let history = repo
        .list_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list history");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].id, v2);
    assert_eq!(history[0].supersedes_id.as_deref(), Some(v1.as_str()));
    assert_eq!(history[1].id, v1);

    // A visão vigente mostra só a versão atual da habilidade.
    let current = repo
        .list_current_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list current records");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v2);
    assert_eq!(current[0].description, "Habilidade: planilhas (avançado)");

    // A cadeia não bifurca: uma segunda correção da mesma versão falha.
    let fork = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("skill", "Habilidade: planilhas (intermediário)")
                .superseding(&v1),
        )
        .await;
    assert!(
        fork.is_err(),
        "segunda correção da mesma versão deve falhar"
    );

    // Append-only: UPDATE e DELETE diretos são bloqueados no banco.
    let update = sqlx::query("UPDATE employee_professional_records SET description = 'x'")
        .execute(db.pool())
        .await;
    assert!(update.is_err(), "UPDATE no prontuário deve ser bloqueado");

    let delete = sqlx::query("DELETE FROM employee_professional_records")
        .execute(db.pool())
        .await;
    assert!(delete.is_err(), "DELETE no prontuário deve ser bloqueado");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_evidencia_vs_declaracao() {
    let (db, path) = setup_test_db("evidencia").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Evidencia", "Funcionaria Tres").await;

    let repo = ProfessionalRecordRepository::new(db.pool());

    // Declaração: alegação do agente, sem comprovação.
    let claim_id = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("qualification", "Formação em atendimento"),
        )
        .await
        .expect("Failed to append claim");

    // Comprovação posterior: nova versão verificada substituindo a declaração.
    let verified_id = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::verified(
                "qualification",
                "Formação em atendimento",
                "certificado://formacao-atendimento-2026",
            )
            .superseding(&claim_id),
        )
        .await
        .expect("Failed to append verified record");

    let current = repo
        .list_current_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list current records");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, verified_id);
    assert_eq!(current[0].evidence_status, "verified");
    assert_eq!(
        current[0].evidence_ref.as_deref(),
        Some("certificado://formacao-atendimento-2026")
    );

    // O histórico preserva a declaração original como declaração.
    let history = repo
        .list_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list history");
    let original = history
        .iter()
        .find(|r| r.id == claim_id)
        .expect("declaração original deve permanecer no histórico");
    assert_eq!(original.evidence_status, "claimed");
    assert!(original.evidence_ref.is_none());

    // Evidência sem referência à comprovação é rejeitada.
    let unverified = NewProfessionalRecord {
        category: "training",
        description: "Capacitação sem comprovação",
        evidence_ref: None,
        evidence_status: "verified",
        supersedes_id: None,
    };
    let result = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            unverified,
        )
        .await;
    assert!(result.is_err(), "evidência sem comprovação deve falhar");

    // E o banco impõe a mesma regra mesmo fora do repositório. O
    // INSERT cru informa a origem válida (migration 036) para que
    // quem rejeite seja o CHECK de evidência, não o guard de origem.
    let raw = sqlx::query(
        "INSERT INTO employee_professional_records
            (id, employee_id, category, description, evidence_status, recorded_by,
             origin_company_id, origin_installation_id, origin_status)
         VALUES ('raw-1', ?, 'training', 'x', 'verified', ?, ?, ?, 'recorded')",
    )
    .bind(&employee_id)
    .bind(ACTOR)
    .bind(&company_id)
    .bind(&installation_id)
    .execute(db.pool())
    .await;
    assert!(
        raw.is_err(),
        "CHECK do banco deve rejeitar evidência sem referência"
    );

    // Categoria fora do domínio e ator ausente também são rejeitados.
    let bad_category = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("bonus", "Categoria inexistente"),
        )
        .await;
    assert!(bad_category.is_err());

    let no_actor = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            "  ",
            NewProfessionalRecord::claimed("review", "Avaliação anual"),
        )
        .await;
    assert!(no_actor.is_err());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_isolamento_entre_empresas() {
    let (db, path) = setup_test_db("isolamento").await;
    let (installation_id, company_a, _, _, employee_a) =
        setup_employee(&db, "Empresa A", "Funcionario A").await;
    let (company_b, _, position_b) = setup_company(&db, &installation_id, "Empresa B").await;

    let employee_b = EmployeeRepository::new(db.pool())
        .create(&position_b, "Funcionaria B", None, None)
        .await
        .expect("Failed to create employee B");

    let repo = ProfessionalRecordRepository::new(db.pool());

    let record_a = repo
        .append_record(
            &installation_id,
            &company_a,
            &employee_a,
            ACTOR,
            NewProfessionalRecord::claimed("promotion", "Promoção na empresa A"),
        )
        .await
        .expect("Failed to append record A");

    // Leitura a partir da empresa B não enxerga o prontuário da empresa A.
    let leaked = repo
        .list_records(&installation_id, &company_b, &employee_a)
        .await
        .expect("Failed to list from company B");
    assert!(leaked.is_empty(), "prontuário vazou para outra empresa");

    // Escrita a partir da empresa B no prontuário da empresa A é recusada.
    let cross_write = repo
        .append_record(
            &installation_id,
            &company_b,
            &employee_a,
            ACTOR,
            NewProfessionalRecord::claimed("review", "Tentativa cruzada"),
        )
        .await;
    assert!(
        cross_write.is_err(),
        "escrita cruzada entre empresas deve falhar"
    );

    // Instalação errada também não enxerga nada.
    let wrong_installation = repo
        .list_records("instalacao-inexistente", &company_a, &employee_a)
        .await
        .expect("Failed to list with wrong installation");
    assert!(wrong_installation.is_empty());

    // Correção apontando para registro de outro funcionário é rejeitada
    // no banco, mesmo dentro da empresa correta do outro funcionário.
    let cross_correction = repo
        .append_record(
            &installation_id,
            &company_b,
            &employee_b.id,
            ACTOR,
            NewProfessionalRecord::claimed("promotion", "Correção cruzada").superseding(&record_a),
        )
        .await;
    assert!(
        cross_correction.is_err(),
        "correção entre prontuários diferentes deve falhar"
    );

    // O prontuário da empresa A segue intacto e visível no escopo certo.
    let own = repo
        .list_records(&installation_id, &company_a, &employee_a)
        .await
        .expect("Failed to list own records");
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].id, record_a);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_transferencia_preserva_matricula_e_historico() {
    let (db, path) = setup_test_db("transferencia").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Transferencia", "Funcionario Quatro").await;

    let repo = ProfessionalRecordRepository::new(db.pool());

    repo.append_record(
        &installation_id,
        &company_id,
        &employee_id,
        ACTOR,
        NewProfessionalRecord::claimed("hiring", "Contratação inicial"),
    )
    .await
    .expect("Failed to append hiring");

    repo.append_record(
        &installation_id,
        &company_id,
        &employee_id,
        ACTOR,
        NewProfessionalRecord::verified(
            "training",
            "Capacitação de integração",
            "registro://treinamento-integracao",
        ),
    )
    .await
    .expect("Failed to append training");

    // Transferência de departamento dentro da mesma empresa: novo
    // departamento e novo cargo, mesma matrícula.
    let new_dept = DepartmentRepository::new(db.pool())
        .create(&company_id, "DEPT-NOVO", "Departamento Novo", None)
        .await
        .expect("Failed to create new department");
    let new_position = PositionRepository::new(db.pool())
        .create(&new_dept.id, "Cargo Novo", 3, 500, None)
        .await
        .expect("Failed to create new position");

    EmployeeRepository::new(db.pool())
        .change_position(&employee_id, &company_id, &new_position.id)
        .await
        .expect("Failed to transfer employee");

    // A matrícula é a mesma e o prontuário inteiro acompanha.
    let employee = EmployeeRepository::new(db.pool())
        .find_by_id(&employee_id)
        .await
        .expect("Failed to reload employee");
    assert_eq!(employee.id, employee_id);
    assert_eq!(employee.position_id, new_position.id);

    let after_transfer = repo
        .list_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list after transfer");
    assert_eq!(after_transfer.len(), 2);
    assert!(after_transfer.iter().all(|r| r.employee_id == employee_id));

    // Novos registros continuam no mesmo prontuário após a transferência.
    repo.append_record(
        &installation_id,
        &company_id,
        &employee_id,
        ACTOR,
        NewProfessionalRecord::claimed("transfer", "Transferido para o Departamento Novo"),
    )
    .await
    .expect("Failed to append transfer record");

    let final_history = repo
        .list_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list final history");
    assert_eq!(final_history.len(), 3);
    assert_eq!(final_history[0].category, "transfer");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_upgrade_de_banco_001_012_024_para_028() {
    // Banco descartável simulando uma instalação existente na main atual
    // (migrations 001–012 + 024), depois atualizado com a 028.
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-prontuario-upgrade-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("Failed to open upgrade test database");

    let legacy_migrations: [&str; 13] = [
        include_str!("../../migration/001_initial.sql"),
        include_str!("../../migration/002_employee_deactivated_at.sql"),
        include_str!("../../migration/003_employee_status_column.sql"),
        include_str!("../../migration/004_employee_status_sync.sql"),
        include_str!("../../migration/005_employee_supervisor_history.sql"),
        include_str!("../../migration/006_employee_assignment_history.sql"),
        include_str!("../../migration/007_owner_account.sql"),
        include_str!("../../migration/008_owner_key_recovery.sql"),
        include_str!("../../migration/009_organizational_audit_events.sql"),
        include_str!("../../migration/010_chat_sessions.sql"),
        include_str!("../../migration/011_audit_owner_context.sql"),
        include_str!("../../migration/012_audit_extended_owner_context.sql"),
        include_str!("../../migration/024_employee_identity.sql"),
    ];
    for sql in legacy_migrations {
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("Failed to apply legacy migration");
    }

    // Organização e funcionário pré-existentes no banco legado.
    sqlx::raw_sql(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) VALUES ('inst-up', 'Instalacao Legada', 'C:/tina-upgrade-test', '1.0.0', 'owner-up');
         INSERT INTO companies (id, installation_id, name) VALUES ('comp-up', 'inst-up', 'Empresa Legada');
         INSERT INTO departments (id, company_id, code, name) VALUES ('dept-up', 'comp-up', 'LEG', 'Departamento Legado');
         INSERT INTO positions (id, department_id, name, level, authority_level) VALUES ('pos-up', 'dept-up', 'Cargo Legado', 1, 10);
         INSERT INTO employees (id, position_id, name, model_config) VALUES ('emp-up', 'pos-up', 'Funcionario Legado', 'nvidia/test');",
    )
    .execute(&pool)
    .await
    .expect("Failed to seed legacy organization");

    // Upgrade: aplica a 028 sobre o banco legado.
    sqlx::raw_sql(include_str!("../../migration/028_employee_prontuario.sql"))
        .execute(&pool)
        .await
        .expect("Failed to apply migration 028");

    // Reaplicação manual é segura (idempotente).
    sqlx::raw_sql(include_str!("../../migration/028_employee_prontuario.sql"))
        .execute(&pool)
        .await
        .expect("Migration 028 should be idempotent");

    // Registro legado anterior à 036: funcionário sem movimentações,
    // criado antes do registro — a origem é comprovável.
    sqlx::raw_sql(
        "UPDATE employees SET created_at = '2026-01-01 08:00:00' WHERE id = 'emp-up';
         INSERT INTO employee_professional_records
             (id, employee_id, category, description, evidence_status, recorded_by, recorded_at)
         VALUES ('legado-up', 'emp-up', 'hiring', 'Contratação legada', 'claimed', 'owner-up', '2026-01-02 09:00:00');",
    )
    .execute(&pool)
    .await
    .expect("Failed to seed legacy record");

    // Upgrade da F2: a 036 atribui a origem comprovada ao legado sem
    // tocar no conteúdo.
    sqlx::raw_sql(include_str!(
        "../../migration/036_employee_prontuario_origem.sql"
    ))
    .execute(&pool)
    .await
    .expect("Failed to apply migration 036");

    // O funcionário legado ganha prontuário vinculado à sua matrícula.
    let repo = ProfessionalRecordRepository::new(&pool);
    let record_id = repo
        .append_record(
            "inst-up",
            "comp-up",
            "emp-up",
            ACTOR,
            NewProfessionalRecord::claimed("hiring", "Contratação registrada após upgrade"),
        )
        .await
        .expect("Failed to append record after upgrade");

    let records = repo
        .list_records("inst-up", "comp-up", "emp-up")
        .await
        .expect("Failed to list records after upgrade");
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].id, record_id);
    assert_eq!(records[0].employee_id, "emp-up");
    assert_eq!(records[0].origin_status, "recorded");
    assert_eq!(records[0].origin_company_id.as_deref(), Some("comp-up"));
    let legacy = records
        .iter()
        .find(|r| r.id == "legado-up")
        .expect("registro legado preservado");
    assert_eq!(legacy.description, "Contratação legada");
    assert_eq!(legacy.origin_status, "legacy_proven");
    assert_eq!(legacy.origin_company_id.as_deref(), Some("comp-up"));
    assert_eq!(legacy.origin_installation_id.as_deref(), Some("inst-up"));

    // A identidade permanente da 024 continua protegida após o upgrade.
    let delete_identity = sqlx::query("DELETE FROM employees WHERE id = 'emp-up'")
        .execute(&pool)
        .await;
    assert!(
        delete_identity.is_err(),
        "identidade permanente deve continuar protegida após o upgrade"
    );

    pool.close().await;
    cleanup_test_db(&path_str);
}

#[tokio::test]
async fn test_prontuario_replace_e_upsert_nao_reescrevem_historico() {
    // Guard anti-REPLACE da migration 028 (finding F1 da auditoria da
    // PR #120): o delete interno de um `INSERT OR REPLACE` não dispara o
    // trigger de DELETE, então sem o guard um REPLACE com `id` existente
    // — ou conflitante no índice único de correção — reescreveria o
    // histórico silenciosamente. Este teste exercita os caminhos crus.
    let (db, path) = setup_test_db("replace_upsert").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Replace", "Funcionario Replace").await;

    let repo = ProfessionalRecordRepository::new(db.pool());

    let v1 = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("skill", "Habilidade: planilhas (básico)"),
        )
        .await
        .expect("Failed to append v1");

    let v2 = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("skill", "Habilidade: planilhas (avançado)")
                .superseding(&v1),
        )
        .await
        .expect("Failed to append v2");

    // REPLACE com `id` existente tentaria reescrever a versão v1.
    let replace_pk = sqlx::query(
        "INSERT OR REPLACE INTO employee_professional_records \
            (id, employee_id, category, description, evidence_status, recorded_by) \
         VALUES (?, ?, 'skill', 'Reescrito via REPLACE', 'claimed', 'invasor')",
    )
    .bind(&v1)
    .bind(&employee_id)
    .execute(db.pool())
    .await;
    assert!(
        replace_pk
            .unwrap_err()
            .to_string()
            .contains("append a correction instead of replacing professional history"),
        "REPLACE sobre a chave primária deve ser bloqueado pelo guard"
    );

    // REPLACE conflitante no índice único de correção tentaria apagar a
    // correção v2 e substituí-la por outra.
    let replace_correction = sqlx::query(
        "INSERT OR REPLACE INTO employee_professional_records \
            (id, employee_id, category, description, evidence_status, supersedes_id, recorded_by) \
         VALUES ('replace-fork', ?, 'skill', 'Correção substituta via REPLACE', 'claimed', ?, 'invasor')",
    )
    .bind(&employee_id)
    .bind(&v1)
    .execute(db.pool())
    .await;
    assert!(
        replace_correction
            .unwrap_err()
            .to_string()
            .contains("append a correction instead of replacing professional history"),
        "REPLACE sobre o índice de correção deve ser bloqueado pelo guard"
    );

    // UPSERT com DO UPDATE sobre a chave primária também não reescreve.
    let upsert_pk = sqlx::query(
        "INSERT INTO employee_professional_records \
            (id, employee_id, category, description, evidence_status, recorded_by) \
         VALUES (?, ?, 'skill', 'Reescrito via UPSERT', 'claimed', 'invasor') \
         ON CONFLICT(id) DO UPDATE SET description = excluded.description, \
            recorded_by = excluded.recorded_by",
    )
    .bind(&v1)
    .bind(&employee_id)
    .execute(db.pool())
    .await;
    assert!(
        upsert_pk.is_err(),
        "UPSERT DO UPDATE sobre a chave primária deve ser bloqueado"
    );

    // UPSERT com DO UPDATE sobre o índice parcial de correção idem.
    let upsert_correction = sqlx::query(
        "INSERT INTO employee_professional_records \
            (id, employee_id, category, description, evidence_status, supersedes_id, recorded_by) \
         VALUES ('upsert-fork', ?, 'skill', 'Reescrito via UPSERT', 'claimed', ?, 'invasor') \
         ON CONFLICT(supersedes_id) WHERE supersedes_id IS NOT NULL \
         DO UPDATE SET description = excluded.description, \
            recorded_by = excluded.recorded_by",
    )
    .bind(&employee_id)
    .bind(&v1)
    .execute(db.pool())
    .await;
    assert!(
        upsert_correction.is_err(),
        "UPSERT DO UPDATE sobre o índice de correção deve ser bloqueado"
    );

    // Qualquer inserção colidindo com uma versão existente aborta,
    // inclusive um INSERT comum com `id` duplicado.
    let duplicate = sqlx::query(
        "INSERT INTO employee_professional_records \
            (id, employee_id, category, description, evidence_status, recorded_by) \
         VALUES (?, ?, 'skill', 'Duplicado', 'claimed', 'invasor')",
    )
    .bind(&v1)
    .bind(&employee_id)
    .execute(db.pool())
    .await;
    assert!(
        duplicate.is_err(),
        "INSERT com id duplicado deve ser bloqueado"
    );

    // Depois de todas as tentativas, o histórico está intacto: v1 e v2
    // com descrição e ator originais, e v2 continua sendo a vigente.
    let history = repo
        .list_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list history");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].id, v2);
    assert_eq!(history[0].description, "Habilidade: planilhas (avançado)");
    assert_eq!(history[1].id, v1);
    assert_eq!(history[1].description, "Habilidade: planilhas (básico)");
    assert!(history.iter().all(|r| r.recorded_by == ACTOR));

    let current = repo
        .list_current_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list current records");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v2);

    // O caminho legítimo continua aberto: corrigir é acrescentar versão.
    let v3 = repo
        .append_record(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            NewProfessionalRecord::claimed("skill", "Habilidade: planilhas (especialista)")
                .superseding(&v2),
        )
        .await
        .expect("Failed to append v3");

    let final_history = repo
        .list_records(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list final history");
    assert_eq!(final_history.len(), 3);
    assert_eq!(final_history[0].id, v3);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_transferencia_entre_empresas_f2() {
    // Semântica da decisão F2 (aprovada pelo proprietário em
    // 14/12/2026, opção C): o prontuário pertence à pessoa e o
    // histórico pertence ao período e à empresa de cada fato. A
    // transferência preserva registros e origens; a leitura por
    // escopo enxerga só o período da empresa consultada (a origem
    // mantém o seu período mesmo após a saída); o histórico completo
    // enxerga tudo, com origens; uma terceira empresa não enxerga
    // nada. Este teste substitui a documentação da semântica
    // anterior (finding F2 da PR #120), que a decisão F2 resolveu.
    let (db, path) = setup_test_db("transferencia_empresas_f2").await;
    let (installation_id, company_a, _, _, employee_a) =
        setup_employee(&db, "Empresa Origem", "Funcionario Transferido").await;
    let (company_b, _, position_b) = setup_company(&db, &installation_id, "Empresa Destino").await;
    let (company_c, _, _) = setup_company(&db, &installation_id, "Empresa Terceira").await;

    let repo = ProfessionalRecordRepository::new(db.pool());

    let hiring_id = repo
        .append_record(
            &installation_id,
            &company_a,
            &employee_a,
            ACTOR,
            NewProfessionalRecord::claimed("hiring", "Contratação na empresa origem"),
        )
        .await
        .expect("Failed to append hiring");

    let training_id = repo
        .append_record(
            &installation_id,
            &company_a,
            &employee_a,
            ACTOR,
            NewProfessionalRecord::verified(
                "training",
                "Capacitação na empresa origem",
                "registro://treinamento-origem",
            ),
        )
        .await
        .expect("Failed to append training");

    // Funcionário próprio da empresa destino, com prontuário dele.
    let employee_b = EmployeeRepository::new(db.pool())
        .create(&position_b, "Funcionaria Destino", None, None)
        .await
        .expect("Failed to create employee B");
    repo.append_record(
        &installation_id,
        &company_b,
        &employee_b.id,
        ACTOR,
        NewProfessionalRecord::claimed("promotion", "Promoção na empresa destino"),
    )
    .await
    .expect("Failed to append record B");

    // Antes da transferência, destino e terceira empresa não enxergam
    // nada do prontuário do funcionário da origem.
    let before_b = repo
        .list_records(&installation_id, &company_b, &employee_a)
        .await
        .expect("Failed to list from company B before transfer");
    assert!(before_b.is_empty(), "destino enxergou prontuário alheio");

    let before_c = repo
        .list_records(&installation_id, &company_c, &employee_a)
        .await
        .expect("Failed to list from company C before transfer");
    assert!(
        before_c.is_empty(),
        "terceira empresa enxergou prontuário alheio"
    );

    // A alteração de cargo comum continua recusando outra empresa:
    // transferência entre empresas é a operação própria do
    // prontuário, com motivo e registro auditável.
    let refused = EmployeeRepository::new(db.pool())
        .change_position(&employee_a, &company_a, &position_b)
        .await;
    assert!(
        refused.is_err(),
        "alteração de cargo comum não deve atravessar empresas"
    );

    // Transferência F2 pelo repositório.
    let transfer = repo
        .transfer_employee(
            &installation_id,
            &employee_a,
            &position_b,
            "Reorganização da equipe entre as empresas",
            ACTOR,
        )
        .await
        .expect("Failed to transfer employee");
    assert_eq!(transfer.from_company_id, company_a);
    assert_eq!(transfer.to_company_id, company_b);
    assert_eq!(transfer.transferred_by, ACTOR);

    let moved = EmployeeRepository::new(db.pool())
        .find_by_id(&employee_a)
        .await
        .expect("Failed to reload moved employee");
    assert_eq!(moved.id, employee_a);
    assert_eq!(moved.position_id, position_b);

    // Histórico completo: os dois registros da origem (origens
    // intactas) mais o registro da transferência, com origem no
    // destino e evidência referenciando o fato registrado.
    let full = repo
        .list_full_history(&installation_id, &employee_a)
        .await
        .expect("Failed to list full history");
    assert_eq!(full.len(), 3);
    let transfer_record = &full[0];
    assert_eq!(transfer_record.category, "transfer");
    assert_eq!(transfer_record.evidence_status, "verified");
    assert_eq!(
        transfer_record.evidence_ref.as_deref(),
        Some(format!("employee_company_transfers:{}", transfer.id).as_str())
    );
    assert_eq!(
        transfer_record.origin_company_id.as_deref(),
        Some(company_b.as_str())
    );
    for id in [&hiring_id, &training_id] {
        let record = full
            .iter()
            .find(|r| &r.id == id)
            .expect("registro preservado");
        assert_eq!(
            record.origin_company_id.as_deref(),
            Some(company_a.as_str()),
            "origem do período anterior não pode mudar com a transferência"
        );
        assert_eq!(record.origin_status, "recorded");
    }

    // Escopo da origem: mantém apenas o seu período, mesmo após a
    // saída do funcionário.
    let scoped_a = repo
        .list_records(&installation_id, &company_a, &employee_a)
        .await
        .expect("Failed to list from company A after transfer");
    assert_eq!(scoped_a.len(), 2);
    assert!(scoped_a
        .iter()
        .all(|r| r.origin_company_id.as_deref() == Some(company_a.as_str())));

    // Escopo do destino sem histórico completo: só o período dele
    // (o registro da transferência); nada do período anterior vaza.
    let scoped_b = repo
        .list_records(&installation_id, &company_b, &employee_a)
        .await
        .expect("Failed to list from company B after transfer");
    assert_eq!(scoped_b.len(), 1);
    assert_eq!(scoped_b[0].category, "transfer");

    // Terceira empresa continua sem ver nada.
    let after_c = repo
        .list_records(&installation_id, &company_c, &employee_a)
        .await
        .expect("Failed to list from company C after transfer");
    assert!(
        after_c.is_empty(),
        "terceira empresa enxergou prontuário alheio"
    );

    // O prontuário do funcionário próprio do destino não se mistura
    // com o do funcionário transferido.
    let own_b = repo
        .list_records(&installation_id, &company_b, &employee_b.id)
        .await
        .expect("Failed to list employee B records");
    assert_eq!(own_b.len(), 1);
    assert_eq!(own_b[0].employee_id, employee_b.id);
    assert_eq!(own_b[0].category, "promotion");

    // Escrita: a origem não grava mais (só a empresa atual grava); o
    // destino grava no mesmo prontuário, na mesma matrícula.
    let origin_write = repo
        .append_record(
            &installation_id,
            &company_a,
            &employee_a,
            ACTOR,
            NewProfessionalRecord::claimed("review", "Tentativa da origem"),
        )
        .await;
    assert!(
        origin_write.is_err(),
        "origem não deve gravar após a transferência"
    );

    // Correção no destino substituindo registro da origem: a cadeia
    // atravessa empresas e cada versão mantém a sua origem.
    let correction_id = repo
        .append_record(
            &installation_id,
            &company_b,
            &employee_a,
            ACTOR,
            NewProfessionalRecord::verified(
                "training",
                "Capacitação na empresa origem (comprovada no destino)",
                "registro://treinamento-origem-conferido",
            )
            .superseding(&training_id),
        )
        .await
        .expect("Failed to append cross-company correction");

    let full_after = repo
        .list_full_history(&installation_id, &employee_a)
        .await
        .expect("Failed to list full history after correction");
    assert_eq!(full_after.len(), 4);
    let correction = full_after
        .iter()
        .find(|r| r.id == correction_id)
        .expect("correção registrada");
    assert_eq!(
        correction.origin_company_id.as_deref(),
        Some(company_b.as_str())
    );
    assert!(correction.is_current);
    let original = full_after
        .iter()
        .find(|r| r.id == training_id)
        .expect("versão original preservada");
    assert_eq!(
        original.origin_company_id.as_deref(),
        Some(company_a.as_str()),
        "a correção em outra empresa não reescreve a origem da versão anterior"
    );
    assert!(!original.is_current);

    // Perfil vigente completo mostra a correção; o perfil do período
    // da origem não mostra nem a correção (origem do destino) nem a
    // versão substituída como vigente.
    let current_full = repo
        .list_current_full_history(&installation_id, &employee_a)
        .await
        .expect("Failed to list current full history");
    assert!(current_full.iter().any(|r| r.id == correction_id));
    assert!(!current_full.iter().any(|r| r.id == training_id));

    let current_a = repo
        .list_current_records(&installation_id, &company_a, &employee_a)
        .await
        .expect("Failed to list current records of company A");
    assert_eq!(current_a.len(), 1);
    assert_eq!(current_a[0].id, hiring_id);

    // Auditoria: a transferência e as criações de registro geraram
    // eventos organizacionais na mesma transação.
    let transfer_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'employee_company_transfer' AND entity_id = ? \
           AND action = 'company_transfer' AND outcome = 'success'",
    )
    .bind(&transfer.id)
    .fetch_one(db.pool())
    .await
    .expect("count transfer audit events");
    assert_eq!(transfer_events, 1);

    let record_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'professional_record' AND action = 'record_created' \
           AND outcome = 'success' \
           AND json_extract(metadata_json, '$.employee_id') = ?",
    )
    .bind(&employee_a)
    .fetch_one(db.pool())
    .await
    .expect("count record audit events");
    assert_eq!(record_events, 4);

    // A movimentação de cargo também foi registrada.
    let movements: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM employee_assignment_history WHERE employee_id = ?",
    )
    .bind(&employee_a)
    .fetch_one(db.pool())
    .await
    .expect("count assignment history");
    assert_eq!(movements, 1);

    // A lista de transferências resolve os nomes para apresentação.
    let transfers = repo
        .list_transfers(&installation_id, &employee_a)
        .await
        .expect("Failed to list transfers");
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0].from_company_name, "Empresa Origem");
    assert_eq!(transfers[0].to_company_name, "Empresa Destino");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_transferencia_guardas_e_hierarquia() {
    // Guardas da transferência entre empresas: motivo obrigatório,
    // destino na mesma empresa recusado, funcionário inativo
    // recusado, subordinados bloqueiam e o vínculo com o superior
    // da origem é encerrado com histórico.
    let (db, path) = setup_test_db("transferencia_guardas").await;
    let (installation_id, company_a, _, position_a, employee_a) =
        setup_employee(&db, "Empresa Guardas A", "Funcionaria Guardas").await;
    let (company_b, _, position_b) =
        setup_company(&db, &installation_id, "Empresa Guardas B").await;
    let _ = company_b;

    let repo = ProfessionalRecordRepository::new(db.pool());
    let employees = EmployeeRepository::new(db.pool());

    // Motivo vazio é recusado sem gravar nada.
    let no_reason = repo
        .transfer_employee(&installation_id, &employee_a, &position_b, "   ", ACTOR)
        .await;
    assert!(no_reason.is_err(), "transferência sem motivo deve falhar");

    // Destino na mesma empresa é alteração de cargo, não transferência.
    let same_company = repo
        .transfer_employee(
            &installation_id,
            &employee_a,
            &position_a,
            "Motivo qualquer",
            ACTOR,
        )
        .await;
    assert!(
        same_company.is_err(),
        "transferência para a mesma empresa deve falhar"
    );

    // Superior na origem e um subordinado: a transferência é
    // bloqueada enquanto houver subordinado.
    let supervisor = employees
        .create(&position_a, "Superior Guardas", None, None)
        .await
        .expect("Failed to create supervisor");
    employees
        .assign_supervisor(&employee_a, &company_a, Some(&supervisor.id))
        .await
        .expect("Failed to assign supervisor");
    let subordinate = employees
        .create(&position_a, "Subordinado Guardas", None, Some(&employee_a))
        .await
        .expect("Failed to create subordinate");

    let blocked = repo
        .transfer_employee(
            &installation_id,
            &employee_a,
            &position_b,
            "Reorganização",
            ACTOR,
        )
        .await;
    assert!(
        blocked.is_err(),
        "transferência com subordinados deve ser bloqueada"
    );

    // Reorganiza: subordinado passa ao superior; a transferência
    // então prossegue e encerra o vínculo com o superior da origem.
    employees
        .assign_supervisor(&subordinate.id, &company_a, Some(&supervisor.id))
        .await
        .expect("Failed to reassign subordinate");

    repo.transfer_employee(
        &installation_id,
        &employee_a,
        &position_b,
        "Reorganização da equipe",
        ACTOR,
    )
    .await
    .expect("Failed to transfer after reorganization");

    let moved = employees
        .find_by_id(&employee_a)
        .await
        .expect("Failed to reload employee");
    assert_eq!(moved.position_id, position_b);
    assert!(
        moved.supervisor_id.is_none(),
        "vínculo com superior de outra empresa deve ser encerrado"
    );

    let removals: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM employee_supervisor_history \
         WHERE employee_id = ? AND operation = 'removed'",
    )
    .bind(&employee_a)
    .fetch_one(db.pool())
    .await
    .expect("count supervisor removals");
    assert_eq!(removals, 1);

    // Funcionário inativo não é transferido.
    let inactive = employees
        .create(&position_b, "Inativo Guardas", None, None)
        .await
        .expect("Failed to create inactive employee");
    employees
        .deactivate(&inactive.id, &company_b)
        .await
        .expect("Failed to deactivate employee");
    let inactive_transfer = repo
        .transfer_employee(
            &installation_id,
            &inactive.id,
            &position_a,
            "Tentativa com inativo",
            ACTOR,
        )
        .await;
    assert!(
        inactive_transfer.is_err(),
        "funcionário inativo não deve ser transferido"
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_origem_guardas_do_banco() {
    // Guardas da migration 036 no banco: registro novo com origem
    // divergente da empresa atual é rejeitado, registro novo sem
    // origem registrada é rejeitado, a origem é imutável e o fato da
    // transferência é append-only.
    let (db, path) = setup_test_db("origem_guardas").await;
    let (installation_id, company_a, _, position_a, employee_a) =
        setup_employee(&db, "Empresa Guardas Origem", "Funcionario Origem").await;
    let (company_b, _, position_b) =
        setup_company(&db, &installation_id, "Empresa Guardas Destino").await;
    let (company_c, _, position_c) =
        setup_company(&db, &installation_id, "Empresa Guardas Terceira").await;

    let repo = ProfessionalRecordRepository::new(db.pool());
    repo.append_record(
        &installation_id,
        &company_a,
        &employee_a,
        ACTOR,
        NewProfessionalRecord::claimed("hiring", "Contratação com origem registrada"),
    )
    .await
    .expect("Failed to append hiring");

    // INSERT cru com origem de outra empresa: rejeitado pelo guard.
    let wrong_origin = sqlx::query(
        "INSERT INTO employee_professional_records \
            (id, employee_id, category, description, evidence_status, recorded_by, \
             origin_company_id, origin_installation_id, origin_status) \
         VALUES ('origem-errada', ?, 'skill', 'Origem forjada', 'claimed', 'invasor', ?, ?, 'recorded')",
    )
    .bind(&employee_a)
    .bind(&company_b)
    .bind(&installation_id)
    .execute(db.pool())
    .await;
    assert!(
        wrong_origin
            .unwrap_err()
            .to_string()
            .contains("professional record origin must match employee company at creation"),
        "origem divergente da empresa atual deve ser rejeitada"
    );

    // INSERT cru sem origem registrada (default legado): rejeitado —
    // registro novo nunca nasce sem origem comprovável.
    let no_origin = sqlx::query(
        "INSERT INTO employee_professional_records \
            (id, employee_id, category, description, evidence_status, recorded_by) \
         VALUES ('sem-origem', ?, 'skill', 'Sem origem', 'claimed', 'invasor')",
    )
    .bind(&employee_a)
    .execute(db.pool())
    .await;
    assert!(
        no_origin.is_err(),
        "registro novo sem origem registrada deve ser rejeitado"
    );

    // A origem gravada é imutável: UPDATE continua bloqueado.
    let rewrite = sqlx::query(
        "UPDATE employee_professional_records SET origin_company_id = ? WHERE employee_id = ?",
    )
    .bind(&company_b)
    .bind(&employee_a)
    .execute(db.pool())
    .await;
    assert!(rewrite.is_err(), "reescrever a origem deve ser bloqueado");

    // Status de origem fora do domínio é rejeitado: o guard de
    // INSERT exige 'recorded' e o CHECK da 036 fecha o domínio no
    // schema (defesa em profundidade, padrão da 028).
    let invalid_status = sqlx::query(
        "INSERT INTO employee_professional_records \
            (id, employee_id, category, description, evidence_status, recorded_by, \
             origin_company_id, origin_installation_id, origin_status) \
         VALUES ('status-invalido', ?, 'skill', 'Status forjado', 'claimed', 'invasor', ?, ?, 'banana')",
    )
    .bind(&employee_a)
    .bind(&company_a)
    .bind(&installation_id)
    .execute(db.pool())
    .await;
    assert!(
        invalid_status.is_err(),
        "origin_status fora do domínio deve ser rejeitado"
    );
    let table_sql: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master \
         WHERE type = 'table' AND name = 'employee_professional_records'",
    )
    .fetch_one(db.pool())
    .await
    .expect("schema do prontuário");
    let normalized: String = table_sql.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        normalized.contains("CHECK(origin_statusIN('recorded','legacy_proven','legacy_unproven'))"),
        "schema deve conter o CHECK de domínio de origin_status"
    );

    // Fato de transferência sem relação com o estado do funcionário
    // é rejeitado no banco: ele está em A e um INSERT direto A→B
    // (cargos e empresas coerentes entre si) não pode gravar o fato
    // sem a movimentação real do funcionário.
    let detached_fact = sqlx::query(
        "INSERT INTO employee_company_transfers \
            (id, employee_id, installation_id, from_company_id, to_company_id, \
             from_position_id, to_position_id, reason, transferred_by) \
         VALUES ('fato-desligado', ?, ?, ?, ?, ?, ?, 'Fato forjado', 'invasor')",
    )
    .bind(&employee_a)
    .bind(&installation_id)
    .bind(&company_a)
    .bind(&company_b)
    .bind(&position_a)
    .bind(&position_b)
    .execute(db.pool())
    .await;
    assert!(
        detached_fact
            .unwrap_err()
            .to_string()
            .contains("company transfer scope does not match position chain"),
        "fato de transferência desligado do funcionário deve ser rejeitado"
    );

    // O fato da transferência é append-only e exige empresas distintas.
    let transfer = repo
        .transfer_employee(
            &installation_id,
            &employee_a,
            &position_b,
            "Transferência para testar guardas",
            ACTOR,
        )
        .await
        .expect("Failed to transfer employee");

    let update_transfer =
        sqlx::query("UPDATE employee_company_transfers SET reason = 'x' WHERE id = ?")
            .bind(&transfer.id)
            .execute(db.pool())
            .await;
    assert!(
        update_transfer.is_err(),
        "editar transferência deve ser bloqueado"
    );

    let delete_transfer = sqlx::query("DELETE FROM employee_company_transfers WHERE id = ?")
        .bind(&transfer.id)
        .execute(db.pool())
        .await;
    assert!(
        delete_transfer.is_err(),
        "apagar transferência deve ser bloqueado"
    );

    let same_company_transfer = sqlx::query(
        "INSERT INTO employee_company_transfers \
            (id, employee_id, installation_id, from_company_id, to_company_id, \
             from_position_id, to_position_id, reason, transferred_by) \
         VALUES ('transferencia-invalida', ?, ?, ?, ?, ?, ?, 'Mesma empresa', 'invasor')",
    )
    .bind(&employee_a)
    .bind(&installation_id)
    .bind(&company_b)
    .bind(&company_b)
    .bind(&position_b)
    .bind(&position_b)
    .execute(db.pool())
    .await;
    assert!(
        same_company_transfer.is_err(),
        "transferência para a mesma empresa deve ser rejeitada no banco"
    );

    // Com o funcionário já em B (transferência legítima acima), um
    // INSERT direto A→C continua rejeitado: o fato precisa estar
    // ligado ao cargo atual do funcionário, não só às empresas
    // declaradas. E nenhum fato forjado foi gravado.
    let detached_after = sqlx::query(
        "INSERT INTO employee_company_transfers \
            (id, employee_id, installation_id, from_company_id, to_company_id, \
             from_position_id, to_position_id, reason, transferred_by) \
         VALUES ('fato-desligado-2', ?, ?, ?, ?, ?, ?, 'Fato forjado', 'invasor')",
    )
    .bind(&employee_a)
    .bind(&installation_id)
    .bind(&company_a)
    .bind(&company_c)
    .bind(&position_a)
    .bind(&position_c)
    .execute(db.pool())
    .await;
    assert!(
        detached_after
            .unwrap_err()
            .to_string()
            .contains("company transfer scope does not match position chain"),
        "fato A→C para funcionário em B deve ser rejeitado"
    );

    let transfers = repo
        .list_transfers(&installation_id, &employee_a)
        .await
        .expect("Failed to list transfers");
    assert_eq!(
        transfers.len(),
        1,
        "só a transferência legítima pode existir"
    );
    assert_eq!(transfers[0].id, transfer.id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_destinos_exigem_instalacao_do_funcionario() {
    // Destinos de transferência no repositório: instalação
    // divergente da do funcionário retorna vazio (mesmo padrão de
    // list_transfers), mesmo havendo cargos ativos na instalação
    // consultada.
    let (db, path) = setup_test_db("destinos_instalacao").await;
    let (installation_id, _, _, _, employee_a) =
        setup_employee(&db, "Empresa Destinos A", "Funcionario Destinos").await;
    let (company_b, _, position_b) =
        setup_company(&db, &installation_id, "Empresa Destinos B").await;

    // Segunda instalação com empresa e cargo ativos próprios.
    let other_installation = InstallationRepository::new(db.pool())
        .create("Outra Instalacao Destinos", ACTOR)
        .await
        .expect("Failed to create other installation");
    let (_, _, other_position) =
        setup_company(&db, &other_installation.id, "Empresa Outra Instalacao").await;

    let repo = ProfessionalRecordRepository::new(db.pool());

    // Na instalação do funcionário: só o cargo da outra empresa
    // da mesma instalação.
    let targets = repo
        .list_transfer_targets(&installation_id, &employee_a)
        .await
        .expect("Failed to list targets");
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].position_id, position_b);
    assert_eq!(targets[0].company_id, company_b);

    // Na instalação divergente: vazio, sem listar os cargos dela.
    let divergent = repo
        .list_transfer_targets(&other_installation.id, &employee_a)
        .await
        .expect("Failed to list targets with divergent installation");
    assert!(
        divergent.is_empty(),
        "instalação divergente não deve listar destinos"
    );
    assert!(!divergent.iter().any(|t| t.position_id == other_position));

    // Instalação inexistente: vazio também.
    let missing = repo
        .list_transfer_targets("instalacao-inexistente", &employee_a)
        .await
        .expect("Failed to list targets with missing installation");
    assert!(missing.is_empty());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_prontuario_upgrade_036_origens_legadas() {
    // Upgrade 028 → 036 com legados em cenários distintos: origem
    // comprovável pela linha do tempo de movimentações vira
    // `legacy_proven` com a empresa do período; cadeia quebrada,
    // registro anterior à criação do funcionário e registro no
    // segundo exato da troca de empresa viram `legacy_unproven`,
    // sem empresa presumida. Nenhum dado é alterado além da origem.
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-prontuario-upgrade036-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("Failed to open upgrade 036 test database");

    let legacy_migrations: [&str; 14] = [
        include_str!("../../migration/001_initial.sql"),
        include_str!("../../migration/002_employee_deactivated_at.sql"),
        include_str!("../../migration/003_employee_status_column.sql"),
        include_str!("../../migration/004_employee_status_sync.sql"),
        include_str!("../../migration/005_employee_supervisor_history.sql"),
        include_str!("../../migration/006_employee_assignment_history.sql"),
        include_str!("../../migration/007_owner_account.sql"),
        include_str!("../../migration/008_owner_key_recovery.sql"),
        include_str!("../../migration/009_organizational_audit_events.sql"),
        include_str!("../../migration/010_chat_sessions.sql"),
        include_str!("../../migration/011_audit_owner_context.sql"),
        include_str!("../../migration/012_audit_extended_owner_context.sql"),
        include_str!("../../migration/024_employee_identity.sql"),
        include_str!("../../migration/028_employee_prontuario.sql"),
    ];
    for sql in legacy_migrations {
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("Failed to apply legacy migration");
    }

    // Duas empresas e três funcionários legados:
    // - emp-movel: contratado em A, movimentado para B com histórico
    //   íntegro; registros antes, no segundo da troca e depois.
    // - emp-quebrado: histórico diz B, mas o cargo atual é de C por
    //   fora do histórico (cadeia quebrada).
    // - emp-cedo: registro anterior à criação do funcionário.
    sqlx::raw_sql(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) VALUES ('inst-36', 'Instalacao 036', 'C:/tina-036-test', '1.0.0', 'owner-36');
         INSERT INTO companies (id, installation_id, name) VALUES ('comp-a36', 'inst-36', 'Empresa A36');
         INSERT INTO companies (id, installation_id, name) VALUES ('comp-b36', 'inst-36', 'Empresa B36');
         INSERT INTO companies (id, installation_id, name) VALUES ('comp-c36', 'inst-36', 'Empresa C36');
         INSERT INTO departments (id, company_id, code, name) VALUES ('dept-a36', 'comp-a36', 'A36', 'Departamento A36');
         INSERT INTO departments (id, company_id, code, name) VALUES ('dept-b36', 'comp-b36', 'B36', 'Departamento B36');
         INSERT INTO departments (id, company_id, code, name) VALUES ('dept-c36', 'comp-c36', 'C36', 'Departamento C36');
         INSERT INTO positions (id, department_id, name, level, authority_level) VALUES ('pos-a36', 'dept-a36', 'Cargo A36', 1, 10);
         INSERT INTO positions (id, department_id, name, level, authority_level) VALUES ('pos-b36', 'dept-b36', 'Cargo B36', 1, 10);
         INSERT INTO positions (id, department_id, name, level, authority_level) VALUES ('pos-c36', 'dept-c36', 'Cargo C36', 1, 10);
         INSERT INTO employees (id, position_id, name, model_config, created_at) VALUES ('emp-movel', 'pos-b36', 'Funcionario Movel', 'nvidia/test', '2026-01-01 08:00:00');
         INSERT INTO employees (id, position_id, name, model_config, created_at) VALUES ('emp-quebrado', 'pos-c36', 'Funcionario Quebrado', 'nvidia/test', '2026-01-01 08:00:00');
         INSERT INTO employees (id, position_id, name, model_config, created_at) VALUES ('emp-cedo', 'pos-a36', 'Funcionario Cedo', 'nvidia/test', '2026-02-01 08:00:00');
         INSERT INTO employee_assignment_history (id, employee_id, previous_position_id, new_position_id, previous_department_id, new_department_id, created_at)
             VALUES ('mov-1', 'emp-movel', 'pos-a36', 'pos-b36', 'dept-a36', 'dept-b36', '2026-03-01 10:00:00');
         INSERT INTO employee_assignment_history (id, employee_id, previous_position_id, new_position_id, previous_department_id, new_department_id, created_at)
             VALUES ('mov-2', 'emp-quebrado', 'pos-a36', 'pos-b36', 'dept-a36', 'dept-b36', '2026-03-01 10:00:00');
         INSERT INTO employee_professional_records (id, employee_id, category, description, evidence_status, recorded_by, recorded_at)
             VALUES ('rec-antes', 'emp-movel', 'hiring', 'Contratação em A', 'claimed', 'owner-36', '2026-01-15 09:00:00');
         INSERT INTO employee_professional_records (id, employee_id, category, description, evidence_status, recorded_by, recorded_at)
             VALUES ('rec-segundo', 'emp-movel', 'review', 'Registro no segundo da troca', 'claimed', 'owner-36', '2026-03-01 10:00:00');
         INSERT INTO employee_professional_records (id, employee_id, category, description, evidence_status, recorded_by, recorded_at)
             VALUES ('rec-depois', 'emp-movel', 'promotion', 'Promoção em B', 'claimed', 'owner-36', '2026-03-02 09:00:00');
         INSERT INTO employee_professional_records (id, employee_id, category, description, evidence_status, recorded_by, recorded_at)
             VALUES ('rec-quebrado', 'emp-quebrado', 'hiring', 'Contratação com cadeia quebrada', 'claimed', 'owner-36', '2026-01-15 09:00:00');
         INSERT INTO employee_professional_records (id, employee_id, category, description, evidence_status, recorded_by, recorded_at)
             VALUES ('rec-cedo', 'emp-cedo', 'hiring', 'Registro antes da criação', 'claimed', 'owner-36', '2026-01-15 09:00:00');",
    )
    .execute(&pool)
    .await
    .expect("Failed to seed legacy prontuario data");

    sqlx::raw_sql(include_str!(
        "../../migration/036_employee_prontuario_origem.sql"
    ))
    .execute(&pool)
    .await
    .expect("Failed to apply migration 036");

    let origin_of = |record_id: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (Option<String>, Option<String>, String, String)>(
                "SELECT origin_company_id, origin_installation_id, origin_status, description \
                 FROM employee_professional_records WHERE id = ?",
            )
            .bind(record_id)
            .fetch_one(&pool)
            .await
            .expect("fetch record origin")
        }
    };

    // Antes da troca: origem comprovada na empresa A.
    let (company, installation, status, description) = origin_of("rec-antes").await;
    assert_eq!(company.as_deref(), Some("comp-a36"));
    assert_eq!(installation.as_deref(), Some("inst-36"));
    assert_eq!(status, "legacy_proven");
    assert_eq!(description, "Contratação em A");

    // Depois da troca: origem comprovada na empresa B.
    let (company, _, status, _) = origin_of("rec-depois").await;
    assert_eq!(company.as_deref(), Some("comp-b36"));
    assert_eq!(status, "legacy_proven");

    // No segundo exato da troca: ordem não comprovável, sem chute.
    let (company, installation, status, _) = origin_of("rec-segundo").await;
    assert_eq!(company, None);
    assert_eq!(installation, None);
    assert_eq!(status, "legacy_unproven");

    // Cadeia quebrada (cargo atual fora do histórico): sem chute,
    // nem mesmo para a empresa atual.
    let (company, _, status, _) = origin_of("rec-quebrado").await;
    assert_eq!(company, None);
    assert_eq!(status, "legacy_unproven");

    // Registro anterior à criação do funcionário: sem comprovação.
    let (company, _, status, _) = origin_of("rec-cedo").await;
    assert_eq!(company, None);
    assert_eq!(status, "legacy_unproven");

    // Nenhum registro foi apagado ou reescrito no upgrade.
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM employee_professional_records")
        .fetch_one(&pool)
        .await
        .expect("count records after upgrade");
    assert_eq!(total, 5);

    // O append-only continua valendo depois do backfill.
    let update = sqlx::query("UPDATE employee_professional_records SET description = 'x'")
        .execute(&pool)
        .await;
    assert!(
        update.is_err(),
        "UPDATE deve continuar bloqueado após a 036"
    );

    // Leitura por escopo após o upgrade: a empresa A enxerga o seu
    // período comprovado; o registro sem origem comprovável fica
    // com a empresa atual (B); a empresa C não enxerga nada do
    // funcionário móvel.
    let repo = ProfessionalRecordRepository::new(&pool);
    let scoped_a = repo
        .list_records("inst-36", "comp-a36", "emp-movel")
        .await
        .expect("list scoped A after upgrade");
    assert_eq!(scoped_a.len(), 1);
    assert_eq!(scoped_a[0].id, "rec-antes");

    let scoped_b = repo
        .list_records("inst-36", "comp-b36", "emp-movel")
        .await
        .expect("list scoped B after upgrade");
    assert_eq!(scoped_b.len(), 2);
    assert!(scoped_b.iter().any(|r| r.id == "rec-depois"));
    assert!(scoped_b.iter().any(|r| r.id == "rec-segundo"));

    let scoped_c = repo
        .list_records("inst-36", "comp-c36", "emp-movel")
        .await
        .expect("list scoped C after upgrade");
    assert!(
        scoped_c.is_empty(),
        "terceira empresa enxergou legado alheio"
    );

    pool.close().await;
    cleanup_test_db(&path_str);
}
