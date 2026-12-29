<script lang="ts">
  // Ajustes como modal liquid glass sobre o app (não é página nem view).
  // Seções agrupadas com busca; no mobile vira folha com lista primeiro.
  // A seção da chave NVIDIA recebe o conteúdo real por snippet opcional
  // (nvidiaKey): quem monta o modal liga o componente da chave ali.
  // Sem o snippet, a seção diz honestamente onde a chave se configura,
  // sem botão morto.
  import type { Snippet } from 'svelte';
  import Badge from './Badge.svelte';
  import Button from './Button.svelte';
  import Card from './Card.svelte';
  import BackupSettings from './BackupSettings.svelte';
  import OwnerSettings from './OwnerSettings.svelte';
  import type { OwnerStatus } from '$lib/owner-gate';
  import {
    filterSettingsGroups,
    settingsSectionLabel,
    type SettingsNavigateTarget,
    type SettingsSectionId
  } from '$lib/settings-modal';

  type BootstrapInfo = {
    version: string;
    databasePath: string;
    databaseReady: boolean;
    message: string;
  };

  let {
    open,
    onClose,
    ownerStatus,
    refreshStatus,
    onLock,
    info,
    infoFailed = false,
    infoRetrying = false,
    onRetryInfo,
    readyEvent,
    pingResult,
    pingFailed = false,
    onCheckBridge,
    onNavigate,
    initialSection = null,
    nvidiaKey
  }: {
    open: boolean;
    onClose: () => void;
    ownerStatus: OwnerStatus;
    refreshStatus: () => Promise<void>;
    onLock: () => Promise<void>;
    info: BootstrapInfo | null;
    /** Leitura do estado do app falhou; distingue de leitura em andamento. */
    infoFailed?: boolean;
    /** Nova leitura em andamento depois de uma falha; trava o botão. */
    infoRetrying?: boolean;
    /** Tenta ler o estado do app de novo, a partir do cartão do banco. */
    onRetryInfo?: () => void;
    readyEvent: boolean;
    pingResult: string | null;
    /** Último teste de comunicação falhou; manda no cartão. */
    pingFailed?: boolean;
    onCheckBridge: () => void;
    onNavigate: (target: SettingsNavigateTarget) => void;
    /** Seção inicial (preview dev); com ela, o mobile já abre no detalhe. */
    initialSection?: SettingsSectionId | null;
    /** Conteúdo real da chave NVIDIA, ligado por quem monta o modal. */
    nvidiaKey?: Snippet;
  } = $props();

  const ICONS: Record<SettingsSectionId, string[]> = {
    geral: [
      'M12 17a5 5 0 1 0 0-10 5 5 0 0 0 0 10z',
      'M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4'
    ],
    conta: ['M12 3l7 2.6V11c0 4.6-3 7.9-7 9.6C8 18.9 5 15.6 5 11V5.6z', 'M9.2 11.6l2 2 3.6-3.8'],
    nvidia: ['M14.5 12.5a4.5 4.5 0 1 1-6.4 6.4 4.5 4.5 0 0 1 6.4-6.4z', 'M14.5 12.5L21 6', 'M17.5 9.5l2.5 2.5'],
    permissoes: [
      'M4 8h9M17 8h3M4 16h3M11 16h9',
      'M13 8a2 2 0 1 0 4 0 2 2 0 1 0-4 0z',
      'M7 16a2 2 0 1 0 4 0 2 2 0 1 0-4 0z'
    ],
    memoria: [
      'M12 3c5 0 9 1.3 9 3s-4 3-9 3-9-1.3-9-3 4-3 9-3z',
      'M3 6v12c0 1.7 4 3 9 3s9-1.3 9-3V6',
      'M3 12c0 1.7 4 3 9 3s9-1.3 9-3'
    ],
    aparencia: ['M12 3s6 6.6 6 11a6 6 0 0 1-12 0c0-4.4 6-11 6-11z'],
    notificacoes: ['M18 9a6 6 0 1 0-12 0c0 6-2 7-2 7h16s-2-1-2-7', 'M10 20a2 2 0 0 0 4 0'],
    diagnostico: ['M3 12h4l3 8 4-16 3 8h4'],
    sobre: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M12 11v5', 'M12 8h.01']
  };

  const SECTION_INTROS: Record<SettingsSectionId, string> = {
    geral: 'O básico da sua Tina neste computador.',
    conta: 'A trava da Tina neste computador e o seu plano B se esquecer a senha.',
    nvidia: 'A Tina pensa com os modelos da NVIDIA. A chave fica guardada no cofre do Windows e nunca aparece de novo depois de salvar.',
    permissoes: 'O que cada funcionário pode fazer, e o que precisa do seu sim antes.',
    memoria: 'O que a Tina lembra, onde seus dados ficam e o que já existe de backup, sem promessa vazia.',
    aparencia: 'A Tina é branca e rosa, é a identidade dela.',
    notificacoes: 'Hoje a Tina avisa dentro do próprio app.',
    diagnostico: 'O estado da instalação, pra quando algo parecer errado.',
    sobre: 'Quem é a Tina e como ela funciona.'
  };

  let query = $state('');
  // Valor inicial de propósito: o $effect de abertura sincroniza a cada vez.
  // svelte-ignore state_referenced_locally
  let section = $state<SettingsSectionId>(initialSection ?? 'geral');
  // svelte-ignore state_referenced_locally
  let mobileDetail = $state(initialSection !== null);
  let closing = $state(false);
  let searchInput = $state<HTMLInputElement | null>(null);
  let closeButton = $state<HTMLButtonElement | null>(null);
  let dialogEl = $state<HTMLDivElement | null>(null);

  const groups = $derived(filterSettingsGroups(query));
  const ownerName = $derived(ownerStatus.displayName?.trim() || 'Proprietário');

  // O selo do app não fica preso em "abrindo" se o evento de abertura
  // nunca chegar: estado do app já lido (ou leitura que falhou) também
  // encerra a espera, cada um com seu texto honesto.
  const appOpen = $derived(readyEvent || info !== null);
  const appReadFailed = $derived(!appOpen && infoFailed);

  // Caminho do banco quebrado nas pastas: cada trecho termina no
  // separador e ganha oportunidade de quebra, pra linha nunca partir
  // o nome do arquivo no meio (o "tin / a.db" do desktop).
  const pathSegments = $derived(
    info ? info.databasePath.split(/(?<=[\\/])/) : []
  );

  // Ao abrir: volta pra seção inicial, limpa a busca e põe o foco num
  // lugar sensato (busca no desktop, X no mobile pra não abrir teclado).
  $effect(() => {
    if (!open) return;
    closing = false;
    query = '';
    section = initialSection ?? 'geral';
    mobileDetail = initialSection !== null;
    const wide = window.innerWidth > 760;
    requestAnimationFrame(() => (wide ? searchInput : closeButton)?.focus());
  });

  function requestClose() {
    if (closing) return;
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      onClose();
      return;
    }
    closing = true;
    window.setTimeout(onClose, 170);
  }

  function chooseSection(id: SettingsSectionId) {
    section = id;
    mobileDetail = true;
  }

  function navigate(target: SettingsNavigateTarget) {
    onNavigate(target);
  }

  function onKeydown(event: KeyboardEvent) {
    if (!open) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      requestClose();
      return;
    }
    // Foco preso no modal enquanto ele está aberto.
    if (event.key === 'Tab' && dialogEl) {
      const focusable = Array.from(
        dialogEl.querySelectorAll<HTMLElement>(
          'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [contenteditable]:not([contenteditable="false"]), [tabindex]:not([tabindex="-1"])'
        )
      ).filter((el) => el.offsetParent !== null);
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

{#if open}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    class="scrim"
    class:closing
    onclick={(event) => {
      if (event.target === event.currentTarget) requestClose();
    }}
  >
    <div
      class="modal"
      class:closing
      class:detail={mobileDetail}
      role="dialog"
      aria-modal="true"
      aria-label="Ajustes"
      bind:this={dialogEl}
    >
      <aside class="nav" aria-label="Seções dos ajustes">
        <div class="nav-head">
          <h2>Ajustes</h2>
          <button
            class="close nav-close"
            type="button"
            aria-label="Fechar ajustes"
            bind:this={closeButton}
            onclick={requestClose}
          >
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18" /></svg>
          </button>
        </div>
        <label class="search">
          <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7" /><path d="M20 20l-3.5-3.5" /></svg>
          <span class="sr-only">Buscar nos ajustes</span>
          <input
            type="search"
            placeholder="Buscar nos ajustes"
            bind:value={query}
            bind:this={searchInput}
          />
        </label>
        <nav class="sections">
          {#each groups as group (group.label)}
            <p class="group-label">{group.label}</p>
            {#each group.sections as item (item.id)}
              <button
                type="button"
                class="section-item"
                class:active={section === item.id}
                aria-current={section === item.id ? 'page' : undefined}
                onclick={() => chooseSection(item.id)}
              >
                <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  {#each ICONS[item.id] as d (d)}<path {d} />{/each}
                </svg>
                <span class="section-label">{item.label}</span>
                <svg class="chevron" viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 5l7 7-7 7" /></svg>
              </button>
            {/each}
          {/each}
          {#if groups.length === 0}
            <p class="empty" role="status">
              Nenhuma seção com esse nome. Tenta “senha”, “chave” ou “memória”.
            </p>
          {/if}
        </nav>
        <p class="nav-foot">Tudo aqui fica neste computador.</p>
      </aside>

      <section class="content" aria-label={settingsSectionLabel(section)}>
        <div class="content-head">
          <button class="back" type="button" onclick={() => (mobileDetail = false)}>
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M15 5l-7 7 7 7" /></svg>
            Ajustes
          </button>
          <button class="close content-close" type="button" aria-label="Fechar ajustes" onclick={requestClose}>
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18" /></svg>
          </button>
        </div>
        <h3 class="content-title">{settingsSectionLabel(section)}</h3>
        <p class="content-intro">{SECTION_INTROS[section]}</p>

        {#if section === 'geral'}
          <div class="glass-card">
            <dl class="rows">
              <div class="row">
                <div>
                  <dt>Nome de exibição</dt>
                  <dd class="row-note">É assim que a Tina te chama nas conversas.</dd>
                </div>
                <dd class="row-value">{ownerName}</dd>
              </div>
              <div class="row">
                <div>
                  <dt>Idioma</dt>
                  <dd class="row-note">A Tina fala português com você.</dd>
                </div>
                <dd class="row-value">Português (Brasil)</dd>
              </div>
              <div class="row">
                <div>
                  <dt>Onde a Tina roda</dt>
                  <dd class="row-note">Tudo fica neste computador, sem serviço externo obrigatório.</dd>
                </div>
                <dd class="row-value">Neste PC</dd>
              </div>
              <div class="row">
                <div>
                  <dt>Versão</dt>
                  <dd class="row-note">A versão instalada da Tina.</dd>
                </div>
                <dd class="row-value">{info ? `v${info.version}` : 'conectando…'}</dd>
              </div>
            </dl>
          </div>
          <div class="glass-card">
            <h4>Ir direto ao ponto</h4>
            <div class="link-row">
              <div>
                <p class="link-title">Senha e chave de recuperação</p>
                <p class="row-note">Trocar a senha, gerar chave nova, bloquear.</p>
              </div>
              <Button variant="secondary" onclick={() => chooseSection('conta')}>Abrir</Button>
            </div>
            <div class="link-row">
              <div>
                <p class="link-title">Chave NVIDIA</p>
                <p class="row-note">Sem ela a Tina não consegue responder.</p>
              </div>
              <Button variant="secondary" onclick={() => chooseSection('nvidia')}>Abrir</Button>
            </div>
          </div>
        {:else if section === 'conta'}
          <OwnerSettings status={ownerStatus} {refreshStatus} {onLock} />
        {:else if section === 'nvidia'}
          {#if nvidiaKey}
            {@render nvidiaKey()}
          {:else}
            <div class="glass-card">
              <h4>Chave NVIDIA NIM</h4>
              <p class="detail">
                É aqui que a chave da NVIDIA se configura: ela fica guardada no cofre do
                Windows deste computador, nunca aparece de novo depois de salvar e, sem ela,
                a Tina não consegue responder.
              </p>
            </div>
          {/if}
          <div class="glass-card">
            <h4>Modelos dos funcionários</h4>
            <p class="detail">
              Cada funcionário só executa com o modelo que você aprovou pra ele. A Tina pode
              recomendar, mas nada roda sem o seu sim.
            </p>
            <div class="link-row">
              <div>
                <p class="link-title">Aprovar modelo de um funcionário</p>
                <p class="row-note">Fica na tela do funcionário, em Pessoal.</p>
              </div>
              <Button variant="secondary" onclick={() => navigate('pessoal')}>Abrir Pessoal</Button>
            </div>
          </div>
        {:else if section === 'permissoes'}
          <div class="glass-card">
            <h4>Ferramentas por funcionário</h4>
            <p class="detail">
              Atribuir e revogar ferramenta, com confirmação. Ferramentas de leitura
              concedidas executam de verdade no escopo do funcionário; o resto é só
              concessão registrada.
            </p>
            <div class="link-row">
              <p class="row-note">O catálogo e as atribuições moram em Tools.</p>
              <Button variant="secondary" onclick={() => navigate('tools')}>Abrir Tools</Button>
            </div>
          </div>
          <div class="glass-card">
            <h4>Aprovações esperando você</h4>
            <p class="detail">Planos e propostas que só andam com a sua autorização.</p>
            <div class="link-row">
              <p class="row-note">As decisões pendentes ficam na Caixa de entrada.</p>
              <Button variant="secondary" onclick={() => navigate('inbox')}>Abrir Caixa de entrada</Button>
            </div>
          </div>
          <div class="glass-card">
            <h4>Quem vê o quê</h4>
            <p class="detail">
              O prontuário pertence à pessoa, o histórico ao período e à empresa. Transferiu
              de empresa, perde o acesso à camada antiga na hora.
            </p>
            <p><Badge tone="ok">Regra ativa</Badge></p>
          </div>
        {:else if section === 'memoria'}
          <div class="glass-card">
            <h4>Revisar memórias</h4>
            <p class="detail">
              Lembrança nova nasce candidata e só vira memória com o seu sim. Dá pra corrigir
              e apagar.
            </p>
            <div class="link-row">
              <p class="row-note">A revisão de memória tem tela própria.</p>
              <a class="link-button" href="/admin/memory">Abrir revisão</a>
            </div>
          </div>
          <div class="glass-card">
            <h4>Onde seus dados ficam</h4>
            <p class="detail">Neste computador, no banco local da Tina.</p>
            <p class="path">{info?.databasePath || '%APPDATA%\\tina\\tina.db'}</p>
          </div>
          <div class="glass-card">
            <h4>Backup</h4>
            <div class="link-row">
              <div>
                <p class="link-title">Cópia do reset de acesso</p>
                <p class="row-note">
                  Quando você redefine o acesso, a Tina guarda uma cópia completa e confere se
                  ela ficou íntegra antes de mexer em qualquer coisa.
                </p>
              </div>
              <Badge tone="ok">Automático no reset</Badge>
            </div>
            <BackupSettings />
          </div>
        {:else if section === 'aparencia'}
          <div class="glass-card">
            <div class="appearance-head">
              <img class="appearance-mascot" src="/tina.png" alt="Tina, a mascote oficial" />
              <div>
                <h4>Branco e rosa</h4>
                <p class="detail">
                  O rosa vem da própria Tina, sobre fundo branco, em todas as telas. É a
                  identidade dela e não tem interruptor: não existe modo escuro.
                </p>
              </div>
            </div>
          </div>
        {:else if section === 'notificacoes'}
          <div class="glass-card">
            <h4>Pendências esperando você</h4>
            <p class="detail">
              Aprovações e coisas que precisam da sua palavra ficam na Caixa de entrada,
              dentro do app.
            </p>
            <div class="link-row">
              <p class="row-note">É lá que a Tina avisa hoje.</p>
              <Button variant="secondary" onclick={() => navigate('inbox')}>Abrir Caixa de entrada</Button>
            </div>
          </div>
          <div class="glass-card">
            <h4>Avisos fora do app</h4>
            <p class="detail">
              A Tina não manda aviso do Windows. Se um dia existir, o liga e desliga mora
              aqui.
            </p>
            <p><Badge>Não existe ainda</Badge></p>
          </div>
        {:else if section === 'diagnostico'}
          <div class="diag-grid">
            <Card title="O app neste computador">
              {#snippet badge()}
                <Badge tone={appOpen ? 'ok' : 'default'}>
                  {appOpen
                    ? 'aberto'
                    : infoRetrying
                      ? 'lendo de novo'
                      : appReadFailed
                        ? 'atenção'
                        : 'abrindo'}
                </Badge>
              {/snippet}
              <p class="value">
                {info
                  ? info.message
                  : infoRetrying
                    ? 'Lendo o estado do app de novo…'
                    : infoFailed
                      ? 'Não consegui ler o estado do app.'
                      : 'Lendo o estado do app…'}
              </p>
              <p class="detail">
                {appOpen
                  ? 'A tela já abriu por completo.'
                  : infoRetrying
                    ? 'Tentando ler o estado do app de novo, aguarde um instante.'
                    : appReadFailed
                      ? 'Não consegui confirmar a abertura completa da tela.'
                      : 'A tela ainda está abrindo, aguarde um instante.'}
              </p>
            </Card>
            <Card title="Banco local">
              {#snippet badge()}
                <Badge tone={info?.databaseReady ? 'ok' : 'default'}>
                  {info
                    ? info.databaseReady
                      ? 'pronto'
                      : 'não pronto'
                    : infoRetrying
                      ? 'lendo de novo'
                      : infoFailed
                        ? 'não leu'
                        : 'verificando'}
                </Badge>
              {/snippet}
              {#if info}
                <p class="value path">
                  {#each pathSegments as segment, index (index)}{segment}{#if index < pathSegments.length - 1}<wbr />{/if}{/each}
                </p>
              {:else}
                <p
                  class="value"
                  role={infoRetrying ? 'status' : infoFailed ? 'alert' : undefined}
                >
                  {infoRetrying
                    ? 'Lendo de novo onde seus dados ficam…'
                    : infoFailed
                      ? 'Não consegui localizar seus dados neste computador.'
                      : 'Localizando seus dados neste computador…'}
                </p>
              {/if}
              <p class="detail">
                {info
                  ? info.databaseReady
                    ? 'Seus dados ficam neste computador, sem serviço externo.'
                    : 'O banco local ainda não está pronto para uso.'
                  : infoRetrying
                    ? 'Tentando ler de novo, aguarde um instante.'
                    : infoFailed
                      ? 'A leitura do estado do app falhou, então não sei dizer onde seus dados ficam agora.'
                      : 'Ainda lendo onde seus dados ficam neste computador.'}
              </p>
              {#if !info && infoFailed && onRetryInfo}
                <Button
                  disabled={infoRetrying}
                  onclick={() => {
                    if (!infoRetrying) onRetryInfo();
                  }}
                >
                  {infoRetrying ? 'Lendo de novo…' : 'Tentar ler de novo'}
                </Button>
              {/if}
            </Card>
            <Card title="Comunicação interna">
              {#snippet badge()}
                <Badge tone={!pingFailed && pingResult === 'pong' ? 'ok' : 'default'}>
                  {pingFailed
                    ? 'falhou'
                    : pingResult === 'pong'
                      ? 'funcionando'
                      : pingResult
                        ? 'atenção'
                        : 'testar'}
                </Badge>
              {/snippet}
              <p class="value" role={pingFailed ? 'alert' : undefined}>
                {pingFailed
                  ? 'O teste de comunicação falhou. Tente verificar de novo.'
                  : pingResult === 'pong'
                    ? 'A tela e o restante do app estão se falando.'
                    : pingResult
                      ? `O teste respondeu algo inesperado: ${pingResult}`
                      : 'Nenhum teste feito ainda.'}
              </p>
              <Button onclick={onCheckBridge}>Verificar comunicação</Button>
            </Card>
          </div>
        {:else if section === 'sobre'}
          <div class="glass-card">
            <div class="appearance-head">
              <img class="appearance-mascot" src="/tina.png" alt="Tina, a mascote oficial" />
              <div>
                <h4>Tina · Gestão Interpessoal</h4>
                <p class="detail">
                  Versão {info?.version ?? '…'}, rodando neste computador. Seus dados ficam
                  neste PC, sem serviço externo obrigatório.
                </p>
              </div>
            </div>
          </div>
          <div class="glass-card">
            <dl class="rows">
              <div class="row">
                <div>
                  <dt>Seus dados</dt>
                  <dd class="row-note">
                    Ficam neste PC. A senha é a trava do app; o banco ainda não é criptografado.
                  </dd>
                </div>
                <dd><Badge>Local</Badge></dd>
              </div>
              <div class="row">
                <div>
                  <dt>Modelos</dt>
                  <dd class="row-note">
                    Só NVIDIA NIM. A conversa é enviada pra NVIDIA quando a Tina responde.
                  </dd>
                </div>
                <dd><Badge>NVIDIA NIM</Badge></dd>
              </div>
              <div class="row">
                <div>
                  <dt>Autoridade</dt>
                  <dd class="row-note">Nada importante anda sem o seu sim.</dd>
                </div>
                <dd><Badge tone="ok">Você manda</Badge></dd>
              </div>
            </dl>
          </div>
        {/if}
      </section>
    </div>
  </div>
{/if}

<style>
  .sr-only {
    position: absolute; width: 1px; height: 1px; overflow: hidden;
    clip: rect(0 0 0 0); white-space: nowrap;
  }

  /* Fundo: app escurecido e desfocado atrás do vidro. */
  .scrim {
    position: fixed; inset: 0; z-index: 60;
    display: grid; place-items: center;
    padding: 1.5rem;
    background: color-mix(in srgb, var(--tina-text) 38%, transparent);
    backdrop-filter: blur(14px) saturate(1.4);
    -webkit-backdrop-filter: blur(14px) saturate(1.4);
    animation: scrim-in 0.22s ease;
  }
  .scrim.closing { animation: scrim-out 0.17s ease forwards; }

  /* Vidro: branco rosado translúcido, borda clara, brilho no topo. */
  .modal {
    display: flex;
    width: min(1060px, 100%);
    height: min(760px, 100%);
    border-radius: 1.6rem;
    border: 1px solid color-mix(in srgb, var(--tina-surface) 75%, transparent);
    background: color-mix(in srgb, var(--tina-surface-tint) 72%, transparent);
    backdrop-filter: blur(28px) saturate(1.6);
    -webkit-backdrop-filter: blur(28px) saturate(1.6);
    box-shadow:
      inset 0 1px 0 color-mix(in srgb, var(--tina-surface) 85%, transparent),
      0 30px 80px color-mix(in srgb, var(--tina-text) 32%, transparent);
    overflow: hidden;
    animation: modal-in 0.24s cubic-bezier(0.2, 0.9, 0.3, 1.05);
  }
  .modal.closing { animation: modal-out 0.17s ease forwards; }

  @keyframes scrim-in { from { opacity: 0; } }
  @keyframes scrim-out { to { opacity: 0; } }
  @keyframes modal-in { from { opacity: 0; transform: scale(0.965) translateY(10px); } }
  @keyframes modal-out { to { opacity: 0; transform: scale(0.975) translateY(6px); } }

  /* Lateral de seções, um tom acima do vidro do conteúdo. */
  .nav {
    width: 264px; flex: none;
    display: flex; flex-direction: column; gap: 0.9rem;
    padding: 1.4rem 1.1rem 1.1rem;
    background: color-mix(in srgb, var(--tina-surface-pink) 42%, transparent);
    border-right: 1px solid color-mix(in srgb, var(--tina-surface) 65%, transparent);
    min-height: 0;
  }
  .nav-head { display: flex; align-items: center; justify-content: space-between; }
  .nav-head h2 { margin: 0; font-size: 1.35rem; color: var(--tina-title); }
  .nav-head .nav-close { display: none; }

  .search {
    display: flex; align-items: center; gap: 0.5rem;
    padding: 0.55rem 0.85rem;
    border-radius: var(--tina-radius-pill);
    border: 1px solid color-mix(in srgb, var(--tina-surface) 70%, transparent);
    background: color-mix(in srgb, var(--tina-surface) 62%, transparent);
    color: var(--tina-text-soft);
  }
  .search input {
    flex: 1; min-width: 0; border: 0; background: transparent;
    font: inherit; font-size: 0.92rem; color: var(--tina-text); outline: none;
  }
  .search input::placeholder { color: var(--tina-text-soft); }
  .search:focus-within {
    border-color: var(--tina-border-strong);
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--tina-pink) 35%, transparent);
  }

  .sections { flex: 1; min-height: 0; overflow-y: auto; display: flex; flex-direction: column; gap: 0.15rem; }
  .group-label {
    margin: 0.85rem 0.6rem 0.3rem;
    font-size: 0.72rem; font-weight: 700; letter-spacing: 0.06em;
    text-transform: uppercase; color: var(--tina-text-soft);
  }
  .group-label:first-child { margin-top: 0.2rem; }
  .section-item {
    display: flex; align-items: center; gap: 0.65rem;
    padding: 0.6rem 0.7rem; width: 100%;
    border: 0; border-radius: var(--tina-radius-md);
    background: transparent; color: var(--tina-text);
    font: inherit; font-weight: 550; text-align: left; cursor: pointer;
  }
  .section-item:hover { background: color-mix(in srgb, var(--tina-surface) 55%, transparent); }
  .section-item.active {
    background: color-mix(in srgb, var(--tina-surface) 88%, transparent);
    color: var(--tina-pink-deep); font-weight: 700;
    box-shadow: var(--tina-shadow-card);
  }
  .section-item:focus-visible, .close:focus-visible, .back:focus-visible, .link-button:focus-visible {
    outline: 2px solid var(--tina-pink); outline-offset: 2px;
  }
  .section-label { flex: 1; min-width: 0; }
  .chevron { display: none; flex: none; color: var(--tina-text-soft); }
  .empty { margin: 1rem 0.6rem; color: var(--tina-text-muted); font-size: 0.9rem; line-height: 1.55; }
  .nav-foot { margin: 0 0.6rem; font-size: 0.78rem; color: var(--tina-text-soft); }

  /* Conteúdo da seção. */
  .content {
    flex: 1; min-width: 0; min-height: 0; overflow-y: auto;
    padding: 1.6rem 2rem 2.2rem;
    display: flex; flex-direction: column; gap: 1rem;
  }
  .content-head { display: flex; align-items: center; justify-content: space-between; }
  .back {
    display: none; align-items: center; gap: 0.25rem;
    border: 0; background: transparent; padding: 0.3rem 0;
    font: inherit; font-weight: 700; color: var(--tina-pink-deep); cursor: pointer;
  }
  .close {
    display: grid; place-items: center; flex: none;
    width: 2.1rem; height: 2.1rem; padding: 0;
    border: 1px solid color-mix(in srgb, var(--tina-surface) 70%, transparent);
    border-radius: 50%;
    background: color-mix(in srgb, var(--tina-surface) 72%, transparent);
    color: var(--tina-text-muted); cursor: pointer;
    box-shadow: var(--tina-shadow-card);
  }
  .close:hover { color: var(--tina-pink-deep); }
  .content-close { margin-left: auto; }
  .content-title { margin: -0.4rem 0 0; font-size: 1.5rem; color: var(--tina-title); }
  .content-intro { margin: -0.6rem 0 0.4rem; color: var(--tina-text-muted); line-height: 1.55; max-width: 42rem; }

  .glass-card {
    border-radius: 1.15rem;
    border: 1px solid color-mix(in srgb, var(--tina-surface) 72%, transparent);
    background: color-mix(in srgb, var(--tina-surface) 66%, transparent);
    box-shadow:
      inset 0 1px 0 color-mix(in srgb, var(--tina-surface) 85%, transparent),
      var(--tina-shadow-card);
    padding: 1.25rem 1.4rem;
    display: flex; flex-direction: column; gap: 0.8rem;
  }
  .glass-card h4 { margin: 0; font-size: 1rem; color: var(--tina-title); }
  .glass-card p { margin: 0; }

  /* Cards existentes (conta, diagnóstico) entram no mesmo vidro. */
  .content :global(.card) {
    /* Sem flex:none o card encolhe abaixo do conteúdo (min-height: 0
       tira o piso) e o formulário da chave vaza sobre o card seguinte. */
    flex: none;
    min-height: 0;
    border-radius: 1.15rem;
    border-color: color-mix(in srgb, var(--tina-surface) 72%, transparent);
    background: color-mix(in srgb, var(--tina-surface) 66%, transparent);
    box-shadow:
      inset 0 1px 0 color-mix(in srgb, var(--tina-surface) 85%, transparent),
      var(--tina-shadow-card);
  }
  .content :global(.settings) { max-width: none; }

  .detail { color: var(--tina-text-muted); line-height: 1.6; }
  .value { margin: 0; font-size: 1.05rem; line-height: 1.4; color: var(--tina-text); }
  .path {
    font-family: var(--tina-font-mono); font-size: 0.82rem;
    /* Quebra nas pastas (o <wbr> após cada separador); um trecho só
       parte no meio se for maior que a linha inteira. */
    overflow-wrap: break-word; color: var(--tina-text-pink);
  }

  .rows { margin: 0; display: flex; flex-direction: column; }
  .row {
    display: flex; align-items: center; justify-content: space-between; gap: 1.2rem;
    padding: 0.75rem 0;
    border-bottom: 1px solid color-mix(in srgb, var(--tina-border) 70%, transparent);
  }
  .row:first-child { padding-top: 0; }
  .row:last-child { border-bottom: 0; padding-bottom: 0; }
  .row dt { font-weight: 650; color: var(--tina-title); }
  .row dd { margin: 0; }
  .row-note { margin: 0.15rem 0 0; color: var(--tina-text-muted); font-size: 0.88rem; line-height: 1.5; }
  .row-value { flex: none; font-weight: 600; color: var(--tina-text); text-align: right; }

  .link-row {
    display: flex; align-items: center; justify-content: space-between; gap: 1.2rem;
  }
  .link-title { margin: 0; font-weight: 650; color: var(--tina-title); }
  .link-button {
    flex: none; padding: 0.6rem 1.1rem;
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-pill);
    background: var(--tina-surface); color: var(--tina-text);
    font-size: 0.85rem; font-weight: 600; text-decoration: none;
  }
  .link-button:hover { border-color: var(--tina-pink); color: var(--tina-pink-deep); }

  .appearance-head { display: flex; align-items: center; gap: 1.2rem; }
  .appearance-mascot { width: 4.5rem; height: 4.5rem; object-fit: contain; flex: none; }

  .diag-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(240px, 1fr)); gap: 1rem; }

  /* Mobile: folha quase cheia, lista primeiro, seção com voltar e X. */
  @media (max-width: 760px) {
    .scrim { padding: 0.7rem; }
    .modal { width: 100%; height: 100%; border-radius: 1.4rem; }
    .nav { width: 100%; border-right: 0; }
    .nav-head .nav-close { display: grid; }
    .chevron { display: block; }
    .content { display: none; padding: 1.2rem 1.15rem 1.8rem; }
    .modal.detail .nav { display: none; }
    .modal.detail .content { display: flex; }
    .back { display: inline-flex; }
    .content-title { font-size: 1.35rem; }
    .row, .link-row { flex-wrap: wrap; }
    .row-value { text-align: left; }
  }

  @media (prefers-reduced-motion: reduce) {
    .scrim, .modal, .scrim.closing, .modal.closing { animation: none; }
  }
</style>
