<script lang="ts">
    import { onMount } from 'svelte';
    import { invoke } from '@tauri-apps/api/core';
    import Card from '$lib/components/Card.svelte';
    import { writable } from 'svelte/store';

    interface CompanyDto {
        id: string;
        installation_id: string;
        name: string;
        status: string;
        created_at: string;
    }

    const companies = writable<CompanyDto[]>([]);
    const isLoading = writable(true);
    const error = writable<string | null>(null);

    async function loadCompanies() {
        isLoading.set(true);
        error.set(null);
        try {
            companies.set(await invoke<CompanyDto[]>('list_companies'));
        } catch (e) {
            error.set(e instanceof Error ? e.message : String(e));
        } finally {
            isLoading.set(false);
        }
    }

    onMount(() => loadCompanies());
</script>

<div class="admin-header">
    <h1>Administração da Tina</h1>
    <p class="subtitle">Gestão de empresas, departamentos e cargos</p>
</div>

<Card title="Empresas">
    <p class="meta">{$companies.length} empresa(s) cadastrada(s)</p>
    {#if $isLoading}
        <div>Carregando...</div>
    {:else if $error}
        <div class="error">{$error}</div>
    {:else if $companies.length === 0}
        <div class="empty-state">Nenhuma empresa cadastrada.</div>
    {:else}
        <ul class="company-list">
            {#each $companies as company (company.id)}
                <li class="company-item">
                    <div>
                        <h3>{company.name}</h3>
                        <p class="meta">ID: {company.id.substring(0, 8)}...</p>
                    </div>
                </li>
            {/each}
        </ul>
    {/if}
</Card>

<Card title="Memória profissional">
    <p class="meta">Aprendizados dos funcionários com revisão supervisionada: aprove, rejeite, corrija e revogue memórias.</p>
    <p class="memory-link"><a href="/admin/memory">Abrir a memória profissional →</a></p>
</Card>

<Card title="Habilidades">
    <p class="meta">Procedimentos reutilizáveis por funcionário: publique versões, vincule quem deve seguir cada procedimento e acompanhe o que está vigente.</p>
    <p class="memory-link"><a href="/admin/skills">Abrir as habilidades →</a></p>
</Card>

<Card title="Avaliações profissionais">
    <p class="meta">Avaliações por período com evidências e critérios: rascunhe, conclua com a sua revisão e corrija com nova versão.</p>
    <p class="memory-link"><a href="/admin/performance">Abrir as avaliações profissionais →</a></p>
</Card>

<Card title="Prontuário profissional">
    <p class="meta">Currículo e histórico de cada funcionário, com a empresa de origem de cada registro, declarações e evidências, e transferência entre empresas sem perder o histórico.</p>
    <p class="memory-link"><a href="/admin/prontuario">Abrir o prontuário profissional →</a></p>
</Card>

<Card title="Supervisão e auditoria">
    <p class="meta">Presença operacional da equipe, fila de quem aguarda aprovação, cadeia de responsabilidade e o histórico assinado das ações de cada funcionário.</p>
    <p class="memory-link"><a href="/admin/supervision">Abrir a supervisão e auditoria →</a></p>
</Card>

<style>
    .memory-link { margin: 4px 0 0; }
    .memory-link a { color: var(--tina-pink-deep); font-weight: 600; text-decoration: none; }
    .memory-link a:hover { text-decoration: underline; }
    .admin-header { margin-bottom: var(--tina-spacing-md); }
    .admin-header h1 { margin: 0 0 var(--tina-spacing-xs); color: var(--tina-text); }
    .subtitle { color: var(--tina-text-muted); margin: 0; }
    .error { color: var(--tina-pink-deep); padding: var(--tina-spacing-md); text-align: center; }
    .empty-state { color: var(--tina-text-muted); font-style: italic; padding: var(--tina-spacing-md); text-align: center; }
    .company-list { list-style: none; padding: 0; margin: 0; }
    .company-item { padding: var(--tina-spacing-md); border-bottom: 1px solid var(--tina-border); }
    .company-item:last-child { border-bottom: none; }
    .company-item h3 { margin: 0; color: var(--tina-text); }
    .meta { margin: 4px 0 0; font-size: 0.85rem; color: var(--tina-text-muted); }
</style>
