//! Contratos da biblioteca de habilidades (migration 022, issue #39):
//! ciclo de vida de versões, guards de vínculo, herança na contratação e view ativa.

use crate::Database;
use sqlx::SqlitePool;

/// Abre um banco descartável com todas as migrations aplicadas (inclui a 022).
async fn abrir_banco(nome: &str) -> (Database, std::path::PathBuf) {
    let arquivo = std::env::temp_dir().join(format!(
        "tina-skill-library-{}-{}.db",
        nome,
        uuid::Uuid::new_v4()
    ));
    let db = Database::open(&arquivo).await.unwrap();
    (db, arquivo)
}

async fn executar(pool: &SqlitePool, sql: &str) {
    sqlx::query(sql).execute(pool).await.unwrap();
}

async fn deve_falhar(pool: &SqlitePool, sql: &str) {
    assert!(
        sqlx::query(sql).execute(pool).await.is_err(),
        "esperava rejeição para: {sql}"
    );
}

async fn contar(pool: &SqlitePool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Duas empresas com departamento e cargo cada; habilidades s1 (c1) e s2 (c2) em draft.
async fn semear(pool: &SqlitePool) {
    for sql in [
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES ('i1', 'I', '/tmp/tina-skill-i1', '1', 'o1')",
        "INSERT INTO companies (id, installation_id, name) VALUES ('c1', 'i1', 'C1')",
        "INSERT INTO companies (id, installation_id, name) VALUES ('c2', 'i1', 'C2')",
        "INSERT INTO departments (id, company_id, name, code) VALUES ('d1', 'c1', 'D1', 'D1')",
        "INSERT INTO departments (id, company_id, name, code) VALUES ('d2', 'c2', 'D2', 'D2')",
        "INSERT INTO positions (id, department_id, name) VALUES ('p1', 'd1', 'P1')",
        "INSERT INTO positions (id, department_id, name) VALUES ('p2', 'd2', 'P2')",
        "INSERT INTO skills (id, company_id, name, objective) VALUES ('s1', 'c1', 'S1', 'Obj1')",
        "INSERT INTO skills (id, company_id, name, objective) VALUES ('s2', 'c2', 'S2', 'Obj2')",
        "INSERT INTO skill_versions (skill_id, version, manifest, status) \
         VALUES ('s1', 1, '{\"steps\":[\"a\"]}', 'draft')",
        "INSERT INTO skill_versions (skill_id, version, manifest, status) \
         VALUES ('s2', 1, '{\"steps\":[\"b\"]}', 'draft')",
    ] {
        executar(pool, sql).await;
    }
}

/// Percorre o caminho válido draft -> validated -> published.
async fn publicar(pool: &SqlitePool, skill_id: &str, version: i64) {
    executar(
        pool,
        &format!(
            "UPDATE skill_versions SET status='validated' WHERE skill_id='{skill_id}' AND version={version}"
        ),
    )
    .await;
    executar(
        pool,
        &format!(
            "UPDATE skill_versions SET status='published' WHERE skill_id='{skill_id}' AND version={version}"
        ),
    )
    .await;
}

#[tokio::test]
async fn ciclo_de_vida_sem_saltos_nem_ressurreicao() {
    let (db, _arquivo) = abrir_banco("ciclo").await;
    let pool = db.pool();
    semear(pool).await;

    // Versão nova só nasce em draft.
    deve_falhar(
        pool,
        "INSERT INTO skill_versions (skill_id, version, manifest, status) \
         VALUES ('s1', 2, '{}', 'published')",
    )
    .await;
    // Saltos a partir de draft são rejeitados.
    deve_falhar(
        pool,
        "UPDATE skill_versions SET status='published' WHERE skill_id='s1' AND version=1",
    )
    .await;
    deve_falhar(
        pool,
        "UPDATE skill_versions SET status='retired' WHERE skill_id='s1' AND version=1",
    )
    .await;
    // Caminho válido, sem retorno.
    executar(
        pool,
        "UPDATE skill_versions SET status='validated' WHERE skill_id='s1' AND version=1",
    )
    .await;
    deve_falhar(
        pool,
        "UPDATE skill_versions SET status='draft' WHERE skill_id='s1' AND version=1",
    )
    .await;
    deve_falhar(
        pool,
        "UPDATE skill_versions SET status='retired' WHERE skill_id='s1' AND version=1",
    )
    .await;
    executar(
        pool,
        "UPDATE skill_versions SET status='published' WHERE skill_id='s1' AND version=1",
    )
    .await;
    deve_falhar(
        pool,
        "UPDATE skill_versions SET status='validated' WHERE skill_id='s1' AND version=1",
    )
    .await;
    executar(
        pool,
        "UPDATE skill_versions SET status='retired' WHERE skill_id='s1' AND version=1",
    )
    .await;
    // Versão descontinuada não ressuscita.
    deve_falhar(
        pool,
        "UPDATE skill_versions SET status='published' WHERE skill_id='s1' AND version=1",
    )
    .await;
    let status: String =
        sqlx::query_scalar("SELECT status FROM skill_versions WHERE skill_id='s1' AND version=1")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(status, "retired");
}

#[tokio::test]
async fn manifesto_imutavel_fora_de_draft() {
    let (db, _arquivo) = abrir_banco("manifesto").await;
    let pool = db.pool();
    semear(pool).await;

    // Em draft o manifesto pode mudar.
    executar(
        pool,
        "UPDATE skill_versions SET manifest='{\"steps\":[\"a2\"]}' WHERE skill_id='s1' AND version=1",
    )
    .await;
    executar(
        pool,
        "UPDATE skill_versions SET status='validated' WHERE skill_id='s1' AND version=1",
    )
    .await;
    // Fora de draft, nem sozinho nem junto com a transição.
    deve_falhar(
        pool,
        "UPDATE skill_versions SET manifest='{\"x\":1}' WHERE skill_id='s1' AND version=1",
    )
    .await;
    deve_falhar(
        pool,
        "UPDATE skill_versions SET manifest='{\"x\":2}', status='published' \
         WHERE skill_id='s1' AND version=1",
    )
    .await;
    executar(
        pool,
        "UPDATE skill_versions SET status='published' WHERE skill_id='s1' AND version=1",
    )
    .await;
    deve_falhar(
        pool,
        "UPDATE skill_versions SET manifest='{\"steps\":[\"adulterado\"]}' \
         WHERE skill_id='s1' AND version=1",
    )
    .await;
    // A identidade da versão também é imutável.
    deve_falhar(
        pool,
        "UPDATE skill_versions SET version=9 WHERE skill_id='s1' AND version=1",
    )
    .await;
    let manifesto: String =
        sqlx::query_scalar("SELECT manifest FROM skill_versions WHERE skill_id='s1' AND version=1")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(manifesto, "{\"steps\":[\"a2\"]}");
}

#[tokio::test]
async fn guards_de_vinculo_exigem_publicada_mesma_empresa_e_cargo_ativo() {
    let (db, _arquivo) = abrir_banco("guards").await;
    let pool = db.pool();
    semear(pool).await;

    // Draft e validated não vinculam.
    deve_falhar(pool, "INSERT INTO position_skills VALUES ('p1', 's1', 1)").await;
    executar(
        pool,
        "UPDATE skill_versions SET status='validated' WHERE skill_id='s1' AND version=1",
    )
    .await;
    deve_falhar(pool, "INSERT INTO position_skills VALUES ('p1', 's1', 1)").await;
    executar(
        pool,
        "UPDATE skill_versions SET status='published' WHERE skill_id='s1' AND version=1",
    )
    .await;
    // Publicada na mesma empresa vincula; cross-company não.
    executar(pool, "INSERT INTO position_skills VALUES ('p1', 's1', 1)").await;
    deve_falhar(pool, "INSERT INTO position_skills VALUES ('p2', 's1', 1)").await;
    // Cargo ou departamento inativo não recebe vínculo novo.
    executar(
        pool,
        "INSERT INTO positions (id, department_id, name, status) \
         VALUES ('p9', 'd1', 'P9', 'inactive')",
    )
    .await;
    deve_falhar(pool, "INSERT INTO position_skills VALUES ('p9', 's1', 1)").await;
    executar(
        pool,
        "INSERT INTO departments (id, company_id, name, code, status) \
         VALUES ('d9', 'c1', 'D9', 'D9', 'inactive')",
    )
    .await;
    executar(
        pool,
        "INSERT INTO positions (id, department_id, name) VALUES ('p8', 'd9', 'P8')",
    )
    .await;
    deve_falhar(pool, "INSERT INTO position_skills VALUES ('p8', 's1', 1)").await;
    // Vínculo não se edita no lugar: remover e recriar.
    deve_falhar(
        pool,
        "UPDATE position_skills SET version=1 WHERE position_id='p1'",
    )
    .await;
}

#[tokio::test]
async fn contratacao_herda_mesma_empresa_e_pula_cross_company() {
    let (db, _arquivo) = abrir_banco("contratacao").await;
    let pool = db.pool();
    semear(pool).await;
    publicar(pool, "s1", 1).await;
    executar(pool, "INSERT INTO position_skills VALUES ('p1', 's1', 1)").await;

    // A empresa da habilidade com vínculos não muda.
    deve_falhar(pool, "UPDATE skills SET company_id='c2' WHERE id='s1'").await;

    // Contratação ativa herda a habilidade publicada do cargo.
    executar(
        pool,
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('e1', 'p1', 'E1', 'm', 'active', 1)",
    )
    .await;
    assert_eq!(
        contar(
            pool,
            "SELECT COUNT(*) FROM skill_assignments \
             WHERE employee_id='e1' AND skill_id='s1' AND origin='hiring'"
        )
        .await,
        1
    );

    // Mover o departamento torna o vínculo cross-company; contratar não aborta
    // nem herda o vínculo incompatível.
    executar(pool, "UPDATE departments SET company_id='c2' WHERE id='d1'").await;
    executar(
        pool,
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('e2', 'p1', 'E2', 'm', 'active', 1)",
    )
    .await;
    assert_eq!(
        contar(
            pool,
            "SELECT COUNT(*) FROM skill_assignments WHERE employee_id='e2'"
        )
        .await,
        0
    );

    // Com vínculo válido na nova empresa, a herança volta a funcionar só para ele.
    publicar(pool, "s2", 1).await;
    executar(pool, "INSERT INTO position_skills VALUES ('p1', 's2', 1)").await;
    executar(
        pool,
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('e3', 'p1', 'E3', 'm', 'active', 1)",
    )
    .await;
    let herdadas: Vec<String> = sqlx::query_scalar(
        "SELECT skill_id FROM skill_assignments WHERE employee_id='e3' ORDER BY skill_id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(herdadas, vec!["s2".to_string()]);
}

#[tokio::test]
async fn ativacao_posterior_herda_sem_duplicar() {
    let (db, _arquivo) = abrir_banco("ativacao").await;
    let pool = db.pool();
    semear(pool).await;
    publicar(pool, "s1", 1).await;
    executar(pool, "INSERT INTO position_skills VALUES ('p1', 's1', 1)").await;

    executar(
        pool,
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('e1', 'p1', 'E1', 'm', 'inactive', 0)",
    )
    .await;
    assert_eq!(
        contar(
            pool,
            "SELECT COUNT(*) FROM skill_assignments WHERE employee_id='e1'"
        )
        .await,
        0
    );
    executar(
        pool,
        "UPDATE employees SET status='active', is_active=1 WHERE id='e1'",
    )
    .await;
    assert_eq!(
        contar(
            pool,
            "SELECT COUNT(*) FROM skill_assignments WHERE employee_id='e1'"
        )
        .await,
        1
    );
    // Desativar e reativar não duplica a atribuição.
    executar(
        pool,
        "UPDATE employees SET status='inactive', is_active=0 WHERE id='e1'",
    )
    .await;
    executar(
        pool,
        "UPDATE employees SET status='active', is_active=1 WHERE id='e1'",
    )
    .await;
    assert_eq!(
        contar(
            pool,
            "SELECT COUNT(*) FROM skill_assignments WHERE employee_id='e1'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn view_ativa_fecha_com_retirada_e_inativacao() {
    let (db, _arquivo) = abrir_banco("view").await;
    let pool = db.pool();
    semear(pool).await;
    publicar(pool, "s1", 1).await;
    executar(pool, "INSERT INTO position_skills VALUES ('p1', 's1', 1)").await;
    executar(
        pool,
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('e1', 'p1', 'E1', 'm', 'active', 1)",
    )
    .await;
    assert_eq!(
        contar(pool, "SELECT COUNT(*) FROM active_employee_skills").await,
        1
    );

    // Atribuição manual de treinamento para funcionário ativo é aceita;
    // para inativo, rejeitada. Atribuição não se edita no lugar.
    executar(
        pool,
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('e2', 'p1', 'E2', 'm', 'inactive', 0)",
    )
    .await;
    deve_falhar(
        pool,
        "INSERT INTO skill_assignments (employee_id, skill_id, version, origin, justification) \
         VALUES ('e2', 's1', 1, 'training', 'Treinamento')",
    )
    .await;
    deve_falhar(
        pool,
        "UPDATE skill_assignments SET version=1 WHERE employee_id='e1'",
    )
    .await;

    // Descontinuar a versão fecha a view; inativar o funcionário também.
    executar(
        pool,
        "UPDATE skill_versions SET status='retired' WHERE skill_id='s1' AND version=1",
    )
    .await;
    assert_eq!(
        contar(pool, "SELECT COUNT(*) FROM active_employee_skills").await,
        0
    );
}

#[tokio::test]
async fn migration_022_e_idempotente() {
    let (db, _arquivo) = abrir_banco("idempotencia").await;
    let pool = db.pool();
    semear(pool).await;

    // Reaplicar o script da 022 sobre o banco já migrado não falha nem
    // enfraquece os guards.
    sqlx::raw_sql(include_str!("../../migration/022_skill_library.sql"))
        .execute(pool)
        .await
        .unwrap();
    deve_falhar(
        pool,
        "UPDATE skill_versions SET status='published' WHERE skill_id='s1' AND version=1",
    )
    .await;
    publicar(pool, "s1", 1).await;
    executar(pool, "INSERT INTO position_skills VALUES ('p1', 's1', 1)").await;
}
