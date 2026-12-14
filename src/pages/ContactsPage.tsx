import { Copy, Download, MessageCircle, Pencil, Phone as PhoneIcon, Search, Star, Trash2, Upload, User, UserPlus, Video } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { ContactDialog } from "../components/ContactDialog";
import { ContextMenu, type MenuItem } from "../components/ContextMenu";
import { RowActionMenu, type RowActionItem } from "../components/RowActionMenu";
import { useAccountStore, useCallStore } from "../store";
import { useAppStore } from "../store/appStore";
import type { Contact } from "../types";
import { contactApi, dataApi } from "../utils/api";
import { contactImportSummary } from "../utils/contactImport";
import { startOutgoingCall } from "../utils/outgoingCall";
import { copyTextToClipboard } from "../utils/clipboard";
import {
  WINDOWS_ALPHA_CAPABILITIES,
} from "../utils/productCapabilities";

export function ContactsPage() {
  const [contacts, setContacts] = useState<Contact[]>([]);
  const [searchQuery, setSearchQuery] = useState("");
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [dataBusy, setDataBusy] = useState(false);
  const dataBusyRef = useRef(false);
  const requestGeneration = useRef(0);

  const [showDialog, setShowDialog] = useState(false);
  const [editContact, setEditContact] = useState<Contact | null>(null);
  const [alertInfo, setAlertInfo] = useState<{ title: string; message: string } | null>(null);
  const [pendingDelete, setPendingDelete] = useState<Contact | null>(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const addContactButtonRef = useRef<HTMLButtonElement | null>(null);

  const loadContacts = useCallback(async () => {
    const request = ++requestGeneration.current;
    setLoading(true);
    try {
      const data = searchQuery.trim() ? await contactApi.search(searchQuery) : await contactApi.getAll();
      if (request === requestGeneration.current) { setContacts(data); setLoadError(null); }
    } catch {
      if (request === requestGeneration.current) setLoadError("Contacts could not be loaded.");
    } finally {
      if (request === requestGeneration.current) setLoading(false);
    }
  }, [searchQuery]);
  useEffect(() => {
    void loadContacts();
    return () => { requestGeneration.current += 1; };
  }, [loadContacts]);

  async function confirmDelete() {
    if (!pendingDelete || deleteBusy) return;

    setDeleteBusy(true);
    setDeleteError(null);
    try {
      await contactApi.delete(pendingDelete.id);
      requestGeneration.current += 1;
      setContacts((current) =>
        current.filter((contact) => contact.id !== pendingDelete.id),
      );
      setPendingDelete(null);
    } catch {
      setDeleteError("The contact could not be deleted. Please try again.");
    } finally {
      setDeleteBusy(false);
    }
  }

  return (
    <div className="flex flex-col h-full">
      {/* Header with search and actions */}
      <div className="px-2 sm:px-4 md:px-6 pt-2 sm:pt-3 pb-2 sm:pb-3 border-b border-white/5 bg-surface-950/20 backdrop-blur-sm z-10 shrink-0">
        <div className="responsive-list">
          <div className="flex flex-col gap-2 sm:gap-3">
            <div className="flex items-center justify-between">
              <h1 className="text-sm sm:text-base md:text-lg font-light tracking-wide text-white">Contacts</h1>
            </div>
            <div className="flex items-center gap-2 sm:gap-3">
              <div className="relative flex-1 min-w-0">
                <Search
                  size={14}
                  aria-hidden="true"
                  className="absolute left-3 sm:left-4 top-1/2 -translate-y-1/2 text-surface-400 sm:w-4 sm:h-4"
                />
                <input
                  type="text"
                  aria-label="Search contacts"
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  placeholder="Search contacts..."
                  className="w-full bg-white/5 border border-white/10 backdrop-blur-md text-white text-sm sm:text-base font-light rounded-2xl pl-10 px-4 py-2 sm:py-2.5
                             outline-none focus:border-white/20 focus:bg-white/10 focus-visible:ring-2 focus-visible:ring-accent-400/50
                             transition-all shadow-sm placeholder-white/20"
                />
              </div>
              <button
                type="button"
                disabled={dataBusy}
                aria-label="Export contacts"
                onClick={async () => {
                  if (dataBusyRef.current) return;
                  dataBusyRef.current = true; setDataBusy(true);
                  try {
                    const { save } = await import("@tauri-apps/plugin-dialog");
                    const path = await save({
                      defaultPath: "contacts.csv",
                      filters: [{ name: "CSV", extensions: ["csv"] }],
                    });
                    if (path) {
                      const count = await dataApi.exportContacts(path);
                      setAlertInfo({ title: "Export Success", message: `Successfully exported ${count} contacts to CSV.` });
                    }
                  } catch {
                    setAlertInfo({ title: "Export failed", message: "Contacts could not be exported. Please try again." });
                  } finally { dataBusyRef.current = false; setDataBusy(false); }
                }}
                className="p-2 sm:p-2.5 text-surface-400 hover:text-white hover:bg-white/10 border border-transparent hover:border-white/10 rounded-xl transition-all shadow-sm"
                title="Export"
              >
                <Download aria-hidden="true" className="w-4 h-4 sm:w-5 sm:h-5 text-surface-300" />
              </button>
              <button
                type="button"
                disabled={dataBusy}
                aria-label="Import contacts"
                onClick={async () => {
                  if (dataBusyRef.current) return;
                  dataBusyRef.current = true; setDataBusy(true);
                  try {
                    const { open } = await import("@tauri-apps/plugin-dialog");
                    const path = await open({
                      filters: [{ name: "CSV", extensions: ["csv"] }],
                    });
                    if (path && typeof path === "string") {
                      const result = await dataApi.importContacts(path);
                      setAlertInfo(contactImportSummary(result));
                      loadContacts();
                    }
                  } catch {
                    setAlertInfo({ title: "Import failed", message: "The contacts file could not be imported. Please check the file and try again." });
                  } finally { dataBusyRef.current = false; setDataBusy(false); }
                }}
                className="p-2 sm:p-2.5 text-surface-400 hover:text-white hover:bg-white/10 border border-transparent hover:border-white/10 rounded-xl transition-all shadow-sm"
                title="Import"
              >
                <Upload aria-hidden="true" className="w-4 h-4 sm:w-5 sm:h-5 text-surface-300" />
              </button>
            </div>
          </div>
        </div>
      </div>

      {loadError && <div role="alert" className="px-4 py-2 text-xs text-danger-300">{loadError} <button type="button" onClick={() => void loadContacts()} className="underline">Retry</button></div>}
      {/* Contact list */}
      <div className="flex-1 overflow-y-auto px-2 sm:px-4 md:px-6">
        <div className="responsive-list">
          {loading ? (
            <div className="flex items-center justify-center h-32 sm:h-48">
              <div className="w-6 h-6 sm:w-8 sm:h-8 border-2 border-accent-400 border-t-transparent rounded-full animate-spin" />
            </div>
          ) : contacts.length === 0 ? (
            <EmptyState />
          ) : (
            <div className="space-y-0.5 sm:space-y-1 pb-2">
              {contacts.map((contact) => (
                <ContactItem 
                  key={contact.id} 
                  contact={contact} 
                  onDelete={(item) => {
                    setDeleteError(null);
                    setPendingDelete(item);
                  }}
                  onEdit={(c) => { setEditContact(c); setShowDialog(true); }}
                />
              ))}
            </div>
          )}
        </div>
      </div>

      {/* Add button */}
      <div className="px-4 shrink-0 pb-4 pt-2">
        <div className="responsive-list">
          <button
            ref={addContactButtonRef}
            type="button"
            onClick={() => { setEditContact(null); setShowDialog(true); }}
            className="w-full h-12 flex items-center justify-center gap-3 transition-all active:scale-95 group rounded-xl bg-white/5 border border-white/10 hover:bg-white/10 backdrop-blur-md shadow-sm"
          >
            <div className="w-8 h-8 rounded-full bg-white/10 flex items-center justify-center group-hover:bg-primary-500/20 group-hover:scale-110 transition-all shadow-inner">
              <UserPlus aria-hidden="true" className="w-4 h-4 text-white drop-shadow-sm" />
            </div>
            <span className="text-sm font-light tracking-wide text-white drop-shadow-sm">Add New Contact</span>
          </button>
        </div>
      </div>

      {/* Contact dialog */}
      {showDialog && (
        <ContactDialog
          contact={editContact}
          onClose={() => { setShowDialog(false); setEditContact(null); }}
          onSaved={() => loadContacts()}
          returnFocusRef={addContactButtonRef}
        />
      )}
      <ConfirmDialog
        isOpen={!!alertInfo}
        title={alertInfo?.title}
        message={alertInfo?.message || ""}
        confirmLabel="Close"
        onConfirm={() => setAlertInfo(null)}
        onCancel={() => setAlertInfo(null)}
        type="info"
      />
      <ConfirmDialog
        isOpen={!!pendingDelete}
        title={`Delete ${
          pendingDelete?.name?.trim() ||
          pendingDelete?.number?.trim() ||
          pendingDelete?.phone?.trim() ||
          pendingDelete?.mobile?.trim() ||
          "this contact"
        }?`}
        message="This contact will be removed from saved contacts. This action cannot be undone."
        confirmLabel="Delete"
        onConfirm={() => void confirmDelete()}
        onCancel={() => {
          if (deleteBusy) return;
          setPendingDelete(null);
          setDeleteError(null);
        }}
        type="danger"
        busy={deleteBusy}
        errorMessage={deleteError}
        returnFocusRef={addContactButtonRef}
      />
    </div>
  );
}

function ContactItem({ 
  contact, 
  onDelete, 
  onEdit,
}: { 
  contact: Contact; 
  onDelete: (contact: Contact) => void;
  onEdit: (c: Contact) => void;
}) {
  const navigate = useNavigate();
  const accounts = useAccountStore((s) => s.accounts);
  const selectedAccountId = useAccountStore((s) => s.selectedAccountId);
  const videoAvailable = useAppStore(
    (s) => WINDOWS_ALPHA_CAPABILITIES.videoCalls && s.videoAvailable,
  );
  const messagingDisabled = useAppStore((s) => s.settings?.disableMessaging ?? false);
  const number = contact.number || contact.phone || contact.mobile || "";
  const callStarting = useCallStore((state) => state.outgoingAttempt !== null);

  const getCallAccount = () =>
    accounts.find((account) => account.id === selectedAccountId) ||
    accounts.find((account) => account.enabled);

  const handleCall = (enableVideo = false) => {
    const account = getCallAccount();
    const result = startOutgoingCall({ number, accountId: account?.id, remoteName: contact.name, enableVideo });
    if (result.ok) {
      navigate("/");
    } else {
      useCallStore.getState().setCallActionError(result.error);
    }
  };

  const handleMessage = () => {
    if (!number || messagingDisabled) return;
    navigate(`/messages?number=${encodeURIComponent(number)}`);
  };

  const displayName = contact.name.trim() || number || "Unnamed contact";
  const company = contact.company.trim();
  const displaySubline = [number, company].filter(Boolean).join(" · ") || "No number";
  const initials = contact.name
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0])
    .join("")
    .toUpperCase();

  const actionItems: RowActionItem[] = [
    {
      id: "message",
      label: "Message",
      ariaLabel: `Message ${displayName} at ${number || "unknown number"}`,
      icon: <MessageCircle className="h-3.5 w-3.5" />,
      onSelect: handleMessage,
      disabled: messagingDisabled || !number,
    },
    {
      id: "edit",
      label: "Edit contact",
      ariaLabel: `Edit ${displayName}`,
      icon: <Pencil className="h-3.5 w-3.5" />,
      onSelect: () => onEdit(contact),
    },
    {
      id: "copy-number",
      label: "Copy number",
      ariaLabel: `Copy number for ${displayName}`,
      icon: <Copy className="h-3.5 w-3.5" />,
      onSelect: async () => {
        await copyTextToClipboard(number);
      },
      disabled: !number,
    },
    {
      id: "delete",
      label: "Delete contact",
      ariaLabel: `Delete ${displayName}`,
      icon: <Trash2 className="h-3.5 w-3.5" />,
      onSelect: () => onDelete(contact),
      danger: true,
      separator: true,
    },
  ];
  if (WINDOWS_ALPHA_CAPABILITIES.videoCalls) {
    actionItems.splice(1, 0, {
      id: "video-call",
      label: "Video call",
      ariaLabel: `Video call ${displayName} at ${number || "unknown number"}`,
      icon: <Video className="h-3.5 w-3.5" />,
      onSelect: () => handleCall(true),
      disabled: !videoAvailable || !number || callStarting,
    });
  }
  const contextMenuItems: MenuItem[] = [
    {
      label: "Call",
      onClick: () => void handleCall(false),
      disabled: !number || callStarting,
    },
    ...actionItems.map((item) => ({
      label: item.label,
      onClick: () => void item.onSelect(),
      danger: item.danger,
      disabled: item.disabled,
      separator: item.separator,
    })),
  ];

  return (
    <ContextMenu items={contextMenuItems}>
      <div className="mb-1 grid min-h-16 grid-cols-[2.5rem_minmax(0,1fr)_auto] items-center gap-2 rounded-xl border border-white/5 bg-white/[0.025] px-2 py-2 backdrop-blur-sm transition-colors hover:border-white/10 hover:bg-white/[0.045]">
        <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full border border-white/10 bg-white/[0.07] text-xs font-semibold tracking-wide text-surface-200 shadow-inner">
          {initials ? (
            <span aria-hidden="true">{initials}</span>
          ) : (
            <User aria-hidden="true" className="h-4 w-4 text-surface-400" />
          )}
        </div>

        <div className="min-w-0">
          <div className="flex min-w-0 items-center gap-1.5">
            <span className="truncate text-sm font-semibold leading-tight text-white" title={displayName}>
              {displayName}
            </span>
            {contact.starred && (
              <>
                <Star
                  aria-hidden="true"
                  size={12}
                  className="shrink-0 fill-warning-400 text-warning-400"
                />
                <span className="sr-only">Favorite contact</span>
              </>
            )}
          </div>
          <span
            className="mt-1 block truncate text-[10px] tracking-wide text-surface-400"
            title={displaySubline}
          >
            {displaySubline}
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            onClick={() => void handleCall(false)}
            disabled={!number || callStarting}
            aria-label={`Call ${displayName} at ${number || "unknown number"}`}
            title={`Call ${displayName}`}
            className="inline-flex h-9 w-9 shrink-0 touch-manipulation items-center justify-center rounded-xl border border-white/10 bg-white/5 text-surface-300 transition-colors hover:border-success-400/50 hover:bg-success-500/15 hover:text-success-300 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-success-400/60 disabled:cursor-not-allowed disabled:opacity-40 [@media(pointer:coarse)]:h-11 [@media(pointer:coarse)]:w-11"
          >
            <PhoneIcon aria-hidden="true" className="h-4 w-4" />
          </button>
          <RowActionMenu
            label={`More actions for ${displayName}`}
            items={actionItems}
          />
        </div>
      </div>
    </ContextMenu>
  );
}

function EmptyState() {
  return (
    <div className="flex flex-col items-center justify-center h-24 sm:h-32 md:h-40 text-surface-500">
      <Users size={24} className="mb-1.5 sm:mb-2 text-surface-600 sm:w-8 sm:h-8 md:w-10 md:h-10" />
      <p className="text-xs sm:text-sm md:text-base">No contacts yet</p>
      <p className="text-[10px] sm:text-xs md:text-sm text-surface-600 mt-0.5 sm:mt-1">
        Add your first contact
      </p>
    </div>
  );
}

function Users({ size, className }: { size: number; className?: string }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
    >
      <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
      <circle cx="9" cy="7" r="4" />
      <path d="M22 21v-2a4 4 0 0 0-3-3.87" />
      <path d="M16 3.13a4 4 0 0 1 0 7.75" />
    </svg>
  );
}
