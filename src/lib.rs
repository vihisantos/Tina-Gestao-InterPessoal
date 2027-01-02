//! Tina Platform Ã¢â‚¬â€ inteligÃƒÂªncia pessoal e operacional.
//!
//! Este crate ÃƒÂ© o **nÃƒÂºcleo** da aplicaÃƒÂ§ÃƒÂ£o desktop. Ele nÃƒÂ£o contÃƒÂ©m entry point:
//! o executÃƒÂ¡vel ÃƒÂ© `src-tauri/src/main.rs`, que o utiliza como biblioteca.
//!
//! Nesta fase do projeto os mÃƒÂ³dulos necessÃƒÂ¡rios ao bootstrap desktop
//! sÃƒÂ£o declarados: configuraÃƒÂ§ÃƒÂ£o, erros, banco SQLite e instalaÃƒÂ§ÃƒÂ£o.

#![deny(missing_docs)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::watch;

use crate::config::AppConfig;
use crate::core::authorization::{
    Actor, ActorContext, AuthorizationPolicy, Operation, ResourceScope,
};
use crate::core::owner_auth::{OwnerAccess, OwnerAccountStatus, OwnerAuthError, OwnerResetOutcome};
use crate::error::Result;
use crate::orchestration::plan::PlanCard;

pub mod config;
pub mod core;
pub mod error;

/// Sessões persistentes de chat por identidade de funcionário.
pub mod employee_chat;

/// Conversa de grupo por setor, com autoria real dos funcionários.
pub mod group_chat;

pub mod infra;
/// Motor central de planejamento, autorização e execução de ferramentas.
pub mod orchestration;

#[cfg(test)]
mod tests;

pub use error::{Result as TinaResult, TinaError};
pub use infra::Database;

/// VersÃƒÂ£o da plataforma, obtida do manifesto Cargo.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Resultado serializado de uma decisão sobre plano de ferramentas.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDecision {
    /// Identificador imutável do plano decidido.
    pub plan_id: String,
    /// Estado persistido após a decisão ou execução.
    pub state: String,
    /// Cartão ainda ativo, quando houver.
    pub card: Option<PlanCard>,
    /// Etapas concluídas nesta chamada.
    pub executed: usize,
    /// Identificadores das etapas que falharam.
    pub failed: Vec<String>,
    /// Identificadores das etapas bloqueadas por dependência.
    pub skipped: Vec<String>,
    /// Mensagem assimilada ao histórico visível do chat.
    pub message: infra::chat::ChatMessage,
}

/// Relatório da importação de backup pela tela (#44). `needs_restart`
/// indica que o banco foi fechado para a troca e a Tina precisa
/// reiniciar para reabri-lo, tenha a importação concluído ou não.
#[derive(Debug, Clone)]
pub struct OwnerBackupImport {
    /// A instalação do backup substituiu a atual.
    pub imported: bool,
    /// O banco foi fechado e o app precisa reiniciar.
    pub needs_restart: bool,
    /// Mensagem honesta do desfecho, pronta para a tela.
    pub message: String,
    /// Manifesto importado, quando a importação concluiu.
    pub manifest: Option<infra::backup::BackupManifest>,
    /// Backup prévio verificado do banco anterior, quando havia um.
    pub pre_backup_db: Option<std::path::PathBuf>,
}

/// Estado inicial da Tina, compartilhado com os comandos Tauri via `State`.
#[derive(Debug)]
pub struct TinaApp {
    config: Arc<AppConfig>,
    database: Database,
    owner_access: Arc<OwnerAccess>,
    chat_generation: Arc<tokio::sync::Mutex<()>>,
    /// Trava de disparo das tarefas programadas: uma verificação por
    /// vez neste processo, seja o tick global ou o botão manual.
    scheduled_dispatch: Arc<tokio::sync::Mutex<()>>,
    /// Sinais de cancelamento por plano, compartilhados com os comandos Tauri.
    plan_cancellation: Arc<StdMutex<HashMap<String, watch::Sender<bool>>>>,
    /// Sinais de cancelamento das execuções programadas em andamento
    /// neste processo, por ID da execução (#26/#30). O disparo
    /// registra o sinal antes de executar e remove ao encerrar; o
    /// comando de cancelar só sinaliza quem está registrado — sem
    /// registro, não há trabalho deste processo para interromper e
    /// nada é declarado cancelado.
    scheduled_cancellation: Arc<StdMutex<HashMap<String, watch::Sender<bool>>>>,
    #[cfg(test)]
    test_nvidia_key: StdMutex<Option<String>>,
}

/// Acesso temporÃƒÂ¡rio aos repositÃƒÂ³rios da instalaÃƒÂ§ÃƒÂ£o, entregue somente apÃƒÂ³s
/// autenticaÃƒÂ§ÃƒÂ£o do proprietÃƒÂ¡rio. NÃƒÂ£o armazene este escopo entre operaÃƒÂ§ÃƒÂµes.
#[derive(Debug)]
pub struct AuthorizedOwnerDatabase<'a> {
    database: &'a Database,
}

impl<'a> AuthorizedOwnerDatabase<'a> {
    /// Pool SQLite da instalaÃƒÂ§ÃƒÂ£o para uma operaÃƒÂ§ÃƒÂ£o previamente autorizada.
    /// Os repositÃƒÂ³rios nÃƒÂ£o devem receber pools diretamente de entradas IPC.
    pub fn pool(&self) -> &'a sqlx::SqlitePool {
        self.database.pool()
    }

    /// RepositÃƒÂ³rio de empresas disponÃƒÂ­vel somente apÃƒÂ³s a autorizaÃƒÂ§ÃƒÂ£o do escopo.
    pub fn companies(&self) -> infra::CompanyRepository<'a> {
        infra::CompanyRepository::new(self.database.pool())
    }

    /// RepositÃƒÂ³rio de departamentos disponÃƒÂ­vel somente apÃƒÂ³s a autorizaÃƒÂ§ÃƒÂ£o do escopo.
    pub fn departments(&self) -> infra::DepartmentRepository<'a> {
        infra::DepartmentRepository::new(self.database.pool())
    }

    /// RepositÃƒÂ³rio de cargos disponÃƒÂ­vel somente apÃƒÂ³s a autorizaÃƒÂ§ÃƒÂ£o do escopo.
    pub fn positions(&self) -> infra::PositionRepository<'a> {
        infra::PositionRepository::new(self.database.pool())
    }

    /// RepositÃƒÂ³rio de funcionÃƒÂ¡rios disponÃƒÂ­vel somente apÃƒÂ³s a autorizaÃƒÂ§ÃƒÂ£o do escopo.
    pub fn employees(&self) -> infra::EmployeeRepository<'a> {
        infra::EmployeeRepository::new(self.database.pool())
    }

    /// Repositório de memória profissional disponível somente após a autorização do escopo.
    pub fn employee_memories(&self) -> infra::EmployeeMemoryRepository<'a> {
        infra::EmployeeMemoryRepository::new(self.database.pool())
    }
}

/// Arquivamentos: a negação por escopo do repositório chega como
/// `Unauthorized`/`PermissionDenied` (é assim que o `denied` é
/// registrado), mas para quem chamou ela precisa ser
/// indistinguível da recusa de negócio — mesma variante e mesma
/// mensagem genérica, sem oráculo de existência/escopo. A
/// conversão acontece depois do registro do `denied`.
fn archive_scope_denial_as_generic(result: Result<()>) -> Result<()> {
    match result {
        Err(TinaError::Unauthorized(message) | TinaError::PermissionDenied(message)) => {
            Err(TinaError::Other(message))
        }
        other => other,
    }
}

/// ID determinístico da mensagem de uma ocorrência no chat: repetir o
/// disparo da mesma ocorrência (ex.: depois de voltar para a fila)
/// nunca duplica a mensagem no histórico.
fn scheduled_message_id(run_id: &str, role: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("tina-scheduled:{run_id}:{role}").as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).to_string()
}

impl TinaApp {
    /// Recupera execuções interrompidas por fechamento/crash do
    /// aplicativo (#61): funcionários em `working` ou
    /// `awaiting_approval` voltam a `available` (ou a `terminated`,
    /// se inativados com o aplicativo fechado), com origem
    /// `recovery`. Suspensos permanecem suspensos. Roda na
    /// inicialização, após abrir o banco e garantir a instalação,
    /// antes de qualquer comando — sem isso, um crash durante uma
    /// execução deixaria o funcionário em `working` entre
    /// reinícios, agora que o executor real alcança esse estado.
    async fn recover_interrupted_executions(
        database: &Database,
        installation_id: &str,
    ) -> Result<()> {
        infra::OperationalStateService::new(database.pool())
            .recover_after_restart(installation_id)
            .await?;
        Ok(())
    }

    /// Carrega configuraÃƒÂ§ÃƒÂ£o, garante os diretÃƒÂ³rios locais, abre/cria o SQLite
    /// aplica as migrations e garante que a instalaÃƒÂ§ÃƒÂ£o exista no banco.
    pub async fn initialize() -> Result<Self> {
        let config = Arc::new(config::load_config().await?);
        config.ensure_directories()?;

        let database = Database::open(&config.database_path).await?;

        // Garantir que a instalaÃƒÂ§ÃƒÂ£o exista no banco (inicializaÃƒÂ§ÃƒÂ£o idempotente)
        let repo = infra::InstallationRepository::new(database.pool());

        // Verificar se a instalaÃƒÂ§ÃƒÂ£o do config existe no banco
        // O ID da instalaÃƒÂ§ÃƒÂ£o ÃƒÂ© o principal-chave (identificador da instalaÃƒÂ§ÃƒÂ£o como um todo)
        // O owner_uuid ÃƒÂ© o ID do proprietÃƒÂ¡rio que criou a instalaÃƒÂ§ÃƒÂ£o
        if let Some(existing_installation) = repo.find_by_id(&config.installation_id).await? {
            if existing_installation.owner_uuid != config.owner_uuid {
                return Err(crate::error::TinaError::Other(
                    "A identidade do proprietÃƒÂ¡rio na configuraÃƒÂ§ÃƒÂ£o nÃƒÂ£o corresponde ao registro persistido da instalaÃƒÂ§ÃƒÂ£o. A inicializaÃƒÂ§ÃƒÂ£o foi interrompida para proteger a identidade local.".to_string(),
                )
                .into());
            }
        } else {
            // InstalaÃƒÂ§ÃƒÂ£o nÃƒÂ£o existe - criar com o ID e proprietÃƒÂ¡rio da configuraÃƒÂ§ÃƒÂ£o.
            repo.create_with_id("Tina", &config.installation_id, &config.owner_uuid)
                .await?;
        }

        // Execuções interrompidas por fechamento/crash voltam a
        // `available` antes de qualquer comando (#61).
        Self::recover_interrupted_executions(&database, &config.installation_id).await?;

        Ok(Self {
            config,
            database,
            owner_access: Arc::new(OwnerAccess::default()),
            chat_generation: Arc::new(tokio::sync::Mutex::new(())),
            scheduled_dispatch: Arc::new(tokio::sync::Mutex::new(())),
            plan_cancellation: Arc::new(StdMutex::new(HashMap::new())),
            scheduled_cancellation: Arc::new(StdMutex::new(HashMap::new())),
            #[cfg(test)]
            test_nvidia_key: StdMutex::new(None),
        })
    }

    /// Initialize TinaApp at a specific path (for testing).
    /// This allows isolated testing with temporary databases.
    pub async fn initialize_at(
        database_path: &std::path::Path,
        installation_id: &str,
        owner_uuid: &str,
    ) -> Result<Self> {
        let data_dir = database_path
            .parent()
            .expect("Database path must have parent directory")
            .to_path_buf();

        let config = Arc::new(AppConfig {
            data_dir: data_dir.clone(),
            database_path: database_path.to_path_buf(),
            log_path: data_dir.join("logs"),
            installation_id: installation_id.to_string(),
            owner_uuid: owner_uuid.to_string(),
            nvidia: config::NvidiaConfig::default(),
            security: config::SecurityConfig::default(),
            features: config::FeatureFlags::default(),
        });

        config.ensure_directories()?;

        let database = Database::open(&config.database_path).await?;

        // Garantir que a instalaÃƒÂ§ÃƒÂ£o exista no banco (inicializaÃƒÂ§ÃƒÂ£o idempotente)
        let repo = infra::InstallationRepository::new(database.pool());

        // Verificar se a instalaÃƒÂ§ÃƒÂ£o do config existe no banco
        if let Some(existing_installation) = repo.find_by_id(&config.installation_id).await? {
            if existing_installation.owner_uuid != config.owner_uuid {
                return Err(crate::error::TinaError::Other(
                    "A identidade do proprietÃƒÂ¡rio na configuraÃƒÂ§ÃƒÂ£o nÃƒÂ£o corresponde ao registro persistido da instalaÃƒÂ§ÃƒÂ£o. A inicializaÃƒÂ§ÃƒÂ£o foi interrompida para proteger a identidade local.".to_string(),
                )
                .into());
            }
        } else {
            // InstalaÃƒÂ§ÃƒÂ£o nÃƒÂ£o existe - criar com o ID e proprietÃƒÂ¡rio da configuraÃƒÂ§ÃƒÂ£o.
            repo.create_with_id("Tina", &config.installation_id, &config.owner_uuid)
                .await?;
        }

        // Mesmo caminho de inicialização da produção: execuções
        // interrompidas são recuperadas antes de qualquer comando.
        Self::recover_interrupted_executions(&database, &config.installation_id).await?;

        Ok(Self {
            config,
            database,
            owner_access: Arc::new(OwnerAccess::default()),
            chat_generation: Arc::new(tokio::sync::Mutex::new(())),
            scheduled_dispatch: Arc::new(tokio::sync::Mutex::new(())),
            plan_cancellation: Arc::new(StdMutex::new(HashMap::new())),
            scheduled_cancellation: Arc::new(StdMutex::new(HashMap::new())),
            #[cfg(test)]
            test_nvidia_key: StdMutex::new(None),
        })
    }

    /// Consulta cadastro, sessão, bloqueio, tentativas e kit de recuperação.
    pub async fn owner_status(&self) -> Result<OwnerAccountStatus> {
        self.owner_access
            .status(
                self.database.pool(),
                &self.config.installation_id,
                self.config.security.max_login_attempts,
            )
            .await
    }

    /// Cadastra conta inicial, gera a chave no cofre do Windows e o kit de
    /// recuperação. Devolve a chave de recuperação uma única vez.
    pub async fn create_owner_account(&self, name: &str, password: &str) -> Result<String> {
        self.owner_access
            .create_account(
                self.database.pool(),
                &self.config.installation_id,
                &self.config.owner_uuid,
                name,
                password,
            )
            .await
    }

    /// Autentica o proprietário por senha e verifica a chave protegida no
    /// cofre. Erro estruturado e humanizado para a tela de portão.
    pub async fn sign_in_owner(&self, password: &str) -> std::result::Result<(), OwnerAuthError> {
        self.owner_access
            .sign_in(
                self.database.pool(),
                &self.config.installation_id,
                password,
                self.config.security.session_timeout_seconds,
                self.config.security.max_login_attempts,
                self.config.security.lockout_duration_seconds,
            )
            .await
    }

    /// Recupera o acesso com a chave do kit e define uma senha nova.
    /// Devolve a chave de recuperação nova, uma única vez. Encerra a sessão.
    pub async fn recover_owner_access(
        &self,
        recovery_key: &str,
        new_password: &str,
    ) -> std::result::Result<String, OwnerAuthError> {
        self.owner_access
            .recover_with_key(
                self.database.pool(),
                &self.config.installation_id,
                recovery_key,
                new_password,
                self.config.security.max_login_attempts,
                self.config.security.lockout_duration_seconds,
                cfg!(windows),
            )
            .await
    }

    /// Troca a senha com a senha atual; exige sessão desbloqueada.
    pub async fn change_owner_password(
        &self,
        current_password: &str,
        new_password: &str,
    ) -> std::result::Result<(), OwnerAuthError> {
        if !self.owner_access.is_unlocked().unwrap_or(false) {
            return Err(OwnerAuthError {
                code: "locked_session".into(),
                message: "Entre na Tina para trocar sua senha.".into(),
                attempts_remaining: None,
                locked_until: None,
            });
        }
        self.owner_access
            .change_password(
                self.database.pool(),
                &self.config.installation_id,
                current_password,
                new_password,
                self.config.security.max_login_attempts,
                self.config.security.lockout_duration_seconds,
            )
            .await
    }

    /// Gera chave de recuperação nova com a senha atual; exige sessão
    /// desbloqueada. Devolve a chave nova uma única vez.
    pub async fn regenerate_owner_recovery_key(
        &self,
        current_password: &str,
    ) -> std::result::Result<String, OwnerAuthError> {
        if !self.owner_access.is_unlocked().unwrap_or(false) {
            return Err(OwnerAuthError {
                code: "locked_session".into(),
                message: "Entre na Tina para gerar uma chave de recuperação nova.".into(),
                attempts_remaining: None,
                locked_until: None,
            });
        }
        self.owner_access
            .regenerate_recovery_key(
                self.database.pool(),
                &self.config.installation_id,
                current_password,
                self.config.security.max_login_attempts,
                self.config.security.lockout_duration_seconds,
            )
            .await
    }

    /// Redefine o acesso sem senha e sem chave, com backup automático
    /// verificado ao lado do banco antes de apagar só a conta e o kit.
    /// Os dados do aplicativo são preservados (o banco não é cifrado hoje).
    pub async fn reset_owner_access(&self, confirmation: &str) -> Result<OwnerResetOutcome> {
        let dir = self
            .config
            .database_path
            .parent()
            .map(|parent| parent.to_path_buf())
            .unwrap_or_else(|| self.config.data_dir.clone());
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        let suffix = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let backup_path = dir.join(format!("tina-backup-antes-do-reset-{stamp}-{suffix}.db"));
        self.owner_access
            .reset_access(
                self.database.pool(),
                &self.config.installation_id,
                confirmation,
                &backup_path,
                cfg!(windows),
            )
            .await
    }

    /// Semeia conta completa sem cofre Windows, para testes descartáveis.
    #[cfg(test)]
    pub(crate) async fn seed_owner_for_test(
        &self,
        display_name: &str,
        password: &str,
    ) -> Result<String> {
        self.owner_access
            .seed_account_for_test(
                self.database.pool(),
                &self.config.installation_id,
                &self.config.owner_uuid,
                display_name,
                password,
            )
            .await
    }

    /// Encerra a sessão autenticada.
    pub fn lock_owner(&self) -> Result<()> {
        self.owner_access.lock()
    }

    /// Verifica a sessÃƒÂ£o de proprietÃƒÂ¡rio, sem expor o segredo.
    pub fn owner_unlocked(&self) -> Result<bool> {
        self.owner_access.is_unlocked()
    }

    /// Exige sessÃƒÂ£o de proprietÃƒÂ¡rio para toda aÃƒÂ§ÃƒÂ£o administrativa.
    pub fn require_owner(&self, operation: Operation) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        let context = ActorContext::verified(self.config.installation_id.clone(), Actor::Owner);
        AuthorizationPolicy::authorize(
            &context,
            operation,
            ResourceScope {
                installation_id: &self.config.installation_id,
                company_id: None,
            },
        )
    }

    /// Exige sessão e autoridade registrando a tentativa negada na
    /// trilha organizacional, sem autor atribuído (a identidade não
    /// foi autenticada) e sem conteúdo sensível: só entidade, id do
    /// alvo e ação tentada, como nas escritas organizacionais
    /// genéricas. A falha do registro nunca converte a negação em
    /// permissão. Falha de negócio posterior não passa por aqui e
    /// não gera `denied`.
    async fn require_owner_recorded(
        &self,
        operation: Operation,
        entity_type: &str,
        entity_id: &str,
        action: &str,
    ) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                entity_type,
                entity_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        match self.require_owner(operation) {
            Err(error @ (TinaError::Unauthorized(_) | TinaError::PermissionDenied(_))) => {
                let _ = infra::audit::record_denied_owner_audit_write(
                    self.database.pool(),
                    &self.config.installation_id,
                    entity_type,
                    entity_id,
                    action,
                )
                .await;
                Err(error)
            }
            other => other,
        }
    }

    /// Obtém (ou cria) o sinal de cancelamento persistente de um plano.
    fn plan_cancel_signal(&self, plan_id: &str) -> watch::Sender<bool> {
        let mut signals = self.plan_cancellation.lock().unwrap();
        signals
            .entry(plan_id.to_owned())
            .or_insert_with(|| watch::channel(false).0)
            .clone()
    }

    /// Configuração carregada da instalação.
    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    /// Exporta o backup completo cifrado da instalação (#44) para o
    /// destino escolhido pelo proprietário. Exige sessão do
    /// proprietário; o destino final nunca sobrescreve arquivo
    /// existente (ver `infra::backup::backup_export_destination`).
    pub async fn owner_export_backup(
        &self,
        destination: &std::path::Path,
        password: &str,
    ) -> Result<infra::backup::BackupExportOutcome> {
        self.require_owner_recorded(
            Operation::Write,
            "backup",
            &self.config.installation_id,
            "backup_export",
        )
        .await?;
        let destination = infra::backup::backup_export_destination(destination);
        infra::backup::export_backup(self.database.pool(), &self.config, &destination, password)
            .await
    }

    /// Valida um arquivo de backup sem importar nada (#44): senha,
    /// autenticidade, integridade e identidade. Devolve o manifesto
    /// para a tela mostrar o que seria importado. O banco candidato
    /// fica em staging dentro do diretório de dados desta instalação
    /// durante a conferência e é removido ao fim.
    pub async fn owner_validate_backup(
        &self,
        path: &std::path::Path,
        password: &str,
    ) -> Result<infra::backup::BackupManifest> {
        self.require_owner_recorded(
            Operation::Write,
            "backup",
            &self.config.installation_id,
            "backup_validate",
        )
        .await?;
        infra::backup::validate_backup(path, password, &self.config.data_dir).await
    }

    /// Importa um backup completo substituindo esta instalação (#44).
    ///
    /// Confirmação digitada e validação completa acontecem **antes** de
    /// fechar o banco: senha errada ou arquivo inválido falham com o
    /// app vivo. Depois disso o pool é fechado (o núcleo exige o banco
    /// do destino fechado) e qualquer desfecho exige reiniciar a Tina
    /// para reabrir o banco — importado ou anterior, preservado pelo
    /// rollback e pelo backup prévio do núcleo. Por isso o retorno
    /// distingue erro pré-fechamento (`Err`, app continua) de relatório
    /// pós-fechamento (`Ok` com `needs_restart`).
    pub async fn owner_import_backup(
        &self,
        path: &std::path::Path,
        password: &str,
        confirmation: &str,
    ) -> Result<OwnerBackupImport> {
        self.require_owner_recorded(
            Operation::Write,
            "backup",
            &self.config.installation_id,
            "backup_import",
        )
        .await?;
        if confirmation.trim().to_uppercase() != infra::backup::IMPORT_CONFIRMATION {
            return Err(TinaError::Validation(
                "Digite IMPORTAR para confirmar a substituição da instalação atual.".into(),
            ));
        }
        // Validação completa antes de tocar o banco aberto.
        infra::backup::validate_backup(path, password, &self.config.data_dir).await?;
        // Nenhuma geração de chat pode estar usando o banco na troca.
        let _generation = self.chat_generation.try_lock().map_err(|_| {
            TinaError::Validation(
                "Há uma conversa em andamento. Espere ela terminar antes de importar o backup."
                    .into(),
            )
        })?;
        self.database.pool().close().await;
        let target_dir = self.config.data_dir.clone();
        match infra::backup::import_backup(path, password, &target_dir, confirmation).await {
            Ok(outcome) => Ok(OwnerBackupImport {
                imported: true,
                needs_restart: true,
                message: "Backup importado. Reinicie a Tina para entrar na instalação \
                          restaurada, com a senha do proprietário dela."
                    .into(),
                manifest: Some(outcome.manifest),
                pre_backup_db: outcome.pre_backup_db,
            }),
            Err(error) => Ok(OwnerBackupImport {
                imported: false,
                needs_restart: true,
                message: format!(
                    "A importação não foi concluída e nada foi declarado importado. \
                     Reinicie a Tina para reabrir seus dados. Se um backup prévio da \
                     instalação atual chegou a ser criado, ele fica na pasta backups \
                     dos dados. {}",
                    error.ipc_message("backup")
                ),
                manifest: None,
                pre_backup_db: None,
            }),
        }
    }

    /// Cria tarefa programada do proprietário (#26/#30). Sessão do dono
    /// exigida; tarefa programada não herda privilégio de ninguém.
    pub async fn owner_create_scheduled_task(
        &self,
        input: infra::scheduled_tasks::NewScheduledTask,
    ) -> Result<infra::scheduled_tasks::ScheduledTask> {
        self.require_owner_recorded(
            Operation::Write,
            "scheduled_task",
            &self.config.installation_id,
            "scheduled_task_create",
        )
        .await?;
        let result = infra::scheduled_tasks::create_scheduled_task(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            &input,
            chrono::Utc::now(),
        )
        .await;
        self.record_denied_on_authority_error(
            "scheduled_task",
            &self.config.installation_id,
            "scheduled_task_create",
            &result,
        )
        .await;
        result
    }

    /// Lista as tarefas programadas do proprietário (#26/#30).
    pub async fn owner_list_scheduled_tasks(
        &self,
    ) -> Result<Vec<infra::scheduled_tasks::ScheduledTask>> {
        self.require_owner(Operation::Read)?;
        let tasks = infra::scheduled_tasks::list_scheduled_tasks(
            self.database.pool(),
            &self.config.installation_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(tasks)
    }

    /// Pausa uma tarefa programada ativa (#26/#30).
    pub async fn owner_pause_scheduled_task(
        &self,
        task_id: &str,
    ) -> Result<infra::scheduled_tasks::ScheduledTask> {
        self.require_owner_recorded(
            Operation::Write,
            "scheduled_task",
            task_id,
            "scheduled_task_pause",
        )
        .await?;
        let result = infra::scheduled_tasks::pause_scheduled_task(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            task_id,
            chrono::Utc::now(),
        )
        .await;
        self.record_denied_on_authority_error(
            "scheduled_task",
            task_id,
            "scheduled_task_pause",
            &result,
        )
        .await;
        result
    }

    /// Retoma uma tarefa programada pausada (#26/#30).
    pub async fn owner_resume_scheduled_task(
        &self,
        task_id: &str,
    ) -> Result<infra::scheduled_tasks::ScheduledTask> {
        self.require_owner_recorded(
            Operation::Write,
            "scheduled_task",
            task_id,
            "scheduled_task_resume",
        )
        .await?;
        let result = infra::scheduled_tasks::resume_scheduled_task(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            task_id,
            chrono::Utc::now(),
        )
        .await;
        self.record_denied_on_authority_error(
            "scheduled_task",
            task_id,
            "scheduled_task_resume",
            &result,
        )
        .await;
        result
    }

    /// Remove logicamente uma tarefa programada (#26/#30); o histórico
    /// de execuções permanece.
    pub async fn owner_remove_scheduled_task(&self, task_id: &str) -> Result<()> {
        self.require_owner_recorded(
            Operation::Write,
            "scheduled_task",
            task_id,
            "scheduled_task_remove",
        )
        .await?;
        let result = infra::scheduled_tasks::remove_scheduled_task(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            task_id,
            chrono::Utc::now(),
        )
        .await;
        self.record_denied_on_authority_error(
            "scheduled_task",
            task_id,
            "scheduled_task_remove",
            &result,
        )
        .await;
        result
    }

    /// Histórico de execuções das tarefas programadas (#26/#30).
    pub async fn owner_scheduled_task_runs(
        &self,
        task_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<infra::scheduled_tasks::ScheduledTaskRun>> {
        self.require_owner(Operation::Read)?;
        let runs = infra::scheduled_tasks::list_scheduled_task_runs(
            self.database.pool(),
            &self.config.installation_id,
            task_id,
            limit,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(runs)
    }

    /// Verifica ocorrências vencidas com o app aberto e reivindica as
    /// devidas de forma atômica e idempotente (#26/#30). Perdidas além
    /// da tolerância viram `skipped`; nada executa com o app fechado.
    pub async fn owner_claim_due_scheduled_tasks(
        &self,
    ) -> Result<infra::scheduled_tasks::ClaimOutcome> {
        self.require_owner(Operation::Write)?;
        infra::scheduled_tasks::claim_due_scheduled_tasks(
            self.database.pool(),
            &self.config.installation_id,
            chrono::Utc::now(),
        )
        .await
    }

    /// Verificação global com o app aberto (#26/#30): reivindica as
    /// vencidas e dispara as ocorrências `queued` pelo caminho real
    /// existente, uma por vez. `on_started` só é chamado depois da
    /// transição para `running` — é o sinal honesto para o indicador
    /// na tela. Sessão do proprietário exigida, como no uso manual:
    /// com a tela bloqueada nada dispara.
    pub async fn owner_dispatch_due_scheduled_tasks(
        &self,
        on_started: impl FnMut(&infra::scheduled_tasks::DispatchJob),
    ) -> Result<infra::scheduled_tasks::DispatchOutcome> {
        self.dispatch_due_scheduled_tasks_with(
            |job| async move { self.execute_scheduled_job(&job).await },
            on_started,
        )
        .await
    }

    /// Cancela uma execução programada em andamento (#26/#30), a
    /// pedido do proprietário na tela de tarefas.
    ///
    /// Só o proprietário em sessão válida cancela. Execução
    /// inexistente ou de outra instalação devolve o mesmo "não
    /// encontrada", sem vazar existência nem estado. Execução que
    /// não está `running` (na fila, concluída, falhou, perdida ou
    /// já cancelada) é recusada sem fingir sucesso e sem tocar o
    /// histórico. Execução `running` sem trabalho ativo neste
    /// processo (ex.: interrompida por fechamento do app, ainda
    /// aguardando a recuperação) também é recusada com o motivo:
    /// não há geração aqui para interromper, e declarar cancelada
    /// seria fingir.
    ///
    /// Com trabalho ativo, sinaliza o mesmo mecanismo de
    /// cancelamento do chat manual e devolve a execução ainda
    /// `running`: quem confirma o desfecho é o disparo, quando a
    /// geração para de verdade e o histórico vira `cancelled`. Se
    /// o trabalho concluir antes de a geração observar o sinal, a
    /// conclusão vence e o histórico registra `completed` — quem
    /// termina primeiro vence, sem sobrescrever desfecho.
    pub async fn owner_cancel_scheduled_task_run(
        &self,
        run_id: &str,
    ) -> Result<infra::scheduled_tasks::ScheduledTaskRun> {
        self.require_owner_recorded(
            Operation::Write,
            "scheduled_task_run",
            run_id,
            "scheduled_task_cancel_run",
        )
        .await?;
        let run = infra::scheduled_tasks::fetch_scheduled_task_run(
            self.database.pool(),
            &self.config.installation_id,
            run_id,
        )
        .await?
        .ok_or_else(|| TinaError::Validation("Execução não encontrada.".into()))?;
        if run.status != "running" {
            return Err(TinaError::Validation(
                "Só uma execução em andamento pode ser cancelada.".into(),
            ));
        }
        let signal = self
            .scheduled_cancellation
            .lock()
            .unwrap()
            .get(run_id)
            .cloned();
        let Some(signal) = signal else {
            return Err(TinaError::Validation(
                "Esta execução não está ativa neste processo e não pode ser \
                 cancelada pela tela. Se ela foi interrompida pelo fechamento \
                 do app, a próxima verificação registra o desfecho no histórico."
                    .into(),
            ));
        };
        let _ = signal.send(true);
        // Sem reconferir a sessão depois de sinalizar: o pedido já
        // foi aceito e o desfecho vai pousar no histórico; devolver
        // erro aqui faria a tela mostrar falha de um cancelamento
        // que está a caminho.
        Ok(run)
    }

    /// Núcleo do disparo com executor injetável para teste ponta a
    /// ponta em banco descartável. Produção injeta
    /// `execute_scheduled_job` (chat da Tina / executor do
    /// funcionário); o restante — claim, revalidação de funcionário
    /// ativo, transições e histórico — é o mesmo caminho.
    pub(crate) async fn dispatch_due_scheduled_tasks_with<F, Fut>(
        &self,
        mut execute: F,
        mut on_started: impl FnMut(&infra::scheduled_tasks::DispatchJob),
    ) -> Result<infra::scheduled_tasks::DispatchOutcome>
    where
        F: FnMut(infra::scheduled_tasks::DispatchJob) -> Fut,
        Fut: std::future::Future<Output = Result<String>>,
    {
        use infra::scheduled_tasks as scheduled;
        self.require_owner(Operation::Write)?;
        // Trava de disparo no backend: tick global e botão manual
        // nunca rodam ao mesmo tempo neste processo. A segunda
        // chamada retorna sem despachar (a verificação em andamento
        // já cobre as vencidas) — sem isso, a recuperação de
        // interrompidas de uma chamada marcaria `failed` uma
        // execução `running` legítima e longa da outra, e o
        // `completed` real se perderia no histórico. O retorno marca
        // `already_running` para a tela avisar o proprietário em vez
        // de fingir que nada estava vencido.
        let Ok(_dispatch_guard) = self.scheduled_dispatch.try_lock() else {
            return Ok(infra::scheduled_tasks::DispatchOutcome {
                already_running: true,
                ..Default::default()
            });
        };
        let pool = self.database.pool();
        let installation = self.config.installation_id.clone();
        // Execução interrompida por fechamento/crash não fica
        // `running` para sempre fingindo trabalho.
        let recovered =
            scheduled::recover_interrupted_dispatches(pool, &installation, chrono::Utc::now(), 30)
                .await?;
        let claim =
            scheduled::claim_due_scheduled_tasks(pool, &installation, chrono::Utc::now()).await?;
        let mut outcome = scheduled::DispatchOutcome {
            claimed: claim.claimed,
            skipped: claim.skipped,
            dispatched: recovered,
            deferred: Vec::new(),
            already_running: false,
        };
        // Uma geração por vez (o mesmo cadeado do chat manual):
        // despacha em sequência, com teto por verificação para o tick
        // não prender a tela; o restante fica `queued` para a próxima.
        for _ in 0..5 {
            let Some(run_id) = scheduled::next_queued_run_id(pool, &installation).await? else {
                break;
            };
            match scheduled::begin_dispatch(pool, &installation, &run_id, chrono::Utc::now())
                .await?
            {
                scheduled::BeginDispatch::AlreadyTaken => continue,
                scheduled::BeginDispatch::Skipped(run) => {
                    // Ocorrência que não executou não deixa conversa
                    // vazia no histórico: se uma tentativa ocupada
                    // anterior (versão antiga) criou a conversa
                    // determinística sem mensagem, ela sai agora —
                    // só ela, só vazia, só nesta instalação. Com
                    // mensagem, nada é tocado.
                    let _ = infra::chat::delete_empty_tina_session_with_id(
                        pool,
                        &installation,
                        &scheduled_message_id(&run.id, "session"),
                    )
                    .await;
                    outcome.dispatched.push(run);
                }
                scheduled::BeginDispatch::Started(job) => {
                    // Só agora o trabalho realmente começou. O sinal
                    // de cancelamento nasce registrado antes da
                    // execução: é ele que o comando de cancelar da
                    // tela alcança, e a geração (chat da Tina ou
                    // executor do funcionário) o observa pelo mesmo
                    // mecanismo do botão de parar do chat manual.
                    let (cancel_tx, _cancel_rx) = watch::channel(false);
                    self.scheduled_cancellation
                        .lock()
                        .unwrap()
                        .insert(job.run_id.clone(), cancel_tx);
                    on_started(&job);
                    let result = execute(job.clone()).await;
                    let cancel_requested = self
                        .scheduled_cancellation
                        .lock()
                        .unwrap()
                        .remove(&job.run_id)
                        .is_some_and(|signal| *signal.borrow());
                    match result {
                        Ok(summary) => {
                            let run = scheduled::finish_dispatch(
                                pool,
                                &installation,
                                &job.run_id,
                                true,
                                Some(&summary),
                                chrono::Utc::now(),
                            )
                            .await?;
                            outcome.dispatched.push(run);
                        }
                        Err(TinaError::GenerationCancelled) => {
                            // Interrompida a pedido do proprietário:
                            // desfecho próprio no histórico, nunca
                            // falha comum nem conclusão fingida.
                            let run = scheduled::cancel_dispatch(
                                pool,
                                &installation,
                                &job.run_id,
                                "Cancelada pelo proprietário durante a execução. \
                                 Nada foi declarado concluído.",
                                chrono::Utc::now(),
                            )
                            .await?;
                            outcome.dispatched.push(run);
                        }
                        Err(TinaError::GenerationBusy) if !cancel_requested => {
                            // Outra conversa em andamento: não é falha
                            // da tarefa. Volta para a fila e a próxima
                            // verificação tenta de novo. O reconhecimento
                            // é pelo tipo do erro, nunca pelo texto.
                            let run = scheduled::requeue_dispatch(pool, &installation, &job.run_id)
                                .await?;
                            outcome.deferred.push(run);
                            break;
                        }
                        Err(error) if cancel_requested => {
                            let _ = error;
                            let run = scheduled::cancel_dispatch(
                                pool,
                                &installation,
                                &job.run_id,
                                "Cancelada pelo proprietário durante a execução. \
                                 Nada foi declarado concluído.",
                                chrono::Utc::now(),
                            )
                            .await?;
                            outcome.dispatched.push(run);
                        }
                        Err(error) => {
                            let reason = error.ipc_message("tarefa programada");
                            let run = scheduled::finish_dispatch(
                                pool,
                                &installation,
                                &job.run_id,
                                false,
                                Some(&reason),
                                chrono::Utc::now(),
                            )
                            .await?;
                            outcome.dispatched.push(run);
                        }
                    }
                }
            }
        }
        Ok(outcome)
    }

    /// Executa o trabalho de uma ocorrência pelo caminho real
    /// existente, sem estrutura paralela e sem ampliar autonomia:
    /// funcionário designado roda no executor auditado (perfil
    /// aprovado, permissões e aprovações valem igual) e a resposta
    /// entra no chat dele; a Tina roda no chat principal, onde
    /// ferramenta vira proposta/plano aguardando aprovação do
    /// proprietário, como numa conversa manual. Devolve o resumo
    /// registrado no histórico.
    async fn execute_scheduled_job(
        &self,
        job: &infra::scheduled_tasks::DispatchJob,
    ) -> Result<String> {
        let prompt = infra::scheduled_tasks::scheduled_task_prompt(&job.title, &job.instruction);
        // Sinal de cancelamento registrado pelo disparo para esta
        // execução; fora do disparo (chamada direta em teste), um
        // sinal nunca acionado mantém o comportamento anterior.
        let cancelled = self
            .scheduled_cancellation
            .lock()
            .unwrap()
            .get(&job.run_id)
            .map(|signal| signal.subscribe())
            .unwrap_or_else(|| watch::channel(false).1);
        match &job.employee_id {
            Some(employee_id) => {
                let session_id = self.scheduled_employee_session(employee_id, job).await?;
                self.owner_append_employee_chat_message(
                    employee_id,
                    &session_id,
                    &scheduled_message_id(&job.run_id, "user"),
                    &prompt,
                )
                .await?;
                let outcome = self
                    .owner_run_employee_declared_cancellable(
                        employee_id,
                        &prompt,
                        &[],
                        false,
                        Some(cancelled),
                    )
                    .await?;
                match outcome {
                    infra::employee_runtime::EmployeeRunOutcome::Delivered(run) => {
                        self.owner_append_employee_chat_reply(
                            employee_id,
                            &session_id,
                            &scheduled_message_id(&job.run_id, "assistant"),
                            &run.answer,
                        )
                        .await?;
                        Ok(format!(
                            "Concluída no chat de {}. Resposta registrada na conversa.",
                            job.employee_name.as_deref().unwrap_or("funcionário")
                        ))
                    }
                    infra::employee_runtime::EmployeeRunOutcome::AwaitingReview { .. } => {
                        Ok("Resultado aguardando revisão na tela de Supervisão. \
                         Nada foi entregue sem aprovação."
                            .into())
                    }
                }
            }
            None => {
                let title: String = format!("Tarefa programada: {}", job.title)
                    .chars()
                    .take(120)
                    .collect();
                // O cadeado de geração é pego ANTES de criar a
                // conversa: Tina ocupada devolve o erro de fila sem
                // criar conversa nenhuma (nem arquivar a ativa), e
                // a ocorrência volta para `queued`. Com o cadeado na
                // mão, conversa e instrução nascem juntas numa
                // transação só, com IDs determinísticos da
                // ocorrência — repetir reusa a mesma conversa e a
                // mesma mensagem, sem duplicar nem deixar conversa
                // vazia se a ocorrência depois virar `skipped`.
                self.require_owner(Operation::Write)?;
                let session = {
                    let _generation_guard = self
                        .chat_generation
                        .try_lock()
                        .map_err(|_| TinaError::GenerationBusy)?;
                    self.require_owner(Operation::Write)?;
                    infra::chat::create_session_with_message_with_id(
                        self.database.pool(),
                        &self.config.installation_id,
                        &scheduled_message_id(&job.run_id, "session"),
                        &title,
                        &scheduled_message_id(&job.run_id, "user"),
                        &prompt,
                    )
                    .await?
                };
                let answer = self
                    .owner_generate_chat(&session.id, cancelled, |_| Ok(()))
                    .await?;
                let _ = answer;
                Ok(format!(
                    "Concluída na conversa \"{title}\". \
                     Se houve proposta de ação, ela aguarda sua aprovação no chat."
                ))
            }
        }
    }

    /// Sessão ativa do funcionário para receber a tarefa, ou uma nova
    /// nomeada pela tarefa. Nunca arquiva conversa existente.
    async fn scheduled_employee_session(
        &self,
        employee_id: &str,
        job: &infra::scheduled_tasks::DispatchJob,
    ) -> Result<String> {
        let sessions = self.owner_list_employee_chats(employee_id).await?;
        if let Some(active) = sessions
            .iter()
            .find(|session| session.archived_at.is_none())
        {
            return Ok(active.id.clone());
        }
        let title: String = format!("Tarefa programada: {}", job.title)
            .chars()
            .take(120)
            .collect();
        Ok(self
            .owner_create_employee_chat(employee_id, &title)
            .await?
            .id)
    }

    /// Abre acesso ao banco da instalação somente após autorização do
    /// proprietário no backend. Os comandos Tauri usam apenas esta API.
    pub fn owner_database(&self, operation: Operation) -> Result<AuthorizedOwnerDatabase<'_>> {
        self.require_owner(operation)?;
        Ok(AuthorizedOwnerDatabase {
            database: &self.database,
        })
    }

    /// Resolve o perfil NVIDIA executável somente para o funcionário e contexto
    /// autenticados. Ausência ou divergência de contexto retorna `None`.
    pub async fn approved_agent_model_for_employee(
        &self,
        employee_id: &str,
    ) -> Result<Option<infra::ApprovedAgentModelProfile>> {
        self.require_owner(Operation::Read)?;
        let profile = infra::AgentModelProfileRepository::new(self.database.pool())
            .find_executable_for_employee(
                &self.config.installation_id,
                &self.config.owner_uuid,
                employee_id,
            )
            .await?;
        // Revalida a sessão após o await, como `owner_employee_directory`:
        // se a sessão expirou durante a leitura, o resultado não é entregue.
        self.require_owner(Operation::Read)?;
        Ok(profile)
    }

    /// Aprova explicitamente o modelo NVIDIA fixado para um funcionário.
    ///
    /// A sessão do proprietário e o escopo da instalação vêm do backend; os
    /// IDs organizacionais são revalidados pela migration antes da gravação.
    /// Sem esta via, o executor fail-closed negaria para sempre os
    /// funcionários que nunca tiveram um perfil aprovado.
    pub async fn owner_approve_agent_model(
        &self,
        employee_id: &str,
        company_id: &str,
        department_id: &str,
        position_id: &str,
        nvidia_model_id: &str,
        justification: &str,
    ) -> Result<infra::ApprovedAgentModelProfile> {
        let pool = self.database.pool();
        let installation_id = self.config.installation_id.clone();

        // Verificar sessão antes de qualquer operação, registrando a
        // tentativa negada na trilha organizacional (mesmo padrão de
        // `owner_change_employee_position`). O evento de sucesso é gravado
        // pelo gatilho da migration 023 na transação da aprovação. Aprovar
        // um modelo executável é uma concessão sensível, da mesma natureza
        // de change_tool_access, não uma escrita comum.
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                pool,
                &installation_id,
                "agent_model_profile",
                employee_id,
                "approved",
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }

        self.require_owner(Operation::ManagePermissions)?;
        let result = infra::AgentModelProfileRepository::new(pool)
            .approve_for_employee(
                employee_id,
                &installation_id,
                &self.config.owner_uuid,
                company_id,
                department_id,
                position_id,
                nvidia_model_id,
                justification,
            )
            .await;
        self.record_denied_on_authority_error(
            "agent_model_profile",
            employee_id,
            "approved",
            &result,
        )
        .await;
        result
    }

    /// Recomenda um modelo NVIDIA para o funcionário, para o proprietário
    /// aprovar junto (#22).
    ///
    /// Somente leitura: a recomendação nunca grava aprovação. O escopo
    /// (empresa, departamento e cargo reais) e os sinais (nível e
    /// autoridade do cargo, descrição, responsabilidades e ferramentas
    /// permitidas ativas) são resolvidos pelo backend a partir do
    /// funcionário na instalação autenticada; o IPC envia só o
    /// funcionário. Funcionário de outra instalação, inexistente ou com
    /// cadeia inativa é negado sem vazar escopo. Como
    /// `approved_agent_model_for_employee`, é uma leitura do proprietário:
    /// sessão bloqueada nega sem registro de negação de escrita, e a
    /// sessão é revalidada após os awaits.
    pub async fn owner_recommend_agent_model(
        &self,
        employee_id: &str,
    ) -> Result<infra::AgentModelRecommendation> {
        self.require_owner(Operation::Read)?;
        let pool = self.database.pool();
        let installation_id = self.config.installation_id.clone();

        let context = infra::AgentModelProfileRepository::new(pool)
            .recommendation_context_for_employee(&installation_id, employee_id)
            .await?
            .ok_or_else(|| {
                TinaError::Validation(
                    "funcionário não encontrado ou inativo nesta instalação".into(),
                )
            })?;

        // Revalida a sessão após os awaits: se ela expirou durante a
        // leitura, a recomendação não é entregue.
        self.require_owner(Operation::Read)?;

        let recommendation = infra::recommend_agent_model(&infra::ModelRecommendationSignals {
            position_level: context.position_level,
            authority_level: context.authority_level,
            position_description: context.position_description,
            responsibilities: context.responsibilities,
            allowed_tools: context.allowed_tools,
        });

        Ok(infra::AgentModelRecommendation {
            employee_id: context.employee_id,
            company_id: context.company_id,
            department_id: context.department_id,
            position_id: context.position_id,
            recommended_model_id: recommendation.recommended_model_id,
            tier: recommendation.tier,
            justification: recommendation.justification,
            signals_used: recommendation.signals_used,
            alternatives: recommendation.alternatives,
            uncertain: recommendation.uncertain,
        })
    }

    /// Consulta o diretório de pessoal da instalação autenticada, somente leitura.
    pub async fn owner_employee_directory(&self) -> Result<Vec<infra::EmployeeDirectoryEntry>> {
        let db = self.owner_database(Operation::Read)?;
        let entries = db
            .employees()
            .list_directory(&self.config.installation_id)
            .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Lista aplicativos e ferramentas registradas, sem anunciar implementações futuras.
    pub fn owner_tool_catalog(&self) -> Result<Vec<infra::tool_access::ToolEntry>> {
        self.require_owner(Operation::Read)?;
        Ok(infra::tool_access::catalog())
    }

    /// Consulta as atribuições de ferramentas desta instalação.
    pub async fn owner_tool_grants(&self) -> Result<Vec<infra::tool_access::ToolGrant>> {
        self.require_owner(Operation::Read)?;
        let rows =
            infra::tool_access::list(self.database.pool(), &self.config.installation_id).await?;
        self.require_owner(Operation::Read)?;
        Ok(rows)
    }

    /// Concede ou revoga uma ferramenta ou um aplicativo a um funcionário autenticado na instalação.
    pub async fn owner_change_tool_access(
        &self,
        employee_id: &str,
        action: &str,
        key: &str,
    ) -> Result<()> {
        // A ação registrada é só uma das quatro conhecidas; texto
        // arbitrário de quem chamou nunca entra na trilha.
        let recorded_action = match action {
            "assign_tool" | "revoke_tool" | "assign_app" | "revoke_app" => action,
            _ => "tool_access_change",
        };
        self.require_owner_recorded(
            Operation::ManagePermissions,
            "tool",
            employee_id,
            recorded_action,
        )
        .await?;
        let result = match self.owner_access.session_marker() {
            Ok(Some(marker)) => {
                infra::tool_access::change(
                    self.database.pool(),
                    &self.config.installation_id,
                    &self.config.owner_uuid,
                    employee_id,
                    action,
                    key,
                    &|| self.assert_plan_session(marker),
                )
                .await
            }
            Ok(None) => Err(TinaError::Unauthorized("sessão bloqueada".into())),
            Err(error) => Err(error),
        };
        self.record_denied_on_authority_error("tool", employee_id, recorded_action, &result)
            .await;
        result
    }

    /// Armazena a chave NVIDIA no cofre nativo apÃƒÂ³s autorizaÃƒÂ§ÃƒÂ£o.
    pub fn owner_set_nvidia_key(&self, key: &str) -> Result<()> {
        self.require_owner(Operation::Write)?;
        if key.is_empty() || key.len() > 4096 || key.chars().any(char::is_whitespace) {
            return Err(TinaError::Other("chave NVIDIA invÃƒÂ¡lida".into()));
        }
        #[cfg(windows)]
        {
            let entry = keyring::Entry::new("Tina.NVIDIA", &self.config.installation_id)
                .map_err(|_| TinaError::Other("cofre NVIDIA indisponÃƒÂ­vel".into()))?;
            entry
                .set_password(key)
                .map_err(|_| TinaError::Other("falha ao salvar chave NVIDIA".into()))
        }
        #[cfg(not(windows))]
        Err(TinaError::Other("cofre NVIDIA requer Windows".into()))
    }

    /// Verifica a existÃƒÂªncia da credencial sem retornar seu conteÃƒÂºdo.
    pub fn owner_has_nvidia_key(&self) -> Result<bool> {
        self.require_owner(Operation::Read)?;
        #[cfg(windows)]
        {
            let entry = keyring::Entry::new("Tina.NVIDIA", &self.config.installation_id)
                .map_err(|_| TinaError::Other("cofre NVIDIA indisponÃƒÂ­vel".into()))?;
            match entry.get_password() {
                Ok(key) => Ok(!key.is_empty()),
                Err(keyring::Error::NoEntry) => Ok(false),
                Err(_) => Err(TinaError::Other("falha ao consultar cofre NVIDIA".into())),
            }
        }
        #[cfg(not(windows))]
        Err(TinaError::Other("cofre NVIDIA requer Windows".into()))
    }

    /// Remove a credencial NVIDIA da instalaÃƒÂ§ÃƒÂ£o autenticada.
    pub fn owner_delete_nvidia_key(&self) -> Result<()> {
        self.require_owner(Operation::Write)?;
        #[cfg(windows)]
        {
            let entry = keyring::Entry::new("Tina.NVIDIA", &self.config.installation_id)
                .map_err(|_| TinaError::Other("cofre NVIDIA indisponÃƒÂ­vel".into()))?;
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(TinaError::Other("falha ao remover chave NVIDIA".into())),
            }
        }
        #[cfg(not(windows))]
        Err(TinaError::Other("cofre NVIDIA requer Windows".into()))
    }

    /// Cria uma conversa principal apÃƒÂ³s validar a sessÃƒÂ£o do proprietÃƒÂ¡rio.
    pub async fn owner_create_chat(&self, title: &str) -> Result<infra::chat::ChatSession> {
        self.require_owner(Operation::Write)?;
        infra::chat::create_session(self.database.pool(), &self.config.installation_id, title).await
    }

    /// Cria ou recupera uma conversa com identificador estÃƒÂ¡vel de tentativa.
    pub async fn owner_create_chat_with_id(
        &self,
        id: &str,
        title: &str,
    ) -> Result<infra::chat::ChatSession> {
        self.require_owner(Operation::Write)?;
        infra::chat::create_session_with_id(
            self.database.pool(),
            &self.config.installation_id,
            id,
            title,
        )
        .await
    }

    /// Renomeia uma conversa da instalaÃƒÂ§ÃƒÂ£o apÃƒÂ³s autorizaÃƒÂ§ÃƒÂ£o do proprietÃƒÂ¡rio.
    pub async fn owner_rename_chat(
        &self,
        session_id: &str,
        title: &str,
    ) -> Result<infra::chat::ChatSession> {
        self.require_owner(Operation::Write)?;
        infra::chat::rename_session(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
            title,
        )
        .await
    }

    /// Estado da sessão única de 24h da Tina, com histórico arquivado.
    ///
    /// Arquiva a sessão vencida e, havendo pendência real e nenhuma
    /// sessão ativa, a Tina inicia a nova sessão com a primeira
    /// mensagem dela. Sem pendência, nenhuma sessão nasce.
    pub async fn owner_tina_session_state(&self) -> Result<infra::chat::TinaSessionState> {
        self.require_owner(Operation::Write)?;
        let state =
            infra::chat::tina_session_state(self.database.pool(), &self.config.installation_id)
                .await?;
        self.require_owner(Operation::Write)?;
        Ok(state)
    }

    /// Continua uma sessão arquivada da Tina numa sessão nova vinculada.
    pub async fn owner_continue_tina_session(
        &self,
        session_id: &str,
    ) -> Result<infra::chat::ChatSession> {
        self.require_owner(Operation::Write)?;
        let row = infra::chat::continue_tina_session(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Lista conversas apenas da instalaÃƒÂ§ÃƒÂ£o autenticada.
    pub async fn owner_list_chats(&self) -> Result<Vec<infra::chat::ChatSession>> {
        self.require_owner(Operation::Read)?;
        infra::chat::list_sessions(self.database.pool(), &self.config.installation_id).await
    }

    /// Consulta mensagens de uma conversa apÃƒÂ³s validaÃƒÂ§ÃƒÂ£o de escopo.
    pub async fn owner_chat_messages(
        &self,
        session_id: &str,
    ) -> Result<Vec<infra::chat::ChatMessage>> {
        self.require_owner(Operation::Read)?;
        infra::chat::list_messages(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
        )
        .await
    }

    /// Persiste mensagem textual apÃƒÂ³s validar sessÃƒÂ£o e instalaÃƒÂ§ÃƒÂ£o.
    /// O backend de geraÃƒÂ§ÃƒÂ£o NVIDIA deverÃƒÂ¡ usar uma API interna distinta.
    pub async fn owner_append_chat_message(
        &self,
        session_id: &str,
        content: &str,
    ) -> Result<infra::chat::ChatMessage> {
        self.require_owner(Operation::Write)?;
        infra::chat::append_message(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
            "user",
            content,
        )
        .await
    }

    /// Persiste uma mensagem de usuÃƒÂ¡rio idempotente por identificador de tentativa.
    pub async fn owner_append_chat_with_id(
        &self,
        session_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<infra::chat::ChatMessage> {
        self.require_owner(Operation::Write)?;
        let _guard = self
            .chat_generation
            .try_lock()
            .map_err(|_| TinaError::GenerationBusy)?;
        infra::chat::append_message_with_id(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
            message_id,
            "user",
            content,
        )
        .await
    }

    /// Resumo das atividades reais aguardando o proprietário,
    /// exibido na abertura do chat (issue #21): só contagens das
    /// filas de decisão da instalação autenticada, sem conteúdo
    /// retido nem atividade inventada. A sessão é verificada antes
    /// e depois da leitura, como nas demais leituras `owner_*`:
    /// sessão bloqueada ou expirada durante a consulta não recebe
    /// o resumo.
    pub async fn owner_chat_pending_summary(&self) -> Result<infra::chat::ChatPendingSummary> {
        self.require_owner(Operation::Read)?;
        let summary =
            infra::chat::pending_summary(self.database.pool(), &self.config.installation_id)
                .await?;
        self.require_owner(Operation::Read)?;
        Ok(summary)
    }

    /// Limites de chat expostos ao frontend para evitar diverg?ncia.
    pub fn chat_limits(&self) -> infra::chat::ChatLimits {
        infra::chat::ChatLimits {
            max_user_message_bytes: infra::chat::MAX_USER_MESSAGE_BYTES,
        }
    }

    /// Gera resposta no backend, usando exclusivamente o modelo configurado da Tina.
    /// Uma gera??o por instala??o; respostas incompletas n?o entram no hist?rico.
    pub async fn owner_generate_chat(
        &self,
        session_id: &str,
        cancelled: tokio::sync::watch::Receiver<bool>,
        on_delta: impl FnMut(&str) -> Result<()>,
    ) -> Result<infra::chat::ChatMessage> {
        self.owner_generate_chat_with_base(
            session_id,
            &self.config.nvidia.base_url,
            std::time::Duration::from_secs(180),
            cancelled,
            on_delta,
        )
        .await
    }

    /// Variante interna para testes com transporte mock.
    #[cfg(test)]
    pub(crate) async fn owner_generate_chat_for_test(
        &self,
        session_id: &str,
        base_url: &str,
        response_timeout: std::time::Duration,
        cancelled: tokio::sync::watch::Receiver<bool>,
        on_delta: impl FnMut(&str) -> Result<()>,
    ) -> Result<infra::chat::ChatMessage> {
        self.owner_generate_chat_with_base(
            session_id,
            base_url,
            response_timeout,
            cancelled,
            on_delta,
        )
        .await
    }

    async fn owner_generate_chat_with_base(
        &self,
        session_id: &str,
        base_url: &str,
        response_timeout: std::time::Duration,
        cancelled: tokio::sync::watch::Receiver<bool>,
        mut on_delta: impl FnMut(&str) -> Result<()>,
    ) -> Result<infra::chat::ChatMessage> {
        self.require_owner(Operation::Write)?;
        let _guard = self
            .chat_generation
            .try_lock()
            .map_err(|_| TinaError::GenerationBusy)?;
        self.require_owner(Operation::Write)?;
        #[cfg(not(windows))]
        {
            let _ = (session_id, cancelled, &mut on_delta);
            Err(TinaError::Other("cofre NVIDIA requer Windows".into()))
        }
        #[cfg(windows)]
        {
            let session_marker = self
                .owner_access
                .session_marker()?
                .ok_or_else(|| TinaError::Unauthorized("sessÃƒÂ£o bloqueada".into()))?;
            let check_session = || {
                if self.owner_access.session_marker()? != Some(session_marker) {
                    return Err(TinaError::Unauthorized(
                        "sessÃƒÂ£o alterada ou expirada".into(),
                    ));
                }
                Ok(())
            };
            let settings = &self.config.nvidia;
            infra::chat::nvidia_endpoint(base_url)?;
            if settings.max_tokens == 0 || settings.max_tokens > 4096 {
                return Err(TinaError::Other(
                    "limite de saÃƒÂ­da ainda nÃƒÂ£o validado para o modelo".into(),
                ));
            }
            let messages = self.owner_chat_messages(session_id).await?;
            let history_budget = infra::chat::CHAT_CONTEXT_BYTES
                .saturating_sub(infra::chat::SYSTEM_PROMPT_RESERVE_BYTES);
            let context = infra::chat::context_window(&messages, history_budget);
            if context.last().map(|m| m.role.as_str()) != Some("user") {
                return Err(TinaError::Other(
                    "nenhuma mensagem de usuÃƒÂ¡rio disponÃƒÂ­vel no contexto".into(),
                ));
            }
            let key = {
                #[cfg(test)]
                {
                    if let Some(k) = self.test_nvidia_key.lock().unwrap().clone() {
                        k
                    } else {
                        let entry =
                            keyring::Entry::new("Tina.NVIDIA", &self.config.installation_id)
                                .map_err(|_| {
                                    TinaError::Other("cofre NVIDIA indisponÃ­vel".into())
                                })?;
                        entry
                            .get_password()
                            .map_err(|_| TinaError::Other("configure a chave NVIDIA".into()))?
                    }
                }
                #[cfg(not(test))]
                {
                    let entry = keyring::Entry::new("Tina.NVIDIA", &self.config.installation_id)
                        .map_err(|_| TinaError::Other("cofre NVIDIA indisponÃ­vel".into()))?;
                    entry
                        .get_password()
                        .map_err(|_| TinaError::Other("configure a chave NVIDIA".into()))?
                }
            };
            self.require_owner(Operation::Write)?;
            check_session()?;
            let answer = tokio::select! {
                result = infra::chat::stream_nvidia_turn(
                    base_url,
                    &key,
                    &settings.default_model,
                    context,
                    settings.max_tokens,
                    response_timeout,
                    cancelled.clone(),
                    true,
                    |delta| {
                        check_session()?;
                        on_delta(delta)
                    },
                ) => result?,
                result = async {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        if let Err(error) = check_session() {
                            break Err::<infra::chat::NvidiaTurn, _>(error);
                        }
                    }
                } => result?,
            };
            check_session()?;
            self.require_owner(Operation::Write)?;
            if *cancelled.borrow() {
                return Err(TinaError::GenerationCancelled);
            }
            match answer {
                infra::chat::NvidiaTurn::Text(answer) => {
                    infra::chat::append_message(
                        self.database.pool(),
                        &self.config.installation_id,
                        session_id,
                        "assistant",
                        &answer,
                    )
                    .await
                }
                infra::chat::NvidiaTurn::Tools(calls) => {
                    let active = orchestration::store::load_active_plan(
                        self.database.pool(),
                        &self.config.installation_id,
                        session_id,
                    )
                    .await?;
                    if active.is_some() {
                        return Err(TinaError::ToolError(
                            "já existe um plano ativo; aprove, recuse, cancele ou substitua o plano atual antes de continuar".into(),
                        ));
                    }
                    let user = context
                        .last()
                        .ok_or_else(|| TinaError::ToolError("mensagem ausente".into()))?;
                    if calls.len() == 1 {
                        let call = &calls[0];
                        return infra::chat_tools::propose(
                            self.database.pool(),
                            &self.config.installation_id,
                            session_id,
                            &user.id,
                            &call.name,
                            &call.arguments,
                        )
                        .await;
                    }
                    let prepared = orchestration::plan::prepare(
                        self.database.pool(),
                        &self.config.installation_id,
                        &calls,
                        orchestration::plan::PlanLimits::default(),
                    )
                    .await?;
                    let plan = orchestration::store::create_plan(
                        self.database.pool(),
                        &self.config.installation_id,
                        session_id,
                        &user.id,
                        &prepared,
                        orchestration::plan::PlanLimits::default(),
                    )
                    .await?;
                    orchestration::history::append_tool_call_message(
                        self.database.pool(),
                        &self.config.installation_id,
                        session_id,
                        &calls,
                    )
                    .await?;
                    let summary = format!(
                        "Organizei {} ações dependentes em um plano. Revise as etapas, justificativas e efeitos antes de autorizar.",
                        plan.steps_count
                    );
                    infra::chat::append_message(
                        self.database.pool(),
                        &self.config.installation_id,
                        session_id,
                        "assistant",
                        &summary,
                    )
                    .await
                }
            }
        }
    }

    /// Consulta a proposta ativa da sessão, independente da última mensagem.
    pub async fn owner_pending_department(
        &self,
        session_id: &str,
    ) -> Result<Option<infra::chat_tools::DepartmentProposal>> {
        self.require_owner(Operation::Read)?;
        let proposal = infra::chat_tools::pending(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(proposal)
    }

    /// Aprova ou recusa uma proposta persistida, com a identidade autenticada do proprietário.
    pub async fn owner_decide_department(
        &self,
        session_id: &str,
        proposal_id: &str,
        approved: bool,
    ) -> Result<infra::chat::ChatMessage> {
        self.require_owner(Operation::Write)?;
        let _guard = self
            .chat_generation
            .try_lock()
            .map_err(|_| TinaError::GenerationBusy)?;
        self.require_owner(Operation::Write)?;
        let marker = self
            .owner_access
            .session_marker()?
            .ok_or_else(|| TinaError::Unauthorized("sessão bloqueada".into()))?;
        infra::chat_tools::decide(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            session_id,
            proposal_id,
            approved,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Cancela uma proposta ativa sem criar nada; idempotente para o mesmo id.
    pub async fn owner_cancel_proposal(
        &self,
        session_id: &str,
        proposal_id: &str,
    ) -> Result<infra::chat::ChatMessage> {
        self.require_owner(Operation::Write)?;
        let _guard = self
            .chat_generation
            .try_lock()
            .map_err(|_| TinaError::GenerationBusy)?;
        self.require_owner(Operation::Write)?;
        let marker = self
            .owner_access
            .session_marker()?
            .ok_or_else(|| TinaError::Unauthorized("sessão bloqueada".into()))?;
        infra::chat_tools::cancel(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            session_id,
            proposal_id,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Consulta o cartão do plano ativo da sessão, com ações e dependências.
    pub async fn owner_pending_plan(&self, session_id: &str) -> Result<Option<PlanCard>> {
        self.require_owner(Operation::Read)?;
        let card = orchestration::store::load_card(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(card)
    }

    /// Aprova ou recusa a versão imutável de um plano de ferramentas.
    pub async fn owner_decide_plan(
        &self,
        session_id: &str,
        plan_id: &str,
        fingerprint: &str,
        approved: bool,
    ) -> Result<PlanDecision> {
        self.require_owner(Operation::Write)?;
        let _guard = self
            .chat_generation
            .try_lock()
            .map_err(|_| TinaError::GenerationBusy)?;
        self.require_owner(Operation::Write)?;
        let marker = self
            .owner_access
            .session_marker()?
            .ok_or_else(|| TinaError::Unauthorized("sessão bloqueada".into()))?;

        let plan = orchestration::store::authorize_plan(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            session_id,
            plan_id,
            fingerprint,
            approved,
            &|| self.assert_plan_session(marker),
        )
        .await?;
        self.assert_plan_session(marker)?;

        if !approved {
            let message = infra::chat::append_message(
                self.database.pool(),
                &self.config.installation_id,
                session_id,
                "assistant",
                "Plano recusado. Nenhuma ação foi executada e nenhum efeito foi gravado.",
            )
            .await?;
            return Ok(PlanDecision {
                plan_id: plan.id,
                state: plan.state,
                card: None,
                executed: 0,
                failed: Vec::new(),
                skipped: Vec::new(),
                message,
            });
        }

        let authorized = plan
            .authorized_fingerprint
            .as_deref()
            .unwrap_or(&plan.fingerprint)
            .to_owned();
        let cancelled = self.plan_cancel_signal(plan_id).subscribe();
        let summary = self
            .execute_plan(session_id, plan_id, &authorized, marker, cancelled)
            .await?;
        let message = self.append_plan_status(session_id, &summary).await?;
        Ok(PlanDecision {
            plan_id: summary.plan.id,
            state: summary.plan.state,
            card: None,
            executed: summary.executed,
            failed: summary.failed,
            skipped: summary.skipped,
            message,
        })
    }

    /// Retoma uma aprovação interrompida sem pedir nova autorização.
    pub async fn owner_resume_plan(&self, session_id: &str, plan_id: &str) -> Result<PlanDecision> {
        self.require_owner(Operation::Write)?;
        let _guard = self
            .chat_generation
            .try_lock()
            .map_err(|_| TinaError::GenerationBusy)?;
        self.require_owner(Operation::Write)?;
        let plan = orchestration::store::load_plan(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
            plan_id,
        )
        .await?
        .ok_or_else(|| TinaError::Unauthorized("plano inexistente".into()))?;
        if !matches!(plan.state.as_str(), "authorized" | "running") {
            return Err(TinaError::ToolError(format!(
                "plano não pode ser retomado no estado {}",
                plan.state
            )));
        }
        let marker = self
            .owner_access
            .session_marker()?
            .ok_or_else(|| TinaError::Unauthorized("sessão bloqueada".into()))?;
        let authorized = plan
            .authorized_fingerprint
            .as_deref()
            .unwrap_or(&plan.fingerprint)
            .to_owned();
        let cancelled = self.plan_cancel_signal(plan_id).subscribe();
        let summary = self
            .execute_plan(session_id, plan_id, &authorized, marker, cancelled)
            .await?;
        let message = self.append_plan_status(session_id, &summary).await?;
        Ok(PlanDecision {
            plan_id: summary.plan.id,
            state: summary.plan.state,
            card: None,
            executed: summary.executed,
            failed: summary.failed,
            skipped: summary.skipped,
            message,
        })
    }

    /// Cancela um plano ativo, preservando etapas já concluídas.
    pub async fn owner_cancel_plan(
        &self,
        session_id: &str,
        plan_id: &str,
        reason: &str,
    ) -> Result<PlanDecision> {
        self.require_owner(Operation::Write)?;
        let existing = orchestration::store::load_plan(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
            plan_id,
        )
        .await?
        .ok_or_else(|| TinaError::Unauthorized("plano inexistente".into()))?;
        if existing.state == "cancelled" {
            return Ok(PlanDecision {
                plan_id: existing.id,
                state: existing.state,
                card: None,
                executed: 0,
                failed: Vec::new(),
                skipped: Vec::new(),
                message: self.last_message_or_synthetic(session_id).await?,
            });
        }
        let _ = self.plan_cancel_signal(plan_id).send(true);
        let plan = orchestration::store::cancel_plan(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            session_id,
            plan_id,
            reason,
        )
        .await?;
        let message = infra::chat::append_message(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
            "assistant",
            "Plano cancelado. Etapas concluídas foram preservadas; nenhuma foi desfeita.",
        )
        .await?;
        Ok(PlanDecision {
            plan_id: plan.id,
            state: plan.state,
            card: None,
            executed: 0,
            failed: Vec::new(),
            skipped: Vec::new(),
            message,
        })
    }

    /// Substitui explicitamente um plano ativo, registrando quem decidiu e por quê.
    pub async fn owner_supersede_plan(
        &self,
        session_id: &str,
        plan_id: &str,
        reason: &str,
    ) -> Result<PlanDecision> {
        self.require_owner(Operation::Write)?;
        let _ = self.plan_cancel_signal(plan_id).send(true);
        let plan = orchestration::store::supersede_plan(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            session_id,
            plan_id,
            reason,
        )
        .await?;
        let message = infra::chat::append_message(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
            "assistant",
            "Plano substituído explicitamente. O novo plano exigirá autorização própria.",
        )
        .await?;
        Ok(PlanDecision {
            plan_id: plan.id,
            state: plan.state,
            card: None,
            executed: 0,
            failed: Vec::new(),
            skipped: Vec::new(),
            message,
        })
    }

    /// Executa as etapas autorizadas de um plano com retomada textual sem ferramentas.
    async fn execute_plan(
        &self,
        session_id: &str,
        plan_id: &str,
        fingerprint: &str,
        marker: std::time::Instant,
        cancelled: watch::Receiver<bool>,
    ) -> Result<orchestration::executor::ExecutionSummary> {
        let app = self;
        let resume_cancel = cancelled.clone();
        orchestration::executor::execute_authorized(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            session_id,
            plan_id,
            fingerprint,
            cancelled,
            move |history, budget| {
                let signal = resume_cancel.clone();
                async move { app.resume_plan_text(history, budget, signal).await }
            },
            move || app.assert_plan_session(marker),
        )
        .await
    }

    /// Continuação da conversa após as chamadas: inferência textual, sem novas ferramentas.
    async fn resume_plan_text(
        &self,
        history: Vec<infra::chat::ChatMessage>,
        budget: i64,
        cancelled: watch::Receiver<bool>,
    ) -> Result<String> {
        self.require_owner(Operation::Write)?;
        let marker = self
            .owner_access
            .session_marker()?
            .ok_or_else(|| TinaError::Unauthorized("sessão bloqueada".into()))?;
        let check_session = || {
            if self.owner_access.session_marker()? != Some(marker) {
                return Err(TinaError::Unauthorized(
                    "sessão alterada ou expirada".into(),
                ));
            }
            Ok(())
        };
        let settings = &self.config.nvidia;
        infra::chat::nvidia_endpoint(&settings.base_url)?;
        if settings.max_tokens == 0 || settings.max_tokens > 4096 {
            return Err(TinaError::Other(
                "limite de saída ainda não validado para o modelo".into(),
            ));
        }
        let key = {
            #[cfg(test)]
            {
                if let Some(k) = self.test_nvidia_key.lock().unwrap().clone() {
                    k
                } else {
                    let entry = keyring::Entry::new("Tina.NVIDIA", &self.config.installation_id)
                        .map_err(|_| TinaError::Other("cofre NVIDIA indisponível".into()))?;
                    entry
                        .get_password()
                        .map_err(|_| TinaError::Other("configure a chave NVIDIA".into()))?
                }
            }
            #[cfg(not(test))]
            {
                let entry = keyring::Entry::new("Tina.NVIDIA", &self.config.installation_id)
                    .map_err(|_| TinaError::Other("cofre NVIDIA indisponível".into()))?;
                entry
                    .get_password()
                    .map_err(|_| TinaError::Other("configure a chave NVIDIA".into()))?
            }
        };
        let context_budget = infra::chat::CHAT_CONTEXT_BYTES
            .saturating_sub(infra::chat::SYSTEM_PROMPT_RESERVE_BYTES);
        let context = infra::chat::context_window(&history, context_budget);
        let max_tokens = settings.max_tokens.min(budget.clamp(1, 4096) as u32);
        let turn = tokio::select! {
            result = infra::chat::stream_nvidia_turn(
                &settings.base_url,
                &key,
                &settings.default_model,
                context,
                max_tokens,
                std::time::Duration::from_secs(180),
                cancelled.clone(),
                false,
                |_delta| {
                    check_session()?;
                    Ok(())
                },
            ) => result?,
            result = async {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    check_session()?;
                    if *cancelled.borrow() {
                        break Err::<infra::chat::NvidiaTurn, _>(
                            TinaError::GenerationCancelled,
                        );
                    }
                }
            } => result?,
        };
        check_session()?;
        match turn {
            infra::chat::NvidiaTurn::Text(text) => Ok(text),
            infra::chat::NvidiaTurn::Tools(_) => Err(TinaError::ToolError(
                "a retomada não pode ampliar o plano autorizado".into(),
            )),
        }
    }

    /// Revalida o marcador de sessão capturado antes da autorização.
    fn assert_plan_session(&self, marker: std::time::Instant) -> Result<()> {
        if self.owner_access.session_marker()? != Some(marker) {
            return Err(TinaError::Unauthorized(
                "sessão alterada ou expirada".into(),
            ));
        }
        Ok(())
    }

    /// Grava um resumo legível do resultado sem prometer rollback de efeitos.
    async fn append_plan_status(
        &self,
        session_id: &str,
        summary: &orchestration::executor::ExecutionSummary,
    ) -> Result<infra::chat::ChatMessage> {
        let text = match summary.plan.state.as_str() {
            "cancelled" => format!(
                "Plano cancelado durante a execução. {} etapa(s) concluídas foram preservadas.",
                summary.executed
            ),
            "failed" => format!(
                "Plano interrompido: {} etapa(s) concluídas, {} falharam, {} foram bloqueadas. Nenhum efeito já gravado foi desfeito.",
                summary.executed,
                summary.failed.len(),
                summary.skipped.len()
            ),
            _ => format!(
                "Plano concluído: {} etapa(s) executadas com sucesso.",
                summary.executed
            ),
        };
        infra::chat::append_message(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
            "assistant",
            &text,
        )
        .await
    }

    /// Devolve a última mensagem persistida sem gravar uma nova na decisão idempotente.
    async fn last_message_or_synthetic(
        &self,
        session_id: &str,
    ) -> Result<infra::chat::ChatMessage> {
        let messages = infra::chat::list_messages(
            self.database.pool(),
            &self.config.installation_id,
            session_id,
        )
        .await?;
        Ok(messages
            .last()
            .cloned()
            .unwrap_or(infra::chat::ChatMessage {
                id: String::new(),
                role: "assistant".into(),
                content: "Plano já estava cancelado.".into(),
                created_at: String::new(),
                tool_call_id: None,
                tool_calls_json: None,
            }))
    }

    /// Define chave NVIDIA em memória para testes isolados.
    #[cfg(test)]
    pub fn set_test_nvidia_key_for_test(&self, key: &str) {
        *self.test_nvidia_key.lock().unwrap() = Some(key.to_string());
    }

    /// Acesso direto ao banco exclusivamente para testes internos.
    #[cfg(test)]
    pub(crate) fn database(&self) -> &Database {
        &self.database
    }

    /// ForÃƒÂ§a expiraÃƒÂ§ÃƒÂ£o da sessÃƒÂ£o para teste isolado de geraÃƒÂ§ÃƒÂ£o.
    #[cfg(test)]
    pub fn expire_owner_session_for_test(&self) -> Result<()> {
        self.owner_access.expire_session_for_test()
    }

    /// Autentica sessÃƒÂ£o em teste isolado, sem depender de cofre Windows.
    #[cfg(test)]
    pub fn unlock_owner_for_test(&self) -> Result<()> {
        self.owner_access
            .unlock_for_test(self.config.security.session_timeout_seconds)
    }

    /// Registra, em melhor esforço, a negação de uma escrita
    /// organizacional genérica na trilha (issue #165): mesmo registro
    /// `denied` das negações de ferramenta, sem detalhe interno — só
    /// entidade, ação tentada e instalação. A falha do registro nunca
    /// converte a negação em permissão.
    async fn record_org_write_denied(&self, entity_type: &str, entity_id: &str, action: &str) {
        let _ = infra::audit::record_denied_owner_audit_write(
            self.database.pool(),
            &self.config.installation_id,
            entity_type,
            entity_id,
            action,
        )
        .await;
    }

    /// Exige sessão e autoridade para uma escrita organizacional
    /// genérica, registrando a tentativa negada na trilha quando a
    /// sessão está bloqueada ou a política central nega (padrão de
    /// `require_owner_memory_write`, estendido às escritas genéricas
    /// pela issue #165). Para criações, `entity_id` é a instalação:
    /// a entidade ainda não existe e nenhum identificador de outra
    /// instalação é registrado.
    async fn require_owner_org_write(
        &self,
        entity_type: &str,
        entity_id: &str,
        action: &str,
    ) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            self.record_org_write_denied(entity_type, entity_id, action)
                .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        match self.require_owner(Operation::Write) {
            Err(error @ (TinaError::Unauthorized(_) | TinaError::PermissionDenied(_))) => {
                self.record_org_write_denied(entity_type, entity_id, action)
                    .await;
                Err(error)
            }
            other => other,
        }
    }

    /// Registra a negação quando o resultado de uma escrita
    /// organizacional genérica foi negado por escopo ou validação de
    /// autoridade no repositório (`Unauthorized`/`PermissionDenied`,
    /// ex.: alvo fora da instalação ou identidade de auditoria
    /// inválida). Falhas de negócio e de validação de entrada não
    /// geram evento: a operação abortada não deixa rastro, como já
    /// garantem os testes de atomicidade da trilha.
    async fn record_org_write_denied_on_authority_error<T>(
        &self,
        entity_type: &str,
        entity_id: &str,
        action: &str,
        result: &Result<T>,
    ) {
        if matches!(
            result,
            Err(TinaError::Unauthorized(_) | TinaError::PermissionDenied(_))
        ) {
            self.record_org_write_denied(entity_type, entity_id, action)
                .await;
        }
    }

    /// Mesmo registro de negação por escopo/autoridade para escritas
    /// fora das organizacionais genéricas (agenda, concessão de
    /// ferramenta, aprovação de modelo): só `Unauthorized` e
    /// `PermissionDenied` geram `denied`; validação e negócio, não.
    async fn record_denied_on_authority_error<T>(
        &self,
        entity_type: &str,
        entity_id: &str,
        action: &str,
        result: &Result<T>,
    ) {
        self.record_org_write_denied_on_authority_error(entity_type, entity_id, action, result)
            .await;
    }

    /// Resolve a empresa de um funcionário para uma escrita
    /// organizacional genérica: funcionário inexistente ou fora do
    /// escopo da instalação é negação por escopo — registra o
    /// `denied` e devolve o mesmo erro genérico de antes, sem
    /// distinguir os dois casos para quem chamou.
    async fn org_employee_company_or_denied(
        &self,
        company_id: Option<String>,
        employee_id: &str,
        action: &str,
    ) -> Result<String> {
        match company_id {
            Some(company_id) => Ok(company_id),
            None => {
                self.record_org_write_denied("employee", employee_id, action)
                    .await;
                Err(TinaError::Other("Funcionário não encontrado".to_string()))
            }
        }
    }

    /// Leitura pontual de empresa escopada à instalação atual (N1 da
    /// #169): o ramo que os commands Tauri `get_*` executavam mora
    /// aqui, no `TinaApp`, para ser exercitado por teste permanente
    /// sem harness `tauri/test`; o command vira delegação fina.
    /// Registro inexistente e registro de outra instalação devolvem
    /// a mesma mensagem única (`IPC_NOT_FOUND_MESSAGE` após
    /// `ipc_message`), sem virar oráculo de existência.
    pub async fn owner_get_company(&self, company_id: &str) -> Result<crate::core::Company> {
        let db = self.owner_database(Operation::Read)?;
        let repo = db.companies();
        let company = repo.find_by_id(company_id).await?;
        if !repo
            .belongs_to_installation(&company.id, &self.config.installation_id)
            .await?
        {
            return Err(TinaError::Other(
                crate::error::IPC_NOT_FOUND_MESSAGE.to_string(),
            ));
        }
        Ok(company)
    }

    /// Leitura pontual de departamento escopada à instalação atual,
    /// mesma semântica de [`Self::owner_get_company`] (N1 da #169).
    pub async fn owner_get_department(
        &self,
        department_id: &str,
    ) -> Result<crate::core::Department> {
        let db = self.owner_database(Operation::Read)?;
        let dept_repo = db.departments();
        let dept = dept_repo.find_by_id(department_id).await?;
        let companies = db
            .companies()
            .list_by_installation(&self.config.installation_id)
            .await?;
        let mut found = false;
        for company in companies {
            if dept_repo
                .belongs_to_company(department_id, &company.id)
                .await?
            {
                found = true;
                break;
            }
        }
        if !found {
            return Err(TinaError::Other(
                crate::error::IPC_NOT_FOUND_MESSAGE.to_string(),
            ));
        }
        Ok(dept)
    }

    /// Leitura pontual de cargo escopada à instalação atual, mesma
    /// semântica de [`Self::owner_get_company`] (N1 da #169).
    pub async fn owner_get_position(&self, position_id: &str) -> Result<crate::core::Position> {
        let db = self.owner_database(Operation::Read)?;
        let pos_repo = db.positions();
        let pos = pos_repo.find_by_id(position_id).await?;
        let companies = db
            .companies()
            .list_by_installation(&self.config.installation_id)
            .await?;
        let mut found = false;
        for company in companies {
            if pos_repo
                .belongs_to_company(position_id, &company.id)
                .await?
            {
                found = true;
                break;
            }
        }
        if !found {
            return Err(TinaError::Other(
                crate::error::IPC_NOT_FOUND_MESSAGE.to_string(),
            ));
        }
        Ok(pos)
    }

    /// Leitura pontual de funcionário escopada à instalação atual,
    /// mesma semântica de [`Self::owner_get_company`] (N1 da #169).
    pub async fn owner_get_employee(&self, employee_id: &str) -> Result<crate::core::Employee> {
        let db = self.owner_database(Operation::Read)?;
        let repo = db.employees();
        let employee = repo.find_by_id(employee_id).await?;
        if !repo
            .belongs_to_installation(employee_id, &self.config.installation_id)
            .await?
        {
            return Err(TinaError::Other(
                crate::error::IPC_NOT_FOUND_MESSAGE.to_string(),
            ));
        }
        Ok(employee)
    }

    /// Cria empresa com auditoria de autoria transacional
    pub async fn owner_create_company(&self, name: &str) -> Result<crate::core::Company> {
        self.require_owner_org_write("company", &self.config.installation_id, "created")
            .await?;
        let pool = self.database.pool();
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::CompanyRepository::new(pool)
            .create_as_owner(installation_id, owner_id, name)
            .await;
        self.record_org_write_denied_on_authority_error(
            "company",
            installation_id,
            "created",
            &result,
        )
        .await;
        result
    }

    /// Cria uma organização com contexto explícito, sem alterar a hierarquia existente.
    pub async fn owner_create_company_with_kind(
        &self,
        name: &str,
        kind: &str,
    ) -> Result<crate::core::Company> {
        self.require_owner_org_write("company", &self.config.installation_id, "created")
            .await?;
        let result = infra::CompanyRepository::new(self.database.pool())
            .create_as_owner_with_kind(
                &self.config.installation_id,
                &self.config.owner_uuid,
                name,
                kind,
            )
            .await;
        self.record_org_write_denied_on_authority_error(
            "company",
            &self.config.installation_id,
            "created",
            &result,
        )
        .await;
        result
    }

    /// Atualiza nome da empresa com verificação de autoria transacional
    pub async fn owner_update_company_name(&self, company_id: &str, new_name: &str) -> Result<()> {
        self.require_owner_org_write("company", company_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::CompanyRepository::new(self.database.pool())
            .update_name_as_owner(company_id, installation_id, owner_id, new_name)
            .await;
        self.record_org_write_denied_on_authority_error("company", company_id, "updated", &result)
            .await;
        result
    }

    /// Arquiva empresa com verificação de autoria transacional
    pub async fn owner_archive_company(&self, company_id: &str) -> Result<()> {
        self.require_owner_org_write("company", company_id, "archived")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::CompanyRepository::new(self.database.pool())
            .archive_as_owner(company_id, installation_id, owner_id)
            .await;
        self.record_org_write_denied_on_authority_error("company", company_id, "archived", &result)
            .await;
        archive_scope_denial_as_generic(result)
    }

    /// Cria departamento com auditoria de autoria transacional
    pub async fn owner_create_department(
        &self,
        company_id: &str,
        code: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<crate::core::Department> {
        self.require_owner_org_write("department", &self.config.installation_id, "created")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::DepartmentRepository::new(self.database.pool())
            .create_as_owner(
                installation_id,
                owner_id,
                company_id,
                code,
                name,
                description,
            )
            .await;
        self.record_org_write_denied_on_authority_error(
            "department",
            installation_id,
            "created",
            &result,
        )
        .await;
        result
    }

    /// Atualiza nome do departamento com auditoria de autoria transacional
    pub async fn owner_update_department_name(
        &self,
        department_id: &str,
        new_name: &str,
    ) -> Result<()> {
        self.require_owner_org_write("department", department_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::DepartmentRepository::new(self.database.pool())
            .update_name_as_owner(department_id, installation_id, owner_id, new_name)
            .await;
        self.record_org_write_denied_on_authority_error(
            "department",
            department_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Arquiva departamento com auditoria de autoria transacional
    pub async fn owner_archive_department(&self, department_id: &str) -> Result<()> {
        self.require_owner_org_write("department", department_id, "archived")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::DepartmentRepository::new(self.database.pool())
            .archive_as_owner(department_id, installation_id, owner_id)
            .await;
        self.record_org_write_denied_on_authority_error(
            "department",
            department_id,
            "archived",
            &result,
        )
        .await;
        archive_scope_denial_as_generic(result)
    }

    /// Cria cargo com auditoria de autoria transacional
    pub async fn owner_create_position(
        &self,
        department_id: &str,
        name: &str,
        level: i32,
        authority_level: i32,
        description: Option<&str>,
    ) -> Result<crate::core::Position> {
        self.require_owner_org_write("position", &self.config.installation_id, "created")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::PositionRepository::new(self.database.pool())
            .create_as_owner(
                installation_id,
                owner_id,
                department_id,
                name,
                level,
                authority_level,
                description,
            )
            .await;
        self.record_org_write_denied_on_authority_error(
            "position",
            installation_id,
            "created",
            &result,
        )
        .await;
        result
    }

    /// Atualiza nome do cargo com auditoria de autoria transacional
    pub async fn owner_update_position_name(
        &self,
        position_id: &str,
        new_name: &str,
    ) -> Result<()> {
        self.require_owner_org_write("position", position_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::PositionRepository::new(self.database.pool())
            .update_name_as_owner(position_id, installation_id, owner_id, new_name)
            .await;
        self.record_org_write_denied_on_authority_error(
            "position",
            position_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Arquiva cargo com auditoria de autoria transacional
    pub async fn owner_archive_position(&self, position_id: &str) -> Result<()> {
        self.require_owner_org_write("position", position_id, "archived")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::PositionRepository::new(self.database.pool())
            .archive_as_owner(position_id, installation_id, owner_id)
            .await;
        self.record_org_write_denied_on_authority_error(
            "position",
            position_id,
            "archived",
            &result,
        )
        .await;
        archive_scope_denial_as_generic(result)
    }

    /// Atualiza descrição do cargo com auditoria de autoria transacional
    pub async fn owner_update_position_description(
        &self,
        position_id: &str,
        description: Option<&str>,
    ) -> Result<()> {
        self.require_owner_org_write("position", position_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::PositionRepository::new(self.database.pool())
            .update_description_as_owner(position_id, installation_id, owner_id, description)
            .await;
        self.record_org_write_denied_on_authority_error(
            "position",
            position_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Atualiza nome e descrição do cargo em uma única transação atômica
    pub async fn owner_update_position_details(
        &self,
        position_id: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<()> {
        self.require_owner_org_write("position", position_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::PositionRepository::new(self.database.pool())
            .update_details_as_owner(position_id, installation_id, owner_id, name, description)
            .await;
        self.record_org_write_denied_on_authority_error(
            "position",
            position_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Atualiza descrição do departamento com auditoria de autoria transacional
    pub async fn owner_update_department_description(
        &self,
        department_id: &str,
        description: Option<&str>,
    ) -> Result<()> {
        self.require_owner_org_write("department", department_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::DepartmentRepository::new(self.database.pool())
            .update_description_as_owner(department_id, installation_id, owner_id, description)
            .await;
        self.record_org_write_denied_on_authority_error(
            "department",
            department_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Atualiza nome e descrição do departamento em uma única transação atômica
    pub async fn owner_update_department_details(
        &self,
        department_id: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<()> {
        self.require_owner_org_write("department", department_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::DepartmentRepository::new(self.database.pool())
            .update_details_as_owner(department_id, installation_id, owner_id, name, description)
            .await;
        self.record_org_write_denied_on_authority_error(
            "department",
            department_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Atualiza supervisor do funcionário com autorização transacional
    pub async fn owner_update_employee_supervisor(
        &self,
        employee_id: &str,
        supervisor_id: Option<&str>,
    ) -> Result<()> {
        self.require_owner_org_write("employee", employee_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        // Obter company_id
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.status = 'active' AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id = self
            .org_employee_company_or_denied(company_id, employee_id, "updated")
            .await?;

        let result = infra::EmployeeRepository::new(self.database.pool())
            .update_supervisor_as_owner(
                employee_id,
                installation_id,
                owner_id,
                &company_id,
                supervisor_id,
            )
            .await;
        self.record_org_write_denied_on_authority_error(
            "employee",
            employee_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Cria funcionário com auditoria de autoria transacional
    pub async fn owner_create_employee(
        &self,
        position_id: &str,
        name: &str,
        responsibilities: Option<&str>,
        supervisor_id: Option<&str>,
    ) -> Result<crate::core::Employee> {
        self.require_owner_org_write("employee", &self.config.installation_id, "created")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        let result = infra::EmployeeRepository::new(self.database.pool())
            .create_as_owner(
                installation_id,
                owner_id,
                position_id,
                name,
                responsibilities,
                supervisor_id,
            )
            .await;
        self.record_org_write_denied_on_authority_error(
            "employee",
            installation_id,
            "created",
            &result,
        )
        .await;
        result
    }

    /// Atualiza informações do funcionário com auditoria transacional
    pub async fn owner_update_employee_info(
        &self,
        employee_id: &str,
        name: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        self.require_owner_org_write("employee", employee_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        // Obter company_id
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.status = 'active' AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id = self
            .org_employee_company_or_denied(company_id, employee_id, "updated")
            .await?;

        let result = infra::EmployeeRepository::new(self.database.pool())
            .update_info_as_owner(
                employee_id,
                installation_id,
                owner_id,
                &company_id,
                name,
                responsibilities,
            )
            .await;
        self.record_org_write_denied_on_authority_error(
            "employee",
            employee_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Atualiza responsabilidades do funcionário com auditoria transacional
    pub async fn owner_update_employee_responsibilities(
        &self,
        employee_id: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        self.require_owner_org_write("employee", employee_id, "updated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        // Obter company_id
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.status = 'active' AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id = self
            .org_employee_company_or_denied(company_id, employee_id, "updated")
            .await?;

        let result = infra::EmployeeRepository::new(self.database.pool())
            .update_responsibilities_as_owner(
                employee_id,
                installation_id,
                owner_id,
                &company_id,
                responsibilities,
            )
            .await;
        self.record_org_write_denied_on_authority_error(
            "employee",
            employee_id,
            "updated",
            &result,
        )
        .await;
        result
    }

    /// Desativa funcionário com auditoria transacional
    pub async fn owner_deactivate_employee(&self, employee_id: &str) -> Result<()> {
        self.require_owner_org_write("employee", employee_id, "deactivated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        // Obter company_id
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.status = 'active' AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id = self
            .org_employee_company_or_denied(company_id, employee_id, "deactivated")
            .await?;

        let result = infra::EmployeeRepository::new(self.database.pool())
            .deactivate_as_owner(employee_id, installation_id, owner_id, &company_id)
            .await;
        self.record_org_write_denied_on_authority_error(
            "employee",
            employee_id,
            "deactivated",
            &result,
        )
        .await;
        result
    }

    /// Alterar cargo do funcionário com autoria transacional
    pub async fn owner_change_employee_position(
        &self,
        employee_id: &str,
        new_position_id: &str,
        reason: Option<&str>,
    ) -> Result<crate::core::assignment::PositionChange> {
        let pool = self.database.pool();
        let installation_id = self.config.installation_id.clone();

        // Verificar sessão antes de qualquer operação
        if !self.owner_access.is_unlocked()? {
            // Registrar tentativa de escrita negada
            let _ = infra::audit::record_denied_owner_audit_write(
                pool,
                &installation_id,
                "employee",
                employee_id,
                "position_change",
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }

        let owner_id = &self.config.owner_uuid;

        // Obter company_id
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.status = 'active' AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(&installation_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id = self
            .org_employee_company_or_denied(company_id, employee_id, "position_change")
            .await?;

        let result = infra::EmployeeRepository::new(self.database.pool())
            .change_position_with_owner_as_owner(
                employee_id,
                &installation_id,
                owner_id,
                &company_id,
                new_position_id,
                reason,
            )
            .await;
        self.record_org_write_denied_on_authority_error(
            "employee",
            employee_id,
            "position_change",
            &result,
        )
        .await;
        result
    }

    /// Reativa funcionário com auditoria transacional
    pub async fn owner_reactivate_employee(&self, employee_id: &str) -> Result<()> {
        self.require_owner_org_write("employee", employee_id, "reactivated")
            .await?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        // Obter company_id
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id = self
            .org_employee_company_or_denied(company_id, employee_id, "reactivated")
            .await?;

        let result = infra::EmployeeRepository::new(self.database.pool())
            .reactivate_as_owner(employee_id, installation_id, owner_id, &company_id)
            .await;
        self.record_org_write_denied_on_authority_error(
            "employee",
            employee_id,
            "reactivated",
            &result,
        )
        .await;
        result
    }

    /// Resolve a empresa de um funcionário pela cadeia
    /// organizacional, escopada à instalação autenticada (M6 da
    /// auditoria da PR #142): funcionário de outra instalação não
    /// resolve empresa aqui.
    async fn employee_company_id(&self, employee_id: &str) -> Result<String> {
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(&self.config.installation_id)
        .fetch_optional(self.database.pool())
        .await?;
        company_id.ok_or_else(|| TinaError::Other("Funcionário não encontrado".to_string()))
    }

    /// Exige sessão desbloqueada para escrita de memória, registrando a
    /// tentativa negada na trilha de auditoria (padrão de
    /// `owner_change_employee_position`).
    async fn require_owner_memory_write(&self, employee_id: &str, action: &str) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "employee_memory",
                employee_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        Ok(())
    }

    /// Propõe um aprendizado candidato para a memória profissional de
    /// um funcionário (issue #59). A candidata nasce aguardando
    /// revisão: não é memória vigente até ser aprovada. A
    /// proveniência é obrigatória e validada no repositório; este
    /// caminho do proprietário só aceita a origem do proprietário
    /// (outras origens terão caminhos próprios de extração).
    pub async fn owner_propose_employee_memory(
        &self,
        employee_id: &str,
        candidate: crate::core::memory::NewMemoryCandidate<'_>,
    ) -> Result<String> {
        self.require_owner_memory_write(employee_id, "memory_propose")
            .await?;
        let company_id = self.employee_company_id(employee_id).await?;
        infra::EmployeeMemoryRepository::new(self.database.pool())
            .propose_candidate_as_owner(
                &self.config.installation_id,
                &self.config.owner_uuid,
                &company_id,
                employee_id,
                candidate,
            )
            .await
    }

    /// Aprova uma candidata de memória na revisão supervisionada,
    /// tornando-a memória vigente do funcionário. Correções aprovadas
    /// substituem a versão anterior na mesma transação.
    pub async fn owner_approve_employee_memory(
        &self,
        employee_id: &str,
        memory_id: &str,
        review_note: Option<&str>,
    ) -> Result<()> {
        self.require_owner_memory_write(employee_id, "memory_approve")
            .await?;
        let company_id = self.employee_company_id(employee_id).await?;
        infra::EmployeeMemoryRepository::new(self.database.pool())
            .approve_as_owner(
                &self.config.installation_id,
                &self.config.owner_uuid,
                &company_id,
                employee_id,
                memory_id,
                review_note,
            )
            .await
    }

    /// Rejeita uma candidata de memória na revisão supervisionada. A
    /// entrada permanece no histórico e nunca é utilizável.
    pub async fn owner_reject_employee_memory(
        &self,
        employee_id: &str,
        memory_id: &str,
        review_note: Option<&str>,
    ) -> Result<()> {
        self.require_owner_memory_write(employee_id, "memory_reject")
            .await?;
        let company_id = self.employee_company_id(employee_id).await?;
        infra::EmployeeMemoryRepository::new(self.database.pool())
            .reject_as_owner(
                &self.config.installation_id,
                &self.config.owner_uuid,
                &company_id,
                employee_id,
                memory_id,
                review_note,
            )
            .await
    }

    /// Revoga uma memória vigente, com motivo obrigatório. A entrada
    /// sai da leitura corrente e permanece no histórico auditável.
    pub async fn owner_revoke_employee_memory(
        &self,
        employee_id: &str,
        memory_id: &str,
        reason: &str,
    ) -> Result<()> {
        self.require_owner_memory_write(employee_id, "memory_revoke")
            .await?;
        let company_id = self.employee_company_id(employee_id).await?;
        infra::EmployeeMemoryRepository::new(self.database.pool())
            .revoke_as_owner(
                &self.config.installation_id,
                &self.config.owner_uuid,
                &company_id,
                employee_id,
                memory_id,
                reason,
            )
            .await
    }

    /// Lista a memória vigente (aprovada) de um funcionário. Somente
    /// entradas aprovadas são devolvidas: candidatas e revogadas
    /// nunca são lidas como memória corrente.
    pub async fn owner_list_employee_memories(
        &self,
        employee_id: &str,
    ) -> Result<Vec<crate::core::memory::EmployeeMemoryEntry>> {
        self.require_owner(Operation::Read)?;
        let company_id = self.employee_company_id(employee_id).await?;
        let entries = infra::EmployeeMemoryRepository::new(self.database.pool())
            .list_current(&self.config.installation_id, &company_id, employee_id)
            .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Lista as candidatas de memória aguardando revisão
    /// supervisionada para um funcionário.
    pub async fn owner_list_pending_employee_memories(
        &self,
        employee_id: &str,
    ) -> Result<Vec<crate::core::memory::EmployeeMemoryEntry>> {
        self.require_owner(Operation::Read)?;
        let company_id = self.employee_company_id(employee_id).await?;
        let entries = infra::EmployeeMemoryRepository::new(self.database.pool())
            .list_pending_review(&self.config.installation_id, &company_id, employee_id)
            .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Lista o histórico completo e auditável da memória de um
    /// funcionário, incluindo versões substituídas e revogadas.
    pub async fn owner_employee_memory_history(
        &self,
        employee_id: &str,
    ) -> Result<Vec<crate::core::memory::EmployeeMemoryEntry>> {
        self.require_owner(Operation::Read)?;
        let company_id = self.employee_company_id(employee_id).await?;
        let entries = infra::EmployeeMemoryRepository::new(self.database.pool())
            .list_history(&self.config.installation_id, &company_id, employee_id)
            .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Exige sessão desbloqueada para escrita de habilidades,
    /// registrando a tentativa negada na trilha de auditoria
    /// (padrão de `require_owner_memory_write`). O `entity_type`
    /// acompanha o `entity_id`: negação de vínculo de cargo é
    /// registrada como cargo, não como habilidade.
    async fn require_owner_skill_write(
        &self,
        entity_type: &str,
        entity_id: &str,
        action: &str,
    ) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                entity_type,
                entity_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        self.require_owner(Operation::Write)
    }

    /// Marcador da sessão atual para escritas de habilidades: a
    /// transação só confirma se a sessão não tiver mudado.
    fn skill_session_marker(&self) -> Result<std::time::Instant> {
        self.owner_access
            .session_marker()?
            .ok_or_else(|| TinaError::Unauthorized("sessão bloqueada".into()))
    }

    /// Lista a biblioteca de habilidades da instalação: habilidades
    /// e versões com estado, escopo (empresa) e ferramentas
    /// requeridas. Somente leitura.
    pub async fn owner_list_skill_library(&self) -> Result<Vec<infra::skills::SkillLibraryEntry>> {
        self.require_owner(Operation::Read)?;
        let entries =
            infra::skills::list_skill_library(self.database.pool(), &self.config.installation_id)
                .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Lista as habilidades vinculadas a um funcionário, com versão,
    /// estado e se o vínculo está vigente para execução.
    pub async fn owner_list_employee_skills(
        &self,
        employee_id: &str,
    ) -> Result<Vec<infra::skills::EmployeeSkillAssignment>> {
        self.require_owner(Operation::Read)?;
        let entries = infra::skills::list_employee_skills(
            self.database.pool(),
            &self.config.installation_id,
            employee_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Cria uma habilidade na biblioteca da empresa indicada. A
    /// habilidade nasce sem versões; o procedimento entra como
    /// versão em rascunho e só orienta execuções após publicação.
    pub async fn owner_create_skill(
        &self,
        company_id: &str,
        name: &str,
        objective: &str,
    ) -> Result<String> {
        self.require_owner_skill_write("company", company_id, "skill_create")
            .await?;
        let marker = self.skill_session_marker()?;
        infra::skills::create_skill(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            company_id,
            name,
            objective,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Cria a próxima versão de uma habilidade, em rascunho. O
    /// manifesto é validado no backend (JSON, ferramentas
    /// requeridas do catálogo delegável); versão em rascunho nunca
    /// entra na execução.
    pub async fn owner_create_skill_version(&self, skill_id: &str, manifest: &str) -> Result<i64> {
        self.require_owner_skill_write("skill", skill_id, "skill_version_create")
            .await?;
        let marker = self.skill_session_marker()?;
        infra::skills::create_skill_version(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            skill_id,
            manifest,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Avança o ciclo de vida de uma versão de habilidade
    /// (`validated`, `published` ou `retired`). Publicar torna a
    /// versão vinculável; descontinuar a retira das execuções,
    /// inclusive das revalidações em andamento.
    pub async fn owner_transition_skill_version(
        &self,
        skill_id: &str,
        version: i64,
        target_status: &str,
    ) -> Result<()> {
        self.require_owner_skill_write("skill", skill_id, "skill_version_transition")
            .await?;
        let marker = self.skill_session_marker()?;
        infra::skills::transition_skill_version(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            skill_id,
            version,
            target_status,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Vincula uma versão publicada de habilidade a um funcionário
    /// (treinamento). O vínculo orienta execuções futuras; não
    /// concede ferramentas nem permissões.
    pub async fn owner_assign_employee_skill(
        &self,
        employee_id: &str,
        skill_id: &str,
        version: i64,
        justification: &str,
    ) -> Result<()> {
        self.require_owner_skill_write("employee", employee_id, "skill_assign")
            .await?;
        let marker = self.skill_session_marker()?;
        infra::skills::assign_employee_skill(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            employee_id,
            skill_id,
            version,
            justification,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Remove o vínculo de uma habilidade do funcionário. A próxima
    /// execução já não aplica a habilidade, e uma execução em
    /// andamento é recusada na revalidação.
    pub async fn owner_unassign_employee_skill(
        &self,
        employee_id: &str,
        skill_id: &str,
    ) -> Result<()> {
        self.require_owner_skill_write("employee", employee_id, "skill_unassign")
            .await?;
        let marker = self.skill_session_marker()?;
        infra::skills::unassign_employee_skill(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            employee_id,
            skill_id,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Roda a validação determinística de uma versão candidata de
    /// habilidade e registra a rodada (migration 038). Rodada
    /// aprovada sobre um rascunho avança a versão para validada;
    /// rodada reprovada bloqueia a publicação pelo gate. Rodar de
    /// novo sobre o mesmo conteúdo produz o mesmo resultado
    /// (replay).
    pub async fn owner_validate_skill_version(
        &self,
        skill_id: &str,
        version: i64,
    ) -> Result<infra::skills::SkillValidationRun> {
        self.require_owner_skill_write("skill", skill_id, "skill_version_validate")
            .await?;
        let marker = self.skill_session_marker()?;
        infra::skills::validate_skill_version(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            skill_id,
            version,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Lista o conjunto recomendado de habilidades de um cargo.
    /// Somente leitura.
    pub async fn owner_list_position_skills(
        &self,
        position_id: &str,
    ) -> Result<Vec<infra::skills::PositionSkillLink>> {
        self.require_owner(Operation::Read)?;
        let entries = infra::skills::list_position_skills(
            self.database.pool(),
            &self.config.installation_id,
            position_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Adiciona uma versão publicada ao conjunto recomendado de um
    /// cargo. Vale para contratações e ativações futuras:
    /// funcionários atuais só recebem a habilidade por atribuição
    /// explícita.
    pub async fn owner_add_position_skill(
        &self,
        position_id: &str,
        skill_id: &str,
        version: i64,
    ) -> Result<()> {
        self.require_owner_skill_write("position", position_id, "position_skill_add")
            .await?;
        let marker = self.skill_session_marker()?;
        infra::skills::add_position_skill(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            position_id,
            skill_id,
            version,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Remove uma habilidade do conjunto recomendado de um cargo,
    /// sem tocar vínculos já materializados em funcionários.
    pub async fn owner_remove_position_skill(
        &self,
        position_id: &str,
        skill_id: &str,
    ) -> Result<()> {
        self.require_owner_skill_write("position", position_id, "position_skill_remove")
            .await?;
        let marker = self.skill_session_marker()?;
        infra::skills::remove_position_skill(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            position_id,
            skill_id,
            &|| self.assert_plan_session(marker),
        )
        .await
    }

    /// Porta de sessão para os commands IPC de escrita de
    /// avaliações: a sessão é conferida (com negação auditada)
    /// antes da validação dos valores recebidos, para uma entrada
    /// inválida com sessão bloqueada não vazar a ordem das
    /// checagens nem pular o registro da tentativa (M4 da auditoria
    /// da PR #142). Os métodos `owner_*` reconferem a sessão ao
    /// executar.
    pub async fn ensure_owner_performance_write(
        &self,
        employee_id: &str,
        action: &str,
    ) -> Result<()> {
        self.require_owner_performance_write(employee_id, action)
            .await
    }

    /// Exige sessão desbloqueada para escrita de avaliações
    /// profissionais, registrando a tentativa negada na trilha de
    /// auditoria (padrão de `require_owner_memory_write`).
    async fn require_owner_performance_write(&self, employee_id: &str, action: &str) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "performance_review",
                employee_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        Ok(())
    }

    /// Resolve o escopo de uma avaliação para o caminho do
    /// proprietário: a avaliação precisa pertencer ao funcionário, à
    /// empresa resolvida dele e à instalação. Divergência retorna
    /// erro de validação genérico, sem vazar a existência da
    /// avaliação em outro escopo.
    async fn performance_review_in_scope(
        &self,
        employee_id: &str,
        review_id: &str,
    ) -> Result<(String, infra::PerformanceReview)> {
        let company_id = self.employee_company_id(employee_id).await?;
        let review = infra::PerformanceReviewRepository::new(self.database.pool())
            .get(review_id, &self.config.installation_id)
            .await?
            .filter(|review| review.employee_id == employee_id && review.company_id == company_id)
            .ok_or_else(|| {
                TinaError::Validation("avaliação não localizada para este funcionário".to_string())
            })?;
        Ok((company_id, review))
    }

    /// Cria um rascunho de avaliação profissional para um funcionário
    /// (issue #60). O rascunho só vira registro após evidências,
    /// critérios e conclusão com revisão do proprietário.
    ///
    /// A proveniência não é forjável por este caminho: o avaliador
    /// gravado é sempre o proprietário (`ReviewerType::Owner` +
    /// `owner_uuid` da configuração). Rascunhos da Tina Central têm
    /// caminho próprio supervisionado
    /// (`owner_generate_performance_draft`); os de superior virão
    /// com a supervisão.
    pub async fn owner_create_performance_review(
        &self,
        employee_id: &str,
        draft: crate::core::performance::ValidatedReviewDraft,
    ) -> Result<infra::PerformanceReview> {
        self.require_owner_performance_write(employee_id, "performance_create")
            .await?;
        let company_id = self.employee_company_id(employee_id).await?;
        infra::PerformanceReviewRepository::new(self.database.pool())
            .create_draft(infra::NewPerformanceReview {
                installation_id: &self.config.installation_id,
                company_id: &company_id,
                employee_id,
                period_start: &draft.period_start,
                period_end: &draft.period_end,
                reviewer_type: infra::ReviewerType::Owner,
                reviewer_id: &self.config.owner_uuid,
                outcome: draft.outcome,
                summary: &draft.summary,
            })
            .await
    }

    /// Adiciona uma evidência referenciada a um rascunho de avaliação
    /// do funcionário.
    pub async fn owner_add_performance_evidence(
        &self,
        employee_id: &str,
        review_id: &str,
        evidence: crate::core::performance::ValidatedEvidence,
    ) -> Result<infra::ReviewEvidence> {
        self.require_owner_performance_write(employee_id, "performance_add_evidence")
            .await?;
        self.performance_review_in_scope(employee_id, review_id)
            .await?;
        infra::PerformanceReviewRepository::new(self.database.pool())
            .add_evidence(
                review_id,
                &self.config.installation_id,
                infra::NewReviewEvidence {
                    evidence_kind: evidence.evidence_kind,
                    evidence_ref: &evidence.evidence_ref,
                    description: &evidence.description,
                    occurred_at: evidence.occurred_at.as_deref(),
                },
            )
            .await
    }

    /// Adiciona um critério estruturado a um rascunho de avaliação do
    /// funcionário.
    pub async fn owner_add_performance_criterion(
        &self,
        employee_id: &str,
        review_id: &str,
        criterion: crate::core::performance::ValidatedCriterion,
    ) -> Result<infra::ReviewCriterion> {
        self.require_owner_performance_write(employee_id, "performance_add_criterion")
            .await?;
        self.performance_review_in_scope(employee_id, review_id)
            .await?;
        infra::PerformanceReviewRepository::new(self.database.pool())
            .add_criterion(
                review_id,
                &self.config.installation_id,
                infra::NewReviewCriterion {
                    criterion_key: &criterion.criterion_key,
                    verdict: criterion.verdict,
                    justification: &criterion.justification,
                },
            )
            .await
    }

    /// Conclui um rascunho de avaliação com a revisão do
    /// proprietário. Rascunhos de supersessão concluem pela
    /// supersessão (a versão anterior sai das vigentes na mesma
    /// operação); os demais, pela conclusão comum. O repositório
    /// exige ao menos uma evidência e um critério.
    pub async fn owner_complete_performance_review(
        &self,
        employee_id: &str,
        review_id: &str,
    ) -> Result<infra::PerformanceReview> {
        self.require_owner_performance_write(employee_id, "performance_complete")
            .await?;
        let (_, review) = self
            .performance_review_in_scope(employee_id, review_id)
            .await?;
        let repo = infra::PerformanceReviewRepository::new(self.database.pool());
        if review.supersedes_id.is_some() {
            repo.complete_supersession(
                review_id,
                &self.config.installation_id,
                &self.config.owner_uuid,
            )
            .await
        } else {
            repo.complete(
                review_id,
                &self.config.installation_id,
                &self.config.owner_uuid,
            )
            .await
        }
    }

    /// Cria um rascunho de supersessão que corrige uma avaliação
    /// concluída, com motivo obrigatório. A versão atual continua
    /// vigente até o novo rascunho ser lastreado e concluído.
    pub async fn owner_supersede_performance_review(
        &self,
        employee_id: &str,
        review_id: &str,
        reason: &str,
        draft: crate::core::performance::ValidatedReviewDraft,
    ) -> Result<infra::PerformanceReview> {
        self.require_owner_performance_write(employee_id, "performance_supersede")
            .await?;
        let reason = crate::core::performance::validate_supersession_reason(reason)
            .map_err(TinaError::Validation)?;
        let (company_id, _) = self
            .performance_review_in_scope(employee_id, review_id)
            .await?;
        infra::PerformanceReviewRepository::new(self.database.pool())
            .supersede(
                review_id,
                &self.config.installation_id,
                reason,
                infra::NewPerformanceReview {
                    installation_id: &self.config.installation_id,
                    company_id: &company_id,
                    employee_id,
                    period_start: &draft.period_start,
                    period_end: &draft.period_end,
                    reviewer_type: infra::ReviewerType::Owner,
                    reviewer_id: &self.config.owner_uuid,
                    outcome: draft.outcome,
                    summary: &draft.summary,
                },
            )
            .await
    }

    /// Lista o histórico completo de avaliações de um funcionário
    /// (rascunhos, vigentes e substituídas).
    pub async fn owner_list_performance_reviews(
        &self,
        employee_id: &str,
    ) -> Result<Vec<infra::PerformanceReview>> {
        self.require_owner(Operation::Read)?;
        self.employee_company_id(employee_id).await?;
        let reviews = infra::PerformanceReviewRepository::new(self.database.pool())
            .list_history(employee_id, &self.config.installation_id)
            .await?;
        self.require_owner(Operation::Read)?;
        Ok(reviews)
    }

    /// Detalha uma avaliação do funcionário com seus critérios e
    /// evidências, exigindo o escopo exato (funcionário + empresa +
    /// instalação).
    pub async fn owner_performance_review_detail(
        &self,
        employee_id: &str,
        review_id: &str,
    ) -> Result<crate::core::performance::PerformanceReviewDetail> {
        self.require_owner(Operation::Read)?;
        let (_, review) = self
            .performance_review_in_scope(employee_id, review_id)
            .await?;
        let repo = infra::PerformanceReviewRepository::new(self.database.pool());
        let criteria = repo
            .list_criteria(review_id, &self.config.installation_id)
            .await?;
        let evidence = repo
            .list_evidence(review_id, &self.config.installation_id)
            .await?;
        self.require_owner(Operation::Read)?;
        Ok(crate::core::performance::PerformanceReviewDetail {
            review,
            criteria,
            evidence,
        })
    }

    /// Conta os resultados das avaliações vigentes de um funcionário
    /// (métrica verificável: recusa legítima é contada separadamente
    /// de falha).
    pub async fn owner_performance_outcome_counts(
        &self,
        employee_id: &str,
    ) -> Result<infra::OutcomeCounts> {
        self.require_owner(Operation::Read)?;
        self.employee_company_id(employee_id).await?;
        let counts = infra::PerformanceReviewRepository::new(self.database.pool())
            .outcome_counts(employee_id, &self.config.installation_id)
            .await?;
        self.require_owner(Operation::Read)?;
        Ok(counts)
    }

    /// Métricas agregadas de avaliação da instalação para o Comando
    /// Central (issue #60): avaliações vigentes por resultado
    /// (recusa legítima separada de falha), rascunhos aguardando
    /// revisão e o detalhe por funcionário — tudo derivado dos
    /// registros reais, com sessão verificada e escopo de
    /// instalação.
    pub async fn owner_performance_central_metrics(
        &self,
    ) -> Result<infra::PerformanceCentralMetrics> {
        self.require_owner(Operation::Read)?;
        let metrics = infra::PerformanceReviewRepository::new(self.database.pool())
            .installation_metrics(&self.config.installation_id)
            .await?;
        self.require_owner(Operation::Read)?;
        Ok(metrics)
    }

    /// Exige sessão desbloqueada para escrita no prontuário,
    /// registrando a tentativa negada na trilha de auditoria (padrão
    /// de `require_owner_memory_write`).
    async fn require_owner_prontuario_write(&self, employee_id: &str, action: &str) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "professional_record",
                employee_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        Ok(())
    }

    /// Exige sessão desbloqueada para consultar o prontuário,
    /// registrando a tentativa negada na trilha de auditoria. O
    /// prontuário é dado profissional sensível: consulta negada e
    /// consulta realizada deixam registro (decisão F2).
    async fn require_owner_prontuario_read(&self, employee_id: &str, action: &str) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "professional_record",
                employee_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        self.require_owner(Operation::Read)
    }

    /// Registra uma consulta ao prontuário na trilha organizacional,
    /// com autoria do proprietário autenticado e sem copiar o
    /// conteúdo dos registros para os metadados. Se o registro da
    /// consulta falhar, a consulta falha junto: prontuário não é
    /// entregue sem auditoria.
    async fn audit_prontuario_consultation(
        &self,
        employee_id: &str,
        company_id: &str,
        action: &str,
        scope: &str,
        records_returned: usize,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO organizational_audit_events \
             (id, installation_id, company_id, entity_type, entity_id, action, outcome, \
              actor_type, actor_id, metadata_json) \
             VALUES (?, ?, ?, 'professional_record', ?, ?, 'success', 'owner', ?, ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&self.config.installation_id)
        .bind(company_id)
        .bind(employee_id)
        .bind(action)
        .bind(&self.config.owner_uuid)
        .bind(
            serde_json::json!({
                "employee_id": employee_id,
                "scope": scope,
                "records_returned": records_returned,
            })
            .to_string(),
        )
        .execute(self.database.pool())
        .await?;
        Ok(())
    }

    /// Lista o histórico completo do prontuário de um funcionário
    /// (todas as versões e empresas, com a origem de cada registro).
    /// A consulta é auditada.
    pub async fn owner_employee_record_history(
        &self,
        employee_id: &str,
    ) -> Result<Vec<infra::ProfessionalRecord>> {
        self.require_owner_prontuario_read(employee_id, "history_consulted")
            .await?;
        let company_id = self.owner_employee_company_id(employee_id).await?;
        let records = infra::ProfessionalRecordRepository::new(self.database.pool())
            .list_full_history(&self.config.installation_id, employee_id)
            .await?;
        self.require_owner_prontuario_read(employee_id, "history_consulted")
            .await?;
        self.audit_prontuario_consultation(
            employee_id,
            &company_id,
            "history_consulted",
            "full_history",
            records.len(),
        )
        .await?;
        Ok(records)
    }

    /// Lista o perfil vigente do prontuário de um funcionário
    /// (versões atuais, com a origem de cada registro). A consulta é
    /// auditada.
    pub async fn owner_employee_current_records(
        &self,
        employee_id: &str,
    ) -> Result<Vec<infra::ProfessionalRecord>> {
        self.require_owner_prontuario_read(employee_id, "current_records_consulted")
            .await?;
        let company_id = self.owner_employee_company_id(employee_id).await?;
        let records = infra::ProfessionalRecordRepository::new(self.database.pool())
            .list_current_full_history(&self.config.installation_id, employee_id)
            .await?;
        self.require_owner_prontuario_read(employee_id, "current_records_consulted")
            .await?;
        self.audit_prontuario_consultation(
            employee_id,
            &company_id,
            "current_records_consulted",
            "full_history",
            records.len(),
        )
        .await?;
        Ok(records)
    }

    /// Acrescenta um registro ao prontuário de um funcionário
    /// (issue #57). A empresa de origem gravada é a empresa atual do
    /// funcionário resolvida pelo backend; correções apontam para a
    /// versão anterior do mesmo funcionário e nunca editam o
    /// histórico.
    pub async fn owner_append_employee_record(
        &self,
        employee_id: &str,
        draft: crate::core::prontuario::ValidatedRecordDraft,
    ) -> Result<infra::ProfessionalRecord> {
        self.require_owner_prontuario_write(employee_id, "record_append")
            .await?;
        let company_id = self.owner_employee_company_id(employee_id).await?;
        let repo = infra::ProfessionalRecordRepository::new(self.database.pool());
        let record_id = repo
            .append_record_as_owner(
                &self.config.installation_id,
                &self.config.owner_uuid,
                &company_id,
                employee_id,
                infra::NewProfessionalRecord {
                    category: draft.category.as_str(),
                    description: &draft.description,
                    evidence_ref: draft.evidence_ref.as_deref(),
                    evidence_status: draft.evidence_status.as_str(),
                    supersedes_id: draft.supersedes_id.as_deref(),
                },
            )
            .await?;
        repo.get_record(&self.config.installation_id, employee_id, &record_id)
            .await?
            .ok_or_else(|| TinaError::Other("registro não localizado após a gravação".to_string()))
    }

    /// Transfere um funcionário para um cargo de outra empresa da
    /// mesma instalação, preservando o prontuário e as origens dos
    /// registros (decisão F2). O motivo é obrigatório e fica
    /// registrado na transferência e no prontuário.
    pub async fn owner_transfer_employee_company(
        &self,
        employee_id: &str,
        to_position_id: &str,
        reason: &str,
    ) -> Result<infra::CompanyTransfer> {
        self.require_owner_prontuario_write(employee_id, "company_transfer")
            .await?;
        let reason = crate::core::prontuario::validate_transfer_reason(reason)
            .map_err(TinaError::Validation)?;
        self.owner_employee_company_id(employee_id).await?;
        infra::ProfessionalRecordRepository::new(self.database.pool())
            .transfer_employee_as_owner(
                &self.config.installation_id,
                &self.config.owner_uuid,
                employee_id,
                to_position_id,
                &reason,
            )
            .await
    }

    /// Lista as transferências entre empresas de um funcionário. A
    /// consulta é auditada.
    pub async fn owner_list_employee_transfers(
        &self,
        employee_id: &str,
    ) -> Result<Vec<infra::CompanyTransfer>> {
        self.require_owner_prontuario_read(employee_id, "transfers_consulted")
            .await?;
        let company_id = self.owner_employee_company_id(employee_id).await?;
        let transfers = infra::ProfessionalRecordRepository::new(self.database.pool())
            .list_transfers(&self.config.installation_id, employee_id)
            .await?;
        self.require_owner_prontuario_read(employee_id, "transfers_consulted")
            .await?;
        self.audit_prontuario_consultation(
            employee_id,
            &company_id,
            "transfers_consulted",
            "full_history",
            transfers.len(),
        )
        .await?;
        Ok(transfers)
    }

    /// Lista os cargos de outras empresas que podem receber o
    /// funcionário em uma transferência entre empresas. Segue o
    /// padrão das demais leituras do prontuário: sessão bloqueada
    /// nega com evento auditado e a consulta realizada registra
    /// auditoria (só contagens e escopo nos metadados), fail-closed.
    pub async fn owner_list_transfer_targets(
        &self,
        employee_id: &str,
    ) -> Result<Vec<infra::TransferTarget>> {
        self.require_owner_prontuario_read(employee_id, "transfer_targets_consulted")
            .await?;
        let company_id = self.owner_employee_company_id(employee_id).await?;
        let targets = infra::ProfessionalRecordRepository::new(self.database.pool())
            .list_transfer_targets(&self.config.installation_id, employee_id)
            .await?;
        self.require_owner_prontuario_read(employee_id, "transfer_targets_consulted")
            .await?;
        self.audit_prontuario_consultation(
            employee_id,
            &company_id,
            "transfer_targets_consulted",
            "transfer_targets",
            targets.len(),
        )
        .await?;
        Ok(targets)
    }

    /// Resolve a empresa de um funcionário dentro da instalação.
    async fn owner_employee_company_id(&self, employee_id: &str) -> Result<String> {
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(&self.config.installation_id)
        .fetch_optional(self.database.pool())
        .await?;

        company_id.ok_or_else(|| TinaError::Other("Funcionário não encontrado".to_string()))
    }

    /// Porta de sessão para o command IPC de transição de estado
    /// operacional: a sessão é conferida (com negação auditada) antes
    /// da validação dos valores recebidos, para uma entrada inválida
    /// com sessão bloqueada não vazar a ordem das checagens nem pular
    /// o registro da tentativa (mesmo padrão M4 das avaliações). O
    /// método `owner_transition_employee_state` reconfere a sessão ao
    /// executar.
    pub async fn ensure_owner_operational_write(
        &self,
        employee_id: &str,
        action: &str,
    ) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "operational_state",
                employee_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        Ok(())
    }

    /// Transiciona o estado operacional de um funcionário (issue #61).
    ///
    /// A transição é validada pela matriz de estados e registrada no
    /// histórico append-only com origem do proprietário, motivo e
    /// responsável resolvido pela cadeia de supervisão.
    ///
    /// Com uma revisão de execução pendente (issue #158), decidir
    /// pela fila resolve a revisão: aprovar (`working`) entrega o
    /// conteúdo retido com o evento assinado da decisão e conclui a
    /// trilha; recusar (`available`) encerra sem entregar.
    /// Suspender ou desligar encerra a revisão pelo sistema, sem
    /// entrega, com o evento `denied` correspondente.
    pub async fn owner_transition_employee_state(
        &self,
        employee_id: &str,
        new_state: crate::core::OperationalState,
        reason: &str,
        delegation_id: Option<&str>,
    ) -> Result<crate::core::OperationalTransition> {
        self.transition_employee_state_with_recorder(
            employee_id,
            new_state,
            reason,
            delegation_id,
            &infra::agent_execution::VaultAuditRecorder,
        )
        .await
    }

    /// Transição com registrador de auditoria injetável (testes em
    /// bancos descartáveis); produção usa
    /// [`Self::owner_transition_employee_state`].
    pub(crate) async fn transition_employee_state_with_recorder(
        &self,
        employee_id: &str,
        new_state: crate::core::OperationalState,
        reason: &str,
        delegation_id: Option<&str>,
        recorder: &dyn infra::agent_execution::AuditEventRecorder,
    ) -> Result<crate::core::OperationalTransition> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;
        let company_id = self.owner_employee_company_id(employee_id).await?;
        let pool = self.database.pool();

        let pending_review = match infra::execution_review::active_review_for_employee(
            pool,
            installation_id,
            &company_id,
            employee_id,
        )
        .await?
        {
            Some(review) => Some(review),
            // Revisão fora de escopo por transferência entre
            // empresas durante a espera (issue #158): a fila
            // genérica também resolve pela decisão, que encerra a
            // revisão pelo sistema sem entrega — nunca uma saída
            // bloqueada sem caminho de resolução.
            None => {
                infra::execution_review::active_review_for_employee_any_company(
                    pool,
                    installation_id,
                    employee_id,
                )
                .await?
            }
        };
        if let Some(review) = pending_review {
            match new_state {
                crate::core::OperationalState::Working
                | crate::core::OperationalState::Available => {
                    let approve = new_state == crate::core::OperationalState::Working;
                    infra::execution_review::decide_review(
                        pool,
                        installation_id,
                        owner_id,
                        &review.id,
                        approve,
                        reason,
                        recorder,
                    )
                    .await?;
                    self.require_owner(Operation::Write)?;
                    return infra::OperationalStateService::new(pool)
                        .current_state(employee_id, &company_id)
                        .await
                        .map(|snapshot| snapshot.last_transition);
                }
                crate::core::OperationalState::Suspended
                | crate::core::OperationalState::Terminated => {
                    let transition = infra::OperationalStateService::new(pool)
                        .transition_with_owner(
                            employee_id,
                            &company_id,
                            installation_id,
                            owner_id,
                            new_state,
                            reason,
                            delegation_id,
                        )
                        .await?;
                    // A transição já encerrou a revisão pelo sistema
                    // (mesma transação); o evento assinado `denied`
                    // correspondente é gravado agora, em melhor
                    // esforço, sem alterar o encerramento. A
                    // gravação reconfere o estado vigente da revisão
                    // e não duplica um `denied` de encerramento já
                    // registrado (issue #160, item n2): se uma
                    // operação concorrente já decidiu a revisão,
                    // nenhum evento de encerramento é gravado.
                    infra::execution_review::record_system_close_event(
                        pool,
                        installation_id,
                        owner_id,
                        &review,
                        "revisão encerrada pelo sistema: funcionário suspenso ou desligado com revisão pendente; resultado retido não entregue",
                        recorder,
                    )
                    .await;
                    return Ok(transition);
                }
                crate::core::OperationalState::AwaitingApproval => {}
            }
        }

        infra::OperationalStateService::new(pool)
            .transition_with_owner(
                employee_id,
                &company_id,
                installation_id,
                owner_id,
                new_state,
                reason,
                delegation_id,
            )
            .await
    }

    /// Porta de sessão para o command IPC de decisão de revisão:
    /// sessão conferida (com negação auditada) antes da validação
    /// dos valores, no padrão de
    /// [`Self::ensure_owner_operational_write`].
    pub async fn ensure_owner_review_write(&self, review_id: &str, action: &str) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "execution_review",
                review_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        Ok(())
    }

    /// Decide uma revisão de execução pendente (issue #158).
    ///
    /// Aprovação entrega o conteúdo retido e grava o evento assinado
    /// `executed` na decisão; recusa encerra sem entregar, com
    /// motivo e evento `denied`. Funcionário bloqueado durante a
    /// espera encerra a revisão pelo sistema, sem entrega.
    pub async fn owner_decide_execution_review(
        &self,
        review_id: &str,
        approve: bool,
        reason: &str,
    ) -> Result<crate::core::ReviewDecision> {
        self.decide_execution_review_with_recorder(
            review_id,
            approve,
            reason,
            &infra::agent_execution::VaultAuditRecorder,
        )
        .await
    }

    /// Decisão com registrador injetável (testes em bancos
    /// descartáveis); produção usa
    /// [`Self::owner_decide_execution_review`].
    ///
    /// Limite aceito e documentado (issue #160, item m6): a sessão
    /// é reconferida depois da decisão, no padrão das demais
    /// escritas do proprietário. Se a sessão bloquear durante a
    /// decisão, o chamador recebe o erro de sessão, mas a decisão
    /// já pousou — ela é um ato registrado com evento assinado e
    /// não é desfeita por um bloqueio posterior de sessão. O
    /// conteúdo aprovado não é devolvido a uma sessão bloqueada;
    /// após desbloquear, ele continua entregável por
    /// [`Self::owner_delivered_review_content`], que reconfere
    /// estado, vínculo do evento e digest a cada leitura.
    pub(crate) async fn decide_execution_review_with_recorder(
        &self,
        review_id: &str,
        approve: bool,
        reason: &str,
        recorder: &dyn infra::agent_execution::AuditEventRecorder,
    ) -> Result<crate::core::ReviewDecision> {
        self.require_owner(Operation::Write)?;
        let decision = infra::execution_review::decide_review(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            review_id,
            approve,
            reason,
            recorder,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(decision)
    }

    /// Revisão ativa de um funcionário, com o conteúdo retido para o
    /// proprietário decidir (dado do proprietário na própria
    /// instalação, atrás da sessão desbloqueada).
    pub async fn owner_employee_execution_review(
        &self,
        employee_id: &str,
    ) -> Result<Option<crate::core::ExecutionReview>> {
        self.require_owner(Operation::Read)?;
        let company_id = self.owner_employee_company_id(employee_id).await?;
        let review = infra::execution_review::active_review_for_employee(
            self.database.pool(),
            &self.config.installation_id,
            &company_id,
            employee_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(review)
    }

    /// Revisões ativas de uma empresa da instalação, da mais antiga
    /// à mais nova.
    pub async fn owner_company_execution_reviews(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::core::ExecutionReview>> {
        self.require_owner(Operation::Read)?;
        let belongs = infra::CompanyRepository::new(self.database.pool())
            .belongs_to_installation(company_id, &self.config.installation_id)
            .await?;
        if !belongs {
            return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
        }
        let reviews = infra::execution_review::list_active_reviews_by_company(
            self.database.pool(),
            &self.config.installation_id,
            company_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(reviews)
    }

    /// Conteúdo entregue de uma revisão aprovada (issue #158).
    pub async fn owner_delivered_review_content(
        &self,
        review_id: &str,
    ) -> Result<serde_json::Value> {
        self.require_owner(Operation::Read)?;
        let content = infra::execution_review::delivered_content(
            self.database.pool(),
            &self.config.installation_id,
            review_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(content)
    }

    /// Estado vigente de uma revisão para a tela de origem
    /// distinguir o desfecho quando a leitura de entrega falha
    /// (issue #160, item UX): sem esta distinção, uma falha
    /// transitória com a revisão aprovada seria afirmada como
    /// encerramento sem entrega. Só o estado é devolvido — nenhum
    /// conteúdo retido passa por aqui.
    pub async fn owner_execution_review_state(
        &self,
        review_id: &str,
    ) -> Result<crate::core::execution_review::ReviewState> {
        self.require_owner(Operation::Read)?;
        let state = infra::execution_review::review_state(
            self.database.pool(),
            &self.config.installation_id,
            review_id,
        )
        .await?
        .ok_or_else(|| TinaError::Unauthorized("revisão não encontrada nesta instalação".into()))?;
        self.require_owner(Operation::Read)?;
        Ok(state)
    }

    /// Quadro de supervisão do Comando Central (issue #158):
    /// presença por estado e fila aguardando aprovação em toda a
    /// instalação, derivados dos registros reais.
    pub async fn owner_supervision_central_metrics(
        &self,
    ) -> Result<crate::core::SupervisionCentralMetrics> {
        self.require_owner(Operation::Read)?;
        let metrics = infra::execution_review::supervision_central_metrics(
            self.database.pool(),
            &self.config.installation_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(metrics)
    }

    /// Porta de sessão para os commands IPC de escrita de reportes
    /// de incapacidade: a sessão é conferida (com negação auditada)
    /// antes da validação dos valores recebidos, no padrão de
    /// [`Self::ensure_owner_review_write`]. Os métodos `owner_*`
    /// reconferem a sessão ao executar.
    pub async fn ensure_owner_capacity_write(&self, subject_id: &str, action: &str) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "capacity_report",
                subject_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        Ok(())
    }

    /// Registra um reporte de incapacidade para um funcionário
    /// (issues #31 e #22), pelo caminho do proprietário.
    ///
    /// O supervisor gravado é resolvido pela cadeia hierárquica
    /// real no backend e a classe de tratamento deriva do motivo:
    /// falha técnica transitória vira nova tentativa com espera e
    /// nunca fundamenta contratação; incapacidade real escala ao
    /// supervisor. A tarefa é preservada — nenhuma transição
    /// operacional acontece neste registro.
    pub async fn owner_file_capacity_report(
        &self,
        employee_id: &str,
        report: &crate::core::ValidatedCapacityReport,
    ) -> Result<crate::core::CapacityReport> {
        self.require_owner(Operation::Write)?;
        self.owner_employee_company_id(employee_id).await?;
        let filed = infra::capacity_report::file_capacity_report(
            self.database.pool(),
            &self.config.installation_id,
            employee_id,
            report,
            Some(&self.config.owner_uuid),
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(filed)
    }

    /// Fila de reportes de incapacidade de uma empresa da
    /// instalação, do mais antigo ao mais novo.
    pub async fn owner_company_capacity_reports(
        &self,
        company_id: &str,
        only_open: bool,
    ) -> Result<Vec<crate::core::CapacityQueueEntry>> {
        self.require_owner(Operation::Read)?;
        let belongs = infra::CompanyRepository::new(self.database.pool())
            .belongs_to_installation(company_id, &self.config.installation_id)
            .await?;
        if !belongs {
            return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
        }
        let entries = infra::capacity_report::list_capacity_reports_by_company(
            self.database.pool(),
            &self.config.installation_id,
            company_id,
            only_open,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Resolve um reporte de incapacidade aberto (issues #31 e
    /// #22). A resolução é validada contra a classe do reporte:
    /// erro transitório não gera proposta de contratação.
    pub async fn owner_resolve_capacity_report(
        &self,
        report_id: &str,
        resolution_code: &str,
        resolution_note: Option<&str>,
    ) -> Result<crate::core::CapacityReport> {
        self.require_owner(Operation::Write)?;
        let resolved = infra::capacity_report::resolve_capacity_report(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            report_id,
            resolution_code,
            resolution_note,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(resolved)
    }

    /// Gera a requisição de contratação a partir de um reporte de
    /// incapacidade aberto e escalado (issue #31). A requisição
    /// nasce aguardando o proprietário: nenhum agente operacional,
    /// ferramenta ou custo existe antes da aprovação explícita.
    pub async fn owner_create_hiring_request(
        &self,
        report_id: &str,
    ) -> Result<crate::core::HiringRequest> {
        self.require_owner(Operation::Write)?;
        let created = infra::hiring::create_hiring_request_from_report(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            report_id,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(created)
    }

    /// Fila de requisições de contratação de uma empresa da
    /// instalação, para o cartão de decisão do proprietário.
    pub async fn owner_company_hiring_requests(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::core::HiringQueueEntry>> {
        self.require_owner(Operation::Read)?;
        let belongs = infra::CompanyRepository::new(self.database.pool())
            .belongs_to_installation(company_id, &self.config.installation_id)
            .await?;
        if !belongs {
            return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
        }
        let entries = infra::hiring::list_hiring_requests_by_company(
            self.database.pool(),
            &self.config.installation_id,
            company_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Decisão do proprietário sobre a requisição de contratação
    /// (issue #31): aprovar cria funcionário, perfil de modelo e
    /// currículo persistido em transação idempotente; solicitar
    /// ajustes ou não contratar encerram sem criar agente.
    pub async fn owner_decide_hiring_request(
        &self,
        request_id: &str,
        decision: crate::core::HiringDecision,
        decision_note: Option<&str>,
        edited_candidate_name: Option<&str>,
    ) -> Result<crate::core::HiringRequest> {
        self.require_owner(Operation::Write)?;
        let decided = infra::hiring::decide_hiring_request(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            request_id,
            decision,
            decision_note,
            edited_candidate_name,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(decided)
    }

    /// Porta de sessão para os commands IPC de escrita de
    /// delegações controladas, no padrão de
    /// [`Self::ensure_owner_capacity_write`].
    pub async fn ensure_owner_delegation_write(
        &self,
        subject_id: &str,
        action: &str,
    ) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "delegation",
                subject_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        Ok(())
    }

    /// Cria uma delegação controlada da Tina/supervisor para um
    /// funcionário especialista ativo da mesma empresa (issue #24).
    /// Autorização, profundidade, teto de autoridade e idempotência
    /// são resolvidos no backend.
    #[allow(clippy::too_many_arguments)]
    pub async fn owner_create_delegation(
        &self,
        company_id: &str,
        delegator_id: &str,
        assignee_id: &str,
        parent_delegation_id: Option<&str>,
        task_description: &str,
        origin: crate::core::DelegationOrigin,
        requires_approval: bool,
        idempotency_key: &str,
    ) -> Result<crate::core::ControlledDelegation> {
        self.require_owner(Operation::Write)?;
        let created = infra::delegation::create_controlled_delegation(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            &infra::delegation::CreateDelegation {
                company_id,
                delegator_id,
                assignee_id,
                parent_delegation_id,
                task_description,
                origin,
                requires_approval,
                idempotency_key,
            },
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(created)
    }

    /// Fila de delegações controladas de uma empresa da instalação,
    /// com a trilha legível de cada tarefa.
    pub async fn owner_company_delegations(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::core::DelegationQueueEntry>> {
        self.require_owner(Operation::Read)?;
        let belongs = infra::CompanyRepository::new(self.database.pool())
            .belongs_to_installation(company_id, &self.config.installation_id)
            .await?;
        if !belongs {
            return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
        }
        let entries = infra::delegation::list_delegations_by_company(
            self.database.pool(),
            &self.config.installation_id,
            company_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(entries)
    }

    /// Transiciona uma delegação controlada pela máquina de
    /// estados guardada (issue #24): enviar para aprovação,
    /// aprovar/iniciar, aguardar, retomar, concluir, falhar ou
    /// cancelar, com conclusão e cancelamento idempotentes.
    pub async fn owner_transition_delegation(
        &self,
        delegation_id: &str,
        action: crate::core::DelegationAction,
        note: Option<&str>,
        completion_key: Option<&str>,
    ) -> Result<crate::core::ControlledDelegation> {
        self.require_owner(Operation::Write)?;
        let updated = infra::delegation::transition_controlled_delegation(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            delegation_id,
            action,
            note,
            completion_key,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(updated)
    }

    /// Roteamento de demanda (issue #34): quem pode receber uma
    /// demanda com as habilidades requeridas nesta empresa (e
    /// departamento, quando filtrado), em ordem determinística com
    /// a carga de delegações controladas abertas como desempate.
    /// Somente leitura: não cria delegação nem muda estado; sem
    /// apto, o resultado traz o motivo explícito.
    pub async fn owner_route_demand(
        &self,
        company_id: &str,
        department_id: Option<&str>,
        required_skill_ids: &[String],
    ) -> Result<crate::core::RouteOutcome> {
        self.require_owner(Operation::Read)?;
        let belongs = infra::CompanyRepository::new(self.database.pool())
            .belongs_to_installation(company_id, &self.config.installation_id)
            .await?;
        if !belongs {
            return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
        }
        let outcome = infra::routing::route_demand(
            self.database.pool(),
            &self.config.installation_id,
            company_id,
            department_id,
            required_skill_ids,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(outcome)
    }

    /// Estado operacional atual de um funcionário (issue #61).
    pub async fn owner_employee_operational_state(
        &self,
        employee_id: &str,
    ) -> Result<crate::core::OperationalSnapshot> {
        self.require_owner(Operation::Read)?;
        let company_id = self.owner_employee_company_id(employee_id).await?;

        infra::OperationalStateService::new(self.database.pool())
            .current_state(employee_id, &company_id)
            .await
    }

    /// Histórico de transições operacionais de um funcionário (issue #61).
    pub async fn owner_employee_operational_history(
        &self,
        employee_id: &str,
    ) -> Result<Vec<crate::core::OperationalTransition>> {
        self.require_owner(Operation::Read)?;
        let company_id = self.owner_employee_company_id(employee_id).await?;

        infra::OperationalStateService::new(self.database.pool())
            .history(employee_id, &company_id)
            .await
    }

    /// Cadeia de responsabilidade atual de um funcionário (issue #61).
    pub async fn owner_employee_responsibility(
        &self,
        employee_id: &str,
    ) -> Result<crate::core::ResponsibilityResolution> {
        self.require_owner(Operation::Read)?;
        let company_id = self.owner_employee_company_id(employee_id).await?;

        infra::OperationalStateService::new(self.database.pool())
            .resolve_responsibility(employee_id, &company_id)
            .await
    }

    /// Estados operacionais atuais de todos os funcionários da empresa.
    pub async fn owner_company_operational_states(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::core::OperationalSnapshot>> {
        self.require_owner(Operation::Read)?;
        let belongs = infra::CompanyRepository::new(self.database.pool())
            .belongs_to_installation(company_id, &self.config.installation_id)
            .await?;
        if !belongs {
            return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
        }

        infra::OperationalStateService::new(self.database.pool())
            .list_by_company(company_id)
            .await
    }

    /// Lista eventos de auditoria assinados de um funcionário
    /// (issue #56), do mais recente ao mais antigo.
    ///
    /// Escopo sempre aplicado (instalação + funcionário resolvido
    /// nela); `outcome` aceita `executed`, `denied` ou `failed` e o
    /// período aceita datas `AAAA-MM-DD` ou instantes UTC.
    pub async fn owner_list_agent_audit_events(
        &self,
        employee_id: &str,
        outcome: Option<&str>,
        occurred_from: Option<&str>,
        occurred_to: Option<&str>,
        limit: i64,
    ) -> Result<Vec<infra::agent_audit_chain::AuditEventRecord>> {
        self.require_owner_agent_audit_read(employee_id, "audit_events_read")
            .await?;
        self.owner_employee_company_id(employee_id).await?;
        let events = infra::agent_audit_chain::list_events(
            self.database.pool(),
            &self.config.installation_id,
            &infra::agent_audit_chain::AuditEventFilter {
                employee_id: Some(employee_id.to_string()),
                outcome: outcome.map(str::to_string),
                task_id: None,
                occurred_from: occurred_from.map(str::to_string),
                occurred_to: occurred_to.map(str::to_string),
                limit,
            },
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(events)
    }

    /// Lista somente as recusas assinadas de um funcionário
    /// (`outcome = 'denied'`), separadamente das execuções (#56).
    pub async fn owner_list_agent_refusals(
        &self,
        employee_id: &str,
        occurred_from: Option<&str>,
        occurred_to: Option<&str>,
        limit: i64,
    ) -> Result<Vec<infra::agent_audit_chain::AuditEventRecord>> {
        self.require_owner_agent_audit_read(employee_id, "audit_refusals_read")
            .await?;
        self.owner_employee_company_id(employee_id).await?;
        let refusals = infra::agent_audit_chain::list_refusals(
            self.database.pool(),
            &self.config.installation_id,
            &infra::agent_audit_chain::AuditEventFilter {
                employee_id: Some(employee_id.to_string()),
                outcome: None,
                task_id: None,
                occurred_from: occurred_from.map(str::to_string),
                occurred_to: occurred_to.map(str::to_string),
                limit,
            },
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(refusals)
    }

    /// Verifica as cadeias de auditoria assinadas de um funcionário
    /// contra as âncoras do cofre Windows (#56).
    pub async fn owner_verify_agent_audit_history(
        &self,
        employee_id: &str,
    ) -> Result<infra::agent_audit_chain::AuditHistoryVerification> {
        self.require_owner_agent_audit_read(employee_id, "audit_verify_read")
            .await?;
        self.owner_employee_company_id(employee_id).await?;
        #[cfg(target_os = "windows")]
        {
            let verification = infra::agent_audit_chain::verify_employee_history(
                self.database.pool(),
                &self.config.installation_id,
                employee_id,
                &infra::agent_audit_chain::WindowsAnchorStore,
            )
            .await?;
            self.require_owner(Operation::Read)?;
            Ok(verification)
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err(TinaError::Auth(
                "verificação com âncora requer o cofre Windows".into(),
            ))
        }
    }

    /// Verificação de cadeia com âncoras injetadas (testes em bancos
    /// descartáveis); produção usa
    /// [`Self::owner_verify_agent_audit_history`].
    #[cfg(test)]
    pub(crate) async fn verify_agent_audit_history_with(
        &self,
        employee_id: &str,
        anchors: &dyn infra::agent_audit_chain::AnchorStore,
    ) -> Result<infra::agent_audit_chain::AuditHistoryVerification> {
        self.require_owner(Operation::Read)?;
        self.owner_employee_company_id(employee_id).await?;
        infra::agent_audit_chain::verify_employee_history(
            self.database.pool(),
            &self.config.installation_id,
            employee_id,
            anchors,
        )
        .await
    }

    /// Exige sessão desbloqueada para leitura da auditoria de
    /// agentes, registrando a tentativa negada na trilha
    /// organizacional — paridade com `owner_audit_events`, que já
    /// registra leituras negadas da trilha organizacional.
    async fn require_owner_agent_audit_read(&self, employee_id: &str, action: &str) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "agent_audit",
                employee_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        self.require_owner(Operation::Read)
    }

    /// Exige sessão desbloqueada para escrita de credencial de
    /// agente, registrando a tentativa negada na trilha.
    async fn require_owner_credential_write(&self, employee_id: &str, action: &str) -> Result<()> {
        if !self.owner_access.is_unlocked()? {
            let _ = infra::audit::record_denied_owner_audit_write(
                self.database.pool(),
                &self.config.installation_id,
                "agent_credential",
                employee_id,
                action,
            )
            .await;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }
        Ok(())
    }

    /// Provisiona a credencial de assinatura de um funcionário
    /// (#55): gera o par Ed25519, guarda a chave privada no cofre
    /// Windows e registra a pública. Sem credencial ativa, o
    /// funcionário não executa trabalho auditado.
    pub async fn owner_provision_employee_credential(&self, employee_id: &str) -> Result<String> {
        self.require_owner_credential_write(employee_id, "credential_provision")
            .await?;
        self.owner_employee_company_id(employee_id).await?;
        #[cfg(target_os = "windows")]
        {
            infra::agent_credentials::provision_credential(
                self.database.pool(),
                &self.config.installation_id,
                &self.config.owner_uuid,
                employee_id,
            )
            .await
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err(TinaError::Auth(
                "provisionamento de credencial requer o cofre Windows".into(),
            ))
        }
    }

    /// Revoga permanentemente a credencial ativa de um funcionário
    /// (#55). O funcionário perde a capacidade de assinar e de
    /// executar trabalho auditado de imediato; o histórico já
    /// assinado continua verificável.
    pub async fn owner_revoke_employee_credential(&self, employee_id: &str) -> Result<()> {
        self.require_owner_credential_write(employee_id, "credential_revoke")
            .await?;
        self.owner_employee_company_id(employee_id).await?;
        let credential = infra::agent_credentials::active_credential_for_employee(
            self.database.pool(),
            employee_id,
        )
        .await?
        .ok_or_else(|| TinaError::Validation("funcionário sem credencial ativa".into()))?;
        infra::agent_credentials::revoke_credential(
            self.database.pool(),
            &self.config.installation_id,
            &self.config.owner_uuid,
            &credential.id,
        )
        .await
    }

    /// Estado da credencial de assinatura de um funcionário (#55),
    /// sem expor material de chave.
    pub async fn owner_employee_credential_status(
        &self,
        employee_id: &str,
    ) -> Result<Option<infra::agent_credentials::EmployeeCredentialStatus>> {
        self.require_owner_agent_audit_read(employee_id, "credential_status_read")
            .await?;
        self.owner_employee_company_id(employee_id).await?;
        let status = infra::agent_credentials::credential_status_for_employee(
            self.database.pool(),
            &self.config.installation_id,
            employee_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(status)
    }

    /// Lista eventos de auditoria organizacionais para a instalação.
    /// Filtra por empresa, se especificado. Requer sessão de proprietário ativa.
    pub async fn owner_audit_events(
        &self,
        company_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<infra::audit::AuditEvent>> {
        // Verificar sessão antes de qualquer operação
        let pool = self.database.pool();
        let installation_id = self.config.installation_id.clone();

        if !self.owner_access.is_unlocked()? {
            // Registrar tentativa de acesso negada apenas quando falha
            infra::audit::record_denied_owner_audit_read(pool, &installation_id).await?;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }

        infra::audit::validate_audit_query_limit(limit)?;
        if let Some(cid) = company_id {
            let belongs = infra::CompanyRepository::new(pool)
                .belongs_to_installation(cid, &installation_id)
                .await?;
            if !belongs {
                // Escopo negado registra o mesmo `denied` da sessão
                // bloqueada, sem registrar a empresa de outra
                // instalação nem atribuir autor.
                let _ = infra::audit::record_denied_owner_audit_read(pool, &installation_id).await;
                return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
            }
        }
        infra::audit::list_events(pool, &installation_id, company_id, limit).await
    }

    /// Lista eventos de auditoria antes de um cursor, para paginação.
    pub async fn owner_audit_events_before(
        &self,
        company_id: Option<&str>,
        before_id: &str,
        limit: i64,
    ) -> Result<Vec<infra::audit::AuditEvent>> {
        // Verificar sessão antes de qualquer operação
        let pool = self.database.pool();
        let installation_id = self.config.installation_id.clone();

        if !self.owner_access.is_unlocked()? {
            // Registrar tentativa de acesso negada apenas quando falha
            infra::audit::record_denied_owner_audit_read(pool, &installation_id).await?;
            return Err(TinaError::Unauthorized(
                "sessão do proprietário bloqueada".into(),
            ));
        }

        infra::audit::validate_audit_query_limit(limit)?;
        if let Some(cid) = company_id {
            let belongs = infra::CompanyRepository::new(pool)
                .belongs_to_installation(cid, &installation_id)
                .await?;
            if !belongs {
                // Escopo negado registra o mesmo `denied` da sessão
                // bloqueada, sem registrar a empresa de outra
                // instalação nem atribuir autor.
                let _ = infra::audit::record_denied_owner_audit_read(pool, &installation_id).await;
                return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
            }
        }
        infra::audit::list_events_before(pool, &installation_id, company_id, before_id, limit).await
    }
}
