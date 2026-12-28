import { clsx } from "clsx";
import { ArrowLeft, ChevronDown, Eye, EyeOff, Loader2 } from "lucide-react";
import { useEffect, useId, useState, type FormEvent, type ReactNode } from "react";
import type {
  AccountFormErrors,
  AccountFormField,
  AccountFormValues,
} from "../../utils/accountForm";
import { MAX_DIALING_PREFIX_INPUT_CHARACTERS } from "../../utils/dialingPrefix";
import { connectionPreset, CONNECTION_PRESETS, type SipConnectionPreset } from "../../utils/productCapabilities";
import { AlphaNetworkNotice } from "../AlphaNetworkNotice";
import { Checkbox } from "./FormWidgets";

interface SipAccountFormProps {
  values: AccountFormValues;
  errors: AccountFormErrors;
  generalError: string | null;
  unsupportedCapabilities: string[];
  editing: boolean;
  hasStoredPassword: boolean;
  passwordReentryRequired: boolean;
  activeRegistration: boolean;
  dirty: boolean;
  saving: boolean;
  onConnectionChange: (preset: SipConnectionPreset) => void;
  onChange: <Field extends keyof AccountFormValues>(
    field: Field,
    value: AccountFormValues[Field]
  ) => void;
  onBlur: (field: AccountFormField) => void;
  onSubmit: () => void;
  onCancel: () => void;
  onUseSupportedSettings: () => void;
}

function AccountField({
  id,
  label,
  required = false,
  help,
  error,
  children,
}: {
  id: string;
  label: string;
  required?: boolean;
  help?: string;
  error?: string;
  children: (accessibility: {
    id: string;
    "aria-describedby"?: string;
    "aria-invalid"?: true;
    "aria-required"?: true;
    required?: true;
  }) => ReactNode;
}) {
  const helpId = help ? `${id}-help` : undefined;
  const errorId = error ? `${id}-error` : undefined;
  const describedBy = [helpId, errorId].filter(Boolean).join(" ") || undefined;

  return (
    <div>
      <label htmlFor={id} className="mb-1.5 block text-xs font-medium text-surface-300">
        {label}
        {required && (
          <span className="ml-1 text-danger-400" aria-hidden="true">
            *
          </span>
        )}
      </label>
      {children({
        id,
        "aria-describedby": describedBy,
        "aria-invalid": error ? true : undefined,
        "aria-required": required ? true : undefined,
        required: required ? true : undefined,
      })}
      {help && (
        <p id={helpId} className="mt-1 text-[10px] leading-relaxed text-surface-500">
          {help}
        </p>
      )}
      {error && (
        <p id={errorId} role="alert" className="mt-1 text-[10px] leading-relaxed text-danger-400">
          {error}
        </p>
      )}
    </div>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  const sectionId = `account-section-${title.toLowerCase().replace(/ /g, "-")}`;
  return (
    <section aria-labelledby={sectionId}>
      <h3
        id={sectionId}
        className="mb-3 border-b border-surface-800/70 pb-2 text-[10px] font-semibold uppercase tracking-[0.14em] text-surface-400"
      >
        {title}
      </h3>
      <div className="space-y-3.5">{children}</div>
    </section>
  );
}

const inputClass = (invalid: boolean) =>
  clsx(
    "input w-full focus-visible:outline-none focus-visible:ring-2",
    invalid
      ? "border-danger-500/70 focus-visible:ring-danger-400/30"
      : "focus-visible:ring-primary-400/30"
  );

export function SipAccountForm({
  values,
  errors,
  generalError,
  unsupportedCapabilities,
  editing,
  hasStoredPassword,
  passwordReentryRequired,
  activeRegistration,
  dirty,
  saving,
  onConnectionChange,
  onChange,
  onBlur,
  onSubmit,
  onCancel,
  onUseSupportedSettings,
}: SipAccountFormProps) {
  const formId = useId();
  const preset = connectionPreset(values);
  const networkNoticeId = useId();
  const [showPassword, setShowPassword] = useState(false);
  const [registrationOpen, setRegistrationOpen] = useState(
    editing && (values.registerRefresh !== "300" || values.keepAlive !== "15")
  );
  const registrationHasError = Boolean(errors.registerRefresh || errors.keepAlive);
  const errorCount = Object.values(errors).filter(Boolean).length;
  const effectiveDomain = values.domain.trim() || values.server.trim();
  const aorPreview =
    values.username.trim() && effectiveDomain
      ? `${values.username.trim()}@${effectiveDomain}`
      : "Complete the SIP username and registrar fields";
  const passwordHelp = passwordReentryRequired
    ? "Re-enter the password because the registrar, security settings or authentication identity changed."
    : editing
      ? hasStoredPassword
        ? "A password is stored. Leave blank to keep it, or enter a replacement."
        : "No password is stored. Enter one only if your server requires it."
      : "Stored securely in the operating system credential store.";

  useEffect(() => {
    if (registrationHasError) setRegistrationOpen(true);
  }, [registrationHasError]);

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    onSubmit();
  }

  return (
    <form
      id={formId}
      onSubmit={handleSubmit}
      aria-busy={saving}
      className="flex h-full min-h-0 flex-col bg-surface-950"
    >
      <header className="flex h-12 shrink-0 items-center gap-3 border-b border-surface-800 px-3 sm:px-4">
        <button
          type="button"
          onClick={onCancel}
          disabled={saving}
          className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-surface-400 transition-colors hover:bg-white/5 hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-400/50 disabled:opacity-40"
          aria-label="Back from account editor"
        >
          <ArrowLeft size={18} aria-hidden="true" />
        </button>
        <div className="min-w-0">
          <h2 className="truncate text-sm font-semibold text-white">
            {editing ? "Edit SIP account" : "Add SIP account"}
          </h2>
          <p className="text-[10px] text-surface-500">Supported account settings</p>
        </div>
      </header>

      <div className="min-h-0 flex-1 overflow-y-auto px-3 py-3 pb-5 sm:px-4 sm:py-4">
        <div className="mx-auto w-full max-w-lg space-y-5">
          {activeRegistration && (
            <div
              role="status"
              className="rounded-xl border border-warning-500/25 bg-warning-500/10 px-3 py-2.5"
            >
              <p className="text-xs font-semibold text-warning-100">Reconnect required</p>
              <p className="mt-0.5 text-[10px] leading-relaxed text-warning-200/80">
                Saving requests disconnection. Once the SIP server confirms the account is offline,
                reconnect to use the new settings.
              </p>
            </div>
          )}

          {unsupportedCapabilities.length > 0 && (
            <div
              role="alert"
              className="rounded-xl border border-warning-500/30 bg-warning-500/10 px-3 py-2.5"
            >
              <p className="text-xs font-semibold text-warning-100">Unsupported account settings</p>
              <p className="mt-0.5 text-[10px] leading-relaxed text-warning-200/80">
                This account includes settings this version cannot use. Apply supported settings
                before saving.
              </p>
              <ul className="mt-1.5 list-disc space-y-0.5 pl-4 text-[10px] text-warning-200/75">
                {unsupportedCapabilities.map((reason) => (
                  <li key={reason}>{reason}</li>
                ))}
              </ul>
              <button
                type="button"
                onClick={onUseSupportedSettings}
                disabled={saving}
                className="mt-2 rounded-lg border border-warning-400/30 bg-warning-400/10 px-2.5 py-1.5 text-[10px] font-medium text-warning-100 transition-colors hover:bg-warning-400/20 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-warning-300/40 disabled:opacity-40"
              >
                Use supported settings
              </button>
            </div>
          )}

          {errorCount > 0 && (
            <p
              role="alert"
              className="rounded-lg border border-danger-500/25 bg-danger-500/10 px-3 py-2 text-xs text-danger-300"
            >
              Review the highlighted fields.
            </p>
          )}

          <Section title="Account">
            <AccountField
              id="account-label"
              label="Account name"
              required
              help="A private label used to identify this account."
              error={errors.label}
            >
              {(accessibility) => (
                <input
                  {...accessibility}
                  type="text"
                  value={values.label}
                  onChange={(event) => onChange("label", event.target.value)}
                  onBlur={() => onBlur("label")}
                  disabled={saving}
                  maxLength={512}
                  autoComplete="off"
                  className={inputClass(Boolean(errors.label))}
                  placeholder="Work account"
                />
              )}
            </AccountField>
            <AccountField
              id="account-display-name"
              label="Display name (optional)"
              help="Name included with outgoing SIP identity when supported."
              error={errors.displayName}
            >
              {(accessibility) => (
                <input
                  {...accessibility}
                  type="text"
                  value={values.displayName}
                  onChange={(event) => onChange("displayName", event.target.value)}
                  onBlur={() => onBlur("displayName")}
                  disabled={saving}
                  maxLength={512}
                  autoComplete="name"
                  className={inputClass(Boolean(errors.displayName))}
                  placeholder="Alex Smith"
                />
              )}
            </AccountField>
          </Section>

          <Section title="Registrar">
            <div>
              <label htmlFor="account-connection" className="mb-1.5 block text-xs font-medium text-surface-300">
                SIP transport and security
              </label>
              <select
                id="account-connection"
                className={clsx(inputClass(!preset), "min-w-0 max-w-full text-xs")}
                value={preset?.id ?? ""}
                aria-describedby={preset ? networkNoticeId : undefined}
                aria-invalid={!preset}
                disabled={saving}
                required
                onChange={(event) => {
                  const selected = CONNECTION_PRESETS.find((option) => option.id === event.target.value);
                  if (selected) onConnectionChange(selected);
                }}
              >
                {!preset && <option disabled value="">Choose a supported connection</option>}
                {CONNECTION_PRESETS.map((option) => (
                  <option key={option.id} value={option.id}>
                    {option.label} ({option.detail})
                  </option>
                ))}
              </select>
              {preset && <AlphaNetworkNotice id={networkNoticeId} preset={preset} />}
            </div>
            <div className="grid grid-cols-[minmax(0,1fr)_5.5rem] gap-2.5">
              <AccountField
                id="account-server"
                label="Registrar server"
                required
                help={values.transport === "tls"
                  ? "Use the registrar name on the server certificate."
                  : "Host name or IPv4 address of the SIP registrar."}
                error={errors.server}
              >
                {(accessibility) => (
                  <input
                    {...accessibility}
                    type="text"
                    value={values.server}
                    onChange={(event) => onChange("server", event.target.value)}
                    onBlur={() => onBlur("server")}
                    disabled={saving}
                    maxLength={512}
                    autoComplete="off"
                    spellCheck={false}
                    className={inputClass(Boolean(errors.server))}
                    placeholder="sip.example.com"
                  />
                )}
              </AccountField>
              <AccountField
                id="account-port"
                label="Port"
                required
                help={preset && `Default is ${preset.port}.`}
                error={errors.port}
              >
                {(accessibility) => (
                  <input
                    {...accessibility}
                    type="text"
                    inputMode="numeric"
                    value={values.port}
                    onChange={(event) => onChange("port", event.target.value)}
                    onBlur={() => onBlur("port")}
                    disabled={saving}
                    autoComplete="off"
                    className={inputClass(Boolean(errors.port))}
                  />
                )}
              </AccountField>
            </div>
          </Section>

          <Section title="SIP identity">
            <AccountField
              id="account-username"
              label="SIP username"
              required
              help="The user part of the account address."
              error={errors.username}
            >
              {(accessibility) => (
                <input
                  {...accessibility}
                  type="text"
                  value={values.username}
                  onChange={(event) => onChange("username", event.target.value)}
                  onBlur={() => onBlur("username")}
                  disabled={saving}
                  maxLength={512}
                  autoComplete="username"
                  spellCheck={false}
                  className={inputClass(Boolean(errors.username))}
                  placeholder="1001"
                />
              )}
            </AccountField>
            <AccountField
              id="account-domain"
              label="SIP domain (optional)"
              help="Used after @ in the account address. Leave blank to use the registrar server."
              error={errors.domain}
            >
              {(accessibility) => (
                <input
                  {...accessibility}
                  type="text"
                  value={values.domain}
                  onChange={(event) => onChange("domain", event.target.value)}
                  onBlur={() => onBlur("domain")}
                  disabled={saving}
                  maxLength={512}
                  autoComplete="off"
                  spellCheck={false}
                  className={inputClass(Boolean(errors.domain))}
                  placeholder="example.com"
                />
              )}
            </AccountField>
            <div className="rounded-lg border border-white/[0.06] bg-white/[0.025] px-3 py-2">
              <p className="text-[9px] font-medium uppercase tracking-[0.12em] text-surface-500">
                Account address preview
              </p>
              <p className="mt-0.5 break-all font-mono text-[10px] text-surface-300">
                {aorPreview}
              </p>
            </div>
          </Section>

          <Section title="Authentication">
            <AccountField
              id="account-auth-id"
              label="Authentication username (optional)"
              help="Leave blank to use the SIP username."
              error={errors.authId}
            >
              {(accessibility) => (
                <input
                  {...accessibility}
                  type="text"
                  value={values.authId}
                  onChange={(event) => onChange("authId", event.target.value)}
                  onBlur={() => onBlur("authId")}
                  disabled={saving}
                  maxLength={512}
                  autoComplete="username"
                  spellCheck={false}
                  className={inputClass(Boolean(errors.authId))}
                />
              )}
            </AccountField>
            <AccountField
              id="account-password"
              label={passwordReentryRequired ? "Password" : "Password (optional)"}
              required={passwordReentryRequired}
              help={passwordHelp}
              error={errors.password}
            >
              {(accessibility) => (
                <div className="relative">
                  <input
                    {...accessibility}
                    type={showPassword ? "text" : "password"}
                    value={values.password}
                    onChange={(event) => onChange("password", event.target.value)}
                    onBlur={() => onBlur("password")}
                    disabled={saving}
                    maxLength={1024}
                    autoComplete="new-password"
                    className={clsx(inputClass(Boolean(errors.password)), "pr-10")}
                  />
                  <button
                    type="button"
                    onClick={() => setShowPassword((visible) => !visible)}
                    disabled={saving || values.password.length === 0}
                    aria-label={showPassword ? "Hide entered password" : "Show entered password"}
                    aria-pressed={showPassword}
                    className="absolute inset-y-0 right-0 inline-flex w-10 items-center justify-center rounded-r-lg text-surface-400 transition-colors hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-primary-400/50 disabled:opacity-30"
                  >
                    {showPassword ? (
                      <EyeOff size={14} aria-hidden="true" />
                    ) : (
                      <Eye size={14} aria-hidden="true" />
                    )}
                  </button>
                </div>
              )}
            </AccountField>
          </Section>

          <Section title="Calling">
            <AccountField
              id="account-dialing-prefix"
              label="Dialing prefix (optional)"
              help="Applied once to numeric outgoing destinations longer than three digits. Short extensions and * / # feature codes are unchanged."
              error={errors.dialingPrefix}
            >
              {(accessibility) => (
                <input
                  {...accessibility}
                  type="text"
                  inputMode="tel"
                  value={values.dialingPrefix}
                  onChange={(event) => onChange("dialingPrefix", event.target.value)}
                  onBlur={() => onBlur("dialingPrefix")}
                  disabled={saving}
                  maxLength={MAX_DIALING_PREFIX_INPUT_CHARACTERS}
                  autoComplete="off"
                  spellCheck={false}
                  className={inputClass(Boolean(errors.dialingPrefix))}
                  placeholder="0"
                />
              )}
            </AccountField>
          </Section>

          <section className="rounded-xl border border-white/[0.07] bg-surface-900/35">
            <button
              type="button"
              onClick={() => setRegistrationOpen((open) => !open)}
              disabled={saving}
              aria-expanded={registrationOpen}
              aria-controls="account-registration-options"
              className="flex min-h-11 w-full items-center justify-between gap-3 px-3 py-2.5 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-primary-400/50 disabled:opacity-40"
            >
              <span>
                <span className="block text-xs font-medium text-surface-200">
                  Registration options
                </span>
                <span className="mt-0.5 block text-[10px] text-surface-500">
                  Expiry and keep-alive
                </span>
              </span>
              <ChevronDown
                size={15}
                aria-hidden="true"
                className={clsx(
                  "shrink-0 text-surface-400 transition-transform",
                  registrationOpen && "rotate-180"
                )}
              />
            </button>
            {registrationOpen && (
              <div
                id="account-registration-options"
                className="space-y-3.5 border-t border-white/[0.07] px-3 py-3"
              >
                <AccountField
                  id="account-register-refresh"
                  label="Registration refresh (seconds)"
                  required
                  help="Requested registration lifetime. The server may choose a different value."
                  error={errors.registerRefresh}
                >
                  {(accessibility) => (
                    <input
                      {...accessibility}
                      type="text"
                      inputMode="numeric"
                      value={values.registerRefresh}
                      onChange={(event) => onChange("registerRefresh", event.target.value)}
                      onBlur={() => onBlur("registerRefresh")}
                      disabled={saving}
                      autoComplete="off"
                      className={inputClass(Boolean(errors.registerRefresh))}
                    />
                  )}
                </AccountField>
                <AccountField
                  id="account-keep-alive"
                  label="Keep-alive (seconds)"
                  required
                  help="Sends a keep-alive while registered. Enter 0 to turn it off."
                  error={errors.keepAlive}
                >
                  {(accessibility) => (
                    <input
                      {...accessibility}
                      type="text"
                      inputMode="numeric"
                      value={values.keepAlive}
                      onChange={(event) => onChange("keepAlive", event.target.value)}
                      onBlur={() => onBlur("keepAlive")}
                      disabled={saving}
                      autoComplete="off"
                      className={inputClass(Boolean(errors.keepAlive))}
                    />
                  )}
                </AccountField>
              </div>
            )}
          </section>

          <Section title="Availability">
            <Checkbox
              label="Allow registration"
              description="When off, this account cannot connect. Saving this change requests disconnection."
              checked={values.enabled}
              onChange={(enabled) => onChange("enabled", enabled)}
              disabled={saving}
            />
          </Section>
        </div>
      </div>

      <footer className="shrink-0 border-t border-surface-800 bg-surface-900/90 px-3 py-2.5 backdrop-blur sm:px-4">
        <div className="mx-auto flex w-full max-w-lg flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
          <div className="min-h-4 text-[10px]" aria-live="polite">
            {saving ? (
              <span className="inline-flex items-center gap-1.5 text-primary-300">
                <Loader2
                  size={12}
                  className="animate-spin motion-reduce:animate-none"
                  aria-hidden="true"
                />
                Saving account…
              </span>
            ) : generalError ? (
              <span role="alert" className="block leading-relaxed text-danger-300">
                {generalError}
              </span>
            ) : (
              <span className="text-surface-500">Saving does not test the connection.</span>
            )}
          </div>
          <div className="grid grid-cols-2 gap-2 sm:flex">
            <button
              type="button"
              onClick={onCancel}
              disabled={saving}
              className="btn btn-secondary min-h-9 px-4 text-xs disabled:opacity-40"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={saving || !dirty || unsupportedCapabilities.length > 0}
              className="btn btn-primary min-h-9 px-4 text-xs disabled:opacity-40"
            >
              {editing ? "Save changes" : "Add account"}
            </button>
          </div>
        </div>
      </footer>
    </form>
  );
}
