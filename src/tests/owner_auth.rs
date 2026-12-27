//! Testes offline da tela de portão e do kit de recuperação, sem depender
//! do cofre Windows (bancos descartáveis; a parte de cofre é Windows-only).

use std::borrow::Cow;
use std::path::PathBuf;

use sqlx::migrate::{Migration, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::core::authorization::Operation;
use crate::TinaApp;
use uuid::Uuid;

const SENHA: &str = "UmaSenhaForteLocal-2026!";
const SENHA_NOVA: &str = "OutraSenhaForteLocal-2027!";

fn temp_app_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tina-gate-{name}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("tina.db")
}

async fn seeded_app(name: &str) -> (TinaApp, String, PathBuf) {
    let path = temp_app_path(name);
    // Instalação única por teste: no Windows, recuperação e reset tocam a
    // entrada do cofre indexada pelo installation_id, e os testes rodam em
    // paralelo. Id compartilhado faz o reset de um teste apagar a entrada
    // que a recuperação de outro acabou de gravar (corrida no CI Windows).
    let installation_id = format!("gate-installation-{}", Uuid::new_v4());
    let app = TinaApp::initialize_at(&path, &installation_id, "gate-owner")
        .await
        .unwrap();
    let recovery_key = app.seed_owner_for_test("Vitor", SENHA).await.unwrap();
    (app, recovery_key, path)
}

async fn audit_count(app: &TinaApp, action: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events          WHERE entity_type = 'owner_account' AND action = ? AND outcome = 'success'",
    )
    .bind(action)
    .fetch_one(app.database().pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn owner_is_locked_before_registration_and_weak_password_is_rejected() {
    let path = std::env::temp_dir().join(format!("tina-owner-test-{}.db", Uuid::new_v4()));
    let app = TinaApp::initialize_at(&path, "owner-first-run", "owner-uuid")
        .await
        .expect("SQLite de teste deveria inicializar");

    let status = app.owner_status().await.unwrap();
    assert!(!status.configured);
    assert!(!status.unlocked);
    assert_eq!(status.display_name, None);
    assert!(app.require_owner(Operation::Read).is_err());
    assert!(app.require_owner(Operation::Write).is_err());
    assert!(app.owner_database(Operation::Read).is_err());
    assert!(app.owner_database(Operation::Write).is_err());
    assert!(app.create_owner_account("A", "123").await.is_err());
    assert!(!app.owner_status().await.unwrap().configured);
    assert!(app.sign_in_owner("123").await.is_err());
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "Teste manual: requer Windows Credential Manager disponível no perfil da sessão"]
async fn windows_vault_creates_256_bit_key_and_requires_password_after_restart() {
    let identity = Uuid::new_v4().to_string();
    let path = std::env::temp_dir().join(format!("tina-owner-vault-{}.db", identity));
    let app = TinaApp::initialize_at(&path, &identity, "owner-id")
        .await
        .unwrap();

    let recovery_key = app
        .create_owner_account("Proprietário", "UmaSenhaForteLocal-2026!")
        .await
        .unwrap();
    assert_eq!(recovery_key.split('-').count(), 8);
    assert!(app.owner_status().await.unwrap().recovery_configured);
    assert!(app.owner_status().await.unwrap().configured);
    assert!(!app.owner_unlocked().unwrap());
    assert!(app.sign_in_owner("SenhaErrada").await.is_err());
    assert!(app.require_owner(Operation::Read).is_err());
    app.sign_in_owner("UmaSenhaForteLocal-2026!").await.unwrap();
    assert!(app.require_owner(Operation::Write).is_ok());
    assert!(app.owner_database(Operation::Write).is_ok());
    assert!(app.require_owner(Operation::ChangeOwner).is_err());

    let entry = keyring::Entry::new("Tina/owner/database-key/v1", &identity).unwrap();
    let key = entry.get_password().unwrap();
    assert_eq!(key.len(), 64);
    assert!(key.bytes().all(|byte| byte.is_ascii_hexdigit()));
    app.lock_owner().unwrap();
    assert!(!app.owner_unlocked().unwrap());
    assert!(app.owner_database(Operation::Read).is_err());

    drop(app);
    let reopened = TinaApp::initialize_at(&path, &identity, "owner-id")
        .await
        .unwrap();
    assert!(reopened.owner_status().await.unwrap().configured);
    assert!(!reopened.owner_unlocked().unwrap());
    reopened
        .sign_in_owner("UmaSenhaForteLocal-2026!")
        .await
        .unwrap();
    assert!(reopened.require_owner(Operation::Read).is_ok());
    // Simula perda do perfil Windows: recuperar do backup AES-GCM no SQLite
    // usando a senha mestre, sem nunca retornar a chave pelo IPC.
    entry.delete_credential().unwrap();
    reopened.lock_owner().unwrap();
    reopened
        .sign_in_owner("UmaSenhaForteLocal-2026!")
        .await
        .unwrap();
    assert_eq!(entry.get_password().unwrap(), key);

    // Uma chave diferente, mas com 64 dígitos hexadecimais, não é válida.
    entry.set_password(&"ab".repeat(32)).unwrap();
    reopened.lock_owner().unwrap();
    assert!(reopened
        .sign_in_owner("UmaSenhaForteLocal-2026!")
        .await
        .is_err());
    assert!(reopened.require_owner(Operation::Read).is_err());
    entry.set_password(&key).unwrap();
    reopened
        .sign_in_owner("UmaSenhaForteLocal-2026!")
        .await
        .unwrap();

    // Bloqueio temporário deve persistir no SQLite entre instâncias.
    reopened.lock_owner().unwrap();
    for _ in 0..5 {
        assert!(reopened.sign_in_owner("uma-senha-errada").await.is_err());
    }
    assert!(reopened
        .sign_in_owner("UmaSenhaForteLocal-2026!")
        .await
        .is_err());
    drop(reopened);
    let another = TinaApp::initialize_at(&path, &identity, "owner-id")
        .await
        .unwrap();
    assert!(another
        .sign_in_owner("UmaSenhaForteLocal-2026!")
        .await
        .is_err());
    assert!(another.require_owner(Operation::Read).is_err());
    entry.delete_credential().unwrap();
}

#[tokio::test]
async fn status_exposes_lockout_attempts_and_kit_without_secret() {
    let (app, recovery_key, _path) = seeded_app("status").await;
    let status = app.owner_status().await.unwrap();
    assert!(status.configured);
    assert!(!status.unlocked);
    assert_eq!(status.display_name.as_deref(), Some("Vitor"));
    assert_eq!(status.locked_until, None);
    assert_eq!(status.attempts_remaining, Some(5));
    assert!(status.recovery_configured);
    assert_eq!(status.recovery_locked_until, None);
    assert_eq!(status.recovery_attempts_remaining, Some(5));
    // A chave em si nunca fica no banco: só hash Argon2id e cópia cifrada.
    let stored_hash: String =
        sqlx::query_scalar("SELECT recovery_key_hash FROM owner_recovery_kit")
            .fetch_one(app.database().pool())
            .await
            .unwrap();
    assert!(stored_hash.starts_with("$argon2id$"));
    assert!(!stored_hash.contains(&recovery_key.replace('-', "")));

    // Senha errada: erro estruturado com tentativas restantes.
    let error = app.sign_in_owner("senha-errada-123").await.unwrap_err();
    assert_eq!(error.code, "wrong_password");
    assert_eq!(error.attempts_remaining, Some(4));
    assert_eq!(error.locked_until, None);
    assert_eq!(
        app.owner_status().await.unwrap().attempts_remaining,
        Some(4)
    );

    // Na quinta falha o bloqueio liga e o status expõe o fim dele.
    for _ in 0..3 {
        assert_eq!(
            app.sign_in_owner("senha-errada-123")
                .await
                .unwrap_err()
                .code,
            "wrong_password"
        );
    }
    let error = app.sign_in_owner("senha-errada-123").await.unwrap_err();
    assert_eq!(error.code, "locked");
    assert_eq!(error.attempts_remaining, Some(0));
    assert!(error
        .locked_until
        .is_some_and(|until| until > chrono::Utc::now().timestamp()));
    let status = app.owner_status().await.unwrap();
    assert_eq!(status.locked_until, error.locked_until);
    assert_eq!(status.attempts_remaining, Some(0));
    // Nem a senha certa entra durante o bloqueio.
    assert_eq!(app.sign_in_owner(SENHA).await.unwrap_err().code, "locked");
}

#[tokio::test]
async fn recovery_with_key_rotates_password_kit_and_session() {
    let (app, recovery_key, _path) = seeded_app("recovery").await;
    app.unlock_owner_for_test().unwrap();

    // Chave errada conta tentativa, sem trocar nada.
    let wrong = "AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA";
    let error = app
        .recover_owner_access(wrong, SENHA_NOVA)
        .await
        .unwrap_err();
    assert_eq!(error.code, "wrong_recovery_key");
    assert_eq!(error.attempts_remaining, Some(4));

    // Chave certa (digitada em caixa baixa, sem hífens) define senha nova e
    // devolve chave nova uma única vez.
    let typed = recovery_key.to_lowercase().replace('-', " ");
    let new_key = app.recover_owner_access(&typed, SENHA_NOVA).await.unwrap();
    assert_ne!(new_key, recovery_key);
    assert_eq!(new_key.split('-').count(), 8);
    // Sessão encerrada pela recuperação.
    assert!(!app.owner_unlocked().unwrap());
    assert_eq!(audit_count(&app, "access_recovered").await, 1);

    // A chave antiga morreu; a nova recupera de novo.
    assert_eq!(
        app.recover_owner_access(&recovery_key, SENHA)
            .await
            .unwrap_err()
            .code,
        "wrong_recovery_key"
    );
    let third_key = app.recover_owner_access(&new_key, SENHA).await.unwrap();
    assert_ne!(third_key, new_key);
    assert_eq!(audit_count(&app, "access_recovered").await, 2);

    // A senha vigente desembrulha a cópia recifrada: trocar a senha com ela
    // funciona (prova hash + cópia consistentes após a recuperação).
    app.unlock_owner_for_test().unwrap();
    app.change_owner_password(SENHA, SENHA_NOVA).await.unwrap();
}

#[tokio::test]
async fn recovery_rate_limit_is_independent_from_password() {
    let (app, recovery_key, _path) = seeded_app("recovery-limit").await;
    let wrong = "BBBB-BBBB-BBBB-BBBB-BBBB-BBBB-BBBB-BBBB";
    for _ in 0..4 {
        assert_eq!(
            app.recover_owner_access(wrong, SENHA_NOVA)
                .await
                .unwrap_err()
                .code,
            "wrong_recovery_key"
        );
    }
    let error = app
        .recover_owner_access(wrong, SENHA_NOVA)
        .await
        .unwrap_err();
    assert_eq!(error.code, "locked");
    assert!(error.locked_until.is_some());
    // Nem a chave certa recupera durante o bloqueio do kit.
    assert_eq!(
        app.recover_owner_access(&recovery_key, SENHA_NOVA)
            .await
            .unwrap_err()
            .code,
        "locked"
    );
    let status = app.owner_status().await.unwrap();
    assert!(status.recovery_locked_until.is_some());
    assert_eq!(status.recovery_attempts_remaining, Some(0));
    // O bloqueio da senha é independente e segue livre.
    assert_eq!(status.locked_until, None);
    assert_eq!(status.attempts_remaining, Some(5));
}

#[tokio::test]
async fn change_password_and_regenerate_require_session_and_current_password() {
    let (app, recovery_key, _path) = seeded_app("settings").await;

    // Sem sessão desbloqueada, ajustes não mexem em nada.
    assert_eq!(
        app.change_owner_password(SENHA, SENHA_NOVA)
            .await
            .unwrap_err()
            .code,
        "locked_session"
    );
    assert_eq!(
        app.regenerate_owner_recovery_key(SENHA)
            .await
            .unwrap_err()
            .code,
        "locked_session"
    );

    app.unlock_owner_for_test().unwrap();
    // Senha atual errada conta para o rate-limit; senha igual é recusada.
    let error = app
        .change_owner_password("senha-errada-123", SENHA_NOVA)
        .await
        .unwrap_err();
    assert_eq!(error.code, "wrong_password");
    assert_eq!(error.attempts_remaining, Some(4));
    assert_eq!(
        app.change_owner_password(SENHA, SENHA)
            .await
            .unwrap_err()
            .code,
        "same_password"
    );
    app.change_owner_password(SENHA, SENHA_NOVA).await.unwrap();
    assert_eq!(audit_count(&app, "password_changed").await, 1);
    // Sessão continua desbloqueada após a própria troca.
    assert!(app.owner_unlocked().unwrap());

    // Regenerar exige a senha vigente e mata a chave anterior.
    assert_eq!(
        app.regenerate_owner_recovery_key(SENHA)
            .await
            .unwrap_err()
            .code,
        "wrong_password"
    );
    let new_key = app.regenerate_owner_recovery_key(SENHA_NOVA).await.unwrap();
    assert_ne!(new_key, recovery_key);
    assert_eq!(audit_count(&app, "recovery_key_regenerated").await, 1);
    assert_eq!(
        app.recover_owner_access(&recovery_key, SENHA)
            .await
            .unwrap_err()
            .code,
        "wrong_recovery_key"
    );
    app.recover_owner_access(&new_key, SENHA).await.unwrap();
}

#[tokio::test]
async fn reset_backs_up_first_and_preserves_application_data() {
    let (app, _recovery_key, path) = seeded_app("reset").await;
    // Dado do aplicativo que precisa sobreviver ao reset.
    sqlx::query(
        "INSERT INTO organizational_audit_events \
         (id, installation_id, entity_type, entity_id, action, outcome) \
         VALUES ('marker-1', (SELECT id FROM installations), 'company', 'c1', 'created', 'success')",
    )
    .execute(app.database().pool())
    .await
    .unwrap();
    app.unlock_owner_for_test().unwrap();

    // Confirmação errada não apaga nada.
    assert!(app.reset_owner_access("apagar").await.is_err());
    assert!(app.owner_status().await.unwrap().configured);

    let outcome = app.reset_owner_access("REDEFINIR").await.unwrap();
    assert!(outcome.backup_path.exists());
    assert!(std::fs::metadata(&outcome.backup_path).unwrap().len() > 0);

    // Conta, cópia e kit sumiram; sessão encerrada; dado preservado.
    let status = app.owner_status().await.unwrap();
    assert!(!status.configured);
    assert!(!status.recovery_configured);
    assert!(!app.owner_unlocked().unwrap());
    for table in ["owner_accounts", "owner_key_recovery", "owner_recovery_kit"] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(app.database().pool())
            .await
            .unwrap();
        assert_eq!(count, 0, "{table} deveria estar vazia após o reset");
    }
    let marker: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE id = 'marker-1'",
    )
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(marker, 1);
    assert_eq!(audit_count(&app, "access_reset").await, 1);

    // O backup é verificável e contém a conta de antes do reset.
    let backup_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&outcome.backup_path)
                .read_only(true),
        )
        .await
        .unwrap();
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&backup_pool)
        .await
        .unwrap();
    assert_eq!(integrity, "ok");
    let accounts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM owner_accounts")
        .fetch_one(&backup_pool)
        .await
        .unwrap();
    assert_eq!(accounts, 1);
    backup_pool.close().await;

    // Segundo reset sem conta é recusado, sem novo backup.
    assert!(app.reset_owner_access("REDEFINIR").await.is_err());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[tokio::test]
async fn migration_044_on_fresh_database() {
    let path = temp_app_path("migration-fresh");
    let app = TinaApp::initialize_at(&path, "gate-installation", "gate-owner")
        .await
        .unwrap();
    let applied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 44 AND success = 1",
    )
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(applied, 1);
    let status = app.owner_status().await.unwrap();
    assert!(!status.configured);
    assert!(!status.recovery_configured);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[tokio::test]
async fn migration_044_upgrades_pre_kit_account_and_kit_can_be_created() {
    // Banco anterior ao kit: migrations até a 043, conta legada sem kit.
    // Instalação única: a recuperação final grava no cofre do Windows.
    let installation_id = format!("gate-installation-{}", Uuid::new_v4());
    let path = temp_app_path("migration-upgrade");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    let embedded = sqlx::migrate!("./migration");
    let through_43: Vec<Migration> = embedded
        .iter()
        .filter(|m| m.version <= 43 && !m.migration_type.is_down_migration())
        .cloned()
        .collect();
    Migrator {
        migrations: Cow::Owned(through_43),
        ..Migrator::DEFAULT
    }
    .run(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO installations (id, name, root_path, version, owner_uuid) VALUES (?, 'Tina', '/tmp/gate', '0.1.0', 'gate-owner')")
        .bind(&installation_id)
        .execute(&pool)
        .await
        .unwrap();
    // Conta legada: hash e cópia derivada da senha, sem linha de kit.
    let hash = {
        use argon2::password_hash::{PasswordHasher, SaltString};
        let salt = SaltString::generate(&mut rand::rngs::OsRng);
        argon2::Argon2::default()
            .hash_password(SENHA.as_bytes(), &salt)
            .unwrap()
            .to_string()
    };
    sqlx::query(
        "INSERT INTO owner_accounts (installation_id, owner_uuid, display_name, password_hash) \
         VALUES (?, 'gate-owner', 'Vitor', ?)",
    )
    .bind(&installation_id)
    .bind(&hash)
    .execute(&pool)
    .await
    .unwrap();
    let wrapped = crate::core::key_recovery::wrap(SENHA, &installation_id, &[7u8; 32]).unwrap();
    sqlx::query(
        "INSERT INTO owner_key_recovery (installation_id, salt, nonce, ciphertext) VALUES (?, ?, ?, ?)",
    )
    .bind(&installation_id)
    .bind(&wrapped.salt)
    .bind(&wrapped.nonce)
    .bind(&wrapped.ciphertext)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    // Upgrade pela abertura normal: 044 aplica, conta preservada, sem kit.
    let app = TinaApp::initialize_at(&path, &installation_id, "gate-owner")
        .await
        .unwrap();
    let status = app.owner_status().await.unwrap();
    assert!(status.configured);
    assert_eq!(status.display_name.as_deref(), Some("Vitor"));
    assert!(!status.recovery_configured);
    assert_eq!(status.recovery_attempts_remaining, None);
    // Sem kit, recuperação explica o caminho honesto em vez de fingir.
    assert_eq!(
        app.recover_owner_access("AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA", SENHA_NOVA)
            .await
            .unwrap_err()
            .code,
        "recovery_not_configured"
    );
    // Em Ajustes, a conta legada gera o primeiro kit com a senha atual.
    app.unlock_owner_for_test().unwrap();
    let key = app.regenerate_owner_recovery_key(SENHA).await.unwrap();
    assert!(app.owner_status().await.unwrap().recovery_configured);
    app.recover_owner_access(&key, SENHA_NOVA).await.unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
