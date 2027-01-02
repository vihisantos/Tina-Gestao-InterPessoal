# Sanitização de erros IPC — caminhos e inferência (issue #169)

Erros que atravessam a fronteira IPC (Tauri → frontend) passam por
`TinaError::ipc_message`: erros internos viram mensagem genérica em
pt-BR nomeando só a área da operação, e mensagens de domínio passam
por uma segunda camada que substitui qualquer texto com marcadores
de detalhe interno (SQL, SQLite, checksum, caminhos) pela genérica.

> Estado atual: a issue #169 está fechada no GitHub (conferido ao
> vivo em 2027-01-02). As seções abaixo registram etapas na ordem
> em que pousaram; frases como "sem fechar a issue" descrevem o
> recorte daquela etapa, não o estado atual da #169.

Na época, esta etapa fechou os resíduos R1, R2 e A3 restante da
issue #169 (**Refs #169**, sem fechar a issue naquela etapa):

- **R1**: link `http(s)://` com segmento em forma de unidade
  (`https://exemplo.com/C:/dados`) não genericiza mais a mensagem de
  domínio. Links web são mascarados antes da varredura de caminho;
  `file://` não mascara, porque é caminho. O mascaramento encerra em
  separadores (`;`, `,`, `?`, `&`, `#`, `=` e delimitadores), então
  caminho colado depois de um deles
  (`https://exemplo.com/ajuda;C:/segredo`) ou fora do link na mesma
  mensagem continua barrado.
- **R2**: caminho absoluto colado em alfanumérico (`1C:/dados`,
  `xC:/dados`) é barrado igual ao caminho com fronteira.
- **A3 restante**: caminho drive-relativo (`C:arquivo`, `C:.\arquivo`)
  e caminho com barra invertida simples (`dados\arquivo`,
  `\dados\arquivo`) são barrados.

Custos e limites conhecidos, aceitos na segunda camada:

- Texto com escape literal tipo `a\b` genericiza, porque barra
  invertida entre segmentos não aparece em mensagem de domínio.
  Segmento de um caractere após a barra (`dados\x`) também barra.
- Drive-relativo colado em letra (`xC:arquivo`) não é distinguível
  de texto colado tipo `chave:valor`, que atravessa; o absoluto
  colado (`xC:/dados`) é barrado.
- Drive-relativo de um caractere (`C:a`) ou com segmento iniciado
  por dígito (`C:1arquivo`) atravessa como fragmento curto; fechar
  essas formas genericizaria texto comum tipo `a:b` e proporção
  com letra.
- Horário e proporção (`10:30`, `1:2`) e dois-pontos de texto comum
  com espaço depois (`opção a: confirmar`) atravessam. Rótulo de
  uma letra colado nos dois-pontos (`nota a:revisar`) genericiza,
  porque casa com a forma drive-relativa.

## M3 — inferência, chave, modelo e `chat_generate`

Os comandos de inferência (`run_employee`), chave NVIDIA
(`chat_set_key`, `chat_has_key`, `chat_delete_key`), modelo
(`nvidia_models`, `nvidia_evaluate_model`,
`chat_approve_agent_model`, `chat_employee_approved_model`,
`chat_recommend_agent_model`) e `chat_generate` adotam
`ipc_message` com a área nomeada; nenhum deles devolve mais
`to_string()` cru.

Destino das orientações de inferência: classificação fechada em
`TinaError::ipc_message`. Mensagens de `Inference` e `ToolError`
não atravessam como texto livre; só orientações conhecidas e
seguras viram texto pt-BR acionável — configurar a chave NVIDIA,
cofre indisponível ou que requer Windows, falha de conexão,
catálogo vazio ou inválido, resposta inválida ou incompleta,
endpoint NVIDIA não autorizado (sem expor a URL) e plano ativo
no `chat_generate`. A recusa do provedor sinalizada só pelo
código HTTP vira orientação pela faixa: 401/403 chave recusada,
404 modelo ou recurso ausente, 429 limite de uso, 5xx
indisponibilidade. O detalhe estático e curto da resposta de
extração ou de rascunho inválida atravessa; detalhe com marcador
interno ou de credencial, não.

Nunca atravessa: corpo cru de erro do provedor, chave ou qualquer
credencial (`nvapi-`, `Bearer`, `Authorization`, `api_key`,
tokens, senha), URL com credencial embutida
(`https://usuario:senha@host`), SQL, caminho, checksum e
qualquer mensagem de inferência ou ferramenta fora da
classificação conhecida, que vira a mensagem genérica da área.
A segunda camada das mensagens de domínio ganhou os mesmos
marcadores de credencial e a detecção de URL com userinfo; link
web comum continua atravessando.

## M3 restante — ferramentas, planos e `chat_cancel`

Os comandos que restavam com `to_string()` cru em `main.rs`
adotam `ipc_message` com a área nomeada: ferramentas
(`list_tool_catalog`, `list_tool_grants`, `change_tool_access`,
área `ferramentas`), planos (`chat_pending_plan`,
`chat_decide_plan`, `chat_resume_plan`, `chat_cancel_plan`,
`chat_supersede_plan`, área `planos`) e `chat_cancel` (área
`chat`). Nenhum comando IPC em `main.rs` devolve mais
`to_string()` cru; o erro de inicialização do setup do Tauri
não atravessa o IPC e segue fora deste recorte.

As orientações de domínio que o proprietário precisa ler
atravessam legíveis: ferramenta ou aplicativo não delegável,
funcionário fora da instalação, plano inexistente e sessão
bloqueada pelas variantes de domínio, e as orientações de
plano pela classificação fechada de `ToolError` — plano já
decidido ou em estado que não permite cancelar, retomar ou
substituir (estado traduzido de lista fechada; estado
desconhecido genericiza), plano alterado após a apresentação
e plano ativo sem o identificador interno. SQL, caminho,
token, credencial e corpo de provedor continuam barrados
pelas mesmas camadas.

Menores da auditoria da PR #194 fechados junto: URL com
credencial sem esquema (`//usuario:senha@host`) também é
barrada pela segunda camada, sem barrar link
protocol-relative comum; e a rota de streaming
(`src/route/nvidia.rs`) sinaliza a recusa do provedor só pelo
código (`NVIDIA HTTP <código>`), virando a mesma orientação
por faixa da classificação, sem texto do provedor.

Na época desta etapa, seguia aberto na #169 o N1 (harness
`tauri/test` para executar o ramo do command), fechado depois
pela seção "N1 da #169" ao fim deste documento. Com o M3
restante, a adoção de `ipc_message` nos comandos IPC fecha,
sem fechar a issue.

## Menores da auditoria da PR #196

- **M1**: o estado real `rejected` (plano recusado) ganhou o
  rótulo pt-BR `recusado` na lista fechada de estados, então
  decidir ou cancelar um plano já recusado devolve a orientação
  com o estado traduzido em vez da genérica da área.
- **M2**: a segunda camada barra URL sem esquema com credencial
  usando `;` no userinfo (`//usuario:senha;extra@host`, pois
  `;` é subdelimitador válido ali e não encerra mais a
  autoridade) e a forma percent-encoded dos dois-pontos
  (`//usuario%3Asenha@host`). Link protocol-relative comum e
  texto com `//` sem credencial continuam atravessando.
- **M3 (ressalva, resolvida na limpeza da PR #239)**:
  `validate_bootstrap.rs` era arquivo morto — sem declaração
  `mod` em `main.rs` e sem registro no `invoke_handler`, não
  compilava nem era comando IPC alcançável, mas ainda tinha
  `to_string()` cru e expunha caminhos no retorno. O arquivo
  foi removido nessa limpeza, então a adoção de `ipc_message`
  fica fechada para os comandos IPC registrados, sem restar
  arquivo com erro cru fora da sanitização. Isso entrega só a
  ressalva M3: na época desta etapa, a #169 seguia aberta pelo
  resíduo C2 registrado e pela conferência item a item com
  evidência, sem promessa de fechamento neste merge. A #169 foi
  fechada depois, conforme o estado atual no topo deste documento.

## Menores da auditoria da PR #199

- **M1**: nenhum subdelimitador válido no userinfo encerra a
  autoridade da forma sem esquema. Além do `;`, agora `,`, `'`
  e `(` também atravessam a varredura, então
  `//usuario:senha,extra@host` e afins genericizam. Vírgula de
  prosa não vira falso positivo: ela vem seguida de espaço,
  que encerra a autoridade antes de qualquer `@`, e sem
  dois-pontos no trecho não há forma de credencial.
- **M2**: host vazio após o `@` também genericiza na forma
  sem esquema (`//usuario:senha@` e `//usuario:senha@/ajuda`),
  pois a credencial fica visível do mesmo jeito; a forma com
  esquema já barrava. Link protocol-relative comum (inclusive
  com porta, entre parênteses ou aspas), horário e texto com
  `//` sem credencial continuam atravessando.

## Menor da auditoria da PR #205

- **M1**: `)` era o último subdelimitador válido no userinfo
  que ainda encerrava a autoridade da forma sem esquema.
  Agora ele também atravessa a varredura, então
  `//usuario:senha)extra@host` genericiza, inclusive entre
  parênteses de prosa e com dois-pontos percent-encoded.
  Link legítimo entre parênteses continua atravessando, com
  e sem caminho e com porta (`(//exemplo.com:8080/ajuda)`,
  `(//exemplo.com:8080)`, `(//exemplo.com)`), porque sem
  `@` colado após o `)` não há userinfo. Custo aceito:
  texto colado sem espaço após o `)` em forma de credencial
  (`(//exemplo.com:8080)contato:fulano@host`) genericiza,
  indistinguível de userinfo com `)`, como já valia para a
  vírgula colada.

Na época desta etapa, seguia aberto na #169 o N1 (harness
`tauri/test` para executar o ramo do command), fechado pela
seção seguinte.

## N1 da #169 — ramo da leitura pontual executado em teste

O N1 pedia endurecer o teste de leitura pontual, que comparava a
constante `IPC_NOT_FOUND_MESSAGE` consigo mesma sem executar o ramo
dos commands Tauri `get_company`, `get_department`, `get_position`
e `get_employee`. Em vez de habilitar o harness `tauri/test`, o ramo
escopado (sessão, busca, conferência de pertencimento à instalação
e mensagem única para inexistente ou alheio) passou a morar em
`TinaApp::owner_get_company`, `owner_get_department`,
`owner_get_position` e `owner_get_employee`, no crate principal; os
commands viraram delegação fina com `ipc_message` na área de cada
entidade, sem mudar nenhuma mensagem devolvida ao frontend.

O teste permanente
`leitura_pontual_nao_revela_existencia_de_outra_instalacao` executa
esse ramo de verdade contra uma segunda instalação real no mesmo
banco descartável: para as quatro entidades, o registro próprio é
devolvido e o inexistente e o alheio produzem exatamente a mesma
mensagem, sem revelar existência. Limite declarado: a casca Tauri em
si (serialização IPC e `State`) não é exercitada, porque não carrega
regra de escopo; se um harness `tauri/test` for adotado no futuro,
ele cobre essa casca. Com isso o N1 fecha, sem fechar a #169
naquela etapa; os demais resíduos seguiram na issue até o
fechamento posterior da #169, registrado no topo deste documento.

## Menores M1 e M2 da #169 — marcadores e código duplicado

O núcleo de M1 e M2 já tinha pousado em etapas anteriores
(marcadores `PRAGMA`/caminho Windows e mensagem de duplicidade);
esta etapa fecha as lacunas restantes verificáveis, sem fechar
a issue:

- **M1**: a segunda camada barra também caminhos Unix fora da
  lista inicial (`/etc/`, `/opt/`, `/usr/`, `/root/`, `/mnt/`,
  `/media/`, `/srv/`, `/proc/`, `/dev/`, `/sys/`, `/private/`,
  `/Volumes/`), forma relativa com `../`, `file://`, variáveis
  de ambiente de caminho (`$HOME/`, `%USERPROFILE%`,
  `%LOCALAPPDATA%`, `%TEMP%`), extensões internas (`.sqlite3`,
  `.sql`), fragmentos SQL (`REPLACE INTO`, `ON CONFLICT`,
  `SELECT*`, `UNION SELECT/ALL`, `GROUP BY`, `ORDER BY`) e
  textos crus do SQLite (`no such index/trigger/view/module`,
  banco somente leitura, imagem malformada, schema alterado,
  `unable to open database`). Mensagens legítimas em pt-BR com
  data, horário, proporção e alternativa com barra (`e/ou`)
  continuam atravessando, com teste permanente dos dois lados.
  Limite declarado: caminho relativo Unix sem `../`
  (`dados/arquivo`) não é distinguível de texto comum com barra
  e segue fora da segunda camada; as variantes internas nunca
  atravessam como texto livre, então esse fragmento só chegaria
  embutido numa mensagem de domínio futura.
- **M2**: a mensagem de duplicidade nomeia a entidade e o
  escopo — empresa com esse nome nesta instalação,
  departamento com esse código nesta empresa, cargo com esse
  nome neste departamento e funcionário com esse nome neste
  cargo — sem tabela, coluna, índice ou texto do SQLite. A
  classificação exige que a coluna violada case com a área da
  operação; unicidade de outra entidade dentro da mesma
  transação é invariante interna e continua genérica. A segunda
  organização pessoal mantém a orientação própria da regra de
  uma por instalação só na área de empresas, com precedência
  sobre o nome duplicado nessa área; fora dela, a mesma
  unicidade cai na específica da área quando a coluna casa, ou
  na genérica (menor A2 da auditoria da PR #234). O teste de
  marcadores cobre cada fragmento novo com caso próprio
  (menor A1 da mesma auditoria). Funcionário duplicado bate antes no
  trigger de identidade (migration 024), cuja mensagem estática
  conhecida também classifica para a mesma orientação. Cargo e
  funcionário duplicados ganharam teste executando o caminho real do dono,
  somando aos de empresa e departamento já existentes.
