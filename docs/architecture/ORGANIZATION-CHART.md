# Organograma interativo

A issue #48 acrescenta uma visualização somente leitura da hierarquia organizacional, reutilizando o diretório autorizado de funcionários e o componente de perfil existente.

## Fonte e limites dos dados

- A UI consulta `list_employee_directory`, que retorna funcionários e seus vínculos de empresa, departamento, cargo e supervisor.
- Nenhuma organização, departamento, cargo ou funcionário é criado ou alterado nesta tela.
- O contrato atual informa o supervisor pelo nome, não por ID. O organograma só liga nomes que correspondem a exatamente um funcionário na mesma organização. Nomes ambíguos, superiores ausentes, autorreferências e ciclos ficam em **Relações não resolvidas**; a interface não tenta adivinhar.
- Busca mantém os ancestrais dos resultados visíveis para preservar contexto. Filtro por organização impede cruzamento entre empresas.
- O perfil selecionado usa o componente reutilizável `EmployeeProfile`. A navegação não concede permissões nem altera dados.

## Acessibilidade e estados

A árvore usa semântica de árvore/itens, níveis hierárquicos, rótulos de controles, foco visível e estados explícitos de carregamento, erro, vazio e busca sem resultados. A tela pode ser atualizada sem duplicar consultas em andamento.

## Fora de escopo

Edição do organograma, drag-and-drop, criação de departamentos/funcionários, delegações e atividade em tempo real. Alterações organizacionais continuam no fluxo aprovado pela Tina Central e nas permissões do backend.
