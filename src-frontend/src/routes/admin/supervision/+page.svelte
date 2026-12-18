<script lang="ts">
  import Logo from '$lib/components/Logo.svelte';
  import SupervisionPanel from '$lib/components/SupervisionPanel.svelte';
  import AuditPanel from '$lib/components/AuditPanel.svelte';
</script>

<div class="page-head">
  <Logo size="3rem" />
  <div>
    <h1>Supervisão e auditoria</h1>
    <p class="subtitle">
      Acompanhe a presença operacional da equipe, decida quem aguarda aprovação e confira o
      histórico assinado das ações de cada funcionário.
    </p>
    <p class="back"><a href="/admin">← Voltar para a administração</a></p>
  </div>
</div>

<div class="stack">
  <SupervisionPanel />
  <AuditPanel />
</div>

<style>
  .page-head {
    display: flex;
    align-items: flex-start;
    gap: 1rem;
    margin-bottom: 1.25rem;
  }
  .page-head h1 {
    margin: 0 0 0.25rem;
    color: var(--tina-text);
  }
  .subtitle {
    margin: 0;
    color: var(--tina-text-muted);
  }
  .back {
    margin: 0.4rem 0 0;
  }
  .back a {
    color: var(--tina-pink-deep);
    font-weight: 600;
    text-decoration: none;
  }
  .back a:hover {
    text-decoration: underline;
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }
</style>
