//! Testes da identidade estável e isolamento dos chats individuais (#76).

use crate::TinaApp;
use std::path::Path;

fn cleanup(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

#[tokio::test]
async fn employee_chats_are_isolated_persistent_and_distinct_from_central_chat() {
    let path = std::env::temp_dir().join(format!("tina-employee-chat-{}.db", uuid::Uuid::new_v4()));
    let app = TinaApp::initialize_at(&path, "employee-chat-install", "employee-chat-owner")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();

    let company = app.owner_create_company("Empresa dos chats").await.unwrap();
    let department = app
        .owner_create_department(&company.id, "CHAT", "Departamento", None)
        .await
        .unwrap();
    let position = app
        .owner_create_position(&department.id, "Analista", 1, 100, None)
        .await
        .unwrap();
    let first = app
        .owner_create_employee(&position.id, "Ana Chat", None, None)
        .await
        .unwrap();
    let second = app
        .owner_create_employee(&position.id, "Bruno Chat", None, None)
        .await
        .unwrap();

    let central = app.owner_create_chat("Chat central").await.unwrap();
    let first_session = app
        .owner_create_employee_chat(&first.id, "Atendimento")
        .await
        .unwrap();
    app.lock_owner().unwrap();
    assert!(
        app.owner_list_employee_chats(&first.id).await.is_err(),
        "consultar sessões exige autenticação do proprietário"
    );
    app.unlock_owner_for_test().unwrap();

    assert_eq!(first_session.employee_id, first.id);
    assert_eq!(first_session.title, "Atendimento");

    let message_id = uuid::Uuid::new_v4().to_string();
    app.owner_append_employee_chat_message(
        &first.id,
        &first_session.id,
        &message_id,
        "Preciso revisar este contrato.",
    )
    .await
    .unwrap();

    let renamed = app
        .owner_rename_employee_chat(&first.id, &first_session.id, "Atendimento jurídico")
        .await
        .unwrap();
    assert_eq!(renamed.title, "Atendimento jurídico");

    let continuation = app
        .owner_continue_employee_chat(&first.id, &first_session.id)
        .await
        .unwrap();
    assert_eq!(
        continuation.continued_from_session_id.as_deref(),
        Some(first_session.id.as_str())
    );
    assert!(continuation.archived_at.is_none());
    let source_after_continue = app
        .owner_list_employee_chats(&first.id)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.id == first_session.id)
        .unwrap();
    assert!(source_after_continue.archived_at.is_some());
    let preserved = app
        .owner_employee_chat_messages(&first.id, &first_session.id)
        .await
        .unwrap();
    assert_eq!(preserved.len(), 1, "arquivar/continuar preserva mensagens");
    assert!(
        app.owner_append_employee_chat_message(
            &first.id,
            &first_session.id,
            &uuid::Uuid::new_v4().to_string(),
            "não deve gravar",
        )
        .await
        .is_err(),
        "sessão arquivada não aceita novas mensagens"
    );

    let reopened = app
        .owner_reopen_employee_chat(&first.id, &first_session.id)
        .await
        .unwrap();
    assert!(reopened.archived_at.is_none());
    let continuation_after_reopen = app
        .owner_list_employee_chats(&first.id)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.id == continuation.id)
        .unwrap();
    assert!(
        continuation_after_reopen.archived_at.is_some(),
        "reabrir arquiva a sessão ativa anterior"
    );

    app.owner_archive_employee_chat(&first.id, &first_session.id)
        .await
        .unwrap();
    assert_eq!(
        app.owner_list_employee_chats(&first.id)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(app
        .owner_list_employee_chats(&second.id)
        .await
        .unwrap()
        .is_empty());
    assert!(app
        .owner_employee_chat_messages(&second.id, &first_session.id)
        .await
        .is_err());
    assert!(app
        .owner_append_employee_chat_message(
            &second.id,
            &first_session.id,
            &uuid::Uuid::new_v4().to_string(),
            "Mensagem cruzada",
        )
        .await
        .is_err());

    let central_employee_id: Option<String> =
        sqlx::query_scalar("SELECT employee_id FROM chat_sessions WHERE id = ?")
            .bind(&central.id)
            .fetch_one(app.database().pool())
            .await
            .unwrap();
    assert_eq!(central_employee_id, None, "chat central permanece separado");

    // A identidade da sessão é imutável até por SQL direto.
    let reassignment = sqlx::query("UPDATE chat_sessions SET employee_id = ? WHERE id = ?")
        .bind(&second.id)
        .bind(&first_session.id)
        .execute(app.database().pool())
        .await;
    assert!(reassignment.is_err());

    // Funcionário inativo mantém acesso histórico do proprietário, mas não
    // pode receber uma sessão operacional nova.
    app.owner_deactivate_employee(&first.id).await.unwrap();
    assert_eq!(
        app.owner_list_employee_chats(&first.id)
            .await
            .unwrap()
            .len(),
        2,
        "desativar o funcionário preserva todas as sessões, inclusive arquivadas"
    );
    assert!(app
        .owner_create_employee_chat(&first.id, "Nova sessão")
        .await
        .is_err());

    drop(app);

    // O vínculo e as mensagens sobrevivem ao reinício do banco.
    let reopened = TinaApp::initialize_at(&path, "employee-chat-install", "employee-chat-owner")
        .await
        .unwrap();
    reopened.unlock_owner_for_test().unwrap();
    let sessions = reopened.owner_list_employee_chats(&first.id).await.unwrap();
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().any(|row| row.id == first_session.id));
    assert!(sessions.iter().any(|row| row.id == continuation.id));
    let messages = reopened
        .owner_employee_chat_messages(&first.id, &first_session.id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].content, "Preciso revisar este contrato.");

    drop(reopened);
    cleanup(&path);
}

#[tokio::test]
async fn employee_chat_creation_rejects_an_employee_from_another_installation() {
    let path_a =
        std::env::temp_dir().join(format!("tina-employee-chat-a-{}.db", uuid::Uuid::new_v4()));
    let path_b =
        std::env::temp_dir().join(format!("tina-employee-chat-b-{}.db", uuid::Uuid::new_v4()));

    let app_a = TinaApp::initialize_at(&path_a, "employee-chat-a", "owner-a")
        .await
        .unwrap();
    app_a.unlock_owner_for_test().unwrap();
    let company = app_a.owner_create_company("Empresa A").await.unwrap();
    let department = app_a
        .owner_create_department(&company.id, "A", "Departamento A", None)
        .await
        .unwrap();
    let position = app_a
        .owner_create_position(&department.id, "Cargo A", 1, 100, None)
        .await
        .unwrap();
    let employee = app_a
        .owner_create_employee(&position.id, "Funcionário A", None, None)
        .await
        .unwrap();

    let app_b = TinaApp::initialize_at(&path_b, "employee-chat-b", "owner-b")
        .await
        .unwrap();
    app_b.unlock_owner_for_test().unwrap();
    assert!(app_b
        .owner_create_employee_chat(&employee.id, "Tentativa cruzada")
        .await
        .is_err());

    drop(app_a);
    drop(app_b);
    cleanup(&path_a);
    cleanup(&path_b);
}

#[tokio::test]
async fn concurrent_new_chats_leave_exactly_one_active_session() {
    let path = std::env::temp_dir().join(format!(
        "tina-employee-chat-race-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = TinaApp::initialize_at(&path, "employee-chat-race", "employee-chat-race-owner")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();
    let company = app
        .owner_create_company("Empresa concorrência")
        .await
        .unwrap();
    let department = app
        .owner_create_department(&company.id, "RACE", "Departamento", None)
        .await
        .unwrap();
    let position = app
        .owner_create_position(&department.id, "Analista", 1, 100, None)
        .await
        .unwrap();
    let employee = app
        .owner_create_employee(&position.id, "Funcionário concorrência", None, None)
        .await
        .unwrap();
    let initial = app
        .owner_create_employee_chat(&employee.id, "Inicial")
        .await
        .unwrap();

    let (first, second) = tokio::join!(
        app.owner_start_employee_chat(&employee.id, Some(&initial.id)),
        app.owner_start_employee_chat(&employee.id, Some(&initial.id))
    );
    assert!(
        first.is_ok() || second.is_ok(),
        "ao menos uma transição deve concluir"
    );
    let active: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_sessions
         WHERE installation_id=? AND employee_id=? AND archived_at IS NULL",
    )
    .bind("employee-chat-race")
    .bind(&employee.id)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(
        active, 1,
        "o índice e as transações impedem sessões ativas duplicadas"
    );

    drop(app);
    cleanup(&path);
}
