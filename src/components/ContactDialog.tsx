import { Star, User, X } from "lucide-react";
import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import type { Contact, ContactPayload } from "../types";
import { contactApi } from "../utils/api";
import { restoreDialogFocus } from "../utils/dialogFocus";

interface Props {
  contact?: Contact | null;
  initialNumber?: string;
  onClose: () => void;
  onSaved: (contact: Contact) => void;
  returnFocusRef?: RefObject<HTMLElement>;
}

const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "input:not([disabled])",
  "textarea:not([disabled])",
  "select:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

const emptyPayload: ContactPayload = {
  name: "",
  number: "",
  phone: "",
  mobile: "",
  email: "",
  company: "",
  notes: "",
  starred: false,
};

const fieldDefs: Array<{ key: keyof ContactPayload; label: string; type?: string }> = [
  { key: "name", label: "Name" },
  { key: "number", label: "Number" },
  { key: "phone", label: "Phone" },
  { key: "mobile", label: "Mobile" },
  { key: "email", label: "Email", type: "email" },
  { key: "company", label: "Company" },
];

export function ContactDialog({
  contact,
  initialNumber,
  onClose,
  onSaved,
  returnFocusRef,
}: Props) {
  const isEdit = !!contact;
  const [form, setForm] = useState<ContactPayload>(emptyPayload);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(
    document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );
  const onCloseRef = useRef(onClose);
  const savingRef = useRef(saving);
  const titleId = useId();
  const notesId = useId();
  onCloseRef.current = onClose;
  savingRef.current = saving;

  useEffect(() => {
    if (contact) {
      setForm({
        name: contact.name,
        number: contact.number,
        phone: contact.phone,
        mobile: contact.mobile,
        email: contact.email,
        company: contact.company,
        notes: contact.notes,
        starred: contact.starred,
      });
    } else if (initialNumber) {
      setForm({ ...emptyPayload, number: initialNumber });
    } else {
      setForm(emptyPayload);
    }
    setError("");
  }, [contact, initialNumber]);

  useEffect(() => {
    const fallbackFocus = returnFocusRef?.current ?? null;
    const previousFocus = previousFocusRef.current;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (!savingRef.current) {
          event.preventDefault();
          onCloseRef.current();
        }
        return;
      }
      if (event.key !== "Tab" || !dialogRef.current) return;

      const focusable = Array.from(
        dialogRef.current.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
      );
      if (focusable.length === 0) {
        event.preventDefault();
        dialogRef.current.focus();
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const activeElement =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      if (!activeElement || !focusable.includes(activeElement)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
      } else if (event.shiftKey && activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
      restoreDialogFocus(previousFocus, fallbackFocus);
    };
  }, [returnFocusRef]);

  const canSave = useMemo(() => {
    return Boolean(form.name.trim() || form.number.trim());
  }, [form.name, form.number]);

  function setField<K extends keyof ContactPayload>(key: K, value: ContactPayload[K]) {
    setForm((prev) => ({ ...prev, [key]: value }));
  }

  async function handleSave() {
    if (!canSave) {
      setError("Name or number is required");
      return;
    }

    const payload: ContactPayload = {
      ...form,
      name: form.name.trim(),
      number: form.number.trim(),
      phone: form.phone.trim(),
      mobile: form.mobile.trim(),
      email: form.email.trim(),
      company: form.company.trim(),
      notes: form.notes.trim(),
    };

    setSaving(true);
    setError("");
    try {
      let result: Contact;
      if (isEdit && contact) {
        await contactApi.update(contact.id, payload);
        result = {
          ...contact,
          ...payload,
          presence: contact.presence,
          avatarUrl: contact.avatarUrl,
        };
      } else {
        result = await contactApi.add(payload);
      }
      onSaved(result);
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="fixed inset-0 z-[90] flex items-start justify-center px-3 sm:px-4 pt-11 sm:pt-12 pb-[84px] animate-fade-in">
      <button
        type="button"
        tabIndex={-1}
        aria-label="Close contact dialog"
        disabled={saving}
        className="absolute inset-0 bg-surface-950/75 backdrop-blur-md"
        onClick={onClose}
      />

      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-busy={saving}
        tabIndex={-1}
        className="relative w-full max-w-[380px] h-full max-h-[calc(100dvh-100px)] bg-surface-900/90 backdrop-blur-2xl border border-white/10 rounded-[26px] shadow-[0_28px_64px_-18px_rgba(0,0,0,0.75)] overflow-hidden flex flex-col"
      >
        {/* Header */}
        <div className="flex items-center justify-between px-4 py-3 border-b border-white/10 bg-white/[0.02]">
          <div className="flex items-center gap-2">
            <div className="w-7 h-7 rounded-xl bg-primary-500/15 border border-primary-500/30 flex items-center justify-center shadow-[0_0_18px_rgba(59,130,246,0.2)]">
              <User aria-hidden="true" className="w-4 h-4 text-primary-400" />
            </div>
            <h3 id={titleId} className="text-sm font-semibold text-white tracking-tight">
              {isEdit ? "Edit Contact" : "New Contact"}
            </h3>
          </div>
          <button
            type="button"
            aria-label="Close contact dialog"
            disabled={saving}
            onClick={onClose}
            className="p-1.5 text-surface-400 hover:text-white hover:bg-white/10 rounded-lg transition-colors disabled:cursor-not-allowed disabled:opacity-40"
          >
            <X aria-hidden="true" className="w-4 h-4" />
          </button>
        </div>

        {/* Form */}
        <div className="flex-1 overflow-y-auto overscroll-contain px-4 py-3 space-y-3">
          {fieldDefs.map((field, index) => (
            <Field
              key={field.key}
              label={field.label}
              value={form[field.key] as string}
              onChange={(v) => setField(field.key, v)}
              type={field.type}
              autoFocus={index === 0}
              disabled={saving}
            />
          ))}

          <div>
            <label htmlFor={notesId} className="text-[11px] text-surface-400 font-medium mb-1 block">Notes</label>
            <textarea
              id={notesId}
              value={form.notes}
              onChange={(e) => setField("notes", e.target.value)}
              disabled={saving}
              rows={3}
              className="input resize-none disabled:cursor-not-allowed disabled:opacity-50"
            />
          </div>

          {/* Starred toggle */}
          <button
            type="button"
            onClick={() => setField("starred", !form.starred)}
            disabled={saving}
            className="w-full flex items-center gap-2 px-3 py-2 rounded-xl bg-white/5 hover:bg-white/10 border border-white/10 transition-colors text-left disabled:cursor-not-allowed disabled:opacity-50"
          >
            <Star
              aria-hidden="true"
              className={`w-4 h-4 ${form.starred ? "text-accent-400 fill-accent-400" : "text-surface-500"}`}
            />
            <span className={form.starred ? "text-accent-300 text-xs font-medium" : "text-surface-400 text-xs"}>
              {form.starred ? "Starred" : "Add to favorites"}
            </span>
          </button>
        </div>

        {/* Error */}
        {error && (
          <p role="alert" className="text-xs text-danger-400 text-center px-4 pb-1">{error}</p>
        )}

        {/* Actions */}
        <div className="shrink-0 flex gap-2 px-4 py-3 border-t border-white/10 bg-white/[0.02]">
          <button
            type="button"
            onClick={onClose}
            disabled={saving}
            className="flex-1 py-2 rounded-xl bg-white/5 border border-white/10 text-surface-300 text-xs font-medium hover:bg-white/10 transition-colors disabled:cursor-not-allowed disabled:opacity-50"
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={() => void handleSave()}
            disabled={saving || !canSave}
            className="flex-1 py-2 rounded-xl bg-primary-600 hover:bg-primary-500 text-white text-xs font-semibold transition-colors disabled:opacity-40 disabled:cursor-not-allowed shadow-[0_8px_20px_-8px_rgba(59,130,246,0.55)]"
          >
            {saving ? "Saving..." : isEdit ? "Update" : "Add"}
          </button>
        </div>
      </div>
    </div>
  );
}

function Field({
  label,
  value,
  onChange,
  type = "text",
  autoFocus = false,
  disabled = false,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  type?: string;
  autoFocus?: boolean;
  disabled?: boolean;
}) {
  const inputId = useId();

  return (
    <div>
      <label htmlFor={inputId} className="text-[11px] text-surface-400 font-medium mb-1 block">{label}</label>
      <input
        id={inputId}
        type={type}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        disabled={disabled}
        className="input disabled:cursor-not-allowed disabled:opacity-50"
        autoFocus={autoFocus}
      />
    </div>
  );
}
