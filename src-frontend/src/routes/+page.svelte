<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke, Channel } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import Badge from '$lib/components/Badge.svelte';
  import Button from '$lib/components/Button.svelte';
  import Card from '$lib/components/Card.svelte';
  import ChatHistory from '$lib/components/ChatHistory.svelte';
  import ChatComposer from '$lib/components/ChatComposer.svelte';
  import PersonnelDirectory from '$lib/components/PersonnelDirectory.svelte';
  import DepartmentProposal from '$lib/components/DepartmentProposal.svelte';
  import OrganizationDirectory from '$lib/components/OrganizationDirectory.svelte';
  import OrganizationChart from '$lib/components/OrganizationChart.svelte';
  import AttentionInbox from '$lib/components/AttentionInbox.svelte';
  import ToolsDirectory from '$lib/components/ToolsDirectory.svelte';
  import ToolPlanCard from '$lib/components/ToolPlanCard.svelte';
  import PendingSummary from '$lib/components/PendingSummary.svelte';
  import OwnerGate from '$lib/components/OwnerGate.svelte';
  import SettingsModal from '$lib/components/SettingsModal.svelte';
  import NvidiaKeySettings from '$lib/components/NvidiaKeySettings.svelte';
  import FirstUseGuide from '$lib/components/FirstUseGuide.svelte';
  import { readFirstUseMarker, type FirstUseStep } from '$lib/first-use';
  import {
    isSettingsSectionId,
    type SettingsNavigateTarget,
    type SettingsSectionId
  } from '$lib/settings-modal';
  import { emptyOwnerStatus, type OwnerStatus } from '$lib/owner-gate';
  import { chatPendingSummary, EMPTY_PENDING_SUMMARY, type ChatPendingSummary } from '$lib/chat/pending';
  import { greetingForHour, QUICK_SUGGESTIONS } from '$lib/chat/shell';
  import { buildOrganizationOverview, type OrganizationOverview } from '$lib/command-center';
  import {
    OUTCOME_LABELS,
    performanceCentralMetrics,
    type PerformanceCentralMetrics
  } from '$lib/performance';
  import {
    STATE_LABELS,
    formatInstant,
    supervisionCentralMetrics,
    supervisionCentralSummary,
    type SupervisionCentralMetrics
  } from '$lib/supervision';

  type BootstrapInfo = {
    version: string;
    databasePath: string;
    databaseReady: boolean;
    message: string;
  };

  let info = $state<BootstrapInfo | null>(null);
  let error = $state<string | null>(null);
  let pingResult = $state<string | null>(null);
  let readyEvent = $state(false);

  let ownerStatus = $state<OwnerStatus | null>(null);
  let ownerBusy = $state(false);
  let ownerError = $state<string | null>(null);

  // Estado forçado da tela de portão só em desenvolvimento (vite dev),
  // para screenshot visual conferido: ?gate=login|locked|setup|kit|recover|reset
  const gatePreviewMode = import.meta.env.DEV
    ? new URLSearchParams(window.location.search).get('gate')
    : null;
  const gatePreview = gatePreviewMode
    ? { mode: gatePreviewMode, recoveryKey: 'K7QX-3M9P-T2WD-8H4N-Z6RB-5FJC-9K2M-Q8XD' }
    : undefined;
  function gatePreviewStatus(): OwnerStatus {
    const base = emptyOwnerStatus(gatePreviewMode !== 'setup' && gatePreviewMode !== 'kit');
    return {
      ...base,
      displayName: base.configured ? 'Vitor' : null,
      attemptsRemaining: gatePreviewMode === 'locked' ? 0 : 5,
      lockedUntil:
        gatePreviewMode === 'locked' ? Math.floor(Date.now() / 1000) + 754 : null,
      recoveryConfigured: base.configured,
      recoveryAttemptsRemaining: base.configured ? 5 : null
    };
  }

  type ChatSession = { id: string; title: string; created_at: string };
  type ChatMessage = { id: string; role: string; content: string; created_at: string; tool_call_id?: string | null; tool_calls_json?: string | null };
  type ChatLimits = { maxUserMessageBytes: number };
  let chats = $state<ChatSession[]>([]);
  let selected = $state('');
  let messages = $state<ChatMessage[]>([]);
  let draft = $state('');
  let partial = $state('');
  let chatBusy = $state(false);
  let chatLoading = $state(false);
  let renameDraft = $state('');
  let renaming = $state(false);
  let chatError = $state('');
  let apiKey = $state('');
  let hasKey = $state(false);
  let chatEpoch = 0;
  let ownerEpoch = 0;
  let sessionCheckRunning = false;
  let generating = $state(false);
  let cancelling = $state(false);
  let retryMessageId = $state('');
  let runId = '';
  let pendingSend: { sessionId: string; messageId: string; content: string; title: string; creating: boolean } | null = $state(null);
  let retryAvailable = $derived(!!retryMessageId && messages.at(-1)?.id === retryMessageId && messages.at(-1)?.role === 'user');
  let chatLimits = $state<ChatLimits>({ maxUserMessageBytes: 4032 });
  let view = $state<'chat' | 'central' | 'pessoal' | 'organizations' | 'org-chart' | 'inbox' | 'tools'>('chat');
  // Ajustes não é view: é modal sobre a tela atual.
  // Primeiro uso guiado: quem já concluiu nem passa pela conferência;
  // os demais casos o guia decide pelos dados reais (ver $lib/first-use).
  const firstUsePreviewMode = import.meta.env.DEV
    ? new URLSearchParams(window.location.search).get('primeiro-uso')
    : null;
  const firstUsePreview: FirstUseStep | undefined =
    firstUsePreviewMode === 'chave' ||
    firstUsePreviewMode === 'organizacao' ||
    firstUsePreviewMode === 'funcionario' ||
    firstUsePreviewMode === 'modelo' ||
    firstUsePreviewMode === 'pronto'
      ? firstUsePreviewMode
      : undefined;
  const otherPreviewMode = import.meta.env.DEV
    ? new URLSearchParams(window.location.search).has('shell') ||
      new URLSearchParams(window.location.search).has('gate')
    : false;
  let firstUseDone = $state(
    otherPreviewMode ||
      (!firstUsePreview && readFirstUseMarker(window.localStorage) === 'concluido')
  );
  function finishFirstUse(prefill?: string) {
    firstUseDone = true;
    if (prefill && !draft) draft = prefill;
    refreshPending();
  }
  let settingsOpen = $state(false);
  let settingsInitialSection = $state<SettingsSectionId | null>(null);
  let sidebarOpen = $state(true);

  // Estado forçado do shell só em desenvolvimento (vite dev), para
  // screenshot visual conferido com dados de exemplo:
  // ?shell=inicio|conversa|plano|ajustes (plano = conversa com plano longo
  // de exemplo na área de decisão rolável; ajustes abre o modal de
  // Ajustes, com &secao=geral|conta|nvidia|... pra seção inicial).
  // Nunca entra no build de produção.
  const shellPreviewMode = import.meta.env.DEV
    ? new URLSearchParams(window.location.search).get('shell')
    : null;
  function applyShellPreview() {
    ownerStatus = {
      ...emptyOwnerStatus(true),
      unlocked: true,
      displayName: 'Vitor',
      recoveryConfigured: true
    };
    info = {
      version: '0.1.0',
      databasePath: 'C:\\Users\\Vitor\\AppData\\Roaming\\tina\\tina.db',
      databaseReady: true,
      message: 'Tina inicializada localmente'
    };
    readyEvent = true;
    if (shellPreviewMode === 'ajustes') {
      const secao = new URLSearchParams(window.location.search).get('secao');
      settingsInitialSection = isSettingsSectionId(secao) ? secao : null;
      settingsOpen = true;
    }
    hasKey = true;
    pendingSummary = EMPTY_PENDING_SUMMARY;
    pendingLoaded = true;
    chats = [
      { id: 'preview-1', title: 'Organizando minha vida pessoal, contas e compromissos', created_at: '' },
      { id: 'preview-2', title: 'olá tina', created_at: '' },
      { id: 'preview-3', title: 'Olá! Quero conhecer você. Quem é você e o que faz?', created_at: '' },
      { id: 'preview-4', title: 'Olá tina, você está funcionando?', created_at: '' },
      { id: 'preview-5', title: 'Pendências da equipe desta semana', created_at: '' },
      { id: 'preview-6', title: 'Resumo da caixa de entrada de hoje', created_at: '' }
    ];
    if (shellPreviewMode === 'conversa' || shellPreviewMode === 'plano') {
      selected = 'preview-1';
      messages = [
        {
          id: 'preview-m1', role: 'user', created_at: '',
          content: 'Estou tendo dificuldades para organizar minha vida pessoal. Minhas contas, compromissos e responsabilidades estão ficando desorganizados, e não sei por onde começar.'
        },
        {
          id: 'preview-m2', role: 'assistant', created_at: '',
          content: 'Vamos por partes, Vitor. Primeiro eu levanto o que está aberto hoje, **contas, compromissos e responsabilidades**, e separo o que é urgente do que só está fazendo barulho.\n\nDepois a gente monta uma ordem simples pra semana, com no máximo três frentes por vez, e eu fico de olho nas pendências pra nada vencer sem você ver.\n\nQuer começar pelas contas do mês ou pelos compromissos desta semana?'
        }
      ];
    }
  }

  // Comando Central: métricas agregadas de avaliação da instalação.
  let centralMetrics = $state<PerformanceCentralMetrics | null>(null);
  let centralLoading = $state(false);
  let centralError = $state('');

  // Comando Central: quadro de supervisão da equipe (issue #158).
  let supervisionMetrics = $state<SupervisionCentralMetrics | null>(null);
  let supervisionError = $state('');
  let organizationOverview = $state<OrganizationOverview[]>([]);
  let organizationOverviewError = $state('');

  async function loadCentral() {
    if (!ownerStatus?.unlocked || centralLoading) return;
    centralLoading = true;
    centralError = '';
    supervisionError = '';
    organizationOverviewError = '';
    try {
      const companies = await invoke<{ id: string; name: string; status: string }[]>('list_companies');
      const employees = await invoke<import('$lib/personnel').EmployeeDirectoryEntry[]>('list_employee_directory');
      const snapshots = await Promise.all(companies.map(company =>
        invoke<import('$lib/supervision').OperationalSnapshot[]>('list_company_operational_states', { companyId: company.id })
      ));
      organizationOverview = buildOrganizationOverview(companies, employees, snapshots);
    } catch (cause) {
      organizationOverviewError = String(cause);
    }
    try {
      centralMetrics = await performanceCentralMetrics();
    } catch (cause) {
      centralError = String(cause);
    }
    try {
      supervisionMetrics = await supervisionCentralMetrics();
    } catch (cause) {
      supervisionError = String(cause);
    } finally {
      centralLoading = false;
    }
  }

  function openCentral() {
    view = 'central';
    void loadCentral();
  }

  type View = typeof view;
  const NAV_ITEMS: { id: View; label: string; icon: string }[] = [
    { id: 'chat', label: 'Chat', icon: 'M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z' },
    { id: 'central', label: 'Comando Central', icon: 'M3 3h7v7H3zM14 3h7v7h-7zM14 14h7v7h-7zM3 14h7v7H3z' },
    { id: 'organizations', label: 'Organizações', icon: 'M4 21V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v16M2 21h20M9 7h2M9 11h2M9 15h2' },
    { id: 'org-chart', label: 'Organograma', icon: 'M12 3v4M12 7H6a2 2 0 0 0-2 2v2M12 7h6a2 2 0 0 1 2 2v2M12 7v4M4 15h4v4H4zM10 15h4v4h-4zM16 15h4v4h-4zM9 3h6v4H9z' },
    { id: 'inbox', label: 'Caixa de entrada', icon: 'M3 6h18v12H3zM3 7l9 6 9-6' },
    { id: 'tools', label: 'Tools', icon: 'M14.7 6.3a4.5 4.5 0 0 0-6 6L3 18l3 3 5.7-5.7a4.5 4.5 0 0 0 6-6L14 13l-3-3 3.7-3.7z' },
    { id: 'pessoal', label: 'Pessoal', icon: 'M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z' }
  ];
  const VIEW_TITLES: Record<View, string> = {
    chat: 'Chat', central: 'Comando Central', organizations: 'Organizações',
    'org-chart': 'Organograma', inbox: 'Caixa de entrada', tools: 'Tools',
    pessoal: 'Pessoal'
  };

  function closeSidebarOnMobile() {
    if (window.innerWidth <= 760) sidebarOpen = false;
  }

  function openSettings() {
    settingsInitialSection = null;
    settingsOpen = true;
    closeSidebarOnMobile();
  }

  function navigateFromSettings(target: SettingsNavigateTarget) {
    settingsOpen = false;
    goView(target);
  }

  function goView(next: View) {
    if (next === 'central') openCentral();
    else view = next;
    closeSidebarOnMobile();
  }

  function newChat() {
    if (chatBusy || chatLoading || pendingSend) return;
    chatEpoch++;
    view = 'chat';
    selected = '';
    messages = [];
    partial = '';
    draft = '';
    retryMessageId = '';
    chatError = '';
    renaming = false;
    renameDraft = '';
    closeSidebarOnMobile();
  }

  function openChatFromSidebar(id: string) {
    view = 'chat';
    closeSidebarOnMobile();
    void openChat(id);
  }

  // Sugestão rápida: preenche o composer e envia pelo fluxo de chat
  // existente. Sem chave salva, só preenche, sem fingir envio.
  function useSuggestion(prompt: string) {
    if (chatBusy || chatLoading || pendingSend) return;
    draft = prompt;
    if (hasKey && !shellPreviewMode) void sendChat();
  }

  let ownerName = $derived(ownerStatus?.displayName?.trim() ?? '');
  let greetingWord = $derived(greetingForHour(new Date().getHours()));
  let selectedTitle = $derived(chats.find((chat) => chat.id === selected)?.title ?? '');
  let isChatHome = $derived(view === 'chat' && !selected);
  let initialGreeting = $derived.by(() => {
    const name = ownerStatus?.displayName?.trim();
    return name
      ? `Olá, ${name}. Eu sou a Tina. Como posso ajudar você hoje?`
      : 'Olá! Eu sou a Tina. Como posso ajudar você hoje?';
  });

  // Resumo proativo de pendências reais da abertura do chat (#21):
  // carregado uma vez por sessão desbloqueada e atualizado só após
  // eventos que mudam as filas (decisão de proposta/plano, nova
  // geração) — remontar a tela ou trocar de conversa não duplica a
  // consulta nem o resumo.
  let pendingSummary = $state<ChatPendingSummary | null>(null);
  let pendingLoading = $state(false);
  let pendingError = $state('');
  let pendingLoaded = false;

  async function loadPending(force = false) {
    if (!ownerStatus?.unlocked || pendingLoading) return;
    if (pendingLoaded && !force) return;
    const epoch = ownerEpoch;
    pendingLoading = true;
    try {
      const summary = await chatPendingSummary();
      if (epoch !== ownerEpoch || !ownerStatus?.unlocked) return;
      pendingSummary = summary;
      pendingLoaded = true;
      pendingError = '';
    } catch (cause) {
      if (epoch === ownerEpoch && ownerStatus?.unlocked) pendingError = String(cause);
    } finally {
      if (epoch === ownerEpoch) pendingLoading = false;
    }
  }

  function refreshPending() {
    void loadPending(true);
  }

  async function loadChat() {
    if (chatBusy || chatLoading || !ownerStatus?.unlocked) return;
    const epoch = ++chatEpoch;
    chatLoading = true;
    try {
      const [list, keyAvailable, limits] = await Promise.all([
        invoke<ChatSession[]>('chat_list'),
        invoke<boolean>('chat_has_key'),
        invoke<ChatLimits>('chat_limits')
      ]);
      if (epoch !== chatEpoch || !ownerStatus?.unlocked) return;
      const id = list.find((chat) => chat.id === selected)?.id ?? list[0]?.id ?? '';
      const history = id ? await invoke<ChatMessage[]>('chat_history', { sessionId: id }) : [];
      if (epoch !== chatEpoch || !ownerStatus?.unlocked) return;
      chats = list;
      hasKey = keyAvailable;
      chatLimits = limits;
      selected = id;
      messages = history;
      partial = '';
      retryMessageId = '';
      chatError = '';
      void loadPending();
    } catch (cause) { if (epoch === chatEpoch) chatError = String(cause); }
    finally { if (epoch === chatEpoch) chatLoading = false; }
  }

  async function openChat(id: string) {
    if (chatBusy || chatLoading || !ownerStatus?.unlocked) return;
    const epoch = ++chatEpoch;
    chatLoading = true;
    try {
      const history = await invoke<ChatMessage[]>('chat_history', { sessionId: id });
      if (epoch !== chatEpoch || !ownerStatus?.unlocked) return;
      selected = id;
      messages = history;
      partial = '';
      draft = '';
      retryMessageId = '';
      renaming = false;
      renameDraft = '';
      chatError = '';
    } catch (cause) { if (epoch === chatEpoch) chatError = String(cause); }
    finally { if (epoch === chatEpoch) chatLoading = false; }
  }

  async function renameChat(event: SubmitEvent) {
    event.preventDefault();
    if (chatBusy || chatLoading || !selected || !renameDraft.trim() || !ownerStatus?.unlocked) return;
    const epoch = chatEpoch;
    const id = selected;
    chatLoading = true;
    chatError = '';
    try {
      const updated = await invoke<ChatSession>('chat_rename', { sessionId: id, title: renameDraft });
      if (epoch !== chatEpoch || !ownerStatus?.unlocked) return;
      chats = chats.map((chat) => chat.id === id ? updated : chat);
      renaming = false;
      renameDraft = '';
    } catch (cause) { if (epoch === chatEpoch) chatError = String(cause); }
    finally { if (epoch === chatEpoch) chatLoading = false; }
  }

  async function saveKey(event: SubmitEvent) {
    event.preventDefault();
    if (chatBusy || chatLoading || !ownerStatus?.unlocked || !apiKey.trim()) return;
    const epoch = chatEpoch;
    const key = apiKey;
    apiKey = '';
    chatLoading = true;
    try {
      await invoke('chat_set_key', { key });
      if (epoch !== chatEpoch || !ownerStatus?.unlocked) return;
      hasKey = true;
      chatError = '';
    } catch (cause) { if (epoch === chatEpoch) chatError = String(cause); }
    finally { if (epoch === chatEpoch) chatLoading = false; }
  }

  async function generateAnswer(sessionId: string, userId: string, epoch: number) {
    const id = crypto.randomUUID();
    runId = id;
    retryMessageId = '';
    const onDelta = new Channel<string>();
    onDelta.onmessage = (delta) => {
      if (epoch === chatEpoch && generating && !cancelling) partial += delta;
    };
    try {
      await invoke('chat_prepare', { runId: id });
      if (epoch !== chatEpoch) return;
      generating = true;
      const answer = await invoke<ChatMessage>('chat_generate', { sessionId, runId: id, onDelta });
      if (epoch === chatEpoch) {
        messages = [...messages.filter((m) => m.id !== answer.id), answer];
        chatError = '';
        // A geração pode ter criado proposta ou plano: as filas de
        // pendências mudaram.
        refreshPending();
      }
    } catch (cause) {
      if (epoch !== chatEpoch) return;
      chatError = cancelling ? 'Resposta interrompida.' : String(cause);
      // Reconcile persisted history before offering retry. IPC failure could
      // have occurred after a successful write; never append the user again.
      try {
        const history = await invoke<ChatMessage[]>('chat_history', { sessionId });
        if (epoch !== chatEpoch) return;
        messages = history;
        const last = history.at(-1);
        if (last?.id === userId && last.role === 'user') retryMessageId = userId;
        else if (last?.role === 'assistant') chatError = '';
      } catch {
        if (epoch === chatEpoch) chatError += ' Não foi possível confirmar o histórico. Reabra a conversa antes de tentar novamente.';
      }
    } finally {
      await invoke('chat_cancel', { runId: id }).catch(() => {});
      if (epoch === chatEpoch) { runId = ''; generating = false; cancelling = false; partial = ''; }
    }
  }

  async function sendChat() {
    if (chatBusy || chatLoading || !ownerStatus?.unlocked || !draft.trim() || !hasKey) return;
    chatBusy = true;
    chatError = '';
    retryMessageId = '';
    partial = '';
    const epoch = chatEpoch;
    const content = draft;
    const maxBytes = chatLimits.maxUserMessageBytes;
    if (new TextEncoder().encode(content).length > maxBytes) {
      chatError = `Mensagem extensa demais. Divida o texto em partes de até ${maxBytes.toLocaleString('pt-BR')} bytes.`;
      chatBusy = false;
      return;
    }
    const attempt = pendingSend ?? {
      sessionId: selected || crypto.randomUUID(),
      messageId: crypto.randomUUID(),
      content,
      title: Array.from(content.trim()).slice(0, 80).join(''),
      creating: !selected
    };
    if (attempt.content !== content) {
      chatError = 'Confirme primeiro o envio anterior sem alterar o texto.';
      chatBusy = false;
      return;
    }
    pendingSend = attempt;
    try {
      if (attempt.creating) {
        const session = await invoke<ChatSession>('chat_create', { title: attempt.title, requestId: attempt.sessionId });
        if (epoch !== chatEpoch) return;
        selected = session.id;
        chats = [session, ...chats.filter((c) => c.id !== session.id)];
        pendingSend = { ...attempt, creating: false };
      }
      const sessionId = attempt.sessionId;
      const message = await invoke<ChatMessage>('chat_append', { sessionId, content, requestId: attempt.messageId });
      if (epoch !== chatEpoch) return;
      messages = [...messages.filter((m) => m.id !== message.id), message];
      pendingSend = null;
      draft = '';
      await generateAnswer(sessionId, message.id, epoch);
    } catch (cause) {
      if (epoch === chatEpoch) chatError = String(cause) + ' Tente o mesmo envio novamente; a tentativa mantém seu identificador.';
    } finally {
      if (epoch === chatEpoch) { partial = ''; chatBusy = false; }
    }
  }

  async function retryChat() {
    if (!retryAvailable || chatBusy || chatLoading || !selected || !hasKey || !ownerStatus?.unlocked) return;
    const epoch = chatEpoch;
    const sessionId = selected;
    const userId = retryMessageId;
    chatBusy = true;
    chatError = '';
    retryMessageId = '';
    try {
      const history = await invoke<ChatMessage[]>('chat_history', { sessionId });
      if (epoch !== chatEpoch) return;
      messages = history;
      if (history.at(-1)?.id !== userId || history.at(-1)?.role !== 'user') {
        chatError = 'O histórico mudou. Nenhuma mensagem foi reenviada.';
        return;
      }
      await generateAnswer(sessionId, userId, epoch);
    } catch (cause) {
      if (epoch === chatEpoch) chatError = String(cause);
    } finally {
      if (epoch === chatEpoch) { partial = ''; chatBusy = false; }
    }
  }

  async function cancelChat() {
    if (!generating || cancelling) return;
    const epoch = chatEpoch;
    cancelling = true;
    try { await invoke('chat_cancel', { runId }); }
    catch (cause) {
      if (epoch === chatEpoch) { chatError = String(cause); cancelling = false; }
    }
  }

  function clearPrivateState() {
    chatEpoch++;
    chats = []; messages = []; selected = ''; partial = ''; draft = ''; apiKey = '';
    hasKey = false; chatBusy = false; chatLoading = false; generating = false;
    cancelling = false; retryMessageId = ''; runId = ''; renaming = false; renameDraft = '';
    chatError = ''; info = null; pendingSend = null;
    centralMetrics = null; centralLoading = false; centralError = '';
    supervisionMetrics = null; supervisionError = '';
    pendingSummary = null; pendingLoading = false; pendingError = ''; pendingLoaded = false;
    view = 'chat';
    settingsOpen = false;
    firstUseDone =
      !firstUsePreview && readFirstUseMarker(window.localStorage) === 'concluido';
  }

  async function verifySession() {
    if (ownerBusy || sessionCheckRunning || !ownerStatus?.unlocked) return;
    sessionCheckRunning = true;
    const epoch = ownerEpoch;
    try {
      const status = await invoke<OwnerStatus>('owner_status');
      if (epoch !== ownerEpoch) return;
      if (!status.unlocked) {
        ownerBusy = true;
        ownerEpoch++;
        clearPrivateState();
        ownerStatus = status;
        ownerError = 'Sua sessão expirou. Entre novamente.';
        await invoke('lock_owner').catch(() => {});
        ownerBusy = false;
      }
    } catch {
      if (epoch !== ownerEpoch) return;
      ownerBusy = true;
      ownerEpoch++;
      clearPrivateState();
      ownerStatus = emptyOwnerStatus();
      ownerError = 'Não foi possível verificar a sessão. Entre novamente.';
      await invoke('lock_owner').catch(() => {});
      ownerBusy = false;
    } finally {
      sessionCheckRunning = false;
    }
  }

  async function refreshOwner() {
    const epoch = ownerEpoch;
    try {
      const status = await invoke<OwnerStatus>('owner_status');
      if (epoch !== ownerEpoch) return;
      if (!status.unlocked) clearPrivateState();
      ownerStatus = status;
      ownerError = null;
      if (status.unlocked) await loadChat();
    } catch (cause) {
      if (epoch !== ownerEpoch) return;
      clearPrivateState();
      ownerStatus = null;
      ownerError = String(cause);
    }
  }

  async function handleAuthenticated() {
    ownerEpoch++;
    ownerError = null;
    await refreshOwner();
    await loadBootstrap();
  }

  async function lockOwner() {
    if (ownerBusy || shellPreviewMode) return;
    ownerBusy = true;
    ownerEpoch++;
    clearPrivateState();
    ownerStatus = emptyOwnerStatus();
    try {
      await invoke('lock_owner');
      await refreshOwner();
      await loadBootstrap();
    } catch (cause) {
      ownerError = String(cause);
    } finally {
      ownerBusy = false;
    }
  }

  async function loadBootstrap() {
    try {
      const epoch = ownerEpoch;
      const result = await invoke<BootstrapInfo>('bootstrap');
      if (epoch !== ownerEpoch) return;
      info = result;
      error = null;
    } catch (cause) {
      error = String(cause);
    }
  }

  async function checkBridge() {
    if (shellPreviewMode) {
      pingResult = 'pong';
      return;
    }
    try {
      pingResult = await invoke<string>('ping');
      error = null;
    } catch (cause) {
      error = String(cause);
    }
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    listen('tina://ready', () => {
      readyEvent = true;
      void loadBootstrap();
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });

    sidebarOpen = window.innerWidth > 760;
    if (firstUsePreview) {
      // Screenshot do primeiro uso guiado (vite dev):
      // ?primeiro-uso=chave|organizacao|funcionario|modelo|pronto
      ownerStatus = {
        ...emptyOwnerStatus(true),
        unlocked: true,
        displayName: 'Vitor',
        recoveryConfigured: true
      };
      return () => {
        disposed = true;
        unlisten?.();
      };
    }
    if (shellPreviewMode === 'inicio' || shellPreviewMode === 'conversa' || shellPreviewMode === 'plano' || shellPreviewMode === 'ajustes') {
      applyShellPreview();
      if (shellPreviewMode === 'plano') {
        // Screenshot do plano longo já rolado até os botões de decisão.
        requestAnimationFrame(() => {
          const area = document.querySelector('.decision-scroll');
          if (area) area.scrollTop = area.scrollHeight;
        });
      }
      return () => {
        disposed = true;
        unlisten?.();
      };
    }
    if (gatePreview) {
      ownerStatus = gatePreviewStatus();
      return () => {
        disposed = true;
        unlisten?.();
      };
    }
    void loadBootstrap();
    void refreshOwner();
    const interval = window.setInterval(() => void verifySession(), 1000);
    const onFocus = () => void verifySession();
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onFocus);

    return () => {
      disposed = true;
      window.clearInterval(interval);
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onFocus);
      unlisten?.();
    };
  });
</script>

<svelte:head>
  <title>Tina — Inteligência Pessoal</title>
  <link rel="icon" href="/tina.png" />
</svelte:head>

{#if !ownerStatus?.unlocked}
  <OwnerGate
    status={ownerStatus}
    refreshStatus={refreshOwner}
    onAuthenticated={handleAuthenticated}
    entryNotice={ownerError}
    preview={gatePreview}
  />
{:else if !firstUseDone}
  <FirstUseGuide
    ownerName={ownerStatus.displayName ?? ''}
    onDone={finishFirstUse}
    onKeyChanged={(configured) => (hasKey = configured)}
    preview={firstUsePreview}
  />
{:else}
<main class="shell" class:sidebar-open={sidebarOpen}>
  {#if sidebarOpen}
    <button class="backdrop" type="button" aria-label="Fechar menu" onclick={() => (sidebarOpen = false)}></button>
  {/if}
  <aside class="sidebar" aria-label="Navegação e conversas" inert={!sidebarOpen}>
    <div class="sidebar-brand">
      <img class="brand-mascot" src="/tina.png" alt="" aria-hidden="true" />
      <div class="brand-text">
        <strong>Tina</strong>
        <span>Gestão interpessoal</span>
      </div>
      <button class="icon-btn" type="button" aria-label="Recolher menu" title="Recolher menu" onclick={() => (sidebarOpen = false)}>
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M9 4v16" /></svg>
      </button>
    </div>

    <button class="new-chat" type="button" disabled={chatBusy || chatLoading || !!pendingSend} onclick={newChat}>
      <span class="new-chat-plus" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg>
      </span>
      Nova conversa
    </button>

    <nav class="app-nav" aria-label="Navegação principal">
      {#each NAV_ITEMS as item (item.id)}
        <button type="button" class:active={view === item.id} aria-current={view === item.id ? 'page' : undefined} onclick={() => goView(item.id)}>
          <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={item.icon} /></svg>
          <span class="nav-label">{item.label}</span>
          {#if item.id === 'inbox' && pendingSummary && pendingSummary.total > 0}
            <span class="nav-count" aria-label="{pendingSummary.total} pendências">{pendingSummary.total}</span>
          {/if}
        </button>
      {/each}
    </nav>

    <h2 class="conversations-title">Conversas</h2>
    <div class="conversations">
      {#each chats as chat (chat.id)}
        <button
          type="button"
          class="conversation"
          class:active={selected === chat.id && view === 'chat'}
          disabled={chatBusy || chatLoading || !!pendingSend}
          aria-pressed={selected === chat.id}
          title={chat.title}
          onclick={() => openChatFromSidebar(chat.id)}
        >{chat.title}</button>
      {/each}
      {#if chats.length === 0}
        <p class="conversations-empty">Nenhuma conversa ainda.</p>
      {/if}
    </div>

    <div class="sidebar-footer">
      <button type="button" class="nav-item" class:active={settingsOpen} aria-haspopup="dialog" onclick={openSettings}>
        <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M2 14h4M10 8h4M18 16h4" /></svg>
        <span class="nav-label">Ajustes</span>
      </button>
      <div class="profile">
        <span class="avatar" aria-hidden="true">{(ownerName || 'T').slice(0, 1).toUpperCase()}</span>
        <div class="profile-text">
          <strong>{ownerName || 'Proprietário'}</strong>
          <span>{info ? `v${info.version}` : 'conectando…'} · local</span>
        </div>
      </div>
    </div>
  </aside>

  <div class="content">
    <header class="topbar">
      <button class="icon-btn menu-btn" type="button" aria-label="Abrir menu" title="Abrir menu" onclick={() => (sidebarOpen = true)}>
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M9 4v16" /></svg>
      </button>
      {#if view === 'chat' && selected}
        {#if renaming}
          <form class="rename-form" onsubmit={renameChat}>
            <label class="sr-only" for="chat-title">Nome da conversa</label>
            <input id="chat-title" required maxlength="120" bind:value={renameDraft} disabled={chatLoading || chatBusy} />
            <button type="submit" disabled={chatLoading || chatBusy || !renameDraft.trim()}>Salvar nome</button>
            <button type="button" disabled={chatLoading} onclick={() => { renaming = false; renameDraft = ''; }}>Cancelar</button>
          </form>
        {:else}
          <h1 class="topbar-title" title={selectedTitle}>{selectedTitle}</h1>
          <button
            class="icon-btn"
            type="button"
            aria-label="Renomear conversa"
            title="Renomear conversa"
            disabled={chatBusy || chatLoading || !!pendingSend}
            onclick={() => { renameDraft = selectedTitle; renaming = true; }}
          >
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M17 3a2.8 2.8 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5z" /></svg>
          </button>
        {/if}
      {:else if view !== 'chat'}
        <h1 class="topbar-title">{VIEW_TITLES[view]}</h1>
      {/if}
      <div class="topbar-actions">
        <span class="pill version-pill">{info ? `v${info.version}` : 'conectando…'}</span>
        <button class="lock-btn" type="button" aria-label="Bloquear" title="Bloquear" onclick={() => void lockOwner()}>
          <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><rect x="4" y="11" width="16" height="10" rx="2" /><path d="M8 11V7a4 4 0 0 1 8 0v4" /></svg>
          <span class="lock-label">Bloquear</span>
        </button>
      </div>
    </header>

    {#snippet keyForm()}
      {#if !hasKey}
        <form class="key-form" onsubmit={saveKey}>
          <label for="nvidia-key">Chave NVIDIA NIM</label>
          <div class="key-row">
            <input id="nvidia-key" type="password" autocomplete="off" required disabled={chatLoading || chatBusy} bind:value={apiKey} />
            <button type="submit" disabled={chatLoading || chatBusy || !apiKey.trim()}>Salvar no cofre Windows</button>
          </div>
        </form>
      {/if}
    {/snippet}

    {#snippet chatAlerts()}
      {#if chatError}<p role="alert" class="error">{chatError}</p>{/if}
      {#if retryAvailable && !chatBusy}
        <button class="retry-btn" type="button" disabled={chatLoading || !hasKey} onclick={retryChat}>Tentar resposta novamente</button>
      {/if}
    {/snippet}

    {#if view === 'chat'}
      {#if isChatHome}
        <section class="chat-home" aria-label="Chat da Tina">
          <div class="home-inner">
            <img class="home-mascot" src="/tina.png" alt="Tina" />
            <h1 class="home-greeting">{greetingWord}{#if ownerName}, <span>{ownerName}</span>{/if}</h1>
            <p class="home-subtitle">O que vamos organizar hoje?</p>
            {@render keyForm()}
            <ChatComposer bind:draft disabled={chatLoading || !hasKey} readOnly={!!pendingSend} busy={chatBusy} {generating} {cancelling} placeholder="Pergunte qualquer coisa à Tina…" onSend={sendChat} onCancel={cancelChat} />
            <div class="suggestions" aria-label="Sugestões rápidas">
              {#each QUICK_SUGGESTIONS as suggestion (suggestion.label)}
                <button type="button" disabled={chatBusy || chatLoading || !!pendingSend} onclick={() => useSuggestion(suggestion.prompt)}>{suggestion.label}</button>
              {/each}
            </div>
            {@render chatAlerts()}
            <PendingSummary summary={pendingSummary} loading={pendingLoading} error={pendingError} onRetry={refreshPending} />
          </div>
        </section>
      {:else}
        <section class="chat-column" aria-label="Chat da Tina">
          <PendingSummary summary={pendingSummary} loading={pendingLoading} error={pendingError} onRetry={refreshPending} />
          {#key selected}
            <ChatHistory {messages} {partial} loading={chatLoading} {generating} {cancelling} greeting={initialGreeting} />
          {/key}
          {#if shellPreviewMode === 'plano'}
            <!-- Plano longo só de exemplo (vite dev) para conferir a área
                 de decisão rolável com os botões alcançáveis. -->
            <div class="decision-scroll">
              <Card title="Plano de ações da Tina">
                {#snippet badge()}<Badge tone="ok">Aguardando autorização</Badge>{/snippet}
                <p style="margin: 0 0 .4rem">14 ação(ões) em sequência · até 20 chamadas · até 6 rodadas · estimativa de 12000 tokens.</p>
                <ol style="margin: .6rem 0; padding-left: 1.25rem; display: grid; gap: .55rem">
                  {#each Array.from({ length: 14 }, (_, i) => i) as step (step)}
                    <li style="padding: .45rem .6rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-pill); background: var(--tina-surface-tint)">
                      <p style="margin: 0"><strong>{step + 1}. Criar tarefa de exemplo {step + 1}</strong> <span style="color: var(--tina-text-muted); font-size: .78rem">pendente</span></p>
                      <p style="margin: .2rem 0 0; font-size: .84rem">Efeito de exemplo da etapa {step + 1}: registro criado no banco local somente após a sua autorização, sem repetir etapas já concluídas.</p>
                    </li>
                  {/each}
                </ol>
                <p style="color: var(--tina-text-muted); font-size: .82rem">Nenhuma ação será executada antes da sua autorização. Etapas já concluídas nunca são repetidas; falhas parciais não desfazem efeitos gravados.</p>
                <div style="display: flex; flex-wrap: wrap; gap: .5rem">
                  <Button>Aprovar e executar</Button>
                  <Button variant="secondary">Recusar</Button>
                  <Button variant="secondary">Cancelar</Button>
                  <Button variant="secondary">Substituir explicitamente</Button>
                </div>
              </Card>
            </div>
          {:else if selected && !shellPreviewMode}
            <!-- Cartões de decisão com teto de altura e rolagem própria:
                 plano/proposta longa nunca empurra os botões nem o
                 composer para fora da tela. -->
            <div class="decision-scroll"><ToolPlanCard sessionId={selected} lastMessageId={messages.at(-1)?.id ?? ''} ondecision={(message) => { messages = [...messages.filter(m => m.id !== message.id), message]; refreshPending(); }} /><DepartmentProposal sessionId={selected} lastMessageId={messages.at(-1)?.id ?? ''} ondecision={(message) => { messages = [...messages.filter(m => m.id !== message.id), message]; refreshPending(); }} /></div>
          {/if}
          {@render chatAlerts()}
          {@render keyForm()}
          <div class="composer-wrap">
            <ChatComposer bind:draft disabled={chatLoading || !hasKey} readOnly={!!pendingSend} busy={chatBusy} {generating} {cancelling} onSend={sendChat} onCancel={cancelChat} />
            <p class="local-note">A Tina roda local, seus dados ficam neste PC.</p>
          </div>
        </section>
      {/if}
    {:else}
      <div class="view-pane">
        {#if view === 'central'}
        <section class="central-shell" aria-label="Comando Central">
          <Card title="Organizações e diretores">
            <p class="detail">Visão por organização, com responsáveis identificados pela hierarquia persistida e estado operacional registrado. Nenhum status ou horário é estimado.</p>
            {#if centralLoading && organizationOverview.length === 0}
              <p class="detail">Carregando organizações…</p>
            {:else if organizationOverviewError}
              <p class="error" role="alert">Não foi possível carregar as organizações: {organizationOverviewError}</p>
              <Button onclick={() => void loadCentral()}>Tentar novamente</Button>
            {:else if organizationOverview.length === 0}
              <p class="detail">Nenhuma organização cadastrada nesta instalação.</p>
            {:else}
              <div class="organization-overview" role="table" aria-label="Resumo das organizações">
                <div class="organization-overview-row organization-overview-header" role="row">
                  <span role="columnheader">Organização</span><span role="columnheader">Diretor IA</span><span role="columnheader">Status</span><span role="columnheader">Última atualização</span>
                </div>
                {#each organizationOverview as organization (organization.id)}
                  <div class="organization-overview-row" role="row">
                    <strong role="cell">{organization.name}</strong>
                    <span role="cell">{organization.director}</span>
                    <span role="cell">{organization.status}</span>
                    <span role="cell">{organization.lastUpdated ? formatInstant(organization.lastUpdated) : 'Sem registro'}</span>
                  </div>
                {/each}
              </div>
            {/if}
          </Card>
          <Card title="Avaliações profissionais">
            {#snippet badge()}
              <Badge tone={centralMetrics && centralMetrics.draftsPending > 0 ? 'ok' : 'default'}>
                {centralMetrics ? `${centralMetrics.draftsPending} aguardando revisão` : '…'}
              </Badge>
            {/snippet}
            <p class="detail">
              Contagens verificáveis das avaliações da instalação, derivadas só de registros
              reais. Recusa legítima é contada à parte e nunca entra como falha; não há nota
              numérica.
            </p>
            {#if centralLoading}
              <p class="detail">Carregando métricas…</p>
            {:else if centralError}
              <p class="error" role="alert">Não foi possível carregar as métricas: {centralError}</p>
              <Button onclick={() => void loadCentral()}>Tentar novamente</Button>
            {:else if centralMetrics}
              <div class="central-metrics">
                <div class="central-metric">
                  <span class="central-value">{centralMetrics.currentReviews}</span>
                  <span class="central-label">Avaliações vigentes</span>
                </div>
                <div class="central-metric">
                  <span class="central-value">{centralMetrics.employeesWithCurrentReviews}</span>
                  <span class="central-label">Funcionários com avaliação vigente</span>
                </div>
                <div class="central-metric">
                  <span class="central-value">{centralMetrics.draftsPending}</span>
                  <span class="central-label">Rascunhos aguardando sua revisão</span>
                </div>
                <div class="central-metric">
                  <span class="central-value">{centralMetrics.tinaCentralDraftsPending}</span>
                  <span class="central-label">Rascunhos da Tina aguardando revisão</span>
                </div>
              </div>
              <div class="central-outcomes">
                <span class="central-outcome">{OUTCOME_LABELS.success}: <strong>{centralMetrics.outcomes.success}</strong></span>
                <span class="central-outcome">{OUTCOME_LABELS.failure}: <strong>{centralMetrics.outcomes.failure}</strong></span>
                <span class="central-outcome">{OUTCOME_LABELS.rework}: <strong>{centralMetrics.outcomes.rework}</strong></span>
                <span class="central-outcome highlight">
                  {OUTCOME_LABELS.legitimate_refusal}: <strong>{centralMetrics.outcomes.legitimateRefusal}</strong>
                  <span class="central-note">não conta como falha</span>
                </span>
                <span class="central-outcome">{OUTCOME_LABELS.mixed}: <strong>{centralMetrics.outcomes.mixed}</strong></span>
              </div>
              {#if centralMetrics.employees.length === 0}
                <p class="detail">Nenhuma avaliação registrada ainda.</p>
              {:else}
                <ul class="central-employees">
                  {#each centralMetrics.employees as employee, index (employee.employeeName + employee.companyName + index)}
                    <li>
                      <span class="central-employee-name">{employee.employeeName}</span>
                      <span class="central-employee-meta">{employee.companyName}</span>
                      <span class="central-employee-meta">
                        {employee.currentReviews} vigente(s) · {employee.draftsPending} rascunho(s)
                        {#if employee.tinaCentralDraftsPending > 0}
                          · {employee.tinaCentralDraftsPending} da Tina
                        {/if}
                      </span>
                      <span class="central-employee-meta">
                        {OUTCOME_LABELS.success} {employee.outcomes.success} ·
                        {OUTCOME_LABELS.failure} {employee.outcomes.failure} ·
                        {OUTCOME_LABELS.rework} {employee.outcomes.rework} ·
                        {OUTCOME_LABELS.legitimate_refusal} {employee.outcomes.legitimateRefusal} ·
                        {OUTCOME_LABELS.mixed} {employee.outcomes.mixed}
                      </span>
                    </li>
                  {/each}
                </ul>
              {/if}
              <p class="detail">
                <a class="central-link" href="/admin/performance">Abrir avaliações profissionais</a>
              </p>
            {/if}
          </Card>
          <Card title="Supervisão da equipe">
            {#snippet badge()}
              <Badge tone={supervisionMetrics && supervisionMetrics.pendingReviews > 0 ? 'ok' : 'default'}>
                {supervisionMetrics ? `${supervisionMetrics.pendingReviews} resultado(s) aguardando revisão` : '…'}
              </Badge>
            {/snippet}
            <p class="detail">
              Presença operacional da equipe e fila aguardando aprovação, derivadas dos
              registros reais de estado. Resultados retidos só são entregues após a sua
              decisão na tela de supervisão.
            </p>
            {#if centralLoading}
              <p class="detail">Carregando supervisão…</p>
            {:else if supervisionError}
              <p class="error" role="alert">Não foi possível carregar a supervisão: {supervisionError}</p>
              <Button onclick={() => void loadCentral()}>Tentar novamente</Button>
            {:else if supervisionMetrics}
              <div class="central-metrics">
                {#each supervisionCentralSummary(supervisionMetrics) as item (item.label)}
                  <div class="central-metric">
                    <span class="central-value">{item.value}</span>
                    <span class="central-label">{item.label}</span>
                  </div>
                {/each}
              </div>
              {#if supervisionMetrics.queue.length === 0}
                <p class="detail">Ninguém aguardando aprovação agora.</p>
              {:else}
                <ul class="central-employees">
                  {#each supervisionMetrics.queue as entry (entry.employeeId)}
                    <li>
                      <span class="central-employee-name">{entry.employeeName}</span>
                      <span class="central-employee-meta">{entry.companyName}</span>
                      <span class="central-employee-meta">
                        {STATE_LABELS.awaiting_approval} desde {formatInstant(entry.stateSince)}
                        {#if entry.reviewId}
                          · resultado aguardando revisão
                        {/if}
                      </span>
                    </li>
                  {/each}
                </ul>
              {/if}
              <p class="detail">
                <a class="central-link" href="/admin/supervision">Abrir supervisão e estados</a>
              </p>
            {/if}
          </Card>
        </section>
        {:else if view === 'organizations'}
          <OrganizationDirectory />
        {:else if view === 'org-chart'}
          <OrganizationChart />
        {:else if view === 'inbox'}
          <AttentionInbox />
        {:else if view === 'tools'}
          <ToolsDirectory />
        {:else}
          <section class="pessoal-shell" aria-label="Pessoal">
            <PersonnelDirectory />
          </section>
        {/if}
      </div>
    {/if}
  </div>
</main>
{#snippet nvidiaKey()}
  <NvidiaKeySettings onChanged={(configured) => (hasKey = configured)} />
{/snippet}
<SettingsModal
  open={settingsOpen}
  onClose={() => (settingsOpen = false)}
  {ownerStatus}
  refreshStatus={refreshOwner}
  onLock={lockOwner}
  {info}
  {readyEvent}
  {pingResult}
  onCheckBridge={() => void checkBridge()}
  onNavigate={navigateFromSettings}
  initialSection={settingsInitialSection}
  {nvidiaKey}
/>
{/if}

<style>
  :global(*) { box-sizing: border-box; }
  :global(body) {
    margin: 0;
    background-color: var(--tina-bg);
    background-image: var(--tina-gradient-page);
    color: var(--tina-text);
    font-family: var(--tina-font);
    -webkit-font-smoothing: antialiased;
  }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }

  /* Shell: sidebar fina recolhível + conteúdo */
  .shell { display: flex; height: 100dvh; overflow: hidden; }
  .sidebar {
    width: 264px; flex: none;
    display: flex; flex-direction: column; gap: .9rem;
    padding: 1rem .8rem;
    background: var(--tina-surface-tint);
    border-right: 1px solid var(--tina-border);
    min-height: 0;
  }
  .shell:not(.sidebar-open) .sidebar { display: none; }
  .backdrop { display: none; }
  .sidebar-brand { display: flex; align-items: center; gap: .6rem; padding: 0 .3rem; }
  .brand-mascot { width: 2rem; height: 2rem; object-fit: contain; flex: none; }
  .brand-text { flex: 1; min-width: 0; display: flex; flex-direction: column; line-height: 1.2; }
  .brand-text strong { font-size: 1.05rem; color: var(--tina-title); }
  .brand-text span { font-size: .72rem; color: var(--tina-text-muted); white-space: nowrap; }
  .icon-btn {
    display: grid; place-items: center; flex: none;
    width: 2.1rem; height: 2.1rem; padding: 0;
    border: 0; border-radius: var(--tina-radius-md);
    background: transparent; color: var(--tina-text-muted); cursor: pointer;
  }
  .icon-btn:hover { background: var(--tina-surface-pink); color: var(--tina-pink-deep); }
  .icon-btn:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  .new-chat {
    display: flex; align-items: center; gap: .6rem;
    padding: .65rem .8rem; width: 100%;
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-pill);
    background: var(--tina-surface); color: var(--tina-title);
    font: inherit; font-weight: 700; text-align: left; cursor: pointer;
    box-shadow: var(--tina-shadow-card);
  }
  .new-chat:hover:not(:disabled) { border-color: var(--tina-pink); }
  .new-chat:disabled { opacity: .55; cursor: default; }
  .new-chat-plus {
    display: grid; place-items: center; flex: none;
    width: 1.45rem; height: 1.45rem; border-radius: 50%;
    background: var(--tina-gradient-button); color: var(--tina-text-on-pink);
  }
  .app-nav { display: flex; flex-direction: column; gap: .15rem; }
  .app-nav button, .nav-item {
    display: flex; align-items: center; gap: .65rem;
    padding: .55rem .7rem; width: 100%;
    border: 0; border-radius: var(--tina-radius-md);
    background: transparent; color: var(--tina-text);
    font: inherit; font-weight: 550; text-align: left; cursor: pointer;
  }
  .app-nav button:hover, .nav-item:hover { background: var(--tina-surface-pink); }
  .app-nav button.active, .nav-item.active { background: var(--tina-surface-pink); color: var(--tina-pink-deep); font-weight: 700; }
  .app-nav button:focus-visible, .nav-item:focus-visible, .new-chat:focus-visible, .conversation:focus-visible {
    outline: 2px solid var(--tina-pink); outline-offset: 2px;
  }
  .nav-label { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .nav-count {
    flex: none; min-width: 1.35rem; padding: .05rem .35rem;
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-pill);
    background: var(--tina-surface); color: var(--tina-pink-deep);
    font-size: .72rem; font-weight: 700; text-align: center;
  }
  .conversations-title {
    margin: .4rem .7rem 0; font-size: .7rem; font-weight: 700;
    letter-spacing: .12em; text-transform: uppercase; color: var(--tina-text-soft);
  }
  .conversations {
    flex: 1; min-height: 0; overflow-y: auto; scrollbar-width: thin;
    display: flex; flex-direction: column; gap: .1rem;
  }
  .conversation {
    padding: .5rem .7rem; width: 100%;
    border: 0; border-radius: var(--tina-radius-md);
    background: transparent; color: var(--tina-text);
    font: inherit; font-size: .92rem; text-align: left; cursor: pointer;
    white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
  }
  .conversation:hover:not(:disabled) { background: var(--tina-surface-pink); }
  .conversation.active { background: var(--tina-surface-pink); font-weight: 700; }
  .conversation:disabled { opacity: .55; cursor: default; }
  .conversations-empty { margin: .2rem .7rem; color: var(--tina-text-muted); font-size: .88rem; }
  .sidebar-footer { display: flex; flex-direction: column; gap: .5rem; border-top: 1px solid var(--tina-border); padding-top: .7rem; }
  .profile { display: flex; align-items: center; gap: .65rem; padding: 0 .7rem; min-width: 0; }
  .avatar {
    display: grid; place-items: center; flex: none;
    width: 2.1rem; height: 2.1rem; border-radius: 50%;
    background: var(--tina-gradient-button); color: var(--tina-text-on-pink);
    font-weight: 700;
  }
  .profile-text { display: flex; flex-direction: column; line-height: 1.25; min-width: 0; }
  .profile-text strong { font-size: .92rem; color: var(--tina-title); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .profile-text span { font-size: .75rem; color: var(--tina-text-muted); white-space: nowrap; }

  /* Conteúdo + topo */
  .content { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; }
  .topbar {
    display: flex; align-items: center; gap: .6rem;
    padding: .8rem 1.25rem; min-height: 3.6rem;
  }
  .shell.sidebar-open .menu-btn { display: none; }
  .topbar-title {
    margin: 0; font-size: 1rem; font-weight: 700; color: var(--tina-title);
    white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 0;
  }
  .topbar-actions { margin-left: auto; display: flex; align-items: center; gap: .6rem; flex: none; }
  .pill {
    padding: .35rem .8rem; border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-pill); background: var(--tina-surface-tint);
    color: var(--tina-text-pink); font-size: .8rem; font-weight: 600; white-space: nowrap;
  }
  .lock-btn {
    display: inline-flex; align-items: center; gap: .45rem;
    padding: .5rem .95rem; border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-pill); background: var(--tina-surface);
    color: var(--tina-title); font: inherit; font-weight: 600; cursor: pointer;
  }
  .lock-btn:hover { border-color: var(--tina-pink); color: var(--tina-pink-deep); }
  .lock-btn:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  .rename-form { display: flex; align-items: center; gap: .5rem; flex: 1; min-width: 0; }
  .rename-form input {
    flex: 1; min-width: 0; max-width: 26rem; padding: .5rem .7rem;
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-md);
    font: inherit; background: var(--tina-surface); color: var(--tina-text);
  }
  .rename-form button, .retry-btn {
    padding: .5rem .9rem; border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-pill); background: var(--tina-surface);
    color: var(--tina-pink-deep); font: inherit; font-weight: 600; cursor: pointer; white-space: nowrap;
  }
  .rename-form button:disabled, .retry-btn:disabled { opacity: .55; cursor: default; }
  .retry-btn { align-self: flex-start; }

  /* Início limpo e centrado */
  .chat-home { flex: 1; min-height: 0; overflow-y: auto; display: flex; }
  .home-inner {
    margin: auto; width: min(760px, 100%); padding: 1.5rem 1.25rem 2.5rem;
    display: flex; flex-direction: column; align-items: center; gap: 1rem;
  }
  .home-mascot {
    width: 6.5rem; height: 6.5rem; object-fit: contain;
    animation: tina-float 3.6s ease-in-out infinite;
  }
  @keyframes tina-float {
    0%, 100% { transform: translateY(0); }
    50% { transform: translateY(-.45rem); }
  }
  @media (prefers-reduced-motion: reduce) {
    .home-mascot { animation: none; }
  }
  .home-greeting { margin: 0; font-size: 2.4rem; line-height: 1.15; color: var(--tina-title); text-align: center; letter-spacing: -.01em; }
  .home-greeting span { color: var(--tina-pink-deep); }
  .home-subtitle { margin: -.4rem 0 .6rem; color: var(--tina-text-muted); font-size: 1.05rem; text-align: center; }
  .suggestions { display: flex; flex-wrap: wrap; justify-content: center; gap: .55rem; }
  .suggestions button {
    padding: .55rem 1rem; border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-pill); background: var(--tina-surface);
    color: var(--tina-text); font: inherit; font-size: .92rem; cursor: pointer;
  }
  .suggestions button:hover:not(:disabled) { border-color: var(--tina-pink); color: var(--tina-pink-deep); background: var(--tina-surface-tint); }
  .suggestions button:disabled { opacity: .55; cursor: default; }
  .suggestions button:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }

  /* Conversa sem card gigante, largura de leitura */
  .chat-column {
    flex: 1; min-height: 0; width: min(760px, 100%); margin: 0 auto;
    padding: .25rem 1.25rem 0;
    display: flex; flex-direction: column; gap: .75rem;
  }
  /* Decisão (plano/proposta) rola na própria área com teto de altura;
     o histórico encolhe e o composer fica sempre visível no rodapé. */
  .decision-scroll {
    flex: 0 1 auto; min-height: 0;
    max-height: min(45dvh, 34rem);
    overflow-y: auto; scrollbar-width: thin;
    display: flex; flex-direction: column; gap: .75rem;
    padding-right: .15rem;
  }
  .decision-scroll:empty { display: none; }
  .decision-scroll > :global(*) { flex: none; }
  .composer-wrap { flex: none; padding-bottom: .8rem; display: flex; flex-direction: column; gap: .3rem; }
  .local-note { margin: 0; text-align: center; color: var(--tina-text-soft); font-size: .78rem; }
  .key-form {
    width: 100%; display: flex; flex-direction: column; gap: .5rem;
    padding: .9rem 1rem; border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg); background: var(--tina-surface-tint);
  }
  .key-form label { font-weight: 600; font-size: .92rem; }
  .key-row { display: flex; gap: .5rem; flex-wrap: wrap; }
  .key-row input {
    flex: 1; min-width: 12rem; padding: .6rem .75rem;
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-md);
    font: inherit; background: var(--tina-surface); color: var(--tina-text);
  }
  .key-row button {
    padding: .6rem 1rem; border: 0; border-radius: var(--tina-radius-pill);
    background: var(--tina-gradient-button); color: var(--tina-text-on-pink);
    font: inherit; font-weight: 700; cursor: pointer;
  }
  .key-row button:disabled { opacity: .55; cursor: default; }
  .error { margin: 0; color: var(--tina-pink-deep); font-weight: 600; }

  /* Demais áreas */
  .view-pane { flex: 1; min-height: 0; overflow-y: auto; padding: .5rem 2rem 3rem; }
  .view-pane > :global(*) { max-width: 1060px; margin-inline: auto; }
  .pessoal-shell { max-width: 52rem; }
  .central-shell { max-width: 52rem; display: flex; flex-direction: column; gap: 1rem; }
  .organization-overview { display: grid; gap: 0; margin-top: .75rem; overflow-x: auto; }
  .organization-overview-row { display: grid; grid-template-columns: minmax(10rem, 1.3fr) minmax(9rem, 1fr) minmax(6rem, .6fr) minmax(11rem, 1fr); gap: .75rem; align-items: center; padding: .75rem .5rem; border-bottom: 1px solid var(--tina-border); min-width: 38rem; font-size: .9rem; }
  .organization-overview-header { color: var(--tina-text-muted); font-size: .78rem; font-weight: 700; }
  .central-metrics { display: flex; gap: .75rem; flex-wrap: wrap; margin: .75rem 0; }
  .central-metric { display: flex; flex-direction: column; gap: .15rem; min-width: 9rem; padding: .75rem 1rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-md); background: var(--tina-surface-tint); }
  .central-value { font-size: 1.5rem; font-weight: 700; color: var(--tina-pink-deep); }
  .central-label { font-size: .85rem; font-weight: 600; color: var(--tina-text); }
  .central-outcomes { display: flex; gap: .5rem; flex-wrap: wrap; margin: .5rem 0; }
  .central-outcome { padding: .4rem .75rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-pill); background: var(--tina-surface-tint); color: var(--tina-text); font-size: .85rem; }
  .central-outcome.highlight { border-color: var(--tina-border-strong); background: var(--tina-surface-pink); }
  .central-note { color: var(--tina-text-muted); font-size: .75rem; }
  .central-employees { list-style: none; margin: .75rem 0 0; padding: 0; display: flex; flex-direction: column; }
  .central-employees li { display: flex; flex-direction: column; gap: .1rem; padding: .6rem 0; border-bottom: 1px solid var(--tina-border); }
  .central-employees li:last-child { border-bottom: none; }
  .central-employee-name { font-weight: 700; color: var(--tina-text); }
  .central-employee-meta { font-size: .85rem; color: var(--tina-text-muted); }
  .central-link { color: var(--tina-pink-deep); font-weight: 600; text-decoration: none; }
  .central-link:hover { text-decoration: underline; }
  .detail { margin: 0; color: var(--tina-text-muted); font-size: .85rem; line-height: 1.55; }

  /* Mobile: sidebar escondida atrás do menu, Bloquear só cadeado */
  @media (max-width: 760px) {
    .sidebar {
      position: fixed; z-index: 40; left: 0; top: 0; bottom: 0;
      width: min(300px, 86vw);
      transform: translateX(-105%);
      transition: transform .22s ease;
      box-shadow: var(--tina-shadow-card-hover);
    }
    /* Fechada: fora da tela, invisível para AT e sem foco (inert no aside);
       visibility só some depois da transição de saída. */
    .shell:not(.sidebar-open) .sidebar {
      display: flex; visibility: hidden;
      transition: transform .22s ease, visibility 0s linear .22s;
    }
    .shell.sidebar-open .sidebar { transform: translateX(0); visibility: visible; }
    .shell.sidebar-open .menu-btn { display: grid; }
    .backdrop {
      display: block; position: fixed; z-index: 39; inset: 0;
      border: 0; padding: 0; cursor: pointer;
      background: color-mix(in srgb, var(--tina-text) 28%, transparent);
    }
    .version-pill, .lock-label { display: none; }
    .lock-btn { padding: .55rem .7rem; }
    .topbar { padding: .7rem .9rem; }
    .chat-column { padding-inline: .9rem; }
    .home-inner { padding-inline: .9rem; }
    .home-greeting { font-size: 2rem; }
    .suggestions { flex-direction: column; align-items: stretch; width: 100%; }
    .suggestions button { text-align: left; }
    .view-pane { padding: .5rem 1rem 2.5rem; }
  }
  @media (prefers-reduced-motion: reduce) {
    .sidebar, .shell:not(.sidebar-open) .sidebar { transition: none; }
  }
</style>

