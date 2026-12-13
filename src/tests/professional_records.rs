//! Testes de integração do currículo e prontuário profissional (issue #57).
//!
//! Cobrem os critérios de aceite: criação e versionamento do prontuário,
//! distinção entre evidência e declaração, isolamento entre empresas,
//! vínculo com a matrícula permanente (transferência de departamento
//! preserva o prontuário), guard anti-REPLACE/UPSERT do append-only,
//! semântica atual de transferência entre empresas e upgrade de banco
//! 001–012 + 024 → +028.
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

    // E o banco impõe a mesma regra mesmo fora do repositório.
    let raw = sqlx::query(
        "INSERT INTO employee_professional_records
            (id, employee_id, category, description, evidence_status, recorded_by)
         VALUES ('raw-1', ?, 'training', 'x', 'verified', ?)",
    )
    .bind(&employee_id)
    .bind(ACTOR)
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
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, record_id);
    assert_eq!(records[0].employee_id, "emp-up");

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
async fn test_prontuario_transferencia_entre_empresas_semantica_atual() {
    // Documentação executável da semântica ATUAL de transferência entre
    // empresas (finding F2 da auditoria da PR #120): o histórico
    // acompanha a matrícula — a empresa destino enxerga o prontuário
    // inteiro, inclusive registros anteriores à transferência, e a
    // empresa origem perde o acesso. A decisão de produto sobre essa
    // semântica deve ser registrada antes da PR de exposição; este teste
    // apenas fixa o comportamento de hoje, sem alterá-lo.
    let (db, path) = setup_test_db("transferencia_empresas").await;
    let (installation_id, company_a, _, _, employee_a) =
        setup_employee(&db, "Empresa Origem", "Funcionario Transferido").await;
    let (company_b, _, position_b) = setup_company(&db, &installation_id, "Empresa Destino").await;
    let (company_c, _, _) = setup_company(&db, &installation_id, "Empresa Terceira").await;

    let repo = ProfessionalRecordRepository::new(db.pool());

    repo.append_record(
        &installation_id,
        &company_a,
        &employee_a,
        ACTOR,
        NewProfessionalRecord::claimed("hiring", "Contratação na empresa origem"),
    )
    .await
    .expect("Failed to append hiring");

    repo.append_record(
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

    // Hoje o repositório recusa transferência entre empresas: o novo
    // cargo precisa pertencer à mesma empresa do funcionário.
    let refused = EmployeeRepository::new(db.pool())
        .change_position(&employee_a, &company_a, &position_b)
        .await;
    assert!(
        refused.is_err(),
        "transferência entre empresas pelo repositório deve ser recusada hoje"
    );

    // A mudança de empresa só é alcançável hoje por SQL direto (a
    // matrícula é a mesma; muda apenas o cargo). É esse caminho que
    // fixa a semântica do prontuário exercitada abaixo.
    sqlx::query("UPDATE employees SET position_id = ? WHERE id = ?")
        .bind(&position_b)
        .bind(&employee_a)
        .execute(db.pool())
        .await
        .expect("Failed to move employee to company B position");

    let moved = EmployeeRepository::new(db.pool())
        .find_by_id(&employee_a)
        .await
        .expect("Failed to reload moved employee");
    assert_eq!(moved.id, employee_a);
    assert_eq!(moved.position_id, position_b);

    // Semântica atual: o destino enxerga o histórico inteiro, inclusive
    // os registros feitos na empresa origem.
    let after_b = repo
        .list_records(&installation_id, &company_b, &employee_a)
        .await
        .expect("Failed to list from company B after transfer");
    assert_eq!(after_b.len(), 2);
    assert!(after_b.iter().all(|r| r.employee_id == employee_a));
    assert!(after_b.iter().any(|r| r.category == "hiring"));
    assert!(after_b.iter().any(|r| r.category == "training"));

    // A origem perde o acesso e a terceira empresa continua sem ver
    // nada: não há vazamento para quem não é dono atual da matrícula.
    let after_a = repo
        .list_records(&installation_id, &company_a, &employee_a)
        .await
        .expect("Failed to list from company A after transfer");
    assert!(
        after_a.is_empty(),
        "origem manteve acesso após a transferência"
    );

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

    // Escrita: a origem não grava mais; o destino grava no mesmo
    // prontuário, que segue vinculado à mesma matrícula.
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

    repo.append_record(
        &installation_id,
        &company_b,
        &employee_a,
        ACTOR,
        NewProfessionalRecord::claimed("transfer", "Transferido para a Empresa Destino"),
    )
    .await
    .expect("Failed to append transfer record from company B");

    let final_b = repo
        .list_records(&installation_id, &company_b, &employee_a)
        .await
        .expect("Failed to list final history from company B");
    assert_eq!(final_b.len(), 3);
    assert_eq!(final_b[0].category, "transfer");

    cleanup_test_db(&path);
}
