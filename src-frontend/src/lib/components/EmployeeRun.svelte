<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  import {
    classifyReviewReturn,
    deliveredReviewContent,
    employeeExecutionReview,
    executionReviewState,
    type ExecutionReviewState
  } from '$lib/supervision';
  import { listSkillLibrary, type SkillLibraryEntry } from '$lib/skills';
  import Card from './Card.svelte';
  import Badge from './Badge.svelte';
  import Button from './Button.svelte';
  let {
    employeeId,
    companyId,
    departmentId,
    positionId
  }: { employeeId: string; companyId: string; departmentId: string; positionId: string } = $props();
  type Result = { answer: string; model: string; tool: string | null; inference_ms: number; skills?: { skill_id: string; version: number }[]; skills_truncated?: boolean; skills_total?: number; memories?: { memory_id: string; version: number; category: string }[]; memories_truncated?: boolean; memories_total?: number };
  type RunOutcome =
    | { status: 'delivered'; run: Result }
    | { status: 'awaitingReview'; reviewId: string };
  const MEMORY_CATEGORY_LABELS: Record<string, string> = { preference: 'Preferência', procedure: 'Procedimento', project: 'Projeto', client: 'Cliente', skill: 'Habilidade', context: 'Contexto' };
  function memoryLabel(memory: { memory_id: string; version: number; category: string }) {
    return `${MEMORY_CATEGORY_LABELS[memory.category] ?? memory.category} (versão ${memory.version})`;
  }
  type Assignment = { skill_id: string; name: string; version: number };
  type Profile = { nvidia_model_id: string; revision: number };
  type Recommendation = {
    employee_id: string;
    company_id: string;
    department_id: string;
    position_id: string;
    recommended_model_id: string;
    tier: string;
    justification: string;
    signals_used: string[];
    alternatives: { nvidia_model_id: string; reason: string }[];
    uncertain: boolean;
  };
  const TIER_LABELS: Record<string, string> = {
    visao: 'Visão',
    'raciocinio-complexo': 'Raciocínio complexo',
    leve: 'Leve e rápido',
    'operacional-padrao': 'Operacional padrão'
  };
  function tierLabel(tier: string) {
    return TIER_LABELS[tier] ?? tier;
  }
  let task = $state('');
  let requireReview = $state(false);
  // Competência declarada da tarefa (#22): habilidades da empresa
  // com versão publicada que o proprietário declara como
  // requeridas; o backend confere o vínculo vigente do funcionário
  // antes da inferência e, faltando alguma, recusa a execução e
  // registra o reporte ao supervisor. Sem marcação, nada muda.
  let requiredSkills = $state<SkillLibraryEntry[]>([]);
  let requiredSkillIds = $state<string[]>([]);
  async function loadRequiredSkills(company: string) {
    try {
      const library = await listSkillLibrary();
      const published = library.filter(
        (entry) => entry.company_id === company && entry.status === 'published'
      );
      requiredSkills = [...new Map(published.map((entry) => [entry.skill_id, entry])).values()];
    } catch { requiredSkills = []; }
  }
  function toggleRequiredSkill(skillId: string, checked: boolean) {
    requiredSkillIds = checked
      ? [...requiredSkillIds, skillId]
      : requiredSkillIds.filter((id) => id !== skillId);
  }
  let awaitingReview = $state(false);
  // Revisão aguardando decisão: a tela de origem acompanha o
  // desfecho e mostra a resposta aprovada aqui mesmo (issue #160,
  // item UX), sem exigir voltar à supervisão para ler o resultado.
  let pendingReviewId = $state('');
  let reviewCheckBusy = $state(false);
  let reviewReturn = $state('');
  let result = $state<Result | null>(null);
  let busy = $state(false);
  let error = $state('');
  let generation = 0;
  let modelId = $state('');
  let justification = $state('');
  let approval = $state<Profile | null>(null);
  let approving = $state(false);
  let approvalError = $state('');
  let recommendation = $state<Recommendation | null>(null);
  let recommending = $state(false);
  let recommendationError = $state('');
  // Escopo resolvido pelo backend junto com a recomendação; quando o
  // proprietário usa a recomendação, a aprovação usa este escopo fresco.
  let approvalScope = $state<{ companyId: string; departmentId: string; positionId: string } | null>(null);
  // Nomes das habilidades aplicadas, resolvidos pela biblioteca do
  // funcionário (o resultado da execução só carrega id + versão).
  let skillNames = $state<Record<string, string>>({});
  function skillLabel(skill: { skill_id: string; version: number }) {
    const name = skillNames[skill.skill_id];
    return name ? `${name} (versão ${skill.version})` : `versão ${skill.version}`;
  }
  async function loadSkillNames(id: string) {
    try {
      const assignments = await invoke<Assignment[]>('list_employee_skills', { employeeId: id });
      skillNames = Object.fromEntries(assignments.map((item) => [item.skill_id, item.name]));
    } catch { skillNames = {}; }
  }
  $effect(() => {
    const id = employeeId;
    if (id) {
      generation++;
      task = '';
      requireReview = false;
      requiredSkillIds = [];
      requiredSkills = [];
      if (companyId) void loadRequiredSkills(companyId);
      awaitingReview = false;
      pendingReviewId = '';
      reviewCheckBusy = false;
      reviewReturn = '';
      result = null;
      error = '';
      approval = null;
      approvalError = '';
      recommendation = null;
      recommendationError = '';
      approvalScope = null;
    }
    return () => { generation++; };
  });
  async function run() {
    if (busy || !task.trim()) return;
    const current = generation;
    const id = employeeId;
    busy = true; error = ''; result = null; awaitingReview = false; pendingReviewId = ''; reviewReturn = '';
    try {
      const response = await invoke<RunOutcome>('run_employee', { employeeId: id, task, requireReview, requiredSkillIds });
      if (current === generation) {
        if (response.status === 'awaitingReview') {
          awaitingReview = true;
          pendingReviewId = response.reviewId;
        } else {
          result = response.run;
          if (response.run.skills?.length) await loadSkillNames(id);
        }
      }
    } catch (cause) { if (current === generation) error = String(cause); }
    finally { if (current === generation) busy = false; }
  }
  // Retorno da revisão à tela de origem (issue #160, item UX): a
  // decisão acontece na supervisão; aqui a resposta aprovada é
  // mostrada no mesmo formato de uma execução entregue. Recusa e
  // encerramento pelo sistema nunca mostram o conteúdo retido.
  async function checkReview() {
    if (reviewCheckBusy || !pendingReviewId) return;
    const current = generation;
    const id = employeeId;
    const reviewId = pendingReviewId;
    reviewCheckBusy = true; reviewReturn = '';
    let activeReviewId: string | null = null;
    let activeLookupFailed = false;
    try {
      const active = await employeeExecutionReview(id);
      activeReviewId = active?.reviewId ?? null;
    } catch { activeLookupFailed = true; }
    let delivered: unknown = null;
    let deliveredLookupFailed = false;
    if (!activeLookupFailed && activeReviewId !== reviewId) {
      try {
        delivered = await deliveredReviewContent(reviewId);
      } catch { deliveredLookupFailed = true; }
    }
    // Sem entrega legível, o estado vigente distingue o desfecho:
    // só `rejected` confirmado vira encerramento sem entrega;
    // falha transitória com revisão aprovada mantém a verificação
    // disponível em vez de afirmar um encerramento falso.
    let decisionState: ExecutionReviewState | null = null;
    let decisionStateLookupFailed = false;
    if (deliveredLookupFailed) {
      try {
        decisionState = await executionReviewState(reviewId);
      } catch { decisionStateLookupFailed = true; }
    }
    if (current !== generation) return;
    const state = classifyReviewReturn({
      activeReviewId,
      activeLookupFailed,
      pendingReviewId: reviewId,
      deliveredContent: delivered,
      deliveredLookupFailed,
      decisionState,
      decisionStateLookupFailed
    });
    if (state === 'approved') {
      const run = delivered as Result;
      result = run;
      awaitingReview = false;
      pendingReviewId = '';
      reviewReturn = 'Revisão aprovada: o resultado foi entregue e aparece abaixo.';
      if (run.skills?.length) await loadSkillNames(id);
    } else if (state === 'pending') {
      reviewReturn = 'A revisão continua aguardando a decisão na tela de supervisão.';
    } else if (state === 'blocked') {
      reviewReturn = 'Não foi possível conferir a revisão agora. Verifique o resultado na tela de supervisão.';
    } else {
      awaitingReview = false;
      pendingReviewId = '';
      reviewReturn = 'A revisão foi encerrada sem entrega: o resultado retido não foi aprovado.';
    }
    reviewCheckBusy = false;
  }
  async function requestRecommendation() {
    if (recommending || !employeeId) return;
    const current = generation;
    recommending = true; recommendationError = '';
    try {
      // O backend resolve escopo e sinais a partir do funcionário; a
      // recomendação é só uma sugestão e não aprova nada.
      const response = await invoke<Recommendation>('chat_recommend_agent_model', { employeeId });
      if (current === generation) recommendation = response;
    } catch (cause) {
      if (current === generation) recommendationError = `Não foi possível obter a recomendação: ${String(cause)}`;
    } finally { if (current === generation) recommending = false; }
  }
  function useRecommendation() {
    if (!recommendation) return;
    // Pré-preenche o fluxo de aprovação existente; o proprietário pode
    // trocar o modelo e editar a justificativa antes de aprovar.
    modelId = recommendation.recommended_model_id;
    justification = 'Recomendação da Tina aceita para este cargo após revisar os sinais.';
    approvalScope = {
      companyId: recommendation.company_id,
      departmentId: recommendation.department_id,
      positionId: recommendation.position_id
    };
  }
  async function approveModel() {
    const scope = approvalScope ?? { companyId, departmentId, positionId };
    const ready = employeeId && scope.companyId && scope.departmentId && scope.positionId
      && modelId.trim() && justification.trim();
    if (approving || !ready) return;
    const current = generation;
    approving = true; approvalError = '';
    try {
      // Instalação, sessão e proprietário são resolvidos no backend. O IPC
      // envia apenas a hierarquia observada, o modelo e a justificativa.
      const response = await invoke<Profile>('chat_approve_agent_model', {
        employeeId,
        companyId: scope.companyId,
        departmentId: scope.departmentId,
        positionId: scope.positionId,
        nvidiaModelId: modelId.trim(),
        justification: justification.trim()
      });
      if (current === generation) {
        approval = response;
        modelId = '';
        justification = '';
        approvalScope = null;
      }
    } catch (cause) {
      if (current === generation) approvalError = `Não foi possível aprovar o modelo: ${String(cause)}`;
    } finally { if (current === generation) approving = false; }
  }
</script>
<section aria-label="Aprovação do modelo NVIDIA">
  <h3>Aprovar modelo executável</h3>
  <p>A execução usa somente o perfil NVIDIA aprovado para este funcionário no contexto autenticado. O modelo legado cadastrado no funcionário nunca é usado para executar tarefas.</p>
  <Card title="Recomendação da Tina">
    {#snippet badge()}
      {#if recommendation}<Badge tone={recommendation.uncertain ? 'default' : 'ok'}>{recommendation.uncertain ? 'Com incerteza' : tierLabel(recommendation.tier)}</Badge>{/if}
    {/snippet}
    <p>A Tina recomenda um modelo NVIDIA a partir do cargo, das responsabilidades e das ferramentas permitidas deste funcionário. A recomendação é só uma sugestão: nada é aprovado até você aprovar abaixo.</p>
    <Button variant="secondary" onclick={requestRecommendation} disabled={recommending || approving}>{recommending ? 'Recomendando…' : 'Pedir recomendação'}</Button>
    {#if recommendationError}<p role="alert">{recommendationError}</p>{/if}
    {#if recommendation}
      <p role="status">Modelo recomendado: <strong>{recommendation.recommended_model_id}</strong> ({tierLabel(recommendation.tier)}).</p>
      <p>{recommendation.justification}</p>
      <p>Sinais considerados:</p>
      <ul>
        {#each recommendation.signals_used as signal}<li>{signal}</li>{/each}
      </ul>
      <p>Por que não os demais modelos:</p>
      <ul>
        {#each recommendation.alternatives as alternative}<li>{alternative.nvidia_model_id}: {alternative.reason}</li>{/each}
      </ul>
      <Button onclick={useRecommendation} disabled={approving}>Usar modelo recomendado</Button>
    {/if}
  </Card>
  <label>Modelo NVIDIA<input bind:value={modelId} maxlength={200} disabled={approving} placeholder="ID do modelo NIM aprovado" /></label>
  <label>Justificativa<textarea bind:value={justification} maxlength={1000} disabled={approving} rows={2}></textarea></label>
  <button type="button" onclick={approveModel} disabled={approving || !modelId.trim() || !justification.trim()}>{approving ? 'Aprovando…' : 'Aprovar modelo'}</button>
  {#if approvalError}<p role="alert">{approvalError}</p>{/if}
  {#if approval}<p role="status">Modelo {approval.nvidia_model_id} aprovado para este funcionário (revisão {approval.revision}).</p>{/if}
</section>
<section aria-label="Execução experimental">
  <h3>Executar tarefa experimental</h3>
  <p>Utiliza exclusivamente o perfil NVIDIA aprovado no escopo autenticado; sem aprovação a execução é negada. Ainda não representa contratação validada. Ferramentas de leitura concedidas podem ser usadas no escopo do funcionário, sem escrita nem ações externas. A tarefa será enviada à NVIDIA.</p>
  <label>Instrução<textarea bind:value={task} maxlength={2000} disabled={busy} rows={4}></textarea></label>
  {#if requiredSkills.length}
    <fieldset class="required-skills">
      <legend>Habilidades requeridas pela tarefa (opcional)</legend>
      <p>Se o funcionário não tiver alguma das habilidades marcadas com vínculo vigente, a execução é recusada antes de começar e um reporte é registrado ao supervisor. Sem marcação, a execução segue como sempre.</p>
      {#each requiredSkills as skill (skill.skill_id)}
        <label class="review-toggle"><input type="checkbox" checked={requiredSkillIds.includes(skill.skill_id)} disabled={busy} onchange={(event) => toggleRequiredSkill(skill.skill_id, event.currentTarget.checked)} /> {skill.name} (versão {skill.version})</label>
      {/each}
    </fieldset>
  {/if}
  <label class="review-toggle"><input type="checkbox" bind:checked={requireReview} disabled={busy} /> Exigir revisão do responsável antes da entrega</label>
  <button type="button" onclick={run} disabled={busy || !task.trim()}>{busy ? 'Executando…' : 'Executar tarefa'}</button>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if awaitingReview}
    <p role="status">Resultado aguardando revisão: ele fica retido e só é entregue após a aprovação na tela de supervisão.</p>
    <button type="button" onclick={checkReview} disabled={reviewCheckBusy}>{reviewCheckBusy ? 'Conferindo…' : 'Verificar decisão da revisão'}</button>
  {/if}
  {#if reviewReturn}<p role="status">{reviewReturn}</p>{/if}
  {#if result}
    <p>Modelo: {result.model} — latência de inferência: {result.inference_ms} ms.</p>
    <p>Ferramenta executada: {result.tool ?? 'Nenhuma'}</p>
    <p>Habilidades aplicadas: {result.skills?.length ? result.skills.map(skillLabel).join(', ') : 'Nenhuma'}</p>
    {#if result.skills_truncated}<p role="status">Orientação truncada pelo limite de exibição: o modelo viu {result.skills?.length ?? 0} de {result.skills_total ?? 0} habilidades vigentes. As ferramentas requeridas de todas continuam sendo cobradas.</p>{/if}
    <p>Memórias utilizadas: {result.memories?.length ? result.memories.map(memoryLabel).join(', ') : 'Nenhuma'}</p>
    {#if result.memories_truncated}<p role="status">Memória truncada pelo limite de exibição: o modelo viu {result.memories?.length ?? 0} de {result.memories_total ?? 0} memórias vigentes. A revalidação cobre o conjunto completo.</p>{/if}
    <p class="answer">{result.answer}</p>
  {/if}
</section>
<style>
  label { display: grid; gap: .5rem; }
  .review-toggle { display: flex; align-items: center; gap: .5rem; }
  .required-skills { display: grid; gap: .5rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-sm); padding: .65rem; }
  textarea, input, button { font: inherit; color: inherit; background: var(--tina-surface); border: 1px solid var(--tina-border); padding: .65rem; border-radius: var(--tina-radius-sm); }
  .answer { white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
