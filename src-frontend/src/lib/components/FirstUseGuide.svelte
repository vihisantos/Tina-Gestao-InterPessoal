<script lang="ts">
  // Primeiro uso guiado: um fluxo só após a instalação limpa e a conta
  // criada (portão com kit de recuperação). Reaproveita o formulário da
  // chave NVIDIA e os comandos existentes de organização, departamento,
  // cargo, funcionário e aprovação de modelo. Quem já tem dados nunca
  // vê o fluxo; quem para no meio retoma da etapa que falta, derivada
  // dos dados reais (ver $lib/first-use). Pular só onde é seguro:
  // chave, organização, funcionário e modelo podem ficar para depois,
  // com o caminho dito na tela final.
  import { onMount, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import NvidiaKeySettings from './NvidiaKeySettings.svelte';
  import {
    decideFirstUse,
    firstUseStepAfterKey,
    firstUseStepIndex,
    firstUseSummary,
    readFirstUseMarker,
    writeFirstUseMarker,
    FIRST_USE_STEPS,
    type FirstUseProbe,
    type FirstUseStep
  } from '$lib/first-use';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import { hasMoreBelow } from '$lib/first-use-scroll';

  let {
    ownerName = '',
    onDone,
    onKeyChanged,
    preview
  }: {
    ownerName?: string;
    /** Fecha o guia e entra no chat; texto opcional pré-preenche a caixa. */
    onDone: (prefill?: string) => void;
    onKeyChanged?: (configured: boolean) => void;
    /** Etapa forçada só em desenvolvimento, para screenshot conferido. */
    preview?: FirstUseStep;
  } = $props();

  type Company = { id: string; name: string; kind: string };
  type Department = { id: string; name: string; code: string };
  type Position = { id: string; name: string };
  type Recommendation = {
    recommended_model_id: string;
    justification: string;
    company_id: string;
    department_id: string;
    position_id: string;
  };

  // Etapa forçada é só o ponto de partida do screenshot.
  const initialPreview = untrack(() => preview);
  let checking = $state(!initialPreview);
  let step = $state<FirstUseStep>(initialPreview ?? 'chave');
  let hasKey = $state(initialPreview ? initialPreview !== 'chave' : false);
  let company = $state<Company | null>(
    initialPreview && initialPreview !== 'chave' && initialPreview !== 'organizacao'
      ? { id: 'preview', name: 'Minha empresa', kind: 'business' }
      : null
  );
  let employee = $state<{
    id: string;
    name: string;
    companyId: string;
    departmentId: string;
    positionId: string;
  } | null>(
    initialPreview === 'modelo' || initialPreview === 'pronto'
      ? {
          id: 'preview',
          name: 'Lia',
          companyId: 'preview',
          departmentId: 'preview',
          positionId: 'preview'
        }
      : null
  );
  let modelApproved = $state(initialPreview === 'pronto');
  let busy = $state(false);
  let error = $state('');

  // Affordance de rolagem: true enquanto sobra conteúdo abaixo da
  // dobra interna da etapa (campo cortado atrás da barra fixa de
  // ações). O gradiente e o aviso "Role para ver o restante" só
  // aparecem nesse caso e somem ao chegar ao fim da rolagem.
  let hasMoreContentBelow = $state(false);

  function trackStepScroll(node: HTMLElement) {
    const update = () => {
      hasMoreContentBelow = hasMoreBelow(node);
    };
    const resizeObserver =
      typeof ResizeObserver !== 'undefined' ? new ResizeObserver(update) : null;
    const observeChildren = () => {
      if (!resizeObserver) return;
      resizeObserver.disconnect();
      resizeObserver.observe(node);
      for (const child of Array.from(node.children)) resizeObserver.observe(child);
    };
    const mutationObserver =
      typeof MutationObserver !== 'undefined'
        ? new MutationObserver(() => {
            observeChildren();
            update();
          })
        : null;
    node.addEventListener('scroll', update, { passive: true });
    observeChildren();
    mutationObserver?.observe(node, { childList: true, subtree: true, characterData: true });
    update();
    const frame = requestAnimationFrame(update);
    return {
      destroy() {
        cancelAnimationFrame(frame);
        node.removeEventListener('scroll', update);
        resizeObserver?.disconnect();
        mutationObserver?.disconnect();
      }
    };
  }

  // Etapa da organização
  let orgKind = $state<'personal' | 'business'>('personal');
  let orgName = $state('');

  // Etapa do funcionário
  let employeeName = $state('');
  let employeeRole = $state('');
  let employeeDuties = $state('');

  // Etapa do modelo
  let recommendation = $state<Recommendation | null>(
    initialPreview === 'modelo'
      ? {
          recommended_model_id: 'meta/llama-3.3-70b-instruct',
          justification:
            'Cargo de atendimento com tarefas de texto e organização: este modelo responde bem em português e dá conta do recado sem exagero.',
          company_id: 'preview',
          department_id: 'preview',
          position_id: 'preview'
        }
      : null
  );
  let recommendationLoading = $state(false);
  let recommendationError = $state('');

  let stepIndex = $derived(firstUseStepIndex(step));
  let summary = $derived(
    firstUseSummary({
      hasKey,
      companyName: company?.name ?? null,
      employeeName: employee?.name ?? null,
      modelApproved
    })
  );

  async function probe(): Promise<FirstUseProbe & { firstCompany: Company | null; firstEmployee: EmployeeDirectoryEntry | null }> {
    const [key, companies, employees, chats] = await Promise.all([
      invoke<boolean>('chat_has_key'),
      invoke<Company[]>('list_companies'),
      invoke<EmployeeDirectoryEntry[]>('list_employee_directory'),
      invoke<unknown[]>('chat_list')
    ]);
    let modelOk: boolean | null = null;
    if (employees.length > 0) {
      const approved = await invoke<unknown>('chat_employee_approved_model', {
        employeeId: employees[0].id
      }).catch(() => null);
      modelOk = approved !== null && approved !== undefined;
    }
    return {
      hasKey: key,
      companies: companies.length,
      employees: employees.length,
      firstEmployeeModelApproved: modelOk,
      chats: chats.length,
      firstCompany: companies[0] ?? null,
      firstEmployee: employees[0] ?? null
    };
  }

  onMount(() => {
    if (preview) return;
    void (async () => {
      try {
        const result = await probe();
        const decision = decideFirstUse(readFirstUseMarker(window.localStorage), result);
        if (!decision.show) {
          if (decision.markConcluded) writeFirstUseMarker(window.localStorage, 'concluido');
          onDone();
          return;
        }
        writeFirstUseMarker(window.localStorage, 'em-andamento');
        hasKey = result.hasKey;
        company = result.firstCompany;
        if (result.firstEmployee) {
          employee = {
            id: result.firstEmployee.id,
            name: result.firstEmployee.name,
            companyId: result.firstEmployee.companyId,
            departmentId: result.firstEmployee.departmentId,
            positionId: result.firstEmployee.positionId
          };
          modelApproved = result.firstEmployeeModelApproved === true;
        }
        step = decision.step;
        checking = false;
        if (step === 'modelo') void loadRecommendation();
      } catch {
        // O guia nunca prende a pessoa fora do app: se a conferência
        // falhar, entra direto e o fluxo tenta de novo na próxima vez.
        onDone();
      }
    })();
  });

  // Sair da chave (Continuar com chave salva ou Pular) vai para a
  // primeira etapa que falta segundo os dados já conhecidos: quem
  // retomou sem chave já tendo organização e funcionário não cai de
  // novo no formulário vazio de organização.
  function leaveKeyStep() {
    step = firstUseStepAfterKey({
      hasCompany: company !== null,
      hasEmployee: employee !== null,
      modelApproved
    });
    if (step === 'modelo') void loadRecommendation();
  }

  // Visto só em etapa feita de verdade: etapa pulada não ganha visto.
  function isStepDone(id: FirstUseStep): boolean {
    switch (id) {
      case 'chave':
        return hasKey;
      case 'organizacao':
        return company !== null;
      case 'funcionario':
        return employee !== null;
      case 'modelo':
        return modelApproved;
      case 'pronto':
        return false;
    }
  }

  function finish(prefill?: string) {
    if (!preview) writeFirstUseMarker(window.localStorage, 'concluido');
    onDone(prefill);
  }

  function goChat() {
    finish(hasKey ? 'Olá, Tina! Acabei de configurar tudo. Por onde a gente começa?' : undefined);
  }

  async function createCompany(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !orgName.trim()) return;
    busy = true;
    error = '';
    try {
      company = await invoke<Company>('create_company', {
        request: { name: orgName.trim(), kind: orgKind }
      });
      step = 'funcionario';
    } catch (cause) {
      error = `Não consegui criar a organização: ${String(cause)}`;
    } finally {
      busy = false;
    }
  }

  async function createEmployee(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !company || !employeeName.trim() || !employeeRole.trim()) return;
    busy = true;
    error = '';
    try {
      // Funcionário precisa de cargo, cargo precisa de departamento:
      // reaproveita o que existir e cria só o que falta, sem duplicar
      // se a pessoa tentar de novo depois de uma falha no meio.
      const departments = await invoke<Department[]>('list_departments', {
        companyId: company.id
      });
      let department =
        departments.find((item) => item.code === 'GERAL') ?? departments[0] ?? null;
      if (!department) {
        department = await invoke<Department>('create_department', {
          request: {
            company_id: company.id,
            code: 'GERAL',
            name: 'Geral',
            description: null
          }
        });
      }
      const positions = await invoke<Position[]>('list_positions', {
        departmentId: department.id
      });
      let position =
        positions.find(
          (item) => item.name.trim().toLowerCase() === employeeRole.trim().toLowerCase()
        ) ?? null;
      if (!position) {
        position = await invoke<Position>('create_position', {
          request: {
            department_id: department.id,
            name: employeeRole.trim(),
            level: 1,
            authority_level: 1,
            description: null
          }
        });
      }
      const created = await invoke<{ id: string; name: string }>('create_employee', {
        request: {
          position_id: position.id,
          name: employeeName.trim(),
          responsibilities: employeeDuties.trim() || null,
          supervisor_id: null
        }
      });
      employee = {
        id: created.id,
        name: created.name,
        companyId: company.id,
        departmentId: department.id,
        positionId: position.id
      };
      step = 'modelo';
      void loadRecommendation();
    } catch (cause) {
      error = `Não consegui criar o funcionário: ${String(cause)}`;
    } finally {
      busy = false;
    }
  }

  async function loadRecommendation() {
    if (!employee || recommendationLoading) return;
    recommendationLoading = true;
    recommendationError = '';
    try {
      recommendation = await invoke<Recommendation>('chat_recommend_agent_model', {
        employeeId: employee.id
      });
    } catch (cause) {
      recommendationError = `Não consegui pedir a recomendação agora: ${String(cause)}`;
    } finally {
      recommendationLoading = false;
    }
  }

  async function approveModel() {
    if (busy || !employee || !recommendation) return;
    busy = true;
    error = '';
    try {
      await invoke('chat_approve_agent_model', {
        employeeId: employee.id,
        companyId: recommendation.company_id,
        departmentId: recommendation.department_id,
        positionId: recommendation.position_id,
        nvidiaModelId: recommendation.recommended_model_id,
        justification: recommendation.justification
      });
      modelApproved = true;
      step = 'pronto';
    } catch (cause) {
      error = `Não consegui aprovar o modelo: ${String(cause)}`;
    } finally {
      busy = false;
    }
  }
</script>

{#if checking}
  <main class="guide" aria-label="Preparando a Tina">
    <div class="panel checking">
      <img class="mascot" src="/tina.png" alt="" aria-hidden="true" />
      <p role="status">Um instante, conferindo o que já está pronto…</p>
    </div>
  </main>
{:else}
  <main class="guide" aria-label="Primeiro uso guiado">
    <div class="panel">
      <header>
        <img class="mascot" src="/tina.png" alt="" aria-hidden="true" />
        <h1>{ownerName ? `Oi, ${ownerName}. Vamos deixar a Tina pronta` : 'Vamos deixar a Tina pronta'}</h1>
        <p class="intro">
          São poucos passos e você pode pular o que quiser fazer depois. Se fechar o app no
          meio, a gente continua de onde parou.
        </p>
        <ol class="steps" aria-label="Etapas">
          {#each FIRST_USE_STEPS as item, index (item.id)}
            <li
              class:done={isStepDone(item.id)}
              class:current={index === stepIndex}
              aria-current={index === stepIndex ? 'step' : undefined}
            >
              <span class="step-dot" aria-hidden="true">
                {#if isStepDone(item.id)}
                  <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12.5 9.5 18 20 6.5" /></svg>
                {:else}
                  {index + 1}
                {/if}
              </span>
              <span class="step-label">{item.label}</span>
            </li>
          {/each}
        </ol>
      </header>

      {#if step === 'chave'}
        <section aria-label="Chave da NVIDIA" use:trackStepScroll class:has-more-below={hasMoreContentBelow}>
        {#if hasMoreContentBelow}<span class="sr-only" role="status">Há mais conteúdo abaixo nesta etapa. Role o conteúdo para ver o restante.</span>{/if}
          <h2>Primeiro, a chave que faz a Tina conversar</h2>
          <p>
            A Tina usa os modelos da NVIDIA para responder. Cole a sua chave, salve e teste a
            conexão. Sem chave ela não conversa, mas você pode salvar depois em Ajustes, em
            Chave NVIDIA e modelos.
          </p>
          <NvidiaKeySettings
            previewStatus={preview ? 'missing' : undefined}
            onChanged={(configured) => {
              hasKey = configured;
              onKeyChanged?.(configured);
            }}
          />
          {#if !hasKey}
            <p class="hint">O botão Continuar libera depois que a chave estiver salva.</p>
          {/if}
          <div class="actions main-actions">
            <button
              class="primary"
              type="button"
              disabled={!hasKey || busy}
              onclick={leaveKeyStep}
            >
              Continuar
            </button>
            <button class="ghost" type="button" disabled={busy} onclick={leaveKeyStep}>
              Pular por agora
            </button>
          </div>
        </section>
      {:else if step === 'organizacao'}
        <section aria-label="Sua organização" use:trackStepScroll class:has-more-below={hasMoreContentBelow}>
        {#if hasMoreContentBelow}<span class="sr-only" role="status">Há mais conteúdo abaixo nesta etapa. Role o conteúdo para ver o restante.</span>{/if}
          <h2>Agora, a sua organização</h2>
          <p>
            É onde a Tina guarda departamentos e funcionários. Pode ser a sua vida pessoal ou
            a sua empresa, e você cria outras depois na tela Organizações.
          </p>
          <form id="primeiro-uso-organizacao" onsubmit={createCompany}>
            <fieldset>
              <legend>É para quê?</legend>
              <label class="choice">
                <input type="radio" bind:group={orgKind} value="personal" disabled={busy} />
                Minha vida pessoal
              </label>
              <label class="choice">
                <input type="radio" bind:group={orgKind} value="business" disabled={busy} />
                Minha empresa
              </label>
            </fieldset>
            <label class="field">
              Nome
              <input
                bind:value={orgName}
                maxlength="160"
                required
                disabled={busy}
                placeholder={orgKind === 'personal' ? 'Ex.: Pessoal' : 'Ex.: Nome da empresa'}
              />
            </label>
            {#if error}<p class="error" role="alert">{error}</p>{/if}
          </form>
          <!-- A barra fica fora do form (botão ligado por form=): sticky
               dentro do form fica preso ao bloco dele, mais alto que a
               seção rolável, e os botões nasciam abaixo da dobra em
               janela estreita e baixa. Fora, fixa no rodapé da seção
               como nas etapas sem formulário. -->
          <div class="actions main-actions">
            <button
              class="primary"
              type="submit"
              form="primeiro-uso-organizacao"
              disabled={busy || !orgName.trim()}
            >
              {busy ? 'Criando…' : 'Criar e continuar'}
            </button>
            <button class="ghost" type="button" disabled={busy} onclick={() => (step = 'pronto')}>
              Pular por agora
            </button>
          </div>
        </section>
      {:else if step === 'funcionario'}
        <section aria-label="Primeiro funcionário" use:trackStepScroll class:has-more-below={hasMoreContentBelow}>
        {#if hasMoreContentBelow}<span class="sr-only" role="status">Há mais conteúdo abaixo nesta etapa. Role o conteúdo para ver o restante.</span>{/if}
          <h2>Seu primeiro funcionário</h2>
          <p>
            Funcionário é um ajudante de IA com nome e função dentro de
            {company ? ` ${company.name}` : ' da sua organização'}. Ele entra no departamento
            Geral ou, se a organização já tiver outro departamento, no primeiro que existir.
            Você organiza a estrutura depois, com calma.
          </p>
          <form id="primeiro-uso-funcionario" onsubmit={createEmployee}>
            <label class="field">
              Nome dele
              <input bind:value={employeeName} maxlength="160" required disabled={busy} placeholder="Ex.: Lia" />
            </label>
            <label class="field">
              Função
              <input bind:value={employeeRole} maxlength="160" required disabled={busy} placeholder="Ex.: Atendimento" />
            </label>
            <label class="field">
              O que ele faz <span class="optional">(se quiser, pode deixar vazio)</span>
              <textarea
                bind:value={employeeDuties}
                maxlength="1000"
                rows="3"
                disabled={busy}
                placeholder="Ex.: Responder dúvidas de clientes e organizar a agenda da semana."
              ></textarea>
            </label>
            {#if error}<p class="error" role="alert">{error}</p>{/if}
          </form>
          <!-- Barra fora do form, como na etapa da organização: botão
               de enviar ligado por form= e barra fixa no rodapé da
               seção rolável, visível já no topo em janela estreita. -->
          <div class="actions main-actions">
            <button
              class="primary"
              type="submit"
              form="primeiro-uso-funcionario"
              disabled={busy || !employeeName.trim() || !employeeRole.trim()}
            >
              {busy ? 'Criando…' : 'Criar funcionário'}
            </button>
            <button class="ghost" type="button" disabled={busy} onclick={() => (step = 'pronto')}>
              Pular por agora
            </button>
          </div>
        </section>
      {:else if step === 'modelo'}
        <section aria-label="Modelo do funcionário" use:trackStepScroll class:has-more-below={hasMoreContentBelow}>
        {#if hasMoreContentBelow}<span class="sr-only" role="status">Há mais conteúdo abaixo nesta etapa. Role o conteúdo para ver o restante.</span>{/if}
          <h2>Qual modelo {employee?.name ?? 'ele'} vai usar</h2>
          <p>
            Cada funcionário só trabalha com um modelo que você aprova. A Tina recomenda um a
            partir da função dele, e nada fica aprovado sem você confirmar.
          </p>
          {#if recommendationLoading}
            <p role="status">Pedindo a recomendação…</p>
          {:else if recommendation}
            <div class="recommendation">
              <p>Modelo recomendado: <strong>{recommendation.recommended_model_id}</strong></p>
              <p>{recommendation.justification}</p>
            </div>
          {:else if recommendationError}
            <p class="error" role="alert">{recommendationError}</p>
            <div class="actions">
              <button class="secondary" type="button" disabled={busy} onclick={() => void loadRecommendation()}>
                Tentar de novo
              </button>
            </div>
          {/if}
          {#if error}<p class="error" role="alert">{error}</p>{/if}
          <p class="hint">
            Se deixar para depois, você aprova na tela Pessoal, abrindo o funcionário.
          </p>
          <div class="actions main-actions">
            <button
              class="primary"
              type="button"
              disabled={busy || !recommendation}
              onclick={() => void approveModel()}
            >
              {busy ? 'Aprovando…' : 'Aprovar este modelo'}
            </button>
            <button class="ghost" type="button" disabled={busy} onclick={() => (step = 'pronto')}>
              Aprovar depois
            </button>
          </div>
        </section>
      {:else}
        <section aria-label="Tudo pronto" use:trackStepScroll class:has-more-below={hasMoreContentBelow}>
        {#if hasMoreContentBelow}<span class="sr-only" role="status">Há mais conteúdo abaixo nesta etapa. Role o conteúdo para ver o restante.</span>{/if}
          <h2>Pronto, a Tina está de pé</h2>
          <ul class="summary">
            {#each summary as line (line)}
              <li>{line}</li>
            {/each}
          </ul>
          <p>
            {#if hasKey}
              Agora é só conversar. Pode pedir para organizar a semana, montar a equipe ou
              explicar qualquer tela.
            {:else}
              Você já pode olhar o app por dentro. Para a Tina responder no chat, salve a chave
              da NVIDIA em Ajustes, em Chave NVIDIA e modelos.
            {/if}
          </p>
          <div class="actions main-actions">
            <button class="primary" type="button" onclick={goChat}>Conversar com a Tina</button>
          </div>
        </section>
      {/if}

      {#if step !== 'pronto'}
        <footer>
          <button class="ghost small" type="button" disabled={busy} onclick={() => finish()}>
            Ir direto para o chat
          </button>
        </footer>
      {/if}
    </div>
  </main>
{/if}

<style>
  /* O painel cabe na janela: quem rola é o conteúdo da etapa, e as
     ações ficam fixas no rodapé do cartão, sempre visíveis. */
  .guide {
    height: 100dvh;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    place-items: center;
    padding: 1rem;
  }
  .panel {
    width: min(44rem, 100%);
    min-width: 0;
    min-height: 0;
    max-height: 100%;
    display: flex;
    flex-direction: column;
    gap: 1rem;
    background: var(--tina-surface);
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg);
    box-shadow: var(--tina-shadow-card);
    padding: 1.5rem 2rem;
  }
  .panel.checking {
    align-items: center;
    text-align: center;
    color: var(--tina-text-muted);
  }
  header {
    flex: none;
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 0.6rem;
  }
  .mascot {
    width: 4.5rem;
    height: 4.5rem;
    object-fit: contain;
  }
  @media (prefers-reduced-motion: no-preference) {
    .mascot {
      animation: float 3.2s ease-in-out infinite;
    }
    @keyframes float {
      0%,
      100% {
        transform: translateY(0);
      }
      50% {
        transform: translateY(-0.45rem);
      }
    }
  }
  h1 {
    margin: 0;
    font-size: 1.6rem;
    color: var(--tina-title);
  }
  .intro {
    margin: 0;
    color: var(--tina-text-muted);
    line-height: 1.6;
    max-width: 34rem;
  }
  .steps {
    list-style: none;
    margin: 0.8rem 0 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 0.4rem 1rem;
  }
  .steps li {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    color: var(--tina-text-soft);
    font-size: 0.85rem;
    font-weight: 600;
  }
  .steps li.current {
    color: var(--tina-pink-deep);
  }
  .steps li.done {
    color: var(--tina-text-muted);
  }
  .step-dot {
    display: grid;
    place-items: center;
    width: 1.4rem;
    height: 1.4rem;
    border-radius: 50%;
    border: 1px solid var(--tina-border-strong);
    background: var(--tina-surface-tint);
    font-size: 0.75rem;
  }
  .steps li.current .step-dot {
    background: var(--tina-gradient-button);
    border-color: transparent;
    color: var(--tina-text-on-pink);
  }
  .steps li.done .step-dot {
    background: var(--tina-surface-pink);
    color: var(--tina-pink-deep);
  }
  section {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 1rem;
    min-width: 0;
    padding-inline: 0.25rem;
  }
  section :global(.card) {
    min-width: 0;
  }
  /* Filhos da etapa não encolhem: quem sobra rola dentro da seção. */
  section > :global(*) {
    flex: none;
  }
  h2 {
    margin: 0;
    font-size: 1.2rem;
    color: var(--tina-title);
  }
  section p {
    margin: 0;
    line-height: 1.6;
    color: var(--tina-text);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }
  fieldset {
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    padding: 0.9rem 1rem;
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem 1.4rem;
    margin: 0;
  }
  legend {
    font-weight: 600;
    padding: 0 0.3rem;
  }
  .choice {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    cursor: pointer;
  }
  .choice input {
    accent-color: var(--tina-pink);
    width: 1.05rem;
    height: 1.05rem;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    font-weight: 600;
    font-size: 0.92rem;
  }
  .optional {
    font-weight: 400;
    color: var(--tina-text-muted);
  }
  .field input,
  .field textarea {
    font: inherit;
    font-weight: 400;
    padding: 0.8rem 0.9rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    color: var(--tina-text);
  }
  .field input:focus,
  .field textarea:focus {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }
  .recommendation {
    background: var(--tina-surface-tint);
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    padding: 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .recommendation strong {
    color: var(--tina-pink-deep);
    word-break: break-all;
  }
  .summary {
    margin: 0;
    padding-left: 1.2rem;
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    line-height: 1.6;
  }
  .actions {
    position: sticky;
    bottom: 0;
    z-index: 1;
    margin-top: auto;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
    background: var(--tina-surface);
    border-top: 1px solid var(--tina-border);
    padding-block: 0.8rem 0.25rem;
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
  /* Affordance de rolagem: gradiente esmaecendo o conteúdo cortado
     atrás da barra fixa e selo com texto (não depende só de cor).
     Some ao chegar ao fim; sem animação para quem pede menos movimento. */
  .main-actions::before {
    position: absolute;
    pointer-events: none;
    opacity: 0;
    visibility: hidden;
  }
  @media (prefers-reduced-motion: no-preference) {
    .main-actions::before {
      transition:
        opacity 0.18s ease,
        visibility 0.18s ease;
    }
  }
  .main-actions::before {
    content: '';
    left: 0;
    right: 0;
    bottom: 100%;
    height: 2.75rem;
    background: linear-gradient(to bottom, transparent, var(--tina-surface));
  }
  /* O selo é item do fluxo da barra (não absoluto): fica à direita
     dos botões e, em largura estreita, quebra para a própria linha
     em vez de sobrepor botão ou texto das ações. Sem conteúdo
     abaixo ele sai do fluxo e a barra volta à altura normal. */
  .main-actions::after {
    content: 'Role para ver o restante \2193';
    display: none;
    pointer-events: none;
    flex: 0 1 auto;
    margin-left: auto;
    max-width: 100%;
    text-align: center;
    background: var(--tina-surface-pink);
    color: var(--tina-pink-deep);
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-pill);
    box-shadow: var(--tina-shadow-card);
    padding: 0.28rem 0.8rem;
    font-size: 0.8rem;
    font-weight: 700;
  }
  section.has-more-below .main-actions::before {
    opacity: 1;
    visibility: visible;
  }
  section.has-more-below .main-actions::after {
    display: block;
  }
  .primary,
  .secondary,
  .ghost {
    font: inherit;
    font-weight: 700;
    border-radius: var(--tina-radius-pill);
    padding: 0.75rem 1.4rem;
    cursor: pointer;
  }
  .primary {
    border: 1px solid transparent;
    background: var(--tina-gradient-button);
    color: var(--tina-text-on-pink);
    box-shadow: var(--tina-shadow-button);
  }
  .secondary {
    border: 1px solid var(--tina-border-strong);
    background: var(--tina-surface);
    color: var(--tina-text);
  }
  .ghost {
    border: 0;
    background: transparent;
    color: var(--tina-pink-deep);
    font-weight: 600;
  }
  .ghost.small {
    font-size: 0.88rem;
    padding: 0.4rem 0.6rem;
  }
  .primary:disabled,
  .secondary:disabled,
  .ghost:disabled {
    opacity: 0.55;
    cursor: not-allowed;
    box-shadow: none;
  }
  .primary:focus-visible,
  .secondary:focus-visible,
  .ghost:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }
  .hint {
    color: var(--tina-text-muted);
    font-size: 0.88rem;
  }
  .error {
    color: var(--tina-pink-deep);
    font-weight: 600;
  }
  footer {
    flex: none;
    display: flex;
    justify-content: center;
    border-top: 1px solid var(--tina-border);
    padding-top: 0.8rem;
  }
  @media (max-width: 640px) {
    .guide {
      padding: 0;
    }
    .panel {
      border: 0;
      border-radius: 0;
      box-shadow: none;
      height: 100%;
      padding: 1.1rem 1.1rem 1rem;
    }
    .step-label {
      display: none;
    }
    .steps li.current .step-label {
      display: inline;
    }
    .mascot {
      width: 3.5rem;
      height: 3.5rem;
    }
    h1 {
      font-size: 1.35rem;
    }
  }
  /* Janela estreita E baixa (ex.: 320x640): cabeçalho alto e barra em
     três linhas deixavam só uma faixa de conteúdo visível acima da
     barra. Compacta cabeçalho, espaçamentos e barra para a etapa
     ganhar altura útil, sem mudar a estrutura: a barra continua fixa
     no rodapé da seção já no topo, o selo segue item do fluxo na
     própria linha e o gradiente continua esmaecendo o corte. */
  @media (max-width: 640px) and (max-height: 760px) {
    .panel {
      gap: 0.55rem;
      padding: 0.7rem 0.9rem 0.6rem;
    }
    header {
      gap: 0.3rem;
    }
    .mascot {
      width: 2.4rem;
      height: 2.4rem;
    }
    h1 {
      font-size: 1.12rem;
      line-height: 1.25;
    }
    .intro {
      font-size: 0.86rem;
      line-height: 1.4;
    }
    .steps {
      margin-top: 0.25rem;
      gap: 0.3rem 0.55rem;
    }
    .steps li {
      gap: 0.3rem;
      font-size: 0.78rem;
    }
    .step-dot {
      width: 1.15rem;
      height: 1.15rem;
      font-size: 0.68rem;
    }
    section {
      gap: 0.65rem;
    }
    h2 {
      font-size: 1.05rem;
    }
    section p {
      line-height: 1.45;
    }
    form {
      gap: 0.65rem;
    }
    fieldset {
      padding: 0.6rem 0.75rem;
      gap: 0.45rem 1rem;
    }
    .field {
      gap: 0.3rem;
    }
    .field input,
    .field textarea {
      padding: 0.55rem 0.7rem;
    }
    .recommendation {
      padding: 0.7rem;
    }
    .actions {
      gap: 0.4rem;
      padding-block: 0.5rem 0.15rem;
    }
    .primary,
    .secondary,
    .ghost {
      padding: 0.55rem 1rem;
    }
    .main-actions::before {
      height: 1.75rem;
    }
    .main-actions::after {
      padding: 0.18rem 0.6rem;
      font-size: 0.74rem;
    }
    footer {
      padding-top: 0.35rem;
    }
    .ghost.small {
      padding: 0.25rem 0.5rem;
    }
  }
</style>
