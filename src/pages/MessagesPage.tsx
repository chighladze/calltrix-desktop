import { listen } from "@tauri-apps/api/event";
import { ArrowLeft, MessageCircle, Plus, RefreshCw, Send, User, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useLocation } from "react-router-dom";
import { ContextMenu, type MenuItem } from "../components/ContextMenu";
import { useAccountStore } from "../store/accountStore";
import type { Message, MessageStatus, MessageThread } from "../types";
import { messageApi } from "../utils/api";

export function MessagesPage() {
  const location = useLocation();
  const [threads, setThreads] = useState<MessageThread[]>([]);
  const [selectedThread, setSelectedThread] = useState<MessageThread | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [newMessage, setNewMessage] = useState("");
  const [composing, setComposing] = useState(false);
  const [composeNumber, setComposeNumber] = useState("");
  const [composeMessage, setComposeMessage] = useState("");
  const [sendError, setSendError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const { accounts, selectedAccountId } = useAccountStore();
  const messagesEndRef = useRef<HTMLDivElement>(null);
  const lastComposePrefillRef = useRef<string | null>(null);
  const selectedThreadId = selectedThread?.id;

  useEffect(() => {
    loadThreads();

    // Real-time updates: refresh on new incoming message
    let unlisten: (() => void) | null = null;
    listen<{ remoteNumber: string }>("sip-incoming-message", (event) => {
      loadThreads();
      // If the active thread matches the sender, also reload messages
      setSelectedThread((current) => {
        if (current && current.remoteNumber === event.payload.remoteNumber) {
          loadMessages(current.id);
        }
        return current;
      });
    }).then((fn) => { unlisten = fn; }).catch(console.error);

    // Real-time delivery status updates
    let unlistenStatus: (() => void) | null = null;
    listen<{ id: string; status: MessageStatus }>("sip-message-status", (event) => {
      setMessages((prev) =>
        prev.map((m) =>
          m.id === event.payload.id ? { ...m, status: event.payload.status } : m
        )
      );
    }).then((fn) => { unlistenStatus = fn; }).catch(console.error);

    return () => { unlisten?.(); unlistenStatus?.(); };
  }, []);

  useEffect(() => {
    if (selectedThreadId) {
      loadMessages(selectedThreadId);
      messageApi.markRead(selectedThreadId).catch(console.error);
    }
  }, [selectedThreadId]);

  useEffect(() => {
    const number = new URLSearchParams(location.search).get("number")?.trim() ?? "";
    if (!number || lastComposePrefillRef.current === number) return;

    lastComposePrefillRef.current = number;
    setComposing(true);
    setSelectedThread(null);
    setMessages([]);
    setComposeNumber(number);
    setComposeMessage("");
    setSendError(null);
  }, [location.search]);

  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages]);

  async function loadThreads() {
    try {
      const data = await messageApi.getThreads();
      setThreads(data);
      return data;
    } catch (err) {
      console.error("Failed to load threads:", err);
      return [];
    } finally {
      setLoading(false);
    }
  }

  async function loadMessages(threadId: string) {
    try {
      const data = await messageApi.getMessages(threadId, 100);
      setMessages(data);
    } catch (err) {
      console.error("Failed to load messages:", err);
    }
  }

  async function handleSend() {
    if (!newMessage.trim() || !selectedThread) return;

    const accountId = selectedThread.accountId || getActiveAccountId();
    if (!accountId) {
      setSendError("No SIP account is available.");
      return;
    }

    try {
      setSendError(null);
      await messageApi.send({
        remoteNumber: selectedThread.remoteNumber,
        content: newMessage.trim(),
        accountId,
      });
      setNewMessage("");
      loadMessages(selectedThread.id);
      loadThreads();
    } catch (err) {
      console.error("Failed to send message:", err);
      setSendError("Message could not be sent.");
    }
  }

  function getActiveAccountId() {
    return (
      selectedAccountId ||
      accounts.find((a) => a.enabled)?.id ||
      accounts[0]?.id ||
      ""
    );
  }

  async function handleComposeSend() {
    const remoteNumber = composeNumber.trim();
    const content = composeMessage.trim();
    if (!remoteNumber || !content) return;

    const accountId = getActiveAccountId();
    if (!accountId) {
      setSendError("No SIP account is available.");
      return;
    }

    try {
      setSendError(null);
      await messageApi.send({
        remoteNumber,
        content,
        accountId,
      });
      setComposeNumber("");
      setComposeMessage("");
      setComposing(false);
      const updatedThreads = await loadThreads();
      const selected =
        updatedThreads.find((thread) => thread.remoteNumber === remoteNumber) ||
        updatedThreads[0] ||
        null;
      setSelectedThread(selected);
      if (selected) {
        await loadMessages(selected.id);
      }
    } catch (err) {
      console.error("Failed to send message:", err);
      setSendError("Message could not be sent.");
    }
  }

  async function handleRetry(msg: Message) {
    if (!selectedThread) return;
    const accountId = accounts.find((a) => a.enabled)?.id;
    if (!accountId) return;

    try {
      await messageApi.retry(msg.id, selectedThread.remoteNumber, msg.content, accountId);
      loadMessages(selectedThread.id);
    } catch (err) {
      console.error("Failed to retry message:", err);
    }
  }

  async function handleDeleteThread(threadId: string) {
    try {
      await messageApi.deleteThread(threadId);
      setThreads((prev) => prev.filter((t) => t.id !== threadId));
      if (selectedThread?.id === threadId) {
        setSelectedThread(null);
        setMessages([]);
      }
    } catch (err) {
      console.error("Failed to delete thread:", err);
    }
  }

  if (composing) {
    return (
      <div className="flex flex-col h-full">
        <div className="flex items-center gap-2 sm:gap-3 px-2 sm:px-4 md:px-6 py-2 sm:py-3 border-b border-white/5 bg-surface-950/20 backdrop-blur-sm">
          <button
            onClick={() => {
              setComposing(false);
              setSendError(null);
            }}
            className="p-1 sm:p-1.5 text-surface-400 hover:text-white hover:bg-white/10 rounded-full transition-colors"
            title="Close composer"
          >
            <X className="w-4 h-4 sm:w-5 sm:h-5" />
          </button>
          <div className="flex-1 min-w-0">
            <h2 className="text-sm sm:text-base md:text-lg font-light text-white truncate">
              New message
            </h2>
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
                onChange={(e) => setComposeNumber(e.target.value)}
                placeholder="Number or SIP user"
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
                onChange={(e) => setComposeMessage(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    handleComposeSend();
                  }
                }}
                placeholder="Type a message..."
                rows={5}
                className="w-full bg-white/5 border border-white/10 text-white placeholder-surface-500 rounded-xl px-3 py-2.5 focus:outline-none focus:border-white/20 focus:bg-white/10 transition-all text-sm resize-none"
              />
            </label>
            {sendError && (
              <p className="text-[11px] text-danger-400">{sendError}</p>
            )}
          </div>
        </div>

        <div className="px-2 sm:px-4 md:px-6 py-3 sm:py-4 border-t border-white/5 bg-surface-950/20 backdrop-blur-sm">
          <div className="responsive-list">
            <button
              onClick={handleComposeSend}
              disabled={!composeNumber.trim() || !composeMessage.trim()}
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
            onClick={() => {
              setSelectedThread(null);
              setMessages([]);
            }}
            className="p-1 sm:p-1.5 text-surface-400 hover:text-white hover:bg-white/10 rounded-full transition-colors"
          >
            <ArrowLeft className="w-4 h-4 sm:w-5 sm:h-5" />
          </button>
          <div className="flex-1 min-w-0">
            <h2 className="text-sm sm:text-base md:text-lg font-light text-white truncate">
              {selectedThread.remoteName || selectedThread.remoteNumber}
            </h2>
            {selectedThread.remoteName && (
              <p className="text-[10px] sm:text-xs text-surface-400 truncate opacity-80 uppercase tracking-widest">
                {selectedThread.remoteNumber}
              </p>
            )}
          </div>
        </div>

        {/* Messages */}
        <div className="flex-1 overflow-y-auto px-2 sm:px-4 md:px-6 py-2 sm:py-3 space-y-2 sm:space-y-3">
          <div className="responsive-list">
            {messages.length === 0 ? (
              <div className="flex items-center justify-center h-full text-surface-500 text-xs sm:text-sm">
                No messages yet
              </div>
            ) : (
              messages.map((msg) => (
                <MessageBubble key={msg.id} message={msg} onRetry={handleRetry} />
              ))
            )}
            <div ref={messagesEndRef} />
          </div>
        </div>

        {/* Input */}
        <div className="px-2 sm:px-4 md:px-6 py-3 sm:py-4 border-t border-white/5 bg-surface-950/20 backdrop-blur-sm">
          <div className="responsive-list">
            {sendError && (
              <p className="mb-2 text-[11px] text-danger-400">{sendError}</p>
            )}
            <div className="flex items-end gap-2 sm:gap-3">
              <textarea
                value={newMessage}
                onChange={(e) => {
                  setNewMessage(e.target.value);
                  e.target.style.height = "auto";
                  e.target.style.height = `${Math.min(e.target.scrollHeight, 120)}px`;
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    handleSend();
                  }
                }}
                placeholder="Type a message..."
                rows={1}
                className="flex-1 bg-white/5 border border-white/10 text-white placeholder-surface-500 rounded-2xl px-4 py-3 focus:outline-none focus:border-white/20 focus:bg-white/10 transition-all backdrop-blur-md shadow-sm text-sm resize-none overflow-y-auto"
                style={{ minHeight: "44px", maxHeight: "120px" }}
              />
              <button
                onClick={handleSend}
                disabled={!newMessage.trim()}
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
              onClick={() => {
                setComposing(true);
                setSelectedThread(null);
                setMessages([]);
                setSendError(null);
              }}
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
                  onClick={() => setSelectedThread(thread)}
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
  onClick,
  onDelete,
}: {
  thread: MessageThread;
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
      <div
        onClick={onClick}
        className="flex items-center gap-3 sm:gap-4 p-2 sm:p-3 md:p-4 rounded-2xl sm:rounded-3xl hover:bg-white/5 border border-transparent hover:border-white/10 backdrop-blur-sm transition-all duration-300 cursor-pointer mb-1 group"
      >
        {/* Avatar */}
        <div className="w-10 h-10 sm:w-12 sm:h-12 md:w-14 md:h-14 rounded-full bg-white/10 border border-white/5 flex items-center justify-center text-white shrink-0 shadow-inner group-hover:scale-105 transition-transform duration-300">
          <User className="w-5 h-5 sm:w-6 sm:h-6 opacity-60" />
        </div>

        {/* Info */}
        <div className="flex-1 min-w-0">
          <div className="flex items-center justify-between gap-2">
            <span className="text-sm sm:text-base md:text-lg font-light text-white truncate drop-shadow-sm">
              {thread.remoteName || thread.remoteNumber}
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
      </div>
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
          {isFailed && onRetry && (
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
