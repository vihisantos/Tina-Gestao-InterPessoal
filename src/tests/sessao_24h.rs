//! Sessão única de 24h da Tina, proatividade real e grupo por setor.
//! Bancos descartáveis; nenhuma credencial real.

use std::path::PathBuf;

use crate::core::operational_state::OperationalState;

fn cleanup(path: &PathBuf) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

async fn new_app(label: &str) -> (crate::TinaApp, PathBuf) {
    let path = std::env::temp_dir().join(format!(
        "tina-sessao24h-{label}-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = crate::TinaApp::initialize_at(&path, "sessao24h-install", "sessao24h-owner")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();
    (app, path)
}

#[tokio::test]
async fn tina_session_is_unique_archives_after_24h_and_continues_linked() {
    let (app, path) = new_app("unique").await;

    // Sem pendência real e sem sessão, nada nasce: cumprimentos.
    let state = app.owner_tina_session_state().await.unwrap();
    assert!(state.active.is_none());
    assert!(!state.proactive_started);

    let first = app.owner_create_chat("Primeira sessão").await.unwrap();
    app.owner_append_chat_message(&first.id, "oi Tina")
        .await
        .unwrap();

    // Começar outra arquiva a anterior: Tina é uma só.
    let second = app.owner_create_chat("Segunda sessão").await.unwrap();
    let state = app.owner_tina_session_state().await.unwrap();
    assert_eq!(state.active.unwrap().id, second.id);
    assert_eq!(state.archived.len(), 1);
    assert_eq!(state.archived[0].id, first.id);
    assert_eq!(state.archived[0].message_count, 1);
    assert_eq!(state.archived[0].preview.as_deref(), Some("oi Tina"));

    // Mensagem do proprietário não entra em arquivada.
    assert!(app
        .owner_append_chat_message(&first.id, "voltei")
        .await
        .is_err());

    // Vencidas as 24h da criação, arquiva sozinha na próxima leitura.
    sqlx::query("UPDATE chat_sessions SET created_at = datetime('now', '-25 hours') WHERE id = ?")
        .bind(&second.id)
        .execute(app.database().pool())
        .await
        .unwrap();
    let state = app.owner_tina_session_state().await.unwrap();
    assert!(state.active.is_none(), "sessão vencida arquiva sozinha");
    assert_eq!(state.archived.len(), 2);

    // Continuar cria sessão nova vinculada, sem ressuscitar a origem.
    let continued = app.owner_continue_tina_session(&first.id).await.unwrap();
    assert_eq!(
        continued.continued_from_session_id.as_deref(),
        Some(first.id.as_str())
    );
    assert!(continued.archived_at.is_none());
    let state = app.owner_tina_session_state().await.unwrap();
    assert_eq!(state.active.unwrap().id, continued.id);
    assert!(state
        .archived
        .iter()
        .any(|session| session.id == first.id && session.archived_at.is_some()));

    drop(app);
    cleanup(&path);
}

#[tokio::test]
async fn proactive_session_starts_once_with_real_pending_and_never_without() {
    let (app, path) = new_app("proactive").await;

    let company = app.owner_create_company("Empresa Proativa").await.unwrap();
    let department = app
        .owner_create_department(&company.id, "OPS", "Operação", None)
        .await
        .unwrap();
    let position = app
        .owner_create_position(&department.id, "Analista", 1, 100, None)
        .await
        .unwrap();
    let employee = app
        .owner_create_employee(&position.id, "Funcionária Suspensa", None, None)
        .await
        .unwrap();
    app.owner_transition_employee_state(
        &employee.id,
        OperationalState::Suspended,
        "Suspensão para a sonda de proatividade",
        None,
    )
    .await
    .unwrap();

    // Com pendência real e nenhuma sessão ativa, a Tina começa.
    let state = app.owner_tina_session_state().await.unwrap();
    assert!(state.proactive_started);
    let active = state.active.clone().unwrap();
    let messages = app.owner_chat_messages(&active.id).await.unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].role, "assistant");
    assert!(
        messages[0].content.contains("1 funcionário suspenso"),
        "primeira mensagem só com a contagem real: {}",
        messages[0].content
    );

    // Abrir de novo não duplica sessão nem mensagem.
    let again = app.owner_tina_session_state().await.unwrap();
    assert!(!again.proactive_started);
    assert_eq!(again.active.unwrap().id, active.id);
    assert_eq!(app.owner_chat_messages(&active.id).await.unwrap().len(), 1);

    drop(app);
    cleanup(&path);
}

#[tokio::test]
async fn group_chat_persists_author_and_rejects_outsiders() {
    let (app, path) = new_app("group").await;

    let company = app.owner_create_company("Empresa Grupo").await.unwrap();
    let department = app
        .owner_create_department(&company.id, "ATD", "Atendimento", None)
        .await
        .unwrap();
    let other_department = app
        .owner_create_department(&company.id, "FIN", "Financeiro", None)
        .await
        .unwrap();
    let position = app
        .owner_create_position(&department.id, "Atendente", 1, 100, None)
        .await
        .unwrap();
    let other_position = app
        .owner_create_position(&other_department.id, "Analista", 1, 100, None)
        .await
        .unwrap();
    let member = app
        .owner_create_employee(&position.id, "Lia Grupo", None, None)
        .await
        .unwrap();
    let outsider = app
        .owner_create_employee(&other_position.id, "Fora do Setor", None, None)
        .await
        .unwrap();

    let group = app.owner_open_group_chat(&department.id).await.unwrap();
    let reopened = app.owner_open_group_chat(&department.id).await.unwrap();
    assert_eq!(group.id, reopened.id, "reabrir não duplica o grupo");

    let mine = app
        .owner_append_group_chat_message(
            &department.id,
            &uuid::Uuid::new_v4().to_string(),
            "bom dia, grupo",
        )
        .await
        .unwrap();
    assert!(mine.author_employee_id.is_none());

    let reply = app
        .owner_append_group_chat_reply(
            &department.id,
            &member.id,
            &uuid::Uuid::new_v4().to_string(),
            "Bom dia! Fila zerada por aqui.",
        )
        .await
        .unwrap();
    assert_eq!(
        reply.author_employee_id.as_deref(),
        Some(member.id.as_str())
    );
    assert_eq!(reply.author_name.as_deref(), Some("Lia Grupo"));
    assert_eq!(reply.author_position.as_deref(), Some("Atendente"));

    // Funcionário de outro setor não responde neste grupo.
    assert!(app
        .owner_append_group_chat_reply(
            &department.id,
            &outsider.id,
            &uuid::Uuid::new_v4().to_string(),
            "invadindo",
        )
        .await
        .is_err());

    let history = app.owner_group_chat_messages(&department.id).await.unwrap();
    assert_eq!(history.len(), 2);

    // Grupo não vaza para o histórico da Tina nem aceita mensagem dela.
    let state = app.owner_tina_session_state().await.unwrap();
    assert!(state.active.is_none());
    assert!(state.archived.is_empty());
    assert!(app.owner_chat_messages(&group.id).await.unwrap().is_empty());

    // Setor inexistente não abre grupo.
    assert!(app
        .owner_open_group_chat(&uuid::Uuid::new_v4().to_string())
        .await
        .is_err());

    drop(app);
    cleanup(&path);
}
