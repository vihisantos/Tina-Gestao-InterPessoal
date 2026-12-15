<script lang="ts">
  import { onMount } from 'svelte';
  import Card from '$lib/components/Card.svelte';
  import Badge from '$lib/components/Badge.svelte';
  import Button from '$lib/components/Button.svelte';
  import Logo from '$lib/components/Logo.svelte';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import {
    CATEGORY_LABELS,
    EVIDENCE_LABELS,
    ORIGIN_STATUS_LABELS,
    appendEmployeeRecord,
    listEmployeeCompanyTransfers,
    listEmployeeCurrentRecords,
    listEmployeeRecordHistory,
    listEmployees,
    listTransferTargets,
    originLabel,
    transferEmployeeCompany,
    type CompanyTransfer,
    type EvidenceStatus,
    type ProfessionalRecord,
    type RecordCategory,
    type TransferTarget
  } from '$lib/prontuario';

  let employees = $state<EmployeeDirectoryEntry[]>([]);
  let employeeId = $state('');
  let loadingEmployees = $state(true);

  let current = $state<ProfessionalRecord[]>([]);
  let history = $state<ProfessionalRecord[]>([]);
  let transfers = $state<CompanyTransfer[]>([]);
  let targets = $state<TransferTarget[]>([]);
  let loading = $state(false);
  let error = $state('');
  let notice = $state('');
  let busyId = $state('');

  let formCategory = $state<RecordCategory>('skill');
  let formDescription = $state('');
  let formEvidence = $state<EvidenceStatus>('claimed');
  let formEvidenceRef = $state('');
  let formSupersedesId = $state('');

  let transferPositionId = $state('');
  let transferReason = $state('');

  let epoch = 0;
  const chosen = $derived(employees.find((employee) => employee.id === employeeId));
  const superseded = $derived(history.filter((record) => !record.isCurrent));
  const formValid = $derived(
    formDescription.trim().length > 0 &&
      (formEvidence === 'claimed' || formEvidenceRef.trim().length > 0)
  );
  const transferValid = $derived(
    transferPositionId !== '' && transferReason.trim().length > 0
  );

  function formatDate(value: string | null): string {
    if (!value) return '';
    const date = new Date(value.replace(' ', 'T'));
    return Number.isNaN(date.getTime()) ? value : date.toLocaleString('pt-BR');
  }

  function friendlyError(cause: unknown): string {
    const message = cause instanceof Error ? cause.message : String(cause);
    return message.trim() || 'Algo deu errado. Tente novamente.';
  }

  function supersededDescription(record: ProfessionalRecord): string | null {
    if (!record.supersedesId) return null;
    return history.find((candidate) => candidate.id === record.supersedesId)?.description ?? null;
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

  async function loadProntuario() {
    const currentEpoch = ++epoch;
    current = [];
    history = [];
    transfers = [];
    targets = [];
    transferPositionId = '';
    formSupersedesId = '';
    if (!employeeId) return;
    loading = true;
    error = '';
    try {
      const [currentRows, historyRows, transferRows, targetRows] = await Promise.all([
        listEmployeeCurrentRecords(employeeId),
        listEmployeeRecordHistory(employeeId),
        listEmployeeCompanyTransfers(employeeId),
        listTransferTargets(employeeId)
      ]);
      if (currentEpoch !== epoch) return;
      current = currentRows;
      history = historyRows;
      transfers = transferRows;
      targets = targetRows;
    } catch (cause) {
      if (currentEpoch === epoch) error = friendlyError(cause);
    } finally {
      if (currentEpoch === epoch) loading = false;
    }
  }

  async function runAction(id: string, action: () => Promise<void>, success: string) {
    if (busyId) return;
    busyId = id;
    error = '';
    notice = '';
    try {
      await action();
      notice = success;
      await loadEmployees();
      await loadProntuario();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  function submitRecord() {
    if (!formValid || busyId) return;
    void runAction(
      'form',
      async () => {
        await appendEmployeeRecord(employeeId, {
          category: formCategory,
          description: formDescription.trim(),
          evidenceStatus: formEvidence,
          evidenceRef: formEvidence === 'verified' ? formEvidenceRef.trim() : null,
          supersedesId: formSupersedesId || null
        });
        formDescription = '';
        formEvidenceRef = '';
        formSupersedesId = '';
      },
      formSupersedesId
        ? 'Correção registrada. A nova versão é a vigente e a anterior ficou no histórico.'
        : 'Registro acrescentado ao prontuário.'
    );
  }

  function submitTransfer() {
    if (!transferValid || busyId) return;
    void runAction(
      'transfer',
      async () => {
        await transferEmployeeCompany(employeeId, {
          toPositionId: transferPositionId,
          reason: transferReason.trim()
        });
        transferReason = '';
        transferPositionId = '';
      },
      'Transferência registrada. O prontuário inteiro acompanhou o funcionário, com as origens preservadas.'
    );
  }

  onMount(() => {
    void loadEmployees();
    return () => {
      epoch++;
    };
  });
</script>

{#snippet recordHead(record: ProfessionalRecord)}
  <div class="entry-head">
    <Badge>{CATEGORY_LABELS[record.category]}</Badge>
    <Badge tone={record.evidenceStatus === 'verified' ? 'ok' : 'default'}>
      {EVIDENCE_LABELS[record.evidenceStatus]}
    </Badge>
    <Badge tone={record.isCurrent ? 'ok' : 'default'}>
      {record.isCurrent ? 'Vigente' : 'Substituída'}
    </Badge>
  </div>
  <p class="meta">
    Empresa de origem: {originLabel(record)} · {ORIGIN_STATUS_LABELS[record.originStatus]} ·
    registrado em {formatDate(record.recordedAt)}
  </p>
  {#if record.evidenceStatus === 'verified' && record.evidenceRef}
    <p class="meta">Comprovação: <code>{record.evidenceRef}</code></p>
  {/if}
  {#if record.evidenceStatus === 'claimed'}
    <p class="meta">Declaração ainda não comprovada: vale como alegação, não como evidência.</p>
  {/if}
  {#if supersededDescription(record)}
    <p class="meta">Substitui a versão anterior: “{supersededDescription(record)}”</p>
  {/if}
{/snippet}

<div class="page-head">
  <Logo size="3rem" />
  <div>
    <h1>Prontuário profissional</h1>
    <p class="subtitle">
      Currículo e histórico de cada funcionário: o prontuário pertence à pessoa e cada registro
      guarda a empresa em que o fato aconteceu.
    </p>
    <p class="back"><a href="/admin">← Voltar para a administração</a></p>
  </div>
</div>

<div class="stack">
  <Card title="Funcionário">
    <label for="prontuario-employee">Quem é o funcionário?</label>
    <select
      id="prontuario-employee"
      bind:value={employeeId}
      onchange={() => void loadProntuario()}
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
    <Card title="Perfil vigente">
      {#snippet badge()}
        <Badge tone={current.length > 0 ? 'ok' : 'default'}>{current.length}</Badge>
      {/snippet}
      <p class="meta">
        Versões atuais do prontuário de {chosen.name}: especialidades, habilidades, formação e
        marcos vigentes, cada um com a empresa de origem e o estado de comprovação.
      </p>
      {#if loading}
        <p class="meta">Carregando…</p>
      {:else if current.length === 0}
        <p class="empty">Nenhum registro vigente ainda. Registre o primeiro fato abaixo.</p>
      {:else}
        {#each current as record (record.id)}
          <article class="entry">
            {@render recordHead(record)}
            <p class="content">{record.description}</p>
          </article>
        {/each}
      {/if}
    </Card>

    <Card title="Novo registro">
      <p class="meta">
        O registro entra no prontuário de {chosen.name} com a empresa atual dele como origem.
        Sem comprovação, ele é uma declaração; com a referência à comprovação, vira evidência.
        Para corrigir um registro vigente, escolha a versão que ele substitui: o histórico nunca
        é editado.
      </p>
      <label for="prontuario-category">Categoria</label>
      <select id="prontuario-category" bind:value={formCategory} disabled={busyId === 'form'}>
        {#each Object.entries(CATEGORY_LABELS) as [value, label] (value)}
          <option {value}>{label}</option>
        {/each}
      </select>
      <label for="prontuario-description">Descrição do fato</label>
      <textarea
        id="prontuario-description"
        bind:value={formDescription}
        rows="3"
        placeholder="Ex.: Habilidade: planilhas (avançado)"
        disabled={busyId === 'form'}
      ></textarea>
      <label for="prontuario-evidence">Comprovação</label>
      <select id="prontuario-evidence" bind:value={formEvidence} disabled={busyId === 'form'}>
        <option value="claimed">Declaração (ainda não comprovada)</option>
        <option value="verified">Evidência (com comprovação)</option>
      </select>
      {#if formEvidence === 'verified'}
        <label for="prontuario-evidence-ref">Referência à comprovação (obrigatória)</label>
        <input
          id="prontuario-evidence-ref"
          type="text"
          bind:value={formEvidenceRef}
          placeholder="Ex.: certificado://formacao-atendimento-2026"
          disabled={busyId === 'form'}
        />
      {/if}
      <label for="prontuario-supersedes">Corrige/comprova qual registro vigente? (opcional)</label>
      <select id="prontuario-supersedes" bind:value={formSupersedesId} disabled={busyId === 'form'}>
        <option value="">Nenhum — é um registro novo</option>
        {#each current as record (record.id)}
          <option value={record.id}>
            {CATEGORY_LABELS[record.category]} — {record.description}
          </option>
        {/each}
      </select>
      <div class="actions">
        <Button onclick={submitRecord} disabled={!formValid || busyId !== ''}>
          {busyId === 'form' ? 'Registrando…' : 'Registrar no prontuário'}
        </Button>
      </div>
    </Card>

    <Card title="Transferência entre empresas">
      <p class="meta">
        Move {chosen.name} para um cargo de outra empresa sem apagar, copiar ou reiniciar o
        prontuário: os registros antigos mantêm a empresa de origem e a transferência vira um
        fato novo no histórico. O vínculo com o superior atual é encerrado com registro;
        funcionários com subordinados precisam ter os vínculos reorganizados antes.
      </p>
      {#if loading}
        <p class="meta">Carregando…</p>
      {:else if targets.length === 0}
        <p class="empty">
          Nenhum cargo de outra empresa disponível. Cadastre outra empresa com departamento e
          cargo ativos para transferir.
        </p>
      {:else}
        <label for="prontuario-transfer-target">Cargo destino (outra empresa)</label>
        <select
          id="prontuario-transfer-target"
          bind:value={transferPositionId}
          disabled={busyId === 'transfer'}
        >
          <option value="">Selecione o cargo destino</option>
          {#each targets as target (target.positionId)}
            <option value={target.positionId}>
              {target.company} — {target.department} / {target.position}
            </option>
          {/each}
        </select>
        <label for="prontuario-transfer-reason">Motivo da transferência (obrigatório)</label>
        <textarea
          id="prontuario-transfer-reason"
          bind:value={transferReason}
          rows="2"
          placeholder="Ex.: reorganização da equipe entre as empresas"
          disabled={busyId === 'transfer'}
        ></textarea>
        <div class="actions">
          <Button onclick={submitTransfer} disabled={!transferValid || busyId !== ''}>
            {busyId === 'transfer' ? 'Transferindo…' : 'Transferir entre empresas'}
          </Button>
        </div>
      {/if}
      {#if transfers.length > 0}
        <div class="detail-block">
          <h3>Transferências registradas ({transfers.length})</h3>
          {#each transfers as transfer (transfer.id)}
            <div class="detail-item">
              <p class="content">
                De {transfer.fromCompanyName} ({transfer.fromPositionName}) para
                {transfer.toCompanyName} ({transfer.toPositionName})
              </p>
              <p class="meta">
                {formatDate(transfer.transferredAt)} · Motivo: {transfer.reason}
              </p>
            </div>
          {/each}
        </div>
      {/if}
    </Card>

    <Card title="Histórico completo">
      {#snippet badge()}
        <Badge>{history.length}</Badge>
      {/snippet}
      <p class="meta">
        Todas as versões do prontuário de {chosen.name}, incluindo as substituídas
        ({superseded.length}) e os registros de empresas anteriores. Nada é apagado e esta
        consulta fica registrada na auditoria.
      </p>
      {#if loading}
        <p class="meta">Carregando…</p>
      {:else if history.length === 0}
        <p class="empty">Nenhum registro no prontuário ainda.</p>
      {:else}
        {#each history as record (record.id)}
          <article class="entry">
            {@render recordHead(record)}
            <p class="content">{record.description}</p>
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

  .detail-block {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    padding: 0.75rem 1rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-tint);
  }

  .detail-block h3 {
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
