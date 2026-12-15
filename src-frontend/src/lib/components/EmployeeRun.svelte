<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  let {
    employeeId,
    companyId,
    departmentId,
    positionId
  }: { employeeId: string; companyId: string; departmentId: string; positionId: string } = $props();
  type Result = { answer: string; model: string; tool: string | null; inference_ms: number; skills?: { skill_id: string; version: number }[] };
  type Profile = { nvidia_model_id: string; revision: number };
  let task = $state('');
  let result = $state<Result | null>(null);
  let busy = $state(false);
  let error = $state('');
  let generation = 0;
  let modelId = $state('');
  let justification = $state('');
  let approval = $state<Profile | null>(null);
  let approving = $state(false);
  let approvalError = $state('');
  $effect(() => {
    const id = employeeId;
    if (id) {
      generation++;
      task = '';
      result = null;
      error = '';
      approval = null;
      approvalError = '';
    }
    return () => { generation++; };
  });
  async function run() {
    if (busy || !task.trim()) return;
    const current = generation;
    const id = employeeId;
    busy = true; error = ''; result = null;
    try {
      const response = await invoke<Result>('run_employee', { employeeId: id, task });
      if (current === generation) result = response;
    } catch (cause) { if (current === generation) error = String(cause); }
    finally { if (current === generation) busy = false; }
  }
  async function approveModel() {
    const ready = employeeId && companyId && departmentId && positionId
      && modelId.trim() && justification.trim();
    if (approving || !ready) return;
    const current = generation;
    approving = true; approvalError = '';
    try {
      // Instalação, sessão e proprietário são resolvidos no backend. O IPC
      // envia apenas a hierarquia observada, o modelo e a justificativa.
      const response = await invoke<Profile>('chat_approve_agent_model', {
        employeeId,
        companyId,
        departmentId,
        positionId,
        nvidiaModelId: modelId.trim(),
        justification: justification.trim()
      });
      if (current === generation) {
        approval = response;
        modelId = '';
        justification = '';
      }
    } catch (cause) {
      if (current === generation) approvalError = `Não foi possível aprovar o modelo: ${String(cause)}`;
    } finally { if (current === generation) approving = false; }
  }
</script>
<section aria-label="Aprovação do modelo NVIDIA">
  <h3>Aprovar modelo executável</h3>
  <p>A execução usa somente o perfil NVIDIA aprovado para este funcionário no contexto autenticado. O modelo legado cadastrado no funcionário nunca é usado para executar tarefas.</p>
  <label>Modelo NVIDIA<input bind:value={modelId} maxlength={200} disabled={approving} placeholder="ID do modelo NIM aprovado" /></label>
  <label>Justificativa<textarea bind:value={justification} maxlength={1000} disabled={approving} rows={2}></textarea></label>
  <button type="button" onclick={approveModel} disabled={approving || !modelId.trim() || !justification.trim()}>{approving ? 'Aprovando…' : 'Aprovar modelo'}</button>
  {#if approvalError}<p role="alert">{approvalError}</p>{/if}
  {#if approval}<p role="status">Modelo {approval.nvidia_model_id} aprovado para este funcionário (revisão {approval.revision}).</p>{/if}
</section>
<section aria-label="Execução experimental">
  <h3>Executar tarefa experimental</h3>
  <p>Utiliza exclusivamente o perfil NVIDIA aprovado no escopo autenticado; sem aprovação a execução é negada. Ainda não representa contratação validada. A única ferramenta disponível é consulta de cargos, se concedida. A tarefa será enviada à NVIDIA.</p>
  <label>Instrução<textarea bind:value={task} maxlength={2000} disabled={busy} rows={4}></textarea></label>
  <button type="button" onclick={run} disabled={busy || !task.trim()}>{busy ? 'Executando…' : 'Executar tarefa'}</button>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if result}
    <p>Modelo: {result.model} — latência de inferência: {result.inference_ms} ms.</p>
    <p>Ferramenta executada: {result.tool ?? 'Nenhuma'}</p>
    <p>Habilidades aplicadas: {result.skills?.length ? result.skills.map(skill => `versão ${skill.version}`).join(', ') : 'Nenhuma'}</p>
    <p class="answer">{result.answer}</p>
  {/if}
</section>
<style>
  label { display: grid; gap: .5rem; }
  textarea, input, button { font: inherit; color: inherit; background: var(--tina-surface); border: 1px solid var(--tina-border); padding: .65rem; border-radius: var(--tina-radius-sm); }
  .answer { white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
