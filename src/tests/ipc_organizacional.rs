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
        "pragma",
        "c:/",
        "/etc/",
        "/opt/",
        "/usr/",
        "readonly database",
        "replace into",
        "on conflict",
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

    // M1 (#169): PRAGMA e caminho Windows sem `.db` também são
    // detalhe interno, em qualquer unidade e caixa.
    for contaminada in [
        "PRAGMA foreign_keys = ON falhou",
        "falha ao gravar em C:/Users/vitor/dados/arquivo",
        "falha ao gravar em d:\\dados\\arquivo",
        "DROP TABLE employees executado",
        // A1 (auditoria da PR #185): caminho Windows real segue
        // barrado no início da string e após espaço, parêntese e aspas.
        "C:/dados/arquivo inacessível",
        "falha (D:\\dados\\arquivo)",
        "falha em \"e:/dados/arquivo\"",
        // A3: marcadores SQL e de caminho somados na mesma rodada.
        "DROP INDEX idx_employees executado",
        "CREATE TRIGGER trg_audit executado",
        "CREATE VIEW vw_resumo executado",
        "falha ao gravar em /var/lib/tina/arquivo",
        "falha ao gravar em ~/dados/arquivo",
        // R2 (reauditoria da PR #185): caminho absoluto colado em
        // alfanumérico não atravessa a segunda camada.
        "falha em 1C:/dados/arquivo",
        "falha em xC:/dados/arquivo",
        "falha em arquivoC:\\dados\\arquivo",
        // A3 restante: drive-relativo e barra invertida simples.
        "falha em C:arquivo",
        "falha em c:dados/arquivo",
        "falha em C:.\\arquivo",
        "falha em dados\\arquivo",
        "falha em \\dados\\arquivo",
        "falha em pasta\\sub\\arquivo.txt",
        // `file://` é caminho, não link web: não mascara.
        "falha em file:///C:/dados/arquivo",
        // Caminho fora do link, na mesma mensagem, segue barrado.
        "veja https://exemplo.com/pagina e C:/dados/arquivo",
        // Caminho colado depois de separador do link não fica
        // escondido pelo mascaramento da URL.
        "veja https://exemplo.com/ajuda;C:/segredo",
        "veja https://exemplo.com/ajuda,C:/segredo",
        "veja https://exemplo.com/ajuda?C:/segredo",
        "veja https://exemplo.com/ajuda?x=1&C:/segredo",
        "veja https://exemplo.com/ajuda#C:/segredo",
        "veja https://exemplo.com/ajuda?x=C:/segredo",
        "veja https://exemplo.com/ajuda|C:/segredo",
        // Segmento de um caractere após barra invertida, e escape
        // literal, genericizam (custo aceito da segunda camada).
        "falha em dados\\x",
        "texto a\\b literal",
    ] {
        let msg = TinaError::Validation(contaminada.into()).ipc_message("funcionários");
        assert_eq!(
            msg, "Não foi possível concluir a operação de funcionários. Tente novamente.",
            "{contaminada}"
        );
        assert_sem_detalhe_interno(&msg);
    }

    // Horário não é caminho: dois-pontos sem barra atravessa.
    let horario = TinaError::Validation("reunião às 10:30 inválida".into()).ipc_message("chat");
    assert_eq!(horario, "validação falhou: reunião às 10:30 inválida");

    // A1 (auditoria da PR #185): URL legítima não é caminho Windows.
    // A janela `s:/` de `https://` tem letra alfanumérica antes da
    // suposta unidade; a mensagem de domínio com link atravessa.
    for legitima in [
        "link inválido: https://exemplo.com/pagina",
        "link inválido: http://exemplo.com",
        "veja (https://exemplo.com) para detalhes",
        // R1 (reauditoria da PR #185): segmento em forma de unidade
        // dentro da URL não é caminho local.
        "link inválido: https://exemplo.com/C:/dados",
        "veja (https://exemplo.com/a:/b) para detalhes",
        // Query e fragmento legítimos atravessam: o mascaramento
        // para no separador, mas nada ali forma caminho.
        "veja https://exemplo.com/busca?q=tina&pagina=2 para detalhes",
        "veja https://exemplo.com/ajuda#secao-2 para detalhes",
        // Dois-pontos de texto comum não é drive-relativo.
        "opção a: confirmar antes de salvar",
        "chave:valor fora do formato esperado",
        "proporção 1:2 inválida para o cargo",
    ] {
        let msg = TinaError::Validation(legitima.into()).ipc_message("chat");
        assert_eq!(msg, format!("validação falhou: {legitima}"));
    }
}

#[test]
fn ipc_message_m3_preserva_orientacao_de_inferencia_e_barra_interno() {
    // Orientação acionável conhecida atravessa em pt-BR (M3 da
    // #169): configurar a chave, cofre, conexão e catálogo.
    for (erro, esperado) in [
        (
            "configure a chave NVIDIA",
            "Configure a chave NVIDIA para continuar.",
        ),
        (
            "cofre NVIDIA requer Windows",
            "O cofre da chave NVIDIA requer Windows.",
        ),
        (
            "falha de conexão NVIDIA",
            "Não foi possível conectar à NVIDIA. Verifique sua conexão e tente novamente.",
        ),
        (
            "catálogo NVIDIA vazio",
            "O catálogo de modelos da NVIDIA está vazio no momento. Tente novamente mais tarde.",
        ),
        // Recusa do provedor só pelo código vira orientação, sem
        // corpo cru: chave recusada, limite e indisponibilidade.
        (
            "NVIDIA HTTP 401",
            "A NVIDIA recusou a chave configurada. Verifique ou configure novamente a chave NVIDIA.",
        ),
        (
            "NVIDIA HTTP 429",
            "A NVIDIA atingiu o limite de uso no momento. Aguarde e tente novamente.",
        ),
        (
            "NVIDIA HTTP 503",
            "A NVIDIA está indisponível no momento. Tente novamente mais tarde.",
        ),
        // Detalhe estático da resposta inválida atravessa curto.
        (
            "resposta de extração inválida (JSON malformado); nenhuma candidata foi gravada",
            "resposta de extração inválida (JSON malformado); nenhuma candidata foi gravada.",
        ),
    ] {
        let msg = TinaError::Inference(erro.into()).ipc_message("modelos NVIDIA");
        assert_eq!(msg, esperado, "{erro}");
        assert_sem_detalhe_interno(&msg);
    }

    // O stream do chat sinaliza a recusa como `Other` só com o
    // código; a orientação é a mesma, sem corpo cru.
    let recusada = TinaError::Other("NVIDIA HTTP 403".into()).ipc_message("chat");
    assert!(recusada.contains("recusou a chave"), "{recusada}");

    // Endpoint fora do autorizado orienta sem expor a URL.
    let endpoint =
        TinaError::Config("endpoint NVIDIA não autorizado".into()).ipc_message("modelos NVIDIA");
    assert_eq!(
        endpoint,
        "O endpoint NVIDIA configurado não é autorizado. Verifique a configuração."
    );

    // Plano ativo do chat_generate orienta a decisão pendente.
    let plano = TinaError::ToolError(
        "já existe um plano ativo; aprove, recuse, cancele ou substitua o plano atual antes de continuar"
            .into(),
    )
    .ipc_message("chat");
    assert!(plano.contains("plano ativo"), "{plano}");

    // Interno nunca atravessa: corpo cru do provedor, chave, URL
    // com credencial, SQL, caminho e checksum viram a genérica da
    // área, em qualquer variante do caminho de inferência.
    for contaminada in [
        "{\"error\":{\"message\":\"invalid api key nvapi-segredo\"}}",
        "falha com a chave nvapi-segredo123",
        "Authorization: Bearer segredo",
        "POST https://usuario:senha@integrate.api.nvidia.com/v1 falhou",
        "SELECT * FROM employees WHERE id = ?",
        "falha em C:/Users/vitor/tina.db",
        "checksum da migration 020 divergente",
        "resposta de extração inválida (nvapi-segredo); nenhuma candidata foi gravada",
        "mensagem futura ainda não classificada do provedor",
    ] {
        for msg in [
            TinaError::Inference(contaminada.into()).ipc_message("modelos NVIDIA"),
            TinaError::ToolError(contaminada.into()).ipc_message("chat"),
        ] {
            assert!(
                msg.starts_with("Não foi possível concluir a operação de "),
                "{contaminada} -> {msg}"
            );
            assert_sem_detalhe_interno(&msg);
            assert!(!msg.contains("nvapi-"), "{msg}");
            assert!(!msg.contains("senha@"), "{msg}");
        }
    }

    // Segunda camada de domínio também barra credencial e URL com
    // credencial, sem barrar link web comum.
    for contaminada in [
        "chave nvapi-segredo123 inválida",
        "veja https://usuario:senha@exemplo.com/ajuda",
        "retorno com api_key=segredo",
    ] {
        let msg = TinaError::Other(contaminada.into()).ipc_message("chat");
        assert_eq!(
            msg, "Não foi possível concluir a operação de chat. Tente novamente.",
            "{contaminada}"
        );
    }
    let link =
        TinaError::Other("veja https://exemplo.com/ajuda para detalhes".into()).ipc_message("chat");
    assert_eq!(link, "veja https://exemplo.com/ajuda para detalhes");
}

#[test]
fn ipc_message_m3_restante_planos_e_ferramentas() {
    // Orientações de plano dos comandos de decisão, retomada,
    // cancelamento e substituição atravessam legíveis (M3
    // restante da #169), com o estado traduzido e sem código
    // interno nem identificador do plano.
    for (erro, esperado) in [
        (
            "plano não está aguardando autorização: cancelled",
            "Este plano não está aguardando autorização (estado atual: cancelado).",
        ),
        (
            "plano não pode ser cancelado no estado completed",
            "Este plano não pode ser cancelado (estado atual: concluído).",
        ),
        (
            "plano não pode ser retomado no estado superseded",
            "Este plano não pode ser retomado (estado atual: substituído).",
        ),
        (
            "o plano foi alterado após a apresentação; nova autorização necessária",
            "O plano foi alterado após a apresentação. Revise o plano e autorize novamente.",
        ),
        (
            "somente plano ativo pode ser substituído",
            "Somente um plano ativo pode ser substituído.",
        ),
        (
            "já existe um plano ativo (9f2c-id-interno); aprove, recuse ou cancele antes de continuar",
            "Já existe um plano ativo. Aprove, recuse ou cancele o plano atual antes de continuar.",
        ),
    ] {
        let msg = TinaError::ToolError(erro.into()).ipc_message("planos");
        assert_eq!(msg, esperado, "{erro}");
        assert_sem_detalhe_interno(&msg);
        assert!(!msg.contains("9f2c"), "{msg}");
    }

    // Estado fora da lista fechada não atravessa: vira a genérica
    // da área, mesmo com o prefixo conhecido.
    let desconhecido =
        TinaError::ToolError("plano não pode ser cancelado no estado nvapi-segredo".into())
            .ipc_message("planos");
    assert_eq!(
        desconhecido,
        "Não foi possível concluir a operação de planos. Tente novamente."
    );

    // Domínio de ferramentas e de sessão atravessa como nos
    // demais comandos: ferramenta sem permissão e plano
    // inexistente continuam legíveis para o proprietário.
    let sem_permissao =
        TinaError::PermissionDenied("ferramenta ou aplicativo não delegável".into())
            .ipc_message("ferramentas");
    assert!(sem_permissao.contains("não delegável"), "{sem_permissao}");
    let inexistente = TinaError::Unauthorized("plano inexistente".into()).ipc_message("planos");
    assert!(inexistente.contains("plano inexistente"), "{inexistente}");

    // Interno continua barrado nas áreas novas: SQL, caminho,
    // credencial e corpo cru viram a genérica nomeando a área.
    for contaminada in [
        "SELECT * FROM chat_tool_plans WHERE id = ?",
        "falha em C:/Users/vitor/tina.db",
        "chave nvapi-segredo123 recusada",
    ] {
        for (area, msg) in [
            (
                "ferramentas",
                TinaError::ToolError(contaminada.into()).ipc_message("ferramentas"),
            ),
            (
                "planos",
                TinaError::Other(contaminada.into()).ipc_message("planos"),
            ),
        ] {
            assert_eq!(
                msg,
                format!("Não foi possível concluir a operação de {area}. Tente novamente."),
                "{contaminada}"
            );
            assert_sem_detalhe_interno(&msg);
        }
    }

    // M2 menor da auditoria da #194: URL com credencial sem
    // esquema também é barrada; link protocol-relative comum e
    // texto com `//` sem credencial atravessam.
    let sem_esquema =
        TinaError::Other("veja //usuario:senha@exemplo.com/ajuda".into()).ipc_message("chat");
    assert_eq!(
        sem_esquema,
        "Não foi possível concluir a operação de chat. Tente novamente."
    );
    for legitima in [
        "veja //exemplo.com/ajuda para detalhes",
        "opção a // b para confirmar",
    ] {
        let msg = TinaError::Other(legitima.into()).ipc_message("chat");
        assert_eq!(msg, legitima);
    }

    // M3 menor da auditoria da #194: a rota de streaming sinaliza
    // só o código (`NVIDIA HTTP <código>`) e a orientação sai
    // pela faixa; a forma antiga com texto do provedor não
    // atravessa.
    let recusada = TinaError::Inference("NVIDIA HTTP 401".into()).ipc_message("chat");
    assert!(recusada.contains("recusou a chave"), "{recusada}");
    let antiga = TinaError::Inference("API error: 401 Unauthorized".into()).ipc_message("chat");
    assert_eq!(
        antiga,
        "Não foi possível concluir a operação de chat. Tente novamente."
    );
}

#[test]
fn ipc_message_menores_auditoria_196() {
    // M1: o estado real `rejected` (plano recusado) tem rótulo
    // pt-BR e a orientação atravessa legível, sem genericizar.
    for (erro, esperado) in [
        (
            "plano não pode ser cancelado no estado rejected",
            "Este plano não pode ser cancelado (estado atual: recusado).",
        ),
        (
            "plano não está aguardando autorização: rejected",
            "Este plano não está aguardando autorização (estado atual: recusado).",
        ),
    ] {
        let msg = TinaError::ToolError(erro.into()).ipc_message("planos");
        assert_eq!(msg, esperado, "{erro}");
        assert_sem_detalhe_interno(&msg);
    }

    // M2: a segunda camada barra URL sem esquema com credencial
    // usando `;` no userinfo e a forma percent-encoded dos
    // dois-pontos, inclusive combinadas.
    for contaminada in [
        "veja //usuario:senha;extra@exemplo.com/ajuda",
        "veja //usuario%3Asenha@exemplo.com/ajuda",
        "veja //usuario%3asenha;extra@exemplo.com/ajuda",
    ] {
        for msg in [
            TinaError::Other(contaminada.into()).ipc_message("chat"),
            TinaError::Validation(contaminada.into()).ipc_message("chat"),
        ] {
            assert_eq!(
                msg, "Não foi possível concluir a operação de chat. Tente novamente.",
                "{contaminada}"
            );
            assert!(!msg.contains("senha"), "{msg}");
        }
    }

    // Sem falso positivo novo: link protocol-relative comum
    // (com porta ou parâmetro após a barra) e texto com `//`
    // atravessam como estão.
    for legitima in [
        "veja //exemplo.com/ajuda para detalhes",
        "veja //exemplo.com:8080/ajuda para detalhes",
        "veja //exemplo.com/ajuda; confirmar depois",
        "opção a // b para confirmar",
        "reunião às 10:30 // confirmar presença",
    ] {
        let msg = TinaError::Other(legitima.into()).ipc_message("chat");
        assert_eq!(msg, legitima);
    }
}

#[test]
fn ipc_message_menores_auditoria_199() {
    // M1: subdelimitadores válidos no userinfo (`,`, `'`, `(`)
    // não encerram mais a autoridade da forma sem esquema, e
    // M2: host vazio após o `@` também genericiza, pois a
    // credencial fica visível do mesmo jeito. A forma com
    // esquema e host vazio já barrava e fica travada aqui.
    for contaminada in [
        "veja //usuario:senha,extra@exemplo.com/ajuda",
        "veja //usuario:senha'extra@exemplo.com/ajuda",
        "veja //usuario:senha(extra@exemplo.com/ajuda",
        "veja //usuario%3asenha,extra@exemplo.com/ajuda",
        "veja //usuario:senha@",
        "veja //usuario:senha@/ajuda",
        "veja https://usuario:senha@/ajuda",
    ] {
        for msg in [
            TinaError::Other(contaminada.into()).ipc_message("chat"),
            TinaError::Validation(contaminada.into()).ipc_message("chat"),
        ] {
            assert_eq!(
                msg, "Não foi possível concluir a operação de chat. Tente novamente.",
                "{contaminada}"
            );
            assert!(!msg.contains("senha"), "{msg}");
        }
    }

    // Sem falso positivo novo: vírgula de prosa (seguida de
    // espaço), link entre parênteses ou aspas simples, horário
    // e contato com dois-pontos e arroba separados do `//` por
    // espaço atravessam como estão.
    for legitima in [
        "veja //exemplo.com, confirmar depois",
        "veja //exemplo.com/ajuda, confirmar depois",
        "veja (//exemplo.com:8080/ajuda) para detalhes",
        "veja '//exemplo.com/ajuda' para detalhes",
        "reunião às 10:30, confirmar // presença",
        "contato: fulano@exemplo.com // confirmar depois",
    ] {
        let msg = TinaError::Other(legitima.into()).ipc_message("chat");
        assert_eq!(msg, legitima);
    }
}

#[test]
fn ipc_message_menor_auditoria_205() {
    // M1: `)` é subdelimitador válido no userinfo e não
    // encerra mais a autoridade da forma sem esquema, então
    // `//usuario:senha)extra@host` genericiza, inclusive
    // entre parênteses de prosa, com fechamentos repetidos,
    // dois-pontos percent-encoded e host vazio após o `@`.
    // A forma com esquema já barrava e fica travada aqui.
    for contaminada in [
        "veja //usuario:senha)extra@exemplo.com/ajuda",
        "veja (//usuario:senha)extra@exemplo.com/ajuda) para detalhes",
        "veja //usuario:senha))extra@exemplo.com/ajuda",
        "veja //usuario%3asenha)extra@exemplo.com/ajuda",
        "veja //usuario:senha)extra@",
        "veja https://usuario:senha)extra@exemplo.com/ajuda",
    ] {
        for msg in [
            TinaError::Other(contaminada.into()).ipc_message("chat"),
            TinaError::Validation(contaminada.into()).ipc_message("chat"),
        ] {
            assert_eq!(
                msg, "Não foi possível concluir a operação de chat. Tente novamente.",
                "{contaminada}"
            );
            assert!(!msg.contains("senha"), "{msg}");
        }
    }

    // Sem falso positivo novo: link legítimo entre parênteses
    // em prosa, com e sem caminho e com porta, atravessa como
    // está, assim como contato com dois-pontos e arroba
    // separados do fechamento por espaço. Texto colado sem
    // espaço após o `)` em forma de credencial genericiza,
    // custo aceito e indistinguível de userinfo com `)`.
    for legitima in [
        "veja (//exemplo.com:8080/ajuda) para detalhes",
        "veja (//exemplo.com/ajuda) para detalhes",
        "veja (//exemplo.com:8080) para detalhes",
        "veja (//exemplo.com) para detalhes",
        "veja (//exemplo.com:8080) e escreva para contato: fulano@exemplo.com",
    ] {
        let msg = TinaError::Other(legitima.into()).ipc_message("chat");
        assert_eq!(msg, legitima);
    }
    let colada = TinaError::Other("veja (//exemplo.com:8080)contato:fulano@exemplo.com".into())
        .ipc_message("chat");
    assert_eq!(
        colada,
        "Não foi possível concluir a operação de chat. Tente novamente."
    );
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

    // Conflito de unicidade (código de departamento repetido): M2
    // (#169) devolve mensagem de domínio específica, sem tabela,
    // coluna ou texto do SQLite.
    let duplicate = app
        .owner_create_department(&company.id, "OPS", "Operações duplicadas", None)
        .await;
    let duplicate_msg = duplicate.unwrap_err().ipc_message("departamentos");
    assert_eq!(
        duplicate_msg,
        "Já existe um departamento com esse código nesta empresa. Use outro código e tente novamente."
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

/// Finding B + N1 (#169): leitura pontual de registro de outra
/// instalação devolve exatamente a mesma mensagem de um ID
/// inexistente, executando o ramo real que os commands Tauri
/// `get_*` chamam. O ramo escopado mora em `TinaApp::owner_get_*`
/// (o command é delegação fina), então o teste o executa de verdade
/// com uma segunda instalação real no mesmo banco descartável, sem
/// harness `tauri/test` e sem comparar a constante consigo mesma:
/// para cada entidade, inexistente e alheio produzem a mensagem
/// idêntica via `ipc_message`, e o registro próprio é devolvido.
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

    // A instalação 1 é a do aplicativo (contexto confiável); a
    // instalação 2, com cadeia organizacional completa, vive no
    // mesmo banco descartável como "outra instalação".
    let app = crate::TinaApp::initialize_at(&path, "owner-scope-1", "owner-scope-owner-1")
        .await
        .expect("initialize app");
    let pool = app.database().pool();
    let installations = InstallationRepository::new(pool);
    let companies = CompanyRepository::new(pool);
    let departments = DepartmentRepository::new(pool);
    let positions = PositionRepository::new(pool);
    let employees = EmployeeRepository::new(pool);

    let inst2 = installations
        .create("Instalação 2", "owner-scope-2")
        .await
        .expect("inst2");
    let comp1 = companies
        .create("owner-scope-1", "Empresa 1")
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

    // Sessão bloqueada nega a leitura pontual das quatro entidades
    // antes de qualquer distinção de existência.
    let locked_messages = [
        app.owner_get_company(&comp1.id)
            .await
            .unwrap_err()
            .ipc_message("empresas"),
        app.owner_get_department(&dept1.id)
            .await
            .unwrap_err()
            .ipc_message("departamentos"),
        app.owner_get_position(&pos1.id)
            .await
            .unwrap_err()
            .ipc_message("cargos"),
        app.owner_get_employee(&emp1.id)
            .await
            .unwrap_err()
            .ipc_message("funcionários"),
    ];
    for locked in &locked_messages {
        assert!(
            locked.contains("sessão do proprietário bloqueada"),
            "{locked}"
        );
        assert_sem_detalhe_interno(locked);
    }

    app.unlock_owner_for_test().expect("unlock for test");

    // Empresa: próprio devolvido; inexistente e alheio, mesma
    // mensagem executando o ramo do command.
    assert_eq!(
        app.owner_get_company(&comp1.id)
            .await
            .expect("own company")
            .id,
        comp1.id
    );
    let missing_company = app
        .owner_get_company("empresa-inexistente")
        .await
        .unwrap_err()
        .ipc_message("empresas");
    let foreign_company = app
        .owner_get_company(&comp2.id)
        .await
        .unwrap_err()
        .ipc_message("empresas");
    assert_eq!(missing_company, IPC_NOT_FOUND_MESSAGE);
    assert_eq!(foreign_company, missing_company);

    // Departamento: idem, pela cadeia empresa → instalação.
    assert_eq!(
        app.owner_get_department(&dept1.id)
            .await
            .expect("own department")
            .id,
        dept1.id
    );
    let missing_department = app
        .owner_get_department("departamento-inexistente")
        .await
        .unwrap_err()
        .ipc_message("departamentos");
    let foreign_department = app
        .owner_get_department(&dept2.id)
        .await
        .unwrap_err()
        .ipc_message("departamentos");
    assert_eq!(missing_department, IPC_NOT_FOUND_MESSAGE);
    assert_eq!(foreign_department, missing_department);

    // Cargo: idem.
    assert_eq!(
        app.owner_get_position(&pos1.id)
            .await
            .expect("own position")
            .id,
        pos1.id
    );
    let missing_position = app
        .owner_get_position("cargo-inexistente")
        .await
        .unwrap_err()
        .ipc_message("cargos");
    let foreign_position = app
        .owner_get_position(&pos2.id)
        .await
        .unwrap_err()
        .ipc_message("cargos");
    assert_eq!(missing_position, IPC_NOT_FOUND_MESSAGE);
    assert_eq!(foreign_position, missing_position);

    // Funcionário: idem, pela cadeia completa até a instalação.
    assert_eq!(
        app.owner_get_employee(&emp1.id)
            .await
            .expect("own employee")
            .id,
        emp1.id
    );
    let missing_employee = app
        .owner_get_employee("funcionario-inexistente")
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let foreign_employee = app
        .owner_get_employee(&emp2.id)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(missing_employee, IPC_NOT_FOUND_MESSAGE);
    assert_eq!(foreign_employee, missing_employee);

    // Nenhum texto distingue existência, instalação ou estado do
    // registro alheio, e nada de detalhe interno atravessa.
    assert!(!foreign_company.contains("pertence"));
    assert_sem_detalhe_interno(&foreign_company);
    assert_sem_detalhe_interno(&foreign_employee);

    drop(app);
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
    // N3 (#169): a área do resumo é "pendências" (sete filas).
    let locked_msg = locked.unwrap_err().ipc_message("pendências");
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
    let summary_msg = summary_error.ipc_message("pendências");
    assert_eq!(
        summary_msg,
        "Não foi possível concluir a operação de pendências. Tente novamente."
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

// ---------------------------------------------------------------------------
// Resíduos C1/C2 da issue #169
// ---------------------------------------------------------------------------

/// C1: superior com cargo inativo é rejeitado tanto na criação quanto
/// na troca de superior, com a mesma mensagem. C2: empresa inativa
/// congela a reativação igual ao `update_info`; com a empresa ativa
/// de novo, reativar volta a funcionar.
#[tokio::test]
async fn superior_cargo_inativo_e_reativacao_em_empresa_inativa() {
    use crate::core::employee::EmployeeStatus;
    use crate::infra::EmployeeRepository;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-ipc-169-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "ipc-169-install", "owner-ipc-169")
        .await
        .expect("initialize app");
    app.unlock_owner_for_test().expect("unlock for test");

    let company = app
        .owner_create_company("Empresa 169")
        .await
        .expect("company");
    let department = app
        .owner_create_department(&company.id, "D169", "Dept 169", None)
        .await
        .expect("department");
    let position = app
        .owner_create_position(&department.id, "Cargo 169", 1, 100, None)
        .await
        .expect("position");
    let supervisor_position = app
        .owner_create_position(&department.id, "Cargo Superior 169", 2, 200, None)
        .await
        .expect("supervisor position");
    let supervisor = app
        .owner_create_employee(&supervisor_position.id, "Superior 169", None, None)
        .await
        .expect("supervisor");
    let employee = app
        .owner_create_employee(&position.id, "Funcionário 169", None, None)
        .await
        .expect("employee");

    // Cargo do superior inativado direto no banco descartável
    // (arquivamento de cargo com funcionário ativo é guardado).
    {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        sqlx::query("UPDATE positions SET status = 'inactive' WHERE id = ?")
            .bind(&supervisor_position.id)
            .execute(db.pool())
            .await
            .expect("deactivate supervisor position");
    }

    // C1 na criação e na troca: mesma rejeição, sem criar nem alterar.
    let create_msg = app
        .owner_create_employee(&position.id, "Novo 169", None, Some(&supervisor.id))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    let update_msg = app
        .owner_update_employee_supervisor(&employee.id, Some(&supervisor.id))
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(create_msg, update_msg);
    assert!(
        create_msg.contains("superior não encontrado"),
        "{create_msg}"
    );
    assert_sem_detalhe_interno(&create_msg);
    {
        let db = app.owner_database(Operation::Read).expect("owner database");
        let repo = EmployeeRepository::new(db.pool());
        assert_eq!(
            repo.list_by_company(&company.id, true)
                .await
                .expect("list")
                .len(),
            2
        );
        assert_eq!(
            repo.find_by_id(&employee.id)
                .await
                .expect("employee")
                .supervisor_id,
            None
        );
        // A regra única de superior ativo também enxerga o cargo inativo.
        assert!(!repo
            .is_active_in_company(&supervisor.id, &company.id)
            .await
            .expect("is_active_in_company"));
    }

    // C2: desativa o funcionário, inativa a empresa e tenta
    // reativar e editar — os dois negam e nada muda.
    app.owner_deactivate_employee(&employee.id)
        .await
        .expect("deactivate employee");
    {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        sqlx::query("UPDATE companies SET status = 'inactive' WHERE id = ?")
            .bind(&company.id)
            .execute(db.pool())
            .await
            .expect("deactivate company");
    }
    let reactivate_msg = app
        .owner_reactivate_employee(&employee.id)
        .await
        .unwrap_err()
        .ipc_message("funcionários");
    assert_eq!(reactivate_msg, "Funcionário não encontrado");
    assert!(app
        .owner_update_employee_info(&employee.id, "Editado 169", None)
        .await
        .is_err());
    {
        let db = app.owner_database(Operation::Read).expect("owner database");
        let found = EmployeeRepository::new(db.pool())
            .find_by_id(&employee.id)
            .await
            .expect("employee after denied writes");
        assert_eq!(found.status, EmployeeStatus::Inactive);
        assert_eq!(found.name, "Funcionário 169");
    }

    // Empresa ativa de novo: reativar volta a funcionar.
    {
        let db = app
            .owner_database(Operation::Write)
            .expect("owner database");
        sqlx::query("UPDATE companies SET status = 'active' WHERE id = ?")
            .bind(&company.id)
            .execute(db.pool())
            .await
            .expect("reactivate company");
    }
    app.owner_reactivate_employee(&employee.id)
        .await
        .expect("reactivate after company active");

    drop(app);
    cleanup_test_db(&path_str);
}

/// A2 (auditoria da PR #185): a segunda organização pessoal, mesmo
/// com nome diferente, não é código/nome duplicado — é a regra de
/// uma organização pessoal por instalação, e a mensagem IPC nomeia
/// essa regra sem expor índice, tabela ou texto do SQLite. Nome de
/// empresa empresarial duplicado segue com a orientação de código/nome.
#[tokio::test]
async fn segunda_organizacao_pessoal_nao_e_codigo_ou_nome_duplicado() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-ipc-185-a2-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "ipc-185-a2-install", "owner-ipc-185-a2")
        .await
        .expect("initialize app");
    app.unlock_owner_for_test().expect("unlock for test");

    app.owner_create_company_with_kind("Vida pessoal", "personal")
        .await
        .expect("first personal organization");

    // Nome diferente não destrava: a mensagem não pode mandar usar
    // outro código ou nome.
    let second_personal_error = app
        .owner_create_company_with_kind("Outra vida", "personal")
        .await
        .unwrap_err();
    let second_personal = second_personal_error.ipc_message("empresas");
    assert_eq!(
        second_personal,
        "Já existe uma organização pessoal nesta instalação. Use a existente ou crie uma organização empresarial."
    );
    assert_sem_detalhe_interno(&second_personal);
    assert!(!second_personal.contains("idx_companies_one_personal"));

    // A2 (auditoria da PR #234): o mesmo erro real fora da área de
    // empresas não ganha a orientação da organização pessoal; cai
    // na genérica da área, sem vazar índice, tabela ou coluna.
    for area in ["departamentos", "cargos", "funcionários", "propostas"] {
        let fora_de_empresas = second_personal_error.ipc_message(area);
        assert_eq!(
            fora_de_empresas,
            format!("Não foi possível concluir a operação de {area}. Tente novamente."),
            "{area}"
        );
        assert_sem_detalhe_interno(&fora_de_empresas);
        assert!(
            !fora_de_empresas.contains("idx_companies_one_personal"),
            "{area}"
        );
        assert!(!fora_de_empresas.contains("companies"), "{area}");
    }

    // Duplicidade real de nome empresarial mantém a orientação M2.
    app.owner_create_company("Empresa A2")
        .await
        .expect("business company");
    let duplicate_name = app
        .owner_create_company("Empresa A2")
        .await
        .unwrap_err()
        .ipc_message("empresas");
    assert_eq!(
        duplicate_name,
        "Já existe uma empresa com esse nome nesta instalação. Use outro nome e tente novamente."
    );
    assert_sem_detalhe_interno(&duplicate_name);

    drop(app);
    cleanup_test_db(&path_str);
}

/// M1 (#169): marcadores que ainda atravessavam a segunda camada —
/// caminhos Unix fora da lista inicial, formas relativas e de
/// ambiente, fragmentos SQL e textos crus do SQLite — genericizam,
/// sem barrar mensagem de domínio legítima em pt-BR.
#[test]
fn ipc_message_m1_169_marcadores_unix_sql_e_sqlite() {
    // A1 (auditoria da PR #234): cada marcador novo da #234 tem
    // caso próprio abaixo, isolado dos demais sempre que o
    // fragmento permite (sobreposições inevitáveis: `.sqlite3`
    // contém `.sqlite`, `%LOCALAPPDATA%` contém `appdata` e
    // `is not a database` contém `not a database`).
    for contaminada in [
        // Caminhos Unix novos.
        "falha ao gravar em /etc/tina/arquivo",
        "falha ao gravar em /opt/tina/dados",
        "falha ao gravar em /usr/local/tina/arquivo",
        "falha ao gravar em /root/dados/arquivo",
        "falha ao gravar em /mnt/dados/arquivo",
        "falha ao gravar em /media/usuario/dados",
        "falha ao gravar em /srv/tina/dados",
        "falha ao ler /proc/123/status",
        "falha ao gravar em /dev/sda",
        "falha ao ler /sys/kernel/dados",
        "falha ao gravar em /private/dados/arquivo",
        "falha ao gravar em /Volumes/Disco/dados",
        // Forma relativa, URI de arquivo e ambiente de caminho.
        "falha ao gravar em ../dados/arquivo",
        "falha em file:///dados/arquivo",
        "falha em $HOME/dados/arquivo",
        "falha em ${HOME}/dados/arquivo",
        "falha em %USERPROFILE%/dados/arquivo",
        "falha em %LOCALAPPDATA%/tina/dados",
        "falha em %TEMP%/tina/arquivo",
        // Extensões internas novas.
        "falha no arquivo de migração 047.sql",
        "falha no arquivo dados.sqlite3",
        // Fragmentos SQL novos.
        "SELECT*FROM employees",
        "REPLACE INTO employees VALUES (?)",
        "fragmento ON CONFLICT DO NOTHING",
        "fragmento UNION SELECT",
        "fragmento UNION ALL registros",
        "fragmento GROUP BY departamento",
        "fragmento ORDER BY nome",
        // Textos crus do SQLite novos.
        "no such index: idx_employees",
        "no such trigger: trg_employees",
        "no such view: vw_employees",
        "no such module: fts5",
        "falha readonly database ao gravar",
        "attempt to write a readonly file",
        "disk image is malformed",
        "database disk image corrompida",
        "arquivo is not a database",
        "arquivo not a database",
        "foreign key mismatch",
        "datatype mismatch",
        "database schema has changed",
        "malformed database schema",
        "unable to open database file",
        "database or disk is full",
        "error returned from database",
        "table already exists: companies",
        "index already exists: idx_companies",
    ] {
        for msg in [
            TinaError::Validation(contaminada.into()).ipc_message("funcionários"),
            TinaError::Other(contaminada.into()).ipc_message("funcionários"),
        ] {
            assert_eq!(
                msg, "Não foi possível concluir a operação de funcionários. Tente novamente.",
                "{contaminada}"
            );
            assert_sem_detalhe_interno(&msg);
        }
    }

    // Legítimas em pt-BR continuam atravessando: data, alternativa
    // com barra, horário, proporção e orientação de domínio.
    for legitima in [
        "reunião em 29/12/2026 às 10:30 inválida",
        "escolha empresa e/ou departamento antes de salvar",
        "proporção 1:2 inválida para o cargo",
        "o funcionário já está desativado",
        "nome do departamento é obrigatório",
    ] {
        let msg = TinaError::Validation(legitima.into()).ipc_message("funcionários");
        assert_eq!(msg, format!("validação falhou: {legitima}"));
    }
}

/// M2 (#169): duplicidade real de cargo e de funcionário pelo
/// caminho do dono devolve mensagem de domínio específica do
/// escopo, sem tabela, coluna ou texto do SQLite. Empresa e
/// departamento já são cobertos nos testes acima.
#[tokio::test]
async fn duplicidade_real_de_cargo_e_funcionario_tem_mensagem_de_dominio() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-ipc-169-m2-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let app = crate::TinaApp::initialize_at(&path, "ipc-169-m2-install", "owner-ipc-169-m2")
        .await
        .expect("initialize app");
    app.unlock_owner_for_test().expect("unlock for test");

    let company = app
        .owner_create_company("Empresa M2")
        .await
        .expect("company");
    let department = app
        .owner_create_department(&company.id, "OPS", "Operações", None)
        .await
        .expect("department");
    let position = app
        .owner_create_position(&department.id, "Analista", 2, 500, None)
        .await
        .expect("position");

    let duplicate_position = app
        .owner_create_position(&department.id, "Analista", 3, 600, None)
        .await
        .unwrap_err()
        .ipc_message("cargos");
    assert_eq!(
        duplicate_position,
        "Já existe um cargo com esse nome neste departamento. Use outro nome e tente novamente."
    );
    assert_sem_detalhe_interno(&duplicate_position);

    app.owner_create_employee(&position.id, "Funcionária M2", None, None)
        .await
        .expect("employee");
    let duplicate_employee_error = app
        .owner_create_employee(&position.id, "Funcionária M2", None, None)
        .await
        .unwrap_err();
    let duplicate_employee = duplicate_employee_error.ipc_message("funcionários");
    assert_eq!(
        duplicate_employee,
        "Já existe um funcionário com esse nome neste cargo. Use outro nome e tente novamente.",
        "erro bruto: {duplicate_employee_error:?}"
    );
    assert_sem_detalhe_interno(&duplicate_employee);

    drop(app);
    cleanup_test_db(&path_str);
}
