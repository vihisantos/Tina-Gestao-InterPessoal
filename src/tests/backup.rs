//! Testes do núcleo de backup completo (#44), só em bancos descartáveis.

use std::path::PathBuf;

use uuid::Uuid;

use crate::config::AppConfig;
use crate::infra::backup::{export_backup, import_backup, validate_backup, IMPORT_CONFIRMATION};
use crate::infra::Database;

const SENHA_BACKUP: &str = "senha-do-backup-de-teste-2026";
const MARCADOR: &str = "Empresa Marcador Secreto Plantado XYZ";

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tina-backup-{name}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config_for(dir: &std::path::Path, installation_id: &str, owner_uuid: &str) -> AppConfig {
    let mut config = AppConfig::default();
    config.data_dir = dir.to_path_buf();
    config.database_path = dir.join("tina.db");
    config.log_path = dir.join("logs");
    config.installation_id = installation_id.to_string();
    config.owner_uuid = owner_uuid.to_string();
    config.nvidia.default_model = "modelo-de-teste".to_string();
    config
}

/// Instalação descartável com uma empresa marcadora gravada.
async fn seeded_installation(name: &str) -> (PathBuf, AppConfig, Database) {
    let dir = temp_dir(name);
    let installation_id = format!("backup-installation-{}", Uuid::new_v4());
    let owner_uuid = format!("backup-owner-{}", Uuid::new_v4());
    let config = config_for(&dir, &installation_id, &owner_uuid);
    let database = Database::open(&config.database_path).await.unwrap();
    sqlx::query(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) VALUES (?, 'Tina', ?, '0.1.0', ?)",
    )
    .bind(&installation_id)
    .bind(dir.to_string_lossy().as_ref())
    .bind(&owner_uuid)
    .execute(database.pool())
    .await
    .unwrap();
    sqlx::query("INSERT INTO companies (installation_id, name) VALUES (?, ?)")
        .bind(&installation_id)
        .bind(MARCADOR)
        .execute(database.pool())
        .await
        .unwrap();
    config.save(&dir.join("tina.toml")).unwrap();
    (dir, config, database)
}

async fn company_names(db_path: &std::path::Path) -> Vec<String> {
    let database = Database::open(db_path).await.unwrap();
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM companies ORDER BY name")
        .fetch_all(database.pool())
        .await
        .unwrap();
    names
}

#[tokio::test]
async fn export_validate_import_roundtrip_recovers_installation() {
    let (source_dir, config, database) = seeded_installation("roundtrip").await;
    let backup_path = source_dir.join("instalacao.tina-backup");

    let outcome = export_backup(database.pool(), &config, &backup_path, SENHA_BACKUP)
        .await
        .unwrap();
    assert_eq!(outcome.manifest.installation_id, config.installation_id);
    assert_eq!(outcome.manifest.entries.len(), 2);
    assert!(outcome
        .manifest
        .secrets_excluded
        .iter()
        .any(|s| s == "nvidia_api_key"));
    assert!(outcome.file_size_bytes > 0);
    assert_eq!(outcome.file_sha256.len(), 64);

    // Nada do conteúdo aparece em texto puro no arquivo exportado.
    let file_bytes = std::fs::read(&backup_path).unwrap();
    let as_text = String::from_utf8_lossy(&file_bytes);
    assert!(!as_text.contains(MARCADOR));
    assert!(!as_text.contains(&config.installation_id));
    assert!(!as_text.contains("modelo-de-teste"));

    let manifest = validate_backup(&backup_path, SENHA_BACKUP, &source_dir)
        .await
        .unwrap();
    assert_eq!(manifest, outcome.manifest);
    // O staging da validação fica dentro do diretório de dados e é
    // removido ao fim: nenhum resíduo em texto puro sobra lá.
    assert!(std::fs::read_dir(&source_dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .all(|entry| !entry
            .file_name()
            .to_string_lossy()
            .contains("tina-backup-validate")));

    // Importa numa instalação nova e vazia (troca de PC).
    let target_dir = temp_dir("roundtrip-target");
    let imported = import_backup(&backup_path, SENHA_BACKUP, &target_dir, IMPORT_CONFIRMATION)
        .await
        .unwrap();
    assert_eq!(imported.manifest.installation_id, config.installation_id);
    assert!(imported.pre_backup_db.is_none());
    assert_eq!(
        company_names(&target_dir.join("tina.db")).await,
        vec![MARCADOR.to_string()]
    );
    let restored = crate::config::load_config_at(&target_dir.join("tina.toml"))
        .await
        .unwrap();
    assert_eq!(restored.installation_id, config.installation_id);
    assert_eq!(restored.owner_uuid, config.owner_uuid);
    assert_eq!(restored.nvidia.default_model, "modelo-de-teste");
    assert_eq!(restored.database_path, target_dir.join("tina.db"));
}

#[tokio::test]
async fn wrong_password_and_tampered_file_are_rejected_without_touching_target() {
    let (source_dir, config, database) = seeded_installation("tamper").await;
    let backup_path = source_dir.join("instalacao.tina-backup");
    export_backup(database.pool(), &config, &backup_path, SENHA_BACKUP)
        .await
        .unwrap();

    assert!(
        validate_backup(&backup_path, "senha-errada-mas-longa", &source_dir)
            .await
            .is_err()
    );

    let mut bytes = std::fs::read(&backup_path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    let tampered = source_dir.join("adulterado.tina-backup");
    std::fs::write(&tampered, &bytes).unwrap();
    assert!(validate_backup(&tampered, SENHA_BACKUP, &source_dir)
        .await
        .is_err());

    // Cabeçalho adulterado também falha (AAD).
    let mut bytes = std::fs::read(&backup_path).unwrap();
    bytes[20] ^= 0x01;
    let tampered_header = source_dir.join("cabecalho.tina-backup");
    std::fs::write(&tampered_header, &bytes).unwrap();
    assert!(validate_backup(&tampered_header, SENHA_BACKUP, &source_dir)
        .await
        .is_err());

    let target_dir = temp_dir("tamper-target");
    assert!(
        import_backup(&tampered, SENHA_BACKUP, &target_dir, IMPORT_CONFIRMATION)
            .await
            .is_err()
    );
    assert!(!target_dir.join("tina.db").exists());
    assert!(!target_dir.join("tina.toml").exists());
}

#[tokio::test]
async fn import_requires_confirmation_and_preserves_previous_installation() {
    let (source_dir, config, database) = seeded_installation("confirm").await;
    let backup_path = source_dir.join("instalacao.tina-backup");
    export_backup(database.pool(), &config, &backup_path, SENHA_BACKUP)
        .await
        .unwrap();

    // Destino com outra instalação viva.
    let (target_dir, target_config, target_db) = seeded_installation("confirm-target").await;
    sqlx::query("UPDATE companies SET name = 'Empresa Anterior do Destino'")
        .execute(target_db.pool())
        .await
        .unwrap();
    drop(target_db);

    // Sem a palavra digitada, nada muda.
    assert!(
        import_backup(&backup_path, SENHA_BACKUP, &target_dir, "sim")
            .await
            .is_err()
    );
    assert_eq!(
        company_names(&target_dir.join("tina.db")).await,
        vec!["Empresa Anterior do Destino".to_string()]
    );

    let imported = import_backup(&backup_path, SENHA_BACKUP, &target_dir, " importar ")
        .await
        .unwrap();
    assert_eq!(
        company_names(&target_dir.join("tina.db")).await,
        vec![MARCADOR.to_string()]
    );

    // Backup prévio verificado do destino existe e guarda os dados antigos.
    let pre_backup = imported.pre_backup_db.expect("backup prévio do destino");
    assert!(pre_backup.is_file());
    assert_eq!(
        company_names(&pre_backup).await,
        vec!["Empresa Anterior do Destino".to_string()]
    );
    let pre_config = imported
        .pre_backup_config
        .expect("config anterior preservada");
    let previous = std::fs::read_to_string(&pre_config).unwrap();
    assert!(previous.contains(&target_config.installation_id));
}

#[tokio::test]
async fn export_refuses_weak_password_existing_destination_and_mismatched_identity() {
    let (source_dir, config, database) = seeded_installation("refusals").await;
    let backup_path = source_dir.join("instalacao.tina-backup");

    assert!(
        export_backup(database.pool(), &config, &backup_path, "curta")
            .await
            .is_err()
    );
    assert!(!backup_path.exists());

    export_backup(database.pool(), &config, &backup_path, SENHA_BACKUP)
        .await
        .unwrap();
    assert!(
        export_backup(database.pool(), &config, &backup_path, SENHA_BACKUP)
            .await
            .is_err()
    );

    let mut wrong = config.clone();
    wrong.installation_id = "instalacao-que-nao-esta-no-banco".to_string();
    let other_path = source_dir.join("outro.tina-backup");
    assert!(
        export_backup(database.pool(), &wrong, &other_path, SENHA_BACKUP)
            .await
            .is_err()
    );
    assert!(!other_path.exists());

    // Proprietário da configuração divergente do banco também não exporta
    // (identidade conferida contra installations.owner_uuid).
    let mut wrong_owner = config.clone();
    wrong_owner.owner_uuid = "proprietario-que-nao-esta-no-banco".to_string();
    let owner_path = source_dir.join("proprietario.tina-backup");
    assert!(
        export_backup(database.pool(), &wrong_owner, &owner_path, SENHA_BACKUP)
            .await
            .is_err()
    );
    assert!(!owner_path.exists());
    // Nenhum snapshot em texto puro sobra no diretório de dados.
    assert!(std::fs::read_dir(&source_dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .all(|entry| !entry
            .file_name()
            .to_string_lossy()
            .contains("tina-backup-snapshot")));
}

#[tokio::test]
async fn import_over_corrupt_destination_preserves_its_bytes() {
    let (source_dir, config, database) = seeded_installation("corrupt").await;
    let backup_path = source_dir.join("instalacao.tina-backup");
    export_backup(database.pool(), &config, &backup_path, SENHA_BACKUP)
        .await
        .unwrap();

    let target_dir = temp_dir("corrupt-target");
    let garbage = b"isto nao e um banco sqlite de verdade".to_vec();
    std::fs::write(target_dir.join("tina.db"), &garbage).unwrap();

    let imported = import_backup(&backup_path, SENHA_BACKUP, &target_dir, IMPORT_CONFIRMATION)
        .await
        .unwrap();
    assert_eq!(
        company_names(&target_dir.join("tina.db")).await,
        vec![MARCADOR.to_string()]
    );
    let preserved = imported
        .pre_backup_db
        .expect("bytes anteriores preservados");
    assert_eq!(std::fs::read(&preserved).unwrap(), garbage);
}

#[test]
fn export_destination_adds_extension_and_never_overwrites() {
    use crate::infra::backup::backup_export_destination;

    let dir = temp_dir("destination");
    // Sem extensão: ganha `.tina-backup`.
    assert_eq!(
        backup_export_destination(&dir.join("meu-backup")),
        dir.join("meu-backup.tina-backup")
    );
    // Extensão presente (qualquer caixa): mantém.
    assert_eq!(
        backup_export_destination(&dir.join("meu-backup.TINA-BACKUP")),
        dir.join("meu-backup.TINA-BACKUP")
    );
    // Destino ocupado: sufixo numerado, nunca sobrescreve.
    std::fs::write(dir.join("meu-backup.tina-backup"), b"anterior").unwrap();
    assert_eq!(
        backup_export_destination(&dir.join("meu-backup.tina-backup")),
        dir.join("meu-backup-2.tina-backup")
    );
    std::fs::write(dir.join("meu-backup-2.tina-backup"), b"anterior").unwrap();
    assert_eq!(
        backup_export_destination(&dir.join("meu-backup")),
        dir.join("meu-backup-3.tina-backup")
    );
}

/// Tela (#44): comandos do proprietário exigem sessão, senha errada na
/// importação falha antes de fechar o banco e a importação certa
/// substitui a instalação pedindo reinício. Só bancos descartáveis.
#[tokio::test]
async fn owner_backup_commands_require_session_and_import_with_restart() {
    use crate::TinaApp;

    let source_dir = temp_dir("owner-source");
    let source = TinaApp::initialize_at(
        &source_dir.join("tina.db"),
        &format!("backup-owner-src-{}", Uuid::new_v4()),
        "backup-owner-src",
    )
    .await
    .unwrap();
    let backup_path = source_dir.join("instalacao.tina-backup");

    // Sem sessão do proprietário, nada exporta nem valida.
    assert!(source
        .owner_export_backup(&backup_path, SENHA_BACKUP)
        .await
        .is_err());
    assert!(!backup_path.exists());
    assert!(source
        .owner_validate_backup(&backup_path, SENHA_BACKUP)
        .await
        .is_err());

    source
        .seed_owner_for_test("Proprietário", "UmaSenhaForteLocal-2026!")
        .await
        .unwrap();
    // Sessão de teste sem cofre Windows, como nos testes do portão.
    source.unlock_owner_for_test().unwrap();
    let exported = source
        .owner_export_backup(&backup_path, SENHA_BACKUP)
        .await
        .unwrap();
    assert_eq!(exported.path, backup_path);
    let manifest = source
        .owner_validate_backup(&backup_path, SENHA_BACKUP)
        .await
        .unwrap();
    assert_eq!(manifest.installation_id, exported.manifest.installation_id);

    // Destino: outra instalação descartável, com sessão própria.
    let target_dir = temp_dir("owner-target");
    let target = TinaApp::initialize_at(
        &target_dir.join("tina.db"),
        &format!("backup-owner-dst-{}", Uuid::new_v4()),
        "backup-owner-dst",
    )
    .await
    .unwrap();
    target
        .seed_owner_for_test("Outro", "OutraSenhaForteLocal-2026!")
        .await
        .unwrap();
    target.unlock_owner_for_test().unwrap();

    // Confirmação errada e senha errada falham com o app vivo: o banco
    // continua respondendo depois (exportar de novo funciona).
    assert!(target
        .owner_import_backup(&backup_path, SENHA_BACKUP, "sim")
        .await
        .is_err());
    assert!(target
        .owner_import_backup(&backup_path, "senha-errada-do-backup", IMPORT_CONFIRMATION)
        .await
        .is_err());
    let still_alive = target_dir.join("ainda-vivo.tina-backup");
    target
        .owner_export_backup(&still_alive, SENHA_BACKUP)
        .await
        .unwrap();

    // Conversa em andamento recusa antes de fechar o banco: com a
    // geração ocupada a importação falha e o app segue vivo.
    let generation = target.chat_generation.lock().await;
    assert!(target
        .owner_import_backup(&backup_path, SENHA_BACKUP, IMPORT_CONFIRMATION)
        .await
        .is_err());
    drop(generation);

    // Importação certa: substitui, pede reinício e guarda o prévio.
    let report = target
        .owner_import_backup(&backup_path, SENHA_BACKUP, IMPORT_CONFIRMATION)
        .await
        .unwrap();
    assert!(report.imported, "{}", report.message);
    assert!(report.needs_restart);
    assert!(report.pre_backup_db.is_some_and(|path| path.is_file()));
    // O banco no destino agora é o da instalação de origem.
    let names = company_names(&target_dir.join("tina.db")).await;
    assert!(names.is_empty(), "origem sem empresas: {names:?}");
    let reopened = Database::open(&target_dir.join("tina.db")).await.unwrap();
    let installation: String = sqlx::query_scalar("SELECT id FROM installations LIMIT 1")
        .fetch_one(reopened.pool())
        .await
        .unwrap();
    assert_eq!(installation, exported.manifest.installation_id);
}
