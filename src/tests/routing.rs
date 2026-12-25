//! Testes ponta a ponta do roteamento de demanda (issue #34):
//! apto por habilidade publicada vinculada, desempate por carga de
//! delegações controladas abertas, sem candidato com motivo,
//! isolamento entre empresas e exclusões por funcionário, cargo,
//! departamento inativos e estado operacional impeditivo.
//!
//! Somente leitura: consultar a rota não cria delegação nem muda
//! estado. Bancos descartáveis; nenhum cofre real é tocado.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::delegation::{DelegationAction, DelegationOrigin};
use crate::core::operational_state::OperationalState;

const ACTOR: &str = "owner-routing-test";
const INSTALLATION: &str = "routing-install";

fn cleanup_test_db(path: &PathBuf) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

struct Fixture {
    app: crate::TinaApp,
    path: PathBuf,
    company: String,
    other_company: String,
    department: String,
    other_department: String,
    supervisor: String,
    ana: String,
    bia: String,
    caio: String,
    outsider: String,
    fiscal_skill: String,
    dados_skill: String,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("tina-routing-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app
            .owner_create_company("Empresa Rota")
            .await
            .expect("create company");
        let department = app
            .owner_create_department(&company.id, "DEPT-ROT", "Operações", None)
            .await
            .expect("create department");
        let other_department = app
            .owner_create_department(&company.id, "DEPT-ALT", "Alternativo", None)
            .await
            .expect("create other department");
        let supervisor_position = app
            .owner_create_position(&department.id, "Supervisão", 3, 10, None)
            .await
            .expect("create supervisor position");
        let specialist_position = app
            .owner_create_position(&department.id, "Especialista", 2, 5, None)
            .await
            .expect("create specialist position");
        let alt_position = app
            .owner_create_position(&other_department.id, "Especialista Alt", 2, 5, None)
            .await
            .expect("create alt position");
        let supervisor = app
            .owner_create_employee(&supervisor_position.id, "Supervisora", None, None)
            .await
            .expect("create supervisor");
        let ana = app
            .owner_create_employee(&specialist_position.id, "Ana", None, Some(&supervisor.id))
            .await
            .expect("create ana");
        let bia = app
            .owner_create_employee(&specialist_position.id, "Bia", None, Some(&supervisor.id))
            .await
            .expect("create bia");
        let caio = app
            .owner_create_employee(&alt_position.id, "Caio", None, Some(&supervisor.id))
            .await
            .expect("create caio");

        let other_company = app
            .owner_create_company("Outra Empresa")
            .await
            .expect("create other company");
        let outsider_department = app
            .owner_create_department(&other_company.id, "DEPT-OUT", "De Fora", None)
            .await
            .expect("create outsider department");
        let outsider_position = app
            .owner_create_position(&outsider_department.id, "Especialista", 2, 5, None)
            .await
            .expect("create outsider position");
        let outsider = app
            .owner_create_employee(&outsider_position.id, "De Fora", None, None)
            .await
            .expect("create outsider");

        let fiscal_skill = Self::publish_skill(&app, &company.id, "Análise fiscal").await;
        let dados_skill = Self::publish_skill(&app, &company.id, "Análise de dados").await;
        // Habilidade de mesmo nome na outra empresa, vinculada ao
        // funcionário de lá: nunca pode aparecer na rota daqui.
        let outsider_skill = Self::publish_skill(&app, &other_company.id, "Análise fiscal").await;
        Self::assign(&app, &outsider.id, &outsider_skill).await;

        Self {
            app,
            path,
            company: company.id,
            other_company: other_company.id,
            department: department.id,
            other_department: other_department.id,
            supervisor: supervisor.id,
            ana: ana.id,
            bia: bia.id,
            caio: caio.id,
            outsider: outsider.id,
            fiscal_skill,
            dados_skill,
        }
    }

    async fn publish_skill(app: &crate::TinaApp, company_id: &str, name: &str) -> String {
        let skill_id = app
            .owner_create_skill(company_id, name, "Objetivo de teste")
            .await
            .expect("create skill");
        let version = app
            .owner_create_skill_version(&skill_id, r#"{"steps":["executar o procedimento"]}"#)
            .await
            .expect("create skill version");
        let run = app
            .owner_validate_skill_version(&skill_id, version)
            .await
            .expect("validate skill version");
        assert_eq!(run.result, "pass", "validação do fixture: {:?}", run.checks);
        app.owner_transition_skill_version(&skill_id, version, "published")
            .await
            .expect("publish skill version");
        skill_id
    }

    async fn assign(app: &crate::TinaApp, employee_id: &str, skill_id: &str) {
        app.owner_assign_employee_skill(employee_id, skill_id, 1, "treinamento em teste")
            .await
            .expect("assign skill");
    }

    async fn route(
        &self,
        department_id: Option<&str>,
        skill_ids: &[&str],
    ) -> crate::core::RouteOutcome {
        let required: Vec<String> = skill_ids.iter().map(|id| id.to_string()).collect();
        self.app
            .owner_route_demand(&self.company, department_id, &required)
            .await
            .expect("consultar rota")
    }

    async fn scalar(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.app.database().pool())
            .await
            .expect("contar linhas")
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        cleanup_test_db(&self.path);
    }
}

fn candidate_ids(outcome: &crate::core::RouteOutcome) -> Vec<&str> {
    outcome
        .candidates
        .iter()
        .map(|candidate| candidate.employee_id.as_str())
        .collect()
}

#[tokio::test]
async fn apto_escolhido_e_desempate_por_carga() {
    let fixture = Fixture::new("apto-carga").await;
    Fixture::assign(&fixture.app, &fixture.ana, &fixture.fiscal_skill).await;
    Fixture::assign(&fixture.app, &fixture.bia, &fixture.fiscal_skill).await;
    Fixture::assign(&fixture.app, &fixture.bia, &fixture.dados_skill).await;

    // Só Bia tem as duas habilidades requeridas.
    let outcome = fixture
        .route(None, &[&fixture.fiscal_skill, &fixture.dados_skill])
        .await;
    assert_eq!(candidate_ids(&outcome), [fixture.bia.as_str()]);
    assert_eq!(
        outcome.recommended_employee_id.as_deref(),
        Some(fixture.bia.as_str())
    );
    assert!(outcome.no_candidate_reason.is_none());
    let bia = &outcome.candidates[0];
    assert_eq!(bia.matched_skills.len(), 2);
    assert_eq!(bia.open_delegations, 0);
    assert_eq!(
        bia.supervisor_id.as_deref(),
        Some(fixture.supervisor.as_str())
    );

    // Com uma habilidade só, Ana e Bia são aptas; sem carga, o
    // nome desempata. Consultar não cria delegação nenhuma.
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert_eq!(
        candidate_ids(&outcome),
        [fixture.ana.as_str(), fixture.bia.as_str()]
    );
    assert_eq!(
        fixture
            .scalar("SELECT COUNT(*) FROM delegations WHERE controlled_state IS NOT NULL")
            .await,
        0,
        "consulta de rota é somente leitura"
    );

    // Delegação controlada aberta para Ana vira carga dela e Bia
    // passa na frente no desempate.
    fixture
        .app
        .owner_create_delegation(
            &fixture.company,
            &fixture.supervisor,
            &fixture.ana,
            None,
            "Revisar o relatório fiscal do mês",
            DelegationOrigin::Tina,
            true,
            "rota-carga-1",
        )
        .await
        .expect("criar delegação aberta");
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert_eq!(
        candidate_ids(&outcome),
        [fixture.bia.as_str(), fixture.ana.as_str()]
    );
    assert_eq!(outcome.candidates[1].open_delegations, 1);

    // Delegação concluída sai da carga: Ana volta a desempatar
    // pelo nome. (Proposta sem aprovação exigida não: esta exige,
    // então envia, aprova e conclui.)
    let delegation_id: String =
        sqlx::query_scalar("SELECT id FROM delegations WHERE controlled_state IS NOT NULL LIMIT 1")
            .fetch_one(fixture.app.database().pool())
            .await
            .expect("id da delegação");
    for (action, note, key) in [
        (DelegationAction::Submit, None, None),
        (DelegationAction::Approve, None, None),
        (
            DelegationAction::Complete,
            Some("Relatório revisado."),
            Some("rota-carga-fim"),
        ),
    ] {
        fixture
            .app
            .owner_transition_delegation(&delegation_id, action, note, key)
            .await
            .expect("transicionar delegação");
    }
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert_eq!(
        candidate_ids(&outcome),
        [fixture.ana.as_str(), fixture.bia.as_str()]
    );
    assert_eq!(outcome.candidates[0].open_delegations, 0);

    fixture.cleanup().await;
}

#[tokio::test]
async fn filtro_de_departamento_e_isolamento_entre_empresas() {
    let fixture = Fixture::new("isolamento").await;
    Fixture::assign(&fixture.app, &fixture.ana, &fixture.fiscal_skill).await;
    Fixture::assign(&fixture.app, &fixture.caio, &fixture.fiscal_skill).await;

    // Sem filtro: Ana e Caio, nunca o funcionário da outra empresa
    // com habilidade de mesmo nome vinculada lá.
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert_eq!(
        candidate_ids(&outcome),
        [fixture.ana.as_str(), fixture.caio.as_str()]
    );
    assert!(!candidate_ids(&outcome).contains(&fixture.outsider.as_str()));

    // Com filtro de departamento, só quem é dele.
    let outcome = fixture
        .route(Some(&fixture.other_department), &[&fixture.fiscal_skill])
        .await;
    assert_eq!(candidate_ids(&outcome), [fixture.caio.as_str()]);
    let outcome = fixture
        .route(Some(&fixture.department), &[&fixture.fiscal_skill])
        .await;
    assert_eq!(candidate_ids(&outcome), [fixture.ana.as_str()]);

    // Habilidade da outra empresa não é publicada nesta: sem
    // candidato com motivo, sem vazar o vínculo de lá.
    let outsider_skill: String =
        sqlx::query_scalar("SELECT id FROM skills WHERE company_id = ? LIMIT 1")
            .bind(&fixture.other_company)
            .fetch_one(fixture.app.database().pool())
            .await
            .expect("habilidade da outra empresa");
    let outcome = fixture.route(None, &[&outsider_skill]).await;
    assert!(outcome.candidates.is_empty());
    assert!(outcome.recommended_employee_id.is_none());
    let reason = outcome.no_candidate_reason.expect("motivo explícito");
    assert!(reason.contains("sem candidato"), "{reason}");
    assert!(reason.contains("publicadas nesta empresa"), "{reason}");

    // Departamento de outra empresa é recusa, não filtro vazio.
    let outsider_department: String =
        sqlx::query_scalar("SELECT id FROM departments WHERE company_id = ? LIMIT 1")
            .bind(&fixture.other_company)
            .fetch_one(fixture.app.database().pool())
            .await
            .expect("departamento da outra empresa");
    assert!(fixture
        .app
        .owner_route_demand(
            &fixture.company,
            Some(&outsider_department),
            &[fixture.fiscal_skill.clone()],
        )
        .await
        .is_err());

    fixture.cleanup().await;
}

#[tokio::test]
async fn sem_candidato_com_motivo() {
    let fixture = Fixture::new("sem-candidato").await;

    // Habilidade publicada, mas ninguém vinculado.
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert!(outcome.candidates.is_empty());
    let reason = outcome.no_candidate_reason.expect("motivo explícito");
    assert!(reason.contains("sem candidato"), "{reason}");
    assert!(reason.contains("nenhum funcionário"), "{reason}");

    // Habilidade inexistente: motivo de não publicada, sem erro.
    let outcome = fixture.route(None, &["habilidade-que-nao-existe"]).await;
    assert!(outcome.candidates.is_empty());
    let reason = outcome.no_candidate_reason.expect("motivo explícito");
    assert!(reason.contains("publicadas nesta empresa"), "{reason}");

    // Sem habilidade requerida declarada, a consulta é recusada:
    // roteamento não escolhe ninguém no escuro.
    assert!(fixture
        .app
        .owner_route_demand(&fixture.company, None, &[])
        .await
        .is_err());

    fixture.cleanup().await;
}

#[tokio::test]
async fn inativos_e_estado_impeditivo_excluidos() {
    let fixture = Fixture::new("exclusoes").await;
    Fixture::assign(&fixture.app, &fixture.ana, &fixture.fiscal_skill).await;
    Fixture::assign(&fixture.app, &fixture.bia, &fixture.fiscal_skill).await;
    Fixture::assign(&fixture.app, &fixture.caio, &fixture.fiscal_skill).await;

    // Estado operacional impeditivo: Bia suspensa sai da rota.
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.bia,
            OperationalState::Suspended,
            "suspensão em teste de roteamento",
            None,
        )
        .await
        .expect("suspender bia");
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert_eq!(
        candidate_ids(&outcome),
        [fixture.ana.as_str(), fixture.caio.as_str()]
    );

    // Funcionário inativo sai da rota.
    fixture
        .app
        .owner_deactivate_employee(&fixture.ana)
        .await
        .expect("desativar ana");
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert_eq!(candidate_ids(&outcome), [fixture.caio.as_str()]);

    // Departamento inativo exclui quem é dele; sobra ninguém e o
    // motivo nomeia os impedimentos de quem tem a habilidade.
    sqlx::query("UPDATE departments SET status = 'inactive' WHERE id = ?")
        .bind(&fixture.other_department)
        .execute(fixture.app.database().pool())
        .await
        .expect("inativar departamento");
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert!(outcome.candidates.is_empty());
    let reason = outcome.no_candidate_reason.expect("motivo explícito");
    assert!(reason.contains("sem candidato"), "{reason}");
    assert!(reason.contains("departamento inativo"), "{reason}");
    assert!(reason.contains("funcionário inativo"), "{reason}");
    assert!(reason.contains("estado operacional impeditivo"), "{reason}");

    fixture.cleanup().await;
}

#[tokio::test]
async fn cargo_inativo_exclui_e_habilidade_descontinuada_nao_conta() {
    let fixture = Fixture::new("cargo-inativo").await;
    Fixture::assign(&fixture.app, &fixture.ana, &fixture.fiscal_skill).await;
    Fixture::assign(&fixture.app, &fixture.caio, &fixture.fiscal_skill).await;

    // Cargo inativo do Caio exclui só ele.
    sqlx::query(
        "UPDATE positions SET status = 'inactive' \
         WHERE id = (SELECT position_id FROM employees WHERE id = ?)",
    )
    .bind(&fixture.caio)
    .execute(fixture.app.database().pool())
    .await
    .expect("inativar cargo");
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert_eq!(candidate_ids(&outcome), [fixture.ana.as_str()]);

    // Versão descontinuada deixa de ser publicada: ninguém conta
    // com ela e o motivo é o de não publicada nesta empresa.
    fixture
        .app
        .owner_transition_skill_version(&fixture.fiscal_skill, 1, "retired")
        .await
        .expect("descontinuar habilidade");
    let outcome = fixture.route(None, &[&fixture.fiscal_skill]).await;
    assert!(outcome.candidates.is_empty());
    let reason = outcome.no_candidate_reason.expect("motivo explícito");
    assert!(reason.contains("publicadas nesta empresa"), "{reason}");

    fixture.cleanup().await;
}
