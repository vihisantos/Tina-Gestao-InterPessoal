<script lang="ts">
  import {
    decideHiringRequest,
    listCompanyHiringRequests,
    type HiringDecision,
    type HiringRequest
  } from '$lib/supervision';

  let {
    companyIds,
    refreshKey = 0,
    previewRequests = null,
    onDecided
  }: {
    companyIds: string[];
    refreshKey?: number;
    /** Só em desenvolvimento, para screenshot conferido. */
    previewRequests?: HiringRequest[] | null;
    onDecided: () => void;
  } = $props();

  let requests = $state<HiringRequest[]>([]);
  let busyId = $state('');
  let error = $state('');
  let notice = $state('');
  let epoch = 0;

  async function load(ids: string[]) {
    const current = ++epoch;
    if (previewRequests) {
      requests = previewRequests;
      return;
    }
    if (ids.length === 0) {
      requests = [];
      return;
    }
    try {
      const lists = await Promise.all(ids.map((id) => listCompanyHiringRequests(id)));
      if (current !== epoch) return;
      requests = lists.flat().filter((request) => request.status === 'pending_owner');
      error = '';
    } catch (cause) {
      if (current === epoch) error = String(cause);
    }
  }

  $effect(() => {
    void refreshKey;
    void load(companyIds);
    return () => {
      epoch++;
    };
  });

  async function decide(request: HiringRequest, decision: HiringDecision) {
    if (busyId || previewRequests) return;
    busyId = request.requestId;
    error = '';
    notice = '';
    try {
      const decided = await decideHiringRequest(request.requestId, decision, null, null);
      requests = requests.filter((entry) => entry.requestId !== request.requestId);
      notice =
        decision === 'approve'
          ? `${decided.hiredEmployeeName ?? decided.candidateName} entrou para o setor ${decided.departmentName} da ${decided.companyName} e já aparece no grupo da sidebar.`
          : decision === 'reject'
            ? 'Contratação recusada. Nenhum funcionário foi criado.'
            : 'Ajustes solicitados. Nenhum funcionário foi criado ainda.';
      onDecided();
    } catch (cause) {
      error = String(cause);
    } finally {
      busyId = '';
    }
  }
</script>

{#if requests.length > 0 || notice || error}
  <section class="hiring" aria-label="Contratações propostas pela Tina">
    {#each requests as request (request.requestId)}
      <article class="card">
        <p class="eyebrow">A Tina propõe contratar</p>
        <h3>{request.candidateName}</h3>
        <p class="meta">
          {request.positionName} · setor {request.departmentName} · {request.companyName}
          {#if request.supervisorName}· supervisão de {request.supervisorName}{/if}
        </p>
        <p class="justification">{request.businessJustification}</p>
        {#if request.proposedCompetencies.length > 0}
          <p class="meta">Competências propostas: {request.proposedCompetencies.join(', ')}</p>
        {/if}
        <p class="meta">
          Reportado por {request.reporterName}. Nada é criado antes da sua aprovação.
          Ao aprovar, a pessoa entra no grupo do setor na sidebar.
        </p>
        <div class="actions">
          <button
            class="primary"
            type="button"
            disabled={busyId === request.requestId}
            onclick={() => void decide(request, 'approve')}
          >
            {busyId === request.requestId ? 'Contratando…' : 'Aprovar contratação'}
          </button>
          <button
            type="button"
            disabled={busyId === request.requestId}
            onclick={() => void decide(request, 'request_adjustments')}
          >
            Solicitar ajustes
          </button>
          <button
            type="button"
            disabled={busyId === request.requestId}
            onclick={() => void decide(request, 'reject')}
          >
            Não contratar
          </button>
        </div>
      </article>
    {/each}
    {#if notice}<p class="notice" role="status">{notice}</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </section>
{/if}

<style>
  .hiring { display: flex; flex-direction: column; gap: .7rem; width: 100%; }
  .card {
    padding: 1rem 1.1rem; border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-lg); background: var(--tina-surface-tint);
    box-shadow: var(--tina-shadow-card);
  }
  .eyebrow {
    margin: 0; font-size: .7rem; font-weight: 750; letter-spacing: .08em;
    text-transform: uppercase; color: var(--tina-pink-deep);
  }
  h3 { margin: .3rem 0 0; color: var(--tina-title); font-size: 1.1rem; }
  .meta { margin: .35rem 0 0; color: var(--tina-text-muted); font-size: .84rem; line-height: 1.45; }
  .justification { margin: .6rem 0 0; color: var(--tina-text); line-height: 1.55; }
  .actions { display: flex; flex-wrap: wrap; gap: .5rem; margin-top: .85rem; }
  .actions button {
    padding: .5rem .9rem; border-radius: var(--tina-radius-pill);
    border: 1px solid var(--tina-border-strong); background: var(--tina-surface);
    color: var(--tina-pink-deep); font: inherit; font-weight: 650; cursor: pointer;
  }
  .actions button.primary {
    background: var(--tina-gradient-button); border-color: transparent;
    color: var(--tina-text-on-pink);
  }
  .actions button:disabled { opacity: .55; cursor: default; }
  .notice { margin: 0; color: var(--tina-pink-deep); font-size: .88rem; }
  .error { margin: 0; color: var(--tina-pink-deep); font-size: .88rem; }
  button:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
</style>
