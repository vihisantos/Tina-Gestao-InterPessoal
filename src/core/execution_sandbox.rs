//! Porta de execução com negação por padrão.
//!
//! Esta política é ativa no crate (`src/core/mod.rs`) e usa exclusivamente o
//! contexto autenticado do backend e o avaliador em `core::authorization`.
//! Nenhuma identidade, empresa ou instalação é aceita como parâmetro de IPC:
//! a decisão depende de `ActorContext` verificado pelo backend.

use super::authorization::{ActorContext, AuthorizationPolicy, Operation, ResourceScope};
use crate::error::{Result, TinaError};
use std::collections::BTreeSet;
use std::time::Duration;

/// Política de execução: lista de ações permitidas e limites configuráveis.
#[derive(Debug, Clone)]
pub struct SandboxPolicy {
    allowed_actions: BTreeSet<String>,
    network_access: bool,
    file_system_access: bool,
    timeout: Duration,
}

impl Default for SandboxPolicy {
    /// Nega tudo: nenhuma ação é permitida até ser explicitamente listada.
    fn default() -> Self {
        Self::deny_all()
    }
}

impl SandboxPolicy {
    /// Cria uma política que nega qualquer ação.
    pub fn deny_all() -> Self {
        Self {
            allowed_actions: BTreeSet::new(),
            network_access: false,
            file_system_access: false,
            timeout: Duration::from_secs(30),
        }
    }

    /// Adiciona ações exatas à lista de permissões (sem correspondência por prefixo).
    pub fn with_allowed_actions<I, S>(mut self, actions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_actions
            .extend(actions.into_iter().map(Into::into));
        self
    }

    /// Permite ou nega ações de rede explícitas (`network.*`).
    pub fn with_network_access(mut self, enabled: bool) -> Self {
        self.network_access = enabled;
        self
    }

    /// Permite ou nega ações de sistema de arquivos explícitas (`fs.*`).
    pub fn with_file_system_access(mut self, enabled: bool) -> Self {
        self.file_system_access = enabled;
        self
    }

    /// Define o tempo limite; zero é uma configuração inválida e nega a execução.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Avalia uma ação antes de qualquer efeito. Falha fecha a execução.
    pub fn check(
        &self,
        context: &ActorContext,
        operation: Operation,
        action: &str,
        resource: ResourceScope<'_>,
    ) -> Result<()> {
        if self.timeout.is_zero() {
            return Err(TinaError::Validation(
                "tempo limite de execução inválido".into(),
            ));
        }
        if action.trim().is_empty() || !self.allowed_actions.contains(action) {
            return Err(TinaError::PermissionDenied(
                "ação não permitida pelo sandbox".into(),
            ));
        }
        if action.starts_with("network.") && !self.network_access {
            return Err(TinaError::PermissionDenied(
                "acesso de rede não permitido pelo sandbox".into(),
            ));
        }
        if action.starts_with("fs.") && !self.file_system_access {
            return Err(TinaError::PermissionDenied(
                "acesso a arquivos não permitido pelo sandbox".into(),
            ));
        }
        AuthorizationPolicy::authorize(context, operation, resource)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::authorization::Actor;

    fn owner() -> ActorContext {
        ActorContext::verified("installation-a".into(), Actor::Owner)
    }

    fn employee() -> ActorContext {
        ActorContext::verified(
            "installation-a".into(),
            Actor::Employee {
                employee_id: "employee-a".into(),
                company_id: "company-a".into(),
            },
        )
    }

    fn scope<'a>(installation: &'a str, company: &'a str) -> ResourceScope<'a> {
        ResourceScope {
            installation_id: installation,
            company_id: Some(company),
        }
    }

    #[test]
    fn nega_por_padrao_mesmo_para_o_proprietario() {
        let policy = SandboxPolicy::deny_all();
        assert!(policy
            .check(
                &owner(),
                Operation::Read,
                "list_positions",
                scope("installation-a", "company-a")
            )
            .is_err());
    }

    #[test]
    fn acao_listada_e_autorizada_no_escopo_autenticado() {
        let policy = SandboxPolicy::default().with_allowed_actions(["list_positions"]);
        assert!(policy
            .check(
                &owner(),
                Operation::Read,
                "list_positions",
                scope("installation-a", "company-a")
            )
            .is_ok());
    }

    #[test]
    fn nao_aceita_correspondencia_por_prefixo_ou_espaco() {
        let policy = SandboxPolicy::default().with_allowed_actions(["list_positions"]);
        for action in [
            "list_positions_extra",
            " list_positions",
            "LIST_POSITIONS",
            "",
        ] {
            assert!(policy
                .check(
                    &owner(),
                    Operation::Read,
                    action,
                    scope("installation-a", "company-a")
                )
                .is_err());
        }
    }

    #[test]
    fn funciona_apenas_dentro_da_instalacao_e_empresa_autenticadas() {
        let policy = SandboxPolicy::default().with_allowed_actions(["list_positions"]);
        assert!(policy
            .check(
                &owner(),
                Operation::Read,
                "list_positions",
                scope("installation-b", "company-a")
            )
            .is_err());
        assert!(policy
            .check(
                &employee(),
                Operation::Write,
                "list_positions",
                scope("installation-a", "company-a")
            )
            .is_err());
        assert!(policy
            .check(
                &employee(),
                Operation::Read,
                "list_positions",
                scope("installation-a", "company-b")
            )
            .is_err());
    }

    #[test]
    fn nega_rede_e_arquivos_sem_configuracao_explicita() {
        let policy = SandboxPolicy::default().with_allowed_actions([
            "network.fetch",
            "fs.read",
            "list_positions",
        ]);
        assert!(policy
            .check(
                &owner(),
                Operation::Read,
                "network.fetch",
                scope("installation-a", "company-a")
            )
            .is_err());
        assert!(policy
            .check(
                &owner(),
                Operation::Read,
                "fs.read",
                scope("installation-a", "company-a")
            )
            .is_err());

        let enabled = SandboxPolicy::default()
            .with_allowed_actions(["network.fetch", "fs.read"])
            .with_network_access(true)
            .with_file_system_access(true);
        assert!(enabled
            .check(
                &owner(),
                Operation::Read,
                "network.fetch",
                scope("installation-a", "company-a")
            )
            .is_ok());
        assert!(enabled
            .check(
                &owner(),
                Operation::Read,
                "fs.read",
                scope("installation-a", "company-a")
            )
            .is_ok());
    }

    #[test]
    fn tempo_limite_zero_nunca_autoriza() {
        let policy = SandboxPolicy::default()
            .with_allowed_actions(["list_positions"])
            .with_timeout(Duration::ZERO);
        assert!(policy
            .check(
                &owner(),
                Operation::Read,
                "list_positions",
                scope("installation-a", "company-a")
            )
            .is_err());
    }
}
