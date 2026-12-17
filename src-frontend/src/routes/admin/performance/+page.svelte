<script lang="ts">
  import { onMount } from 'svelte';
  import Card from '$lib/components/Card.svelte';
  import Badge from '$lib/components/Badge.svelte';
  import Button from '$lib/components/Button.svelte';
  import Logo from '$lib/components/Logo.svelte';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import {
    EVIDENCE_KIND_LABELS,
    OUTCOME_LABELS,
    REVIEWER_LABELS,
    STATUS_LABELS,
    VERDICT_LABELS,
    addPerformanceCriterion,
    addPerformanceEvidence,
    completePerformanceReview,
    createPerformanceReview,
    generatePerformanceDraft,
    listEmployees,
    listPerformanceReviews,
    performanceOutcomeCounts,
    performanceReviewDetail,
    supersedePerformanceReview,
    type CriterionVerdict,
    type EvidenceKind,
    type OutcomeCounts,
    type PerformanceReview,
    type PerformanceReviewDetail,
    type ReviewOutcome
  } from '$lib/performance';

  type CriterionForm = { key: string; verdict: CriterionVerdict; justification: string };
  type EvidenceForm = {
    kind: EvidenceKind;
    ref: string;
    description: string;
    occurredAt: string;
  };

  let employees = $state<EmployeeDirectoryEntry[]>([]);
  let employeeId = $state('');
  let loadingEmployees = $state(true);

  let reviews = $state<PerformanceReview[]>([]);
  let counts = $state<OutcomeCounts | null>(null);
  let details = $state<Record<string, PerformanceReviewDetail>>({});
  let expanded = $state<Record<string, boolean>>({});
  let loading = $state(false);
  let loadingDetailId = $state('');
  let error = $state('');
  let notice = $state('');
  let busyId = $state('');

  let criterionForms = $state<Record<string, CriterionForm>>({});
  let evidenceForms = $state<Record<string, EvidenceForm>>({});

  let supersedeTargetId = $state('');
  let supersedeReason = $state('');
  let supersedeStart = $state('');
  let supersedeEnd = $state('');
  let supersedeOutcome = $state<ReviewOutcome>('success');
  let supersedeSummary = $state('');

  let formStart = $state('');
  let formEnd = $state('');
  let formOutcome = $state<ReviewOutcome>('success');
  let formSummary = $state('');

  let draftStart = $state('');
  let draftEnd = $state('');
  let generatingDraft = $state(false);

  // Erros de detalhe por avaliação: uma falha ao pré-carregar um
  // rascunho não derruba os demais (M5).
  let detailErrors = $state<Record<string, string>>({});
  let countsError = $state('');

  let epoch = 0;
  const chosen = $derived(employees.find((employee) => employee.id === employeeId));
  const drafts = $derived(reviews.filter((review) => review.status === 'draft'));
  const current = $derived(reviews.filter((review) => review.status === 'completed'));
  const history = $derived(reviews.filter((review) => review.status === 'superseded'));
  const formValid = $derived(
    formStart !== '' &&
      formEnd !== '' &&
      formEnd >= formStart &&
      formSummary.trim().length > 0
  );
  const supersedeValid = $derived(
    supersedeReason.trim().length > 0 &&
      supersedeStart !== '' &&
      supersedeEnd !== '' &&
      supersedeEnd >= supersedeStart &&
      supersedeSummary.trim().length > 0
  );
  const draftValid = $derived(
    draftStart !== '' && draftEnd !== '' && draftEnd >= draftStart
  );

  function formatDate(value: string | null): string {
    if (!value) return '';
    const date = new Date(value.replace(' ', 'T'));
    return Number.isNaN(date.getTime()) ? value : date.toLocaleString('pt-BR');
  }

  function formatDay(value: string): string {
    const [year, month, day] = value.split('-');
    return year && month && day ? `${day}/${month}/${year}` : value;
  }

  function formatOccurred(value: string | null): string {
    if (!value) return '';
    return value.includes('T') ? formatDate(value) : formatDay(value);
  }

  function friendlyError(cause: unknown): string {
    const message = cause instanceof Error ? cause.message : String(cause);
    return message.trim() || 'Algo deu errado. Tente novamente.';
  }

  function supersededVersion(review: PerformanceReview): number | null {
    return review.supersedesVersion;
  }

  function ensureForms(reviewId: string) {
    criterionForms[reviewId] ??= { key: '', verdict: 'met', justification: '' };
    evidenceForms[reviewId] ??= { kind: 'task', ref: '', description: '', occurredAt: '' };
  }

  function criterionValid(reviewId: string): boolean {
    const form = criterionForms[reviewId];
    return (
      !!form &&
      form.key.trim().length > 0 &&
      !/\s/.test(form.key.trim()) &&
      form.justification.trim().length > 0
    );
  }

  function evidenceValid(reviewId: string): boolean {
    const form = evidenceForms[reviewId];
    return !!form && form.ref.trim().length > 0 && form.description.trim().length > 0;
  }

  function canComplete(reviewId: string): boolean {
    const detail = details[reviewId];
    return !!detail && detail.evidence.length > 0 && detail.criteria.length > 0;
  }

  async function loadEmployees() {
    loadingEmployees = true;
    try {
      employees = await listEmployees();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      loadingEmployees = false;
    }
  }

  async function loadReviews(keepExpandedId = '') {
    const currentEpoch = ++epoch;
    reviews = [];
    counts = null;
    details = {};
    detailErrors = {};
    countsError = '';
    expanded = {};
    supersedeTargetId = '';
    if (!employeeId) return;
    loading = true;
    error = '';
    try {
      // Carregamentos independentes com allSettled: a falha das
      // métricas não esconde as avaliações, e vice-versa (M5).
      const [reviewsResult, countsResult] = await Promise.allSettled([
        listPerformanceReviews(employeeId),
        performanceOutcomeCounts(employeeId)
      ]);
      if (currentEpoch !== epoch) return;
      if (reviewsResult.status === 'rejected') {
        error = friendlyError(reviewsResult.reason);
        return;
      }
      const reviewRows = reviewsResult.value;
      reviews = reviewRows;
      if (countsResult.status === 'fulfilled') {
        counts = countsResult.value;
      } else {
        countsError = friendlyError(countsResult.reason);
      }
      for (const review of reviewRows) ensureForms(review.id);
      // Detalhes dos rascunhos já vêm carregados: o botão de concluir
      // depende de haver evidência e critério registrados. Cada
      // detalhe falha sozinho, com erro próprio e nova tentativa ao
      // expandir (M5) — um rascunho com problema não derruba os
      // demais.
      const draftRows = reviewRows.filter((review) => review.status === 'draft');
      const draftResults = await Promise.allSettled(
        draftRows.map((review) => performanceReviewDetail(employeeId, review.id))
      );
      if (currentEpoch !== epoch) return;
      draftResults.forEach((result, index) => {
        const reviewId = draftRows[index].id;
        if (result.status === 'fulfilled') {
          details[reviewId] = result.value;
        } else {
          detailErrors[reviewId] = friendlyError(result.reason);
        }
      });
      if (keepExpandedId) expanded[keepExpandedId] = true;
    } finally {
      if (currentEpoch === epoch) loading = false;
    }
  }

  async function loadDetail(review: PerformanceReview) {
    if (details[review.id]) return;
    const currentEpoch = epoch;
    loadingDetailId = review.id;
    try {
      const detail = await performanceReviewDetail(employeeId, review.id);
      if (currentEpoch !== epoch) return;
      details[review.id] = detail;
      delete detailErrors[review.id];
    } catch (cause) {
      if (currentEpoch === epoch) detailErrors[review.id] = friendlyError(cause);
    } finally {
      if (currentEpoch === epoch) loadingDetailId = '';
    }
  }

  async function toggleDetail(review: PerformanceReview) {
    if (expanded[review.id]) {
      expanded[review.id] = false;
      return;
    }
    expanded[review.id] = true;
    await loadDetail(review);
  }

  async function runAction(
    id: string,
    action: () => Promise<void>,
    success: string,
    keepExpandedId = ''
  ) {
    if (busyId) return;
    busyId = id;
    error = '';
    notice = '';
    try {
      await action();
      notice = success;
      await loadReviews(keepExpandedId);
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  function submitCriterion(review: PerformanceReview) {
    if (!criterionValid(review.id)) return;
    const form = criterionForms[review.id];
    void runAction(
      review.id,
      async () => {
        await addPerformanceCriterion(employeeId, review.id, {
          criterionKey: form.key.trim(),
          verdict: form.verdict,
          justification: form.justification.trim()
        });
        criterionForms[review.id] = { key: '', verdict: 'met', justification: '' };
      },
      'Critério registrado no rascunho.',
      review.id
    );
  }

  function submitEvidence(review: PerformanceReview) {
    if (!evidenceValid(review.id)) return;
    const form = evidenceForms[review.id];
    void runAction(
      review.id,
      async () => {
        await addPerformanceEvidence(employeeId, review.id, {
          evidenceKind: form.kind,
          evidenceRef: form.ref.trim(),
          description: form.description.trim(),
          occurredAt: form.occurredAt || null
        });
        evidenceForms[review.id] = { kind: 'task', ref: '', description: '', occurredAt: '' };
      },
      'Evidência registrada no rascunho.',
      review.id
    );
  }

  function completeReview(review: PerformanceReview) {
    void runAction(
      review.id,
      () => completePerformanceReview(employeeId, review.id).then(() => undefined),
      review.supersedesVersion !== null
        ? 'Correção concluída. A nova versão é a vigente e a anterior ficou no histórico.'
        : 'Avaliação concluída com a sua revisão. Ela já conta nas métricas verificáveis.'
    );
  }

  function submitTinaDraft() {
    if (!draftValid || generatingDraft || busyId) return;
    generatingDraft = true;
    busyId = 'tina-draft';
    error = '';
    notice = '';
    void (async () => {
      try {
        const summary = await generatePerformanceDraft(employeeId, draftStart, draftEnd);
        notice =
          `A Tina preparou um rascunho com ${summary.factsConsidered} fato(s) verificável(is) ` +
          `do período, ${summary.criteriaCount} critério(s) e ${summary.evidenceCount} evidência(s). ` +
          'Revise o rascunho abaixo e conclua com a sua revisão para ele virar registro.';
        await loadReviews(summary.reviewId);
      } catch (cause) {
        error = friendlyError(cause);
      } finally {
        generatingDraft = false;
        busyId = '';
      }
    })();
  }

  function startSupersede(review: PerformanceReview) {
    supersedeTargetId = review.id;
    supersedeReason = '';
    supersedeStart = review.periodStart;
    supersedeEnd = review.periodEnd;
    supersedeOutcome = review.outcome;
    supersedeSummary = review.summary;
    notice = '';
  }

  function cancelSupersede() {
    supersedeTargetId = '';
    supersedeReason = '';
  }

  function submitSupersede(review: PerformanceReview) {
    if (!supersedeValid || busyId) return;
    busyId = review.id;
    error = '';
    notice = '';
    void (async () => {
      try {
        const created = await supersedePerformanceReview(employeeId, review.id, {
          reason: supersedeReason.trim(),
          periodStart: supersedeStart,
          periodEnd: supersedeEnd,
          outcome: supersedeOutcome,
          summary: supersedeSummary.trim()
        });
        notice =
          'Correção registrada como rascunho. A versão atual continua vigente até você concluir a nova com evidências e critérios.';
        await loadReviews(created.id);
      } catch (cause) {
        error = friendlyError(cause);
      } finally {
        busyId = '';
      }
    })();
  }

  function submitReview() {
    if (!formValid || busyId) return;
    busyId = 'form';
    error = '';
    notice = '';
    void (async () => {
      try {
        const created = await createPerformanceReview(employeeId, {
          periodStart: formStart,
          periodEnd: formEnd,
          outcome: formOutcome,
          summary: formSummary.trim()
        });
        formSummary = '';
        notice =
          'Rascunho criado. Adicione evidências e critérios e conclua com a sua revisão para ele virar registro.';
        await loadReviews(created.id);
      } catch (cause) {
        error = friendlyError(cause);
      } finally {
        busyId = '';
      }
    })();
  }

  onMount(() => {
    void loadEmployees();
    return () => {
      epoch++;
    };
  });
</script>

{#snippet reviewHead(review: PerformanceReview)}
  <div class="entry-head">
    <Badge tone={review.outcome === 'legitimate_refusal' ? 'ok' : 'default'}>
      {OUTCOME_LABELS[review.outcome]}
    </Badge>
    <Badge tone={review.status === 'completed' ? 'ok' : 'default'}>
      {STATUS_LABELS[review.status]}
    </Badge>
    <Badge>Versão {review.version}</Badge>
  </div>
  <p class="meta">
    Período de {formatDay(review.periodStart)} a {formatDay(review.periodEnd)} · Avaliador:
    {REVIEWER_LABELS[review.reviewerType]} · registrada em {formatDate(review.createdAt)}
  </p>
  {#if supersededVersion(review) !== null}
    <p class="meta">
      Substitui a versão {supersededVersion(review)}
      {#if review.supersessionReason}· motivo: {review.supersessionReason}{/if}
    </p>
  {/if}
  {#if review.status === 'completed'}
    <p class="meta">Revisada e concluída por você em {formatDate(review.ownerReviewedAt)}.</p>
  {/if}
  {#if review.status === 'superseded'}
    <p class="meta">Substituída por uma versão mais nova concluída. Conteúdo preservado.</p>
  {/if}
{/snippet}

{#snippet reviewDetail(review: PerformanceReview)}
  {#if loadingDetailId === review.id && !details[review.id]}
    <p class="meta">Carregando detalhes…</p>
  {:else if detailErrors[review.id] && !details[review.id]}
    <p class="error" role="alert">
      Não foi possível carregar os detalhes desta avaliação: {detailErrors[review.id]}
    </p>
    <div class="actions">
      <Button variant="secondary" onclick={() => void loadDetail(review)} disabled={busyId !== ''}>
        Tentar novamente
      </Button>
    </div>
  {:else if details[review.id]}
    {@const detail = details[review.id]}
    <div class="detail-block">
      <h3>Critérios ({detail.criteria.length})</h3>
      {#if detail.criteria.length === 0}
        <p class="empty">Nenhum critério registrado ainda.</p>
      {:else}
        {#each detail.criteria as criterion (criterion.id)}
          <div class="detail-item">
            <p class="detail-title">
              <code>{criterion.criterionKey}</code>
              <Badge tone={criterion.verdict === 'met' ? 'ok' : 'default'}>
                {VERDICT_LABELS[criterion.verdict]}
              </Badge>
            </p>
            <p class="content">{criterion.justification}</p>
          </div>
        {/each}
      {/if}
    </div>
    <div class="detail-block">
      <h3>Evidências ({detail.evidence.length})</h3>
      {#if detail.evidence.length === 0}
        <p class="empty">Nenhuma evidência registrada ainda.</p>
      {:else}
        {#each detail.evidence as evidence (evidence.id)}
          <div class="detail-item">
            <p class="detail-title">
              <Badge>{EVIDENCE_KIND_LABELS[evidence.evidenceKind]}</Badge>
              <code>{evidence.evidenceRef}</code>
              {#if evidence.occurredAt}
                <span class="meta">· {formatOccurred(evidence.occurredAt)}</span>
              {/if}
            </p>
            <p class="content">{evidence.description}</p>
          </div>
        {/each}
      {/if}
    </div>
  {/if}
{/snippet}

<div class="page-head">
  <Logo size="3rem" />
  <div>
    <h1>Avaliações profissionais</h1>
    <p class="subtitle">
      Avaliações por período, lastreadas em evidências e critérios, com a sua revisão antes de
      valer.
    </p>
    <p class="back"><a href="/admin">← Voltar para a administração</a></p>
  </div>
</div>

<div class="stack">
  <Card title="Funcionário">
    <label for="performance-employee">Quem é o funcionário?</label>
    <select
      id="performance-employee"
      bind:value={employeeId}
      onchange={() => void loadReviews()}
      disabled={loadingEmployees}
    >
      <option value="">Selecione um funcionário</option>
      {#each employees as employee (employee.id)}
        <option value={employee.id}>
          {employee.name} — {employee.company} / {employee.department}{employee.active
            ? ''
            : ' (inativo)'}
        </option>
      {/each}
    </select>
    {#if loadingEmployees}
      <p class="meta">Carregando funcionários…</p>
    {:else if employees.length === 0}
      <p class="meta">Nenhum funcionário cadastrado ainda.</p>
    {/if}
  </Card>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}

  {#if chosen}
    <Card title="Métricas verificáveis">
      <p class="meta">
        Contagens das avaliações vigentes de {chosen.name}, derivadas só de registros concluídos
        com evidências. Não há nota numérica.
      </p>
      {#if loading}
        <p class="meta">Carregando…</p>
      {:else if countsError}
        <p class="error" role="alert">
          Não foi possível carregar as métricas: {countsError}
        </p>
      {:else if counts}
        <div class="metrics">
          <div class="metric">
            <span class="metric-value">{counts.success}</span>
            <span class="metric-label">{OUTCOME_LABELS.success}</span>
          </div>
          <div class="metric">
            <span class="metric-value">{counts.failure}</span>
            <span class="metric-label">{OUTCOME_LABELS.failure}</span>
          </div>
          <div class="metric">
            <span class="metric-value">{counts.rework}</span>
            <span class="metric-label">{OUTCOME_LABELS.rework}</span>
          </div>
          <div class="metric highlight">
            <span class="metric-value">{counts.legitimateRefusal}</span>
            <span class="metric-label">{OUTCOME_LABELS.legitimate_refusal}</span>
            <span class="metric-note">não conta como falha</span>
          </div>
          <div class="metric">
            <span class="metric-value">{counts.mixed}</span>
            <span class="metric-label">{OUTCOME_LABELS.mixed}</span>
          </div>
        </div>
        <p class="meta">
          Recusa legítima é o pedido fora de escopo, inseguro ou incompatível com as regras: ela
          é registrada à parte e nunca entra na contagem de falhas.
        </p>
      {/if}
    </Card>

    <Card title="Rascunhos">
      {#snippet badge()}
        <Badge tone={drafts.length > 0 ? 'ok' : 'default'}>{drafts.length}</Badge>
      {/snippet}
      <p class="meta">
        Avaliações em elaboração de {chosen.name}. Um rascunho só vira registro depois de
        evidências, critérios e conclusão com a sua revisão.
      </p>
      {#if loading}
        <p class="meta">Carregando…</p>
      {:else if drafts.length === 0}
        <p class="empty">Nenhum rascunho em elaboração.</p>
      {:else}
        {#each drafts as review (review.id)}
          <article class="entry">
            {@render reviewHead(review)}
            {#if review.reviewerType === 'tina_central'}
              <p class="meta">
                Rascunho preparado pela Tina a partir dos registros do período. Ele só vira
                registro com a sua revisão: confira os critérios e as evidências antes de
                concluir.
              </p>
            {/if}
            <p class="content">{review.summary}</p>
            <div class="actions">
              <Button
                variant="secondary"
                onclick={() => void toggleDetail(review)}
                disabled={busyId !== ''}
              >
                {expanded[review.id] ? 'Ocultar detalhes' : 'Ver critérios e evidências'}
              </Button>
              <Button
                onclick={() => completeReview(review)}
                disabled={busyId !== '' || !canComplete(review.id)}
              >
                {busyId === review.id ? 'Concluindo…' : 'Concluir com minha revisão'}
              </Button>
            </div>
            {#if !canComplete(review.id)}
              <p class="meta">
                Para concluir, registre ao menos uma evidência e um critério neste rascunho.
              </p>
            {/if}
            {#if expanded[review.id]}
              {@render reviewDetail(review)}
              <div class="form-block">
                <h3>Adicionar critério</h3>
                <label for={`criterion-key-${review.id}`}>Chave do critério</label>
                <input
                  id={`criterion-key-${review.id}`}
                  type="text"
                  bind:value={criterionForms[review.id].key}
                  placeholder="Ex.: qualidade_entrega (sem espaços)"
                  disabled={busyId === review.id}
                />
                <label for={`criterion-verdict-${review.id}`}>Veredito</label>
                <select
                  id={`criterion-verdict-${review.id}`}
                  bind:value={criterionForms[review.id].verdict}
                  disabled={busyId === review.id}
                >
                  {#each Object.entries(VERDICT_LABELS) as [value, label] (value)}
                    <option {value}>{label}</option>
                  {/each}
                </select>
                <label for={`criterion-justification-${review.id}`}>Justificativa</label>
                <textarea
                  id={`criterion-justification-${review.id}`}
                  bind:value={criterionForms[review.id].justification}
                  rows="2"
                  placeholder="Ex.: entrega conferida contra a evidência registrada"
                  disabled={busyId === review.id}
                ></textarea>
                <div class="actions">
                  <Button
                    onclick={() => submitCriterion(review)}
                    disabled={busyId !== '' || !criterionValid(review.id)}
                  >
                    Adicionar critério
                  </Button>
                </div>
              </div>
              <div class="form-block">
                <h3>Adicionar evidência</h3>
                <p class="meta">
                  Registros do prontuário, eventos, tarefas e delegações são conferidos
                  contra os registros reais deste funcionário: informe o identificador do
                  registro na fonte. Referências de conversa ou outra fonte são livres.
                </p>
                <label for={`evidence-kind-${review.id}`}>Tipo de evidência</label>
                <select
                  id={`evidence-kind-${review.id}`}
                  bind:value={evidenceForms[review.id].kind}
                  disabled={busyId === review.id}
                >
                  {#each Object.entries(EVIDENCE_KIND_LABELS) as [value, label] (value)}
                    <option {value}>{label}</option>
                  {/each}
                </select>
                <label for={`evidence-ref-${review.id}`}>Referência da evidência</label>
                <input
                  id={`evidence-ref-${review.id}`}
                  type="text"
                  bind:value={evidenceForms[review.id].ref}
                  placeholder="Ex.: task-001, o identificador do registro na fonte"
                  disabled={busyId === review.id}
                />
                <label for={`evidence-description-${review.id}`}>
                  O que esta evidência comprova?
                </label>
                <textarea
                  id={`evidence-description-${review.id}`}
                  bind:value={evidenceForms[review.id].description}
                  rows="2"
                  placeholder="Ex.: entrega registrada da tarefa do período"
                  disabled={busyId === review.id}
                ></textarea>
                <label for={`evidence-date-${review.id}`}>Data do fato (opcional)</label>
                <input
                  id={`evidence-date-${review.id}`}
                  type="date"
                  bind:value={evidenceForms[review.id].occurredAt}
                  disabled={busyId === review.id}
                />
                <div class="actions">
                  <Button
                    onclick={() => submitEvidence(review)}
                    disabled={busyId !== '' || !evidenceValid(review.id)}
                  >
                    Adicionar evidência
                  </Button>
                </div>
              </div>
            {/if}
          </article>
        {/each}
      {/if}
    </Card>

    <Card title="Vigentes">
      {#snippet badge()}
        <Badge tone={current.length > 0 ? 'ok' : 'default'}>{current.length}</Badge>
      {/snippet}
      <p class="meta">
        Avaliações concluídas de {chosen.name}. Elas são imutáveis: para corrigir, crie uma nova
        versão com motivo registrado.
      </p>
      {#if loading}
        <p class="meta">Carregando…</p>
      {:else if current.length === 0}
        <p class="empty">Nenhuma avaliação vigente ainda.</p>
      {:else}
        {#each current as review (review.id)}
          <article class="entry">
            {@render reviewHead(review)}
            <p class="content">{review.summary}</p>
            <div class="actions">
              <Button
                variant="secondary"
                onclick={() => void toggleDetail(review)}
                disabled={busyId !== ''}
              >
                {expanded[review.id] ? 'Ocultar detalhes' : 'Ver critérios e evidências'}
              </Button>
              {#if supersedeTargetId !== review.id}
                <Button
                  variant="secondary"
                  onclick={() => startSupersede(review)}
                  disabled={busyId !== ''}
                >
                  Corrigir com nova versão
                </Button>
              {/if}
            </div>
            {#if expanded[review.id]}
              {@render reviewDetail(review)}
            {/if}
            {#if supersedeTargetId === review.id}
              <div class="form-block">
                <h3>Corrigir com nova versão</h3>
                <p class="meta">
                  A nova versão nasce como rascunho. A avaliação atual continua vigente até você
                  concluir a nova com evidências, critérios e revisão.
                </p>
                <label for={`supersede-reason-${review.id}`}>Motivo da correção (obrigatório)</label>
                <textarea
                  id={`supersede-reason-${review.id}`}
                  bind:value={supersedeReason}
                  rows="2"
                  placeholder="Ex.: evidência nova mostra que o pedido estava fora do escopo"
                  disabled={busyId === review.id}
                ></textarea>
                <label for={`supersede-start-${review.id}`}>Início do período</label>
                <input
                  id={`supersede-start-${review.id}`}
                  type="date"
                  bind:value={supersedeStart}
                  disabled={busyId === review.id}
                />
                <label for={`supersede-end-${review.id}`}>Fim do período</label>
                <input
                  id={`supersede-end-${review.id}`}
                  type="date"
                  bind:value={supersedeEnd}
                  disabled={busyId === review.id}
                />
                <label for={`supersede-outcome-${review.id}`}>Resultado</label>
                <select
                  id={`supersede-outcome-${review.id}`}
                  bind:value={supersedeOutcome}
                  disabled={busyId === review.id}
                >
                  {#each Object.entries(OUTCOME_LABELS) as [value, label] (value)}
                    <option {value}>{label}</option>
                  {/each}
                </select>
                <label for={`supersede-summary-${review.id}`}>Síntese da nova versão</label>
                <textarea
                  id={`supersede-summary-${review.id}`}
                  bind:value={supersedeSummary}
                  rows="3"
                  disabled={busyId === review.id}
                ></textarea>
                <div class="actions">
                  <Button
                    onclick={() => submitSupersede(review)}
                    disabled={busyId !== '' || !supersedeValid}
                  >
                    {busyId === review.id ? 'Registrando…' : 'Registrar correção como rascunho'}
                  </Button>
                  <Button variant="secondary" onclick={cancelSupersede} disabled={busyId !== ''}>
                    Cancelar
                  </Button>
                </div>
              </div>
            {/if}
          </article>
        {/each}
      {/if}
    </Card>

    <Card title="Rascunho com a Tina">
      <p class="meta">
        A Tina lê os registros reais de {chosen.name} no período (prontuário e execuções
        registradas) e prepara um rascunho de avaliação lastreado nesses fatos. O rascunho
        aguarda a sua revisão: nada é concluído sem você. Sem fatos verificáveis no período,
        nenhum rascunho é criado.
      </p>
      <label for="tina-draft-start">Início do período</label>
      <input id="tina-draft-start" type="date" bind:value={draftStart} disabled={generatingDraft} />
      <label for="tina-draft-end">Fim do período</label>
      <input id="tina-draft-end" type="date" bind:value={draftEnd} disabled={generatingDraft} />
      {#if draftStart && draftEnd && draftEnd < draftStart}
        <p class="meta">O período termina antes de começar. Confira as datas.</p>
      {/if}
      <div class="actions">
        <Button onclick={submitTinaDraft} disabled={!draftValid || generatingDraft || busyId !== ''}>
          {generatingDraft ? 'A Tina está preparando…' : 'Pedir rascunho à Tina'}
        </Button>
      </div>
    </Card>

    <Card title="Nova avaliação">
      <p class="meta">
        A avaliação nasce como rascunho e só vira registro após evidências, critérios e revisão
        sua. Recusa legítima não é falha, e não há nota numérica: o resultado é o que as
        evidências sustentam.
      </p>
      <label for="performance-start">Início do período</label>
      <input id="performance-start" type="date" bind:value={formStart} disabled={busyId === 'form'} />
      <label for="performance-end">Fim do período</label>
      <input id="performance-end" type="date" bind:value={formEnd} disabled={busyId === 'form'} />
      {#if formStart && formEnd && formEnd < formStart}
        <p class="meta">O período termina antes de começar. Confira as datas.</p>
      {/if}
      <label for="performance-outcome">Resultado do período</label>
      <select id="performance-outcome" bind:value={formOutcome} disabled={busyId === 'form'}>
        {#each Object.entries(OUTCOME_LABELS) as [value, label] (value)}
          <option {value}>{label}</option>
        {/each}
      </select>
      <label for="performance-summary">Síntese da avaliação</label>
      <textarea
        id="performance-summary"
        bind:value={formSummary}
        rows="3"
        placeholder="Ex.: período avaliado com base nos registros de entrega e nas conversas"
        disabled={busyId === 'form'}
      ></textarea>
      <div class="actions">
        <Button onclick={submitReview} disabled={!formValid || busyId !== ''}>
          {busyId === 'form' ? 'Criando…' : 'Criar rascunho de avaliação'}
        </Button>
      </div>
    </Card>

    <Card title="Histórico">
      {#snippet badge()}
        <Badge>{history.length}</Badge>
      {/snippet}
      <p class="meta">
        Versões substituídas de {chosen.name}, preservadas para auditoria. Nada é apagado.
      </p>
      {#if loading}
        <p class="meta">Carregando…</p>
      {:else if history.length === 0}
        <p class="empty">Nenhuma versão substituída ainda.</p>
      {:else}
        {#each history as review (review.id)}
          <article class="entry">
            {@render reviewHead(review)}
            <p class="content">{review.summary}</p>
            <div class="actions">
              <Button
                variant="secondary"
                onclick={() => void toggleDetail(review)}
                disabled={busyId !== ''}
              >
                {expanded[review.id] ? 'Ocultar detalhes' : 'Ver critérios e evidências'}
              </Button>
            </div>
            {#if expanded[review.id]}
              {@render reviewDetail(review)}
            {/if}
          </article>
        {/each}
      {/if}
    </Card>
  {/if}
</div>

<style>
  .stack {
    display: flex;
    flex-direction: column;
    gap: 1.25rem;
  }

  .page-head {
    display: flex;
    gap: 1rem;
    align-items: flex-start;
    margin-bottom: 1.25rem;
  }

  .page-head h1 {
    margin: 0 0 0.25rem;
    color: var(--tina-title);
  }

  .subtitle {
    margin: 0;
    color: var(--tina-text-muted);
  }

  .back {
    margin: 0.5rem 0 0;
  }

  .back a {
    color: var(--tina-pink-deep);
    font-size: 0.85rem;
    font-weight: 600;
    text-decoration: none;
  }

  .back a:hover {
    text-decoration: underline;
  }

  .meta {
    margin: 0;
    font-size: 0.85rem;
    color: var(--tina-text-muted);
  }

  .empty {
    margin: 0;
    color: var(--tina-text-muted);
    font-style: italic;
  }

  .error {
    margin: 1rem 0 0;
    padding: 0.75rem 1rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-tint);
    color: var(--tina-pink-deep);
  }

  .notice {
    margin: 1rem 0 0;
    padding: 0.75rem 1rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-pink);
    color: var(--tina-text);
  }

  .metrics {
    display: flex;
    gap: 0.75rem;
    flex-wrap: wrap;
  }

  .metric {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
    min-width: 7rem;
    padding: 0.75rem 1rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-tint);
  }

  .metric.highlight {
    border-color: var(--tina-border-strong);
    background: var(--tina-surface-pink);
  }

  .metric-value {
    font-size: 1.5rem;
    font-weight: 700;
    color: var(--tina-pink-deep);
  }

  .metric-label {
    font-size: 0.85rem;
    font-weight: 600;
    color: var(--tina-text);
  }

  .metric-note {
    font-size: 0.75rem;
    color: var(--tina-text-muted);
  }

  .entry {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    padding: 1rem 0;
    border-bottom: 1px solid var(--tina-border);
  }

  .entry:last-child {
    border-bottom: none;
    padding-bottom: 0;
  }

  .entry-head {
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .content {
    margin: 0;
    color: var(--tina-text);
    white-space: pre-wrap;
  }

  .actions {
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
    margin-top: 0.25rem;
  }

  .detail-block,
  .form-block {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    padding: 0.75rem 1rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-tint);
  }

  .detail-block h3,
  .form-block h3 {
    margin: 0;
    font-size: 0.9rem;
    color: var(--tina-text);
  }

  .detail-item {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    padding: 0.5rem 0;
    border-bottom: 1px solid var(--tina-border);
  }

  .detail-item:last-child {
    border-bottom: none;
    padding-bottom: 0;
  }

  .detail-title {
    display: flex;
    gap: 0.5rem;
    align-items: center;
    flex-wrap: wrap;
    margin: 0;
  }

  code {
    font-family: var(--tina-font-mono);
    font-size: 0.85rem;
    color: var(--tina-pink-deep);
  }

  label {
    font-size: 0.85rem;
    font-weight: 600;
    color: var(--tina-text);
  }

  select,
  input,
  textarea {
    width: 100%;
    box-sizing: border-box;
    padding: 0.6rem 0.75rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    color: var(--tina-text);
    font: inherit;
    font-size: 0.9rem;
  }

  select:focus-visible,
  input:focus-visible,
  textarea:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  select:disabled,
  input:disabled,
  textarea:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }

  textarea {
    resize: vertical;
  }
</style>
