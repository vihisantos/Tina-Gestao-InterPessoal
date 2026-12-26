# Sanitização de erros IPC — segunda camada de caminhos (issue #169)

Erros que atravessam a fronteira IPC (Tauri → frontend) passam por
`TinaError::ipc_message`: erros internos viram mensagem genérica em
pt-BR nomeando só a área da operação, e mensagens de domínio passam
por uma segunda camada que substitui qualquer texto com marcadores
de detalhe interno (SQL, SQLite, checksum, caminhos) pela genérica.

Esta etapa fecha os resíduos R1, R2 e A3 restante da issue #169
(**Refs #169**, sem fechar a issue):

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

Seguem abertos na #169: N1 (harness `tauri/test` para executar o
ramo do command) e M3 restante (adotar `ipc_message` nos comandos
de inferência, chave e modelo e no `chat_generate`, que ainda usam
`to_string()` cru). A adoção do M3 precisa decidir o destino das
orientações de inferência hoje legíveis (por exemplo, configurar a
chave NVIDIA), que a mensagem genérica atual apagaria.
