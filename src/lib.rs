//! Tina Platform Ã¢â‚¬â€ inteligÃƒÂªncia pessoal e operacional.
//!
//! Este crate ÃƒÂ© o **nÃƒÂºcleo** da aplicaÃƒÂ§ÃƒÂ£o desktop. Ele nÃƒÂ£o contÃƒÂ©m entry point:
//! o executÃƒÂ¡vel ÃƒÂ© `src-tauri/src/main.rs`, que o utiliza como biblioteca.
//!
//! Nesta fase do projeto os mÃƒÂ³dulos necessÃƒÂ¡rios ao bootstrap desktop
//! sÃƒÂ£o declarados: configuraÃƒÂ§ÃƒÂ£o, erros, banco SQLite e instalaÃƒÂ§ÃƒÂ£o.

#![deny(missing_docs)]

use std::sync::Arc;

use crate::config::AppConfig;
use crate::core::authorization::{
    Actor, ActorContext, AuthorizationPolicy, Operation, ResourceScope,
};
use crate::core::owner_auth::{OwnerAccess, OwnerAccountStatus};
use crate::error::Result;

pub mod config;
pub mod core;
pub mod error;

pub mod infra;

#[cfg(test)]
mod tests;

pub use error::{Result as TinaResult, TinaError};
pub use infra::Database;

/// VersÃƒÂ£o da plataforma, obtida do manifesto Cargo.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Estado inicial da Tina, compartilhado com os comandos Tauri via `State`.
#[derive(Debug)]
pub struct TinaApp {
    config: Arc<AppConfig>,
    database: Database,
    owner_access: Arc<OwnerAccess>,
    chat_generation: Arc<tokio::sync::Mutex<()>>,
    #[cfg(test)]
    test_nvidia_key: std::sync::Mutex<Option<String>>,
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

impl TinaApp {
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

        Ok(Self {
            config,
            database,
            owner_access: Arc::new(OwnerAccess::default()),
            chat_generation: Arc::new(tokio::sync::Mutex::new(())),
            #[cfg(test)]
            test_nvidia_key: std::sync::Mutex::new(None),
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

        Ok(Self {
            config,
            database,
            owner_access: Arc::new(OwnerAccess::default()),
            chat_generation: Arc::new(tokio::sync::Mutex::new(())),
            #[cfg(test)]
            test_nvidia_key: std::sync::Mutex::new(None),
        })
    }

    /// Consulta se existe cadastro inicial e se a sessão está desbloqueada.
    pub async fn owner_status(&self) -> Result<OwnerAccountStatus> {
        self.owner_access
            .status(self.database.pool(), &self.config.installation_id)
            .await
    }

    /// Cadastra conta inicial e gera a chave no cofre do Windows.
    pub async fn create_owner_account(&self, name: &str, password: &str) -> Result<()> {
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

    /// Autentica o proprietÃƒÂ¡rio por senha e verifica a chave protegida no vault.
    pub async fn sign_in_owner(&self, password: &str) -> Result<()> {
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

    /// Encerra a sessÃƒÂ£o autenticada.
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
                "sessÃƒÂ£o do proprietÃƒÂ¡rio bloqueada".into(),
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

    /// ConfiguraÃƒÂ§ÃƒÂ£o carregada da instalaÃƒÂ§ÃƒÂ£o.
    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    /// Abre acesso ao banco da instalaÃƒÂ§ÃƒÂ£o somente apÃƒÂ³s autorizaÃƒÂ§ÃƒÂ£o do
    /// proprietÃƒÂ¡rio no backend. Os comandos Tauri usam apenas esta API.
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
        // pelo gatilho da migration 023 na transação da aprovação.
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
        infra::AgentModelProfileRepository::new(pool)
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
            .await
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
            .map_err(|_| TinaError::Other("jÃƒÂ¡ existe uma geraÃƒÂ§ÃƒÂ£o ativa".into()))?;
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
            .map_err(|_| TinaError::Other("jÃƒÂ¡ existe uma geraÃƒÂ§ÃƒÂ£o ativa".into()))?;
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
                result = infra::chat::stream_nvidia_from_base(
                    base_url,
                    &key,
                    &settings.default_model,
                    context,
                    settings.max_tokens,
                    response_timeout,
                    cancelled.clone(),
                    |delta| {
                        check_session()?;
                        on_delta(delta)
                    },
                ) => result?,
                result = async {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        if let Err(error) = check_session() {
                            break Err::<String, _>(error);
                        }
                    }
                } => result?,
            };
            check_session()?;
            self.require_owner(Operation::Write)?;
            if *cancelled.borrow() {
                return Err(TinaError::Other("geraÃƒÂ§ÃƒÂ£o cancelada".into()));
            }
            infra::chat::append_message(
                self.database.pool(),
                &self.config.installation_id,
                session_id,
                "assistant",
                &answer,
            )
            .await
        }
    }

    /// Define chave NVIDIA em mem?ria para testes isolados.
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

    /// Cria empresa com auditoria de autoria transacional
    pub async fn owner_create_company(&self, name: &str) -> Result<crate::core::Company> {
        self.require_owner(Operation::Write)?;
        let pool = self.database.pool();
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::CompanyRepository::new(pool)
            .create_as_owner(installation_id, owner_id, name)
            .await
    }

    /// Atualiza nome da empresa com verificação de autoria transacional
    pub async fn owner_update_company_name(&self, company_id: &str, new_name: &str) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::CompanyRepository::new(self.database.pool())
            .update_name_as_owner(company_id, installation_id, owner_id, new_name)
            .await
    }

    /// Arquiva empresa com verificação de autoria transacional
    pub async fn owner_archive_company(&self, company_id: &str) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::CompanyRepository::new(self.database.pool())
            .archive_as_owner(company_id, installation_id, owner_id)
            .await
    }

    /// Cria departamento com auditoria de autoria transacional
    pub async fn owner_create_department(
        &self,
        company_id: &str,
        code: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<crate::core::Department> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::DepartmentRepository::new(self.database.pool())
            .create_as_owner(
                installation_id,
                owner_id,
                company_id,
                code,
                name,
                description,
            )
            .await
    }

    /// Atualiza nome do departamento com auditoria de autoria transacional
    pub async fn owner_update_department_name(
        &self,
        department_id: &str,
        new_name: &str,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::DepartmentRepository::new(self.database.pool())
            .update_name_as_owner(department_id, installation_id, owner_id, new_name)
            .await
    }

    /// Arquiva departamento com auditoria de autoria transacional
    pub async fn owner_archive_department(&self, department_id: &str) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::DepartmentRepository::new(self.database.pool())
            .archive_as_owner(department_id, installation_id, owner_id)
            .await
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
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::PositionRepository::new(self.database.pool())
            .create_as_owner(
                installation_id,
                owner_id,
                department_id,
                name,
                level,
                authority_level,
                description,
            )
            .await
    }

    /// Atualiza nome do cargo com auditoria de autoria transacional
    pub async fn owner_update_position_name(
        &self,
        position_id: &str,
        new_name: &str,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::PositionRepository::new(self.database.pool())
            .update_name_as_owner(position_id, installation_id, owner_id, new_name)
            .await
    }

    /// Arquiva cargo com auditoria de autoria transacional
    pub async fn owner_archive_position(&self, position_id: &str) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::PositionRepository::new(self.database.pool())
            .archive_as_owner(position_id, installation_id, owner_id)
            .await
    }

    /// Atualiza descrição do cargo com auditoria de autoria transacional
    pub async fn owner_update_position_description(
        &self,
        position_id: &str,
        description: Option<&str>,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::PositionRepository::new(self.database.pool())
            .update_description_as_owner(position_id, installation_id, owner_id, description)
            .await
    }

    /// Atualiza nome e descrição do cargo em uma única transação atômica
    pub async fn owner_update_position_details(
        &self,
        position_id: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::PositionRepository::new(self.database.pool())
            .update_details_as_owner(position_id, installation_id, owner_id, name, description)
            .await
    }

    /// Atualiza descrição do departamento com auditoria de autoria transacional
    pub async fn owner_update_department_description(
        &self,
        department_id: &str,
        description: Option<&str>,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::DepartmentRepository::new(self.database.pool())
            .update_description_as_owner(department_id, installation_id, owner_id, description)
            .await
    }

    /// Atualiza nome e descrição do departamento em uma única transação atômica
    pub async fn owner_update_department_details(
        &self,
        department_id: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::DepartmentRepository::new(self.database.pool())
            .update_details_as_owner(department_id, installation_id, owner_id, name, description)
            .await
    }

    /// Atualiza supervisor do funcionário com autorização transacional
    pub async fn owner_update_employee_supervisor(
        &self,
        employee_id: &str,
        supervisor_id: Option<&str>,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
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
            WHERE e.id = ? AND c.status = 'active'
            "#,
        )
        .bind(employee_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id =
            company_id.ok_or_else(|| TinaError::Other("Funcionário não encontrado".to_string()))?;

        infra::EmployeeRepository::new(self.database.pool())
            .update_supervisor_as_owner(
                employee_id,
                installation_id,
                owner_id,
                &company_id,
                supervisor_id,
            )
            .await
    }

    /// Cria funcionário com auditoria de autoria transacional
    pub async fn owner_create_employee(
        &self,
        position_id: &str,
        name: &str,
        responsibilities: Option<&str>,
        supervisor_id: Option<&str>,
    ) -> Result<crate::core::Employee> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        infra::EmployeeRepository::new(self.database.pool())
            .create_as_owner(
                installation_id,
                owner_id,
                position_id,
                name,
                responsibilities,
                supervisor_id,
            )
            .await
    }

    /// Atualiza informações do funcionário com auditoria transacional
    pub async fn owner_update_employee_info(
        &self,
        employee_id: &str,
        name: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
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
            WHERE e.id = ? AND c.status = 'active'
            "#,
        )
        .bind(employee_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id =
            company_id.ok_or_else(|| TinaError::Other("Funcionário não encontrado".to_string()))?;

        infra::EmployeeRepository::new(self.database.pool())
            .update_info_as_owner(
                employee_id,
                installation_id,
                owner_id,
                &company_id,
                name,
                responsibilities,
            )
            .await
    }

    /// Atualiza responsabilidades do funcionário com auditoria transacional
    pub async fn owner_update_employee_responsibilities(
        &self,
        employee_id: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        self.require_owner(Operation::Write)?;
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
            WHERE e.id = ? AND c.status = 'active'
            "#,
        )
        .bind(employee_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id =
            company_id.ok_or_else(|| TinaError::Other("Funcionário não encontrado".to_string()))?;

        infra::EmployeeRepository::new(self.database.pool())
            .update_responsibilities_as_owner(
                employee_id,
                installation_id,
                owner_id,
                &company_id,
                responsibilities,
            )
            .await
    }

    /// Desativa funcionário com auditoria transacional
    pub async fn owner_deactivate_employee(&self, employee_id: &str) -> Result<()> {
        self.require_owner(Operation::Write)?;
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
            WHERE e.id = ? AND c.status = 'active'
            "#,
        )
        .bind(employee_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id =
            company_id.ok_or_else(|| TinaError::Other("Funcionário não encontrado".to_string()))?;

        infra::EmployeeRepository::new(self.database.pool())
            .deactivate_as_owner(employee_id, installation_id, owner_id, &company_id)
            .await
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
            WHERE e.id = ? AND c.status = 'active'
            "#,
        )
        .bind(employee_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id =
            company_id.ok_or_else(|| TinaError::Other("Funcionário não encontrado".to_string()))?;

        infra::EmployeeRepository::new(self.database.pool())
            .change_position_with_owner_as_owner(
                employee_id,
                &installation_id,
                owner_id,
                &company_id,
                new_position_id,
                reason,
            )
            .await
    }

    /// Reativa funcionário com auditoria transacional
    pub async fn owner_reactivate_employee(&self, employee_id: &str) -> Result<()> {
        self.require_owner(Operation::Write)?;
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
            WHERE e.id = ?
            "#,
        )
        .bind(employee_id)
        .fetch_optional(self.database.pool())
        .await?;

        let company_id =
            company_id.ok_or_else(|| TinaError::Other("Funcionário não encontrado".to_string()))?;

        infra::EmployeeRepository::new(self.database.pool())
            .reactivate_as_owner(employee_id, installation_id, owner_id, &company_id)
            .await
    }

    /// Resolve a empresa de um funcionário pela cadeia organizacional.
    async fn employee_company_id(&self, employee_id: &str) -> Result<String> {
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ?
            "#,
        )
        .bind(employee_id)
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
    /// proveniência é obrigatória e validada no repositório.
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

    /// Transiciona o estado operacional de um funcionário (issue #61).
    ///
    /// A transição é validada pela matriz de estados e registrada no
    /// histórico append-only com origem do proprietário, motivo e
    /// responsável resolvido pela cadeia de supervisão.
    pub async fn owner_transition_employee_state(
        &self,
        employee_id: &str,
        new_state: crate::core::OperationalState,
        reason: &str,
        delegation_id: Option<&str>,
    ) -> Result<crate::core::OperationalTransition> {
        self.require_owner(Operation::Write)?;
        let installation_id = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;
        let company_id = self.owner_employee_company_id(employee_id).await?;

        infra::OperationalStateService::new(self.database.pool())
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

        if limit == 0 {
            return Err(TinaError::Validation("limite deve ser positivo".into()));
        }
        if let Some(cid) = company_id {
            let belongs = infra::CompanyRepository::new(pool)
                .belongs_to_installation(cid, &installation_id)
                .await?;
            if !belongs {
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

        if limit == 0 {
            return Err(TinaError::Validation("limite deve ser positivo".into()));
        }
        if let Some(cid) = company_id {
            let belongs = infra::CompanyRepository::new(pool)
                .belongs_to_installation(cid, &installation_id)
                .await?;
            if !belongs {
                return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
            }
        }
        infra::audit::list_events_before(pool, &installation_id, company_id, before_id, limit).await
    }
}
