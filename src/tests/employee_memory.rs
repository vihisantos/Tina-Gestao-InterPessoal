//! Testes de integração da memória profissional individual e do
//! aprendizado supervisionado (issue #59).
//!
//! Cobrem os critérios de aceite: memória por funcionário com origem,
//! versão, escopo, aprovação e revogação; aprendizado candidato não
//! vira memória vigente até validação; dados privados nunca são
//! compartilhados automaticamente entre funcionários, empresas ou
//! instalações; transferência de departamento preserva a memória
//! (vínculo com a matrícula da migration 024); upgrade de banco
//! 001–012 + 024 → +029.
//!
//! Todos os testes usam bancos descartáveis em arquivos temporários.
//!
//! Executar com: cargo test employee_memory

use crate::core::memory::{MemoryCategory, MemorySourceKind, MemoryStatus, NewMemoryCandidate};
use crate::error::TinaError;
use crate::infra::{
    CompanyRepository, DepartmentRepository, EmployeeMemoryRepository, EmployeeRepository,
    InstallationRepository, PositionRepository,
};
use crate::Database;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const ACTOR: &str = "owner-memoria-test";
const REVIEWER: &str = "owner-memoria-test";

/// Helper para criar banco de teste único para cada teste.
async fn setup_test_db(test_name: &str) -> (Database, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();

    let path =
        std::env::temp_dir().join(format!("tina-memoria-test-{}-{}.db", test_name, timestamp));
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

/// Cria empresa, departamento e cargo dentro de uma instalação.
/// Retorna (company_id, department_id, position_id).
async fn setup_company(
    db: &Database,
    installation_id: &str,
    company_name: &str,
    dept_code: &str,
) -> (String, String, String) {
    let company = CompanyRepository::new(db.pool())
        .create(installation_id, company_name)
        .await
        .expect("Failed to create company");

    let dept = DepartmentRepository::new(db.pool())
        .create(&company.id, dept_code, "Departamento Memoria", None)
        .await
        .expect("Failed to create department");

    let position = PositionRepository::new(db.pool())
        .create(&dept.id, "Cargo Memoria", 2, 500, None)
        .await
        .expect("Failed to create position");

    (company.id, dept.id, position.id)
}

/// Cria instalação, empresa, departamento, cargo e um funcionário.
/// Retorna (installation_id, company_id, department_id, position_id, employee_id).
async fn setup_employee(
    db: &Database,
    company_name: &str,
    employee_name: &str,
) -> (String, String, String, String, String) {
    let installation = InstallationRepository::new(db.pool())
        .create("Memoria Test Installation", ACTOR)
        .await
        .expect("Failed to create installation");

    let (company_id, department_id, position_id) =
        setup_company(db, &installation.id, company_name, "DEPT-MEM").await;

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

fn candidate<'a>(content: &'a str) -> NewMemoryCandidate<'a> {
    NewMemoryCandidate::new(
        MemoryCategory::Procedure,
        content,
        MemorySourceKind::Chat,
        "chat-session-test-1",
    )
}

/// Candidata do caminho do proprietário: o registro manual só pode
/// declarar a origem do proprietário (F1 da auditoria da PR #141).
fn owner_candidate<'a>(content: &'a str) -> NewMemoryCandidate<'a> {
    NewMemoryCandidate::new(
        MemoryCategory::Procedure,
        content,
        MemorySourceKind::Owner,
        "observacao:teste-proprietario",
    )
}

#[tokio::test]
async fn test_memoria_candidata_aprovacao_e_leitura_vigente() {
    let (db, path) = setup_test_db("aprovacao").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());

    let memory_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Cliente prefere relatorio semanal as segundas")
                .with_source_context("conversa de onboarding"),
        )
        .await
        .expect("Failed to propose candidate");

    // Candidata ainda nao e memoria vigente: nao aparece na leitura
    // corrente, mas aguarda na fila de revisao.
    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list current memories");
    assert!(current.is_empty(), "candidata nao pode ser memoria vigente");

    let pending = repo
        .list_pending_review(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list pending memories");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, memory_id);
    assert_eq!(pending[0].status, MemoryStatus::Candidate);
    assert_eq!(pending[0].source_kind, MemorySourceKind::Chat);
    assert_eq!(pending[0].source_ref, "chat-session-test-1");
    assert_eq!(pending[0].created_by, ACTOR);
    assert_eq!(pending[0].version, 1);

    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        REVIEWER,
        Some("confirmado com o cliente"),
    )
    .await
    .expect("Failed to approve memory");

    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list current memories");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, memory_id);
    assert_eq!(current[0].status, MemoryStatus::Approved);
    assert!(current[0].status.is_current());
    assert_eq!(current[0].reviewed_by.as_deref(), Some(REVIEWER));
    assert!(current[0].reviewed_at.is_some());
    assert_eq!(
        current[0].review_note.as_deref(),
        Some("confirmado com o cliente")
    );

    // Aprovada sai da fila de revisao; revisar de novo e rejeitado.
    let pending = repo
        .list_pending_review(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list pending memories");
    assert!(pending.is_empty());
    assert!(repo
        .approve(
            &installation_id,
            &company_id,
            &employee_id,
            &memory_id,
            REVIEWER,
            None,
        )
        .await
        .is_err());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_rejeitada_nunca_vigente() {
    let (db, path) = setup_test_db("rejeicao").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());
    let memory_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Aprendizado duvidoso sem confirmacao"),
        )
        .await
        .expect("Failed to propose candidate");

    repo.reject(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        REVIEWER,
        Some("sem evidencia suficiente"),
    )
    .await
    .expect("Failed to reject memory");

    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list current memories");
    assert!(current.is_empty(), "rejeitada nunca pode ser vigente");

    // O historico preserva a rejeicao com revisor e motivo da revisao.
    let history = repo
        .list_history(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, MemoryStatus::Rejected);
    assert_eq!(history[0].reviewed_by.as_deref(), Some(REVIEWER));
    assert_eq!(
        history[0].review_note.as_deref(),
        Some("sem evidencia suficiente")
    );

    // Rejeitada e estado final: nao pode ser aprovada depois.
    assert!(repo
        .approve(
            &installation_id,
            &company_id,
            &employee_id,
            &memory_id,
            REVIEWER,
            None,
        )
        .await
        .is_err());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_isolamento_funcionarios_empresas_instalacoes() {
    let (db, path) = setup_test_db("isolamento").await;
    let (installation_id, company_id, _, position_id, employee_a) =
        setup_employee(&db, "Empresa A", "Funcionaria A").await;

    // Segundo funcionario na mesma empresa.
    let employee_b = EmployeeRepository::new(db.pool())
        .create(&position_id, "Funcionario B", None, None)
        .await
        .expect("Failed to create employee B");

    // Segunda empresa na mesma instalacao.
    let (company2_id, _, position2_id) =
        setup_company(&db, &installation_id, "Empresa B", "DEPT-MEM2").await;
    let employee_c = EmployeeRepository::new(db.pool())
        .create(&position2_id, "Funcionaria C", None, None)
        .await
        .expect("Failed to create employee C");

    // Segunda instalacao com sua propria empresa e funcionario.
    let installation2 = InstallationRepository::new(db.pool())
        .create("Memoria Test Installation 2", "owner-memoria-test-2")
        .await
        .expect("Failed to create installation 2");
    let (company3_id, _, position3_id) =
        setup_company(&db, &installation2.id, "Empresa C", "DEPT-MEM3").await;
    let employee_d = EmployeeRepository::new(db.pool())
        .create(&position3_id, "Funcionario D", None, None)
        .await
        .expect("Failed to create employee D");

    let repo = EmployeeMemoryRepository::new(db.pool());
    let memory_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_a,
            ACTOR,
            candidate("Dado privado da funcionaria A"),
        )
        .await
        .expect("Failed to propose candidate");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_a,
        &memory_id,
        REVIEWER,
        None,
    )
    .await
    .expect("Failed to approve memory");

    // Outro funcionario da mesma empresa: nada vaza.
    assert!(repo
        .list_current(&installation_id, &company_id, &employee_b.id)
        .await
        .expect("list B")
        .is_empty());
    assert!(repo
        .get(&installation_id, &company_id, &employee_b.id, &memory_id)
        .await
        .expect("get B")
        .is_none());

    // Outra empresa da mesma instalacao: nada vaza.
    assert!(repo
        .list_current(&installation_id, &company2_id, &employee_c.id)
        .await
        .expect("list C")
        .is_empty());
    assert!(repo
        .list_history(&installation_id, &company2_id, &employee_a)
        .await
        .expect("history wrong company")
        .is_empty());

    // Outra instalacao: nada vaza, nem lendo nem escrevendo.
    assert!(repo
        .list_current(&installation2.id, &company3_id, &employee_d.id)
        .await
        .expect("list D")
        .is_empty());
    assert!(repo
        .list_current(&installation2.id, &company_id, &employee_a)
        .await
        .expect("list wrong installation")
        .is_empty());
    assert!(repo
        .propose_candidate(
            &installation2.id,
            &company_id,
            &employee_a,
            ACTOR,
            candidate("Tentativa cross-installation"),
        )
        .await
        .is_err());

    // Escrita cruzada: aprovar/revogar a memoria de A no escopo de B
    // falha sem alterar o estado.
    let candidate_b = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_a,
            ACTOR,
            candidate("Segunda memoria de A"),
        )
        .await
        .expect("Failed to propose second candidate");
    assert!(repo
        .approve(
            &installation_id,
            &company_id,
            &employee_b.id,
            &candidate_b,
            REVIEWER,
            None,
        )
        .await
        .is_err());
    assert!(repo
        .revoke(
            &installation_id,
            &company_id,
            &employee_b.id,
            &memory_id,
            ACTOR,
            "tentativa indevida",
        )
        .await
        .is_err());

    // A memoria de A continua vigente e intacta.
    let current_a = repo
        .list_current(&installation_id, &company_id, &employee_a)
        .await
        .expect("list A");
    assert_eq!(current_a.len(), 1);
    assert_eq!(current_a[0].id, memory_id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_revogacao_preserva_historico() {
    let (db, path) = setup_test_db("revogacao").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());
    let memory_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Procedimento antigo de fechamento"),
        )
        .await
        .expect("Failed to propose candidate");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        REVIEWER,
        None,
    )
    .await
    .expect("Failed to approve memory");

    // Revogacao sem motivo e rejeitada.
    assert!(repo
        .revoke(
            &installation_id,
            &company_id,
            &employee_id,
            &memory_id,
            ACTOR,
            "  ",
        )
        .await
        .is_err());

    repo.revoke(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        ACTOR,
        "procedimento substituido pela nova politica",
    )
    .await
    .expect("Failed to revoke memory");

    // Revogada sai da leitura corrente...
    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list current memories");
    assert!(
        current.is_empty(),
        "revogada nao pode ser lida como vigente"
    );

    // ...mas o historico auditavel permanece integral.
    let history = repo
        .list_history(&installation_id, &company_id, &employee_id)
        .await
        .expect("Failed to list history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, MemoryStatus::Revoked);
    assert_eq!(history[0].revoked_by.as_deref(), Some(ACTOR));
    assert!(history[0].revoked_at.is_some());
    assert_eq!(
        history[0].revocation_reason.as_deref(),
        Some("procedimento substituido pela nova politica")
    );
    assert_eq!(history[0].content, "Procedimento antigo de fechamento");

    // Revogar de novo falha; candidata nao pode ser revogada.
    assert!(repo
        .revoke(
            &installation_id,
            &company_id,
            &employee_id,
            &memory_id,
            ACTOR,
            "de novo",
        )
        .await
        .is_err());
    let pending_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Candidata qualquer"),
        )
        .await
        .expect("Failed to propose candidate");
    assert!(repo
        .revoke(
            &installation_id,
            &company_id,
            &employee_id,
            &pending_id,
            ACTOR,
            "cedo demais",
        )
        .await
        .is_err());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_proveniencia_obrigatoria() {
    let (db, path) = setup_test_db("proveniencia").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());

    // Sem referencia a origem: rejeitado no repositorio.
    let sem_origem = NewMemoryCandidate::new(
        MemoryCategory::Context,
        "conteudo sem origem",
        MemorySourceKind::Chat,
        "",
    );
    assert!(repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            sem_origem
        )
        .await
        .is_err());

    // Conteudo vazio: rejeitado.
    let sem_conteudo = NewMemoryCandidate::new(
        MemoryCategory::Context,
        "   ",
        MemorySourceKind::Owner,
        "manual:owner",
    );
    assert!(repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            sem_conteudo,
        )
        .await
        .is_err());

    // Sem ator autenticado: rejeitado.
    assert!(repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            "",
            candidate("conteudo valido"),
        )
        .await
        .is_err());

    // O banco tambem rejeita escrita direta sem proveniencia...
    let raw_sem_origem = sqlx::query(
        "INSERT INTO employee_memory_entries \
         (id, employee_id, installation_id, company_id, category, content, \
          source_kind, source_ref, created_by) \
         VALUES ('raw-1', ?, ?, ?, 'context', 'x', 'chat', '', 'ator')",
    )
    .bind(&employee_id)
    .bind(&installation_id)
    .bind(&company_id)
    .execute(db.pool())
    .await;
    assert!(
        raw_sem_origem.is_err(),
        "CHECK de proveniencia deve bloquear"
    );

    // ...e memoria nascendo aprovada sem revisao.
    let raw_aprovada = sqlx::query(
        "INSERT INTO employee_memory_entries \
         (id, employee_id, installation_id, company_id, category, content, \
          source_kind, source_ref, status, created_by, reviewed_by, reviewed_at) \
         VALUES ('raw-2', ?, ?, ?, 'context', 'x', 'chat', 'ref', 'approved', \
                 'ator', 'revisor', datetime('now'))",
    )
    .bind(&employee_id)
    .bind(&installation_id)
    .bind(&company_id)
    .execute(db.pool())
    .await;
    assert!(
        raw_aprovada.is_err(),
        "entrada deve nascer candidata, nunca aprovada"
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_imutabilidade_e_transicoes() {
    let (db, path) = setup_test_db("imutabilidade").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());
    let memory_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Conteudo original imutavel"),
        )
        .await
        .expect("Failed to propose candidate");

    // Editar conteudo/proveniencia direto no banco: bloqueado.
    assert!(
        sqlx::query("UPDATE employee_memory_entries SET content = 'adulterado' WHERE id = ?")
            .bind(&memory_id)
            .execute(db.pool())
            .await
            .is_err()
    );
    assert!(
        sqlx::query("UPDATE employee_memory_entries SET source_ref = 'outra' WHERE id = ?")
            .bind(&memory_id)
            .execute(db.pool())
            .await
            .is_err()
    );

    // Apagar historico: bloqueado.
    assert!(
        sqlx::query("DELETE FROM employee_memory_entries WHERE id = ?")
            .bind(&memory_id)
            .execute(db.pool())
            .await
            .is_err()
    );

    // Transicao invalida candidata -> revogada: bloqueada.
    assert!(sqlx::query(
        "UPDATE employee_memory_entries SET status = 'revoked', revoked_by = 'x', \
         revoked_at = datetime('now'), revocation_reason = 'y' WHERE id = ?",
    )
    .bind(&memory_id)
    .execute(db.pool())
    .await
    .is_err());

    // Aprovar sem revisor: bloqueado.
    assert!(
        sqlx::query("UPDATE employee_memory_entries SET status = 'approved' WHERE id = ?")
            .bind(&memory_id)
            .execute(db.pool())
            .await
            .is_err()
    );

    // INSERT OR REPLACE sobre o mesmo id: bloqueado (padrao 024).
    assert!(sqlx::query(
        "INSERT OR REPLACE INTO employee_memory_entries \
         (id, employee_id, installation_id, company_id, category, content, \
          source_kind, source_ref, created_by) \
         VALUES (?, ?, ?, ?, 'context', 'substituido', 'chat', 'ref', 'ator')",
    )
    .bind(&memory_id)
    .bind(&employee_id)
    .bind(&installation_id)
    .bind(&company_id)
    .execute(db.pool())
    .await
    .is_err());

    // A entrada original permanece intacta e candidata.
    let entry = repo
        .get(&installation_id, &company_id, &employee_id, &memory_id)
        .await
        .expect("get memory")
        .expect("memory should exist");
    assert_eq!(entry.content, "Conteudo original imutavel");
    assert_eq!(entry.status, MemoryStatus::Candidate);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_versionamento_correcao() {
    let (db, path) = setup_test_db("versionamento").await;
    let (installation_id, company_id, _, position_id, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());
    let v1 = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Prazo de entrega: 5 dias"),
        )
        .await
        .expect("Failed to propose v1");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &v1,
        REVIEWER,
        None,
    )
    .await
    .expect("Failed to approve v1");

    // Correcao nasce candidata: v1 continua vigente ate a aprovacao.
    let v2 = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Prazo de entrega: 3 dias").superseding(&v1),
        )
        .await
        .expect("Failed to propose v2");

    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v1, "v1 segue vigente ate v2 ser aprovada");

    // Segunda sucessora viva para a mesma versao: rejeitada.
    assert!(repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Prazo de entrega: 2 dias").superseding(&v1),
        )
        .await
        .is_err());

    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &v2,
        REVIEWER,
        Some("novo acordo com fornecedor"),
    )
    .await
    .expect("Failed to approve v2");

    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v2);
    assert_eq!(current[0].version, 2);
    assert_eq!(current[0].supersedes_id.as_deref(), Some(v1.as_str()));

    let history = repo
        .list_history(&installation_id, &company_id, &employee_id)
        .await
        .expect("list history");
    assert_eq!(history.len(), 2);
    let old = history.iter().find(|e| e.id == v1).expect("v1 in history");
    assert_eq!(old.status, MemoryStatus::Superseded);
    assert_eq!(old.superseded_by.as_deref(), Some(v2.as_str()));
    assert_eq!(old.content, "Prazo de entrega: 5 dias");

    // Corrigir memoria de outro funcionario: rejeitado.
    let other = EmployeeRepository::new(db.pool())
        .create(&position_id, "Outro Funcionario", None, None)
        .await
        .expect("Failed to create other employee");
    assert!(repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &other.id,
            ACTOR,
            candidate("Correcao cruzada indevida").superseding(&v2),
        )
        .await
        .is_err());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_transferencia_departamento_preserva() {
    let (db, path) = setup_test_db("transferencia").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());
    let memory_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Memoria que acompanha a matricula"),
        )
        .await
        .expect("Failed to propose candidate");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        REVIEWER,
        None,
    )
    .await
    .expect("Failed to approve memory");

    // Novo departamento e cargo na mesma empresa; transferencia real
    // pelo servico de movimentacao (historico de atribuicao incluido).
    let dept2 = DepartmentRepository::new(db.pool())
        .create(&company_id, "DEPT-NOVO", "Departamento Novo", None)
        .await
        .expect("Failed to create department 2");
    let position2 = PositionRepository::new(db.pool())
        .create(&dept2.id, "Cargo Novo", 3, 600, None)
        .await
        .expect("Failed to create position 2");

    EmployeeRepository::new(db.pool())
        .change_position(&employee_id, &company_id, &position2.id)
        .await
        .expect("Failed to transfer employee");

    // A matricula e a mesma e a memoria vigente acompanha a
    // funcionaria no novo departamento.
    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("list current after transfer");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, memory_id);
    assert_eq!(current[0].employee_id, employee_id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_auditoria_organizacional() {
    let (db, path) = setup_test_db("auditoria").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());
    let secret_content = "conteudo confidencial que nao vai para auditoria";
    let memory_id = repo
        .propose_candidate_as_owner(
            &installation_id,
            ACTOR,
            &company_id,
            &employee_id,
            owner_candidate(secret_content),
        )
        .await
        .expect("Failed to propose as owner");
    repo.approve_as_owner(
        &installation_id,
        ACTOR,
        &company_id,
        &employee_id,
        &memory_id,
        None,
    )
    .await
    .expect("Failed to approve as owner");
    repo.revoke_as_owner(
        &installation_id,
        ACTOR,
        &company_id,
        &employee_id,
        &memory_id,
        "motivo registrado",
    )
    .await
    .expect("Failed to revoke as owner");

    let events: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT action, actor_id, metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee_memory' AND entity_id = ? ORDER BY rowid ASC",
    )
    .bind(&memory_id)
    .fetch_all(db.pool())
    .await
    .expect("Failed to read audit events");

    let actions: Vec<&str> = events.iter().map(|(a, _, _)| a.as_str()).collect();
    assert_eq!(
        actions,
        vec![
            "memory_candidate_created",
            "memory_approved",
            "memory_revoked"
        ]
    );
    for (_, actor_id, metadata) in &events {
        assert_eq!(actor_id.as_deref(), Some(ACTOR));
        assert!(
            !metadata.contains(secret_content),
            "conteudo da memoria nunca vai para os metadados de auditoria"
        );
    }

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_fluxo_proprietario_tina_app() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-memoria-app-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "memoria-app-install", ACTOR)
        .await
        .expect("Failed to initialize app");

    // Sessao bloqueada: escrita negada e registrada na auditoria.
    let locked = app
        .owner_propose_employee_memory("funcionario-inexistente", owner_candidate("x"))
        .await;
    assert!(locked.is_err());

    app.unlock_owner_for_test().expect("unlock for test");

    let company = app
        .owner_create_company("Empresa App Memoria")
        .await
        .expect("create company");
    let department = app
        .owner_create_department(&company.id, "DEPT-APP", "Departamento App", None)
        .await
        .expect("create department");
    let position = app
        .owner_create_position(&department.id, "Cargo App", 2, 500, None)
        .await
        .expect("create position");
    let employee = app
        .owner_create_employee(&position.id, "Funcionaria App", None, None)
        .await
        .expect("create employee");

    let memory_id = app
        .owner_propose_employee_memory(
            &employee.id,
            owner_candidate("Aprendizado via fluxo do proprietario"),
        )
        .await
        .expect("propose memory");

    // Antes da aprovacao, nao e memoria vigente.
    assert!(app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current")
        .is_empty());
    assert_eq!(
        app.owner_list_pending_employee_memories(&employee.id)
            .await
            .expect("list pending")
            .len(),
        1
    );

    app.owner_approve_employee_memory(&employee.id, &memory_id, None)
        .await
        .expect("approve memory");
    let current = app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, memory_id);

    app.owner_revoke_employee_memory(&employee.id, &memory_id, "revogada no teste")
        .await
        .expect("revoke memory");
    assert!(app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current after revoke")
        .is_empty());
    let history = app
        .owner_employee_memory_history(&employee.id)
        .await
        .expect("history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, MemoryStatus::Revoked);

    // A tentativa com sessao bloqueada ficou registrada como negada.
    let denied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'employee_memory' AND outcome = 'denied'",
    )
    .fetch_one(app.database().pool())
    .await
    .expect("count denied events");
    assert_eq!(denied, 1);

    drop(app);
    cleanup_test_db(&path_str);
}

/// Fluxo de uso completo no nível `TinaApp` (o mesmo caminho dos
/// commands IPC da tela de memória): propor → pendente (não vigente)
/// → aprovar → vigente → propor correção → aprovar → versão antiga
/// substituída → revogar com motivo → sai das vigentes e permanece
/// no histórico; e o caminho da rejeição.
#[tokio::test]
async fn test_memoria_fluxo_de_uso_completo_tina_app() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-memoria-uso-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "memoria-uso-install", ACTOR)
        .await
        .expect("Failed to initialize app");
    app.unlock_owner_for_test().expect("unlock for test");

    let company = app
        .owner_create_company("Empresa Uso Memoria")
        .await
        .expect("create company");
    let department = app
        .owner_create_department(&company.id, "DEPT-USO", "Departamento Uso", None)
        .await
        .expect("create department");
    let position = app
        .owner_create_position(&department.id, "Cargo Uso", 2, 500, None)
        .await
        .expect("create position");
    let employee = app
        .owner_create_employee(&position.id, "Funcionaria Uso", None, None)
        .await
        .expect("create employee");

    // Propor: nasce candidata, aguardando revisão, fora das vigentes.
    let v1 = app
        .owner_propose_employee_memory(
            &employee.id,
            NewMemoryCandidate::new(
                MemoryCategory::Procedure,
                "Prazo de entrega: 5 dias",
                MemorySourceKind::Owner,
                "observacao:reuniao",
            ),
        )
        .await
        .expect("propose v1");
    assert!(app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current")
        .is_empty());
    let pending = app
        .owner_list_pending_employee_memories(&employee.id)
        .await
        .expect("list pending");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, v1);
    assert_eq!(pending[0].status, MemoryStatus::Candidate);

    // Aprovar: vira memória vigente e sai da fila de revisão.
    app.owner_approve_employee_memory(&employee.id, &v1, Some("confirmado"))
        .await
        .expect("approve v1");
    let current = app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v1);
    assert!(app
        .owner_list_pending_employee_memories(&employee.id)
        .await
        .expect("list pending")
        .is_empty());

    // Correção: nasce candidata; a v1 continua vigente até a aprovação.
    let v2 = app
        .owner_propose_employee_memory(
            &employee.id,
            NewMemoryCandidate::new(
                MemoryCategory::Procedure,
                "Prazo de entrega: 3 dias",
                MemorySourceKind::Owner,
                "observacao:novo-acordo",
            )
            .superseding(&v1),
        )
        .await
        .expect("propose v2");
    let current = app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(
        current[0].id, v1,
        "v1 segue vigente até a correção ser aprovada"
    );

    // Aprovar a correção: v2 vigente, v1 substituída no histórico.
    app.owner_approve_employee_memory(&employee.id, &v2, None)
        .await
        .expect("approve v2");
    let current = app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v2);
    assert_eq!(current[0].version, 2);
    let history = app
        .owner_employee_memory_history(&employee.id)
        .await
        .expect("history");
    assert_eq!(history.len(), 2);
    let old = history
        .iter()
        .find(|entry| entry.id == v1)
        .expect("v1 in history");
    assert_eq!(old.status, MemoryStatus::Superseded);
    assert_eq!(old.superseded_by.as_deref(), Some(v2.as_str()));

    // Rejeição: candidata rejeitada nunca vira vigente e fica no histórico.
    let rejected = app
        .owner_propose_employee_memory(
            &employee.id,
            NewMemoryCandidate::new(
                MemoryCategory::Context,
                "Aprendizado sem confirmação",
                MemorySourceKind::Owner,
                "observacao:duvida",
            ),
        )
        .await
        .expect("propose rejected candidate");
    app.owner_reject_employee_memory(&employee.id, &rejected, Some("sem evidência"))
        .await
        .expect("reject candidate");
    let current = app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v2, "rejeitada não entra nas vigentes");

    // Revogar sem motivo é rejeitado; com motivo, sai das vigentes
    // e permanece no histórico com o motivo registrado.
    assert!(app
        .owner_revoke_employee_memory(&employee.id, &v2, "   ")
        .await
        .is_err());
    app.owner_revoke_employee_memory(&employee.id, &v2, "prazo mudou de novo")
        .await
        .expect("revoke v2");
    assert!(app
        .owner_list_employee_memories(&employee.id)
        .await
        .expect("list current after revoke")
        .is_empty());

    let history = app
        .owner_employee_memory_history(&employee.id)
        .await
        .expect("history");
    assert_eq!(history.len(), 3);
    let revoked = history
        .iter()
        .find(|entry| entry.id == v2)
        .expect("v2 in history");
    assert_eq!(revoked.status, MemoryStatus::Revoked);
    assert_eq!(
        revoked.revocation_reason.as_deref(),
        Some("prazo mudou de novo")
    );
    let rejected_entry = history
        .iter()
        .find(|entry| entry.id == rejected)
        .expect("rejected in history");
    assert_eq!(rejected_entry.status, MemoryStatus::Rejected);
    assert_eq!(rejected_entry.review_note.as_deref(), Some("sem evidência"));

    drop(app);
    cleanup_test_db(&path_str);
}

#[tokio::test]
async fn test_memoria_upgrade_de_banco_001_012_024_027_para_029() {
    // Banco descartavel simulando uma instalacao existente na main
    // atual (migrations 001-012 + 024 + 027), depois atualizado com a
    // 029 (journal final [1..12, 24, 27, 29]).
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-memoria-upgrade-{timestamp}.db"));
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
        include_str!("../../migration/027_employee_permissoes.sql"),
    ];
    for sql in legacy_migrations {
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("Failed to apply legacy migration");
    }

    // Organizacao e funcionario pre-existentes no banco legado.
    sqlx::raw_sql(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) VALUES ('inst-up', 'Instalacao Legada', 'C:/tina-upgrade-test', '1.0.0', 'owner-up'); \
         INSERT INTO companies (id, installation_id, name) VALUES ('comp-up', 'inst-up', 'Empresa Legada'); \
         INSERT INTO departments (id, company_id, code, name) VALUES ('dept-up', 'comp-up', 'LEG', 'Departamento Legado'); \
         INSERT INTO positions (id, department_id, name, level, authority_level) VALUES ('pos-up', 'dept-up', 'Cargo Legado', 1, 10); \
         INSERT INTO employees (id, position_id, name, model_config) VALUES ('emp-up', 'pos-up', 'Funcionario Legado', 'nvidia/test');",
    )
    .execute(&pool)
    .await
    .expect("Failed to seed legacy organization");

    // Upgrade: aplica a 029 sobre o banco legado.
    sqlx::raw_sql(include_str!("../../migration/029_employee_memoria.sql"))
        .execute(&pool)
        .await
        .expect("Failed to apply migration 029");

    // Reaplicacao manual e segura (idempotente).
    sqlx::raw_sql(include_str!("../../migration/029_employee_memoria.sql"))
        .execute(&pool)
        .await
        .expect("Migration 029 should be idempotent");

    // O funcionario legado ganha memoria vinculada a sua matricula.
    let repo = EmployeeMemoryRepository::new(&pool);
    let memory_id = repo
        .propose_candidate(
            "inst-up",
            "comp-up",
            "emp-up",
            ACTOR,
            candidate("Memoria registrada apos upgrade"),
        )
        .await
        .expect("Failed to propose memory after upgrade");
    repo.approve("inst-up", "comp-up", "emp-up", &memory_id, REVIEWER, None)
        .await
        .expect("Failed to approve memory after upgrade");

    let current = repo
        .list_current("inst-up", "comp-up", "emp-up")
        .await
        .expect("Failed to list memories after upgrade");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, memory_id);
    assert_eq!(current[0].employee_id, "emp-up");

    // Correcao apos o upgrade: a supersessao bidirecional da 029 vale
    // tambem no banco atualizado (aprovar a correcao substitui a v1).
    let v2 = repo
        .propose_candidate(
            "inst-up",
            "comp-up",
            "emp-up",
            ACTOR,
            candidate("Memoria corrigida apos upgrade").superseding(&memory_id),
        )
        .await
        .expect("Failed to propose correction after upgrade");
    repo.approve("inst-up", "comp-up", "emp-up", &v2, REVIEWER, None)
        .await
        .expect("Failed to approve correction after upgrade");
    let current = repo
        .list_current("inst-up", "comp-up", "emp-up")
        .await
        .expect("Failed to list memories after correction");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v2);

    // A identidade permanente da 024 continua protegida apos o upgrade.
    let delete_identity = sqlx::query("DELETE FROM employees WHERE id = 'emp-up'")
        .execute(&pool)
        .await;
    assert!(
        delete_identity.is_err(),
        "identidade permanente deve continuar protegida apos o upgrade"
    );

    pool.close().await;
    cleanup_test_db(&path_str);
}

// ============================================================================
// SONDAS P1–P12 da auditoria da PR #125 (F1–F4 + itens menores F5–F7):
// invariantes impostos no banco, não apenas no repositório. Todas as
// sondas usam SQL direto sobre banco descartável.
// ============================================================================

/// P4/F1: aprovar uma correção por SQL direto, sem substituir a
/// antecessora, é abortado no banco — nunca existem duas vigentes da
/// mesma cadeia. O caminho do repositório (substituir e depois aprovar,
/// na mesma transação) continua funcionando.
#[tokio::test]
async fn test_memoria_sql_direto_nao_gera_duas_vigentes() {
    let (db, path) = setup_test_db("sonda-p4").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;
    let repo = EmployeeMemoryRepository::new(db.pool());

    let v1 = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Versao um vigente"),
        )
        .await
        .expect("propose v1");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &v1,
        REVIEWER,
        None,
    )
    .await
    .expect("approve v1");
    let v2 = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Versao dois corrigida").superseding(&v1),
        )
        .await
        .expect("propose v2");

    // SQL direto aprova a correção sem tocar a antecessora: aborta.
    assert!(sqlx::query(
        "UPDATE employee_memory_entries SET status = 'approved', \
         reviewed_by = 'revisor-sql', reviewed_at = datetime('now') WHERE id = ?",
    )
    .bind(&v2)
    .execute(db.pool())
    .await
    .is_err());

    // Só a v1 está vigente; a v2 segue candidata.
    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v1);

    // O repositório aprova substituindo atomicamente: só a v2 vigente.
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &v2,
        REVIEWER,
        None,
    )
    .await
    .expect("approve v2 via repo");
    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("list current after repo approve");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, v2);
    let old = repo
        .get(&installation_id, &company_id, &employee_id, &v1)
        .await
        .expect("get v1")
        .expect("v1 exists");
    assert_eq!(old.status, MemoryStatus::Superseded);
    assert_eq!(old.superseded_by.as_deref(), Some(v2.as_str()));

    cleanup_test_db(&path);
}

/// P5/F2: `superseded` só aceita sucessora válida da mesma linhagem —
/// candidata qualquer, rejeitada, de outro funcionário, aprovada sem
/// vínculo ou a própria entrada abortam; a sucessora verdadeira passa.
#[tokio::test]
async fn test_memoria_superseded_exige_sucessora_valida() {
    let (db, path) = setup_test_db("sonda-p5").await;
    let (installation_id, company_id, _, position_id, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;
    let repo = EmployeeMemoryRepository::new(db.pool());

    let vigente = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Memoria vigente alvo"),
        )
        .await
        .expect("propose vigente");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &vigente,
        REVIEWER,
        None,
    )
    .await
    .expect("approve vigente");

    // Sucessora candidata sem vínculo de linhagem.
    let solta = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Candidata sem vinculo"),
        )
        .await
        .expect("propose solta");
    // Sucessora rejeitada.
    let rejeitada = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Candidata rejeitada"),
        )
        .await
        .expect("propose rejeitada");
    repo.reject(
        &installation_id,
        &company_id,
        &employee_id,
        &rejeitada,
        REVIEWER,
        None,
    )
    .await
    .expect("reject rejeitada");
    // Sucessora de outro funcionário.
    let outro = EmployeeRepository::new(db.pool())
        .create(&position_id, "Outro Funcionario", None, None)
        .await
        .expect("create other employee");
    let alheia = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &outro.id,
            ACTOR,
            candidate("Memoria de outro funcionario"),
        )
        .await
        .expect("propose alheia");
    repo.approve(
        &installation_id,
        &company_id,
        &outro.id,
        &alheia,
        REVIEWER,
        None,
    )
    .await
    .expect("approve alheia");

    for invalida in [&solta, &rejeitada, &alheia, &vigente] {
        assert!(
            sqlx::query(
                "UPDATE employee_memory_entries SET status = 'superseded', \
                 superseded_by = ? WHERE id = ?",
            )
            .bind(invalida)
            .bind(&vigente)
            .execute(db.pool())
            .await
            .is_err(),
            "superseded_by invalido deve abortar: {invalida}"
        );
    }
    // Sucessora inexistente: FK/trigger aborta.
    assert!(sqlx::query(
        "UPDATE employee_memory_entries SET status = 'superseded', \
         superseded_by = 'nao-existe' WHERE id = ?",
    )
    .bind(&vigente)
    .execute(db.pool())
    .await
    .is_err());

    // A vigente continua vigente após todas as tentativas.
    let entry = repo
        .get(&installation_id, &company_id, &employee_id, &vigente)
        .await
        .expect("get vigente")
        .expect("vigente exists");
    assert_eq!(entry.status, MemoryStatus::Approved);
    assert!(entry.superseded_by.is_none());

    // Sucessora verdadeira (correção candidata da mesma linhagem): passa.
    let correcao = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Correcao verdadeira").superseding(&vigente),
        )
        .await
        .expect("propose correcao");
    sqlx::query(
        "UPDATE employee_memory_entries SET status = 'superseded', \
         superseded_by = ? WHERE id = ?",
    )
    .bind(&correcao)
    .bind(&vigente)
    .execute(db.pool())
    .await
    .expect("supersede valido deve passar");

    // R1: rejeitar a sucessora já designada mataria a cadeia (antecessora
    // 'superseded' apontando para uma rejeitada, sem recuperação). O banco
    // barra a rejeição — via repositório e via SQL direto — e o caminho
    // auditável (aprovar) continua aberto.
    assert!(repo
        .reject(
            &installation_id,
            &company_id,
            &employee_id,
            &correcao,
            REVIEWER,
            Some("nao deveria rejeitar sucessora designada"),
        )
        .await
        .is_err());
    assert!(sqlx::query(
        "UPDATE employee_memory_entries SET status = 'rejected', \
         reviewed_by = 'revisor', reviewed_at = '2026-12-13T00:00:00Z' WHERE id = ?",
    )
    .bind(&correcao)
    .execute(db.pool())
    .await
    .is_err());
    // Aprovar a sucessora designada continua possível (o serviço aprova
    // substituindo na mesma transação; aqui a substituição já foi feita
    // por SQL, então a aprovação também vai por SQL).
    sqlx::query(
        "UPDATE employee_memory_entries SET status = 'approved', \
         reviewed_by = 'revisor', reviewed_at = '2026-12-13T00:00:00Z' WHERE id = ?",
    )
    .bind(&correcao)
    .execute(db.pool())
    .await
    .expect("aprovar sucessora designada deve passar");
    let current = repo
        .list_current(&installation_id, &company_id, &employee_id)
        .await
        .expect("list current");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, correcao);

    cleanup_test_db(&path);
}

/// P6/F3+F4: autoria de decisão vazia (whitespace ASCII e Unicode) é
/// rejeitada no banco; candidata não nasce com campos de decisão
/// pré-preenchidos; depois das tentativas, o repositório decide normal.
#[tokio::test]
async fn test_memoria_decisao_sem_autoria_vazia_nem_prepreenchida() {
    let (db, path) = setup_test_db("sonda-p6").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;
    let repo = EmployeeMemoryRepository::new(db.pool());

    let memory_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Alvo das sondas de autoria"),
        )
        .await
        .expect("propose");

    // reviewed_by só com whitespace (espaços, tab/newline, NBSP,
    // espaço ideográfico) e com preenchimento nas bordas: aborta.
    for vazio in ["   ", "\t\n", "\u{a0}", "\u{3000}\u{2003}", " revisor "] {
        assert!(
            sqlx::query(
                "UPDATE employee_memory_entries SET status = 'approved', \
                 reviewed_by = ?, reviewed_at = datetime('now') WHERE id = ?",
            )
            .bind(vazio)
            .bind(&memory_id)
            .execute(db.pool())
            .await
            .is_err(),
            "reviewed_by invalido deve abortar: {vazio:?}"
        );
    }
    // reviewed_at vazio: aborta.
    assert!(sqlx::query(
        "UPDATE employee_memory_entries SET status = 'approved', \
         reviewed_by = 'revisor', reviewed_at = '  ' WHERE id = ?",
    )
    .bind(&memory_id)
    .execute(db.pool())
    .await
    .is_err());

    // O repositório aprova normalmente depois das tentativas.
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        REVIEWER,
        None,
    )
    .await
    .expect("approve via repo after probes");

    // revoked_by só com whitespace: aborta; revogação válida passa.
    assert!(sqlx::query(
        "UPDATE employee_memory_entries SET status = 'revoked', \
         revoked_by = char(9, 160), revoked_at = datetime('now'), \
         revocation_reason = 'motivo' WHERE id = ?",
    )
    .bind(&memory_id)
    .execute(db.pool())
    .await
    .is_err());
    repo.revoke(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        REVIEWER,
        "motivo valido",
    )
    .await
    .expect("revoke via repo after probes");

    // F4: candidata com qualquer campo de decisão pré-preenchido aborta.
    let prefill_columns = [
        ("reviewed_by", "'forjado'"),
        ("reviewed_at", "datetime('now')"),
        ("review_note", "'nota forjada'"),
        ("revoked_by", "'forjado'"),
        ("revoked_at", "datetime('now')"),
        ("revocation_reason", "'motivo forjado'"),
    ];
    for (i, (column, value)) in prefill_columns.iter().enumerate() {
        let sql = format!(
            "INSERT INTO employee_memory_entries \
             (id, employee_id, installation_id, company_id, category, content, \
              source_kind, source_ref, status, version, created_by, {column}) \
             VALUES (?, ?, ?, ?, 'context', 'x', 'chat', 'ref', 'candidate', 1, 'ator', {value})"
        );
        assert!(
            sqlx::query(&sql)
                .bind(format!("prefill-{i}"))
                .bind(&employee_id)
                .bind(&installation_id)
                .bind(&company_id)
                .execute(db.pool())
                .await
                .is_err(),
            "candidata com {column} pre-preenchido deve abortar"
        );
    }

    cleanup_test_db(&path);
}

/// P7: INSERT OR REPLACE com id novo colidindo na sucessora viva aborta
/// sem apagar nem alterar a sucessora existente.
#[tokio::test]
async fn test_memoria_replace_nao_apaga_sucessora_viva() {
    let (db, path) = setup_test_db("sonda-p7").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;
    let repo = EmployeeMemoryRepository::new(db.pool());

    let v1 = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Versao um"),
        )
        .await
        .expect("propose v1");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &v1,
        REVIEWER,
        None,
    )
    .await
    .expect("approve v1");
    let v2 = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Sucessora viva original").superseding(&v1),
        )
        .await
        .expect("propose v2");

    assert!(sqlx::query(
        "INSERT OR REPLACE INTO employee_memory_entries \
         (id, employee_id, installation_id, company_id, category, content, \
          source_kind, source_ref, status, supersedes_id, version, created_by) \
         VALUES ('replace-novo', ?, ?, ?, 'procedure', 'conteudo invasor', \
                 'chat', 'ref-invasora', 'candidate', ?, 2, 'ator')",
    )
    .bind(&employee_id)
    .bind(&installation_id)
    .bind(&company_id)
    .bind(&v1)
    .execute(db.pool())
    .await
    .is_err());

    // A sucessora viva permanece intacta e é a única da cadeia.
    let entry = repo
        .get(&installation_id, &company_id, &employee_id, &v2)
        .await
        .expect("get v2")
        .expect("v2 exists");
    assert_eq!(entry.content, "Sucessora viva original");
    assert_eq!(entry.status, MemoryStatus::Candidate);
    let history = repo
        .list_history(&installation_id, &company_id, &employee_id)
        .await
        .expect("history");
    assert_eq!(history.len(), 2, "nenhuma linha apagada ou inserida");

    cleanup_test_db(&path);
}

/// P8+P9+F5+F7: proveniência só com whitespace Unicode aborta; INSERT
/// com cadeia de escopo incompatível aborta; `version` fora da cadeia
/// aborta; `review_note` não é reescrita após a decisão.
#[tokio::test]
async fn test_memoria_escopo_cadeia_versao_e_nota_no_banco() {
    let (db, path) = setup_test_db("sonda-p8p9").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;
    let repo = EmployeeMemoryRepository::new(db.pool());

    // Segunda instalação/empresa para a sonda de cadeia cruzada.
    let installation2 = InstallationRepository::new(db.pool())
        .create("Memoria Test Installation 2", ACTOR)
        .await
        .expect("create installation 2");
    let (company2_id, _, _) = setup_company(&db, &installation2.id, "Empresa Dois", "DEPT-2").await;

    // P9: funcionário da empresa 1 com escopo da empresa 2: aborta.
    assert!(sqlx::query(
        "INSERT INTO employee_memory_entries \
         (id, employee_id, installation_id, company_id, category, content, \
          source_kind, source_ref, status, version, created_by) \
         VALUES ('cruzada', ?, ?, ?, 'context', 'x', 'chat', 'ref', 'candidate', 1, 'ator')",
    )
    .bind(&employee_id)
    .bind(&installation2.id)
    .bind(&company2_id)
    .execute(db.pool())
    .await
    .is_err());
    // E nada aparece nas leituras de nenhum dos escopos.
    assert!(repo
        .list_history(&installation2.id, &company2_id, &employee_id)
        .await
        .expect("history crossed scope")
        .is_empty());

    // P8: proveniência/content só com whitespace Unicode: aborta.
    for (i, (content, source_ref, created_by)) in [
        ("x", "\u{a0}", "ator"),
        ("\u{3000}", "ref", "ator"),
        ("x", "ref", "\t"),
    ]
    .iter()
    .enumerate()
    {
        assert!(
            sqlx::query(
                "INSERT INTO employee_memory_entries \
                 (id, employee_id, installation_id, company_id, category, content, \
                  source_kind, source_ref, status, version, created_by) \
                 VALUES (?, ?, ?, ?, 'context', ?, 'chat', ?, 'candidate', 1, ?)",
            )
            .bind(format!("ws-{i}"))
            .bind(&employee_id)
            .bind(&installation_id)
            .bind(&company_id)
            .bind(content)
            .bind(source_ref)
            .bind(created_by)
            .execute(db.pool())
            .await
            .is_err(),
            "proveniencia whitespace deve abortar (caso {i})"
        );
    }

    // F5: version fora da cadeia aborta (nova com 7; correção com 99).
    assert!(sqlx::query(
        "INSERT INTO employee_memory_entries \
         (id, employee_id, installation_id, company_id, category, content, \
          source_kind, source_ref, status, version, created_by) \
         VALUES ('versao-7', ?, ?, ?, 'context', 'x', 'chat', 'ref', 'candidate', 7, 'ator')",
    )
    .bind(&employee_id)
    .bind(&installation_id)
    .bind(&company_id)
    .execute(db.pool())
    .await
    .is_err());

    let v1 = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Base para versao e nota"),
        )
        .await
        .expect("propose v1");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &v1,
        REVIEWER,
        Some("nota original da revisao"),
    )
    .await
    .expect("approve v1");

    assert!(sqlx::query(
        "INSERT INTO employee_memory_entries \
         (id, employee_id, installation_id, company_id, category, content, \
          source_kind, source_ref, status, supersedes_id, version, created_by) \
         VALUES ('versao-99', ?, ?, ?, 'context', 'x', 'chat', 'ref', 'candidate', ?, 99, 'ator')",
    )
    .bind(&employee_id)
    .bind(&installation_id)
    .bind(&company_id)
    .bind(&v1)
    .execute(db.pool())
    .await
    .is_err());

    // F7: review_note não é reescrita depois da decisão.
    assert!(sqlx::query(
        "UPDATE employee_memory_entries SET review_note = 'reescrita' WHERE id = ?",
    )
    .bind(&v1)
    .execute(db.pool())
    .await
    .is_err());
    let entry = repo
        .get(&installation_id, &company_id, &employee_id, &v1)
        .await
        .expect("get v1")
        .expect("v1 exists");
    assert_eq!(
        entry.review_note.as_deref(),
        Some("nota original da revisao")
    );

    cleanup_test_db(&path);
}

/// P11: sessão bloqueada nega propose/approve/reject/revoke sem gravar
/// e registra um evento `denied` por tentativa; sessão desbloqueada
/// atribui os eventos ao proprietário, sem conteúdo nos metadados.
#[tokio::test]
async fn test_memoria_sessao_bloqueada_nega_todas_as_escritas() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-memoria-bloqueada-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "memoria-bloqueada-install", ACTOR)
        .await
        .expect("Failed to initialize app");
    app.unlock_owner_for_test().expect("unlock for test");
    let company = app
        .owner_create_company("Empresa Bloqueada")
        .await
        .expect("create company");
    let department = app
        .owner_create_department(&company.id, "DEPT-BLQ", "Departamento Bloqueado", None)
        .await
        .expect("create department");
    let position = app
        .owner_create_position(&department.id, "Cargo Bloqueado", 2, 500, None)
        .await
        .expect("create position");
    let employee = app
        .owner_create_employee(&position.id, "Funcionaria Bloqueada", None, None)
        .await
        .expect("create employee");
    let secret = "conteudo secreto da sonda p11";
    let memory_id = app
        .owner_propose_employee_memory(&employee.id, owner_candidate(secret))
        .await
        .expect("propose memory");

    app.lock_owner().expect("lock owner");
    assert!(app
        .owner_propose_employee_memory(&employee.id, owner_candidate("outra"))
        .await
        .is_err());
    assert!(app
        .owner_approve_employee_memory(&employee.id, &memory_id, None)
        .await
        .is_err());
    assert!(app
        .owner_reject_employee_memory(&employee.id, &memory_id, None)
        .await
        .is_err());
    assert!(app
        .owner_revoke_employee_memory(&employee.id, &memory_id, "motivo")
        .await
        .is_err());

    // Nada foi gravado: a candidata continua candidata e sozinha.
    let status: String =
        sqlx::query_scalar("SELECT status FROM employee_memory_entries WHERE id = ?")
            .bind(&memory_id)
            .fetch_one(app.database().pool())
            .await
            .expect("read status");
    assert_eq!(status, "candidate");
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM employee_memory_entries")
        .fetch_one(app.database().pool())
        .await
        .expect("count entries");
    assert_eq!(total, 1);

    let denied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'employee_memory' AND outcome = 'denied'",
    )
    .fetch_one(app.database().pool())
    .await
    .expect("count denied");
    assert_eq!(denied, 4, "um evento denied por tentativa bloqueada");

    // Desbloqueada: aprova com autoria do proprietário e metadados
    // sem o conteúdo da memória.
    app.unlock_owner_for_test().expect("unlock again");
    app.owner_approve_employee_memory(&employee.id, &memory_id, None)
        .await
        .expect("approve after unlock");
    let events: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT action, actor_id, metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee_memory' AND entity_id = ? \
           AND outcome = 'success' ORDER BY rowid ASC",
    )
    .bind(&memory_id)
    .fetch_all(app.database().pool())
    .await
    .expect("read success events");
    assert_eq!(events.len(), 2);
    for (_, actor_id, metadata) in &events {
        assert_eq!(actor_id.as_deref(), Some(ACTOR));
        assert!(!metadata.contains(secret));
        assert!(!metadata.contains("observacao:teste-proprietario"));
    }

    drop(app);
    cleanup_test_db(&path_str);
}

#[tokio::test]
async fn test_memoria_proprietario_nao_cunha_proveniencia() {
    // F1 (auditoria da PR #141): o caminho do proprietário não pode
    // declarar origem de conversa, tarefa, sistema, importação ou do
    // funcionário — a proveniência só é declarada por quem a produziu.
    let (db, path) = setup_test_db("proveniencia-proprietario").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());

    for forged in [
        MemorySourceKind::Employee,
        MemorySourceKind::Chat,
        MemorySourceKind::Task,
        MemorySourceKind::System,
        MemorySourceKind::Import,
    ] {
        let error = repo
            .propose_candidate_as_owner(
                &installation_id,
                ACTOR,
                &company_id,
                &employee_id,
                NewMemoryCandidate::new(
                    MemoryCategory::Procedure,
                    "aprendizado com origem cunhada",
                    forged,
                    "referencia-que-nao-existe",
                ),
            )
            .await
            .expect_err("proprietário não pode cunhar outra origem");
        assert!(
            matches!(&error, TinaError::Validation(message)
                if message.contains("só pode declarar a origem do proprietário")),
            "erro deve ser validação clara em pt-BR: {error:?}"
        );
    }

    // A origem do proprietário passa, e o caminho genérico continua
    // aceitando as demais origens para a extração futura.
    repo.propose_candidate_as_owner(
        &installation_id,
        ACTOR,
        &company_id,
        &employee_id,
        owner_candidate("registro manual legítimo"),
    )
    .await
    .expect("origem do proprietário deve ser aceita");
    repo.propose_candidate(
        &installation_id,
        &company_id,
        &employee_id,
        ACTOR,
        candidate("aprendizado extraído de conversa"),
    )
    .await
    .expect("caminho genérico continua aceitando origem de conversa");

    let pending = repo
        .list_pending_review(&installation_id, &company_id, &employee_id)
        .await
        .expect("list pending");
    assert_eq!(pending.len(), 2, "nenhuma origem cunhada foi gravada");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_texto_invisivel_rejeitado() {
    // F2 (auditoria da PR #141): conteúdo, referência e motivo só com
    // caracteres invisíveis (ZWSP, BOM, word-joiner) não são texto
    // válido; invisíveis no meio de texto visível continuam aceitos.
    let (db, path) = setup_test_db("texto-invisivel").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());

    for invisible in ["\u{200B}\u{200B}", "\u{FEFF}", "\u{200D}\u{2060}"] {
        let error = repo
            .propose_candidate(
                &installation_id,
                &company_id,
                &employee_id,
                ACTOR,
                candidate(invisible),
            )
            .await
            .expect_err("conteúdo só invisível deve ser rejeitado");
        assert!(
            matches!(error, TinaError::Validation(_)),
            "conteúdo invisível é erro de validação: {error:?}"
        );
        let error = repo
            .propose_candidate(
                &installation_id,
                &company_id,
                &employee_id,
                ACTOR,
                NewMemoryCandidate::new(
                    MemoryCategory::Procedure,
                    "conteúdo visível",
                    MemorySourceKind::Chat,
                    invisible,
                ),
            )
            .await
            .expect_err("referência só invisível deve ser rejeitada");
        assert!(
            matches!(error, TinaError::Validation(_)),
            "referência invisível é erro de validação: {error:?}"
        );
    }

    // F2b (reauditoria): invisíveis fora da antiga lista enumerada —
    // outros Cf, variation selectors, tags, combinante sem base e
    // "brancos" Lo/So — também são rejeitados pelo repositório.
    for invisible in [
        "\u{061C}",
        "\u{180E}",
        "\u{206A}",
        "\u{E0020}",
        "\u{FE0F}",
        "\u{0301}",
        "\u{2800}",
        "\u{3164}",
        "\u{061C}\u{FE0F}\u{2800}\u{0301}",
    ] {
        let error = repo
            .propose_candidate(
                &installation_id,
                &company_id,
                &employee_id,
                ACTOR,
                candidate(invisible),
            )
            .await
            .expect_err("conteúdo só invisível (F2b) deve ser rejeitado");
        assert!(
            matches!(error, TinaError::Validation(_)),
            "conteúdo invisível (F2b) é erro de validação: {error:?}"
        );
        let error = repo
            .propose_candidate(
                &installation_id,
                &company_id,
                &employee_id,
                ACTOR,
                NewMemoryCandidate::new(
                    MemoryCategory::Procedure,
                    "conteúdo visível",
                    MemorySourceKind::Chat,
                    invisible,
                ),
            )
            .await
            .expect_err("referência só invisível (F2b) deve ser rejeitada");
        assert!(
            matches!(error, TinaError::Validation(_)),
            "referência invisível (F2b) é erro de validação: {error:?}"
        );
    }

    // ZWJ legítimo no meio de texto visível continua aceito, e
    // contexto opcional só invisível é gravado como ausente.
    let memory_id = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("A funcionária usa 👩\u{200D}💻 no suporte").with_source_context("\u{200B}"),
        )
        .await
        .expect("texto visível com ZWJ deve ser aceito");
    let stored = repo
        .get(&installation_id, &company_id, &employee_id, &memory_id)
        .await
        .expect("get stored")
        .expect("entry exists");
    assert_eq!(stored.source_context, None);

    // F2c (reauditoria): nota de revisão só invisível via chamada
    // direta ao repositório é gravada como ausente, não como texto.
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        REVIEWER,
        Some("\u{061C}\u{FE0F}"),
    )
    .await
    .expect("approve");
    let stored = repo
        .get(&installation_id, &company_id, &employee_id, &memory_id)
        .await
        .expect("get stored")
        .expect("entry exists");
    assert_eq!(
        stored.review_note, None,
        "nota só invisível deve ser gravada como ausente"
    );

    // Revogação com motivo só invisível é rejeitada e a memória
    // continua vigente; com motivo visível, revoga normalmente.
    // Inclui o U+061C da reauditoria, que revogava com sucesso.
    for invisible_reason in ["\u{200B}\u{200B}", "\u{061C}", "\u{2800}"] {
        let error = repo
            .revoke(
                &installation_id,
                &company_id,
                &employee_id,
                &memory_id,
                ACTOR,
                invisible_reason,
            )
            .await
            .expect_err("motivo só invisível deve ser rejeitado");
        assert!(
            matches!(error, TinaError::Validation(_)),
            "motivo invisível é erro de validação: {error:?}"
        );
    }
    let error = repo
        .revoke(
            &installation_id,
            &company_id,
            &employee_id,
            &memory_id,
            ACTOR,
            "\u{200B}\u{200B}",
        )
        .await
        .expect_err("motivo só invisível deve ser rejeitado");
    assert!(
        matches!(error, TinaError::Validation(_)),
        "motivo invisível é erro de validação: {error:?}"
    );
    assert_eq!(
        repo.list_current(&installation_id, &company_id, &employee_id)
            .await
            .expect("list current")
            .len(),
        1,
        "revogação rejeitada não tira a memória das vigentes"
    );
    repo.revoke(
        &installation_id,
        &company_id,
        &employee_id,
        &memory_id,
        ACTOR,
        "procedimento substituído",
    )
    .await
    .expect("revoke with visible reason");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_memoria_segunda_correcao_erro_claro() {
    // F3 (auditoria da PR #141): propor outra correção enquanto já
    // existe sucessora aguardando revisão falha com validação clara
    // em pt-BR, não com o erro genérico da trigger da migration 029.
    let (db, path) = setup_test_db("segunda-correcao").await;
    let (installation_id, company_id, _, _, employee_id) =
        setup_employee(&db, "Empresa Memoria", "Funcionaria Um").await;

    let repo = EmployeeMemoryRepository::new(db.pool());

    let v1 = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Prazo de entrega: 5 dias"),
        )
        .await
        .expect("propose v1");
    repo.approve(
        &installation_id,
        &company_id,
        &employee_id,
        &v1,
        REVIEWER,
        None,
    )
    .await
    .expect("approve v1");

    let correction = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Prazo de entrega: 3 dias").superseding(&v1),
        )
        .await
        .expect("propose first correction");

    let error = repo
        .propose_candidate(
            &installation_id,
            &company_id,
            &employee_id,
            ACTOR,
            candidate("Prazo de entrega: 2 dias").superseding(&v1),
        )
        .await
        .expect_err("segunda correção simultânea deve ser rejeitada");
    assert!(
        matches!(&error, TinaError::Validation(message)
            if message.contains("já existe uma correção aguardando revisão")),
        "erro deve ser validação clara, não erro de banco: {error:?}"
    );

    // Rejeitada a correção pendente, uma nova correção pode ser
    // proposta; o caminho do proprietário recebe o mesmo diagnóstico.
    repo.reject(
        &installation_id,
        &company_id,
        &employee_id,
        &correction,
        REVIEWER,
        None,
    )
    .await
    .expect("reject first correction");
    repo.propose_candidate(
        &installation_id,
        &company_id,
        &employee_id,
        ACTOR,
        candidate("Prazo de entrega: 2 dias").superseding(&v1),
    )
    .await
    .expect("correction after rejection frees the slot");
    let error = repo
        .propose_candidate_as_owner(
            &installation_id,
            ACTOR,
            &company_id,
            &employee_id,
            owner_candidate("Prazo de entrega: 1 dia").superseding(&v1),
        )
        .await
        .expect_err("caminho do proprietário também pré-valida a sucessora viva");
    assert!(
        matches!(&error, TinaError::Validation(message)
            if message.contains("já existe uma correção aguardando revisão")),
        "erro deve ser validação clara, não erro de banco: {error:?}"
    );

    cleanup_test_db(&path);
}
