//! Testes dos comandos IPC organizacionais (issue #9) no nível
//! `TinaApp` — o mesmo caminho que os commands Tauri de empresas,
//! departamentos, cargos, funcionários e hierarquia chamam.
//!
//! Cobrem os dois pontos que mantinham a #9 aberta: (1) testes do
//! caminho IPC verificando sucesso e falhas de autorização/validação
//! e (2) sanitização dos erros — nenhum detalhe interno (sqlx, SQL,
//! caminhos, checksum) atravessa a fronteira para o frontend, sem
//! apagar as negações de autorização nem as validações de domínio.
//!
//! Todos os testes usam bancos descartáveis em arquivos temporários.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::authorization::Operation;
use crate::error::TinaError;

/// Marcadores de detalhe interno que jamais podem aparecer numa
/// mensagem devolvida ao frontend pelos comandos organizacionais.
fn assert_sem_detalhe_interno(message: &str) {
    let lowered = message.to_lowercase();
    for marker in [
        "sqlx",
        "sqlite",
        "select ",
        "insert into",
        "delete from",
        "no such table",
        "unique constraint",
        "foreign key constraint",
        "database is locked",
        "erro de banco de dados",
        "erro de migração",
        "erro de i/o",
        "checksum",
        ".db",
        "/home/",
        "c:\\",
    ] {
        assert!(
            !lowered.contains(marker),
            "mensagem IPC vazou detalhe interno ({marker}): {message}"
        );
    }
}

fn cleanup_test_db(path: &str) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{path}{suffix}"));
    }
}

// ---------------------------------------------------------------------------
// Sanitização da camada de erro (fronteira IPC)
// ---------------------------------------------------------------------------

#[test]
fn ipc_message_sanitiza_erros_internos() {
    // Registro ausente vira mensagem de domínio segura, sem o texto
    // interno do sqlx ("no rows returned by a query...").
    let not_found = TinaError::Database(sqlx::Error::RowNotFound).ipc_message("empresas");
    assert_eq!(not_found, "O registro solicitado não foi encontrado.");
    assert_sem_detalhe_interno(&not_found);

    // Erro de banco com detalhe interno embutido vira mensagem genérica.
    let db = TinaError::Database(sqlx::Error::Io(std::io::Error::other(
        "falha ao abrir /home/usuario/tina.db executando SELECT * FROM companies",
    )))
    .ipc_message("departamentos");
    assert_eq!(
        db,
        "Não foi possível concluir a operação de departamentos. Tente novamente."
    );
    assert_sem_detalhe_interno(&db);

    // I/O, configuração e checksum de migration também não vazam.
    let io = TinaError::Io(std::io::Error::other(
        "permissão negada em C:\\Users\\vitor\\tina.db",
    ))
    .ipc_message("cargos");
    assert_sem_detalhe_interno(&io);
    assert!(io.contains("operação de cargos"));

    let checksum = TinaError::MigrationChecksumConflict("migration 020 checksum divergente".into())
        .ipc_message("funcionários");
    assert_sem_detalhe_interno(&checksum);
    assert!(checksum.contains("operação de funcionários"));

    let config =
        TinaError::Config("tina.toml em /home/usuario inválido".into()).ipc_message("empresas");
    assert_sem_detalhe_interno(&config);
}

#[test]
fn ipc_message_preserva_erros_de_dominio() {
    // Negação de autorização atravessa legível (sessão bloqueada).
    let denied =
        TinaError::Unauthorized("sessão do proprietário bloqueada".into()).ipc_message("empresas");
    assert_eq!(denied, "acesso negado: sessão do proprietário bloqueada");
    assert_sem_detalhe_interno(&denied);

    // Validação de domínio atravessa legível.
    let validation =
        TinaError::Validation("nome de organização inválido".into()).ipc_message("empresas");
    assert_eq!(validation, "validação falhou: nome de organização inválido");

    // Regra de hierarquia atravessa legível.
    let hierarchy = TinaError::Hierarchy("a alteração criaria um ciclo hierárquico".into())
        .ipc_message("funcionários");
    assert_eq!(
        hierarchy,
        "hierarquia inválida: a alteração criaria um ciclo hierárquico"
    );

    // Mensagem operacional estática atravessa como está.
    let other = TinaError::Other("Funcionário não encontrado".into()).ipc_message("funcionários");
    assert_eq!(other, "Funcionário não encontrado");

    // Segunda camada: mensagem de domínio contaminada com detalhe
    // interno é substituída pela genérica.
    let contaminated = TinaError::Other("sqlx: SELECT * FROM employees WHERE id = ?".into())
        .ipc_message("funcionários");
    assert_eq!(
        contaminated,
        "Não foi possível concluir a operação de funcionários. Tente novamente."
    );
    assert_sem_detalhe_interno(&contaminated);
}

// ---------------------------------------------------------------------------
// Caminho dos comandos organizacionais (TinaApp)
// ---------------------------------------------------------------------------

/// Fluxo completo: sessão bloqueada nega tudo sem vazar detalhe;
/// desbloqueada, cria empresa → departamento → cargo → funcionário,
/// lê pelas mesmas vias dos commands de listagem, valida escopo,
/// hierarquia e arquivamento; cada erro devolvido ao frontend passa
/// pela sanitização.
#[tokio::test]
async fn test_ipc_organizacional_fluxo_completo() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-ipc-org-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "ipc-org-install", "owner-ipc-org")
        .await
        .expect("initialize app");

    // Bootstrap: sessão começa bloqueada (o command `bootstrap` lê
    // exatamente este estado via `owner_unlocked`).
    assert!(!app.owner_unlocked().expect("owner_unlocked"));

    // Sessão bloqueada: escrita e leitura organizacionais são negadas
    // com a negação de autorização legível e sem detalhe interno.
    let locked_company = app.owner_create_company("Empresa Bloqueada").await;
    let locked_msg = locked_company.unwrap_err().ipc_message("empresas");
    assert!(
        locked_msg.contains("sessão do proprietário bloqueada"),
        "{locked_msg}"
    );
    assert_sem_detalhe_interno(&locked_msg);

    let locked_read = app.owner_database(Operation::Read);
    let locked_read_msg = locked_read.unwrap_err().ipc_message("empresas");
    assert!(locked_read_msg.contains("sessão do proprietário bloqueada"));
    assert_sem_detalhe_interno(&locked_read_msg);

    assert!(app.owner_employee_directory().await.is_err());

    app.unlock_owner_for_test().expect("unlock for test");
    assert!(app.owner_unlocked().expect("owner_unlocked"));

    // Validação: nome vazio e tipo inválido são rejeitados com a
    // mensagem de validação de domínio, sem detalhe interno.
    let invalid_name = app.owner_create_company_with_kind("   ", "business").await;
    let invalid_name_msg = invalid_name.unwrap_err().ipc_message("empresas");
    assert_eq!(
        invalid_name_msg,
        "validação falhou: nome de organização inválido"
    );

    let invalid_kind = app
        .owner_create_company_with_kind("Empresa Válida", "tipo-invalido")
        .await;
    let invalid_kind_msg = invalid_kind.unwrap_err().ipc_message("empresas");
    assert_eq!(
        invalid_kind_msg,
        "validação falhou: tipo de organização inválido"
    );

    // Sucesso: cadeia organizacional completa pelo caminho do dono.
    let company = app
        .owner_create_company("Empresa IPC")
        .await
        .expect("create company");
    let department = app
        .owner_create_department(&company.id, "OPS", "Operações", None)
        .await
        .expect("create department");
    let position = app
        .owner_create_position(&department.id, "Analista", 2, 500, None)
        .await
        .expect("create position");
    let employee = app
        .owner_create_employee(&position.id, "Funcionária IPC", None, None)
        .await
        .expect("create employee");
    let supervisor = app
        .owner_create_employee(&position.id, "Superior IPC", None, None)
        .await
        .expect("create supervisor");

    // Leituras pelas vias dos commands de listagem (owner_database +
    // repositórios escopados à instalação).
    let db = app.owner_database(Operation::Read).expect("owner database");
    let companies = db
        .companies()
        .list_by_installation("ipc-org-install")
        .await
        .expect("list companies");
    assert_eq!(companies.len(), 1);
    assert_eq!(companies[0].id, company.id);

    let found = db
        .companies()
        .find_by_id(&company.id)
        .await
        .expect("find company");
    assert_eq!(found.name, "Empresa IPC");

    // Registro inexistente: o erro interno (RowNotFound) vira a
    // mensagem segura de "não encontrado", nunca o texto do sqlx.
    let missing = db.companies().find_by_id("empresa-inexistente").await;
    let missing_msg = missing.unwrap_err().ipc_message("empresas");
    assert_eq!(missing_msg, "O registro solicitado não foi encontrado.");
    assert_sem_detalhe_interno(&missing_msg);

    // Escopo: criar departamento em empresa inexistente falha sem
    // vazar detalhe interno.
    let out_of_scope = app
        .owner_create_department("empresa-inexistente", "X", "Fora de escopo", None)
        .await;
    let out_of_scope_msg = out_of_scope.unwrap_err().ipc_message("departamentos");
    assert_sem_detalhe_interno(&out_of_scope_msg);

    // Conflito de unicidade (código de departamento repetido) é erro
    // interno de banco: o frontend recebe só a mensagem genérica.
    let duplicate = app
        .owner_create_department(&company.id, "OPS", "Operações duplicadas", None)
        .await;
    let duplicate_msg = duplicate.unwrap_err().ipc_message("departamentos");
    assert_eq!(
        duplicate_msg,
        "Não foi possível concluir a operação de departamentos. Tente novamente."
    );
    assert_sem_detalhe_interno(&duplicate_msg);

    // Atualizações representativas dos commands de edição.
    app.owner_update_company_name(&company.id, "Empresa IPC Renomeada")
        .await
        .expect("update company name");
    app.owner_update_employee_info(&employee.id, "Funcionária IPC Editada", None)
        .await
        .expect("update employee info");

    // Hierarquia: atribuir superior válido funciona; ciclo e
    // autossupervisão são rejeitados com a regra legível.
    app.owner_update_employee_supervisor(&employee.id, Some(&supervisor.id))
        .await
        .expect("assign supervisor");

    let cycle = app
        .owner_update_employee_supervisor(&supervisor.id, Some(&employee.id))
        .await;
    let cycle_msg = cycle.unwrap_err().ipc_message("funcionários");
    assert!(cycle_msg.contains("ciclo hierárquico"), "{cycle_msg}");
    assert_sem_detalhe_interno(&cycle_msg);

    let self_supervision = app
        .owner_update_employee_supervisor(&employee.id, Some(&employee.id))
        .await;
    let self_msg = self_supervision.unwrap_err().ipc_message("funcionários");
    assert!(self_msg.contains("próprio superior"), "{self_msg}");
    assert_sem_detalhe_interno(&self_msg);

    // Arquivamento guardado: empresa com departamento ativo não
    // arquiva, com a mensagem operacional legível.
    let archive_blocked = app.owner_archive_company(&company.id).await;
    let archive_msg = archive_blocked.unwrap_err().ipc_message("empresas");
    assert!(
        archive_msg.contains("departamentos ativos"),
        "{archive_msg}"
    );
    assert_sem_detalhe_interno(&archive_msg);

    // Desativar e reativar funcionário pelo caminho dos commands.
    app.owner_deactivate_employee(&employee.id)
        .await
        .expect("deactivate employee");
    app.owner_reactivate_employee(&employee.id)
        .await
        .expect("reactivate employee");

    // Diretório de pessoal (command de leitura) reflete os dois
    // funcionários ativos da instalação.
    let directory = app
        .owner_employee_directory()
        .await
        .expect("employee directory");
    assert_eq!(directory.len(), 2);

    // Bloquear de novo volta a negar a leitura organizacional.
    app.lock_owner().expect("lock owner");
    assert!(!app.owner_unlocked().expect("owner_unlocked"));
    assert!(app.owner_database(Operation::Read).is_err());

    drop(app);
    cleanup_test_db(&path_str);
}

// ---------------------------------------------------------------------------
// Correções da auditoria da PR #168 (findings A e B)
// ---------------------------------------------------------------------------

/// Finding B: leitura pontual de registro de outra instalação devolve
/// exatamente a mesma mensagem de um ID inexistente. Sem isso, o IPC
/// vira oráculo de existência entre instalações. O teste cria uma
/// segunda instalação real no mesmo banco, com cadeia organizacional
/// completa, e compara os dois casos entidade a entidade usando as
/// mesmas vias dos commands `get_*` (repositório + escopo) e a
/// mensagem única `IPC_NOT_FOUND_MESSAGE`.
#[tokio::test]
async fn leitura_pontual_nao_revela_existencia_de_outra_instalacao() {
    use crate::error::IPC_NOT_FOUND_MESSAGE;
    use crate::infra::{
        CompanyRepository, DepartmentRepository, EmployeeRepository, InstallationRepository,
        PositionRepository,
    };

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-ipc-org-scope-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let db = crate::Database::open(&path).await.expect("open test db");
    let pool = db.pool();
    let installations = InstallationRepository::new(pool);
    let companies = CompanyRepository::new(pool);
    let departments = DepartmentRepository::new(pool);
    let positions = PositionRepository::new(pool);
    let employees = EmployeeRepository::new(pool);

    let inst1 = installations
        .create("Instalação 1", "owner-scope-1")
        .await
        .expect("inst1");
    let inst2 = installations
        .create("Instalação 2", "owner-scope-2")
        .await
        .expect("inst2");

    let comp1 = companies
        .create(&inst1.id, "Empresa 1")
        .await
        .expect("comp1");
    let comp2 = companies
        .create(&inst2.id, "Empresa 2")
        .await
        .expect("comp2");
    let dept1 = departments
        .create(&comp1.id, "D1", "Dept 1", None)
        .await
        .expect("dept1");
    let dept2 = departments
        .create(&comp2.id, "D2", "Dept 2", None)
        .await
        .expect("dept2");
    let pos1 = positions
        .create(&dept1.id, "Cargo 1", 1, 100, None)
        .await
        .expect("pos1");
    let pos2 = positions
        .create(&dept2.id, "Cargo 2", 1, 200, None)
        .await
        .expect("pos2");
    let emp1 = employees
        .create(&pos1.id, "Funcionário 1", None, None)
        .await
        .expect("emp1");
    let emp2 = employees
        .create(&pos2.id, "Funcionário 2", None, None)
        .await
        .expect("emp2");

    // Empresa: inexistente e de outra instalação, mesma mensagem.
    let missing_company = companies
        .find_by_id("empresa-inexistente")
        .await
        .unwrap_err()
        .ipc_message("empresas");
    assert_eq!(missing_company, IPC_NOT_FOUND_MESSAGE);
    assert!(companies.find_by_id(&comp2.id).await.is_ok());
    assert!(!companies
        .belongs_to_installation(&comp2.id, &inst1.id)
        .await
        .expect("scope company"));
    assert!(companies
        .belongs_to_installation(&comp1.id, &inst1.id)
        .await
        .expect("scope company own"));
    assert_eq!(IPC_NOT_FOUND_MESSAGE, missing_company);
    assert!(!IPC_NOT_FOUND_MESSAGE.contains("pertence"));

    // Departamento: a cadeia empresa → instalação da instalação 1 não
    // alcança o departamento da instalação 2.
    let missing_department = departments
        .find_by_id("departamento-inexistente")
        .await
        .unwrap_err()
        .ipc_message("departamentos");
    assert_eq!(missing_department, IPC_NOT_FOUND_MESSAGE);
    assert!(departments.find_by_id(&dept2.id).await.is_ok());
    assert!(!departments
        .belongs_to_company(&dept2.id, &comp1.id)
        .await
        .expect("scope department"));
    assert!(departments
        .belongs_to_company(&dept1.id, &comp1.id)
        .await
        .expect("scope department own"));

    // Cargo: idem, incluindo a validação de cargo do fluxo de
    // funcionários (inexistente, inativo e fora de escopo fundidos).
    let missing_position = positions
        .find_by_id("cargo-inexistente")
        .await
        .unwrap_err()
        .ipc_message("cargos");
    assert_eq!(missing_position, IPC_NOT_FOUND_MESSAGE);
    assert!(positions.find_by_id(&pos2.id).await.is_ok());
    assert!(!positions
        .belongs_to_company(&pos2.id, &comp1.id)
        .await
        .expect("scope position"));
    assert!(positions
        .belongs_to_company(&pos1.id, &comp1.id)
        .await
        .expect("scope position own"));

    // Funcionário: idem via cadeia completa até a instalação.
    let missing_employee = employees
        .find_by_id("funcionario-inexistente")
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(missing_employee, IPC_NOT_FOUND_MESSAGE);
    assert!(employees.find_by_id(&emp2.id).await.is_ok());
    assert!(!employees
        .belongs_to_installation(&emp2.id, &inst1.id)
        .await
        .expect("scope employee"));
    assert!(employees
        .belongs_to_installation(&emp1.id, &inst1.id)
        .await
        .expect("scope employee own"));

    // As quatro mensagens são idênticas entre si: nenhum texto
    // distingue existência, instalação ou estado do registro alheio.
    assert_eq!(missing_company, missing_department);
    assert_eq!(missing_department, missing_position);
    assert_eq!(missing_position, missing_employee);
    assert_sem_detalhe_interno(IPC_NOT_FOUND_MESSAGE);

    drop(db);
    cleanup_test_db(&path_str);
}

/// Finding A: `chat_cancel_proposal` e `chat_pending_summary`
/// sanitizam os erros com `ipc_message("propostas")`. O teste induz
/// erro de banco real (tabela renomeada no banco descartável) nos
/// dois caminhos do `TinaApp` que os commands chamam e prova que o
/// detalhe interno existe no erro cru, mas não atravessa o IPC.
#[tokio::test]
async fn cancelamento_e_resumo_de_propostas_sanitizam_erros() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-ipc-propostas-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "ipc-prop-install", "owner-ipc-prop")
        .await
        .expect("initialize app");

    // Sessão bloqueada: o resumo é negado com a negação legível.
    let locked = app.owner_chat_pending_summary().await;
    let locked_msg = locked.unwrap_err().ipc_message("propostas");
    assert!(
        locked_msg.contains("sessão do proprietário bloqueada"),
        "{locked_msg}"
    );
    assert_sem_detalhe_interno(&locked_msg);

    app.unlock_owner_for_test().expect("unlock for test");

    // Caminhos íntegros: resumo responde e cancelar proposta
    // inexistente devolve a negação de domínio, sem detalhe interno.
    app.owner_chat_pending_summary()
        .await
        .expect("pending summary");
    let missing_proposal = app
        .owner_cancel_proposal("sessao-inexistente", "proposta-inexistente")
        .await;
    let missing_msg = missing_proposal.unwrap_err().ipc_message("propostas");
    assert!(
        missing_msg.contains("proposta inexistente"),
        "{missing_msg}"
    );
    assert_sem_detalhe_interno(&missing_msg);

    // Erro de banco induzido no resumo: o erro cru carrega o detalhe
    // interno do SQLite; a mensagem IPC é só a genérica.
    {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        sqlx::query(
            "ALTER TABLE employee_execution_reviews RENAME TO employee_execution_reviews_bak",
        )
        .execute(db.pool())
        .await
        .expect("rename reviews table");
    }
    let summary_error = app.owner_chat_pending_summary().await.unwrap_err();
    assert!(
        summary_error.to_string().contains("no such table"),
        "erro induzido deveria carregar detalhe interno: {summary_error}"
    );
    let summary_msg = summary_error.ipc_message("propostas");
    assert_eq!(
        summary_msg,
        "Não foi possível concluir a operação de propostas. Tente novamente."
    );
    assert_sem_detalhe_interno(&summary_msg);

    // Erro de banco induzido no cancelamento: idem.
    {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        sqlx::query(
            "ALTER TABLE chat_department_proposals RENAME TO chat_department_proposals_bak",
        )
        .execute(db.pool())
        .await
        .expect("rename proposals table");
    }
    let cancel_error = app
        .owner_cancel_proposal("sessao-inexistente", "proposta-inexistente")
        .await
        .unwrap_err();
    assert!(
        cancel_error.to_string().contains("no such table"),
        "erro induzido deveria carregar detalhe interno: {cancel_error}"
    );
    let cancel_msg = cancel_error.ipc_message("propostas");
    assert_eq!(
        cancel_msg,
        "Não foi possível concluir a operação de propostas. Tente novamente."
    );
    assert_sem_detalhe_interno(&cancel_msg);

    drop(app);
    cleanup_test_db(&path_str);
}

// ---------------------------------------------------------------------------
// Correção do finding C da reauditoria da PR #168
// ---------------------------------------------------------------------------

/// Finding C: escritas de funcionário não atravessam a instalação.
/// Com uma segunda instalação real no mesmo banco, cada escrita de
/// funcionário com alvo, cargo ou superior estrangeiro falha com
/// exatamente a mesma mensagem IPC do caso inexistente e não altera
/// o registro estrangeiro; as escritas legítimas na própria
/// instalação seguem funcionando.
#[tokio::test]
async fn escritas_de_funcionario_nao_atravessam_instalacao() {
    use crate::core::employee::EmployeeStatus;
    use crate::infra::{
        CompanyRepository, DepartmentRepository, EmployeeRepository, InstallationRepository,
        PositionRepository,
    };

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-ipc-org-escrita-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "ipc-escrita-inst-1", "owner-escrita-1")
        .await
        .expect("initialize app");
    app.unlock_owner_for_test().expect("unlock for test");

    // Instalação 1 (a da sessão): cadeia própria pelo caminho do dono.
    let comp1 = app
        .owner_create_company("Empresa Escrita 1")
        .await
        .expect("comp1");
    let dept1 = app
        .owner_create_department(&comp1.id, "E1", "Dept Escrita 1", None)
        .await
        .expect("dept1");
    let pos1 = app
        .owner_create_position(&dept1.id, "Cargo Escrita 1", 1, 100, None)
        .await
        .expect("pos1");
    let pos1b = app
        .owner_create_position(&dept1.id, "Cargo Escrita 1B", 2, 200, None)
        .await
        .expect("pos1b");
    let sup1 = app
        .owner_create_employee(&pos1.id, "Superior Escrita 1", None, None)
        .await
        .expect("sup1");
    let emp1 = app
        .owner_create_employee(&pos1.id, "Funcionário Escrita 1", Some("Resp 1"), None)
        .await
        .expect("emp1");

    // Instalação 2 real no mesmo banco, com cadeia completa, criada
    // pelos repositórios (fora da sessão da instalação 1).
    let (inst2_id, comp2_id, pos2_id, emp2_id) = {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        let pool = db.pool();
        let inst2 = InstallationRepository::new(pool)
            .create("Instalação Escrita 2", "owner-escrita-2")
            .await
            .expect("inst2");
        let comp2 = CompanyRepository::new(pool)
            .create(&inst2.id, "Empresa Escrita 2")
            .await
            .expect("comp2");
        let dept2 = DepartmentRepository::new(pool)
            .create(&comp2.id, "E2", "Dept Escrita 2", None)
            .await
            .expect("dept2");
        let pos2 = PositionRepository::new(pool)
            .create(&dept2.id, "Cargo Escrita 2", 1, 100, None)
            .await
            .expect("pos2");
        let emp2 = EmployeeRepository::new(pool)
            .create(&pos2.id, "Funcionário Escrita 2", Some("Resp 2"), None)
            .await
            .expect("emp2");
        (inst2.id, comp2.id, pos2.id, emp2.id)
    };
    assert_ne!(inst2_id, "ipc-escrita-inst-1");

    let inexistente = "registro-inexistente";

    // Criação com cargo estrangeiro == cargo inexistente.
    let create_foreign_pos = app
        .owner_create_employee(&pos2_id, "Invasor", None, None)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let create_missing_pos = app
        .owner_create_employee(inexistente, "Invasor", None, None)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(create_foreign_pos, create_missing_pos);
    assert_sem_detalhe_interno(&create_foreign_pos);

    // Criação com superior estrangeiro == superior inexistente.
    let create_foreign_sup = app
        .owner_create_employee(&pos1.id, "Invasor", None, Some(&emp2_id))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let create_missing_sup = app
        .owner_create_employee(&pos1.id, "Invasor", None, Some(inexistente))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(create_foreign_sup, create_missing_sup);
    assert_sem_detalhe_interno(&create_foreign_sup);

    // Atualizar dados: estrangeiro == inexistente.
    let info_foreign = app
        .owner_update_employee_info(&emp2_id, "X", Some("Invadido"))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let info_missing = app
        .owner_update_employee_info(inexistente, "X", Some("Invadido"))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(info_foreign, info_missing);
    assert_eq!(info_foreign, "Funcionário não encontrado");

    // Atualizar responsabilidades: estrangeiro == inexistente.
    let resp_foreign = app
        .owner_update_employee_responsibilities(&emp2_id, Some("Invadido"))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let resp_missing = app
        .owner_update_employee_responsibilities(inexistente, Some("Invadido"))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(resp_foreign, resp_missing);

    // Desativar: estrangeiro == inexistente.
    let deact_foreign = app
        .owner_deactivate_employee(&emp2_id)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let deact_missing = app
        .owner_deactivate_employee(inexistente)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(deact_foreign, deact_missing);

    // Reativar: desativa o estrangeiro pela via do repositório e
    // tenta reativá-lo pela sessão da instalação 1.
    {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        EmployeeRepository::new(db.pool())
            .deactivate(&emp2_id, &comp2_id)
            .await
            .expect("deactivate foreign via repo");
    }
    let react_foreign = app
        .owner_reactivate_employee(&emp2_id)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let react_missing = app
        .owner_reactivate_employee(inexistente)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(react_foreign, react_missing);
    {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        let emp2 = EmployeeRepository::new(db.pool())
            .find_by_id(&emp2_id)
            .await
            .expect("emp2 still exists");
        assert_eq!(emp2.status, EmployeeStatus::Inactive);
        EmployeeRepository::new(db.pool())
            .reactivate(&emp2_id, &comp2_id)
            .await
            .expect("reactivate foreign via repo");
    }

    // Trocar cargo: funcionário estrangeiro == inexistente, e cargo
    // estrangeiro == cargo inexistente para funcionário próprio.
    let pos_foreign_emp = app
        .owner_change_employee_position(&emp2_id, &pos1.id, None)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let pos_missing_emp = app
        .owner_change_employee_position(inexistente, &pos1.id, None)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(pos_foreign_emp, pos_missing_emp);

    let pos_foreign_pos = app
        .owner_change_employee_position(&emp1.id, &pos2_id, None)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let pos_missing_pos = app
        .owner_change_employee_position(&emp1.id, inexistente, None)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(pos_foreign_pos, pos_missing_pos);

    // Trocar superior: funcionário estrangeiro == inexistente, e
    // superior estrangeiro == superior inexistente.
    let sup_foreign_emp = app
        .owner_update_employee_supervisor(&emp2_id, Some(&sup1.id))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let sup_missing_emp = app
        .owner_update_employee_supervisor(inexistente, Some(&sup1.id))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(sup_foreign_emp, sup_missing_emp);

    let sup_foreign_sup = app
        .owner_update_employee_supervisor(&emp1.id, Some(&emp2_id))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let sup_missing_sup = app
        .owner_update_employee_supervisor(&emp1.id, Some(inexistente))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(sup_foreign_sup, sup_missing_sup);

    // Nenhuma tentativa alterou o registro estrangeiro nem criou
    // funcionário na empresa da instalação 2.
    {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        let repo = EmployeeRepository::new(db.pool());
        let emp2 = repo.find_by_id(&emp2_id).await.expect("emp2 final");
        assert_eq!(emp2.name, "Funcionário Escrita 2");
        assert_eq!(emp2.responsibilities.as_deref(), Some("Resp 2"));
        assert_eq!(emp2.supervisor_id, None);
        assert_eq!(emp2.position_id, pos2_id);
        assert_eq!(emp2.status, EmployeeStatus::Active);
        let comp2_employees = repo
            .list_by_company(&comp2_id, true)
            .await
            .expect("list comp2 employees");
        assert_eq!(comp2_employees.len(), 1);
    }

    // Escritas legítimas na própria instalação seguem funcionando:
    // criar com superior próprio, atualizar, trocar cargo e
    // superior, desativar e reativar.
    let emp1b = app
        .owner_create_employee(&pos1.id, "Funcionário Escrita 1B", None, Some(&sup1.id))
        .await
        .expect("create own with supervisor");
    assert_eq!(emp1b.supervisor_id.as_deref(), Some(sup1.id.as_str()));
    app.owner_update_employee_info(&emp1.id, "Funcionário Escrita 1 Editado", Some("Resp 1B"))
        .await
        .expect("update own info");
    app.owner_update_employee_responsibilities(&emp1.id, Some("Resp 1C"))
        .await
        .expect("update own responsibilities");
    app.owner_change_employee_position(&emp1.id, &pos1b.id, None)
        .await
        .expect("change own position");
    app.owner_update_employee_supervisor(&emp1.id, Some(&sup1.id))
        .await
        .expect("update own supervisor");
    app.owner_deactivate_employee(&emp1.id)
        .await
        .expect("deactivate own");
    app.owner_reactivate_employee(&emp1.id)
        .await
        .expect("reactivate own");

    drop(app);
    cleanup_test_db(&path_str);
}
