import { listen } from "@tauri-apps/api/event";
import { ArrowLeft, MessageCircle, Plus, RefreshCw, Send, User, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useLocation } from "react-router-dom";
import { ContextMenu, type MenuItem } from "../components/ContextMenu";
import { useAccountStore } from "../store/accountStore";
import type { Account, IncomingMessageEvent, Message, MessageStatus, MessageThread } from "../types";
import { messageApi } from "../utils/api";
import { getErrorText, MIXED_TCP_ERROR, MIXED_TCP_GUIDANCE } from "../utils/sipRegistration";

type SenderIdentity = Pick<Account, "id" | "server" | "port" | "domain" | "username" | "transport" | "srtp">;

function selectedSender(): SenderIdentity | null {
  const { accounts, selectedAccountId } = useAccountStore.getState();
  const selected = accounts.find(account => account.id === selectedAccountId);
  if (!selected) return null;
  const { id, server, port, domain, username, transport, srtp } = selected;
  return { id, server, port, domain, username, transport, srtp };
}

function senderIssue(accountId: string | null, state: ReturnType<typeof useAccountStore.getState>, draft: SenderIdentity | null) {
  const account = state.accounts.find(account => account.id === accountId);
  if (!accountId || !account?.enabled) {
    return "Select an enabled SIP account and start a new message.";
  }
  if (draft && (account.server !== draft.server || account.port !== draft.port ||
    account.transport !== draft.transport || account.srtp !== draft.srtp ||
    account.domain !== draft.domain || account.username !== draft.username)) {
    return "SIP account changed. Verify the number and start a new message.";
  }
  if (state.switchingAccountIds.length > 0 || state.pendingRegistrationActions.has(accountId)) {
    return "Wait for the SIP account change to finish.";
  }
  if (accountId !== state.selectedAccountId || state.registrationStatuses[accountId] !== "registered") {
    return "Select this SIP account and go online to send messages.";
  }
  return null;
}

function canonicalTarget(value: string) {
  return value.length <= 64 && value.trim() === value && /^(?:\+[0-9]+|[0-9*#]+)$/.test(value);
}

function belongsToThread(msg: Message, thread: MessageThread) {
  return msg.threadId === thread.id && msg.accountId === thread.accountId &&
    msg.remoteNumber === thread.remoteNumber;
}

export function MessagesPage() {
  const location = useLocation();
  const [threads, setThreads] = useState<MessageThread[]>([]);
  const [selectedThread, setSelectedThread] = useState<MessageThread | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [newMessage, setNewMessage] = useState("");
  const [composing, setComposing] = useState(false);
  const [composeAccount, setComposeAccount] = useState<SenderIdentity | null>(null);
  const [composeNumber, setComposeNumber] = useState("");
  const [composeMessage, setComposeMessage] = useState("");
  const [sendError, setSendError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState(false);
  const [messageState, setMessageState] = useState<"loading" | "ready" | "error">("loading");
  const [sending, setSending] = useState(false);
  const accountState = useAccountStore();
  const messagesEndRef = useRef<HTMLDivElement>(null);
  const lastComposePrefillRef = useRef<string | null>(null);
  const active = useRef<MessageThread | null>(null);
  const view = useRef(0);
  const threadRead = useRef(0);
  const messageRead = useRef(0);
  const inFlight = useRef(false);

  const invalidateView = useCallback(() => {
    ++view.current;
    ++messageRead.current;
  }, []);

  const openView = useCallback((thread: MessageThread | null, prefill?: string) => {
    invalidateView();
    active.current = thread;
    setSelectedThread(thread);
    setMessages([]);
    setMessageState("loading");
    setNewMessage("");
    setSendError(null);
    setComposing(prefill !== undefined);
    setComposeAccount(prefill === undefined ? null : selectedSender());
    setComposeNumber(prefill ?? "");
    setComposeMessage("");
  }, [invalidateView]);

  const loadThreads = useCallback(async () => {
    const read = ++threadRead.current;
    try {
      const data = await messageApi.getThreads();
      if (read !== threadRead.current) return [];
      setThreads(data);
      setLoadError(false);
      return data;
    } catch {
      if (read === threadRead.current) setLoadError(true);
      return [];
    } finally {
      if (read === threadRead.current) setLoading(false);
    }
  }, []);

  const loadMessages = useCallback(async (thread: MessageThread) => {
    if (active.current !== thread) return;
    const read = ++messageRead.current;
    try {
      const data = await messageApi.getMessages(thread.id, 100);
      if (read !== messageRead.current) return;
      setMessages(data);
      setMessageState("ready");
    } catch {
      if (read === messageRead.current) setMessageState("error");
    }
  }, []);

  useEffect(() => {
    void loadThreads();
    let disposed = false;
    const subscriptions = [
      listen<IncomingMessageEvent>("sip-incoming-message", ({ payload }) => {
        if (disposed) return;
        void loadThreads();
        const thread = active.current;
        if (thread && thread.remoteNumber === payload.remoteNumber && thread.accountId === payload.accountId) {
          void loadMessages(thread);
        }
      }),
      listen<{ id: string; status: MessageStatus }>("sip-message-status", ({ payload }) => {
        if (disposed) return;
        setMessages(prev => prev.map(m => m.id === payload.id ? { ...m, status: payload.status } : m));
        // Reconcile a read that may have begun before the delivery event.
        if (active.current) void loadMessages(active.current);
      }),
    ];
    for (const subscription of subscriptions) {
      subscription.catch(() => { if (!disposed) setLoadError(true); });
    }
    return () => {
      disposed = true;
      invalidateView();
      for (const subscription of subscriptions) void subscription.then(unlisten => unlisten(), () => {});
    };
  }, [invalidateView, loadThreads, loadMessages]);

  useEffect(() => {
    if (selectedThread) {
      void loadMessages(selectedThread);
      void messageApi.markRead(selectedThread.id).catch(() => {});
    }
  }, [selectedThread, loadMessages]);

  useEffect(() => {
    const number = new URLSearchParams(location.search).get("number")?.trim() ?? "";
    if (!number || lastComposePrefillRef.current === number) return;
    lastComposePrefillRef.current = number;
    openView(null, number);
  }, [location.search, openView]);

  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages]);

  const sender = composeAccount?.id ?? selectedThread?.accountId ?? null;
  const accountLabel = accountState.accounts.find(account => account.id === sender)?.label;
  const unsafeThread = selectedThread && (
    !canonicalTarget(selectedThread.remoteNumber) || messages.some(msg => !belongsToThread(msg, selectedThread)) ||
    !threads.some(thread => thread.id === selectedThread.id &&
      thread.remoteNumber === selectedThread.remoteNumber && thread.accountId === selectedThread.accountId)
  );
  const issue = unsafeThread
    ? "Verify the number and start a new message."
    : senderIssue(sender, accountState, composeAccount);
  const blocked = sending || !!issue || (!composing && messageState !== "ready");

  async function submit(retry?: Message) {
    if (blocked || inFlight.current || active.current !== selectedThread || !sender) return;
    const error = senderIssue(sender, useAccountStore.getState(), composeAccount);
    if (error) {
      setSendError(error);
      return;
    }
    const remoteNumber = composing ? composeNumber.trim() : selectedThread?.remoteNumber;
    const content = composing ? composeMessage.trim() : newMessage.trim();
    if (!remoteNumber || (!retry && !content)) return;
    if (retry && (!selectedThread || retry.direction !== "outgoing" || retry.status !== "failed" ||
      !messages.includes(retry) || !belongsToThread(retry, selectedThread))) return;

    const started = view.current;
    inFlight.current = true;
    setSending(true);
    setSendError(null);
    try {
      if (retry) {
        await messageApi.retry(retry.id, retry.remoteNumber, retry.content, retry.accountId);
      } else {
        await messageApi.send({ remoteNumber, content, accountId: sender });
      }
      if (started !== view.current) return;
      if (selectedThread) {
        if (!retry) setNewMessage("");
        await Promise.all([loadMessages(selectedThread), loadThreads()]);
      } else {
        const updated = await loadThreads();
        if (started !== view.current) return;
        // Match normalize_dial_target. Never open another account's conversation.
        const target = remoteNumber.replace(/[\t\n\v\f\r ()-]/g, "");
        const matches = updated.filter(thread => thread.accountId === sender && thread.remoteNumber === target);
        openView(matches.length === 1 ? matches[0] : null);
      }
    } catch (error) {
      if (started !== view.current) return;
      setSendError(getErrorText(error, "") === MIXED_TCP_ERROR
        ? MIXED_TCP_GUIDANCE : "Message could not be sent. Check the number and SIP connection.");
      void loadThreads();
      if (selectedThread) void loadMessages(selectedThread);
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  }

  async function handleDeleteThread(threadId: string) {
    try {
      await messageApi.deleteThread(threadId);
      ++threadRead.current;
      setThreads(prev => prev.filter(t => t.id !== threadId));
      if (active.current?.id === threadId) openView(null);
    } catch {
      setLoadError(true);
    }
  }

  if (composing) {
    return (
      <div className="flex flex-col h-full">
        <div className="flex items-center gap-2 sm:gap-3 px-2 sm:px-4 md:px-6 py-2 sm:py-3 border-b border-white/5 bg-surface-950/20 backdrop-blur-sm">
          <button
            onClick={() => openView(null)}
            className="p-1 sm:p-1.5 text-surface-400 hover:text-white hover:bg-white/10 rounded-full transition-colors"
            title="Close composer"
          >
            <X className="w-4 h-4 sm:w-5 sm:h-5" />
          </button>
          <div className="flex-1 min-w-0">
            <h2 className="text-sm sm:text-base md:text-lg font-light text-white truncate">
              New message
            </h2>
            <p className="text-xs text-surface-400 truncate">{accountLabel}</p>
          </div>
        </div>

        <div className="flex-1 overflow-y-auto px-2 sm:px-4 md:px-6 py-3">
          <div className="responsive-list space-y-3">
            <label className="block">
              <span className="block mb-1 text-[10px] uppercase tracking-widest text-surface-500">
                To
              </span>
              <input
                value={composeNumber}
                disabled={sending}
                onChange={(e) => setComposeNumber(e.target.value)}
                placeholder="Number or extension"
                className="w-full bg-white/5 border border-white/10 text-white placeholder-surface-500 rounded-xl px-3 py-2.5 focus:outline-none focus:border-white/20 focus:bg-white/10 transition-all text-sm"
                autoFocus
              />
            </label>
            <label className="block">
              <span className="block mb-1 text-[10px] uppercase tracking-widest text-surface-500">
                Message
              </span>
              <textarea
                value={composeMessage}
                disabled={sending}
                onChange={(e) => setComposeMessage(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    void submit();
                  }
                }}
                placeholder="Type a message..."
                rows={5}
                className="w-full bg-white/5 border border-white/10 text-white placeholder-surface-500 rounded-xl px-3 py-2.5 focus:outline-none focus:border-white/20 focus:bg-white/10 transition-all text-sm resize-none"
              />
            </label>
            {(issue || sendError) && (
              <p role="status" className="text-[11px] text-danger-400">{issue || sendError}</p>
            )}
          </div>
        </div>

        <div className="px-2 sm:px-4 md:px-6 py-3 sm:py-4 border-t border-white/5 bg-surface-950/20 backdrop-blur-sm">
          <div className="responsive-list">
            <button
              onClick={() => void submit()}
              disabled={blocked || !composeNumber.trim() || !composeMessage.trim()}
              className="w-full h-11 inline-flex items-center justify-center gap-2 bg-accent-500 hover:bg-accent-400 text-surface-950 rounded-xl transition-all shadow-sm active:scale-95 disabled:opacity-30 disabled:transform-none text-sm font-medium"
            >
              <Send className="w-4 h-4" />
              Send
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (selectedThread) {
    return (
      <div className="flex flex-col h-full">
        {/* Header */}
        <div className="flex items-center gap-2 sm:gap-3 px-2 sm:px-4 md:px-6 py-2 sm:py-3 border-b border-white/5 bg-surface-950/20 backdrop-blur-sm">
          <button
            onClick={() => openView(null)}
            aria-label="Back to messages"
            className="p-1 sm:p-1.5 text-surface-400 hover:text-white hover:bg-white/10 rounded-full transition-colors"
          >
            <ArrowLeft className="w-4 h-4 sm:w-5 sm:h-5" />
          </button>
          <div className="flex-1 min-w-0">
            <h2 className="text-sm sm:text-base md:text-lg font-light text-white truncate">
              {selectedThread.remoteName || selectedThread.remoteNumber}
            </h2>
            <p className="text-[10px] sm:text-xs text-surface-400 truncate">
              {[accountLabel, selectedThread.remoteName && selectedThread.remoteNumber].filter(Boolean).join(" · ")}
            </p>
          </div>
        </div>

        {/* Messages */}
        <div className="flex-1 overflow-y-auto px-2 sm:px-4 md:px-6 py-2 sm:py-3 space-y-2 sm:space-y-3">
          <div className="responsive-list">
            {messageState === "loading" ? (
              <p role="status" className="text-xs text-surface-400">Loading messages…</p>
            ) : messageState === "error" ? (
              <button className="text-xs text-danger-400" onClick={() => void loadMessages(selectedThread)}>
                Messages unavailable. Retry
              </button>
            ) : messages.length === 0 ? (
              <div className="flex items-center justify-center h-full text-surface-500 text-xs sm:text-sm">
                No messages yet
              </div>
            ) : (
              messages.map((msg) => (
                <MessageBubble key={msg.id} message={msg} onRetry={blocked ? undefined : submit} />
              ))
            )}
            <div ref={messagesEndRef} />
          </div>
        </div>

        {/* Input */}
        <div className="px-2 sm:px-4 md:px-6 py-3 sm:py-4 border-t border-white/5 bg-surface-950/20 backdrop-blur-sm">
          <div className="responsive-list">
            {(issue || sendError) && (
              <p role="status" className="mb-2 text-[11px] text-danger-400">{issue || sendError}</p>
            )}
            <div className="flex items-end gap-2 sm:gap-3">
              <textarea
                value={newMessage}
                disabled={sending}
                onChange={(e) => {
                  setNewMessage(e.target.value);
                  e.target.style.height = "auto";
                  e.target.style.height = `${Math.min(e.target.scrollHeight, 120)}px`;
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    void submit();
                  }
                }}
                placeholder="Type a message..."
                rows={1}
                className="flex-1 bg-white/5 border border-white/10 text-white placeholder-surface-500 rounded-2xl px-4 py-3 focus:outline-none focus:border-white/20 focus:bg-white/10 transition-all backdrop-blur-md shadow-sm text-sm resize-none overflow-y-auto"
                style={{ minHeight: "44px", maxHeight: "120px" }}
              />
              <button
                onClick={() => void submit()}
                aria-label="Send"
                disabled={blocked || !newMessage.trim()}
                className="p-3 bg-accent-500 hover:bg-accent-400 text-surface-950 rounded-2xl shrink-0
                           transition-all shadow-sm active:-translate-y-0.5 active:scale-95 disabled:opacity-30 disabled:transform-none h-11"
              >
                <Send className="w-4 h-4 sm:w-5 sm:h-5" />
              </button>
            </div>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-col h-full">
      {/* Header */}
      <div className="px-2 sm:px-4 md:px-6 pt-2 sm:pt-3 pb-1 sm:pb-2">
        <div className="responsive-list">
          <div className="flex items-center justify-between gap-2">
            <h1 className="text-sm sm:text-base md:text-lg font-semibold text-white">Messages</h1>
            <button
              onClick={() => openView(null, "")}
              className="p-2 text-surface-300 hover:text-white hover:bg-white/10 border border-white/10 rounded-xl transition-all"
              title="New message"
              aria-label="New message"
            >
              <Plus className="w-4 h-4" />
            </button>
          </div>
        </div>
      </div>

      {/* Thread list */}
      <div className="flex-1 overflow-y-auto px-2 sm:px-4 md:px-6">
        <div className="responsive-list">
          {loadError && (
            <button className="text-xs text-danger-400" onClick={() => void loadThreads()}>
              Could not update conversations. Retry
            </button>
          )}
          {loading ? (
            <div className="flex items-center justify-center h-32 sm:h-48">
              <div className="w-6 h-6 sm:w-8 sm:h-8 border-2 border-accent-400 border-t-transparent rounded-full animate-spin" />
            </div>
          ) : threads.length === 0 ? (
            <EmptyState />
          ) : (
            <div className="space-y-1 pb-4">
              {threads.map((thread) => (
                <ThreadItem
                  key={thread.id}
                  thread={thread}
                  accountLabel={accountState.accounts.find(account => account.id === thread.accountId)?.label}
                  onClick={() => openView(thread)}
                  onDelete={() => handleDeleteThread(thread.id)}
                />
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

function ThreadItem({
  thread,
  accountLabel,
  onClick,
  onDelete,
}: {
  thread: MessageThread;
  accountLabel?: string;
  onClick: () => void;
  onDelete: () => void;
}) {
  const contextMenuItems: MenuItem[] = [
    { label: "Open", onClick, separator: false },
    { label: "Delete", onClick: onDelete, danger: true, separator: true },
  ];

  const formatTime = (timestamp: string) => {
    const date = new Date(timestamp);
    const now = new Date();
    const diff = now.getTime() - date.getTime();
    const days = Math.floor(diff / (1000 * 60 * 60 * 24));

    if (days === 0) {
      return date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    } else if (days === 1) {
      return "Yesterday";
    } else if (days < 7) {
      return date.toLocaleDateString([], { weekday: "short" });
    } else {
      return date.toLocaleDateString([], { month: "short", day: "numeric" });
    }
  };

  return (
    <ContextMenu items={contextMenuItems}>
      <button
        type="button"
        onClick={onClick}
        className="flex w-full text-left items-center gap-3 sm:gap-4 p-2 sm:p-3 md:p-4 rounded-2xl sm:rounded-3xl hover:bg-white/5 border border-transparent hover:border-white/10 backdrop-blur-sm transition-all duration-300 cursor-pointer mb-1 group"
      >
        {/* Avatar */}
        <div className="w-10 h-10 sm:w-12 sm:h-12 md:w-14 md:h-14 rounded-full bg-white/10 border border-white/5 flex items-center justify-center text-white shrink-0 shadow-inner group-hover:scale-105 transition-transform duration-300">
          <User className="w-5 h-5 sm:w-6 sm:h-6 opacity-60" />
        </div>

        {/* Info */}
        <div className="flex-1 min-w-0">
          <div className="flex items-center justify-between gap-2">
            <span className="text-sm sm:text-base md:text-lg font-light text-white truncate drop-shadow-sm">
              {thread.remoteName || thread.remoteNumber}{accountLabel && <span className="text-xs text-surface-400"> · {accountLabel}</span>}
            </span>
            <span className="text-[9px] sm:text-[10px] md:text-xs text-surface-400 font-medium tracking-wide uppercase shrink-0">
              {formatTime(thread.lastTimestamp)}
            </span>
          </div>
          <div className="flex items-center justify-between gap-2 mt-0.5">
            <span className="text-[11px] sm:text-xs md:text-sm text-surface-400 truncate opacity-80">
              {thread.lastMessage}
            </span>
            {thread.unreadCount > 0 && (
              <span className="min-w-5 h-5 px-1.5 bg-accent-500 text-surface-950 text-[10px] font-bold rounded-full flex items-center justify-center shrink-0 shadow-[0_0_12px_rgba(232,184,48,0.5)]">
                {thread.unreadCount > 99 ? "99+" : thread.unreadCount}
              </span>
            )}
          </div>
        </div>
      </button>
    </ContextMenu>
  );
}

function MessageBubble({ message, onRetry }: { message: Message; onRetry?: (msg: Message) => void }) {
  const isOutgoing = message.direction === "outgoing";
  const isFailed = message.status === "failed";

  const formatTime = (timestamp: string) => {
    return new Date(timestamp).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
    });
  };

  const renderContent = (text: string) => {
    const urlRegex = /(https?:\/\/[^\s]+)/g;
    return text.split(urlRegex).map((part, i) => {
      if (part.match(urlRegex)) {
        return (
          <a
            key={i}
            href={part}
            target="_blank"
            rel="noopener noreferrer"
            className={`underline decoration-1 underline-offset-2 ${isOutgoing ? 'text-surface-900 hover:text-surface-800' : 'text-primary-400 hover:text-primary-300'} transition-colors`}
          >
            {part}
          </a>
        );
      }
      return <span key={i}>{part}</span>;
    });
  };

  return (
    <div className={`flex ${isOutgoing ? "justify-end" : "justify-start"} mb-1`}>
      <div
        className={`max-w-[85%] px-3 tracking-wide sm:px-4 py-2 sm:py-2.5 backdrop-blur-md text-sm border ${
          isFailed
            ? "bg-danger-500/20 text-white rounded-2xl rounded-br-sm border-danger-500/30 shadow-sm"
            : isOutgoing
              ? "bg-accent-500/90 text-surface-950 rounded-2xl rounded-br-sm border-transparent shadow-[0_4px_16px_rgba(232,184,48,0.3)]"
              : "bg-surface-800/60 text-white rounded-2xl rounded-bl-sm border-white/10 shadow-sm"
        }`}
      >
        <p className={`whitespace-pre-wrap break-words ${isOutgoing && !isFailed ? 'font-medium' : 'font-light'}`}>
          {renderContent(message.content)}
        </p>
        <div className={`flex items-center gap-1 mt-1 font-medium ${
          isFailed ? 'justify-end text-danger-400/80' : isOutgoing ? 'justify-end text-surface-900/60' : 'justify-start text-surface-400/80'
        }`}>
          <span className="text-[9px] sm:text-[10px] uppercase tracking-wider">{formatTime(message.timestamp)}</span>
          {isOutgoing && (
            <span className={`text-[10px] sm:text-xs ml-0.5 font-bold ${isFailed ? 'text-danger-400' : ''}`}>
              {message.status === "delivered" ? "✓✓" : message.status === "sent" ? "✓" : message.status === "failed" ? "✗" : "⏳"}
            </span>
          )}
          {isOutgoing && isFailed && onRetry && (
            <button
              onClick={() => onRetry(message)}
              className="ml-1 p-0.5 text-danger-400 hover:text-white transition-colors"
              title="Retry"
            >
              <RefreshCw size={10} />
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

function EmptyState() {
  return (
    <div className="flex flex-col items-center justify-center h-24 sm:h-32 md:h-40 text-surface-500">
      <MessageCircle size={24} className="mb-1.5 sm:mb-2 text-surface-600 sm:w-8 sm:h-8 md:w-10 md:h-10" />
      <p className="text-xs sm:text-sm md:text-base">No messages yet</p>
      <p className="text-[10px] sm:text-xs md:text-sm text-surface-600 mt-0.5 sm:mt-1">
        Messages will appear here
      </p>
    </div>
  );
}
