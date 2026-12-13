# TINA-ORG-008 — continuidade da auditoria organizacional

Refs: #8, #17, #32, #33, #52. Base revisada: c508d9d (main em 2026-12-12). Documento originado do commit 9d8c323 da PR #72, cuja base era 1f5042c; o conteúdo foi conferido contra a main atual antes da integração.

## Estado

A implementação de autoria transacional e consulta autorizada está na main. A PR #17 é substituída como linha de desenvolvimento, sem integrar a versão antiga das migrations. A issue #8 continua aberta. Este documento registra trabalho pendente, não comprova execução de testes nem conclusão da funcionalidade.

## Entregas pendentes

1. Limitar consultas de auditoria e paginação por cursor a 1–200 registros por chamada, rejeitando valores negativos, zero e acima do limite. Preservar a autorização de sessão, instalação e empresa. Testar limites e cursores inválidos.
   - Verificação em c508d9d: `owner_audit_events` e `owner_audit_events_before` (`src/lib.rs`) rejeitam apenas `limit == 0`. Valores negativos e acima de 200 ainda não são rejeitados, e não há testes de limite em `src/tests/audit.rs`. Item parcialmente atendido (zero); faixa 1–200 completa e testes seguem pendentes.
2. Exercitar escritas realmente concorrentes usando banco temporário, verificando autoria de cada evento, ausência de contexto residual, rollback, isolamento e ausência de evento enganoso de sucesso. Consultar a cobertura anterior preservada na branch da #33.
   - Verificação em c508d9d: existe o teste `concurrent_writes_serialize_correctly` em `src/tests/audit.rs`, mas ele confirma apenas um `begin_owner_write` isolado; não exercita escritas concorrentes reais nem autoria, rollback e isolamento por evento. Item segue pendente.
3. Conferir cobertura de alterações de permissões e transferências organizacionais permitidas. Se houver lacuna de triggers, criar migration nova com versão livre e testes; nunca modificar as migrations 009, 011 ou 012 já aplicadas.
   - Verificação em c508d9d: os triggers de auditoria das migrations 009, 011 e 012 cobrem insert/update de `companies`, `departments`, `positions` e `employees`, incluindo troca de `position_id` e `supervisor_id` via update de `employees`. Não há trigger de auditoria para `delegations` (migration 001), tabela sem caminho de escrita ativo localizado no código Rust. A conferência formal de cobertura segue pendente.
4. Revisar registro de operações negadas, sem atribuir identidade não autenticada nem expor conteúdo sensível.
   - Verificação em c508d9d: leituras negadas registram evento `denied` sem autor (`record_denied_owner_audit_read` em `src/infra/audit.rs`), e a escrita negada em `owner_change_employee_position` (`src/lib.rs`) usa `record_denied_owner_audit_write`. A revisão das demais operações de escrita negadas segue pendente; o teste `failed_write_operations_are_auditied` registra essa lacuna.
5. Validar os testes Rust de auditoria e recuperação de migrations em banco temporário. O CI hospedado atual valida governança, formatação Rust e frontend; não comprova execução dos testes nativos.
   - Verificação em c508d9d: o CI hospedado (`.github/workflows/ci.yml`) segue com governança, formatação Rust e frontend, sem `cargo test`. Os testes de auditoria existem em `src/tests/audit.rs` e usam bancos temporários, mas a execução registrada com o commit correspondente segue pendente.

## Critérios de aceite

- Consultas limitadas e autorizadas, com isolamento e paginação verificáveis.
- Eventos atômicos, imutáveis pela camada de aplicação e com autoria confiável.
- Cobertura de eventos coerente com as operações realmente disponíveis.
- Resultados de testes registrados com o commit correspondente; não declarar aprovação de testes não executados.
- Não alterar banco real, credenciais, migrations antigas ou proteções da main.

As PRs #18, #19 e #20 foram reorganizadas independentemente da #17. A integração desta continuidade não é condição para preservar os respectivos documentos.
