import { ArrowLeft, Loader2, Plus } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import { SipAccountCard } from "../../components/SipAccountCard";
import { SipAccountForm } from "../../components/settings/SipAccountForm";
import { useAccountStore } from "../../store/accountStore";
import { useAccountEditorGuardStore } from "../../store/accountEditorGuardStore";
import type { Account } from "../../types";
import {
  ACCOUNT_FORM_FIELD_ORDER,
  accountAuthenticationBindingChanged,
  accountFormToPayload,
  accountFormsEqual,
  accountToFormValues,
  DEFAULT_ACCOUNT_FORM,
  firstAccountFormErrorField,
  getAccountBackendFieldErrors,
  type AccountFormErrors,
  type AccountFormField,
  type AccountFormValues,
  validateAccountForm,
  withConnectionPreset,
} from "../../utils/accountForm";
import { resolveAccountSettingsNavigation } from "../../utils/accountSettingsNavigation";
import { accountApi } from "../../utils/api";
import { getRegistrationStatusAction } from "../../utils/registrationStatusToggle";
import { isStreamRegistrationError, settingsRegistrationError } from "../../utils/sipRegistration";
import {
  applyWindowsAlphaAccountDefaults,
  connectionPreset,
  SECURE_CONNECTION_PRESET,
  type SipConnectionPreset,
  getUnsupportedAccountCapabilityReasons,
} from "../../utils/productCapabilities";

const ACCOUNT_FIELD_ELEMENT_IDS: Record<AccountFormField, string> = {
  label: "account-label",
  server: "account-server",
  port: "account-port",
  username: "account-username",
  password: "account-password",
  domain: "account-domain",
  authId: "account-auth-id",
  displayName: "account-display-name",
  dialingPrefix: "account-dialing-prefix",
  keepAlive: "account-keep-alive",
  registerRefresh: "account-register-refresh",
};

function emptyAccountForm(): AccountFormValues {
  return { ...DEFAULT_ACCOUNT_FORM };
}

export function AccountSettingsPage() {
  const navigate = useNavigate();
  const location = useLocation();
  const [searchParams, setSearchParams] = useSearchParams();
  const navigationContext = resolveAccountSettingsNavigation(location.state);
  const { accounts, setAccounts, registrationStatuses, unregisterFailureMessages, updateRegistrationStatus, runRegistrationCommand } =
    useAccountStore();
  const setAccountEditorGuard = useAccountEditorGuardStore((state) => state.setAccountEditorGuard);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState(false);
  const [showForm, setShowForm] = useState(
    () => navigationContext.openNewAccount || searchParams.get("new") === "1"
  );
  const [editingId, setEditingId] = useState<string | null>(null);
  const [formData, setFormData] = useState<AccountFormValues>(emptyAccountForm);
  const [formBaseline, setFormBaseline] = useState<AccountFormValues>(emptyAccountForm);
  const [fieldErrors, setFieldErrors] = useState<AccountFormErrors>({});
  const [showDiscardConfirm, setShowDiscardConfirm] = useState(false);
  const [deleteId, setDeleteId] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [noticeMsg, setNoticeMsg] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const saveInFlight = useRef(false);
  const formDirty = showForm && !accountFormsEqual(formData, formBaseline);

  const loadAccounts = useCallback(async () => {
    setLoading(true);
    setLoadError(false);
    try {
      setAccounts(await accountApi.getAll());
    } catch (error) {
      console.error("Failed to load accounts:", error);
      setLoadError(true);
    } finally {
      setLoading(false);
    }
  }, [setAccounts]);

  useEffect(() => {
    void loadAccounts();
  }, [loadAccounts]);

  useEffect(() => {
    setAccountEditorGuard(formDirty, saving);
    return () => setAccountEditorGuard(false, false);
  }, [formDirty, saving, setAccountEditorGuard]);

  useEffect(() => {
    if (!formDirty && !saving) return;
    const warnBeforeWindowClose = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", warnBeforeWindowClose);
    return () => window.removeEventListener("beforeunload", warnBeforeWindowClose);
  }, [formDirty, saving]);

  useEffect(() => {
    if (searchParams.get("new") !== "1") return;
    const emptyForm = emptyAccountForm();
    setEditingId(null);
    setFormData(emptyForm);
    setFormBaseline(emptyForm);
    setFieldErrors({});
    setErrorMsg(null);
    setShowForm(true);
    setSearchParams({}, { replace: true, state: location.state });
  }, [location.state, searchParams, setSearchParams]);

  function resetAccountForm() {
    const emptyForm = emptyAccountForm();
    setShowForm(false);
    setEditingId(null);
    setFormData(emptyForm);
    setFormBaseline(emptyForm);
    setFieldErrors({});
    setShowDiscardConfirm(false);
    setErrorMsg(null);
  }

  function finishAccountFormClose() {
    const creatingFromDialer = navigationContext.source === "dialer" && editingId === null;
    resetAccountForm();
    if (creatingFromDialer) {
      navigate(navigationContext.returnTo, { replace: true });
    }
  }

  function handleAccountFormBack() {
    if (!accountFormsEqual(formData, formBaseline)) {
      setShowDiscardConfirm(true);
      return;
    }
    finishAccountFormClose();
  }

  function openNewAccountForm() {
    const emptyForm = emptyAccountForm();
    setEditingId(null);
    setFormData(emptyForm);
    setFormBaseline(emptyForm);
    setFieldErrors({});
    setErrorMsg(null);
    setNoticeMsg(null);
    setShowForm(true);
  }

  function focusAccountField(field: AccountFormField | null) {
    if (!field) return;
    let attemptsRemaining = 2;
    const focusWhenRendered = () => {
      const element = document.getElementById(ACCOUNT_FIELD_ELEMENT_IDS[field]);
      if (element) {
        element.focus();
      } else if (attemptsRemaining > 0) {
        attemptsRemaining -= 1;
        window.requestAnimationFrame(focusWhenRendered);
      }
    };
    window.requestAnimationFrame(focusWhenRendered);
  }

  function validateCurrentAccountForm(values: AccountFormValues): AccountFormErrors {
    const errors = validateAccountForm(values);
    const editedAccount = editingId
      ? accounts.find((account) => account.id === editingId)
      : undefined;
    if (
      editedAccount?.hasPassword &&
      accountAuthenticationBindingChanged(editedAccount, values) &&
      values.password.length === 0
    ) {
      errors.password =
        "Re-enter the password when changing the registrar, security settings or authentication identity.";
    }
    return errors;
  }

  function handleFormChange<Field extends keyof AccountFormValues>(
    field: Field,
    value: AccountFormValues[Field]
  ) {
    const next = { ...formData, [field]: value };
    setFormData(next);
    setErrorMsg(null);

    if (ACCOUNT_FORM_FIELD_ORDER.includes(field as AccountFormField)) {
      const accountField = field as AccountFormField;
      if (fieldErrors[accountField]) {
        const nextError = validateCurrentAccountForm(next)[accountField];
        setFieldErrors((current) => ({ ...current, [accountField]: nextError }));
      }
      if (fieldErrors.password && accountField !== "password") {
        const nextPasswordError = validateCurrentAccountForm(next).password;
        setFieldErrors((current) => ({ ...current, password: nextPasswordError }));
      }
    }
  }

  function handleConnectionChange(preset: SipConnectionPreset, remediate = false) {
    const next = withConnectionPreset(formData, preset);
    setFormData(remediate ? applyWindowsAlphaAccountDefaults(next) : next);
    const errors = validateCurrentAccountForm(next);
    setFieldErrors((current) => ({
      ...current,
      port: current.port && errors.port,
      password: current.password && errors.password,
    }));
    setErrorMsg(null);
  }

  function handleFieldBlur(field: AccountFormField) {
    const nextError = validateCurrentAccountForm(formData)[field];
    setFieldErrors((current) => ({ ...current, [field]: nextError }));
  }

  async function handleSave() {
    if (saveInFlight.current) return;

    const validationErrors = validateCurrentAccountForm(formData);
    const editedAccount = editingId
      ? accounts.find((account) => account.id === editingId)
      : undefined;
    const firstError = firstAccountFormErrorField(validationErrors);
    if (firstError) {
      setFieldErrors(validationErrors);
      setErrorMsg(null);
      focusAccountField(firstError);
      return;
    }

    const unsupportedCapabilities = getUnsupportedAccountCapabilityReasons(formData);
    if (unsupportedCapabilities.length > 0) {
      setErrorMsg("Apply supported settings before saving this account.");
      return;
    }

    const editStatus = editingId
      ? (registrationStatuses[editingId] ?? editedAccount?.registrationStatus ?? "unregistered")
      : "unregistered";
    const editedActiveAccount = editStatus === "registered" || editStatus === "registering";

    try {
      saveInFlight.current = true;
      setSaving(true);
      setErrorMsg(null);
      setFieldErrors({});
      const payload = accountFormToPayload(formData);
      if (editingId) {
        await accountApi.update(editingId, payload);
        if (isStreamRegistrationError(editStatus) && useAccountStore.getState().getStatus(editingId) === editStatus) {
          updateRegistrationStatus(editingId, "unregistered");
        }
      } else {
        await accountApi.add(payload);
      }
      await loadAccounts();

      const createdFromDialer = !editingId && navigationContext.source === "dialer";
      resetAccountForm();
      setNoticeMsg(
        editedActiveAccount
          ? "Changes saved. Disconnection was requested. Check the account status before reconnecting."
          : "Account settings saved."
      );
      if (createdFromDialer) {
        navigate(navigationContext.returnTo, { replace: true });
      }
    } catch (error) {
      if (String(error).includes("This account has messages")) {
        setErrorMsg("This account has messages. Add a new account to change the server, port, SIP transport or identity.");
        return;
      }
      const backendFieldErrors = getAccountBackendFieldErrors(error);
      const firstBackendField = firstAccountFormErrorField(backendFieldErrors);
      if (firstBackendField) {
        setFieldErrors(backendFieldErrors);
        setErrorMsg(null);
        focusAccountField(firstBackendField);
      } else if (String(error).toLowerCase().includes("keyring")) {
        setErrorMsg("The password could not be stored in the operating system credential store.");
      } else {
        setErrorMsg("Account could not be saved. Review the settings and try again.");
      }
    } finally {
      saveInFlight.current = false;
      setSaving(false);
    }
  }

  async function doDelete() {
    if (!deleteId) return;
    try {
      await accountApi.delete(deleteId);
      await loadAccounts();
    } catch (error) {
      console.error("Failed to delete account:", error);
      setErrorMsg("Could not delete this SIP account. Please try again.");
    } finally {
      setDeleteId(null);
    }
  }

  async function handleRegister(id: string) {
    if (getRegistrationStatusAction(useAccountStore.getState().getStatus(id)) !== "go-online") return;
    try {
      setNoticeMsg(null);
      updateRegistrationStatus(id, "registering");
      await accountApi.register(id);
    } catch (error) {
      if (useAccountStore.getState().getStatus(id) === "registering") {
        updateRegistrationStatus(id, { error: { message: settingsRegistrationError(error) } });
      }
    }
  }

  async function handleUnregister(id: string) {
    if (useAccountStore.getState().getStatus(id) === "unregistering") return;
    try {
      setNoticeMsg(null);
      updateRegistrationStatus(id, "unregistering");
      await accountApi.unregister(id);
      if (useAccountStore.getState().getStatus(id) === "unregistering") {
        updateRegistrationStatus(id, "unregistered");
      }
    } catch {
      if (useAccountStore.getState().getStatus(id) === "unregistering") {
        updateRegistrationStatus(id, "unregisterFailed");
      }
    }
  }

  function handleEdit(account: Account) {
    const accountForm = accountToFormValues(account);
    setEditingId(account.id);
    setFormData(accountForm);
    setFormBaseline(accountForm);
    setFieldErrors({});
    setErrorMsg(null);
    setNoticeMsg(null);
    setShowForm(true);
  }

  if (showForm) {
    const unsupportedCapabilities = getUnsupportedAccountCapabilityReasons(formData);
    const editedAccount = editingId
      ? accounts.find((account) => account.id === editingId)
      : undefined;
    const passwordReentryRequired = Boolean(
      editedAccount?.hasPassword && accountAuthenticationBindingChanged(editedAccount, formData)
    );
    const editStatus = editingId
      ? (registrationStatuses[editingId] ?? editedAccount?.registrationStatus ?? "unregistered")
      : "unregistered";
    const activeRegistration = editStatus === "registered" || editStatus === "registering";

    return (
      <>
        <SipAccountForm
          values={formData}
          errors={fieldErrors}
          generalError={errorMsg}
          unsupportedCapabilities={unsupportedCapabilities}
          editing={editingId !== null}
          hasStoredPassword={Boolean(editedAccount?.hasPassword)}
          passwordReentryRequired={passwordReentryRequired}
          activeRegistration={activeRegistration}
          dirty={formDirty}
          saving={saving}
          onChange={handleFormChange}
          onConnectionChange={handleConnectionChange}
          onBlur={handleFieldBlur}
          onSubmit={() => void handleSave()}
          onCancel={handleAccountFormBack}
          onUseSupportedSettings={() =>
            handleConnectionChange(connectionPreset(formData) ?? SECURE_CONNECTION_PRESET, true)}
        />
        <ConfirmDialog
          isOpen={showDiscardConfirm}
          title="Discard account changes?"
          message="Your unsaved changes will be lost."
          confirmLabel="Discard"
          onConfirm={finishAccountFormClose}
          onCancel={() => setShowDiscardConfirm(false)}
          type="danger"
        />
      </>
    );
  }

  return (
    <div className="flex h-full flex-col bg-surface-950">
      <div className="flex h-12 items-center justify-between border-b border-surface-800 px-4">
        <div className="flex items-center gap-3">
          <button
            type="button"
            onClick={() => navigate(navigationContext.returnTo)}
            className="rounded p-1.5 text-surface-400 hover:text-white"
            aria-label="Back from SIP accounts"
          >
            <ArrowLeft size={18} />
          </button>
          <h2 className="text-sm font-semibold text-white">SIP Accounts</h2>
        </div>
        <button
          type="button"
          onClick={openNewAccountForm}
          className="flex h-8 w-8 items-center justify-center rounded-full border border-primary-500/30 bg-primary-600/20 text-primary-300 transition-colors hover:bg-primary-600/30 hover:text-white"
          title="Add SIP account"
          aria-label="Add SIP account"
        >
          <Plus size={15} />
        </button>
      </div>

      <div className="flex-1 overflow-y-auto p-4 pb-4">
        {noticeMsg && (
          <div
            role="status"
            className="mb-3 rounded-xl border border-success-500/20 bg-success-500/10 px-3 py-2.5 text-xs leading-relaxed text-success-200"
          >
            {noticeMsg}
          </div>
        )}

        {loading ? (
          <div
            role="status"
            aria-live="polite"
            className="flex items-center justify-center gap-2 py-8 text-sm text-surface-400"
          >
            <Loader2
              size={16}
              className="animate-spin motion-reduce:animate-none"
              aria-hidden="true"
            />
            Loading accounts...
          </div>
        ) : loadError ? (
          <div role="alert" className="py-10 text-center">
            <p className="text-sm font-medium text-danger-300">Could not load SIP accounts.</p>
            <p className="mt-1 text-xs text-surface-500">
              Check the application state and try again.
            </p>
            <button
              type="button"
              onClick={() => void loadAccounts()}
              className="btn btn-primary btn-sm mt-4"
            >
              Retry
            </button>
          </div>
        ) : accounts.length === 0 ? (
          <div className="py-12 text-center">
            <p className="text-sm font-medium text-surface-300">No SIP accounts yet</p>
            <p className="mt-1 text-xs text-surface-500">
              Add an account to place calls and send messages.
            </p>
            <button
              type="button"
              onClick={openNewAccountForm}
              className="btn btn-primary btn-sm mt-4"
            >
              Add SIP account
            </button>
          </div>
        ) : (
          <div className="space-y-3">
            {accounts.map((account) => {
              const status =
                registrationStatuses[account.id] ?? account.registrationStatus ?? "unregistered";
              const action = getRegistrationStatusAction(status);
              const unsupportedCapabilities = getUnsupportedAccountCapabilityReasons(account);
              const requiresRemediation = unsupportedCapabilities.length > 0;

              return (
                <SipAccountCard
                  key={account.id}
                  account={account}
                  status={status}
                  unregisterFailureMessage={unregisterFailureMessages.get(account.id)}
                  unsupportedCapabilities={unsupportedCapabilities}
                  onEdit={() => handleEdit(account)}
                  onDelete={() => setDeleteId(account.id)}
                  onPrimaryAction={() => {
                    if (status !== "unregisterFailed" && (requiresRemediation || !account.enabled)) {
                      handleEdit(account);
                    } else if (action === "go-offline") {
                      void runRegistrationCommand(account.id, action, () => handleUnregister(account.id));
                    } else if (action === "go-online") {
                      void runRegistrationCommand(account.id, action, () => handleRegister(account.id));
                    }
                  }}
                />
              );
            })}
          </div>
        )}
      </div>

      <ConfirmDialog
        isOpen={Boolean(deleteId)}
        title="Delete account?"
        message="This removes the account and its stored password from this device. This cannot be undone."
        confirmLabel="Remove"
        onConfirm={() => void doDelete()}
        onCancel={() => setDeleteId(null)}
        type="danger"
      />

      <ConfirmDialog
        isOpen={Boolean(errorMsg)}
        title="Error"
        message={errorMsg ?? ""}
        confirmLabel="OK"
        onConfirm={() => setErrorMsg(null)}
        onCancel={() => setErrorMsg(null)}
        type="danger"
      />
    </div>
  );
}
